//! Decisions and the policies that read them, starting and storage.

use super::*;

// ---- Decisions and the policies that read them ------------------------------------

#[test]
fn a_conditional_node_runs_when_chosen_and_is_skipped_with_its_reason_when_not() {
    for (choice, ran, skipped) in [("small", "small", "big"), ("big", "big", "small")] {
        let mut rig = Rig::new();
        let flow = choice_flow(&rig);
        rig.fake
            .script("boss", vec![reporting(&decision_of(choice, 0))]);
        let id = rig.start(flow, vec![]);
        let run = rig.run(&id);
        assert_eq!(run.status, RunStatus::Succeeded);
        assert_eq!(rig.fake.launched(), vec!["boss", ran]);
        assert_eq!(run.totals.agent_runs, 2);
        let decision = run.node("decide").unwrap();
        assert_eq!(decision.status, NodeStatus::Succeeded);
        assert_eq!(
            decision.decision,
            Some(NodeDecision {
                choice: choice.into(),
                count: None
            })
        );
        assert_eq!(run.node(ran).unwrap().status, NodeStatus::Succeeded);
        assert_eq!(run.node(ran).unwrap().instances, 1);
        let left_out = run.node(skipped).unwrap();
        assert_eq!(left_out.status, NodeStatus::Skipped);
        assert_eq!(left_out.skip_reason.as_deref(), Some("not_chosen"));
        assert_eq!(
            detail_of(&rig, &id, EventKind::NodeSkipped),
            [Some("not_chosen".to_owned())]
        );
        // The orchestrator was told its options, as data.
        let told = &prompts_of(&rig, "boss")[0];
        assert!(
            told.contains("# Your choice") && told.contains("- small") && told.contains("- big")
        );
    }
}

#[test]
fn a_choice_the_decision_does_not_offer_or_no_report_blocks_the_decision() {
    let cases = [
        (Some(decision_of("huge", 1)), "invalid_decision"),
        (Some(decision_of("Small", 1)), "invalid_decision"),
        (Some(decision_of("small", 99)), "invalid_report"),
        (Some("not json".to_owned()), "invalid_report"),
        (None, "invalid_report"),
    ];
    for (report, code) in cases {
        let mut rig = Rig::new();
        let flow = choice_flow(&rig);
        rig.fake.script(
            "boss",
            vec![report.map_or_else(ok, |text| reporting(&text))],
        );
        let id = rig.start(flow, vec![]);
        let run = rig.run(&id);
        assert_eq!(run.status, RunStatus::AwaitingApproval, "{code}");
        let decision = run.node("decide").unwrap();
        assert_eq!(
            (decision.status, decision.failure.as_deref()),
            (NodeStatus::Blocked, Some(code))
        );
        assert!(decision.decision.is_none());
        for id in ["small", "big"] {
            assert_eq!(run.node(id).unwrap().status, NodeStatus::Pending);
        }
        assert_eq!(rig.fake.launched(), vec!["boss"]);
    }
}

#[test]
fn a_node_left_out_by_the_decision_asks_for_nothing_and_a_chosen_one_asks_once() {
    let mut rig = Rig::new();
    let mut flow = choice_flow(&rig);
    flow[2].approval_required = true;
    flow[3].approval_required = true;
    rig.fake
        .script("boss", vec![reporting(&decision_of("small", 0))]);
    let id = rig.start(flow, vec![]);
    // The chosen node asks for its approval. The other one does not.
    let approval = pending(&rig, &id);
    assert_eq!(approval.node_id.as_deref(), Some("small"));
    assert_eq!(rig.node(&id, "big").status, NodeStatus::Skipped);
    rig.send(Command::Approve(approval.id));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let asked: Vec<_> = rig
        .store()
        .approvals(&id)
        .unwrap()
        .into_iter()
        .filter_map(|a| a.node_id)
        .collect();
    assert_eq!(asked, ["small"]);
}

#[test]
fn manual_mode_asks_for_the_chosen_agents_only() {
    let mut rig = Rig::new();
    let flow = choice_flow(&rig);
    rig.fake
        .script("boss", vec![reporting(&decision_of("big", 0))]);
    let settings = FlowSettings {
        mode: FlowMode::Manual,
        ..FlowSettings::default()
    };
    let id = rig.start_with(flow, vec![], settings);
    let mut asked = Vec::new();
    while rig.run(&id).status == RunStatus::AwaitingApproval {
        let approval = pending(&rig, &id);
        asked.push(approval.node_id.clone().unwrap());
        rig.send(Command::Approve(approval.id));
    }
    assert_eq!(asked, ["boss", "big"]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn the_count_of_the_decision_is_clamped_to_the_range_of_the_node() {
    // (count in the report, instances): the range of the node is 2 to 3.
    for (asked, instances) in [(0, 2), (1, 2), (2, 2), (3, 3), (9, 3), (32, 3)] {
        let mut rig = Rig::new();
        let (b, w) = (boss(rig.store()), worker(rig.store()));
        let flow = vec![
            agent("boss", &b, &[]),
            decide(&["split"], &["boss"]),
            spawning(
                agent("sized", &w, &["decide"]),
                SpawnPolicy::Orchestrator,
                2,
                3,
                3,
            ),
        ];
        rig.fake
            .script("boss", vec![reporting(&decision_of("split", asked))]);
        let id = rig.start(flow, vec![]);
        let run = rig.run(&id);
        assert_eq!(run.status, RunStatus::Succeeded, "{asked}");
        assert_eq!(run.node("sized").unwrap().instances, instances, "{asked}");
        assert_eq!(count(&rig, "sized"), instances as usize, "{asked}");
        let decided = run.node("decide").unwrap().decision.clone().unwrap();
        assert_eq!(decided.count, (asked > 0).then_some(asked));
    }
}

#[test]
fn a_decision_survives_an_interruption_and_is_not_asked_again() {
    let mut rig = Rig::new();
    let (b, w) = (boss(rig.store()), worker(rig.store()));
    let flow = vec![
        agent("boss", &b, &[]),
        decide(&["split"], &["boss"]),
        spawning(
            agent("sized", &w, &["decide"]),
            SpawnPolicy::Orchestrator,
            1,
            4,
            4,
        ),
    ];
    rig.fake
        .script("boss", vec![reporting(&decision_of("split", 3))]);
    rig.fake
        .script("sized", vec![Step::Hang, Step::Hang, Step::Hang]);
    let id = rig.prepare(flow, vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 4);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    let kept = rig.run(&id);
    assert_eq!(kept.status, RunStatus::Interrupted);
    assert_eq!(
        kept.node("decide")
            .unwrap()
            .decision
            .as_ref()
            .map(|d| d.count),
        Some(Some(3))
    );

    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(count(&rig, "boss"), 1);
    assert_eq!(count(&rig, "sized"), 6);
}

#[test]
fn integration_merges_only_the_conditional_node_that_ran() {
    let mut rig = Rig::new();
    let (b, w) = (boss(rig.store()), writer(rig.store()));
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
        plain("merge", NodeKind::Integration, &["small", "big"]),
    ];
    rig.fake
        .script("boss", vec![reporting(&decision_of("big", 0))]);
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        rig.fake.vcs.tree("merge-0").merge,
        vec![format!("saio/{id}/big-0")]
    );
}

