//! Regressions found in review.

use super::*;

// ---- Regressions found in review ----------------------------------------------

#[test]
fn a_denied_command_never_reaches_the_event_trail() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            pipeline(
                "tests",
                &["a"],
                &["sudo curl -H 'Authorization: Bearer sk-secret' x"],
            ),
        ],
        vec![],
    );
    let events = rig.store().events(&id).unwrap();
    assert!(events.iter().all(|e| {
        e.detail
            .as_deref()
            .is_none_or(|d| !d.contains("sk-secret") && !d.contains("sudo"))
    }));
    let failed = events
        .iter()
        .find(|e| e.kind == EventKind::NodeFailed)
        .unwrap();
    assert_eq!(
        failed.detail.as_deref(),
        Some("0"),
        "the position of the command"
    );
}

#[test]
fn a_late_result_of_a_cancelled_run_does_not_disturb_the_next_run() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_runtime_minutes: Some(60),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang, Step::Hang]);
    let first = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine
        .handle(Msg::Command(Command::Begin(first.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.handle(Msg::Command(Command::Cancel(first)));
    let second = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine
        .handle(Msg::Command(Command::Begin(second.clone())));

    // The first run's agent ends now, after the second run started.
    let late = rig.inbox.recv_timeout(Duration::from_secs(5)).unwrap();
    rig.engine.handle(late);

    // The second run still has its clock: the runtime budget stops it.
    rig.fake.clock.store(60 * 60, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    let run = rig.run(&second);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
}

#[test]
fn a_budget_hold_is_raised_again_when_an_interrupted_run_resumes() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: Some(100),
            on_threshold: BudgetAction::PauseForApproval,
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    let held = pending(&rig, &id);
    assert_eq!(held.action, ApprovalAction::Budget);

    rig.send(Command::Shutdown);
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(
        rig.store().approval(&held.id).unwrap().status,
        ApprovalStatus::Withdrawn
    );
    assert!(rig.kinds(&id).contains(&EventKind::ApprovalWithdrawn));

    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(
        rig.fake.launched(),
        vec!["a"],
        "b still waits for the operator"
    );
    let again = pending(&rig, &id);
    assert_ne!(again.id, held.id);
    rig.send(Command::Approve(again.id));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn the_last_node_going_over_budget_does_not_fail_a_finished_run() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: Some(5.0),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script("a", vec![spent(6.0, 0)]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
}

#[test]
fn a_budget_hold_raised_by_the_last_node_leaves_no_open_approval() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: Some(100),
            on_threshold: BudgetAction::PauseForApproval,
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(run.budget_approval.is_none());
    assert!(
        rig.store()
            .approvals(&id)
            .unwrap()
            .iter()
            .all(|a| a.status != ApprovalStatus::Pending)
    );
}

#[test]
fn the_run_limit_waits_for_running_agents_and_then_refuses_the_next() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: Some(1),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    // Two independent nodes: `b` is refused, and `a` must still finish.
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &[])], vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(run.node("b").unwrap().status, NodeStatus::Skipped);
    assert_eq!(rig.fake.launched(), vec!["a"]);
}

#[test]
fn a_failure_while_applying_an_update_leaves_nothing_half_done() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    // Damage the stored run so starting its agent fails after the run was marked started.
    let mut run = rig.run(&id);
    run.profiles.clear();
    rig.store().save_run(&run).unwrap();

    rig.send(Command::Begin(id.clone()));
    assert_eq!(rig.failure(), Some("flow_invalid"));
    assert!(
        rig.fake.launched().is_empty(),
        "no agent starts for a rolled back update"
    );
    assert_eq!(rig.engine.in_flight(), 0);
    // Nothing of the failed update was stored, and the run can be resumed.
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(
        rig.kinds(&id),
        vec![EventKind::RunCreated, EventKind::RunInterrupted]
    );
}

#[test]
fn an_agent_that_never_reports_is_timed_out_by_the_engine() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let mut node = agent("a", &p, &[]);
    node.timeout_seconds = Some(10);
    let id = rig.prepare(vec![node], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));

    rig.until(|rig| rig.fake.started() == 1);
    rig.fake.clock.store(14, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    assert_eq!(
        rig.node(&id, "a").status,
        NodeStatus::Running,
        "within the grace"
    );

    rig.fake.clock.store(15, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    let node = rig.node(&id, "a");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("timeout"));
    rig.until(|rig| rig.fake.started() == 1);
    assert!(rig.fake.cancels.lock().unwrap()[0].load(Ordering::SeqCst));
    assert_eq!(rig.engine.in_flight(), 0);
}

#[test]
fn a_job_that_ignores_a_stop_is_given_up_on_after_the_grace() {
    let mut rig = Rig::new();
    let mut input = agent_input("Worker", "worker");
    input.limits.max_runtime_seconds = None;
    let profile = rig.store().create_agent(input).unwrap();
    let mut node = agent("a", &profile.id, &[]);
    node.timeout_seconds = None;
    rig.fake.script("a", vec![Step::Stuck(Some(0.375))]);
    let id = rig.prepare(vec![node], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.handle(Msg::Command(Command::Cancel(id.clone())));
    assert_eq!(
        rig.engine.stopping(),
        1,
        "still counted: the process exists"
    );

    rig.fake.clock.store(5, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    assert_eq!(rig.engine.in_flight(), 0);
    rig.fake.release.store(true, Ordering::SeqCst);
    rig.until(|rig| rig.run(&id).totals.cost_usd == 0.375);
}

#[test]
fn a_test_that_could_not_run_follows_the_failure_action_unlike_one_that_failed() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script_tests("tests", vec![Err("timeout"), Ok(true)]);
    let tests = retrying(pipeline("tests", &["a"], &["cargo test"]), 1);
    let id = rig.start(vec![agent("a", &p, &[]), tests], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.tested.lock().unwrap().len(), 2);
}

#[test]
fn rework_uses_the_next_edge_when_one_is_used_up_and_blocks_when_all_are() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
        ],
    );
    let flow = vec![agent("work", &p, &[]), agent("review", &p, &["work"])];
    let id = rig.start(
        flow,
        vec![rework("review", "work", 1), rework("review", "work", 1)],
    );
    let run = rig.run(&id);
    assert_eq!(run.rework_loops, vec![1, 1]);
    assert_eq!(
        run.node("review").unwrap().failure.as_deref(),
        Some("rework_exhausted")
    );
    assert_eq!(rig.fake.launched().len(), 6);
}

#[test]
fn an_interrupted_node_keeps_the_retries_it_already_used() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("a", vec![Step::Fail("crashed"), Step::Hang]);
    let id = rig.prepare(
        vec![retrying(agent("a", &p, &[]), 2)],
        vec![],
        FlowSettings::default(),
    );
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.launched().len() == 2);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    let node = rig.node(&id, "a");
    assert_eq!((node.status, node.attempts), (NodeStatus::Pending, 1));
}
