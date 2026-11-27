//! Engine and `prepare` tests. A fake backend scripts what agents and test
//! commands return, so nothing here needs a provider or a paid call.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::project::{self, tests::Scratch};
use crate::store::tests::{agent_input, memory, task_input};

enum Step {
    Ok(AgentResult),
    Fail(Failure),
    /// Runs until the engine cancels it.
    Hang,
    /// Ignores a stop request until `release` is set, like a client that will not die.
    Stuck,
}

fn ok() -> Step {
    Step::Ok(AgentResult::default())
}

fn verdict(verdict: Verdict) -> Step {
    Step::Ok(AgentResult {
        verdict: Some(verdict),
        ..AgentResult::default()
    })
}

fn spent(cost_usd: f64, tokens: u64) -> Step {
    Step::Ok(AgentResult {
        cost_usd: Some(cost_usd),
        tokens: Some(tokens),
        ..AgentResult::default()
    })
}

#[derive(Default)]
struct Fake {
    steps: Mutex<HashMap<String, VecDeque<Step>>>,
    tests: Mutex<HashMap<String, VecDeque<std::result::Result<bool, Failure>>>>,
    /// Node ids in the order their agents started.
    launched: Mutex<Vec<String>>,
    /// Test jobs that ran, as (node id, commands).
    tested: Mutex<Vec<(String, Vec<String>)>>,
    cancels: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>,
    running: AtomicUsize,
    most_running: AtomicUsize,
    clock: AtomicU64,
    release: std::sync::atomic::AtomicBool,
}

impl Fake {
    fn script(&self, node: &str, steps: Vec<Step>) {
        self.steps.lock().unwrap().insert(node.into(), steps.into());
    }

    fn script_tests(&self, node: &str, results: Vec<std::result::Result<bool, Failure>>) {
        self.tests
            .lock()
            .unwrap()
            .insert(node.into(), results.into());
    }

    fn launched(&self) -> Vec<String> {
        self.launched.lock().unwrap().clone()
    }

    /// Agents whose thread has run far enough to register its stop signal.
    /// Starting is asynchronous, so wait for this before reading `cancels`.
    fn started(&self) -> usize {
        self.cancels.lock().unwrap().len()
    }
}

impl Backend for Fake {
    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, Failure> {
        self.launched.lock().unwrap().push(job.node_id.clone());
        self.cancels.lock().unwrap().push(job.cancel.clone());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_running.fetch_max(now, Ordering::SeqCst);
        let step = self
            .steps
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front);
        let outcome = match step {
            // Long enough for instances of one node to overlap.
            None => {
                std::thread::sleep(Duration::from_millis(15));
                Ok(AgentResult::default())
            }
            Some(Step::Ok(result)) => {
                std::thread::sleep(Duration::from_millis(15));
                Ok(result)
            }
            Some(Step::Fail(code)) => Err(code),
            Some(Step::Hang) => {
                while !job.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err("cancelled")
            }
            Some(Step::Stuck) => {
                while !self.release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err("cancelled")
            }
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        outcome
    }

    fn run_tests(&self, job: &TestJob) -> std::result::Result<bool, Failure> {
        self.tested
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.commands.clone()));
        self.tests
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Ok(true))
    }

    fn seconds(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }
}

/// An engine with its inbox and notices in the test's hands.
struct Rig {
    engine: Engine,
    inbox: Receiver<Msg>,
    notices: Receiver<Notice>,
    fake: Arc<Fake>,
}

impl Rig {
    fn new() -> Self {
        let store = memory();
        store.set_provider_enabled("claude-code", true).unwrap();
        store
            .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
            .unwrap();
        Self::with_store(store)
    }

    fn with_store(store: Store) -> Self {
        let fake = Arc::new(Fake::default());
        let (tx, inbox) = mpsc::channel();
        let (notice_tx, notices) = mpsc::channel();
        let engine = Engine::new(store, fake.clone(), tx, notice_tx);
        Self {
            engine,
            inbox,
            notices,
            fake,
        }
    }

    fn store(&self) -> &Store {
        self.engine.store()
    }

