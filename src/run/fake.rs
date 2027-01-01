//! A small scripted backend for tests outside the engine (the screens and the app).
//! Agents succeed at once unless a node is scripted to fail, and Git answers from fields
//! and touches nothing on disk. `hold` makes Git's first question wait, as a slow repository
//! does. The engine has its own, richer fake in `tests.rs`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::nodes::{ActionJob, ActionResult};
use super::session::{InteractiveSession, SessionEvent, SessionOpen};
use super::{
    AgentFailure, AgentJob, AgentResult, Author, Backend, Changes, Failure, FileDiff, Merged,
    Notice, PrChecksStatus, Repo, Runner, SyncOutcome, TestJob, TestResult, TreeSpec, Vcs,
};
use crate::model::*;
use crate::project::{self, Workspace, tests::Scratch};
use crate::providers;
use crate::store::Store;
use crate::store::tests::{agent_input, task_input};

pub const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

mod sessions;
#[cfg(test)]
mod tests;

use sessions::FakeInteractiveSession;
pub use sessions::{ScriptedSessions, ScriptedTurn};
#[derive(Default)]
pub struct Scripted {
    pub git: Arc<ScriptedGit>,
    /// Nodes whose agent fails with this code.
    pub failing: Mutex<HashMap<String, Failure>>,
    /// Per-node queued agent outcomes (used by UI tests that need questions or custom reports).
    pub scripted_agents: Mutex<HashMap<String, VecDeque<Result<AgentResult, AgentFailure>>>>,
    /// Agents run until this is cleared, or until the engine stops them.
    pub hold_agent: AtomicBool,
    /// Node ids in the order their agents started.
    pub launched: Mutex<Vec<String>>,
    /// Fake interactive thread sessions.
    pub sessions: Arc<ScriptedSessions>,
}

pub struct ScriptedGit {
    /// `inspect` waits while this is set. It is the question `prepare` asks first.
    pub hold: AtomicBool,
    /// `inspect` was called.
    pub entered: AtomicBool,
    pub repo: Mutex<Result<Repo, Failure>>,
    pub current_branch_result: Mutex<Result<Option<String>, Failure>>,
    pub branch_head_result: Mutex<Result<String, Failure>>,
    pub changes_result: Mutex<Result<Changes, Failure>>,
    pub file_diff_result: Mutex<Result<FileDiff, Failure>>,
    pub commit_message_result: Mutex<Result<bool, Failure>>,
    pub merge_into_base_result: Mutex<Result<Merged, Failure>>,
    pub git_calls: Mutex<Vec<String>>,
    pub commit_messages: Mutex<Vec<(Author, String)>>,
    pub remote_result: Mutex<Result<bool, Failure>>,
    pub push_result: Mutex<Result<(), Failure>>,
    pub pr_exists_result: Mutex<Result<bool, Failure>>,
    pub pr_result: Mutex<Result<(), Failure>>,
    pub pr_checks_results: Mutex<VecDeque<Result<PrChecksStatus, Failure>>>,
    pub sync_base_branch_result: Mutex<Result<SyncOutcome, Failure>>,
    pub discard_result: Mutex<Result<(), Failure>>,
    pub pull_requests: Mutex<Vec<(String, String, String)>>,
    pub hold_remote: AtomicBool,
    pub panic_remote: AtomicBool,
    /// `remove_worktrees` waits while this is set, as Git does when it is busy.
    pub hold_remove: AtomicBool,
    /// `inspect` panics while this is set.
    pub panic_inspect: AtomicBool,
    /// The runs whose worktrees were asked to be removed, in order.
    pub removed: Mutex<Vec<String>>,
    /// When set, worktrees are real folders (with a `.git` file) under
    /// `<root>/.saio/worktrees/<run>/<name>`, as `Git` makes them. Otherwise nothing is on disk.
    pub tree_root: Mutex<Option<PathBuf>>,
    /// Worktree-related calls in order: `worktree:<run>`, `resume:<run>:<some|none>`,
    /// `commit:<run>`, `delete_branch:<branch>`.
    pub log: Mutex<Vec<String>>,
    /// `commit` fails with this code while set.
    pub commit_error: Mutex<Option<Failure>>,
    /// `worktree` fails with this code while set.
    pub worktree_error: Mutex<Option<Failure>>,
    /// `resume_worktree` fails with this code while set.
    pub resume_error: Mutex<Option<Failure>>,
    /// `remove_worktrees` removes nothing and reports the folder still in use while set.
    pub remove_busy: AtomicBool,
}

