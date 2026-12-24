//! Bloco A tests: taskless runs, non-Git DirectorySnapshot workspaces, file output policies and
//! conflicts, legacy deserialization, multi-run concurrency limits, persistent FIFO queue and
//! reopen safety.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::model::{
    FileConflictResolution, FileOutputPolicy, FileWriteStatus, ProjectWorkflowBinding, QueueState,
    QueuedTaskSource, RunQueueEntry, RunTriggerKind, RunTriggerMeta, WorkspaceMode,
};
use crate::project::{self, CreateRequest};
use crate::run::workspace;
use crate::store::SearchOptions;

pub(super) struct RootedFake {
    pub(super) inner: Arc<Fake>,
    pub(super) root: PathBuf,
}

impl Backend for RootedFake {
    fn project_root(&self) -> Option<&Path> {
        Some(&self.root)
    }

    fn vcs(&self) -> &dyn Vcs {
        self.inner.vcs()
    }

    fn vcs_with_policy(&self, policy: &ToolPolicy) -> Arc<dyn Vcs> {
        self.inner.vcs_with_policy(policy)
    }

    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure> {
        self.inner.run_agent(job)
    }

    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure> {
        self.inner.run_tests(job)
    }

    fn execute_action(
        &self,
        job: &nodes::ActionJob,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<nodes::ActionResult, Failure> {
        self.inner.execute_action(job, cancel)
    }

    fn seconds(&self) -> u64 {
        self.inner.seconds()
    }
}

fn rooted_rig(
    root: PathBuf,
    store: Store,
    fake: Arc<Fake>,
) -> (Engine, Receiver<Msg>, Receiver<Notice>) {
    let backend = Arc::new(RootedFake { inner: fake, root });
    let (tx, inbox) = mpsc::channel();
    let (notice_tx, notices) = mpsc::channel();
    let engine = Engine::new(store, backend, tx, notice_tx);
    (engine, inbox, notices)
}

fn pump(engine: &mut Engine, inbox: &Receiver<Msg>) {
    while engine.in_flight() > 0 {
        let msg = inbox
            .recv_timeout(Duration::from_secs(5))
            .expect("job returns");
        engine.handle(msg);
    }
}

fn make_flow(store: &Store, name: &str, nodes: Vec<FlowNode>) -> WorkflowDefinition {
    store
        .create_flow(FlowInput {
            name: name.to_owned(),
            description: String::new(),
            nodes,
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap()
}

fn start_req(flow_id: &str, task: RunTaskSource, queue_if_full: bool) -> StartRequest {
    StartRequest {
        flow_id: flow_id.to_owned(),
        flow_version: None,
        task,
        thread_target: None,
        queue_if_full,
        from_queue_id: None,
    }
}

#[test]
fn taskless_run_creates_no_task_is_searchable_and_resumes() {
    let mut rig = Rig::new();
    let p = writer(rig.store());
    let flow = make_flow(rig.store(), "Data Transform", vec![agent("a", &p, &[])]);
    let mut inputs = BTreeMap::new();
    inputs.insert("source_file".into(), "report.csv".into());

    let admission = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &flow.id,
            RunTaskSource::None {
                inputs,
                trigger: RunTriggerMeta {
                    kind: RunTriggerKind::FileWatch,
                    label: "inbox/report.csv".into(),
                    source_run_id: None,
                    chain: vec![],
                },
            },
            false,
        ),
    )
    .unwrap();

    let Admission::Started(run, _) = admission else {
        panic!("expected started run");
    };
    assert!(run.task.is_none());
    assert!(rig.store().tasks().unwrap().is_empty());
    let title = run.display_title();
    assert!(title.starts_with("Data Transform · "), "got {title}");

    let hits = rig
        .store()
        .search_project("inbox/report.csv", &SearchOptions::default())
        .unwrap();
    assert!(hits.runs.iter().any(|h| h.id == run.id));

    // Interrupt and resume without creating or modifying any task.
    rig.store().interrupt_runs().unwrap();
    assert_eq!(rig.run(&run.id).status, RunStatus::Interrupted);
    rig.send(Command::Resume(run.id.clone()));
    assert_eq!(rig.run(&run.id).status, RunStatus::Succeeded);
    assert!(rig.store().tasks().unwrap().is_empty());
    assert!(
        rig.fake
            .briefed
            .lock()
            .unwrap()
            .iter()
            .any(|(id, prompt, _)| id == "a" && prompt.contains("report.csv"))
    );
}

#[test]
fn non_git_directory_snapshot_runs_agent_isolated_and_cleans_up() {
    let dir = Scratch::new("non-git-snapshot");
    let ws = project::create(
        &dir.0,
        CreateRequest {
            name: "NoGit".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    fs::write(dir.0.join("input.json"), r#"{"ok":true}"#).unwrap();

    let fake = Arc::new(Fake::default());
    *fake.vcs.repo.lock().unwrap() = Err("not_a_git_repo");

    let p = writer(&ws.store);
    let plain_flow = make_flow(&ws.store, "Plain", vec![agent("a", &p, &[])]);
    let git_flow = make_flow(
        &ws.store,
        "Shipping",
        vec![
            agent("a", &p, &[]),
            plain("merge", NodeKind::Integration, &["a"]),
        ],
    );
    let profiles = [ws.store.agent(&p).unwrap()];
    assert!(!flow_requires_git(&plain_flow, &profiles));
    assert!(flow_requires_git(&git_flow, &profiles));

    // Git-requiring flow is refused when repo is absent.
    let err = prepare_or_enqueue(
        &ws.store,
        &ws.store,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &git_flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        ),
    )
    .unwrap_err();
    assert_eq!(err, Error::Validation("not_a_git_repo"));

    // Plain flow runs inside an isolated DirectorySnapshot workspace and cleans up afterwards.
    let Admission::Started(run, _) = prepare_or_enqueue(
        &ws.store,
        &ws.store,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &plain_flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        ),
    )
    .unwrap() else {
        panic!("expected started run");
    };
    assert_eq!(run.workspace_mode, WorkspaceMode::DirectorySnapshot);

    let engine_store = Store::open(&project::db_path(&dir.0)).unwrap();
    let (mut engine, inbox, _) = rooted_rig(dir.0.clone(), engine_store, fake.clone());
    engine.handle(Msg::Command(Command::Begin(run.id.clone())));
    pump(&mut engine, &inbox);

    assert_eq!(ws.store.run(&run.id).unwrap().status, RunStatus::Succeeded);
    let workdirs = fake.workdirs.lock().unwrap();
    assert_eq!(workdirs.len(), 1);
    let expected_prefix = dir.0.join(project::DIR).join("workspaces").join(&run.id);
    assert!(
        workdirs[0].1.starts_with(&expected_prefix),
        "expected workdir under {}, got {}",
        expected_prefix.display(),
        workdirs[0].1.display()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while expected_prefix.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!expected_prefix.exists(), "workspace should be cleaned up");
}

#[test]
fn file_output_policies_and_conflict_resolution_preserve_both_versions() {
    let dir = Scratch::new("file-policies");
    fs::create_dir_all(dir.0.join(project::DIR)).unwrap();
    fs::write(dir.0.join("notes.txt"), "baseline\n").unwrap();

    // 1. RunOnly keeps artifacts inside .saio/runs/<run>/artifacts/<node>/ and leaves root intact.
    let snap1 = workspace::create_workspace(&dir.0, "run-1", "a-0", &[]).unwrap();
    fs::write(snap1.join("notes.txt"), "run-only edit\n").unwrap();
    let ro = workspace::collect_workspace_changes(
        &dir.0,
        "run-1",
        "a",
        "a-0",
        &snap1,
        &[],
        FileOutputPolicy::RunOnly,
    )
    .unwrap();
    assert_eq!(ro.len(), 1);
    assert_eq!(ro[0].status, FileWriteStatus::RunOnly);
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "baseline\n"
    );
    let art = dir
        .0
        .join(project::DIR)
        .join("runs/run-1")
        .join(&ro[0].artifact_rel_path);
    assert_eq!(fs::read_to_string(art).unwrap(), "run-only edit\n");

    // 2. AutoWrite updates the project file when unchanged on disk.
    let snap2 = workspace::create_workspace(&dir.0, "run-2", "a-0", &[]).unwrap();
    fs::write(snap2.join("notes.txt"), "auto edit\n").unwrap();
    let aw = workspace::collect_workspace_changes(
        &dir.0,
        "run-2",
        "a",
        "a-0",
        &snap2,
        &[],
        FileOutputPolicy::AutoWrite,
    )
    .unwrap();
    assert_eq!(aw[0].status, FileWriteStatus::Applied);
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "auto edit\n"
    );