    /// Handles results until no job is running.
    fn pump(&mut self) {
        while self.engine.in_flight() > 0 {
            let msg = self
                .inbox
                .recv_timeout(Duration::from_secs(5))
                .expect("a job reports back");
            self.engine.handle(msg);
        }
    }

    /// Handles messages until `done` holds.
    fn until(&mut self, done: impl Fn(&Rig) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < deadline, "condition never held");
            if let Ok(msg) = self.inbox.recv_timeout(Duration::from_millis(20)) {
                self.engine.handle(msg);
            }
        }
    }

    /// Sends a command and lets everything it starts finish.
    fn send(&mut self, command: Command) {
        self.engine.handle(Msg::Command(command));
        self.pump();
    }

    fn tick(&mut self) {
        self.engine.handle(Msg::Tick);
        self.pump();
    }

    fn run(&self, id: &str) -> Run {
        self.store().run(id).unwrap()
    }

    fn node(&self, id: &str, node: &str) -> NodeState {
        self.run(id).node(node).unwrap().clone()
    }

    fn kinds(&self, id: &str) -> Vec<EventKind> {
        self.store()
            .events(id)
            .unwrap()
            .iter()
            .map(|e| e.kind)
            .collect()
    }

    /// The first notice that is an error, as its code.
    fn failure(&self) -> Option<&'static str> {
        self.notices.try_iter().find_map(|n| match n {
            Notice::Failed(error) => Some(match error {
                Error::Validation(code) => code,
                _ => "other",
            }),
            Notice::Changed(_) => None,
        })
    }

    fn task(&self) -> Task {
        self.store().tasks().unwrap().remove(0)
    }

    /// Makes a flow from `nodes` and starts a run of it on a new task.
    fn start(&mut self, nodes: Vec<FlowNode>, edges: Vec<ReworkEdge>) -> String {
        self.start_with(nodes, edges, FlowSettings::default())
    }

    fn start_with(
        &mut self,
        nodes: Vec<FlowNode>,
        edges: Vec<ReworkEdge>,
        settings: FlowSettings,
    ) -> String {
        let id = self.prepare(nodes, edges, settings);
        self.send(Command::Begin(id.clone()));
        id
    }

    fn prepare(
        &mut self,
        nodes: Vec<FlowNode>,
        edges: Vec<ReworkEdge>,
        settings: FlowSettings,
    ) -> String {
        let store = self.store();
        let task = store.create_task(task_input("Do it")).unwrap();
        let flow = store
            .create_flow(FlowInput {
                name: "Flow".into(),
                description: String::new(),
                nodes,
                rework_edges: edges,
                settings,
            })
            .unwrap();
        prepare(store, &task.id, &flow.id).unwrap().id
    }
}

fn worker(store: &Store) -> String {
    let mut input = agent_input("Worker", "worker");
    input.limits.max_instances = 4;
    store.create_agent(input).unwrap().id
}

/// An agent node. Needs the id of a profile made by `worker`.
fn agent(id: &str, profile: &str, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, NodeKind::Agent);
    node.profile_id = Some(profile.into());
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node
}

fn plain(id: &str, kind: NodeKind, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, kind);
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node
}

fn retrying(mut node: FlowNode, retries: u32) -> FlowNode {
    node.on_failure = OnFailure {
        action: FailureAction::Retry,
        max_retries: retries,
    };
    node
}

fn rework(from: &str, to: &str, max_loops: u32) -> ReworkEdge {
    ReworkEdge {
        from: from.into(),
        to: to.into(),
        max_loops,
    }
}

// ---- prepare ---------------------------------------------------------------

