//! Approvals, the budget, cancelling and recovering, and the engine thread.

use super::*;

// ---- Approvals ---------------------------------------------------------------

pub(super) fn pending(rig: &Rig, run: &str) -> Approval {
    rig.store()
        .approvals(run)
        .unwrap()
        .into_iter()
        .find(|a| a.status == ApprovalStatus::Pending)
        .expect("a pending approval")
}

pub(super) fn gated(rig: &mut Rig, expiry_hours: Option<u32>) -> String {
    let p = worker(rig.store());
    let mut gate = plain("gate", NodeKind::HumanApproval, &["a"]);
    gate.config.expiry_hours = expiry_hours;
    rig.start(
        vec![agent("a", &p, &[]), gate, agent("b", &p, &["gate"])],
        vec![],
    )
}

#[test]
fn a_gate_holds_the_run_until_the_operator_approves_once() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.fake.launched(), vec!["a"], "b waits for the gate");

    let approval = pending(&rig, &id);
    assert_eq!(approval.action, ApprovalAction::Gate);
    rig.send(Command::Approve(approval.id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let decided = rig.store().approval(&approval.id).unwrap();
    assert_eq!(decided.status, ApprovalStatus::Approved);
    assert!(decided.decided_by.is_some() && decided.decided_at.is_some());

    rig.send(Command::Approve(approval.id));
    assert_eq!(rig.failure(), Some("approval_decided"));
}

#[test]
fn a_rejected_gate_blocks_the_node() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    let approval = pending(&rig, &id);
    rig.send(Command::Reject(approval.id));
    let gate = rig.node(&id, "gate");
    assert_eq!(gate.status, NodeStatus::Blocked);
    assert_eq!(gate.failure.as_deref(), Some("approval_rejected"));
    assert_eq!(rig.fake.launched(), vec!["a"]);

    // Retrying asks again.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "gate".into(),
    });
    assert_eq!(rig.node(&id, "gate").status, NodeStatus::AwaitingApproval);
    assert_ne!(pending(&rig, &id).status, ApprovalStatus::Approved);
}

#[test]
fn an_approval_that_passed_its_expiry_counts_as_rejected() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, Some(1));
    let mut approval = pending(&rig, &id);
    assert!(approval.expires_at.is_some());

    // Time passes: a tick notices.
    approval.expires_at = Some("2000-01-01T00:00:00Z".into());
    rig.store().save_approval(&approval).unwrap();
    rig.tick();
    let gate = rig.node(&id, "gate");
    assert_eq!(gate.status, NodeStatus::Blocked);
    assert_eq!(gate.failure.as_deref(), Some("approval_expired"));
    assert_eq!(
        rig.store().approval(&approval.id).unwrap().status,
        ApprovalStatus::Expired
    );
    assert!(rig.kinds(&id).contains(&EventKind::ApprovalExpired));

    // Approving one that expired before the tick is refused and expires it.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "gate".into(),
    });
    let mut again = pending(&rig, &id);
    again.expires_at = Some("2000-01-01T00:00:00Z".into());
    rig.store().save_approval(&again).unwrap();
    rig.send(Command::Approve(again.id.clone()));
    assert_eq!(rig.failure(), Some("approval_expired"));
    assert_eq!(
        rig.store().approval(&again.id).unwrap().status,
        ApprovalStatus::Expired
    );
}

#[test]
fn manual_mode_asks_before_every_agent_and_asks_again_after_rework() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let settings = FlowSettings {
        mode: FlowMode::Manual,
        ..FlowSettings::default()
    };
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let id = rig.start_with(
        vec![agent("work", &p, &[]), agent("review", &p, &["work"])],
        vec![rework("review", "work", 1)],
        settings,
    );
    let mut approvals = 0;
    while rig.run(&id).status == RunStatus::AwaitingApproval {
        let approval = pending(&rig, &id);
        assert_eq!(approval.action, ApprovalAction::StartNode);
        approvals += 1;
        rig.send(Command::Approve(approval.id));
    }
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(approvals, 4, "work, review, work again, review again");
}

#[test]
fn only_nodes_that_need_approval_ask_in_recommended_mode() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut careful = agent("b", &p, &["a"]);
    careful.approval_required = true;
    let id = rig.start(vec![agent("a", &p, &[]), careful], vec![]);
    assert_eq!(rig.fake.launched(), vec!["a"]);
    rig.send(Command::Approve(pending(&rig, &id).id));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

// ---- Budget ------------------------------------------------------------------

pub(super) fn chain(rig: &Rig) -> Vec<FlowNode> {
    let p = worker(rig.store());
    vec![agent("a", &p, &[]), agent("b", &p, &["a"])]
}

#[test]
fn spending_the_budget_stops_the_run() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: Some(5.0),
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(6.0, 10)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(run.node("b").unwrap().status, NodeStatus::Skipped);
    assert_eq!(rig.fake.launched(), vec!["a"]);
    assert_eq!(rig.task().status, TaskStatus::Blocked);
    assert!(rig.kinds(&id).contains(&EventKind::BudgetExceeded));
}