impl ScriptedGit {
    fn note(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
    }

    fn make_tree(&self, run_id: &str, name: &str) -> PathBuf {
        let Some(root) = self.tree_root.lock().unwrap().clone() else {
            return PathBuf::from("fake").join(run_id).join(name);
        };
        let dir = root.join(".saio").join("worktrees").join(run_id).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: fake\n").unwrap();
        dir
    }

    pub fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Default for ScriptedGit {
    fn default() -> Self {
        Self {
            hold: AtomicBool::new(false),
            entered: AtomicBool::new(false),
            hold_remove: AtomicBool::new(false),
            panic_inspect: AtomicBool::new(false),
            removed: Mutex::default(),
            tree_root: Mutex::default(),
            log: Mutex::default(),
            commit_error: Mutex::default(),
            worktree_error: Mutex::default(),
            resume_error: Mutex::default(),
            remove_busy: AtomicBool::new(false),
            repo: Mutex::new(Ok(Repo {
                head: BASE.into(),
                dirty: false,
            })),
            current_branch_result: Mutex::new(Ok(Some("main".into()))),
            branch_head_result: Mutex::new(Ok(BASE.into())),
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
            commit_messages: Mutex::default(),
            remote_result: Mutex::new(Ok(false)),
            push_result: Mutex::new(Ok(())),
            pr_exists_result: Mutex::new(Ok(false)),
            pr_result: Mutex::new(Ok(())),
            pr_checks_results: Mutex::default(),
            sync_base_branch_result: Mutex::new(Ok(SyncOutcome::Updated)),
            discard_result: Mutex::new(Ok(())),
            pull_requests: Mutex::default(),
            hold_remote: AtomicBool::new(false),
            panic_remote: AtomicBool::new(false),
        }
    }
}

impl Scripted {
    pub fn shared() -> Arc<Self> {
        Arc::default()
    }
}

impl Vcs for ScriptedGit {
    fn branch_head(&self, branch: &str) -> Result<String, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("branch_head:{branch}"));
        self.branch_head_result.lock().unwrap().clone()
    }
    fn inspect(&self) -> Result<Repo, Failure> {
        self.entered.store(true, Ordering::SeqCst);
        assert!(!self.panic_inspect.load(Ordering::SeqCst), "scripted panic");
        // A test that forgets to release does not hang the suite.
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.repo.lock().unwrap().clone()
    }

    fn gh_available(&self) -> bool {
        true
    }

    fn head(&self) -> Result<String, Failure> {
        Ok(BASE.into())
    }

    fn current_branch(&self) -> Result<Option<String>, Failure> {
        self.git_calls.lock().unwrap().push("current_branch".into());
        self.current_branch_result.lock().unwrap().clone()
    }

    fn changes(&self, dir: &Path, base: &str) -> Result<Changes, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("changes:{}:{base}", dir.display()));
        self.changes_result.lock().unwrap().clone()
    }

    fn file_diff(&self, dir: &Path, base: &str, path: &str) -> Result<FileDiff, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("file_diff:{}:{base}:{path}", dir.display()));
        self.file_diff_result.lock().unwrap().clone()
    }

    fn commit_message(&self, dir: &Path, author: &Author, message: &str) -> Result<bool, Failure> {
        self.commit_messages
            .lock()
            .unwrap()
            .push((author.clone(), message.to_owned()));
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("commit_message:{}", dir.display()));
        *self.commit_message_result.lock().unwrap()
    }

    fn merge_into_base(
        &self,
        dir: &Path,
        branch: &str,
        base_branch: &str,
    ) -> Result<Merged, Failure> {
        self.git_calls.lock().unwrap().push(format!(
            "merge_into_base:{}:{branch}:{base_branch}",
            dir.display()
        ));
        self.merge_into_base_result.lock().unwrap().clone()
    }

    fn worktree(&self, spec: &TreeSpec) -> Result<PathBuf, Failure> {
        self.note(format!("worktree:{}", spec.run_id));
        if let Some(code) = *self.worktree_error.lock().unwrap() {
            return Err(code);
        }
        Ok(self.make_tree(&spec.run_id, &spec.name))
    }

    fn checkpoint_worktree(&self, _: &Path) -> Result<String, Failure> {
        Ok("gitdir: fake".into())
    }

    fn resume_worktree(
        &self,
        spec: &TreeSpec,
        checkpoint: Option<&str>,
    ) -> Result<PathBuf, Failure> {
        let given = if checkpoint.is_some() { "some" } else { "none" };
        self.note(format!("resume:{}:{given}", spec.run_id));
        if let Some(code) = *self.resume_error.lock().unwrap() {
            return Err(code);
        }
        Ok(self.make_tree(&spec.run_id, &spec.name))
    }

    fn commit(&self, dir: &Path, _: &Author, _: &str) -> Result<(), Failure> {
        let run = dir.parent().and_then(|p| p.file_name()).unwrap_or_default();
        self.note(format!("commit:{}", run.to_string_lossy()));
        match *self.commit_error.lock().unwrap() {
            Some(code) => Err(code),
            None => Ok(()),
        }
    }

    fn delete_branch(&self, branch: &str, force: bool) -> Result<(), Failure> {
        self.note(format!(
            "delete_branch:{branch}{}",
            if force { ":force" } else { "" }
        ));
        Ok(())
    }

    fn discard(&self, dir: &Path) -> Result<(), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("discard:{}", dir.display()));
        *self.discard_result.lock().unwrap()
    }

    fn remote_has(&self, branch: &str) -> Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("remote_has:{branch}"));
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_remote.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            !self.panic_remote.load(Ordering::SeqCst),
            "scripted remote panic"
        );
        *self.remote_result.lock().unwrap()
    }

    fn push(&self, branch: &str, force: bool) -> Result<(), Failure> {
        let forced = if force { ":force" } else { "" };
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("push:{branch}{forced}"));
        *self.push_result.lock().unwrap()
    }

    fn pull_request_exists(&self, branch: &str) -> Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("pull_request_exists:{branch}"));
        *self.pr_exists_result.lock().unwrap()
    }

    fn open_pull_request(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("open_pull_request:{branch}"));
        self.note(format!("pull_request_base:{base}"));
        self.pull_requests
            .lock()
            .unwrap()
            .push((branch.into(), title.into(), body.into()));
        *self.pr_result.lock().unwrap()
    }

    // Threads never merge a pull request: only a workflow step does.
    fn pull_request_merged(&self, _: &str) -> Result<bool, Failure> {
        Ok(false)
    }

    fn merge_pull_request(&self, _: &str, _: MergeMethod) -> Result<(), Failure> {
        Err("pr_merge_failed")
    }

    fn pr_checks(&self, branch: &str) -> Result<PrChecksStatus, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("pr_checks:{branch}"));
        self.pr_checks_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(PrChecksStatus::Passed))
    }

    fn sync_base_branch(&self, base_branch: &str) -> Result<SyncOutcome, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("sync_base_branch:{base_branch}"));
        *self.sync_base_branch_result.lock().unwrap()
    }

    fn remove_worktrees(&self, run_id: &str, _: &dyn Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_remove.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.removed.lock().unwrap().push(run_id.to_owned());
        if self.remove_busy.load(Ordering::SeqCst) {
            return false;
        }
        if let Some(root) = self.tree_root.lock().unwrap().clone() {
            let _ = std::fs::remove_dir_all(root.join(".saio").join("worktrees").join(run_id));
        }
        true
    }
}

