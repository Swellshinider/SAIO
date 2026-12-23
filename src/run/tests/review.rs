//! Review findings, and resuming, shutting down and opening again.

use super::*;

// ---- Review findings ---------------------------------------------------------------

#[test]
fn a_push_that_reaches_the_remote_while_the_run_is_cancelled_is_still_recorded() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let fake = rig.fake.clone();
    fake.vcs.push_hold.store(true, Ordering::SeqCst);

    // The operator approves, and cancels while the push is on its way.
    let push = pending(&rig, &id);
    rig.engine.handle(Msg::Command(Command::Approve(push.id)));
    rig.until(|rig| rig.fake.vcs.push_entered.load(Ordering::SeqCst));
    rig.engine.handle(Msg::Command(Command::Cancel(id.clone())));
    assert_eq!(rig.run(&id).status, RunStatus::Cancelled);
    assert!(!rig.kinds(&id).contains(&EventKind::BranchPushed));

    fake.vcs.push_hold.store(false, Ordering::SeqCst);
    rig.until(|rig| rig.kinds(&id).contains(&EventKind::BranchPushed));
    // It is written down, and the run stays cancelled.
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!(run.node("ship").unwrap().status, NodeStatus::Skipped);
    assert_eq!(
        detail_of(&rig, &id, EventKind::BranchPushed),
        vec![Some("after_stop".to_owned())]
    );
    assert_eq!(fake.vcs.pushes.load(Ordering::SeqCst), 1);
    assert!(fake.vcs.pr_created.lock().unwrap().is_empty());
}

#[test]
fn a_job_told_to_stop_before_its_thread_runs_makes_no_worktree() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let id = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let run = rig.run(&id);
    let job = AgentJob {
        run_id: id.clone(),
        node_id: "a".into(),
        instance: 0,
        round: 1,
        policy: run.tool_policy.clone(),
        prompt: String::new(),
        budget_left_usd: None,
        profile: run.profiles[0].clone(),
        workdir: std::path::PathBuf::new(),
        read_only_root: false,
        timeout_seconds: Some(10),
        cancel: Arc::new(AtomicBool::new(true)),
        asking: false,
        memory: false,
        endpoint: None,
    };
    let tree = TreeSpec {
        run_id: id.clone(),
        name: "a-0".into(),
        branch: Some(format!("saio/{id}/a-0")),
        start: None,
        base: BASE.into(),
        merge: vec![],
    };
    let stopped = AtomicBool::new(true);
    let launch = engine::Launch::Agent {
        job: Box::new(job),
        tree: tree.clone(),
        workspace_mode: WorkspaceMode::GitWorktree,
        file_output: FileOutputPolicy::default(),
        commit: None,
        continuation: None,
    };
    let vcs = rig.fake.vcs_with_policy(&run.tool_policy);
    let outcome = engine::execute(&*rig.fake, &*vcs, launch, &stopped);
    assert!(matches!(outcome, Outcome::Agent(Err(f)) if f.code == "cancelled"));
    let tests = engine::Launch::Tests {
        job: TestJob {
            node_id: "t".into(),
            commands: vec![],
            denied_commands: vec![],
            workdir: std::path::PathBuf::new(),
            timeout_seconds: Some(10),
            cancel: Arc::new(AtomicBool::new(true)),
        },
        tree,
        workspace_mode: WorkspaceMode::GitWorktree,
        denied_paths: vec![],
    };
    let outcome = engine::execute(&*rig.fake, &*vcs, tests, &stopped);
    assert!(matches!(outcome, Outcome::Tests(Err("cancelled"))));
    assert!(rig.fake.vcs.trees.lock().unwrap().is_empty());
    assert!(rig.fake.launched().is_empty());
}

#[test]
fn a_clean_up_that_is_trying_again_gives_up_once_the_run_is_live_again() {
    let mut rig = Rig::new();
    rig.engine.cleanup_pause = Duration::from_millis(1);
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    // Damage the stored run so that starting it fails: it is interrupted, and a clean up starts.
    let mut run = rig.run(&id);
    let profiles = std::mem::take(&mut run.profiles);
    rig.store().save_run(&run).unwrap();
    let fake = rig.fake.clone();
    fake.vcs.remove_hold.store(true, Ordering::SeqCst);
    fake.vcs.leftovers.store(1, Ordering::SeqCst);
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    rig.until(|rig| rig.fake.vcs.wanted.lock().unwrap().len() == 1);

    // The run is resumed while the first try is still under way.
    let mut repaired = rig.run(&id);
    repaired.profiles = profiles;
    rig.store().save_run(&repaired).unwrap();
    rig.engine.handle(Msg::Command(Command::Resume(id.clone())));
    fake.vcs.remove_hold.store(false, Ordering::SeqCst);
    let done = rig.engine.cleanups_done.clone();
    rig.until(|_| done.load(Ordering::SeqCst) == 1);

    // That try reported worktrees left behind, and there was no second one.
    assert_eq!(*fake.vcs.wanted.lock().unwrap(), vec![true]);
    assert_eq!(fake.vcs.removed(), vec![id.clone()]);
    // The resumed run is live, and its agent still runs.
    assert_eq!(rig.run(&id).status, RunStatus::Running);
    rig.engine.handle(Msg::Command(Command::Shutdown));
}