// ---- Starting, storage ---------------------------------------------------------------

#[test]
fn a_dynamic_workflow_is_prepared_and_a_miswired_one_is_refused_with_nothing_created() {
    let rig = Rig::new();
    let store = rig.store();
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
    let (p, b, w) = (planner(store), boss(store), worker(store));
    let refused = |nodes: Vec<FlowNode>| {
        let flow = make(nodes);
        let error = prepare(store, rig.fake.vcs(), &task.id, &flow).unwrap_err();
        assert!(store.runs().unwrap().is_empty());
        assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);
        error
    };
    let node_not_runnable = Error::Validation("node_not_runnable");
    let each = |deps: &[&str]| spawning(agent("each", &w, deps), SpawnPolicy::PerPlanItem, 1, 4, 4);

    // A fan-out needs a planner before it.
    assert_eq!(
        refused(vec![
            plain("fan", NodeKind::DynamicFanout, &[]),
            each(&["fan"])
        ]),
        node_not_runnable
    );
    assert_eq!(
        refused(vec![
            agent("plan", &w, &[]),
            plain("fan", NodeKind::DynamicFanout, &["plan"]),
            each(&["fan"]),
        ]),
        node_not_runnable
    );
    // A per-item node needs a fan-out, an orchestrated node a decision.
    assert_eq!(
        refused(vec![agent("plan", &p, &[]), each(&["plan"])]),
        node_not_runnable
    );
    // A decision needs options, an orchestrator and a node that reads it.
    assert_eq!(
        refused(vec![
            agent("boss", &b, &[]),
            decide(&[], &["boss"]),
            spawning(
                agent("sized", &w, &["decide"]),
                SpawnPolicy::Orchestrator,
                1,
                2,
                2
            ),
        ]),
        node_not_runnable
    );
    assert_eq!(
        refused(vec![
            agent("boss", &b, &[]),
            decide(&["a"], &["boss"]),
            agent("plain", &w, &["decide"]),
        ]),
        node_not_runnable
    );
    // A conditional node the decision cannot choose.
    assert_eq!(
        refused(vec![
            agent("boss", &b, &[]),
            decide(&["other"], &["boss"]),
            spawning(
                agent("small", &w, &["decide"]),
                SpawnPolicy::Conditional,
                1,
                1,
                1
            ),
        ]),
        node_not_runnable
    );

    // A good one is prepared, and its node set is the flow's, whatever the plan says.
    let good = make(vec![
        agent("plan", &p, &[]),
        plain("fan", NodeKind::DynamicFanout, &["plan"]),
        each(&["fan"]),
    ]);
    let run = prepare(store, rig.fake.vcs(), &task.id, &good).unwrap();
    assert_eq!(run.nodes.len(), 3);
    assert!(
        run.nodes
            .iter()
            .all(|n| n.items.is_empty() && n.decision.is_none())
    );
}

#[test]
fn a_run_stored_before_the_dynamic_fields_still_loads() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    let id = rig.prepare(flow, vec![], FlowSettings::default());
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    for node in value["nodes"].as_array_mut().unwrap() {
        let node = node.as_object_mut().unwrap();
        for field in ["items", "decision", "skip_reason"] {
            assert!(node.remove(field).is_some(), "{field}");
        }
    }
    let run: Run = serde_json::from_value(value).unwrap();
    assert!(
        run.nodes
            .iter()
            .all(|n| { n.items.is_empty() && n.decision.is_none() && n.skip_reason.is_none() })
    );
}

#[test]
fn starting_a_node_over_clears_what_it_decided() {
    let mut state = NodeState::new("n");
    state.status = NodeStatus::Succeeded;
    state.items = vec![WorkItem {
        title: "t".into(),
        description: String::new(),
        paths: vec![],
    }];
    state.decision = Some(NodeDecision {
        choice: "c".into(),
        count: Some(2),
    });
    state.skip_reason = Some("not_chosen".into());
    state.round = 4;
    state.reset();
    assert_eq!(state.round, 5);
    assert!(state.items.is_empty() && state.decision.is_none() && state.skip_reason.is_none());
}
