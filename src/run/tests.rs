//! Engine and `prepare` tests. A fake backend scripts what agents and test
//! commands return, so nothing here needs a provider or a paid call.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::project::{self, tests::Scratch};
use crate::store::tests::{agent_input, memory, task_input};

#[path = "dynamic_tests.rs"]
mod dynamic_nodes;

type AgentHook = Box<dyn Fn(&AgentJob) + Send + Sync>;

enum Step {
    Ok(AgentResult),
    Fail(Failure),
    /// Stopped for going over its limits.
    Over(AgentUsage),
    /// Fails after spending this much, as a client that was stopped late would.
    FailSpent(Failure, f64, u64),
    /// Runs until the engine cancels it, then reports what it spent meanwhile.
    HangSpent(f64, u64),
    SessionLost,
    HangSession,
    /// Runs until the engine cancels it.
    Hang,
    /// Ignores a stop request until `release` is set, like a client that will not die.
    Stuck(Option<f64>),
    /// Waits until this many agents run at once, so overlap does not depend on timing.
    Meet(usize),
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
    vcs: FakeVcs,
    /// Real Git instead of `vcs`, for the end to end test.
    real: Option<Box<dyn Vcs>>,
    /// Runs in an agent's worktree, before the agent ends.
    on_agent: Option<AgentHook>,
    /// Where each job ran: (node id, working directory).
    workdirs: Mutex<Vec<(String, std::path::PathBuf)>>,
    steps: Mutex<HashMap<String, VecDeque<Step>>>,
    tests: Mutex<HashMap<String, VecDeque<std::result::Result<bool, Failure>>>>,
    /// Node ids in the order their agents started.
    launched: Mutex<Vec<String>>,
    /// What each agent was told and could still spend: (node id, prompt, budget left).
    briefed: Mutex<Vec<(String, String, Option<f64>)>>,
    /// How each agent was started: (node id, may ask, session it continues).
    sessions: Mutex<Vec<(String, bool, Option<String>)>>,
    no_session: AtomicBool,
    native_recovery: AtomicBool,
    cumulative_cost: AtomicBool,
    limits: Mutex<Vec<(u32, u32, u32)>>,
    /// Test jobs that ran, as (node id, commands).
    tested: Mutex<Vec<(String, Vec<String>)>>,
    cancels: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>,
    running: AtomicUsize,
    most_running: AtomicUsize,
    clock: AtomicU64,
    release: std::sync::atomic::AtomicBool,
    /// A `Meet` step saw enough agents running.
    met: std::sync::atomic::AtomicBool,
    /// Runs once, the next time the engine reads the clock: another connection's work that
    /// lands at a chosen moment.
    on_seconds: Mutex<Option<Box<dyn FnOnce() + Send>>>,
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
    fn recovery_configured(&self, _: &AgentProfile) -> bool {
        self.native_recovery.load(Ordering::SeqCst)
    }

    fn session_available(&self, _job: &AgentJob, _id: &str) -> bool {
        !self.no_session.load(Ordering::SeqCst)
    }

    fn cumulative_session_cost(&self, _job: &AgentJob) -> bool {
        self.cumulative_cost.load(Ordering::SeqCst)
    }

    fn vcs(&self) -> &dyn Vcs {
        match &self.real {
            Some(real) => real.as_ref(),
            None => &self.vcs,
        }
    }

    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure> {
        self.limits.lock().unwrap().push((
            job.timeout_seconds,
            job.profile.limits.max_turns,
            job.profile.limits.max_tool_calls,
        ));
        self.workdirs
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.workdir.clone()));
        if let Some(hook) = &self.on_agent {
            hook(job);
        }
        self.launched.lock().unwrap().push(job.node_id.clone());
        self.sessions
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.asking, job.session.clone()));
        self.briefed.lock().unwrap().push((
            job.node_id.clone(),
            job.prompt.clone(),
            job.budget_left_usd,
        ));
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
            Some(Step::Fail(code)) => Err(code.into()),
            Some(kind @ (Step::SessionLost | Step::HangSession)) => {
                assert!(job.recovery_checkpoint.is_some());
                let code = if matches!(kind, Step::HangSession) {
                    while !job.cancel.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    "cancelled"
                } else {
                    "session_interrupted"
                };
                Err(AgentFailure {
                    session: Some("thread-original".into()),
                    usage: AgentUsage {
                        seconds: 3,
                        turns: 1,
                        tool_calls: 2,
                    },
                    cost_usd: Some(0.01),
                    ..code.into()
                })
            }
            Some(Step::Over(usage)) => Err(AgentFailure {
                usage,
                .."limit_exceeded".into()
            }),
            Some(Step::FailSpent(code, cost_usd, tokens)) => Err(AgentFailure {
                cost_usd: Some(cost_usd),
                tokens: Some(tokens),
                ..code.into()
            }),
            Some(Step::HangSpent(cost_usd, tokens)) => {
                while !job.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(AgentFailure {
                    cost_usd: Some(cost_usd),
                    tokens: Some(tokens),
                    .."cancelled".into()
                })
            }
            Some(Step::Hang) => {
                while !job.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err("cancelled".into())
            }
            Some(Step::Meet(n)) => {
                let deadline = Instant::now() + Duration::from_secs(20);
                while !self.met.load(Ordering::SeqCst) {
                    if self.running.load(Ordering::SeqCst) >= n {
                        self.met.store(true, Ordering::SeqCst);
                    }
                    if Instant::now() > deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(AgentResult::default())
            }
            Some(Step::Stuck(cost_usd)) => {
                while !self.release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(AgentFailure {
                    cost_usd,
                    .."cancelled".into()
                })
            }
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        outcome
    }

    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure> {
        self.workdirs
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.workdir.clone()));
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
            .map(|passed| TestResult {
                passed,
                report: Some(format!("tests of {}", job.node_id)),
            })
    }

    fn seconds(&self) -> u64 {
        if let Some(hook) = self.on_seconds.lock().unwrap().take() {
            hook();
        }
        self.clock.load(Ordering::SeqCst)
    }
}

const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

/// Git and `gh` for the engine tests: it records what it was asked and answers
/// from a script, and touches nothing on disk.
struct FakeVcs {
    repo: Mutex<std::result::Result<Repo, Failure>>,
    current_branch_result: Mutex<std::result::Result<Option<String>, Failure>>,
    changes_result: Mutex<std::result::Result<Changes, Failure>>,
    file_diff_result: Mutex<std::result::Result<FileDiff, Failure>>,
    commit_message_result: Mutex<std::result::Result<bool, Failure>>,
    merge_into_base_result: Mutex<std::result::Result<Merged, Failure>>,
    git_calls: Mutex<Vec<String>>,
    gh: AtomicBool,
    head: Mutex<String>,
    trees: Mutex<Vec<TreeSpec>>,
    commits: Mutex<Vec<(std::path::PathBuf, Author, String)>>,
    discards: Mutex<Vec<std::path::PathBuf>>,
    /// Merging anything fails with a conflict.
    conflict: AtomicBool,
    /// The remote already has the branch, and the pull request exists.
    pushed: AtomicBool,
    pull_request: AtomicBool,
    pushes: AtomicUsize,
    pr_created: Mutex<Vec<(String, String, String)>>,
    push_fails: AtomicBool,
    tree_fails: AtomicBool,
    removed: Mutex<Vec<String>>,
    /// Whether each try to remove worktrees was still wanted when it started.
    wanted: Mutex<Vec<bool>>,
    /// Tries that report worktrees left behind, before one that removes them all.
    leftovers: AtomicUsize,
    /// A try to remove worktrees waits here until it is cleared.
    remove_hold: AtomicBool,
    /// `push` waits here until it is cleared, and says it started.
    push_hold: AtomicBool,
    push_entered: AtomicBool,
}

impl Default for FakeVcs {
    fn default() -> Self {
        Self {
            repo: Mutex::new(Ok(Repo {
                head: BASE.into(),
                dirty: false,
            })),
            current_branch_result: Mutex::new(Ok(Some("main".into()))),
            changes_result: Mutex::new(Ok(Changes {
                files: Vec::new(),
                truncated: false,
            })),
            file_diff_result: Mutex::new(Ok(FileDiff {
                path: String::new(),
                text: String::new(),
                truncated: false,
            })),
            commit_message_result: Mutex::new(Ok(true)),
            merge_into_base_result: Mutex::new(Ok(Merged::UpToDate)),
            git_calls: Mutex::default(),
            gh: AtomicBool::new(true),
            head: Mutex::new(BASE.into()),
            trees: Mutex::default(),
            commits: Mutex::default(),
            discards: Mutex::default(),
            conflict: AtomicBool::default(),
            pushed: AtomicBool::default(),
            pull_request: AtomicBool::default(),
            pushes: AtomicUsize::default(),
            pr_created: Mutex::default(),
            push_fails: AtomicBool::default(),
            tree_fails: AtomicBool::default(),
            removed: Mutex::default(),
            wanted: Mutex::default(),
            leftovers: AtomicUsize::default(),
            remove_hold: AtomicBool::default(),
            push_hold: AtomicBool::default(),
            push_entered: AtomicBool::default(),
        }
    }
}

impl FakeVcs {
    fn tree(&self, name: &str) -> TreeSpec {
        let trees = self.trees.lock().unwrap();
        trees
            .iter()
            .rev()
            .find(|t| t.name == name)
            .cloned()
            .unwrap()
    }

    fn removed(&self) -> Vec<String> {
        self.removed.lock().unwrap().clone()
    }
}

impl Vcs for FakeVcs {
    fn resume_existing_worktree(
        &self,
        spec: &TreeSpec,
        _: &str,
    ) -> std::result::Result<std::path::PathBuf, Failure> {
        self.worktree(spec)
    }