impl Backend for Scripted {
    fn vcs(&self) -> &dyn Vcs {
        self.git.as_ref()
    }

    fn vcs_with_policy(&self, _: &ToolPolicy) -> Arc<dyn Vcs> {
        self.git.clone()
    }

    fn project_root(&self) -> Option<&Path> {
        // Return a static path only when explicitly configured via leak-free Box? Better: None here;
        // dedicated non-Git tests use a small wrapper backend returning `Some(&self.root)`.
        None
    }

    fn execute_action(
        &self,
        job: &crate::run::nodes::ActionJob,
        _cancel: &AtomicBool,
    ) -> Result<crate::run::nodes::ActionResult, Failure> {
        Ok(simulate_action(job))
    }

    fn run_agent(&self, job: &AgentJob) -> Result<AgentResult, AgentFailure> {
        self.launched.lock().unwrap().push(job.node_id.clone());
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_agent.load(Ordering::SeqCst) && Instant::now() < until {
            if job.cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(outcome) = self
            .scripted_agents
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front)
        {
            return outcome;
        }
        if let Some(code) = self.failing.lock().unwrap().get(&job.node_id) {
            return Err((*code).into());
        }
        Ok(AgentResult {
            cost_usd: Some(0.25),
            tokens: Some(100),
            ..AgentResult::default()
        })
    }

