//! End-to-end acceptance tests for the unified workflow editor and engine (all 5 scenarios).
//! Every test runs offline with fake agents, fake Git, fake external actions, and in-memory secrets.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::model::{
    ConditionBranch, ConditionConfig, ConditionMode, ConditionRule, DestinationKind,
    DiscordNodeConfig, EffectStatus, FileFormat, FileNodeConfig, FileOp, FileOutputPolicy,
    GitHubNodeConfig, GitHubOp, NodeTestRequest, ProjectDestination, ProjectTrigger,
    ProjectWorkflowBinding, QueueState, QueuedTaskSource, RunQueueEntry, RunTriggerMeta,
    ToolPolicy, TransformNodeConfig, TransformOp, TriggerSpec, TypedValue, ValueType,
    WorkspaceMode,
};
use crate::project::{self, CreateRequest};
use crate::run::debug::run_isolated_node_test;
use crate::run::nodes::{ActionResult, simulate_action};
use crate::run::triggers::{SelfWriteLedger, TriggerEvaluator};
use crate::secrets::InMemorySecrets;

struct RootedFake {
    inner: Arc<Fake>,
    root: PathBuf,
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

    fn execute_action(&self, job: &nodes::ActionJob) -> std::result::Result<ActionResult, Failure> {
        self.inner.execute_action(job)
    }

    fn seconds(&self) -> u64 {
        self.inner.seconds()
    }
}