    fn inspect(&self) -> std::result::Result<Repo, Failure> {
        self.repo.lock().unwrap().clone()
    }

    fn gh_available(&self) -> bool {
        self.gh.load(Ordering::SeqCst)
    }

    fn head(&self) -> std::result::Result<String, Failure> {
        Ok(self.head.lock().unwrap().clone())
    }

    fn branch_head(&self, branch: &str) -> std::result::Result<String, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("branch_head:{branch}"));
        self.head()
    }

    fn current_branch(&self) -> std::result::Result<Option<String>, Failure> {
        self.git_calls.lock().unwrap().push("current_branch".into());
        self.current_branch_result.lock().unwrap().clone()
    }

    fn changes(&self, dir: &std::path::Path, base: &str) -> std::result::Result<Changes, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("changes:{}:{base}", dir.display()));
        self.changes_result.lock().unwrap().clone()
    }

    fn file_diff(
        &self,
        dir: &std::path::Path,
        base: &str,
        path: &str,
    ) -> std::result::Result<FileDiff, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("file_diff:{}:{base}:{path}", dir.display()));
        self.file_diff_result.lock().unwrap().clone()
    }

    fn commit_message(
        &self,
        dir: &std::path::Path,
        author: &Author,
        message: &str,
    ) -> std::result::Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("commit_message:{}", dir.display()));
        self.commits
            .lock()
            .unwrap()
            .push((dir.to_path_buf(), author.clone(), message.to_owned()));
        *self.commit_message_result.lock().unwrap()
    }

    fn merge_into_base(
        &self,
        dir: &std::path::Path,
        branch: &str,
        base_branch: &str,
    ) -> std::result::Result<Merged, Failure> {
        self.git_calls.lock().unwrap().push(format!(
            "merge_into_base:{}:{branch}:{base_branch}",
            dir.display()
        ));
        self.merge_into_base_result.lock().unwrap().clone()
    }

    fn worktree(&self, spec: &TreeSpec) -> std::result::Result<std::path::PathBuf, Failure> {
        self.trees.lock().unwrap().push(spec.clone());
        if self.tree_fails.load(Ordering::SeqCst) {
            return Err("worktree_failed");
        }
        if !spec.merge.is_empty() && self.conflict.load(Ordering::SeqCst) {
            return Err("merge_conflict");
        }
        Ok(std::path::PathBuf::from("fake")
            .join(&spec.run_id)
            .join(&spec.name))
    }

    fn commit(
        &self,
        dir: &std::path::Path,
        author: &Author,
        message: &str,
    ) -> std::result::Result<(), Failure> {
        let entry = (dir.to_path_buf(), author.clone(), message.to_owned());
        self.commits.lock().unwrap().push(entry);
        Ok(())
    }

    fn discard(&self, dir: &std::path::Path) -> std::result::Result<(), Failure> {
        self.discards.lock().unwrap().push(dir.to_path_buf());
        Ok(())
    }

    fn remote_has(&self, _: &str) -> std::result::Result<bool, Failure> {
        Ok(self.pushed.load(Ordering::SeqCst))
    }

    fn push(&self, _: &str) -> std::result::Result<(), Failure> {
        self.push_entered.store(true, Ordering::SeqCst);
        while self.push_hold.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.push_fails.load(Ordering::SeqCst) {
            return Err("push_failed");
        }
        self.pushes.fetch_add(1, Ordering::SeqCst);
        self.pushed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn pull_request_exists(&self, _: &str) -> std::result::Result<bool, Failure> {
        Ok(self.pull_request.load(Ordering::SeqCst))
    }

    fn open_pull_request(
        &self,
        branch: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<(), Failure> {
        let entry = (branch.to_owned(), title.to_owned(), body.to_owned());
        self.pr_created.lock().unwrap().push(entry);
        self.pull_request.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn remove_worktrees(&self, run_id: &str, current: &dyn Fn() -> bool) -> bool {
        let wanted = current();
        self.wanted.lock().unwrap().push(wanted);
        while self.remove_hold.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !wanted {
            return true;
        }
        self.removed.lock().unwrap().push(run_id.to_owned());
        let left = self.leftovers.load(Ordering::SeqCst);
        if left > 0 {
            self.leftovers.store(left - 1, Ordering::SeqCst);
            return false;
        }
        true
    }
}

/// An engine with its inbox and notices in the test's hands.
struct Rig {
    engine: Engine,
    inbox: Receiver<Msg>,
    notices: Receiver<Notice>,
    fake: Arc<Fake>,
    /// How long `pump` waits for a job to report. Real Git needs more than a fake.
    patience: Duration,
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
        Self::with_fake(store, Fake::default())
    }

    fn with_fake(store: Store, fake: Fake) -> Self {
        let fake = Arc::new(fake);
        let (tx, inbox) = mpsc::channel();
        let (notice_tx, notices) = mpsc::channel();
        let engine = Engine::new(store, fake.clone(), tx, notice_tx);
        Self {
            engine,
            inbox,
            notices,
            fake,
            patience: Duration::from_secs(5),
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
                .recv_timeout(self.patience)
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
            Notice::Changed(_) | Notice::ThreadRunStarted { .. } => None,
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
        prepare(store, self.fake.vcs(), &task.id, &flow.id)
            .unwrap()
            .id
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
    let refused = |flow: &str| prepare(store, rig.fake.vcs(), &task.id, flow).unwrap_err();

    let mut orchestrated = agent("a", &profile, &[]);
    orchestrated.spawn.policy = SpawnPolicy::Orchestrator;
    assert_eq!(
        refused(&make(vec![orchestrated])),
        Error::Validation("node_not_runnable")
    );
    assert_eq!(
        refused(&make(vec![plain("i", NodeKind::DynamicFanout, &[])])),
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
        Error::Validation("provider_disabled")
    );
    store.set_provider_enabled("claude-code", true).unwrap();
    store
        .record_check("claude-code", ProviderStatus::Configured, None)
        .unwrap();
    assert_eq!(
        refused(&make(vec![agent("a", &profile, &[])])),
        Error::Validation("provider_not_checked")
    );
    store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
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
    let run = prepare(rig.store(), rig.fake.vcs(), &task.id, &good).unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
    assert_eq!(
        prepare(rig.store(), rig.fake.vcs(), &task.id, &good).unwrap_err(),
        Error::Validation("run_active")
    );
    assert_eq!(rig.store().runs().unwrap().len(), 1);
}

#[test]
fn a_run_is_refused_when_the_client_cannot_enforce_a_permission() {
    let rig = Rig::new();
    let store = rig.store();
    let task = store.create_task(task_input("T")).unwrap();
    let flow_of = |profile: &str| {
        store
            .create_flow(FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![agent("a", profile, &[])],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap()
            .id
    };
    let make = |provider: &str, edit: &dyn Fn(&mut crate::model::AgentInput)| {
        let mut input = agent_input("Picky", "worker");
        input.model_policy.provider = provider.into();
        if provider == "codex" {
            input.model_policy.model = "default".into();
        }
        edit(&mut input);
        flow_of(&store.create_agent(input).unwrap().id)
    };
    let prepare_it = |flow: &str| prepare(store, rig.fake.vcs(), &task.id, flow);
    let not_enforceable = Error::Validation("permission_not_enforceable");
    // The project allows the network, so what a profile asks for is what counts.
    let mut policy = store.tool_policy().unwrap();
    policy.network_mode = NetworkMode::Unrestricted;
    store.save_tool_policy(&policy).unwrap();

    for edit in [
        (&|i: &mut crate::model::AgentInput| i.permissions.secrets = SecretsMode::Selected)
            as &dyn Fn(&mut crate::model::AgentInput),
        &|i| i.permissions.git.push = true,
        &|i| i.permissions.filesystem.allowed_paths = vec!["src/**".into()],
        &|i| i.permissions.network = NetworkMode::Allowlist,
        // The shell tool is not confined, so it needs a profile that may do anything.
        &|i| i.permissions.shell_execute = true,
    ] {
        let flow = make("claude-code", edit);
        assert_eq!(prepare_it(&flow).unwrap_err(), not_enforceable);
    }
    // A model name that is not plain text is never put on a command line.
    let flow = make("claude-code", &|i| {
        i.model_policy.model = "opus&calc".into()
    });
    assert_eq!(
        prepare_it(&flow).unwrap_err(),
        Error::Validation("node_not_runnable")
    );
    assert!(store.runs().unwrap().is_empty());
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);

    // Codex has no rules for the default policy's denied paths, so it is refused
    // until the operator takes them out of the policy.
    store.set_provider_enabled("codex", true).unwrap();
    store
        .record_check("codex", ProviderStatus::Available, Some("1".into()))
        .unwrap();
    let flow = make("codex", &|_| {});
    assert_eq!(prepare_it(&flow).unwrap_err(), not_enforceable);
    let mut policy = store.tool_policy().unwrap();
    policy.denied_paths.clear();
    policy.denied_commands.clear();
    store.save_tool_policy(&policy).unwrap();
    let run = prepare_it(&flow).unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    // The run took the policy it was checked against.
    assert!(run.tool_policy.denied_paths.is_empty());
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
    rig.fake
        .script("wide", vec![Step::Meet(3), Step::Meet(3), Step::Meet(3)]);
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

/// A reviewer's answer: it asks for changes, with these findings.
fn asking(findings: &[(&str, &str)]) -> Step {
    let findings: Vec<_> = findings
        .iter()
        .map(|(path, message)| serde_json::json!({"path": path, "message": message}))
        .collect();
    let report = serde_json::json!({
        "version": "ReviewReport.v1", "verdict": "changes_requested", "findings": findings
    });
    Step::Ok(AgentResult {
        verdict: Some(Verdict::ChangesRequested),
        report: Some(report.to_string()),
        ..AgentResult::default()
    })
}

fn prompts_of(rig: &Rig, node: &str) -> Vec<String> {
    let briefed = rig.fake.briefed.lock().unwrap();
    briefed
        .iter()
        .filter(|b| b.0 == node)
        .map(|b| b.1.clone())
        .collect()
}

#[test]
fn what_a_reviewer_asked_for_reaches_the_nodes_that_run_again() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            asking(&[("src/a.rs", "FIRST-FINDING"), ("", "whole change")]),
            asking(&[("src/b.rs", "SECOND-FINDING")]),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![
        agent("plan", &p, &[]),
        agent("work", &p, &["plan"]),
        agent("review", &p, &["work"]),
    ];
    let id = rig.start(flow, vec![rework("review", "work", 2)]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);

    let work = prompts_of(&rig, "work");
    assert_eq!(work.len(), 3);
    assert!(
        !work[0].contains("Review feedback"),
        "nothing to address yet"
    );
    assert!(work[1].contains("# Review feedback to address"));
    assert!(work[1].contains("src/a.rs: FIRST-FINDING") && work[1].contains("whole change"));
    // Later, both rounds are there, the newest first.
    let (second, first) = (
        work[2].find("SECOND-FINDING").unwrap(),
        work[2].find("FIRST-FINDING").unwrap(),
    );
    assert!(second < first);
    assert!(work[2].contains("Round 2, from review") && work[2].contains("Round 1, from review"));
    // The step before the rework target is not sent back, so it has nothing to read.
    assert!(!prompts_of(&rig, "plan")[0].contains("FINDING"));
    // The reviewer sees what it asked for before.
    assert!(prompts_of(&rig, "review")[1].contains("FIRST-FINDING"));
    // The notes outlive the resets of the nodes.
    let run = rig.run(&id);
    assert_eq!(run.rework_notes.len(), 2);
    assert_eq!(run.rework_notes[1].loop_number, 2);
    assert_eq!(run.rework_notes[1].to, "work");
}

#[test]
fn rework_notes_are_bounded_in_count_and_in_size() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let long = "x".repeat(1_000);
    let many: Vec<(&str, &str)> = (0..40).map(|_| ("p", long.as_str())).collect();
    let steps: Vec<Step> = (0..10).map(|_| asking(&many)).collect();
    rig.fake.script("review", steps);
    let settings = FlowSettings {
        max_rework_loops: 10,
        ..FlowSettings::default()
    };
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: 100,
            ..Budget::default()
        })
        .unwrap();
    let id = rig.start_with(
        vec![agent("work", &p, &[]), agent("review", &p, &["work"])],
        vec![rework("review", "work", 10)],
        settings,
    );
    let run = rig.run(&id);
    assert_eq!(run.rework_loops, vec![10]);
    assert_eq!(run.rework_notes.len(), MAX_REWORK_NOTES);
    assert_eq!(run.rework_notes[0].loop_number, 3, "the oldest went first");
    for note in &run.rework_notes {
        assert!(
            note.findings.len() <= MAX_NOTE_BYTES + 40,
            "{}",
            note.findings.len()
        );
    }
    let last = prompts_of(&rig, "work").pop().unwrap();
    assert!(last.len() < 64 * 1024, "{}", last.len());
}