#[test]
fn what_a_failed_attempt_spent_counts_and_a_retry_can_cross_the_limit() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: Some(10.0),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script(
        "a",
        vec![Step::FailSpent("crashed", 6.0, 100), spent(5.0, 1)],
    );
    let id = rig.start(
        vec![retrying(agent("a", &p, &[]), 1), agent("b", &p, &["a"])],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(rig.fake.launched(), vec!["a", "a"]);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(run.totals.cost_usd, 11.0);
    assert_eq!(run.totals.tokens, 101);
}

#[test]
fn a_failure_that_blocks_a_node_still_charges_the_run() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("a", vec![Step::FailSpent("invalid_report", 3.0, 40)]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let run = rig.run(&id);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Blocked);
    assert_eq!((run.totals.cost_usd, run.totals.tokens), (3.0, 40));
    // A failure that does not know what it spent adds nothing, and a bad number nothing either.
    rig.fake
        .script("a", vec![Step::FailSpent("x", f64::NAN, 0)]);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "a".into(),
    });
    assert_eq!(rig.run(&id).totals.cost_usd, 3.0);
}

#[test]
fn an_agent_stopped_with_its_run_still_charges_what_it_spent() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::HangSpent(2.5, 7)]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.send(Command::Cancel(id.clone()));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!((run.totals.cost_usd, run.totals.tokens), (2.5, 7));
}

#[test]
fn the_flow_budget_can_only_tighten_the_project_budget() {
    let mut rig = Rig::new();
    rig.fake.script("a", vec![spent(1.5, 0)]);
    let nodes = chain(&rig);
    let settings = FlowSettings {
        budget_usd: Some(1.0),
        ..FlowSettings::default()
    };
    let id = rig.start_with(nodes, vec![], settings);
    assert_eq!(rig.run(&id).cause.as_deref(), Some("budget_exceeded"));
}

#[test]
fn a_client_that_reports_no_cost_is_counted_by_runs_only() {
    let mut rig = Rig::new();
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    let totals = rig.run(&id).totals;
    assert_eq!(
        (totals.cost_usd, totals.tokens, totals.agent_runs),
        (0.0, 0, 2)
    );
}

#[test]
fn the_number_of_agent_runs_is_a_hard_limit_at_launch() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: Some(1),
            ..Budget::default()
        })
        .unwrap();
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(
        rig.fake.launched(),
        vec!["a"],
        "the one allowed run completed"
    );
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Succeeded);
}

#[test]
fn the_threshold_warns_once_and_the_run_continues() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: Some(100),
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let warnings = rig
        .kinds(&id)
        .iter()
        .filter(|k| **k == EventKind::BudgetWarning)
        .count();
    assert_eq!(warnings, 1);
}

#[test]
fn the_threshold_can_hold_the_run_for_the_operator() {
    let budget = Budget {
        max_total_tokens: Some(100),
        on_threshold: BudgetAction::PauseForApproval,
        ..Budget::default()
    };

    let mut rig = Rig::new();
    rig.store().save_budget(&budget).unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(
        rig.fake.launched(),
        vec!["a"],
        "no new node starts while held"
    );
    let approval = pending(&rig, &id);
    assert_eq!(approval.action, ApprovalAction::Budget);
    rig.send(Command::Approve(approval.id));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);

    let mut rig = Rig::new();
    rig.store().save_budget(&budget).unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    rig.send(Command::Reject(pending(&rig, &id).id));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_stopped"));
}

#[test]
fn the_threshold_can_stop_the_run() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: Some(100),
            on_threshold: BudgetAction::Stop,
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).cause.as_deref(), Some("budget_stopped"));
}

#[test]
fn running_out_of_time_stops_the_agents() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_runtime_minutes: Some(60),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    assert_eq!(rig.engine.in_flight(), 1);

    rig.until(|rig| rig.fake.started() == 1);
    rig.fake.clock.store(60 * 60, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Failed);
    assert_eq!(rig.engine.stopping(), 1);
    rig.pump();
    assert_eq!(rig.engine.in_flight(), 0);
    rig.until(|rig| rig.fake.started() == 1);
    assert!(rig.fake.cancels.lock().unwrap()[0].load(Ordering::SeqCst));
}

#[test]
fn waiting_for_the_operator_does_not_use_up_the_runtime() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    rig.fake.clock.store(10 * 3600, Ordering::SeqCst);
    rig.tick();
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(run.totals.runtime_seconds, 0);
}

// ---- Cancelling, interrupting, recovering ---------------------------------------------

#[test]
fn cancelling_stops_the_agents_and_ignores_their_late_results() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(
        vec![agent("a", &p, &[]), agent("b", &p, &["a"])],
        vec![],
        FlowSettings::default(),
    );
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    assert_eq!(rig.engine.in_flight(), 1);

    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.handle(Msg::Command(Command::Cancel(id.clone())));
    assert_eq!(rig.engine.stopping(), 1, "listed until the process ends");
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert!(run.nodes.iter().all(|n| n.status == NodeStatus::Skipped));
    assert_eq!(rig.kinds(&id).last(), Some(&EventKind::RunCancelled));

    // The stopped agent reports back after the cancel. It changes nothing.
    let late = rig.inbox.recv_timeout(Duration::from_secs(5)).unwrap();
    rig.engine.handle(late);
    assert_eq!(rig.engine.in_flight(), 0);
    assert_eq!(rig.run(&id), run);
    assert_eq!(rig.fake.launched(), vec!["a"]);

    // Cancelling again, or starting it, is refused.
    rig.send(Command::Cancel(id.clone()));
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(Command::Begin(id));
    assert_eq!(rig.failure(), Some("invalid_state"));
}