#[test]
fn a_run_is_refused_when_it_cannot_run_and_nothing_is_created() {
    let rig = Rig::new();
    let store = rig.store();
    let profile = worker(store);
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
    let refused = |flow: &str| prepare(store, &task.id, flow).unwrap_err();

    let mut orchestrated = agent("a", &profile, &[]);
    orchestrated.spawn.policy = SpawnPolicy::Orchestrator;
    assert_eq!(
        refused(&make(vec![orchestrated])),
        Error::Validation("node_not_runnable")
    );
    assert_eq!(
        refused(&make(vec![plain("i", NodeKind::Integration, &[])])),
        Error::Validation("node_not_runnable")
    );

    let mut api = agent_input("Api", "worker");
    api.model_policy.provider = "anthropic".into();
    api.model_policy.model = "claude".into();
    let api = store.create_agent(api).unwrap().id;
    assert_eq!(
        refused(&make(vec![agent("a", &api, &[])])),
        Error::Validation("provider_not_runnable")
    );

    store.set_provider_enabled("claude-code", false).unwrap();
    assert_eq!(
        refused(&make(vec![agent("a", &profile, &[])])),
        Error::Validation("provider_not_checked")
    );
    store.set_provider_enabled("claude-code", true).unwrap();
    store.set_agent_enabled(&profile, false).unwrap();
    assert_eq!(
        refused(&make(vec![agent("a", &profile, &[])])),
        Error::Validation("agent_disabled")
    );
    assert!(store.runs().unwrap().is_empty());
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);

    // A good flow is prepared, moves the task, and blocks a second run.
    store.set_agent_enabled(&profile, true).unwrap();
    let good = make(vec![agent("a", &profile, &[])]);
    let run = prepare(rig.store(), &task.id, &good).unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
    assert_eq!(
        prepare(rig.store(), &task.id, &good).unwrap_err(),
        Error::Validation("run_active")
    );
    assert_eq!(rig.store().runs().unwrap().len(), 1);
}

#[test]
fn a_run_keeps_the_agents_and_flow_it_started_with() {
    let mut rig = Rig::new();
    let profile = worker(rig.store());
    let id = rig.prepare(
        vec![agent("a", &profile, &[])],
        vec![],
        FlowSettings::default(),
    );

    let mut edit = crate::model::AgentInput::from_profile(&rig.store().agent(&profile).unwrap());
    edit.description = "changed after the run was made".into();
    rig.store().update_agent(&profile, edit).unwrap();

    let run = rig.run(&id);
    assert_eq!(run.profiles[0].version, 1);
    assert_eq!(run.profiles[0].description, "");
    assert_eq!(rig.store().agent(&profile).unwrap().version, 2);
}

// ---- Scheduling ------------------------------------------------------------

#[test]
fn a_linear_flow_runs_in_order_and_succeeds() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            agent("b", &p, &["a"]),
            plain("done", NodeKind::Join, &["b"]),
        ],
        vec![],
    );

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(run.finished_at.is_some());
    assert_eq!(run.totals.agent_runs, 2);
    assert!(run.nodes.iter().all(|n| n.status == NodeStatus::Succeeded));
    assert_eq!(rig.fake.launched(), vec!["a", "b"]);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
    let kinds = rig.kinds(&id);
    assert_eq!(kinds.first(), Some(&EventKind::RunCreated));
    assert!(kinds.contains(&EventKind::RunStarted));
    assert_eq!(kinds.last(), Some(&EventKind::RunSucceeded));
}

#[test]
fn independent_nodes_run_in_parallel_within_the_flow_limit() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 3,
        max_instances: 3,
        concurrency_cap: 3,
    };
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 3);
    assert_eq!(rig.fake.most_running.load(Ordering::SeqCst), 3);

    // A node's own cap holds them back one at a time.
    let mut narrow = agent("narrow", &p, &[]);
    narrow.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 3,
        max_instances: 3,
        concurrency_cap: 1,
    };
    let mut rig = Rig::new();
    let p = worker(rig.store());
    narrow.profile_id = Some(p);
    let id = rig.start(vec![narrow], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 3);
    assert_eq!(rig.fake.most_running.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_node_retries_up_to_its_bound_then_blocks_the_run() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("a", vec![Step::Fail("timeout"), Step::Fail("timeout")]);
    let id = rig.start(
        vec![retrying(agent("a", &p, &[]), 1), agent("b", &p, &["a"])],
        vec![],
    );

    let run = rig.run(&id);
    assert_eq!(rig.fake.launched(), vec!["a", "a"], "one try and one retry");
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Blocked);
    assert_eq!(rig.node(&id, "a").failure.as_deref(), Some("timeout"));
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(rig.task().status, TaskStatus::Blocked);
    assert!(rig.kinds(&id).contains(&EventKind::NodeRetried));

    // The operator retries it, and it works this time.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "a".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
}