    fn run_tests(&self, _: &TestJob) -> Result<TestResult, Failure> {
        Ok(TestResult {
            passed: true,
            report: None,
        })
    }

    fn sessions_supported(&self) -> bool {
        !self.sessions.unsupported.load(Ordering::SeqCst)
    }

    fn open_session(
        &self,
        config: SessionOpen,
        events: mpsc::Sender<SessionEvent>,
    ) -> Result<Box<dyn InteractiveSession>, Failure> {
        let until = Instant::now() + Duration::from_secs(30);
        while self.sessions.hold_open.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(code) = *self.sessions.open_error.lock().unwrap() {
            return Err(code);
        }
        self.sessions
            .workdirs
            .lock()
            .unwrap()
            .push(config.workdir.clone());
        self.sessions
            .opened_modes
            .lock()
            .unwrap()
            .push(config.permission_mode);
        self.sessions
            .opened_profiles
            .lock()
            .unwrap()
            .push(config.profile.id.clone());
        let effective_model = config
            .model_override
            .clone()
            .unwrap_or_else(|| config.profile.model_policy.model.clone());
        self.sessions.opened_targets.lock().unwrap().push((
            config.profile.model_policy.provider.clone(),
            effective_model,
            config.effort,
        ));
        self.sessions.memory.lock().unwrap().push(config.memory);
        self.sessions
            .config_mcp
            .lock()
            .unwrap()
            .push(config.config_mcp.clone());
        self.sessions
            .subagents
            .lock()
            .unwrap()
            .push(config.subagents.clone());
        let n = self.sessions.opened.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = events.send(SessionEvent::Started {
            session_ref: Some(ThreadSessionRef {
                provider: config.profile.model_policy.provider.clone(),
                session_id: format!("fake-sess-{n}"),
                client_version: Some("fake-1.0".into()),
                resumable: false,
            }),
        });
        Ok(Box::new(FakeInteractiveSession {
            control: self.sessions.clone(),
            events,
            active_turn: None,
            pending_approval: None,
            confirm_interrupt: true,
            complete_on_interrupt: false,
            interrupted_tx: None,
        }))
    }
}

/// Both native clients enabled and checked, as the app database holds them after a check.
pub fn ready_providers() -> Vec<Provider> {
    providers::catalog()
        .into_iter()
        .map(|mut p| {
            if p.kind == ProviderKind::NativeClient {
                p.enabled = true;
                p.status = ProviderStatus::Available;
                p.version = Some("1".into());
            }
            p
        })
        .collect()
}

/// An app database for `dir`'s tests, outside the real config directory, with both native
/// clients ready.
pub fn ready_app_db(dir: &Scratch) -> PathBuf {
    ready_app_db_at(&dir.0)
}

/// `ready_app_db` for a test project folder that is not at hand as a `Scratch`.
pub fn ready_app_db_at(root: &Path) -> PathBuf {
    let path = project::tests::app_db_beside(root);
    let store = Store::open_app(&path).unwrap();
    for p in ready_providers() {
        store.set_provider_enabled(&p.id, p.enabled).unwrap();
        store
            .record_check(&p.id, p.status, p.version, p.models)
            .unwrap();
    }
    path
}

/// A project with an enabled client, a task, and a flow of the given nodes.
pub struct Seed {
    pub dir: Scratch,
    /// The app database, with the native clients ready.
    pub app_db: PathBuf,
    pub app_store: Store,
    pub ws: Workspace,
    pub task: String,
    pub flow: String,
    pub profile: String,
}

impl Seed {
    pub fn prepare(&self, vcs: &dyn Vcs) -> crate::error::Result<Run> {
        crate::run::prepare_with_guidance(
            &self.ws.store,
            &self.app_store,
            vcs,
            &ready_providers(),
            &[],
            &[],
            crate::run::RunTaskSource::Existing(self.task.clone()),
            &self.flow,
            None,
        )
        .map(|(run, _)| run)
    }

    pub fn create_thread(&self, input: ThreadCreate) -> crate::error::Result<Thread> {
        self.ws.store.create_thread_from(&self.app_store, input)
    }
}