#[test]
fn a_run_stored_before_rework_notes_still_loads() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    assert!(
        value
            .as_object_mut()
            .unwrap()
            .remove("rework_notes")
            .is_some()
    );
    let run: Run = serde_json::from_value(value).unwrap();
    assert!(run.rework_notes.is_empty());
    // The reports of a node, which are newer than the first runs, load without them too.
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    value["nodes"][0].as_object_mut().unwrap().remove("reports");
    assert!(serde_json::from_value::<Run>(value).is_ok());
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

// ---- Reports and prompts ------------------------------------------------------------------

fn reporting(text: &str) -> Step {
    Step::Ok(AgentResult {
        report: Some(text.into()),
        ..AgentResult::default()
    })
}

#[test]
fn a_nodes_report_is_stored_and_told_to_the_steps_after_it() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("plan", vec![reporting("REPORT-OF-PLAN")]);
    let id = rig.start(
        vec![
            agent("plan", &p, &[]),
            agent("work", &p, &["plan"]),
            agent("review", &p, &["work"]),
            pipeline("tests", &["review"], &["cargo test"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.node(&id, "plan").reports, ["REPORT-OF-PLAN"]);
    assert!(rig.node(&id, "work").reports.is_empty());
    // The pipeline's report is stored too.
    assert_eq!(rig.node(&id, "tests").reports, ["tests of tests"]);

    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let prompt = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().1.clone();
    // The task is in every prompt, and a report only in the prompts of what comes after it.
    assert!(prompt("plan").contains("Do it"));
    assert!(!prompt("plan").contains("REPORT-OF-PLAN"));
    assert!(prompt("work").contains("REPORT-OF-PLAN"));
    assert!(prompt("review").contains("REPORT-OF-PLAN"));
}

#[test]
fn the_tools_of_an_agent_are_in_its_prompt_and_in_no_other() {
    let mut rig = Rig::new();
    let store = rig.store();
    let mut policy = store.tool_policy().unwrap();
    for (name, command) in [("Tests", "cargo test"), ("Status", "git status")] {
        policy.tools.push(Tool {
            id: String::new(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            enabled: true,
        });
    }
    let policy = store.save_tool_policy(&policy).unwrap();
    let mut input = agent_input("Tooled", "worker");
    input.permissions.tools = vec![policy.tools[0].id.clone()];
    let tooled = store.create_agent(input).unwrap().id;
    let plain_agent = worker(store);
    let id = rig.start(
        vec![
            agent("tooled", &tooled, &[]),
            agent("plain", &plain_agent, &["tooled"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let prompt = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().1.clone();
    assert!(prompt("tooled").contains("`cargo test`"));
    assert!(!prompt("tooled").contains("git status"));
    assert!(!prompt("plain").contains("# Tools"));
}

#[test]
fn a_blocked_test_pipeline_keeps_its_report_and_a_retry_starts_without_it() {
    let mut rig = Rig::new();
    rig.fake.script_tests("tests", vec![Ok(false), Ok(true)]);
    let id = rig.start(vec![pipeline("tests", &[], &["cargo test"])], vec![]);
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.reports, ["tests of tests"]);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "tests".into(),
    });
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Succeeded);
    assert_eq!(node.reports.len(), 1, "the second start's, not both");
}

#[test]
fn an_agent_is_told_what_the_run_may_still_spend() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![spent(4.0, 10)]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &["a"])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let left = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().2.unwrap();
    // The project's limit is 10, and the flow's 25 can only tighten it.
    assert!((left("a") - 10.0).abs() < 1e-9);
    assert!((left("b") - 6.0).abs() < 1e-9);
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
    // The report of the failed commands is kept: it is the only place their output goes.
    assert_eq!(node.reports, ["tests of tests"]);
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

#[test]
fn denied_commands_are_not_dodged_by_case_extensions_or_trailing_dots() {
    let denied = vec![
        "rm -rf /".to_string(),
        "sudo *".to_string(),
        "npm publish".to_string(),
    ];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    for dodge in [
        "SUDO ls",
        "Sudo ls",
        "Sudo.EXE ls",
        "sudo.cmd ls",
        "sudo.bat ls",
        "sudo.com ls",
        "sudo. ls",
        "sudo.. ls",
        "\"sudo.\" ls",
        "SUDO.CMD",
        "sudo.exe.cmd ls",
        r"C:\Tools\SUDO.EXE ls",
        "/usr/bin/Sudo ls",
        "npm.cmd publish",
        "NPM.CMD publish --tag x",
        "Npm.Exe PUBLISH",
        "env SUDO.exe ls",
        "RM -RF /",
        "rm.exe -rf /",
        "echo ok && Sudo.Cmd ls",
    ] {
        assert!(denies(dodge), "{dodge:?} should be denied");
    }
    for fine in [
        "sudoku",
        "npm install",
        "npm.cmd install",
        "cargo test",
        "rm -rf /tmp/x",
    ] {
        assert!(!denies(fine), "{fine:?} should pass");
    }
    // The entries are read the same way: whatever case or extension they are written with.
    for entry in ["SUDO *", "sudo.exe *", "Sudo.Cmd *", "sudo. *"] {
        let denied = vec![entry.to_string()];
        assert!(super::engine::is_denied("sudo ls", &denied), "{entry}");
        assert!(super::engine::is_denied("SUDO.CMD ls", &denied), "{entry}");
        assert!(!super::engine::is_denied("sudoku", &denied), "{entry}");
    }
    let publish = vec!["NPM.CMD  publish".to_string()];
    assert!(super::engine::is_denied("npm publish", &publish));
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
fn what_a_failed_attempt_spent_counts_and_a_retry_can_cross_the_limit() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: 10.0,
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

    rig.until(|rig| rig.fake.started() == 1);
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
    let fake = Arc::new(Fake::default());
    let run = prepare(store, fake.vcs(), &task.id, &flow.id).unwrap();

    let runner = Runner::spawn(&project::db_path(&dir.0), fake).unwrap();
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
    rig.until(|rig| rig.fake.started() == 1);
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
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Stuck(Some(0.375))]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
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

// ---- Git: starting, worktrees, integration, source control ------------------------------

/// A profile that may write, so its changes are committed.
fn writer(store: &Store) -> String {
    let mut input = agent_input("Wanda Worker", "worker");
    input.limits.max_instances = 4;
    input.permissions.filesystem.write = true;
    store.create_agent(input).unwrap().id
}

fn instances(mut node: FlowNode, n: u32) -> FlowNode {
    node.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: n,
        max_instances: n,
        concurrency_cap: n,
    };
    node
}

fn automatic() -> FlowSettings {
    FlowSettings {
        mode: FlowMode::Automatic,
        ..FlowSettings::default()
    }
}

/// `work`, an integration of it, and the source control step after that.
fn shipping(rig: &Rig) -> Vec<FlowNode> {
    let w = writer(rig.store());
    vec![
        agent("work", &w, &[]),
        plain("merge", NodeKind::Integration, &["work"]),
        plain("ship", NodeKind::SourceControl, &["merge"]),
    ]
}

fn detail_of(rig: &Rig, run: &str, kind: EventKind) -> Vec<Option<String>> {
    rig.store()
        .events(run)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.detail)
        .collect()
}