#[test]
fn shutting_down_interrupts_the_run_and_stops_the_agents() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    assert_eq!(rig.engine.in_flight(), 0);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Interrupted);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Pending);
    rig.until(|rig| rig.fake.started() == 1);
    assert!(rig.fake.cancels.lock().unwrap()[0].load(Ordering::SeqCst));
}

#[test]
fn an_interrupted_run_resumes_after_a_restart_without_repeating_finished_nodes() {
    let dir = Scratch::new("run");
    let workspace = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let db = project::db_path(&dir.0);

    // First process: `a` finishes, `b` is still running when the app dies.
    let mut rig = Rig::with_store(Store::open(&db).unwrap());
    let p = worker(rig.store());
    rig.fake.script("b", vec![Step::Hang]);
    let id = rig.prepare(
        vec![agent("a", &p, &[]), agent("b", &p, &["a"])],
        vec![],
        FlowSettings::default(),
    );
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.run(&id).node("a").unwrap().status == NodeStatus::Succeeded);
    rig.until(|rig| rig.fake.launched().len() == 2);
    drop(rig);
    drop(workspace);

    // Second process: opening the project finds the run cut short.
    let workspace = project::tests::open_when_free(&dir.0);
    let run = workspace.store.run(&id).unwrap();
    assert_eq!(run.status, RunStatus::Interrupted);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(run.node("b").unwrap().status, NodeStatus::Pending);
    assert!(workspace.store.active_run().unwrap().is_none());

    let mut rig = Rig::with_store(Store::open(&db).unwrap());
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["b"], "a is not run again");
    assert!(rig.kinds(&id).contains(&EventKind::RunResumed));
}

#[test]
fn a_run_cannot_resume_while_another_is_active() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let first = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.store().interrupt_runs().unwrap();
    assert_eq!(rig.run(&first).status, RunStatus::Interrupted);
    let second = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());

    rig.send(Command::Resume(first));
    assert_eq!(rig.failure(), Some("run_active"));
    assert_eq!(rig.run(&second).status, RunStatus::Queued);
}

#[test]
fn open_approvals_are_withdrawn_when_a_run_is_interrupted() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    let approval = pending(&rig, &id);
    rig.store().interrupt_runs().unwrap();
    assert_eq!(
        rig.store().approval(&approval.id).unwrap().status,
        ApprovalStatus::Withdrawn
    );
    assert_eq!(rig.node(&id, "gate").status, NodeStatus::Pending);

    // Resuming asks again.
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_ne!(pending(&rig, &id).id, approval.id);
}

// ---- The engine thread ---------------------------------------------------------

#[test]
fn the_runner_thread_runs_a_workflow_and_stops_on_drop() {
    let dir = Scratch::new("thread");
    let workspace = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let store = &workspace.store;
    let p = worker(store);
    let task = store.create_task(task_input("T")).unwrap();
    let flow = store
        .create_flow(FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes: vec![agent("a", &p, &[]), agent("b", &p, &["a"])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let fake = Arc::new(Fake::default());
    let run = prepare(store, fake.vcs(), &task.id, &flow.id).unwrap();

    let runner = Runner::spawn(&project::db_path(&dir.0), &fake::ready_app_db(&dir), fake).unwrap();
    runner.send(Command::Begin(run.id.clone()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while store.run(&run.id).unwrap().status != RunStatus::Succeeded {
        assert!(Instant::now() < deadline, "the run never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        runner
            .notices()
            .any(|n| matches!(n, Notice::Changed(id) if id == run.id))
    );
    drop(runner);
}

/// Replaces an approval with a record this version cannot read.
fn damage(rig: &Rig, run: &str, approval: &str) {
    let broken = serde_json::json!({ "run_id": run });
    rig.store()
        .put(crate::store::APPROVAL, approval, &broken)
        .unwrap();
}

#[test]
fn a_gate_whose_approval_cannot_be_read_fails_the_run_and_stays_shut() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    let approval = pending(&rig, &id);
    damage(&rig, &id, &approval.id);
    rig.tick();
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.cause.as_deref(), Some("approval_unreadable"));
    assert_eq!(rig.fake.launched(), vec!["a"]);
}

#[test]
fn an_unreadable_approval_does_not_stop_a_run_from_being_interrupted_and_resumed() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    let approval = pending(&rig, &id);
    damage(&rig, &id, &approval.id);
    assert_eq!(rig.store().interrupt_runs().unwrap(), vec![id.clone()]);

    // The gate is asked again, and the record left behind holds nothing up.
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.node(&id, "gate").status, NodeStatus::AwaitingApproval);
}
