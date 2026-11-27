//! The dynamic nodes in the engine: fan-out, decisions and the spawn policies, on the fake
//! backend. The pure rules are tested next to the code in `dynamic.rs`.

use super::*;
use crate::run::report;

// ---- Building blocks ---------------------------------------------------------------

fn profile(store: &Store, name: &str, role: &str, schema: &str) -> String {
    let mut input = agent_input(name, role);
    input.limits.max_instances = 4;
    input.output_schema = schema.into();
    store.create_agent(input).unwrap().id
}

fn planner(store: &Store) -> String {
    profile(store, "Pia Planner", "planner", report::PLAN)
}

fn boss(store: &Store) -> String {
    profile(store, "Bo Boss", "orchestrator", report::DECISION)
}

fn spawning(mut node: FlowNode, policy: SpawnPolicy, min: u32, max: u32, cap: u32) -> FlowNode {
    node.spawn = Spawn {
        policy,
        min_instances: min,
        max_instances: max,
        concurrency_cap: cap,
    };
    node
}

/// A plan report with an item per title.
fn plan_of<T: AsRef<str>>(titles: &[T]) -> String {
    let items: Vec<_> = titles
        .iter()
        .map(|t| {
            serde_json::json!({
                "title": t.as_ref(),
                "description": format!("do {}", t.as_ref()),
                "paths": [format!("src/{}.rs", t.as_ref())],
            })
        })
        .collect();
    serde_json::json!({"version": report::PLAN, "summary": "PLAN-SUMMARY", "items": items})
        .to_string()
}

fn titles(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i}")).collect()
}

fn decision_of(choice: &str, count: u32) -> String {
    serde_json::json!({
        "version": report::DECISION, "choice": choice, "count": count, "reason": "why"
    })
    .to_string()
}

/// `plan` -> `fan` -> `each`, which runs once per item and at most four at a time.
fn fan_flow(rig: &Rig) -> Vec<FlowNode> {
    let (p, w) = (planner(rig.store()), worker(rig.store()));
    vec![
        agent("plan", &p, &[]),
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

fn decide(options: &[&str], deps: &[&str]) -> FlowNode {
    let mut node = plain("decide", NodeKind::OrchestratorDecision, deps);
    node.config.options = options.iter().map(|o| (*o).to_owned()).collect();
    node
}

/// `boss` -> `decide` (small or big) -> a conditional node for each option.
fn choice_flow(rig: &Rig) -> Vec<FlowNode> {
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
    vec![
        agent("boss", &b, &[]),
        decide(&["small", "big"], &["boss"]),
        conditional("small"),
        conditional("big"),
    ]
}

/// A run's roomy budget, for flows that start many agents.
fn roomy(rig: &Rig) {
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: 100,
            ..Budget::default()
        })
        .unwrap();
}

fn count(rig: &Rig, node: &str) -> usize {
    rig.fake.launched().iter().filter(|n| *n == node).count()
}

// ---- Fan-out and per-item nodes ------------------------------------------------------

#[test]
fn every_item_of_the_plan_goes_to_its_own_instance_which_is_told_only_that_item() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    let names = ["ALPHA", "BETA", "GAMMA"];
    rig.fake.script("plan", vec![reporting(&plan_of(&names))]);
    let id = rig.start(flow, vec![]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.nodes.len(), 3, "no node is added at run time");
    let fan = run.node("fan").unwrap();
    assert_eq!(fan.status, NodeStatus::Succeeded);
    let recorded: Vec<&str> = fan.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(recorded, names);
    assert_eq!(fan.items[0].paths, ["src/ALPHA.rs"]);
    let each = run.node("each").unwrap();
    assert_eq!((each.instances, each.launched, each.finished), (3, 3, 3));
    assert_eq!(run.totals.agent_runs, 4, "the planner and one per item");

    let prompts = prompts_of(&rig, "each");
    assert_eq!(prompts.len(), 3);
    for prompt in &prompts {
        let seen: Vec<_> = names.iter().filter(|n| prompt.contains(**n)).collect();
        assert_eq!(seen.len(), 1, "one item and no other:\n{prompt}");
        assert!(prompt.contains("# Your plan item") && prompt.contains("split into 3 items"));
        // The planner's report, which holds every item, is not in it.
        assert!(!prompt.contains("PLAN-SUMMARY"), "{prompt}");
        assert!(!prompt.contains("# Reports of earlier steps"), "{prompt}");
    }
    for name in names {
        assert_eq!(prompts.iter().filter(|p| p.contains(name)).count(), 1);
    }
    for place in 1..=3 {
        let marker = format!("-----BEGIN PLAN ITEM {place} ");
        assert_eq!(prompts.iter().filter(|p| p.contains(&marker)).count(), 1);
    }
    assert!(!prompts_of(&rig, "plan")[0].contains("Your plan item"));
}