#[test]
fn a_node_that_recovers_on_retry_goes_on() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![retrying(agent("a", &p, &[]), 2)], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 2);
}

#[test]
fn an_instance_failure_waits_for_its_siblings_and_reruns_the_whole_node() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut node = retrying(agent("n", &p, &[]), 1);
    node.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 2,
    };
    rig.fake
        .script("n", vec![Step::Fail("x"), ok(), ok(), ok()]);
    let id = rig.start(vec![node], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 4);
}

#[test]
fn await_decision_blocks_and_the_operator_can_skip() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut first = agent("a", &p, &[]);
    first.on_failure.action = FailureAction::AwaitDecision;
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![first, agent("b", &p, &["a"])], vec![]);
    assert_eq!(rig.node(&id, "a").status, NodeStatus::Blocked);

    // Retrying something that is not blocked, or skipping a plain `block`, is refused.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "b".into(),
    });
    assert_eq!(rig.failure(), Some("invalid_state"));

    rig.send(Command::Skip {
        run: id.clone(),
        node: "a".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Skipped);
    assert_eq!(rig.fake.launched(), vec!["a", "b"]);

    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(Command::Skip {
        run: id,
        node: "a".into(),
    });
    assert_eq!(rig.failure(), Some("invalid_state"));
}

#[test]
fn a_reviewer_asking_for_changes_sends_the_run_back_within_its_bound() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![
        agent("work", &p, &[]),
        agent("review", &p, &["work"]),
        plain("done", NodeKind::Join, &["review"]),
    ];
    let id = rig.start(flow, vec![rework("review", "work", 2)]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.rework_loops, vec![2]);
    assert_eq!(
        rig.fake.launched(),
        vec!["work", "review", "work", "review", "work", "review"]
    );
    assert_eq!(
        rig.kinds(&id)
            .iter()
            .filter(|k| **k == EventKind::Rework)
            .count(),
        2
    );
}

#[test]
fn rework_stops_at_its_bound_and_blocks() {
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
    let id = rig.start(flow, vec![rework("review", "work", 2)]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(run.rework_loops, vec![2]);
    let review = run.node("review").unwrap();
    assert_eq!(review.status, NodeStatus::Blocked);
    assert_eq!(review.failure.as_deref(), Some("rework_exhausted"));
    assert_eq!(rig.fake.launched().len(), 6);
}

#[test]
fn changes_requested_without_a_rework_edge_blocks() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("review", vec![verdict(Verdict::ChangesRequested)]);
    let id = rig.start(vec![agent("review", &p, &[])], vec![]);
    let node = rig.node(&id, "review");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("changes_requested"));
}

// ---- Test pipelines ---------------------------------------------------------

fn pipeline(id: &str, deps: &[&str], commands: &[&str]) -> FlowNode {
    let mut node = plain(id, NodeKind::TestPipeline, deps);
    node.config.commands = commands.iter().map(|c| c.to_string()).collect();
    node
}

#[test]
fn a_failing_test_blocks_without_a_retry_and_the_operator_can_try_again() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script_tests("tests", vec![Ok(false), Ok(true)]);
    let mut tests = retrying(pipeline("tests", &["a"], &["cargo test"]), 3);
    tests.timeout_seconds = 60;
    let id = rig.start(vec![agent("a", &p, &[]), tests], vec![]);

    assert_eq!(rig.fake.tested.lock().unwrap().len(), 1, "never retried");
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("tests_failed"));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.task().status, TaskStatus::Blocked);

    rig.send(Command::Retry {
        run: id.clone(),
        node: "tests".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        rig.fake.tested.lock().unwrap()[1],
        ("tests".to_string(), vec!["cargo test".to_string()])
    );
}

#[test]
fn a_test_command_the_policy_denies_is_never_run() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            pipeline("tests", &["a"], &["cargo test", "sudo rm -rf /tmp/x"]),
        ],
        vec![],
    );
    assert!(rig.fake.tested.lock().unwrap().is_empty());
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("command_denied"));
}