    // 3. AwaitDiffReview detects external change on disk and preserves both versions.
    let snap3 = workspace::create_workspace(&dir.0, "run-3", "a-0", &[]).unwrap();
    fs::write(snap3.join("notes.txt"), "agent proposal\n").unwrap();
    // External modification happens while the node runs.
    fs::write(dir.0.join("notes.txt"), "operator edit\n").unwrap();
    let mut rev = workspace::collect_workspace_changes(
        &dir.0,
        "run-3",
        "a",
        "a-0",
        &snap3,
        &[],
        FileOutputPolicy::AwaitDiffReview,
    )
    .unwrap();
    assert_eq!(rev[0].status, FileWriteStatus::Conflict);
    let conflict_rel = rev[0]
        .conflict_rel_path
        .clone()
        .expect("conflict copy saved");
    let conflict_abs = dir
        .0
        .join(project::DIR)
        .join("runs/run-3")
        .join(conflict_rel);
    assert_eq!(
        fs::read_to_string(conflict_abs).unwrap(),
        "agent proposal\n"
    );
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "operator edit\n"
    );

    // Test KeepBoth.
    workspace::resolve_file_writes(
        &dir.0,
        "run-3",
        "a",
        &mut rev,
        Some(FileConflictResolution::KeepBoth),
    )
    .unwrap();
    assert_eq!(rev[0].status, FileWriteStatus::KeptBoth);
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "operator edit\n"
    );
    let kept = fs::read_dir(&dir.0)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("notes.saio-"))
        .expect("side-by-side copy written");
    assert_eq!(fs::read_to_string(kept.path()).unwrap(), "agent proposal\n");

    // Test KeepCurrent and Replace.
    rev[0].status = FileWriteStatus::Conflict;
    workspace::resolve_file_writes(
        &dir.0,
        "run-3",
        "a",
        &mut rev,
        Some(FileConflictResolution::KeepCurrent),
    )
    .unwrap();
    assert_eq!(rev[0].status, FileWriteStatus::KeptOriginal);
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "operator edit\n"
    );

    rev[0].status = FileWriteStatus::Conflict;
    workspace::resolve_file_writes(
        &dir.0,
        "run-3",
        "a",
        &mut rev,
        Some(FileConflictResolution::Replace),
    )
    .unwrap();
    assert_eq!(rev[0].status, FileWriteStatus::Applied);
    assert_eq!(
        fs::read_to_string(dir.0.join("notes.txt")).unwrap(),
        "agent proposal\n"
    );
}