#[test]
fn a_plan_of_one_item_runs_one_instance() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["SOLO"]))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.node("each").unwrap().instances, 1);
    assert_eq!(count(&rig, "each"), 1);
}

#[test]
fn a_plan_that_cannot_be_fanned_out_blocks_the_fan_out_with_its_code() {
    let cases = [
        (Some(plan_of::<String>(&[])), "empty_plan"),
        (
            Some(plan_of(&titles("T", MAX_PLAN_ITEMS + 1))),
            "too_many_items",
        ),
        (Some("{\"nope\":1}".to_owned()), "invalid_report"),
        (None, "invalid_report"),
    ];
    for (plan, code) in cases {
        let mut rig = Rig::new();
        let flow = fan_flow(&rig);
        rig.fake
            .script("plan", vec![plan.map_or_else(ok, |text| reporting(&text))]);
        let id = rig.start(flow, vec![]);
        let run = rig.run(&id);
        assert_eq!(run.status, RunStatus::AwaitingApproval, "{code}");
        let fan = run.node("fan").unwrap();
        assert_eq!(
            (fan.status, fan.failure.as_deref()),
            (NodeStatus::Blocked, Some(code))
        );
        assert!(fan.items.is_empty());
        assert_eq!(run.node("each").unwrap().status, NodeStatus::Pending);
        assert_eq!(rig.fake.launched(), vec!["plan"], "{code}");
        assert!(rig.kinds(&id).contains(&EventKind::NodeBlocked));
        assert_eq!(rig.task().status, TaskStatus::Blocked);
    }
}

#[test]
fn the_most_items_a_fan_out_records_still_fit() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake.script(
        "plan",
        vec![reporting(&plan_of(&titles("T", MAX_PLAN_ITEMS)))],
    );
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.node("fan").unwrap().items.len(), MAX_PLAN_ITEMS);
    // More than the per-item node can run: it is blocked, not cut down to its maximum.
    let each = run.node("each").unwrap();
    assert_eq!(
        (each.status, each.failure.as_deref()),
        (NodeStatus::Blocked, Some("too_many_items"))
    );
}

#[test]
fn more_items_than_the_node_can_run_block_it_before_any_agent_starts() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("T", 5)))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(run.node("fan").unwrap().items.len(), 5);
    let each = run.node("each").unwrap();
    assert_eq!(
        (each.status, each.failure.as_deref(), each.instances),
        (NodeStatus::Blocked, Some("too_many_items"), 0)
    );
    assert_eq!(rig.fake.launched(), vec!["plan"]);
    assert_eq!(run.totals.agent_runs, 1);
    // A retry plans again (see the tests of retrying below), and here the planner says the same.
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("T", 5)))]);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "each".into(),
    });
    let again = rig.node(&id, "each");
    assert_eq!(
        (again.status, again.failure.as_deref()),
        (NodeStatus::Blocked, Some("too_many_items"))
    );
    assert_eq!(rig.fake.launched(), vec!["plan", "plan"]);
}

#[test]
fn a_fan_out_the_operator_skipped_leaves_the_per_item_node_without_items() {
    let mut rig = Rig::new();
    let mut flow = fan_flow(&rig);
    flow[1].on_failure.action = FailureAction::AwaitDecision;
    rig.fake
        .script("plan", vec![reporting(&plan_of::<String>(&[]))]);
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.node(&id, "fan").failure.as_deref(), Some("empty_plan"));
    rig.send(Command::Skip {
        run: id.clone(),
        node: "fan".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.node("fan").unwrap().status, NodeStatus::Skipped);
    let each = run.node("each").unwrap();
    assert_eq!(
        (each.status, each.failure.as_deref()),
        (NodeStatus::Blocked, Some("no_plan_items"))
    );
    assert_eq!(rig.fake.launched(), vec!["plan"]);
}