#[test]
fn a_source_control_step_needs_work_before_it_and_no_integration() {
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let make = |nodes: Vec<FlowNode>| {
        let flow = FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes,
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        store.create_flow(flow).unwrap().id
    };
    let alone = make(vec![
        agent("work", &w, &[]),
        plain("ship", NodeKind::SourceControl, &["work"]),
    ]);
    let bare = make(vec![plain("ship", NodeKind::SourceControl, &[])]);
    assert_eq!(
        prepare(store, rig.fake.vcs(), &task.id, &bare).unwrap_err(),
        Error::Validation("node_not_runnable")
    );
    assert!(store.runs().unwrap().is_empty());
    // It joins the work itself.
    assert!(prepare(store, rig.fake.vcs(), &task.id, &alone).is_ok());
    store.interrupt_runs().unwrap();
    // An integration before it stays valid.
    let far = make(vec![
        agent("work", &w, &[]),
        plain("merge", NodeKind::Integration, &["work"]),
        plain("gate", NodeKind::Join, &["merge"]),
        plain("ship", NodeKind::SourceControl, &["gate"]),
    ]);
    assert!(prepare(store, rig.fake.vcs(), &task.id, &far).is_ok());
}

#[test]
fn any_node_id_starts_and_a_safe_one_keeps_its_own_name() {
    use super::super::git::{is_safe_name, tree_name};
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let long = "a".repeat(64);
    let odd = ["..", "-x", "a..b", "a/b", "x.lock", "Publicar PR"];
    for id in ["work", long.as_str()].into_iter().chain(odd) {
        for kind in [
            NodeKind::Agent,
            NodeKind::TestPipeline,
            NodeKind::Integration,
        ] {
            let mut node = plain(id, kind, &[]);
            node.profile_id = (kind == NodeKind::Agent).then(|| w.clone());
            let flow = FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![node],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            };
            let flow = store.create_flow(flow).unwrap();
            let started = prepare(store, rig.fake.vcs(), &task.id, &flow.id);
            assert!(started.is_ok(), "{id} {kind:?} {started:?}");
            store.interrupt_runs().unwrap();
        }
        assert!(is_safe_name(&tree_name(id, 1)), "{id}");
    }
    assert_eq!(tree_name("work", 1), "work-1");
    assert_eq!(tree_name(&long[..62], 1), format!("{}-1", &long[..62]));
    assert_ne!(tree_name("Publicar PR", 0), tree_name("publicar pr", 0));
}

#[test]
fn an_approval_records_its_branch_and_the_event_records_the_action() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let run = rig.run(&id);
    let push = pending(&rig, &id);
    assert_eq!(push.branch.as_deref(), Some(run.branch.as_str()));
    rig.send(Command::Approve(push.id));
    let pr = pending(&rig, &id);
    assert_eq!(pr.action, ApprovalAction::OpenPullRequest);
    assert_eq!(pr.branch.as_deref(), Some(run.branch.as_str()));
    assert_eq!(
        detail_of(&rig, &id, EventKind::ApprovalRequested),
        vec![
            Some("push".to_owned()),
            Some("open_pull_request".to_owned())
        ]
    );

    // An approval that is not about a branch has none.
    let mut other = Rig::new();
    let gate = gated(&mut other, None);
    assert_eq!(pending(&other, &gate).branch, None);
    assert_eq!(
        detail_of(&other, &gate, EventKind::ApprovalRequested),
        vec![Some("gate".to_owned())]
    );

    // A stored approval from before the field existed still reads.
    let old = r#"{"id":"ap-1","run_id":"r","node_id":null,"action":"push","status":"pending",
        "requested_at":"x","expires_at":null,"decided_at":null,"decided_by":null}"#;
    let approval: Approval = serde_json::from_str(old).unwrap();
    assert_eq!(approval.branch, None);
}