fn fake_dir(run: &str, name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from("fake").join(run).join(name)
}

#[test]
fn a_run_needs_git_a_repository_with_a_commit_and_gh_for_source_control() {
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
    let plain_flow = make(vec![agent("a", &w, &[])]);
    let shipping = make(vec![
        agent("a", &w, &[]),
        plain("merge", NodeKind::Integration, &["a"]),
        plain("ship", NodeKind::SourceControl, &["merge"]),
    ]);
    let vcs = &rig.fake.vcs;
    let try_run = |flow: &str| prepare(store, rig.fake.vcs(), &task.id, flow).map(|r| r.id);

    for code in ["git_missing", "not_a_git_repo"] {
        *vcs.repo.lock().unwrap() = Err(code);
        assert_eq!(try_run(&plain_flow), Err(Error::Validation(code)));
    }
    *vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: false,
    });

    // gh is needed only for a flow that opens a pull request.
    vcs.gh.store(false, Ordering::SeqCst);
    assert_eq!(try_run(&shipping), Err(Error::Validation("gh_missing")));
    assert!(store.runs().unwrap().is_empty(), "nothing was created");
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);
    let run = try_run(&plain_flow).unwrap();
    store.interrupt_runs().unwrap();
    assert!(store.run(&run).is_ok());
    vcs.gh.store(true, Ordering::SeqCst);
    assert!(try_run(&shipping).is_ok());
}