pub fn seeded(label: &str, nodes: impl FnOnce(&str) -> Vec<FlowNode>) -> Seed {
    let dir = Scratch::new(label);
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let app_db = project::tests::app_db_beside(&dir.0);
    let app_store = Store::open_app_empty(&app_db).unwrap();
    for p in ready_providers() {
        app_store.set_provider_enabled(&p.id, p.enabled).unwrap();
        app_store
            .record_check(&p.id, p.status, p.version, p.models)
            .unwrap();
    }
    let mut input = agent_input("Worker", "worker");
    input.limits.max_instances = 2;
    let profile = app_store.create_agent(input).unwrap().id;
    let task = ws.store.create_task(task_input("Do it")).unwrap();
    let flow = app_store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: nodes(&profile),
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    Seed {
        dir,
        app_db,
        app_store,
        ws,
        task: task.id,
        flow: flow.id,
        profile,
    }
}

/// One agent node, `a`.
pub fn one_agent(profile: &str) -> Vec<FlowNode> {
    let mut node = FlowNode::new("a", NodeKind::Agent);
    node.profile_id = Some(profile.into());
    vec![node]
}

/// Waits for the runner to report a failure and returns its code. A notice reaches `notices`
/// through the runner's forwarding thread, so it is waited for, not assumed once a start ended.
pub fn failure(runner: &Runner) -> &'static str {
    let mut code = None;
    wait("a failure notice", || {
        for notice in runner.notices() {
            if let Notice::Failed(error)
            | Notice::BackgroundFailed(error)
            | Notice::StartRefused { error, .. } = notice
            {
                code = Some(error.code());
            }
        }
        code.is_some()
    });
    code.unwrap_or_default()
}

/// Waits for the runner to report that a run changed.
pub fn changed(runner: &Runner) {
    let mut seen = false;
    wait("a change notice", || {
        seen |= runner
            .notices()
            .any(|notice| matches!(notice, Notice::Changed(_) | Notice::Started(_)));
        seen
    });
}

/// Waits for `done` to hold, never longer than ten seconds.
pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Deterministic outputs the fakes answer an external action with.
pub fn simulate_action(job: &ActionJob) -> ActionResult {
    let mut outputs = BTreeMap::new();
    let preview = match job {
        ActionJob::Command { program, args, .. } => {
            let p = format!("[simulated] {program} {}", args.join(" "));
            outputs.insert(
                "stdout".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            outputs.insert(
                "stderr".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(String::new()),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "exit_code".into(),
                TypedValue::new(ValueType::Number, Value::from(0), Taint::Trusted),
            );
            p
        }
        ActionJob::HttpRequest { method, path, .. } => {
            let p = format!("[simulated] {} {path}", method.as_str());
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(200), Taint::Trusted),
            );
            outputs.insert(
                "ok".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(true), Taint::Trusted),
            );
            outputs.insert(
                "body".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            outputs.insert(
                "json".into(),
                TypedValue::new(
                    ValueType::Json,
                    json!({ "simulated": true }),
                    Taint::Trusted,
                ),
            );
            p
        }
        ActionJob::GitHub { op, number, .. } => {
            let p = format!("[simulated] github {}", op.key());
            let n = number.unwrap_or(42);
            outputs.insert(
                "issue_number".into(),
                TypedValue::new(ValueType::Number, Value::from(n), Taint::Trusted),
            );
            outputs.insert(
                "pr_number".into(),
                TypedValue::new(ValueType::Number, Value::from(n), Taint::Trusted),
            );
            outputs.insert(
                "pr_url".into(),
                TypedValue::new(
                    ValueType::Pr,
                    Value::String(format!("https://github.com/example/repo/pull/{n}")),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "ci_status".into(),
                TypedValue::new(
                    ValueType::CiStatus,
                    Value::String("passed".into()),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "merged".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(false), Taint::Trusted),
            );
            p
        }
        ActionJob::DiscordWebhook { message, .. } => {
            let p = format!("[simulated] discord: {message}");
            outputs.insert(
                "sent".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(true), Taint::Trusted),
            );
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(204), Taint::Trusted),
            );
            outputs.insert(
                "preview".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            p
        }
    };
    ActionResult {
        outputs,
        external_ref: Some("simulated".into()),
        preview,
    }
}
