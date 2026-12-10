//! Review findings, and retrying a plan or a decision that could not be used.

use super::*;

// ---- Review findings -----------------------------------------------------------------

/// `boss` -> `decide` (plan or other) -> `plan` (a conditional planner) -> `fan` -> `each`.
fn conditional_planner_flow(rig: &Rig) -> Vec<FlowNode> {
    let (b, p, w) = (boss(rig.store()), planner(rig.store()), worker(rig.store()));
    vec![
        agent("boss", &b, &[]),
        decide(&["plan", "other"], &["boss"]),
        spawning(
            agent("plan", &p, &["decide"]),
            SpawnPolicy::Conditional,
            1,
            1,
            1,
        ),
        agent("other", &w, &["decide"]),
        plain("fan", NodeKind::DynamicFanout, &["plan"]),
        spawning(
            agent("each", &w, &["fan"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
    ]
}

#[test]
fn a_planner_that_was_not_chosen_leaves_its_fan_out_and_the_nodes_after_it_skipped() {
    let mut rig = Rig::new();
    let mut flow = conditional_planner_flow(&rig);
    // `other` is a conditional node too, so the decision has readers for both options.
    flow[3] = spawning(flow[3].clone(), SpawnPolicy::Conditional, 1, 1, 1);
    rig.fake
        .script("boss", vec![reporting(&decision_of("other", 0))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", rig.kinds(&id));
    for (node, reason) in [
        ("plan", "not_chosen"),
        ("fan", "source_skipped"),
        ("each", "source_skipped"),
    ] {
        let state = run.node(node).unwrap();
        assert_eq!(state.status, NodeStatus::Skipped, "{node}");
        assert_eq!(state.skip_reason.as_deref(), Some(reason), "{node}");
    }
    assert_eq!(rig.fake.launched(), vec!["boss", "other"]);
}

#[test]
fn a_planner_that_was_chosen_still_feeds_its_fan_out() {
    let mut rig = Rig::new();
    let mut flow = conditional_planner_flow(&rig);
    flow[3] = spawning(flow[3].clone(), SpawnPolicy::Conditional, 1, 1, 1);
    rig.fake
        .script("boss", vec![reporting(&decision_of("plan", 0))]);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["X0", "X1"]))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.node("fan").unwrap().items.len(), 2);
    assert_eq!(run.node("each").unwrap().instances, 2);
    assert_eq!(
        run.node("other").unwrap().skip_reason.as_deref(),
        Some("not_chosen")
    );
}

#[test]
fn a_decision_whose_orchestrator_was_not_chosen_is_skipped_with_what_reads_it() {
    let mut rig = Rig::new();
    let (b, w) = (boss(rig.store()), worker(rig.store()));
    let conditional =
        |id: &str, dep: &str| spawning(agent(id, &w, &[dep]), SpawnPolicy::Conditional, 1, 1, 1);
    // `top` picks `inner` or `skip`. `inner` is the orchestrator of the second decision.
    let flow = vec![
        agent("top-boss", &b, &[]),
        {
            let mut d = decide(&["inner", "skip"], &["top-boss"]);
            d.id = "top".into();
            d
        },
        spawning(
            agent("inner", &b, &["top"]),
            SpawnPolicy::Conditional,
            1,
            1,
            1,
        ),
        conditional("skip", "top"),
        {
            let mut d = decide(&["left", "none"], &["inner"]);
            d.id = "second".into();
            d
        },
        conditional("left", "second"),
    ];
    rig.fake
        .script("top-boss", vec![reporting(&decision_of("skip", 0))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", rig.kinds(&id));
    for node in ["inner", "second", "left"] {
        assert_eq!(
            run.node(node).unwrap().status,
            NodeStatus::Skipped,
            "{node}"
        );
    }
    assert_eq!(
        run.node("second").unwrap().skip_reason.as_deref(),
        Some("source_skipped")
    );
    assert_eq!(
        run.node("left").unwrap().skip_reason.as_deref(),
        Some("source_skipped")
    );
}

#[test]
fn two_decisions_that_share_an_orchestrator_must_offer_the_same_options() {
    let rig = Rig::new();
    let store = rig.store();
    let (b, w) = (boss(store), worker(store));
    let task = store.create_task(task_input("T")).unwrap();
    let make = |nodes: Vec<FlowNode>| {
        store
            .create_flow(FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes,
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap()
            .id
    };
    let two = |first: &[&str], second: &[&str]| {
        let mut d1 = decide(first, &["boss"]);
        d1.id = "d1".into();
        let mut d2 = decide(second, &["boss"]);
        d2.id = "d2".into();
        let reader = |id: &str, dep: &str| {
            spawning(agent(id, &w, &[dep]), SpawnPolicy::Conditional, 1, 1, 1)
        };
        vec![
            agent("boss", &b, &[]),
            d1,
            d2,
            reader("a", "d1"),
            reader("b", "d1"),
            reader("c", "d2"),
            reader("d", "d2"),
        ]
    };
    // Different options: one choice cannot serve both.
    let flow = make(two(&["a", "b"], &["c", "d"]));
    assert_eq!(
        prepare(store, rig.fake.vcs(), &task.id, &flow).unwrap_err(),
        Error::Validation("node_not_runnable")
    );
    assert!(store.runs().unwrap().is_empty());
    // The same options in another order are the same set, so one choice serves both: one
    // decision is read by a conditional node and the other gives an orchestrated node its count.
    let mut first = decide(&["a", "none"], &["boss"]);
    first.id = "d1".into();
    let mut second = decide(&["none", "a"], &["boss"]);
    second.id = "d2".into();
    let same = vec![
        agent("boss", &b, &[]),
        first,
        second,
        spawning(agent("a", &w, &["d1"]), SpawnPolicy::Conditional, 1, 1, 1),
        spawning(
            agent("sized", &w, &["d2"]),
            SpawnPolicy::Orchestrator,
            1,
            2,
            2,
        ),
    ];
    let profiles = store.agents().unwrap();
    assert_eq!(
        crate::run::dynamic::check(&same, &profiles).map_err(|r| r.rule),
        Ok(())
    );
}

#[test]
fn a_choice_of_none_leaves_every_conditional_node_out_and_says_so() {
    let mut rig = Rig::new();
    let (b, w) = (boss(rig.store()), worker(rig.store()));
    let conditional = |id: &str| {
        spawning(
            agent(id, &w, &["decide"]),
            SpawnPolicy::Conditional,
            1,
            1,
            1,
        )
    };
    let flow = vec![
        agent("boss", &b, &[]),
        decide(&["small", "big", "none"], &["boss"]),
        conditional("small"),
        conditional("big"),
    ];
    rig.fake
        .script("boss", vec![reporting(&decision_of("none", 0))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let decided = run.node("decide").unwrap().decision.clone().unwrap();
    assert_eq!(decided.choice, "none");
    for node in ["small", "big"] {
        let state = run.node(node).unwrap();
        assert_eq!(state.status, NodeStatus::Skipped);
        assert_eq!(state.skip_reason.as_deref(), Some("not_chosen"));
    }
    assert_eq!(rig.fake.launched(), vec!["boss"]);
}

#[test]
fn a_decision_whose_options_name_no_conditional_node_is_refused_at_start() {
    let rig = Rig::new();
    let store = rig.store();
    let (b, w) = (boss(store), worker(store));
    let task = store.create_task(task_input("T")).unwrap();
    let flow = store
        .create_flow(FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes: vec![
                agent("boss", &b, &[]),
                decide(&["small", "huge"], &["boss"]),
                spawning(
                    agent("small", &w, &["decide"]),
                    SpawnPolicy::Conditional,
                    1,
                    1,
                    1,
                ),
            ],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    assert_eq!(
        prepare(store, rig.fake.vcs(), &task.id, &flow.id).unwrap_err(),
        Error::Validation("node_not_runnable")
    );
    assert!(store.runs().unwrap().is_empty());
}

#[test]
fn the_nearest_planner_wins_and_a_tie_goes_to_the_first_in_flow_order() {
    // Two planners one step from the fan-out: the first in the flow is read.
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), worker(rig.store()));
    let flow = vec![
        agent("first", &p, &[]),
        agent("second", &p, &[]),
        plain("fan", NodeKind::DynamicFanout, &["second", "first"]),
        spawning(
            agent("each", &w, &["fan"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
    ];
    rig.fake
        .script("first", vec![reporting(&plan_of(&["FIRST-A", "FIRST-B"]))]);
    rig.fake
        .script("second", vec![reporting(&plan_of(&["SECOND-A"]))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let titles: Vec<&str> = run
        .node("fan")
        .unwrap()
        .items
        .iter()
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, ["FIRST-A", "FIRST-B"]);

    // A planner one step away beats one two steps away, whatever the flow order.
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), worker(rig.store()));
    let flow = vec![
        agent("far", &p, &[]),
        plain("bridge", NodeKind::Join, &["far"]),
        agent("near", &p, &[]),
        plain("fan", NodeKind::DynamicFanout, &["bridge", "near"]),
        spawning(
            agent("each", &w, &["fan"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
    ];
    rig.fake
        .script("far", vec![reporting(&plan_of(&["FAR-A", "FAR-B"]))]);
    rig.fake
        .script("near", vec![reporting(&plan_of(&["NEAR-A"]))]);
    let id = rig.start(flow, vec![]);
    let titles: Vec<String> = rig
        .node(&id, "fan")
        .items
        .into_iter()
        .map(|i| i.title)
        .collect();
    assert_eq!(titles, ["NEAR-A"]);
}

#[test]
fn a_decision_on_a_rework_path_is_made_again_and_the_other_node_runs_this_time() {
    let mut rig = Rig::new();
    roomy(&rig);
    let (b, w, r) = (
        boss(rig.store()),
        worker(rig.store()),
        profile(rig.store(), "Rex", "reviewer", report::REVIEW),
    );
    let conditional = |id: &str| {
        spawning(
            agent(id, &w, &["decide"]),
            SpawnPolicy::Conditional,
            1,
            1,
            1,
        )
    };
    let flow = vec![
        agent("boss", &b, &[]),
        decide(&["small", "big"], &["boss"]),
        conditional("small"),
        conditional("big"),
        agent("review", &r, &["small", "big"]),
    ];
    rig.fake.script(
        "boss",
        vec![
            reporting(&decision_of("small", 0)),
            reporting(&decision_of("big", 0)),
        ],
    );
    rig.fake.script(
        "review",
        vec![asking(&[("", "RETHINK")]), verdict(Verdict::Approved)],
    );
    let id = rig.start(flow, vec![rework("review", "boss", 1)]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", rig.kinds(&id));
    assert_eq!(run.rework_loops, vec![1]);
    // The second decision replaced the first, and the nodes were worked out again from it.
    let decided = run.node("decide").unwrap().decision.clone().unwrap();
    assert_eq!(decided.choice, "big");
    assert_eq!(run.node("big").unwrap().status, NodeStatus::Succeeded);
    let small = run.node("small").unwrap();
    assert_eq!(
        (small.status, small.skip_reason.as_deref()),
        (NodeStatus::Skipped, Some("not_chosen"))
    );
    assert_eq!(
        rig.fake.launched(),
        ["boss", "small", "review", "boss", "big", "review"]
    );
    // The reviewer's findings reach the orchestrator that decides again.
    assert!(prompts_of(&rig, "boss")[1].contains("RETHINK"));
}

// ---- Retrying a plan or a decision that could not be used ---------------------------

#[test]
fn retrying_a_fan_out_with_no_items_plans_again_and_goes_on() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake.script(
        "plan",
        vec![
            reporting(&plan_of::<String>(&[])),
            reporting(&plan_of(&["R0", "R1"])),
        ],
    );
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.node(&id, "fan").failure.as_deref(), Some("empty_plan"));
    rig.send(Command::Retry {
        run: id.clone(),
        node: "fan".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", rig.kinds(&id));
    assert_eq!(count(&rig, "plan"), 2);
    assert_eq!(run.node("fan").unwrap().items.len(), 2);
    assert_eq!(run.node("each").unwrap().instances, 2);
    let retried: Vec<_> = rig
        .store()
        .events(&id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EventKind::NodeRetried)
        .filter_map(|e| e.node_id)
        .collect();
    assert_eq!(retried, ["plan", "fan"]);
}

#[test]
fn retrying_a_per_item_node_with_too_many_items_plans_again() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake.script(
        "plan",
        vec![
            reporting(&plan_of(&titles("T", 5))),
            reporting(&plan_of(&titles("U", 3))),
        ],
    );
    let id = rig.start(flow, vec![]);
    assert_eq!(
        rig.node(&id, "each").failure.as_deref(),
        Some("too_many_items")
    );
    rig.send(Command::Retry {
        run: id.clone(),
        node: "each".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.node("each").unwrap().instances, 3);
    assert_eq!(count(&rig, "plan"), 2);
}

#[test]
fn retrying_a_decision_with_a_bad_choice_asks_the_orchestrator_again() {
    let mut rig = Rig::new();
    let flow = choice_flow(&rig);
    rig.fake.script(
        "boss",
        vec![
            reporting(&decision_of("huge", 0)),
            reporting(&decision_of("big", 0)),
        ],
    );
    let id = rig.start(flow, vec![]);
    assert_eq!(
        rig.node(&id, "decide").failure.as_deref(),
        Some("invalid_decision")
    );
    rig.send(Command::Retry {
        run: id.clone(),
        node: "decide".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["boss", "boss", "big"]);
    let decided = run.node("decide").unwrap().decision.clone().unwrap();
    assert_eq!(decided.choice, "big");
}

#[test]
fn the_planner_asks_for_its_approval_again_when_a_retry_starts_it_over() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake.script(
        "plan",
        vec![
            reporting(&plan_of::<String>(&[])),
            reporting(&plan_of(&["M0"])),
        ],
    );
    let settings = FlowSettings {
        mode: FlowMode::Manual,
        ..FlowSettings::default()
    };
    let id = rig.start_with(flow, vec![], settings);
    let first = pending(&rig, &id);
    rig.send(Command::Approve(first.id));
    assert_eq!(rig.node(&id, "fan").status, NodeStatus::Blocked);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "fan".into(),
    });
    let again = pending(&rig, &id);
    assert_eq!(
        (again.node_id.as_deref(), again.action),
        (Some("plan"), ApprovalAction::StartNode)
    );
    assert_eq!(count(&rig, "plan"), 1, "it waits for the operator");
}

#[test]
fn a_retry_of_a_block_a_new_plan_cannot_mend_resets_only_the_node() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake.script("plan", vec![reporting(&plan_of(&["Z"]))]);
    rig.fake.script("each", vec![Step::Fail("client_failed")]);
    let id = rig.start(flow, vec![]);
    assert_eq!(
        rig.node(&id, "each").failure.as_deref(),
        Some("client_failed")
    );
    rig.send(Command::Retry {
        run: id.clone(),
        node: "each".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(count(&rig, "plan"), 1);
    assert_eq!(count(&rig, "each"), 2);
}

#[test]
fn the_reports_of_other_per_item_nodes_are_not_shown_to_a_per_item_instance() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), worker(rig.store()));
    let flow = vec![
        agent("plan", &p, &[]),
        plain("fan", NodeKind::DynamicFanout, &["plan"]),
        spawning(
            agent("each", &w, &["fan"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
        spawning(
            agent("polish", &w, &["each"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
        agent("review", &w, &["polish"]),
    ];
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["S0", "S1"]))]);
    rig.fake.script(
        "each",
        vec![reporting("SIBLING-REPORT-0"), reporting("SIBLING-REPORT-1")],
    );
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let polish = prompts_of(&rig, "polish");
    assert_eq!(polish.len(), 2);
    for prompt in &polish {
        assert!(!prompt.contains("SIBLING-REPORT"), "{prompt}");
        assert!(!prompt.contains("PLAN-SUMMARY"));
        let own = ["S0", "S1"].iter().filter(|t| prompt.contains(**t)).count();
        assert_eq!(own, 1);
    }
    // A step that is not per item still reads everything before it.
    assert!(prompts_of(&rig, "review")[0].contains("SIBLING-REPORT-0"));
}