#[test]
fn a_run_records_the_base_commit_and_branch_and_warns_about_uncommitted_changes() {
    let mut rig = Rig::new();
    *rig.fake.vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: true,
    });
    let w = writer(rig.store());
    let id = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let run = rig.run(&id);
    assert_eq!(run.base_commit, BASE);
    assert_eq!(run.branch, format!("saio/{}-{}", run.task.id, id));
    assert_eq!(
        rig.kinds(&id),
        vec![EventKind::RunCreated, EventKind::Warning]
    );
    assert_eq!(
        detail_of(&rig, &id, EventKind::Warning),
        vec![Some("uncommitted_changes".to_owned())]
    );
    // Uncommitted changes never block the run.
    rig.send(Command::Begin(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_node_id_that_could_escape_a_ref_or_a_path_is_refused_at_start() {
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let mut refused = 0;
    for bad in ["..", "-x", "a..b", "Upper", "a b", "a/b", "x.lock"] {
        for kind in [
            NodeKind::Agent,
            NodeKind::TestPipeline,
            NodeKind::Integration,
        ] {
            let mut node = plain(bad, kind, &[]);
            node.profile_id = (kind == NodeKind::Agent).then(|| w.clone());
            let flow = FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![node],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            };
            // A definition the editor refuses never reaches a run at all.
            let Ok(flow) = store.create_flow(flow) else {
                continue;
            };
            assert_eq!(
                prepare(store, rig.fake.vcs(), &task.id, &flow.id).unwrap_err(),
                Error::Validation("node_not_runnable"),
                "{bad} {kind:?}"
            );
            refused += 1;
        }
    }
    assert!(refused > 0, "the flow editor accepts these ids");
    assert!(store.runs().unwrap().is_empty());
}

#[test]
fn every_instance_runs_in_its_own_worktree_and_a_writer_is_committed_as_its_profile() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let id = rig.start(
        vec![
            instances(agent("work", &w, &[]), 2),
            agent("look", &r, &["work"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let vcs = &rig.fake.vcs;

    for n in 0..2 {
        let tree = vcs.tree(&format!("work-{n}"));
        assert_eq!(tree.branch, Some(format!("saio/{id}/work-{n}")));
        assert_eq!((tree.start, tree.base), (None, BASE.to_owned()));
        assert!(tree.merge.is_empty());
    }
    let look = vcs.tree("look-0");
    assert_eq!(look.branch, Some(format!("saio/{id}/look-0")));

    // Each job ran where its worktree is.
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    assert_eq!(dirs.len(), 3);
    for (node, dir) in dirs {
        let known = [
            fake_dir(&id, "work-0"),
            fake_dir(&id, "work-1"),
            fake_dir(&id, "look-0"),
        ];
        assert!(known.contains(&dir), "{node} {dir:?}");
    }

    // The writer's two instances are committed as the profile, the reader's is discarded.
    let commits = vcs.commits.lock().unwrap().clone();
    assert_eq!(commits.len(), 2);
    for (dir, author, message) in commits {
        assert!(dir == fake_dir(&id, "work-0") || dir == fake_dir(&id, "work-1"));
        assert_eq!(author.name, "Wanda Worker");
        assert_eq!(author.email, format!("{w}@saio.invalid"));
        assert!(message.starts_with("saio: "), "{message}");
    }
    assert_eq!(*vcs.discards.lock().unwrap(), vec![fake_dir(&id, "look-0")]);
}

#[test]
fn a_read_only_role_is_committed_only_when_the_node_confirms_it_may_write() {
    let mut rig = Rig::new();
    let mut input = agent_input("Reviewer", "reviewer");
    input.output_schema = "ReviewReport.v1".into();
    input.permissions.filesystem.write = true;
    let p = rig.store().create_agent(input).unwrap().id;
    let reader = worker(rig.store());
    let mut node = agent("a", &p, &[]);
    node.write_override = true;
    let id = rig.start(vec![node, agent("b", &reader, &["a"])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let commits = rig.fake.vcs.commits.lock().unwrap().clone();
    assert_eq!(commits.len(), 1, "only `a` confirmed the override");
    assert!(commits[0].0.ends_with("a-0"));
    assert!(rig.fake.vcs.discards.lock().unwrap()[0].ends_with("b-0"));
}

#[test]
fn integration_merges_the_writers_in_node_order_and_later_stages_start_from_the_run_branch() {
    let mut rig = Rig::new();
    let (w, r) = (writer(rig.store()), worker(rig.store()));
    let id = rig.start(
        vec![
            agent("plan", &r, &[]),
            agent("one", &w, &["plan"]),
            agent("two", &w, &["plan"]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            agent("review", &r, &["merge"]),
            pipeline("tests", &["merge"], &["cargo test"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let vcs = &rig.fake.vcs;

    // The run branch comes from the base commit, with the writers merged, never the planner.
    let merge = vcs.tree("merge-0");
    assert_eq!(merge.branch.as_deref(), Some(run.branch.as_str()));
    assert_eq!(
        (merge.start.clone(), merge.base.clone()),
        (None, BASE.to_owned())
    );
    assert_eq!(
        merge.merge,
        vec![format!("saio/{id}/one-0"), format!("saio/{id}/two-0")]
    );
    // The first stage starts from the base commit, later stages from the run branch.
    assert_eq!(vcs.tree("one-0").start, None);
    let review = vcs.tree("review-0");
    assert_eq!(review.start.as_deref(), Some(run.branch.as_str()));
    assert!(review.merge.is_empty());
    // The tests run detached, on the run branch, and carry that folder.
    let tests = vcs.tree("tests-0");
    assert_eq!(tests.branch, None);
    assert_eq!(tests.start.as_deref(), Some(run.branch.as_str()));
    assert_eq!(tests.merge, merge.merge);
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    let tested = dirs.iter().find(|(node, _)| node == "tests").unwrap();
    assert_eq!(tested.1, fake_dir(&id, "tests-0"));
}

#[test]
fn tests_without_an_integration_run_on_the_merged_work_they_follow() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let id = rig.start(
        vec![
            instances(agent("work", &w, &[]), 2),
            pipeline("tests", &["work"], &["cargo test"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let tests = rig.fake.vcs.tree("tests-0");
    assert_eq!(tests.start, None);
    assert_eq!(tests.merge.len(), 2);
}

#[test]
fn a_conflict_fails_integration_with_its_code_and_a_retry_can_succeed() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.vcs.conflict.store(true, Ordering::SeqCst);
    let id = rig.start(
        vec![
            agent("one", &w, &[]),
            agent("two", &w, &[]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            agent("after", &w, &["merge"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    let merge = run.node("merge").unwrap();
    assert_eq!(merge.status, NodeStatus::Blocked);
    assert_eq!(merge.failure.as_deref(), Some("merge_conflict"));
    assert_eq!(
        detail_of(&rig, &id, EventKind::NodeFailed),
        vec![Some("merge_conflict".to_owned())]
    );
    assert_eq!(run.node("after").unwrap().status, NodeStatus::Pending);
    assert_eq!(rig.task().status, TaskStatus::Blocked);

    rig.fake.vcs.conflict.store(false, Ordering::SeqCst);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "merge".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_worktree_that_cannot_be_made_fails_the_node_before_the_agent_runs() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.vcs.tree_fails.store(true, Ordering::SeqCst);
    let id = rig.start(vec![agent("a", &w, &[])], vec![]);
    let node = rig.node(&id, "a");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("worktree_failed"));
    assert!(rig.fake.launched().is_empty());
}

#[test]
fn drift_is_recorded_when_integration_is_reached_and_the_run_goes_on_without_rebasing() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    *rig.fake.vcs.head.lock().unwrap() = "f".repeat(40);
    let id = rig.start(
        vec![
            agent("work", &w, &[]),
            plain("merge", NodeKind::Integration, &["work"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.base_commit, BASE, "the base commit is not moved");
    let drift: Vec<_> = rig
        .store()
        .events(&id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EventKind::Drift)
        .collect();
    assert_eq!(drift.len(), 1);
    assert_eq!(drift[0].detail.as_deref(), Some("integration"));
    assert_eq!(drift[0].node_id.as_deref(), Some("merge"));
    assert_eq!(rig.fake.vcs.tree("merge-0").base, BASE);
}

#[test]
fn no_drift_is_recorded_when_head_is_the_base_commit() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    assert!(!rig.kinds(&id).contains(&EventKind::Drift));
}

#[test]
fn a_push_and_a_pull_request_each_ask_for_their_own_approval_even_in_automatic_mode() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let fake = rig.fake.clone();
    let vcs = &fake.vcs;

    // Nothing leaves the machine before the operator says so.
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::AwaitingApproval);
    let push = pending(&rig, &id);
    assert_eq!(push.action, ApprovalAction::Push);
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 0);

    rig.send(Command::Approve(push.id.clone()));
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 1);
    assert!(vcs.pr_created.lock().unwrap().is_empty());
    // The push approval does not cover the pull request.
    let pr = pending(&rig, &id);
    assert_eq!(pr.action, ApprovalAction::OpenPullRequest);
    assert_ne!(pr.id, push.id);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);

    rig.send(Command::Approve(pr.id));
    let created = vcs.pr_created.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    let run = rig.run(&id);
    assert_eq!(created[0].0, run.branch);
    assert_eq!(created[0].1, "Do it", "the task title, as data");
    assert!(created[0].2.contains(&id));
    assert_eq!(run.status, RunStatus::Succeeded);
    let kinds = rig.kinds(&id);
    assert!(kinds.contains(&EventKind::BranchPushed));
    assert!(kinds.contains(&EventKind::PullRequestOpened));
    assert_eq!(rig.store().approvals(&id).unwrap().len(), 2);
}

#[test]
fn a_rejected_push_blocks_the_node_and_pushes_nothing_until_it_is_approved_again() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let first = pending(&rig, &id);
    rig.send(Command::Reject(first.id.clone()));
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("approval_rejected"));
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);

    rig.send(Command::Retry {
        run: id.clone(),
        node: "ship".into(),
    });
    let second = pending(&rig, &id);
    assert_eq!(second.action, ApprovalAction::Push);
    assert_ne!(second.id, first.id, "a retry asks again");
}

#[test]
fn a_push_that_fails_blocks_the_node_with_its_code() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    rig.fake.vcs.push_fails.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    rig.send(Command::Approve(pending(&rig, &id).id));
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("push_failed"));
    assert!(!rig.kinds(&id).contains(&EventKind::BranchPushed));
}

#[test]
fn after_an_interruption_what_the_remote_already_has_is_skipped() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    rig.send(Command::Approve(pending(&rig, &id).id));
    let pr = pending(&rig, &id);
    assert_eq!(pr.action, ApprovalAction::OpenPullRequest);
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 1);

    // The app closes before the pull request is opened.
    rig.send(Command::Shutdown);
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(
        rig.store().approval(&pr.id).unwrap().status,
        ApprovalStatus::Withdrawn
    );

    // Resuming finds the branch on the remote, so only the pull request is asked.
    rig.send(Command::Resume(id.clone()));
    assert_eq!(
        rig.fake.vcs.pushes.load(Ordering::SeqCst),
        1,
        "not pushed twice"
    );
    let again = pending(&rig, &id);
    assert_eq!(again.action, ApprovalAction::OpenPullRequest);
    assert_ne!(again.id, pr.id);
    assert_eq!(
        detail_of(&rig, &id, EventKind::Reconciled),
        vec![Some("push".to_owned())]
    );
    assert_eq!(rig.node(&id, "work").status, NodeStatus::Succeeded);
    assert_eq!(
        rig.fake.launched(),
        vec!["work"],
        "finished nodes are not rerun"
    );

    rig.send(Command::Approve(again.id));
    assert_eq!(rig.fake.vcs.pr_created.lock().unwrap().len(), 1);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_branch_and_a_pull_request_that_already_exist_ask_for_nothing() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(rig.store().approvals(&id).unwrap().is_empty());
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);
    assert!(rig.fake.vcs.pr_created.lock().unwrap().is_empty());
    assert_eq!(
        detail_of(&rig, &id, EventKind::Reconciled),
        vec![Some("push".to_owned()), Some("pull_request".to_owned())]
    );
}

#[test]
fn drift_is_recorded_before_the_push_is_asked() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    *rig.fake.vcs.head.lock().unwrap() = "e".repeat(40);
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(
        detail_of(&rig, &id, EventKind::Drift),
        vec![Some("integration".to_owned()), Some("push".to_owned())]
    );
    assert_eq!(pending(&rig, &id).action, ApprovalAction::Push);
}

#[test]
fn worktrees_are_removed_when_a_run_succeeds_fails_is_cancelled_or_is_interrupted() {
    fn removed_for(rig: &mut Rig, id: &str) {
        let id = id.to_owned();
        rig.until(move |rig| rig.fake.vcs.removed().contains(&id));
    }

    let mut rig = Rig::new();
    let w = writer(rig.store());
    let done = rig.start(vec![agent("a", &w, &[])], vec![]);
    assert_eq!(rig.run(&done).status, RunStatus::Succeeded);
    removed_for(&mut rig, &done);

    // Failed: the budget stops it.
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: 100,
            on_threshold: BudgetAction::Stop,
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let failed = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&failed).status, RunStatus::Failed);
    removed_for(&mut rig, &failed);

    // Cancelled while an agent runs.
    rig.fake.script("a", vec![Step::Hang]);
    let cancelled = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let seen = rig.fake.started();
    rig.engine
        .handle(Msg::Command(Command::Begin(cancelled.clone())));
    rig.until(|rig| rig.fake.started() == seen + 1);
    rig.engine
        .handle(Msg::Command(Command::Cancel(cancelled.clone())));
    removed_for(&mut rig, &cancelled);

    // Interrupted by the app closing: removed before the engine returns.
    rig.fake.script("a", vec![Step::Hang]);
    let cut = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let seen = rig.fake.started();
    rig.engine.handle(Msg::Command(Command::Begin(cut.clone())));
    rig.until(|rig| rig.fake.started() == seen + 1);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    assert!(rig.fake.vcs.removed().contains(&cut));
}

// ---- Real Git under the engine -------------------------------------------------------

#[test]
fn a_run_on_a_real_repository_integrates_the_workers_and_leaves_the_project_alone() {
    use std::process::Command as Process;

    let (dir, home) = (Scratch::new("real"), Scratch::new("real-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Process::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let workspace = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    workspace
        .store
        .set_provider_enabled("claude-code", true)
        .unwrap();
    workspace
        .store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    let real = super::git::Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let fake = Fake {
        real: Some(Box::new(real)),
        on_agent: Some(Box::new(|job: &AgentJob| {
            fs::write(job.workdir.join(format!("{}.txt", job.node_id)), "work\n").unwrap();
        })),
        ..Fake::default()
    };
    let mut rig = Rig::with_fake(Store::open(&project::db_path(&dir.0)).unwrap(), fake);
    rig.patience = Duration::from_secs(120);
    let w = writer(rig.store());
    let id = rig.start(
        vec![
            agent("one", &w, &[]),
            agent("two", &w, &[]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            // A second integration rebuilds the run branch while the first one's worktree exists.
            plain("merge-again", NodeKind::Integration, &["merge"]),
            pipeline("tests", &["merge-again"], &["cargo test"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    let trail: Vec<_> = rig
        .store()
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.base_commit, head);

    // The run branch holds both workers' files and the base.
    let files = git(&["ls-tree", "-r", "--name-only", &run.branch]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["a.txt", "one.txt", "two.txt"]
    );
    let author = git(&["log", "-1", "--format=%an", &format!("saio/{id}/one-0")]);
    assert_eq!(author, "Wanda Worker");
    // The tests ran where the merged work is.
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    let tested = dirs.iter().find(|(node, _)| node == "tests").unwrap();
    assert!(
        tested
            .1
            .ends_with(std::path::Path::new(&id).join("tests-0"))
    );

    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["branch", "--show-current"]), "main");
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("one.txt").exists());

    // The worktrees go away once the run ended, the branches stay.
    let trees = dir.0.join(".saio").join("worktrees").join(&id);
    let deadline = Instant::now() + Duration::from_secs(60);
    while trees.exists() {
        assert!(Instant::now() < deadline, "the worktrees were not removed");
        std::thread::sleep(Duration::from_millis(50));
    }
    let branches = git(&["branch", "--list", "saio/*", "--format=%(refname:short)"]);
    assert_eq!(branches.lines().count(), 3, "{branches}");
}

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
        timeout_seconds: 10,
        cancel: Arc::new(AtomicBool::new(true)),
        asking: false,
        session: None,
        recovery_checkpoint: None,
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
        commit: None,
        continuation: None,
    };
    let outcome = engine::execute(&*rig.fake, launch, &stopped);
    assert!(matches!(outcome, Outcome::Agent(Err(f)) if f.code == "cancelled"));
    let tests = engine::Launch::Tests {
        job: TestJob {
            run_id: id,
            node_id: "t".into(),
            commands: vec![],
            denied_commands: vec![],
            workdir: std::path::PathBuf::new(),
            timeout_seconds: 10,
            cancel: Arc::new(AtomicBool::new(true)),
        },
        tree,
    };
    let outcome = engine::execute(&*rig.fake, tests, &stopped);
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
fn a_source_control_step_with_no_integration_before_it_is_refused_at_start() {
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
    for flow in [alone, bare] {
        assert_eq!(
            prepare(store, rig.fake.vcs(), &task.id, &flow).unwrap_err(),
            Error::Validation("flow_invalid")
        );
    }
    assert!(store.runs().unwrap().is_empty());
    // Two steps apart still counts: the branch exists by then.
    let far = make(vec![
        agent("work", &w, &[]),
        plain("merge", NodeKind::Integration, &["work"]),
        plain("gate", NodeKind::Join, &["merge"]),
        plain("ship", NodeKind::SourceControl, &["gate"]),
    ]);
    assert!(prepare(store, rig.fake.vcs(), &task.id, &far).is_ok());
}

#[test]
fn a_node_id_whose_worktree_name_would_be_too_long_is_refused_at_start() {
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let try_id = |len: usize, count: u32| {
        let id = "a".repeat(len);
        let flow = FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes: vec![instances(agent(&id, &w, &[]), count)],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        let flow = store.create_flow(flow).unwrap();
        let result = prepare(store, rig.fake.vcs(), &task.id, &flow.id);
        if result.is_ok() {
            store.interrupt_runs().unwrap();
        }
        result.map(|r| r.id)
    };
    // `<node>-<n>` must fit in 64 characters.
    assert!(try_id(62, 1).is_ok());
    for len in [63, 64] {
        assert_eq!(
            try_id(len, 1).unwrap_err(),
            Error::Validation("node_not_runnable"),
            "{len}"
        );
    }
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
    workspace
        .store
        .set_provider_enabled("claude-code", true)
        .unwrap();
    workspace
        .store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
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

// ---- Questions ---------------------------------------------------------------------------

/// An agent that may end a step with a question.
fn asker(store: &Store) -> String {
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    store.create_agent(input).unwrap().id
}

/// A step that ends with a question, in the session `s-1`.
fn asks(question: &str) -> Step {
    Step::Ok(AgentResult {
        question: Some(question.into()),
        session: Some("s-1".into()),
        ..AgentResult::default()
    })
}

fn answer(rig: &Rig, run: &str, node: &str, text: &str) -> Command {
    answer_instance(rig, run, node, 0, text)
}

fn answer_instance(rig: &Rig, run: &str, node: &str, index: u32, text: &str) -> Command {
    let state = rig.node(run, node);
    Command::Answer {
        run: run.into(),
        node: node.into(),
        target: super::QuestionTarget {
            instance: index,
            round: state.round,
            question: state
                .agent_instances
                .get(index as usize)
                .map_or(0, |a| a.question_id),
        },
        text: text.into(),
    }
}

fn started(rig: &Rig, node: &str) -> Vec<(bool, Option<String>)> {
    let sessions = rig.fake.sessions.lock().unwrap();
    let of = sessions.iter().filter(|s| s.0 == node);
    of.map(|s| (s.1, s.2.clone())).collect()
}

#[test]
fn recovery_resumes_only_the_interrupted_agent_and_keeps_its_usage() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake
        .script("a", vec![Step::SessionLost, ok(), Step::SessionLost, ok()]);
    let id = rig.start(vec![retrying(instances(agent("a", &p, &[]), 2), 2)], vec![]);
    let state = rig.node(&id, "a");
    assert_eq!(state.status, NodeStatus::AwaitingResume);
    assert_eq!(state.finished, 1);
    assert_eq!(state.attempts, 0);
    assert_eq!(rig.fake.launched().len(), 2);
    let paused = |node: &NodeState| {
        node.agent_instances
            .iter()
            .position(|agent| agent.status == InstanceStatus::AwaitingResume)
            .unwrap()
    };
    let index = paused(&state);
    let resume = |dispatch| Command::ResumeAgent {
        run: id.clone(),
        node: "a".into(),
        instance: index as u32,
        dispatch,
    };
    let initial = state.agent_instances[index].dispatch;
    rig.send(resume(initial));
    let state = rig.node(&id, "a");
    assert_eq!(paused(&state), index);
    assert_eq!(state.finished, 1);
    assert_eq!(state.agent_instances[index].usage.turns, 2);
    let latest = state.agent_instances[index].dispatch;
    rig.send(resume(initial));
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(resume(latest));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        started(&rig, "a"),
        vec![
            (false, None),
            (false, None),
            (false, Some("thread-original".into())),
            (false, Some("thread-original".into()))
        ]
    );
    let limits = rig.fake.limits.lock().unwrap();
    assert_eq!(limits[3].0, limits[0].0 - 6);
    assert_eq!(limits[3].1, limits[0].1 - 2);
    assert_eq!(limits[3].2, limits[0].2 - 4);
}

#[test]
fn recovery_after_reopening_requires_the_saved_session_or_an_explicit_restart() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::SessionLost, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.store().interrupt_runs().unwrap();
    rig.fake.no_session.store(true, Ordering::SeqCst);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(started(&rig, "a"), vec![(false, None)]);
    assert!(rig.node(&id, "a").can_restart_interrupted());
    rig.send(Command::Retry {
        run: id.clone(),
        node: "a".into(),
    });
    assert_eq!(started(&rig, "a"), vec![(false, None), (false, None)]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn exhausted_recovery_allowance_does_not_spawn_a_replacement() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::SessionLost]);
    let mut node = retrying(agent("a", &p, &[]), 2);
    node.timeout_seconds = 3;
    let id = rig.start(vec![node], vec![]);
    let dispatch = rig.node(&id, "a").agent_instances[0].dispatch;
    rig.send(Command::ResumeAgent {
        run: id.clone(),
        node: "a".into(),
        instance: 0,
        dispatch,
    });
    let node = rig.node(&id, "a");
    assert_eq!(
        node.agent_instances[0].resume_failure.as_deref(),
        Some("timeout")
    );
    assert_eq!(node.attempts, 0);
    assert!(node.can_restart_interrupted());
    assert_eq!(rig.fake.launched(), vec!["a"]);
}

#[test]
fn recovery_saves_a_running_session_on_orderly_shutdown() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::HangSession, ok()]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(rig.node(&id, "a").agent_instances[0].usage.seconds, 3);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        started(&rig, "a"),
        vec![(false, None), (false, Some("thread-original".into()))]
    );
}