#[test]
fn per_item_instances_run_in_waves_under_the_nodes_concurrency_cap() {
    let mut rig = Rig::new();
    let mut flow = fan_flow(&rig);
    flow[2].spawn.concurrency_cap = 2;
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("W", 4)))]);
    // The first two wait for each other, so they do overlap, and a third never joins them.
    rig.fake
        .script("each", (0..4).map(|_| Step::Meet(2)).collect());
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.most_running.load(Ordering::SeqCst), 2);
    assert_eq!(count(&rig, "each"), 4);
}

#[test]
fn per_item_instances_count_against_the_run_limit_and_the_run_fails_when_it_is_spent() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: 3,
            ..Budget::default()
        })
        .unwrap();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("B", 4)))]);
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    // The planner and two instances were allowed, the other two never started.
    assert_eq!(count(&rig, "each"), 2);
    assert_eq!(run.totals.agent_runs, 3);
}

#[test]
fn many_instances_spend_the_budget_like_any_others() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("C", 4)))]);
    rig.fake
        .script("each", (0..4).map(|_| spent(2.0, 1000)).collect::<Vec<_>>());
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: 100,
            max_cost_per_task: 100.0,
            ..Budget::default()
        })
        .unwrap();
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(
        (run.totals.cost_usd - 8.0).abs() < 1e-9,
        "{}",
        run.totals.cost_usd
    );
    assert_eq!(run.totals.tokens, 4000);
}

#[test]
fn a_failed_instance_blocks_the_node_and_keeps_what_it_spent() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("F", 3)))]);
    rig.fake.script(
        "each",
        vec![Step::FailSpent("client_failed", 0.5, 10), ok(), ok()],
    );
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    let each = run.node("each").unwrap();
    assert_eq!(
        (each.status, each.failure.as_deref(), each.finished),
        (NodeStatus::Blocked, Some("client_failed"), 3)
    );
    assert!((run.totals.cost_usd - 0.5).abs() < 1e-9);
    assert_eq!(run.totals.tokens, 10);
}

#[test]
fn a_failing_per_item_node_is_retried_whole_with_the_same_items() {
    let mut rig = Rig::new();
    let mut flow = fan_flow(&rig);
    flow[2] = retrying(flow[2].clone(), 1);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["R0", "R1", "R2"]))]);
    rig.fake.script(
        "each",
        vec![Step::Fail("client_failed"), ok(), ok(), ok(), ok(), ok()],
    );
    let id = rig.start(flow, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let each = run.node("each").unwrap();
    assert_eq!((each.attempts, each.instances, each.finished), (1, 3, 3));
    assert_eq!(count(&rig, "each"), 6, "three, then all three again");
    assert_eq!(count(&rig, "plan"), 1, "the fan-out is not planned again");
    // Every round told each item to exactly one instance.
    let prompts = prompts_of(&rig, "each");
    for name in ["R0", "R1", "R2"] {
        assert_eq!(
            prompts.iter().filter(|p| p.contains(name)).count(),
            2,
            "{name}"
        );
    }
}

#[test]
fn manual_mode_asks_once_for_a_per_item_node_and_not_for_the_fan_out() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("M", 3)))]);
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
    assert_eq!(asked, ["plan", "each"]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(count(&rig, "each"), 3);
}

#[test]
fn cancelling_stops_every_instance_of_a_per_item_node() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("H", 3)))]);
    rig.fake
        .script("each", vec![Step::Hang, Step::Hang, Step::Hang]);
    let id = rig.prepare(flow, vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 4);
    rig.send(Command::Cancel(id.clone()));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!(count(&rig, "each"), 3);
    assert!(
        rig.fake
            .cancels
            .lock()
            .unwrap()
            .iter()
            .skip(1)
            .all(|c| c.load(Ordering::SeqCst))
    );
}