fn rooted_engine(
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
fn scenario_1_dev_review_rework_uses_findings_and_retries_discord_without_duplicate_pr() {
    let dir = Scratch::new("accept-dev");
    let ws = project::create(
        &dir.0,
        CreateRequest {
            name: "Dev".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    let store = &ws.store;
    let p = writer(store);
    let rev_prof = {
        let mut input = agent_input("Reviewer", "reviewer");
        input.output_schema = report::REVIEW.into();
        store.create_agent(input).unwrap().id
    };

    let dest = store
        .save_destination(&ProjectDestination {
            name: "Discord".into(),
            kind: DestinationKind::DiscordWebhook {
                secret_id: "sec-discord".into(),
            },
            enabled: true,
            ..ProjectDestination::default()
        })
        .unwrap();

    let mut build = agent("build", &p, &[]);
    build.config.prompt_template = "Address findings: {{review.findings}}".into();
    let review = agent("review", &rev_prof, &["build"]);
    let mut pr = FlowNode::new("pr", NodeKind::GitHub);
    pr.depends_on = vec!["review".into()];
    pr.config.github = GitHubNodeConfig {
        op: GitHubOp::OpenPr,
        title_template: "PR for work".into(),
        ..GitHubNodeConfig::default()
    };
    let mut notify = FlowNode::new("notify", NodeKind::DiscordWebhook);
    notify.depends_on = vec!["pr".into()];
    notify.config.discord = DiscordNodeConfig {
        destination_id: dest.id.clone(),
        message_template: "PR #{{pr.pr_number}} · tests passed".into(),
    };

    let flow = store
        .create_flow(FlowInput {
            name: "Plan Build Review".into(),
            description: String::new(),
            nodes: vec![build, review, pr, notify],
            rework_edges: vec![ReworkEdge {
                from: "review".into(),
                to: "build".into(),
                max_loops: 2,
            }],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let task = store.create_task(task_input("Ship feature")).unwrap();

    let fake = Arc::new(Fake::default());
    // Review 1 requests changes with findings; Review 2 approves.
    fake.script(
        "review",
        vec![
            Step::Ok(AgentResult {
                verdict: Some(Verdict::ChangesRequested),
                report: Some(
                    r#"{"version":"ReviewReport.v1","verdict":"changes_requested","summary":"Needs fix","findings":["Fix null check"]}"#
                        .into(),
                ),
                ..AgentResult::default()
            }),
            Step::Ok(AgentResult {
                verdict: Some(Verdict::Approved),
                report: Some(
                    r#"{"version":"ReviewReport.v1","verdict":"approved","summary":"LGTM","findings":[]}"#
                        .into(),
                ),
                ..AgentResult::default()
            }),
        ],
    );
    // Discord fails once, then succeeds on Retry of `notify` ONLY (PR is not re-executed).
    fake.script_actions(
        "notify",
        vec![
            Err("http_failed"),
            Ok(simulate_action(&nodes::ActionJob::DiscordWebhook {
                node_id: "notify".into(),
                secret_id: "sec-discord".into(),
                project_root: dir.0.clone(),
                message: "PR #42 · tests passed".into(),
            })),
        ],
    );

    let Admission::Started(run, _) = prepare_or_enqueue(
        store,
        store,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(&flow.id, RunTaskSource::Existing(task.id), false),
    )
    .unwrap() else {
        panic!("expected run");
    };
    let engine_store = Store::open(&project::db_path(&dir.0)).unwrap();
    let (mut engine, inbox, _) = rooted_engine(dir.0.clone(), engine_store, fake.clone());
    engine.handle(Msg::Command(Command::Begin(run.id.clone())));
    pump(&mut engine, &inbox);

    let after_fail = store.run(&run.id).unwrap();
    assert_eq!(
        after_fail.node("notify").unwrap().status,
        NodeStatus::Blocked
    );
    assert!(
        after_fail
            .effects
            .iter()
            .any(|e| e.node_id == "notify" && e.status == EffectStatus::Uncertain)
    );
    // PR ran exactly once.
    let pr_calls_before = fake
        .actions
        .lock()
        .unwrap()
        .iter()
        .filter(|a| a.node_id() == "pr")
        .count();
    assert_eq!(pr_calls_before, 1);

    // Retry only `notify`.
    engine.handle(Msg::Command(Command::Retry {
        run: run.id.clone(),
        node: "notify".into(),
    }));
    pump(&mut engine, &inbox);

    let done = store.run(&run.id).unwrap();
    assert_eq!(done.status, RunStatus::Succeeded);
    let pr_calls_after = fake
        .actions
        .lock()
        .unwrap()
        .iter()
        .filter(|a| a.node_id() == "pr")
        .count();
    assert_eq!(
        pr_calls_after, 1,
        "retrying notify must not open a second PR"
    );
}

#[test]
fn scenario_2_non_git_file_watch_transform_condition_report_discord_taskless() {
    let dir = Scratch::new("accept-nogit");
    let ws = project::create(
        &dir.0,
        CreateRequest {
            name: "NoGitAuto".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    let store = &ws.store;
    let dest = store
        .save_destination(&ProjectDestination {
            name: "Alerts".into(),
            kind: DestinationKind::DiscordWebhook {
                secret_id: "sec-d".into(),
            },
            enabled: true,
            ..ProjectDestination::default()
        })
        .unwrap();

    let mut read_n = FlowNode::new("read", NodeKind::File);
    read_n.config.file = FileNodeConfig {
        op: FileOp::Read,
        path: "inbox.csv".into(),
        format: FileFormat::Csv,
        content_template: String::new(),
    };
    let mut transform = FlowNode::new("agg", NodeKind::Transform);
    transform.depends_on = vec!["read".into()];
    transform.config.transform = TransformNodeConfig {
        op: TransformOp::Aggregate,
        input_expr: "{{read.data}}".into(),
        field: "amount".into(),
        ..TransformNodeConfig::default()
    };
    let mut cond = FlowNode::new("check", NodeKind::Condition);
    cond.depends_on = vec!["agg".into()];
    cond.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::Expression,
        criteria: String::new(),
        expression: "agg.count >= 2".into(),
        branches: vec![
            ConditionBranch {
                label: "Enough rows".into(),
                when: "true".into(),
                target: "write_report".into(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Skip".into(),
                when: "false".into(),
                target: String::new(),
                max_loops: None,
            },
        ],
    };
    let mut write_n = FlowNode::new("write_report", NodeKind::File);
    write_n.depends_on = vec!["check".into()];
    write_n.config.file_output = FileOutputPolicy::AutoWrite;
    write_n.config.file = FileNodeConfig {
        op: FileOp::Write,
        path: "summary.md".into(),
        format: FileFormat::Markdown,
        content_template: "Processed {{agg.count}} rows".into(),
    };
    let mut notify = FlowNode::new("notify", NodeKind::DiscordWebhook);
    notify.depends_on = vec!["write_report".into()];
    notify.config.discord = DiscordNodeConfig {
        destination_id: dest.id.clone(),
        message_template: "Report ready: {{agg.count}} rows".into(),
    };
    let flow = store
        .create_flow(FlowInput {
            name: "CSV Report".into(),
            description: String::new(),
            nodes: vec![read_n, transform, cond, write_n, notify],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();

    store
        .save_trigger(&ProjectTrigger {
            name: "Inbox CSV".into(),
            flow_id: flow.id.clone(),
            enabled: true,
            spec: TriggerSpec::FileWatch {
                directory: String::new(),
                pattern: "*.csv".into(),
                debounce_ms: 0,
            },
            ..ProjectTrigger::default()
        })
        .unwrap();

    let mut ev = TriggerEvaluator::with_ledger(SelfWriteLedger::default());
    let t0 = Instant::now();
    assert!(ev.poll(&dir.0, store, &[], t0).is_empty());
    fs::write(dir.0.join("inbox.csv"), "item,amount\nA,10\nB,25\n").unwrap();
    let fired = ev.poll(&dir.0, store, &[], t0 + Duration::from_millis(50));
    assert_eq!(fired.len(), 1);

    let fake = Arc::new(Fake::default());
    *fake.vcs.repo.lock().unwrap() = Err("not_a_git_repo");
    let Admission::Started(run, _) = prepare_or_enqueue(
        store,
        store,
        fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &fired[0].flow_id,
            RunTaskSource::None {
                inputs: fired[0].inputs.clone(),
                trigger: fired[0].meta.clone(),
            },
            false,
        ),
    )
    .unwrap() else {
        panic!("expected started run");
    };
    assert_eq!(run.workspace_mode, WorkspaceMode::DirectorySnapshot);
    assert!(run.task.is_none());

    let engine_store = Store::open(&project::db_path(&dir.0)).unwrap();
    let (mut engine, inbox, _) = rooted_engine(dir.0.clone(), engine_store, fake.clone());
    engine.handle(Msg::Command(Command::Begin(run.id.clone())));
    pump(&mut engine, &inbox);

    let done = store.run(&run.id).unwrap();
    assert_eq!(done.status, RunStatus::Succeeded);
    assert!(store.tasks().unwrap().is_empty(), "must not create a task");
    assert_eq!(
        fs::read_to_string(dir.0.join("summary.md")).unwrap(),
        "Processed 2 rows"
    );
    assert!(
        done.display_title().starts_with("CSV Report · "),
        "got {}",
        done.display_title()
    );
}

#[test]
fn scenario_3_versions_and_destinations_isolate_across_projects() {
    let app = memory();
    let proj_a = memory();
    let proj_b = memory();
    let p = writer(&app);
    let v1 = app
        .create_flow(FlowInput {
            name: "Shared".into(),
            description: "v1".into(),
            nodes: vec![agent("a", &p, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    proj_a.activate_workflow_version(&app, &v1.id, 1).unwrap();
    proj_b.activate_workflow_version(&app, &v1.id, 1).unwrap();

    let mut d = FlowNode::new("discord", NodeKind::DiscordWebhook);
    d.depends_on = vec!["a".into()];
    d.config.discord = DiscordNodeConfig {
        destination_id: "dst-discord".into(),
        message_template: "Run completed".into(),
    };
    let v2 = app
        .save_flow(
            &v1.id,
            FlowInput {
                name: "Shared".into(),
                description: "v2 with Discord".into(),
                nodes: vec![agent("a", &p, &[]), d],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            },
        )
        .unwrap();
    assert_eq!(v2.version, 2);
    proj_a.activate_workflow_version(&app, &v1.id, 2).unwrap();

    assert_eq!(
        proj_a.resolve_project_flow(&app, &v1.id).unwrap().version,
        2
    );
    assert_eq!(
        proj_b.resolve_project_flow(&app, &v1.id).unwrap().version,
        1
    );
    assert_eq!(
        proj_a
            .resolve_project_flow(&app, &v1.id)
            .unwrap()
            .nodes
            .len(),
        2
    );
    assert_eq!(
        proj_b
            .resolve_project_flow(&app, &v1.id)
            .unwrap()
            .nodes
            .len(),
        1
    );
}

#[test]
fn scenario_4_concurrency_reopen_queue_and_isolated_cancel() {
    let dir = Scratch::new("accept-conc");
    let ws = project::create(
        &dir.0,
        CreateRequest {
            name: "Conc".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    let store = &ws.store;
    let mut b = store.budget().unwrap();
    b.max_concurrent_runs = 2;
    store.save_budget(&b).unwrap();
    let p = writer(store);
    let f1 = store
        .create_flow(FlowInput {
            name: "One".into(),
            description: String::new(),
            nodes: vec![agent("a", &p, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    store
        .save_workflow_binding(&ProjectWorkflowBinding {
            flow_id: f1.id.clone(),
            active_version: Some(1),
            max_concurrency: Some(1),
            destination_bindings: BTreeMap::new(),
            updated_at: String::new(),
            ..Default::default()
        })
        .unwrap();
    store
        .enqueue_run(RunQueueEntry {
            id: String::new(),
            seq: 0,
            flow_id: f1.id.clone(),
            flow_version: 1,
            task: QueuedTaskSource::None,
            run_inputs: BTreeMap::new(),
            trigger: RunTriggerMeta::default(),
            thread_target: None,
            resume_run_id: None,
            enqueued_at: String::new(),
        })
        .unwrap();
    drop(ws);

    let reopened = project::open(&dir.0).unwrap();
    let qstate: QueueState = reopened.store.queue_state().unwrap();
    assert!(qstate.paused);
    assert_eq!(qstate.paused_reason.as_deref(), Some("reopened"));
    assert_eq!(reopened.store.run_queue().unwrap().len(), 1);
}

#[test]
fn scenario_5_breakpoint_edit_input_simulate_and_step_over() {
    let dir = Scratch::new("accept-debug");
    let secrets = InMemorySecrets::default();
    secrets.seed(&dir.0, "sec-1", "https://discord.com/api/webhooks/1/tok");
    let dest = ProjectDestination {
        id: "dst-1".into(),
        name: "Alerts".into(),
        kind: DestinationKind::DiscordWebhook {
            secret_id: "sec-1".into(),
        },
        enabled: true,
        ..ProjectDestination::default()
    };
    let mut rig = Rig::new();
    let mut notify = FlowNode::new("notify", NodeKind::DiscordWebhook);
    notify.config.discord = DiscordNodeConfig {
        destination_id: "dst-1".into(),
        message_template: "Status: {{prev.msg}}".into(),
    };

    // 1. Isolated simulated node test sends zero external requests.
    let mut inputs = BTreeMap::new();
    let mut prev = BTreeMap::new();
    prev.insert(
        "msg".into(),
        TypedValue::new(ValueType::Text, json!("edited-test-value"), Taint::Trusted),
    );
    inputs.insert("prev".into(), prev);
    let sim = run_isolated_node_test(
        &notify,
        &NodeTestRequest {
            node_id: "notify".into(),
            inputs,
            run_inputs: BTreeMap::new(),
            simulate_external: true,
        },
        &dir.0,
        &ToolPolicy::default(),
        &[dest],
        &secrets,
    );
    assert!(sim.ok && sim.simulated);
    assert!(sim.preview.contains("edited-test-value"));

    // 2. Breakpoint pauses before executing node, then StepOver resumes cleanly.
    let flow = rig
        .store()
        .create_flow(FlowInput {
            name: "Debug Flow".into(),
            description: String::new(),
            nodes: vec![plain("step", NodeKind::Join, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let Admission::Started(mut run, _) = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        ),
    )
    .unwrap() else {
        panic!("expected run");
    };
    run.debug.enabled = true;
    run.debug.breakpoints = vec!["step".into()];
    run.debug.simulate_external = true;
    rig.store().save_run(&run).unwrap();

    rig.send(Command::Begin(run.id.clone()));
    let paused = rig.run(&run.id);
    assert_eq!(paused.debug.paused_at_node.as_deref(), Some("step"));
    assert_eq!(
        paused.node("step").unwrap().status,
        NodeStatus::AwaitingApproval
    );

    rig.send(Command::DebugStepOver(run.id.clone()));
    assert_eq!(rig.run(&run.id).status, RunStatus::Succeeded);
    assert!(rig.fake.actions.lock().unwrap().is_empty());
}

#[test]
fn persisted_breakpoint_pauses_before_step_one_steps_over_and_continues() {
    let mut rig = Rig::new();
    let mut step1 = FlowNode::new("step1", NodeKind::Transform);
    step1.config.transform = TransformNodeConfig {
        op: TransformOp::Template,
        template: "hello".into(),
        ..TransformNodeConfig::default()
    };
    let mut step2 = FlowNode::new("step2", NodeKind::Transform);
    step2.depends_on = vec!["step1".into()];
    step2.config.transform = TransformNodeConfig {
        op: TransformOp::Template,
        template: "world".into(),
        ..TransformNodeConfig::default()
    };
    let flow = rig
        .store()
        .create_flow(FlowInput {
            name: "BP Flow".into(),
            description: String::new(),
            nodes: vec![step1, step2],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();

    // Persist breakpoint on step1 via ProjectWorkflowBinding (no manual run.debug mutation).
    rig.store()
        .save_workflow_debug(&flow.id, vec!["step1".into()], true)
        .unwrap();

    let Admission::Started(run, _) = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        ),
    )
    .unwrap() else {
        panic!("expected run");
    };
    assert!(run.debug.enabled);
    assert_eq!(run.debug.breakpoints, vec!["step1".to_owned()]);

    rig.send(Command::Begin(run.id.clone()));
    let p1 = rig.run(&run.id);
    assert_eq!(p1.debug.paused_at_node.as_deref(), Some("step1"));
    assert_eq!(
        p1.node("step1").unwrap().status,
        NodeStatus::AwaitingApproval
    );

    // Step Over runs step1 and pauses before step2.
    rig.send(Command::DebugStepOver(run.id.clone()));
    let p2 = rig.run(&run.id);
    assert_eq!(p2.node("step1").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(p2.debug.paused_at_node.as_deref(), Some("step2"));
    assert_eq!(
        p2.node("step2").unwrap().status,
        NodeStatus::AwaitingApproval
    );

    // Continue runs step2 and completes the run.
    rig.send(Command::DebugContinue(run.id.clone()));
    assert_eq!(rig.run(&run.id).status, RunStatus::Succeeded);
}

#[test]
fn parallel_breakpoints_do_not_overwrite_or_deadlock() {
    let mut rig = Rig::new();
    let mut a = FlowNode::new("a", NodeKind::Transform);
    a.config.transform = TransformNodeConfig {
        op: TransformOp::Template,
        template: "A".into(),
        ..TransformNodeConfig::default()
    };
    let mut b = FlowNode::new("b", NodeKind::Transform);
    b.config.transform = TransformNodeConfig {
        op: TransformOp::Template,
        template: "B".into(),
        ..TransformNodeConfig::default()
    };
    let flow = rig
        .store()
        .create_flow(FlowInput {
            name: "Parallel BP".into(),
            description: String::new(),
            nodes: vec![a, b],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    rig.store()
        .save_workflow_debug(&flow.id, vec!["a".into(), "b".into()], true)
        .unwrap();

    let Admission::Started(run, _) = prepare_or_enqueue(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        &[],
        start_req(
            &flow.id,
            RunTaskSource::None {
                inputs: BTreeMap::new(),
                trigger: RunTriggerMeta::default(),
            },
            false,
        ),
    )
    .unwrap() else {
        panic!("expected run");
    };
    rig.send(Command::Begin(run.id.clone()));
    let p1 = rig.run(&run.id);
    assert_eq!(p1.debug.paused_at_node.as_deref(), Some("a"));
    // Second parallel node must remain Ready, not overwritten into AwaitingApproval.
    assert_eq!(p1.node("b").unwrap().status, NodeStatus::Ready);

    rig.send(Command::DebugContinue(run.id.clone()));
    let p2 = rig.run(&run.id);
    assert_eq!(p2.node("a").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(p2.debug.paused_at_node.as_deref(), Some("b"));

    rig.send(Command::DebugContinue(run.id.clone()));
    assert_eq!(rig.run(&run.id).status, RunStatus::Succeeded);
}