#[test]
fn an_agent_that_asks_waits_and_is_continued_in_its_session_when_answered() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which database?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &["a"])], vec![]);

    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::AwaitingAnswer);
    let instance = &a.agent_instances[0];
    assert_eq!(instance.question.as_deref(), Some("Which database?"));
    assert_eq!(
        (instance.session.as_deref(), instance.asked),
        (Some("s-1"), 1)
    );
    // The run waits for the operator, like for an approval, and `b` does not start.
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.fake.launched(), vec!["a"]);
    assert_eq!(started(&rig, "a"), vec![(true, None)]);
    assert!(rig.kinds(&id).contains(&EventKind::QuestionAsked));

    // An empty answer, a long one and one for a node that asked nothing are refused.
    rig.send(answer(&rig, &id, "a", "  \n "));
    assert_eq!(rig.failure(), Some("invalid_answer"));
    rig.send(answer(&rig, &id, "a", &"x".repeat(report::MAX_ANSWER + 1)));
    assert_eq!(rig.failure(), Some("invalid_answer"));
    rig.send(answer(&rig, &id, "b", "Postgres"));
    assert_eq!(rig.failure(), Some("invalid_state"));
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer);

    rig.send(answer(&rig, &id, "a", "  Postgres "));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // The agent is continued in the session that asked, and told only the answer.
    assert_eq!(
        started(&rig, "a"),
        vec![(true, None), (true, Some("s-1".into()))]
    );
    let prompts = prompts_of(&rig, "a");
    assert!(prompts[0].contains("# Task") && prompts[0].contains("`question`"));
    assert!(
        prompts[1].contains(
            "

Postgres

"
        ) && !prompts[1].contains("# Task")
    );
    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::Succeeded);
    assert!(a.agent_instances[0].session.is_none());
    assert_eq!(a.agent_instances[0].history[0].answer, "Postgres");
    assert!(rig.kinds(&id).contains(&EventKind::QuestionAnswered));
    // It cost two agent runs, one for each turn.
    assert_eq!(rig.run(&id).totals.agent_runs, 3);
}

#[test]
fn an_answer_continues_on_the_branch_the_question_saved_the_work_to() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "This one"));
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    let of: Vec<_> = trees.iter().filter(|t| t.name == "a-0").collect();
    assert_eq!(of.len(), 2);
    assert_eq!(of[0].start, None, "the first start is from the base commit");
    assert_eq!(
        of[1].start, of[1].branch,
        "the second builds on the first's work"
    );
    assert!(of[1].start.is_some());
}

#[test]
fn the_questions_of_a_step_are_limited_and_the_last_answer_is_told_so() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let asked = (0..report::MAX_QUESTIONS).map(|n| asks(&format!("Q{n}")));
    rig.fake
        .script("a", asked.chain(std::iter::once(ok())).collect());
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    for n in 0..report::MAX_QUESTIONS {
        assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer, "{n}");
        rig.send(answer(&rig, &id, "a", "Go on"));
    }
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let flags: Vec<bool> = started(&rig, "a").iter().map(|s| s.0).collect();
    assert_eq!(flags, [true, true, true, false], "no fourth question");
    assert!(prompts_of(&rig, "a")[3].contains("may not ask again"));
}