#[test]
fn denied_commands_match_by_prefix_and_not_by_accident() {
    let denied = vec!["rm -rf /".to_string(), "sudo *".to_string()];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    assert!(denies("sudo ls"));
    assert!(denies("rm -rf /"));
    assert!(denies("rm -rf / --no-preserve-root"));
    assert!(!denies("sudoku"));
    assert!(!denies("rm -rf /tmp/x"));
    assert!(!denies("cargo test"));
    assert!(!denies("grep sudo notes.txt"));
    assert!(!denies("echo hello && cargo build"));
}

#[test]
fn denied_commands_are_not_hidden_by_shell_syntax() {
    let denied = vec!["rm -rf /".to_string(), "sudo *".to_string()];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    for hidden in [
        "true && sudo ls",
        "ls; sudo ls",
        "ls | sudo tee out",
        "ls\nsudo ls",
        "echo $(sudo ls)",
        "echo `sudo ls`",
        "env sudo ls",
        "env -i sudo ls",
        "FOO=1 sudo ls",
        "/usr/bin/sudo ls",
        r"C:\tools\sudo.exe ls",
        "'sudo' ls",
        "sudo",
        "sudo\tls",
        "rm -rf /*",
        "rm -rf //",
        "rm   -rf   /",
    ] {
        assert!(denies(hidden), "{hidden:?} should be denied");
    }
    // With nothing denied there is nothing to hide from.
    assert!(!super::engine::is_denied("echo $(date)", &[]));
}

// ---- Approvals ---------------------------------------------------------------

fn pending(rig: &Rig, run: &str) -> Approval {
    rig.store()
        .approvals(run)
        .unwrap()
        .into_iter()
        .find(|a| a.status == ApprovalStatus::Pending)
        .expect("a pending approval")
}

fn gated(rig: &mut Rig, expiry_hours: Option<u32>) -> String {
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

fn chain(rig: &Rig) -> Vec<FlowNode> {
    let p = worker(rig.store());
    vec![agent("a", &p, &[]), agent("b", &p, &["a"])]
}

#[test]
fn spending_the_budget_stops_the_run() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: 5.0,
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
fn the_flow_budget_can_only_tighten_the_project_budget() {
    let mut rig = Rig::new();
    rig.fake.script("a", vec![spent(1.5, 0)]);
    let nodes = chain(&rig);
    let settings = FlowSettings {
        budget_usd: 1.0,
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
            max_agent_runs: 1,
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
            max_total_tokens: 100,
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
        max_total_tokens: 100,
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
            max_total_tokens: 100,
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
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    assert_eq!(rig.engine.in_flight(), 1);

    rig.fake.clock.store(
        Budget::default().max_runtime_minutes as u64 * 60,
        Ordering::SeqCst,
    );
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
    workspace
        .store
        .set_provider_enabled("claude-code", true)
        .unwrap();
    workspace
        .store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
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
    let workspace = project::open(&dir.0).unwrap();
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
    store.set_provider_enabled("claude-code", true).unwrap();
    store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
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
    let run = prepare(store, &task.id, &flow.id).unwrap();

    let runner = Runner::spawn(&project::db_path(&dir.0), Arc::new(Fake::default())).unwrap();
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
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Hang, Step::Hang]);
    let first = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine
        .handle(Msg::Command(Command::Begin(first.clone())));
    rig.engine.handle(Msg::Command(Command::Cancel(first)));
    let second = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine
        .handle(Msg::Command(Command::Begin(second.clone())));

    // The first run's agent ends now, after the second run started.
    let late = rig.inbox.recv_timeout(Duration::from_secs(5)).unwrap();
    rig.engine.handle(late);

    // The second run still has its clock: the runtime budget stops it.
    rig.fake.clock.store(
        u64::from(Budget::default().max_runtime_minutes) * 60,
        Ordering::SeqCst,
    );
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
            max_total_tokens: 100,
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
            max_cost_per_task: 5.0,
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
            max_total_tokens: 100,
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
            max_agent_runs: 1,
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
    node.timeout_seconds = 10;
    let id = rig.prepare(vec![node], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));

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
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Stuck]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.engine.handle(Msg::Command(Command::Cancel(id)));
    assert_eq!(
        rig.engine.stopping(),
        1,
        "still counted: the process exists"
    );

    rig.fake.clock.store(5, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    assert_eq!(rig.engine.in_flight(), 0);
    rig.fake.release.store(true, Ordering::SeqCst);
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