#[test]
fn legacy_run_and_budget_json_deserialize_with_defaults() {
    let mut raw_budget = serde_json::to_value(Budget::default()).unwrap();
    raw_budget
        .as_object_mut()
        .unwrap()
        .remove("max_concurrent_runs");
    let budget: Budget = serde_json::from_value(raw_budget).unwrap();
    assert_eq!(budget.max_concurrent_runs, 1);

    let mut rig = Rig::new();
    let p = writer(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    let mut raw = serde_json::to_value(rig.run(&id)).unwrap();
    let obj = raw.as_object_mut().unwrap();
    obj.remove("run_inputs");
    obj.remove("trigger");
    obj.remove("workspace_mode");
    obj.remove("file_changes");

    let decoded: Run = serde_json::from_value(raw).unwrap();
    assert!(decoded.task.is_some());
    assert!(decoded.run_inputs.is_empty());
    assert_eq!(decoded.workspace_mode, WorkspaceMode::GitWorktree);
    assert!(decoded.file_changes.is_empty());
}

#[test]
fn multi_run_queue_avoids_head_of_line_blocking_and_isolates_cancellation() {
    let dir = Scratch::new("multi-run-queue");
    let app_path = dir.0.join("global-store.sqlite");
    let app = Store::open_app(&app_path).unwrap();
    let mut claude = app.provider("claude-code").unwrap();
    claude.enabled = true;
    claude.status = ProviderStatus::Available;
    app.put(crate::store::PROVIDER, &claude.id, &claude)
        .unwrap();
    let p = writer(&app);
    let review_flow = make_flow(&app, "Review", vec![agent("a", &p, &[])]);
    let transform_flow = make_flow(&app, "Transform", vec![agent("t", &p, &[])]);

    let proj_dir = Scratch::new("multi-run-queue-proj");
    let ws = project::create(
        &proj_dir.0,
        CreateRequest {
            name: "Proj".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    let mut budget = ws.store.budget().unwrap();
    budget.max_concurrent_runs = 2;
    budget.max_concurrency = 4;
    ws.store.save_budget(&budget).unwrap();
    ws.store
        .save_workflow_binding(&ProjectWorkflowBinding {
            flow_id: review_flow.id.clone(),
            active_version: Some(1),
            max_concurrency: Some(1),
            destination_bindings: BTreeMap::new(),
            updated_at: String::new(),
        })
        .unwrap();

    let fake = Arc::new(Fake::default());
    fake.script("a", vec![Step::Hang, Step::Ok(AgentResult::default())]);
    fake.script("t", vec![Step::Hang]);

    let engine_store = Store::open(&project::db_path(&proj_dir.0)).unwrap();
    let (tx, inbox) = mpsc::channel();
    let (notice_tx, _notices) = mpsc::channel();
    let mut engine = Engine::new(engine_store, fake.clone(), tx, notice_tx);
    engine.set_app_db(app_path);

    let req = |flow_id: &str, label: &str| {
        start_req(
            flow_id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta {
                    kind: RunTriggerKind::Manual,
                    label: label.into(),
                    source_run_id: None,
                    chain: vec![],
                },
            },
            true,
        )
    };

    // Review #1 starts in slot 1.
    let Admission::Started(r1, _) = prepare_or_enqueue(
        &ws.store,
        &app,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(&review_flow.id, "r1"),
    )
    .unwrap() else {
        panic!("r1 should start");
    };
    engine.handle(Msg::Command(Command::Begin(r1.id.clone())));

    // Review #2 is queued because Review's per-flow limit is 1.
    let Admission::Queued(q_r2) = prepare_or_enqueue(
        &ws.store,
        &app,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(&review_flow.id, "r2"),
    )
    .unwrap() else {
        panic!("r2 should queue");
    };

    // Transform #1 bypasses Review #2 (no head-of-line blocking) and takes slot 2.
    let Admission::Started(t1, _) = prepare_or_enqueue(
        &ws.store,
        &app,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(&transform_flow.id, "t1"),
    )
    .unwrap() else {
        panic!("t1 should start in slot 2");
    };
    engine.handle(Msg::Command(Command::Begin(t1.id.clone())));
    assert_eq!(ws.store.active_runs().unwrap().len(), 2);

    // Enqueue Transform #2 as well: cancelling t1 makes t2 eligible ahead of r2.
    let Admission::Queued(q_t2) = prepare_or_enqueue(
        &ws.store,
        &app,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(&transform_flow.id, "t2"),
    )
    .unwrap() else {
        panic!("t2 should queue");
    };

    // Pause automatic draining just to inspect next_eligible_queued cleanly.
    engine.handle(Msg::Command(Command::PauseQueue));
    engine.handle(Msg::Command(Command::Cancel(t1.id.clone())));
    let msg = inbox
        .recv_timeout(Duration::from_secs(5))
        .expect("t1 cancelled");
    engine.handle(msg);
    assert_eq!(ws.store.run(&t1.id).unwrap().status, RunStatus::Cancelled);
    assert_eq!(ws.store.run(&r1.id).unwrap().status, RunStatus::Running);

    let next = ws
        .store
        .next_eligible_queued()
        .unwrap()
        .expect("t2 eligible");
    assert_eq!(next.id, q_t2.id);
    assert_ne!(next.id, q_r2.id);

    // Cancel Review #1 so the engine cleans up cleanly.
    engine.handle(Msg::Command(Command::Cancel(r1.id.clone())));
    pump(&mut engine, &inbox);
}

#[test]
fn reopened_project_pauses_persistent_queue_until_resumed_and_preserves_pinned_version() {
    let dir = Scratch::new("reopen-queue");
    let app_path = dir.0.join("global-store.sqlite");
    let app = Store::open_app(&app_path).unwrap();
    let mut claude = app.provider("claude-code").unwrap();
    claude.enabled = true;
    claude.status = ProviderStatus::Available;
    app.put(crate::store::PROVIDER, &claude.id, &claude)
        .unwrap();
    let p = writer(&app);
    let flow = make_flow(&app, "Pinned", vec![agent("a", &p, &[])]);
    // Save v2 globally; the queued entry pins v1.
    app.save_flow(
        &flow.id,
        FlowInput {
            name: "Pinned".into(),
            description: "Version 2".into(),
            nodes: vec![agent("b", &p, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        },
    )
    .unwrap();

    let proj_dir = Scratch::new("reopen-queue-proj");
    let ws = project::create(
        &proj_dir.0,
        CreateRequest {
            name: "Proj".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    let queued = ws
        .store
        .enqueue_run(RunQueueEntry {
            id: String::new(),
            seq: 0,
            flow_id: flow.id.clone(),
            flow_version: 1,
            task: QueuedTaskSource::None,
            run_inputs: BTreeMap::new(),
            trigger: RunTriggerMeta::default(),
            resume_run_id: None,
            thread_target: None,
            enqueued_at: String::new(),
        })
        .unwrap();
    drop(ws);

    // Reopening with a non-empty queue pauses it fail-closed until ResumeQueue.
    let reopened = project::open(&proj_dir.0).unwrap();
    let qstate: QueueState = reopened.store.queue_state().unwrap();
    assert!(qstate.paused);
    assert_eq!(qstate.paused_reason.as_deref(), Some("reopened"));
    let entries = reopened.store.run_queue().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, queued.id);
    assert_eq!(entries[0].flow_version, 1);

    let fake = Arc::new(Fake::default());
    let engine_store = Store::open(&project::db_path(&proj_dir.0)).unwrap();
    let (tx, inbox) = mpsc::channel();
    let (notice_tx, _notices) = mpsc::channel();
    let mut engine = Engine::new(engine_store, fake.clone(), tx, notice_tx);
    engine.set_app_db(app_path);
    engine.handle(Msg::Command(Command::DrainQueue));
    assert_eq!(
        reopened.store.run_queue().unwrap().len(),
        1,
        "paused queue does not drain"
    );

    engine.handle(Msg::Command(Command::ResumeQueue));
    pump(&mut engine, &inbox);
    assert!(reopened.store.run_queue().unwrap().is_empty());
    let runs = reopened.store.runs().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].flow.version, 1, "drained run uses pinned v1");
    assert_eq!(runs[0].status, RunStatus::Succeeded);
}

#[test]
fn project_budget_max_concurrency_caps_total_agent_instances_across_concurrent_runs() {
    let mut rig = Rig::new();
    let mut budget = rig.store().budget().unwrap();
    budget.max_concurrent_runs = 2;
    budget.max_concurrency = 2;
    rig.store().save_budget(&budget).unwrap();

    let p = writer(rig.store());
    let flow = make_flow(
        rig.store(),
        "Parallel",
        vec![agent("a", &p, &[]), agent("b", &p, &[])],
    );
    rig.fake.script(
        "a",
        vec![
            Step::Ok(AgentResult::default()),
            Step::Ok(AgentResult::default()),
        ],
    );
    rig.fake.script(
        "b",
        vec![
            Step::Ok(AgentResult::default()),
            Step::Ok(AgentResult::default()),
        ],
    );

    let req = || {
        start_req(
            &flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        )
    };

    let Admission::Started(r1, _) = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(),
    )
    .unwrap() else {
        panic!("r1 started");
    };
    let Admission::Started(r2, _) = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        req(),
    )
    .unwrap() else {
        panic!("r2 started");
    };

    rig.engine
        .handle(Msg::Command(Command::Begin(r1.id.clone())));
    rig.engine
        .handle(Msg::Command(Command::Begin(r2.id.clone())));
    rig.pump();

    assert_eq!(
        rig.run(&r1.id).status,
        RunStatus::Succeeded,
        "r1 failed: {:?} {:?}",
        rig.run(&r1.id).cause,
        rig.run(&r1.id).nodes
    );
    assert_eq!(
        rig.run(&r2.id).status,
        RunStatus::Succeeded,
        "r2 failed: {:?} {:?}",
        rig.run(&r2.id).cause,
        rig.run(&r2.id).nodes
    );
    assert!(
        rig.fake.most_running.load(Ordering::SeqCst) <= 2,
        "exceeded project max_concurrency cap of 2"
    );
}