#[test]
fn an_agent_whose_profile_does_not_say_so_is_never_offered_a_question() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a"), vec![(false, None)]);
    assert!(!prompts_of(&rig, "a")[0].contains("`question`"));
}

#[test]
fn a_question_survives_interruption_and_ends_with_a_cancelled_run() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?")]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(Command::Cancel(id.clone()));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Skipped);
    // Nothing to answer any more.
    rig.send(answer(&rig, &id, "a", "Late"));
    assert_eq!(rig.failure(), Some("invalid_state"));

    // Reopening leaves the run interrupted and the question intact.
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.store().interrupt_runs().unwrap();
    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::AwaitingAnswer);
    let instance = &a.agent_instances[0];
    assert_eq!(
        (
            instance.question.as_deref(),
            instance.session.as_deref(),
            instance.asked
        ),
        (Some("Which?"), Some("s-1"), 1)
    );
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
}

#[test]
fn an_answer_is_not_held_back_by_the_run_limit_it_continues_a_start_already_counted() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let mut run = rig.run(&id);
    run.budget.max_agent_runs = run.totals.agent_runs;
    rig.store().save_run(&run).unwrap();

    rig.send(answer(&rig, &id, "a", "This one"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a").len(), 2);
}

#[test]
fn a_question_without_a_session_can_be_answered_in_a_fresh_prompt() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let lost = Step::Ok(AgentResult {
        question: Some("Which?".into()),
        ..AgentResult::default()
    });
    rig.fake.script("a", vec![lost, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer);
    rig.send(answer(&rig, &id, "a", "Use SQLite"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a"), vec![(true, None), (true, None)]);
    assert!(prompts_of(&rig, "a")[1].contains("# Earlier questions and answers"));
    assert!(prompts_of(&rig, "a")[1].contains("Use SQLite"));
}

#[test]
fn an_unavailable_session_and_a_failed_continuation_keep_the_redacted_answer() {
    let mut rig = Rig::new();
    rig.fake.no_session.store(true, Ordering::SeqCst);
    let p = asker(rig.store());
    let mut node = agent("a", &p, &[]);
    node.on_failure.action = FailureAction::Retry;
    node.on_failure.max_retries = 1;
    rig.fake
        .script("a", vec![asks("Which?"), Step::Fail("timeout"), ok()]);
    let id = rig.start(vec![node], vec![]);
    rig.send(answer(&rig, &id, "a", "SQLite, token=privatevalue"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    for prompt in &prompts_of(&rig, "a")[1..] {
        assert!(prompt.contains("# Earlier questions and answers"));
        assert!(prompt.contains("SQLite") && prompt.contains("[redacted]"));
        assert!(!prompt.contains("privatevalue"));
    }
    assert!(started(&rig, "a").iter().all(|entry| entry.1.is_none()));
}

#[test]
fn reopening_while_a_retry_asks_for_approval_keeps_the_answer() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let mut node = retrying(agent("a", &p, &[]), 1);
    node.approval_required = true;
    rig.fake
        .script("a", vec![asks("Which?"), Step::Fail("timeout"), ok()]);
    let id = rig.start(vec![node], vec![]);
    let approval = rig.node(&id, "a").approval_id.unwrap();
    rig.send(Command::Approve(approval));
    rig.send(answer(&rig, &id, "a", "SQLite"));
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingApproval);
    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    let approval = rig.node(&id, "a").approval_id.unwrap();
    rig.send(Command::Approve(approval));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert!(prompts_of(&rig, "a")[2].contains(r#"Answer: "SQLite""#));
}

#[test]
fn an_interrupted_answer_keeps_its_checkpoint_and_gets_a_new_question_id() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script(
        "a",
        vec![asks("Which?"), Step::Hang, asks("One more?"), ok()],
    );
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let answer_text = "Use this YAML:\n---\ndatabase: SQLite";
    let previous = answer(&rig, &id, "a", answer_text);
    rig.engine.handle(Msg::Command(previous.clone()));
    rig.until(|rig| rig.fake.started() == 2);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert!(rig.node(&id, "a").agent_instances[0].checkpoint.is_some());
    rig.send(Command::Resume(id.clone()));
    let trees = rig.fake.vcs.trees.lock().unwrap();
    assert_eq!(trees[2].start, trees[2].branch);
    drop(trees);
    let fresh = &prompts_of(&rig, "a")[2];
    assert!(fresh.contains("# Earlier questions and answers"));
    assert!(fresh.contains(&serde_json::to_string(answer_text).unwrap()));
    assert_eq!(started(&rig, "a")[2].1, None);

    rig.send(previous);
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(answer(&rig, &id, "a", "Proceed"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn interrupting_a_fresh_retry_with_answers_still_restarts_from_the_original_base() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let node = retrying(agent("a", &p, &[]), 1);
    rig.fake.script(
        "a",
        vec![asks("Which?"), Step::Fail("timeout"), Step::Hang, ok()],
    );
    let id = rig.start(vec![node], vec![]);
    let answer = answer(&rig, &id, "a", "SQLite");
    rig.engine.handle(Msg::Command(answer));
    rig.until(|rig| rig.fake.started() == 3);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    rig.send(Command::Resume(id.clone()));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.vcs.trees.lock().unwrap()[3].start, None);
    assert!(prompts_of(&rig, "a")[3].contains(r#"Answer: "SQLite""#));
}

#[test]
fn rework_clears_the_answers_from_the_previous_work() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("work", vec![asks("Which?"), ok(), ok()]);
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![agent("work", &p, &[]), agent("review", &p, &["work"])];
    let id = rig.start(flow, vec![rework("review", "work", 1)]);
    rig.send(answer(&rig, &id, "work", "Use SQLite"));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let work = prompts_of(&rig, "work");
    assert_eq!(work.len(), 3);
    assert!(work[1].contains("Use SQLite"));
    assert!(!work[2].contains("Use SQLite"));
    assert!(rig.node(&id, "work").agent_instances[0].history.is_empty());
}

#[test]
fn a_continuation_spends_only_the_remaining_limits_and_cumulative_cost_delta() {
    let mut rig = Rig::new();
    rig.fake.cumulative_cost.store(true, Ordering::SeqCst);
    let mut p = agent_input("Asker", "worker");
    p.permissions.can_ask = true;
    p.limits.max_turns = 5;
    p.limits.max_tool_calls = 4;
    p.limits.max_runtime_seconds = 20;
    let p = rig.store().create_agent(p).unwrap().id;
    let first = Step::Ok(AgentResult {
        question: Some("Which?".into()),
        session: Some("s-1".into()),
        usage: AgentUsage {
            turns: 2,
            tool_calls: 4,
            seconds: 7,
        },
        cost_usd: Some(0.25),
        ..AgentResult::default()
    });
    rig.fake.script("a", vec![first, spent(0.375, 2)]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "Do it"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.run(&id).totals.cost_usd, 0.375);
    assert_eq!(*rig.fake.limits.lock().unwrap(), [(20, 5, 4), (13, 3, 0)]);
    let briefed = rig.fake.briefed.lock().unwrap();
    assert_eq!(briefed[1].2, briefed[0].2.map(|budget| budget - 0.25));
}

#[test]
fn no_turn_is_launched_if_the_first_turn_exhausted_its_allowance() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let Step::Ok(mut response) = asks("Which?") else {
        unreachable!()
    };
    response.usage.turns = 10000;
    rig.fake.script("a", vec![Step::Ok(response), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "Do it"));
    assert_eq!(started(&rig, "a").len(), 1);
    assert_eq!(
        rig.node(&id, "a").failure.as_deref(),
        Some("limit_exceeded")
    );
}

/// A client stopped for going over its limits, having used this much.
fn over_limit(turns: u32, tool_calls: u32) -> Step {
    Step::Over(AgentUsage {
        turns,
        tool_calls,
        seconds: 0,
    })
}

/// A profile with 5 turns and 4 tool calls.
fn limited(store: &Store) -> String {
    let mut input = agent_input("Limited", "worker");
    input.limits.max_turns = 5;
    input.limits.max_tool_calls = 4;
    input.limits.max_instances = 4;
    store.create_agent(input).unwrap().id
}

fn extend(run: &str, node: &str, by: u32) -> Command {
    Command::ExtendLimit {
        run: run.into(),
        node: node.into(),
        by,
    }
}

fn turns_and_tool_calls(rig: &Rig) -> Vec<(u32, u32)> {
    let limits = rig.fake.limits.lock().unwrap();
    limits.iter().map(|l| (l.1, l.2)).collect()
}

#[test]
fn a_limit_stop_blocks_the_step_at_once_and_keeps_its_work() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake.script("a", vec![over_limit(6, 2), ok()]);
    let id = rig.start(vec![retrying(agent("a", &p, &[]), 1)], vec![]);

    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::Blocked);
    assert_eq!(a.failure.as_deref(), Some("limit_exceeded"));
    assert_eq!(rig.fake.launched(), vec!["a"], "no automatic retry");
    assert!(a.agent_instances[0].stopped_at_limit);
    assert!(a.agent_instances[0].checkpoint.is_some());
}

#[test]
fn a_writer_stopped_at_its_limit_has_its_work_committed() {
    let mut rig = Rig::new();
    let mut input = agent_input("Writer", "worker");
    input.permissions.filesystem.write = true;
    let p = rig.store().create_agent(input).unwrap().id;
    rig.fake.script("a", vec![over_limit(10_000, 0)]);
    rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.fake.vcs.commits.lock().unwrap().len(), 1);
}

#[test]
fn extending_the_limit_continues_only_the_stopped_instance_on_its_work() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake.script("wide", vec![ok(), over_limit(6, 2), ok()]);
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.node(&id, "wide").status, NodeStatus::Blocked);

    rig.send(extend(&id, "wide", 50));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // The one turn it went over by is forgiven, so exactly 50 more turns are left,
    // and the tool calls it had left grow by 50.
    assert_eq!(turns_and_tool_calls(&rig), [(5, 4), (5, 4), (50, 52)]);
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    assert_eq!(trees.len(), 3);
    assert_eq!(trees[2].name, "wide-1");
    assert_eq!(trees[2].start, trees[2].branch);
    let prompts = prompts_of(&rig, "wide");
    assert!(!prompts[1].contains(agent::LIMIT_NOTE));
    assert!(prompts[2].contains("# Task") && prompts[2].contains(agent::LIMIT_NOTE));
    let instance = &rig.node(&id, "wide").agent_instances[1];
    assert!(!instance.stopped_at_limit && instance.checkpoint.is_none());
    let events = rig.store().events(&id).unwrap();
    let extended = events.iter().find(|e| e.kind == EventKind::LimitExtended);
    assert_eq!(extended.unwrap().detail.as_deref(), Some("50"));
}