#[test]
fn an_interrupted_run_keeps_the_items_and_resumes_only_what_did_not_finish() {
    let mut rig = Rig::new();
    let flow = fan_flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["I0", "I1", "I2"]))]);
    rig.fake
        .script("each", vec![Step::Hang, Step::Hang, Step::Hang]);
    let id = rig.prepare(flow, vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 4);
    rig.engine.handle(Msg::Command(Command::Shutdown));

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Interrupted);
    assert_eq!(run.node("fan").unwrap().items.len(), 3, "kept");
    assert_eq!(run.node("fan").unwrap().status, NodeStatus::Succeeded);
    let each = run.node("each").unwrap();
    assert_eq!((each.status, each.instances), (NodeStatus::Pending, 0));

    rig.send(Command::Resume(id.clone()));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(count(&rig, "plan"), 1, "the plan is not made again");
    assert_eq!(count(&rig, "each"), 6);
    assert_eq!(run.node("each").unwrap().instances, 3);
}

#[test]
fn a_rework_resets_the_plan_and_the_next_one_is_fanned_out_again() {
    let mut rig = Rig::new();
    roomy(&rig);
    let (p, w, r) = (
        planner(rig.store()),
        worker(rig.store()),
        profile(rig.store(), "Rex", "reviewer", report::REVIEW),
    );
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
        agent("review", &r, &["each"]),
    ];
    rig.fake.script(
        "plan",
        vec![
            reporting(&plan_of(&["A0", "A1"])),
            reporting(&plan_of(&["B0", "B1", "B2"])),
        ],
    );
    rig.fake.script(
        "review",
        vec![
            asking(&[("src/a.rs", "FIX-THE-THING")]),
            verdict(Verdict::Approved),
        ],
    );
    let id = rig.start(flow, vec![rework("review", "plan", 1)]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.rework_loops, vec![1]);
    let fan = run.node("fan").unwrap();
    let recorded: Vec<&str> = fan.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(recorded, ["B0", "B1", "B2"], "recomputed from the new plan");
    assert_eq!(run.node("each").unwrap().instances, 3);
    assert_eq!(count(&rig, "each"), 5);

    let prompts = prompts_of(&rig, "each");
    let (first, second): (Vec<_>, Vec<_>) = prompts
        .iter()
        .partition(|p| p.contains("A0") || p.contains("A1"));
    assert_eq!((first.len(), second.len()), (2, 3));
    // What the reviewer asked for reaches the instances that run again, and not the first ones.
    assert!(second.iter().all(|p| p.contains("FIX-THE-THING")));
    assert!(first.iter().all(|p| !p.contains("FIX-THE-THING")));
    // Each of them still knows only its own item.
    assert!(second.iter().all(|p| {
        ["B0", "B1", "B2"]
            .iter()
            .filter(|t| p.contains(**t))
            .count()
            == 1
    }));
}

#[test]
fn a_rework_after_the_fan_out_keeps_its_items_and_runs_the_instances_again() {
    let mut rig = Rig::new();
    roomy(&rig);
    let r = profile(rig.store(), "Rex", "reviewer", report::REVIEW);
    let mut flow = fan_flow(&rig);
    flow.push(agent("review", &r, &["each"]));
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["K0", "K1"]))]);
    rig.fake.script(
        "review",
        vec![asking(&[("", "AGAIN")]), verdict(Verdict::Approved)],
    );
    let id = rig.start(flow, vec![rework("review", "each", 1)]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(count(&rig, "plan"), 1);
    assert_eq!(count(&rig, "each"), 4);
    assert_eq!(run.node("fan").unwrap().items.len(), 2);
    assert_eq!(
        run.node("fan").unwrap().round,
        0,
        "the fan-out was not reset"
    );
}

#[test]
fn integration_merges_the_instances_of_a_per_item_node_in_item_order() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), writer(rig.store()));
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
        plain("merge", NodeKind::Integration, &["each"]),
    ];
    rig.fake
        .script("plan", vec![reporting(&plan_of(&titles("G", 3)))]);
    let id = rig.start(flow, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let merge = rig.fake.vcs.tree("merge-0");
    assert_eq!(
        merge.merge,
        (0..3)
            .map(|n| format!("saio/{id}/each-{n}"))
            .collect::<Vec<_>>()
    );
    // Each instance has a worktree and a branch of its own.
    for n in 0..3 {
        let tree = rig.fake.vcs.tree(&format!("each-{n}"));
        assert_eq!(tree.branch, Some(format!("saio/{id}/each-{n}")));
    }
}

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