#[test]
fn a_failure_that_would_only_repeat_blocks_at_once_and_is_not_retried() {
    for code in [
        "invalid_report",
        "permission_not_enforceable",
        "client_missing",
        "client_unsafe",
        "client_mismatch",
        "command_unsupported",
        "command_denied",
    ] {
        let mut rig = Rig::new();
        let p = worker(rig.store());
        rig.fake.script("a", vec![Step::Fail(code), ok(), ok()]);
        let id = rig.start(vec![retrying(agent("a", &p, &[]), 2)], vec![]);
        let node = rig.node(&id, "a");
        assert_eq!(node.status, NodeStatus::Blocked, "{code}");
        assert_eq!((node.attempts, node.failure.as_deref()), (0, Some(code)));
        assert_eq!(rig.fake.launched(), vec!["a"], "{code}");
    }
    // A bad moment is still tried again.
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "a",
        vec![Step::Fail("timeout"), Step::Fail("client_failed"), ok()],
    );
    let id = rig.start(vec![retrying(agent("a", &p, &[]), 2)], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["a", "a", "a"]);
}

#[test]
fn a_reviewer_that_would_not_give_a_review_report_is_refused_at_start() {
    let rig = Rig::new();
    let store = rig.store();
    let task = store.create_task(task_input("T")).unwrap();
    for role in ["reviewer", "review_synthesizer"] {
        let mut input = agent_input("Rev", role);
        input.output_schema = "ManagerAnalysis.v1".into();
        let profile = store.create_agent(input).unwrap().id;
        let flow = store
            .create_flow(FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![agent("r", &profile, &[])],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap();
        assert_eq!(
            prepare(store, rig.fake.vcs(), &task.id, &flow.id).unwrap_err(),
            Error::Validation("node_not_runnable")
        );
    }
    assert!(store.runs().unwrap().is_empty());
}

// ---- Resuming, shutting down and opening again ---------------------------------

#[test]
fn resume_looks_for_another_active_run_inside_its_transaction() {
    let dir = Scratch::new("resume-race");
    let workspace = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let db = project::db_path(&dir.0);
    let mut rig = Rig::with_store(Store::open(&db).unwrap());
    let p = worker(rig.store());
    let first = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.store().interrupt_runs().unwrap();

    // A start on another connection commits its queued run after the command was sent and
    // before the engine opens its transaction, which is when the engine reads the clock.
    let other = Store::open(&db).unwrap();
    let mut queued = other.run(&first).unwrap();
    queued.id = "run-started-elsewhere".into();
    queued.status = RunStatus::Queued;
    rig.fake
        .on_seconds
        .lock()
        .unwrap()
        .replace(Box::new(move || {
            other.save_run(&queued).unwrap();
        }));
    rig.engine
        .handle(Msg::Command(Command::Resume(first.clone())));
    assert_eq!(rig.failure(), Some("run_active"));
    assert_eq!(rig.run(&first).status, RunStatus::Interrupted);
    assert_eq!(rig.fake.launched(), Vec::<String>::new());
    drop(workspace);
}

#[test]
fn shutdown_does_not_wait_for_ever_on_worktree_removal() {
    let mut rig = Rig::new();
    let id = gated(&mut rig, None);
    rig.engine.remove_wait = Duration::from_millis(50);
    rig.fake.vcs.remove_hold.store(true, Ordering::SeqCst);
    let started = Instant::now();
    rig.engine.handle(Msg::Command(Command::Shutdown));
    // Git is busy and the removal is still held, and the engine has still let go.
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    rig.fake.vcs.remove_hold.store(false, Ordering::SeqCst);
}

#[test]
fn shutdown_gives_stopped_agents_a_moment_to_end_before_it_removes_worktrees() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.stop_grace = Duration::from_secs(5);
    rig.engine.shutdown_waiting(Some(&rig.inbox));
    // The agent saw the stop and ended before the engine went on to remove its worktrees.
    assert_eq!(rig.fake.running.load(Ordering::SeqCst), 0);
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(rig.fake.vcs.removed(), vec![id]);
}

#[test]
fn an_agent_that_will_not_stop_does_not_hold_the_shutdown_for_ever() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Stuck(None)]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.stop_grace = Duration::from_millis(50);
    let started = Instant::now();
    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert!(started.elapsed() < Duration::from_secs(5));
    // Its worktrees are asked for anyway, and whatever stays is swept at the next open.
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(rig.fake.vcs.removed(), vec![id]);
    rig.fake.release.store(true, Ordering::SeqCst);
}