#[test]
fn only_a_step_stopped_by_its_limit_can_be_extended() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake.script("a", vec![Step::Fail("client_failed")]);
    rig.fake.script("b", vec![over_limit(6, 2)]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &[])], vec![]);

    rig.send(extend(&id, "a", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
    for by in [0, MAX_LIMIT_EXTENSION + 1] {
        rig.send(extend(&id, "b", by));
        assert_eq!(rig.failure(), Some("invalid_state"), "{by}");
    }

    // A step stopped before work was kept has nothing to continue.
    let mut run = rig.run(&id);
    let i = run.node_index("b").unwrap();
    run.nodes[i].agent_instances[0].stopped_at_limit = false;
    rig.store().save_run(&run).unwrap();
    rig.send(extend(&id, "b", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
    assert_eq!(rig.node(&id, "b").status, NodeStatus::Blocked);
}

#[test]
fn another_failure_in_the_same_step_wins_over_a_limit_stop() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake
        .script("wide", vec![over_limit(6, 2), Step::Fail("client_failed")]);
    let id = rig.start(vec![wide], vec![]);
    let node = rig.node(&id, "wide");
    assert_eq!(node.failure.as_deref(), Some("client_failed"));
    rig.send(extend(&id, "wide", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
}

#[test]
fn an_interrupted_extension_keeps_the_work_and_the_extension() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake
        .script("a", vec![over_limit(6, 2), Step::Hang, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.engine.handle(Msg::Command(extend(&id, "a", 50)));
    rig.until(|rig| rig.fake.started() == 2);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert!(rig.node(&id, "a").agent_instances[0].checkpoint.is_some());
    rig.send(Command::Resume(id.clone()));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    assert_eq!(trees[2].start, trees[2].branch);
    assert_eq!(turns_and_tool_calls(&rig)[2], (55, 54));
    assert!(prompts_of(&rig, "a")[2].contains(agent::LIMIT_NOTE));
}

#[test]
fn every_instance_of_a_node_is_offered_a_question() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_instances = 4;
    let p = rig.store().create_agent(input).unwrap().id;
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 2,
    };
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "wide"), vec![(true, None), (true, None)]);
    assert!(prompts_of(&rig, "wide")[0].contains("`question`"));
}

#[test]
fn parallel_questions_resume_only_the_addressed_instance_after_reopening() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_instances = 2;
    let p = rig.store().create_agent(input).unwrap().id;
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake
        .script("wide", vec![asks("First?"), asks("Second?"), ok(), ok()]);
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(
        rig.node(&id, "wide")
            .agent_instances
            .iter()
            .filter(|a| a.question.is_some())
            .count(),
        2
    );
    let Command::Answer { target, .. } = answer_instance(&rig, &id, "wide", 1, "Second reply")
    else {
        unreachable!()
    };
    rig.send(Command::Decline {
        run: id.clone(),
        node: "wide".into(),
        target,
    });
    assert!(rig.kinds(&id).contains(&EventKind::QuestionDeclined));
    assert!(prompts_of(&rig, "wide")[2].contains("state your assumptions"));
    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    let state = rig.node(&id, "wide");
    assert_eq!(state.agent_instances[1].status, InstanceStatus::Finished);
    assert_eq!(state.agent_instances[0].question.as_deref(), Some("First?"));
    rig.send(Command::Decline {
        run: id.clone(),
        node: "wide".into(),
        target,
    });
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(answer(&rig, &id, "wide", "First reply"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "wide").len(), 4);
}

#[test]
fn documents_stored_before_questions_still_load() {
    let mut permissions = serde_json::to_value(AgentPermissions::read_only()).unwrap();
    assert!(
        permissions
            .as_object_mut()
            .unwrap()
            .remove("can_ask")
            .is_some()
    );
    let permissions: AgentPermissions = serde_json::from_value(permissions).unwrap();
    assert!(!permissions.can_ask);

    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    let node = value["nodes"][0].as_object_mut().unwrap();
    for field in ["session", "question", "answer", "asked"] {
        assert!(node.remove(field).is_some(), "{field}");
    }
    let run: Run = serde_json::from_value(value).unwrap();
    let node = &run.nodes[0];
    assert_eq!(
        (&node.question, &node.session, node.asked),
        (&None, &None, 0)
    );
}

#[test]
fn prepare_with_atomically_links_or_creates_thread_and_rolls_back_on_failure() {
    let rig = Rig::new();
    let store = rig.store();
    let profile = worker(store);
    let flow = store
        .create_flow(FlowInput {
            name: "Single".into(),
            description: String::new(),
            nodes: vec![agent("a", &profile, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();

    // 1. Atomic failure (git_missing) creates no stray task, run, or thread.
    *rig.fake.vcs.repo.lock().unwrap() = Err("git_missing");
    let err = prepare_with(
        store,
        rig.fake.vcs(),
        RunTaskSource::Create(TaskInput {
            title: "Must not leak".into(),
            description: "Should roll back".into(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::New {
            profile_id: profile.clone(),
            title: None,
            location: ExecutionLocation::Worktree,
        }),
    )
    .unwrap_err();
    assert_eq!(err, Error::Validation("git_missing"));
    assert!(store.tasks().unwrap().is_empty());
    assert!(store.runs().unwrap().is_empty());
    assert!(store.recent_threads(10, true).unwrap().threads.is_empty());
    *rig.fake.vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: false,
    });

    // 2. Atomic New thread creation + task creation + RunCard attachment.
    let (run, created_tid) = prepare_with(
        store,
        rig.fake.vcs(),
        RunTaskSource::Create(TaskInput {
            title: "Inline task".into(),
            description: "Created atomically".into(),
            acceptance_criteria: vec![],
            priority: Priority::High,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::New {
            profile_id: profile.clone(),
            title: None,
            location: ExecutionLocation::Worktree,
        }),
    )
    .unwrap();
    let tid = created_tid.expect("new thread created");
    let thread = store.thread(&tid).unwrap();
    assert_eq!(thread.task_id.as_deref(), Some(run.task.id.as_str()));
    assert_eq!(thread.title, "Inline task");
    let (items, _) = store.thread_items_lenient(&tid).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].kind,
        ThreadItemKind::RunCard {
            run_id: run.id.clone()
        }
    );

    // Cancel the queued run so another run can be prepared.
    let mut done_run = store.run(&run.id).unwrap();
    done_run.status = RunStatus::Cancelled;
    store.save_run(&done_run).unwrap();

    // 3. Existing thread: rejects active or archived threads without creating stray tasks.
    let mut unlinked = store
        .create_thread(ThreadCreate {
            profile_id: profile.clone(),
            title: Some("Existing chat".into()),
            model_override: None,
            permission_mode: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
        })
        .unwrap();
    unlinked.status = ThreadStatus::Running;
    store.save_thread(&unlinked).unwrap();
    let tasks_before = store.tasks().unwrap().len();
    assert_eq!(
        prepare_with(
            store,
            rig.fake.vcs(),
            RunTaskSource::Create(TaskInput {
                title: "Blocked while active".into(),
                description: String::new(),
                acceptance_criteria: vec![],
                priority: Priority::Medium,
                labels: vec![],
            }),
            &flow.id,
            Some(RunThreadTarget::Existing {
                thread_id: unlinked.id.clone(),
            }),
        )
        .unwrap_err(),
        Error::Validation("thread_active")
    );
    assert_eq!(store.tasks().unwrap().len(), tasks_before);

    // Return thread to Idle and attach a run: links task_id and appends RunCard.
    unlinked.status = ThreadStatus::Idle;
    store.save_thread(&unlinked).unwrap();
    let (run2, attached_tid) = prepare_with(
        store,
        rig.fake.vcs(),
        RunTaskSource::Create(TaskInput {
            title: "Linked from existing".into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::Existing {
            thread_id: unlinked.id.clone(),
        }),
    )
    .unwrap();
    assert_eq!(attached_tid.as_deref(), Some(unlinked.id.as_str()));
    let updated = store.thread(&unlinked.id).unwrap();
    assert_eq!(updated.task_id.as_deref(), Some(run2.task.id.as_str()));
    let (items, _) = store.thread_items_lenient(&unlinked.id).unwrap();
    assert_eq!(
        items.last().map(|i| &i.kind),
        Some(&ThreadItemKind::RunCard { run_id: run2.id })
    );
}
