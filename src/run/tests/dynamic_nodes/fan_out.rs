//! Fan-out and per-item nodes.

use super::*;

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
            max_agent_runs: Some(3),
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
            max_agent_runs: Some(100),
            max_cost_per_task: Some(100.0),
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
