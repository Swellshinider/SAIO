//! The workflow runner. See `docs/agents/runner.md`.
//!
//! The engine runs on its own thread with its own database connection. The UI
//! sends it `Command`s and reads `Notice`s, and everything it decides is stored,
//! so a screen only ever reads runs, events and approvals from the `Store`.
//! What touches the outside world (agents, test commands, the clock) goes
//! through `Backend` (and its `Vcs`, for Git and `gh`), so the engine is tested with a
//! fake and no provider. In the engine Git only runs on worker threads, and `prepare`
//! asks it before it opens its transaction.

pub mod agent;
pub mod automation;
pub mod backend;
pub mod dynamic;
mod engine;
pub mod export;
pub(crate) mod file_context;
pub mod git;
pub mod logs;
pub mod process;
pub(crate) mod recovery_profile;
pub(crate) mod redact;
pub mod report;
pub mod revision;
mod run_context;
pub mod session;
mod session_antigravity;
mod session_claude;
mod session_codex;
mod session_wire;
mod sessions;
pub mod thread;
pub mod transcript;
pub mod usage;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::error::{Error, Result};
use crate::flow;
use crate::model::*;
use crate::providers;
use crate::store::{self, Store};

pub use engine::Engine;
pub(crate) use engine::is_denied;

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;

/// Why a job failed, as a machine-readable code such as `timeout`.
pub type Failure = &'static str;

pub(crate) use backend::redact_answer;

/// One agent instance to run.
pub struct AgentJob {
    pub run_id: String,
    pub node_id: String,
    pub instance: u32,
    /// Which start of the node this is. It is part of the log's name.
    pub round: u32,
    pub profile: AgentProfile,
    /// The project's tool policy, as the run took it.
    pub policy: ToolPolicy,
    /// What the agent is told, for standard input. Built from the task, the
    /// profile and the reports of the steps before it.
    pub prompt: String,
    /// What the run may still spend, for a client that can cap its own cost.
    pub budget_left_usd: Option<f64>,
    /// The agent's worktree. It exists when `run_agent` is called, and the
    /// client must run here and nowhere else.
    pub workdir: PathBuf,
    /// Explicit opt-in allowing a strictly read-only job (such as the AI Task Picker) to run
    /// directly in the project root instead of under `.saio/worktrees/<run_id>/`. Always `false`
    /// for workflow runs.
    pub read_only_root: bool,
    /// The shortest configured timeout, minus the instance's prior runtime.
    pub timeout_seconds: Option<u32>,
    /// Set when the run is cancelled or interrupted. The backend must then
    /// stop the agent and everything it started.
    pub cancel: Arc<AtomicBool>,
    /// The agent may end with a question instead of its report, and the client keeps its
    /// session so the answer can continue it.
    pub asking: bool,
    /// The client session to continue, with `prompt` as the operator's answer.
    pub session: Option<String>,
    /// The verified worktree of a launch eligible for native session recovery.
    pub recovery_checkpoint: Option<String>,
    /// The agent gets the project memory tool (App Settings → Conversations).
    pub memory: bool,
    /// The local server the client talks to, for a local server provider.
    pub endpoint: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AgentResult {
    pub verdict: Option<Verdict>,
    /// `None` when the client does not report it. The run then counts runs and time only.
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
    /// The agent's validated report, as compact JSON (or its final message as text,
    /// for a profile without a known `output_schema`). Bounded, and redacted.
    pub report: Option<String>,
    /// What the agent asked the operator instead of reporting: bounded, and redacted. The
    /// run then waits for the answer, and `session` is what continues it.
    pub question: Option<String>,
    /// The client's session, for an agent that may ask.
    pub session: Option<String>,
    pub usage: crate::model::AgentUsage,
    pub checkpoint: Option<String>,
    pub reported_session_cost_usd: Option<f64>,
}

/// Why an agent job failed, and what it spent before it did. The cost reaches the
/// run's totals whatever happened, because it counts against the budget.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentFailure {
    pub code: Failure,
    /// What the client reported (or was seen to use) before it ended. `None` when unknown.
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
    pub usage: crate::model::AgentUsage,
    /// The kept work of a client stopped at its limit, to continue from.
    pub checkpoint: Option<String>,
    pub session: Option<Box<str>>,
    pub reported_session_cost_usd: Option<f64>,
}

impl From<Failure> for AgentFailure {
    fn from(code: Failure) -> Self {
        Self {
            code,
            cost_usd: None,
            tokens: None,
            usage: Default::default(),
            checkpoint: None,
            session: None,
            reported_session_cost_usd: None,
        }
    }
}

/// Tests compare a failure to its code.
#[cfg(test)]
impl PartialEq<&str> for AgentFailure {
    fn eq(&self, code: &&str) -> bool {
        self.code == *code
    }
}

/// What a `TestPipeline` node's commands came to.
#[derive(Clone, Debug, Default)]
pub struct TestResult {
    /// Every command passed.
    pub passed: bool,
    /// The `TestReport.v1` as compact JSON.
    pub report: Option<String>,
}

/// The commands of one `TestPipeline` node, already checked against the tool policy.
pub struct TestJob {
    // Only test backends read `node_id` to record which node ran; the real one does not.
    #[cfg_attr(not(test), allow(dead_code))]
    pub node_id: String,
    pub commands: Vec<String>,
    /// The tool policy's denied commands. The engine checks the text of a command before it
    /// starts the job, and the backend checks the program it found once more, because the
    /// name on the PATH (`sudo.cmd`, `SUDO`) is what runs.
    pub denied_commands: Vec<String>,
    /// A worktree holding the work under test. It exists when `run_tests` is called.
    pub workdir: PathBuf,
    pub timeout_seconds: Option<u32>,
    pub cancel: Arc<AtomicBool>,
}

/// What `prepare` learns about the project's repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// The commit `HEAD` points at.
    pub head: String,
    /// The working tree has uncommitted changes.
    pub dirty: bool,
}

/// Who a commit is made as. The email is never a real one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub email: String,
}

/// A worktree to make under `.saio/worktrees/<run_id>/<name>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeSpec {
    pub run_id: String,
    /// `<node>-<n>`
    pub name: String,
    /// The branch the worktree is on, created (or reset) at the start point.
    /// `None` for a detached worktree that nothing is committed to.
    pub branch: Option<String>,
    /// The branch to start from, when it exists.
    pub start: Option<String>,
    /// The commit to start from otherwise, the run's base commit.
    pub base: String,
    /// Branches merged in after the start, in order. Missing ones are skipped.
    pub merge: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub kind: FileChangeKind,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub files: Vec<ChangedFile>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub text: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    Done { head: String },
    UpToDate,
}

/// Outcome of polling GitHub CI checks on a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrChecksStatus {
    Pending,
    Passed,
    Failed { summary: String },
}

/// Outcome of safely fast-forwarding the local base branch after a PR merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    Updated,
    AlreadyUpToDate,
    SkippedDirty,
    SkippedDiverged,
    SkippedDetached,
}

/// Git and `gh`, for one project. Every call blocks, so the engine only calls
/// them from worker threads, and `prepare` before it opens its transaction.
pub trait Vcs: Send + Sync {
    fn current_branch(&self) -> std::result::Result<Option<String>, Failure> {
        Err("git_failed")
    }
    fn branch_head(&self, _branch: &str) -> std::result::Result<String, Failure> {
        Err("git_failed")
    }
    fn changes(&self, _dir: &Path, _base: &str) -> std::result::Result<Changes, Failure> {
        Err("git_failed")
    }
    fn file_diff(
        &self,
        _dir: &Path,
        _base: &str,
        _path: &str,
    ) -> std::result::Result<FileDiff, Failure> {
        Err("git_failed")
    }
    fn commit_message(
        &self,
        _dir: &Path,
        _author: &Author,
        _message: &str,
    ) -> std::result::Result<bool, Failure> {
        Err("commit_failed")
    }
    fn merge_into_base(
        &self,
        _dir: &Path,
        _branch: &str,
        _base_branch: &str,
    ) -> std::result::Result<Merged, Failure> {
        Err("git_failed")
    }
    /// `git_missing`, or `not_a_git_repo` for a folder that is not a repository
    /// with a commit.
    fn inspect(&self) -> std::result::Result<Repo, Failure>;
    /// `gh` is on the PATH. Looks at the PATH only and starts nothing.
    fn gh_available(&self) -> bool;
    fn head(&self) -> std::result::Result<String, Failure>;
    /// Makes the worktree, replacing a stale one of the same name. A conflict
    /// while merging fails with `merge_conflict` and leaves nothing half merged.
    fn worktree(&self, spec: &TreeSpec) -> std::result::Result<PathBuf, Failure>;
    fn checkpoint_worktree(&self, _dir: &Path) -> std::result::Result<String, Failure> {
        Ok(String::new())
    }
    fn resume_worktree(
        &self,
        spec: &TreeSpec,
        _checkpoint: Option<&str>,
    ) -> std::result::Result<PathBuf, Failure> {
        self.worktree(spec)
    }
    fn resume_existing_worktree(
        &self,
        _spec: &TreeSpec,
        _checkpoint: &str,
    ) -> std::result::Result<PathBuf, Failure> {
        Err("worktree_failed")
    }
    /// Commits what changed in `dir`. Nothing changed, nothing committed.
    fn commit(
        &self,
        dir: &Path,
        author: &Author,
        message: &str,
    ) -> std::result::Result<(), Failure>;
    /// Throws away what changed in `dir`.
    fn discard(&self, dir: &Path) -> std::result::Result<(), Failure>;
    /// The remote has `branch` at the same commit as the local branch.
    fn remote_has(&self, branch: &str) -> std::result::Result<bool, Failure>;
    /// `force` overwrites the remote branch, only if it is still where it was just seen.
    fn push(&self, branch: &str, force: bool) -> std::result::Result<(), Failure>;
    /// An open pull request exists for `branch`.
    fn pull_request_exists(&self, branch: &str) -> std::result::Result<bool, Failure>;
    /// An empty `base` targets the repository's default branch.
    fn open_pull_request(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<(), Failure>;
    /// A pull request of `branch` at its local commit was merged.
    fn pull_request_merged(&self, branch: &str) -> std::result::Result<bool, Failure>;
    /// Merges the pull request of `branch`, only if it is still at the local commit.
    fn merge_pull_request(
        &self,
        branch: &str,
        method: MergeMethod,
    ) -> std::result::Result<(), Failure>;
    /// Status of CI checks on the pull request for `branch`.
    fn pr_checks(&self, _branch: &str) -> std::result::Result<PrChecksStatus, Failure> {
        Ok(PrChecksStatus::Passed)
    }
    /// Safely fast-forwards the local `base_branch` from the remote after a PR merge.
    fn sync_base_branch(&self, _base_branch: &str) -> std::result::Result<SyncOutcome, Failure> {
        Ok(SyncOutcome::AlreadyUpToDate)
    }
    /// Removes the run's worktrees. Branches stay. `current` is asked while no
    /// worktree is being made, and a `false` means the run started again since:
    /// nothing is removed then. Returns whether none is left.
    fn remove_worktrees(&self, run_id: &str, current: &dyn Fn() -> bool) -> bool;
    /// Deletes a branch nothing else holds (`git branch -d`), to undo a worktree that was
    /// made and never used. A branch that is gone is fine. Remove its worktree first.
    /// `force` (`git branch -D`) also drops a branch holding unmerged work.
    fn delete_branch(&self, _branch: &str, _force: bool) -> std::result::Result<(), Failure> {
        Ok(())
    }
    fn remove_worktrees_except(
        &self,
        run_id: &str,
        keep: &[String],
        current: &dyn Fn() -> bool,
    ) -> bool {
        keep.is_empty() && self.remove_worktrees(run_id, current)
    }
}

/// What the engine needs from the outside world. Called from worker threads.
pub trait Backend: Send + Sync {
    /// Git and `gh` for the project.
    fn vcs(&self) -> &dyn Vcs;
    /// An independent policy snapshot sharing the project's Git locks and ownership records.
    fn vcs_with_policy(&self, policy: &ToolPolicy) -> Arc<dyn Vcs>;
    /// A failure carries what the agent spent before it, so the run's budget sees it.
    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure>;
    fn session_available(&self, _job: &AgentJob, _id: &str) -> bool {
        true
    }
    fn recovery_configured(&self, _profile: &AgentProfile) -> bool {
        false
    }
    fn cleanup_sessions(&self, _run: &Run, _current: &dyn Fn() -> bool) {}
    fn cumulative_session_cost(&self, _job: &AgentJob) -> bool {
        false
    }
    /// `passed` when every command passed, not when a test failed, and `Err`
    /// when the commands could not run.
    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure>;
    /// A clock that only moves forward, for the runtime budget.
    fn seconds(&self) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs()
    }
    /// Whether `open_session` can succeed. Threads ask first, so nothing is made on disk (a
    /// worktree) for a session that cannot open. A backend without sessions keeps this default.
    fn sessions_supported(&self) -> bool {
        false
    }
    /// Opens an interactive multi-turn session for a thread.
    /// A backend without sessions returns `Err("session_unsupported")`.
    fn open_session(
        &self,
        _config: session::SessionOpen,
        _events: mpsc::Sender<session::SessionEvent>,
    ) -> std::result::Result<Box<dyn session::InteractiveSession>, Failure> {
        Err("session_unsupported")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QuestionTarget {
    pub instance: u32,
    pub round: u32,
    pub question: u32,
}

/// The most one `Command::ExtendLimit` may add.
pub const MAX_LIMIT_EXTENSION: u32 = 10_000;

/// What the operator can ask of the engine. Errors come back as `Notice::Failed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Start a run made by `prepare`.
    Begin(String),
    /// Continue an interrupted run.
    Resume(String),
    ResumeAgent {
        run: String,
        node: String,
        instance: u32,
        dispatch: u32,
    },
    Cancel(String),
    Approve(String),
    Reject(String),
    RequestChanges {
        run: String,
        node: String,
        round: u32,
        target: String,
        text: String,
    },
    /// Run a blocked node again. It asks for approval again if it needs one.
    Retry {
        run: String,
        node: String,
    },
    /// Continue the agents a blocked node stopped at their limit, with `by` more turns and
    /// tool calls each. Their work is kept.
    ExtendLimit {
        run: String,
        node: String,
        by: u32,
    },
    /// Leave out a blocked node whose failure action is `await_decision`.
    Skip {
        run: String,
        node: String,
    },
    /// Answer the question a node's agent is waiting on. The agent carries on from it.
    Answer {
        run: String,
        node: String,
        target: QuestionTarget,
        text: String,
    },
    Decline {
        run: String,
        node: String,
        target: QuestionTarget,
    },
    /// Stop everything and mark the active run interrupted.
    Shutdown,
}

/// Which task a workflow run targets when started through `Runner::start_for_thread`.
#[derive(Clone, Debug)]
pub enum RunTaskSource {
    Existing(String),
    Create(TaskInput),
}

/// Optional thread that owns an embedded `ThreadItemKind::RunCard` for a newly started run.
#[derive(Clone, Debug)]
pub enum RunThreadTarget {
    /// Embed the run card into an existing idle, unarchived thread (and link `task_id` if unset).
    Existing { thread_id: String },
    /// Create a new thread linked to the run's task and embed the run card atomically.
    New {
        profile_id: String,
        title: Option<String>,
        location: ExecutionLocation,
    },
}

pub enum Notice {
    /// A run was prepared and attached to a thread (existing or newly created).
    ThreadRunStarted {
        run_id: String,
        thread_id: String,
    },
    /// The run changed. Read it from the store.
    Changed(String),
    Failed(Error),
}

pub enum Msg {
    Command(Command),
    Resume(String, PendingResume),
    Finished(Finished),
    Tick,
}

pub struct Finished {
    pub run_id: String,
    pub node_id: String,
    pub round: u32,
    /// Which instance of the node, `0` for a test pipeline.
    pub instance: u32,
    pub dispatch: u32,
    pub outcome: Outcome,
}

pub enum Outcome {
    Agent(std::result::Result<AgentResult, AgentFailure>),
    Tests(std::result::Result<TestResult, Failure>),
    /// Integration merged the worker branches. `true` when the project's `HEAD`
    /// had moved off the base commit.
    Integration(std::result::Result<bool, Failure>),
    /// What the source control step found on the remote before acting.
    Remote(std::result::Result<Remote, Failure>),
    /// Push completed. `true` when an open pull request already exists for the branch.
    Push(std::result::Result<bool, Failure>),
    PullRequest(std::result::Result<(), Failure>),
    CiWait(std::result::Result<PrChecksStatus, Failure>),
    Merge(std::result::Result<(), Failure>),
    BaseSync(std::result::Result<SyncOutcome, Failure>),
}

/// The state of the remote when the source control step reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Remote {
    /// The project's `HEAD` is not the base commit.
    pub drift: bool,
    /// The run branch is on the remote at the same commit.
    pub pushed: bool,
    /// An open pull request exists for the run branch.
    pub pull_request: bool,
    /// The step merges and its pull request already is. Nothing is left to do.
    pub merged: bool,
}

/// What the app does when a notice arrives, so a screen shows the result of a command
/// at once, even when nothing else would draw a frame. It runs on a runner thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The engine thread, seen from the UI.
pub struct Runner {
    tx: Sender<Msg>,
    notices: Receiver<Notice>,
    /// Where the engine and a start send notices. A forwarding thread passes them on to
    /// `notices` and then calls the waker.
    notice_tx: Sender<Notice>,
    waker: Arc<Mutex<Option<Waker>>>,
    thread: Option<JoinHandle<()>>,
    database: PathBuf,
    /// The app-wide database that holds the provider settings.
    app_db: PathBuf,
    backend: Arc<dyn Backend>,
    /// A `start` is still preparing its run.
    starting: Arc<AtomicBool>,
    preparing: RefCell<Option<JoinHandle<()>>>,
    pending_resumes: Arc<AtomicUsize>,
    /// The runner is being dropped, so a start that finishes now must not begin its run.
    closing: Arc<AtomicBool>,
    /// Shared with the engine: whether the agents it starts get the project memory tool.
    memory: Arc<AtomicBool>,
}

/// Clears the flag of a start when its thread ends, however it ends.
struct Starting(Arc<AtomicBool>);

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Keeps an interrupted run busy for the close guard until the engine handles its Resume.
pub struct PendingResume(Arc<AtomicUsize>);

impl PendingResume {
    fn new(pending: &Arc<AtomicUsize>) -> Self {
        pending.fetch_add(1, Ordering::SeqCst);
        Self(pending.clone())
    }
}

impl Drop for PendingResume {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runner {
    pub fn spawn(database: &Path, app_db: &Path, backend: Arc<dyn Backend>) -> Result<Self> {
        let store = Store::open(database)?;
        let (tx, rx) = mpsc::channel();
        let (notice_tx, engine_notices) = mpsc::channel();
        let (out_tx, notices) = mpsc::channel();
        let waker: Arc<Mutex<Option<Waker>>> = Arc::default();
        let wake = waker.clone();
        std::thread::spawn(move || {
            for notice in engine_notices {
                if out_tx.send(notice).is_err() {
                    break;
                }
                let wake = wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(wake) = wake {
                    wake();
                }
            }
        });
        let engine = Engine::new(store, backend.clone(), tx.clone(), notice_tx.clone());
        let memory = engine.memory.clone();
        let closing = Arc::<AtomicBool>::default();
        let stop = closing.clone();
        let thread = std::thread::spawn(move || engine.run_loop(rx, stop));
        Ok(Self {
            tx,
            notices,
            notice_tx,
            waker,
            thread: Some(thread),
            database: database.to_path_buf(),
            app_db: app_db.to_path_buf(),
            backend,
            starting: Arc::default(),
            preparing: RefCell::default(),
            pending_resumes: Arc::default(),
            closing,
            memory,
        })
    }

    /// Whether agents started from now on get the project memory tool.
    pub fn set_project_memory(&self, enabled: bool) {
        self.memory.store(enabled, Ordering::SeqCst);
    }

    /// Calls `wake` whenever a notice is sent, from the thread that sent it.
    pub fn on_notice(&self, wake: Waker) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    pub fn send(&self, command: Command) {
        let msg = match command {
            Command::Resume(id) => Msg::Resume(id, PendingResume::new(&self.pending_resumes)),
            command => Msg::Command(command),
        };
        let _ = self.tx.send(msg);
    }

    /// Starts a run of `flow_id` on `task_id` without blocking the caller: `prepare`
    /// waits on Git, so it runs on its own thread with its own connection. A run it
    /// makes is begun, and a refusal arrives as `Notice::Failed` with the code. Only one
    /// start prepares at a time, and a second is refused with `run_active`. A start that
    /// panics reports `invalid_state`, and one that finishes while the runner is being
    /// dropped leaves its run `interrupted` instead of beginning it.
    pub fn start(&self, task_id: &str, flow_id: &str) -> Result<()> {
        self.start_for_thread(RunTaskSource::Existing(task_id.to_owned()), flow_id, None)
    }

    /// Starts a run of `flow_id` on `task`, optionally linking and embedding a
    /// `ThreadItemKind::RunCard` into an existing or newly created thread inside the same
    /// atomic `prepare` transaction. A refusal leaves no stray task, thread, or run behind.
    pub fn start_for_thread(
        &self,
        task: RunTaskSource,
        flow_id: &str,
        target: Option<RunThreadTarget>,
    ) -> Result<()> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(Error::Validation("invalid_state"));
        }
        let free = Ordering::SeqCst;
        if self
            .starting
            .compare_exchange(false, true, free, free)
            .is_err()
        {
            return Err(Error::Validation("run_active"));
        }
        let guard = Starting(self.starting.clone());
        let (database, app_db) = (self.database.clone(), self.app_db.clone());
        let backend = self.backend.clone();
        let (tx, notices) = (self.tx.clone(), self.notice_tx.clone());
        let closing = self.closing.clone();
        let flow_id = flow_id.to_owned();
        let worker = std::thread::spawn(move || {
            let _guard = guard;
            let work = std::panic::AssertUnwindSafe(|| {
                let store = Store::open(&database)?;
                let app_store = Store::open_app(&app_db)?;
                let provider_list = app_store.providers()?;
                let global_skills = app_store
                    .skills_lenient()
                    .map(|(list, _)| list)
                    .unwrap_or_default();
                let global_instructions = app_store
                    .instructions_lenient()
                    .map(|(list, _)| list)
                    .unwrap_or_default();
                let (run, thread_id) = prepare_with_guidance(
                    &store,
                    &app_store,
                    backend.vcs(),
                    &provider_list,
                    &global_skills,
                    &global_instructions,
                    task,
                    &flow_id,
                    target,
                )?;
                if closing.load(Ordering::SeqCst) {
                    // Nobody is left to run it. It is not left queued, which would be active.
                    store.interrupt_runs()?;
                    return Ok(None);
                }
                Ok(Some((run, thread_id)))
            });
            let made =
                std::panic::catch_unwind(work).unwrap_or(Err(Error::Validation("invalid_state")));
            // The notice goes out before the flag clears. It still reaches `notices` through the
            // forwarding thread, so a caller waits for the notice (or the waker), not for the flag.
            match made {
                Ok(Some((run, Some(thread_id)))) => {
                    let _ = tx.send(Msg::Command(Command::Begin(run.id.clone())));
                    let _ = notices.send(Notice::ThreadRunStarted {
                        run_id: run.id,
                        thread_id,
                    });
                }
                Ok(Some((run, None))) => {
                    let _ = tx.send(Msg::Command(Command::Begin(run.id.clone())));
                    let _ = notices.send(Notice::Changed(run.id));
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = notices.send(Notice::Failed(error));
                }
            }
        });
        // An earlier preparation can only have cleared `starting` after it last wrote.
        *self.preparing.borrow_mut() = Some(worker);
        Ok(())
    }

    /// A start is still preparing its run, so the run is not in the store yet.
    pub fn starting(&self) -> bool {
        self.starting.load(Ordering::SeqCst)
    }

    /// A start or resume may still be missing from `Store::active_run`.
    pub fn admitting(&self) -> bool {
        self.starting() || self.pending_resumes.load(Ordering::SeqCst) > 0
    }

    /// Stops dispatch before the caller moves this runner to its shutdown thread.
    pub fn request_shutdown(&self) {
        if !self.closing.swap(true, Ordering::SeqCst) {
            self.send(Command::Shutdown);
        }
    }

    /// What happened since the last call.
    pub fn notices(&self) -> impl Iterator<Item = Notice> + '_ {
        self.notices.try_iter()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.request_shutdown();
        if let Some(worker) = self.preparing.get_mut().take() {
            let _ = worker.join();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Effective profile for a `Condition` node that runs its own AI router agent:
/// always strictly read-only (`AgentPermissions::read_only()`), non-mutating, and
/// validated against `DecisionReport.v1`.
pub(crate) fn condition_router_profile(profile: &AgentProfile) -> AgentProfile {
    let mut router = profile.clone();
    router.output_schema = report::DECISION.to_owned();
    if agent::needs_review_report(&router) {
        router.role = "orchestrator".to_owned();
    }
    router.permissions = AgentPermissions::read_only();
    router
}

/// Effective tool policy for a `Condition` router agent: strips custom tool assignments
/// so `assigned()` is always empty and the router can never obtain shell access.
pub(crate) fn condition_router_policy(policy: &ToolPolicy) -> ToolPolicy {
    let mut router_policy = policy.clone();
    router_policy.tools.clear();
    router_policy
}

/// Checks that `flow_id` can run on `task_id` and creates the run, queued.
/// Nothing is created when it is refused. Git is asked before the transaction
/// opens, so a slow repository never holds the database.
///
/// This blocks on Git: it starts `git` and waits, up to a minute for each
/// question. Callers must run it off the UI thread.
#[cfg(test)]
pub fn prepare(store: &Store, vcs: &dyn Vcs, task_id: &str, flow_id: &str) -> Result<Run> {
    let (run, _) = prepare_with(
        store,
        vcs,
        &fake::ready_providers(),
        RunTaskSource::Existing(task_id.to_owned()),
        flow_id,
        None,
    )?;
    Ok(run)
}

/// Checks that `flow_id` can run, optionally creates the task, creates the queued run, and
/// optionally attaches a `ThreadItemKind::RunCard` to an existing or newly created thread —
/// all inside one SQLite transaction. Nothing is written if any check fails.
#[cfg(test)]
pub fn prepare_with(
    store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    prepare_with_skills(
        store,
        vcs,
        provider_list,
        &[],
        task_source,
        flow_id,
        thread_target,
    )
}

#[cfg(test)]
pub fn prepare_with_skills(
    store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    global_skills: &[Skill],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    prepare_with_guidance(
        store,
        store,
        vcs,
        provider_list,
        global_skills,
        &[],
        task_source,
        flow_id,
        thread_target,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_with_guidance(
    store: &Store,
    app_store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    global_skills: &[Skill],
    global_instructions: &[AgentInstruction],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    let repo = vcs.inspect().map_err(Error::Validation)?;
    let gh = vcs.gh_available();
    // The pull request targets the branch the project is on. Detached, or a name Git
    // could not be given safely, it targets the repository's default branch.
    let base_branch = vcs
        .current_branch()
        .ok()
        .flatten()
        .filter(|b| git::is_safe_branch(b))
        .unwrap_or_default();
    let (flow, agents) = app_store.snapshot(|app| Ok((app.flow(flow_id)?, app.agents()?)))?;
    store.atomic(|store| {
        if store.active_run()?.is_some() {
            return Err(Error::Validation("run_active"));
        }
        let policy = store.tool_policy()?;
        if flow::has_errors(&flow::validate(&FlowInput::from_definition(&flow), &agents)) {
            return Err(Error::Validation("flow_invalid"));
        }

        // The dynamic steps need what they read, and a policy other than `fixed` is for agents.
        dynamic::check(&flow.nodes, &agents).map_err(|_| Error::Validation("node_not_runnable"))?;

        let mut profiles: Vec<AgentProfile> = Vec::new();
        for node in &flow.nodes {
            let is_condition_agent = node.kind == NodeKind::Condition
                && node.config.condition.mode == ConditionMode::AgentDecision
                && node.profile_id.is_some();
            // The id becomes part of a branch name and a path.
            let makes_tree = matches!(
                node.kind,
                NodeKind::Agent | NodeKind::TestPipeline | NodeKind::Integration
            ) || is_condition_agent;
            // The folder `<node>-<n>` is a ref component too, so it has to fit as well.
            let last = node.spawn.min_instances.max(node.spawn.max_instances);
            let names_fit =
                git::is_safe_name(&node.id) && git::is_safe_name(&git::tree_name(&node.id, last));
            if makes_tree && !names_fit {
                return Err(Error::Validation("node_not_runnable"));
            }
            if node.kind == NodeKind::SourceControl {
                if !gh {
                    return Err(Error::Validation("gh_missing"));
                }
                if !git::is_safe_remote(&policy.remote) {
                    return Err(Error::Validation("remote_invalid"));
                }
                // The run branch is made by an Integration node. Without one there is
                // nothing to push, and that must not be found out after the budget is spent.
                let integrated = engine::upstream(&flow.nodes, &node.id)
                    .iter()
                    .any(|n| n.id != node.id && n.kind == NodeKind::Integration);
                if !integrated {
                    return Err(Error::Validation("flow_invalid"));
                }
                if node.config.ci_poll_seconds > 3600 || node.config.ci_timeout_minutes > 1440 {
                    return Err(Error::Validation("node_not_runnable"));
                }
            }
            if node.kind != NodeKind::Agent && !is_condition_agent {
                continue;
            }
            let profile = agents
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .ok_or(Error::Validation("flow_invalid"))?;
            if !profile.enabled {
                return Err(Error::Validation("agent_disabled"));
            }
            if let Some(code) = providers::not_ready(provider_list, &profile.model_policy.provider)
            {
                return Err(Error::Validation(code));
            }
            // What the client cannot enforce is refused now, never dropped later.
            let client = agent::Client::for_provider(&profile.model_policy.provider)
                .ok_or(Error::Validation("provider_not_runnable"))?;
            let (effective, effective_policy) = if is_condition_agent {
                (
                    condition_router_profile(profile),
                    condition_router_policy(&policy),
                )
            } else {
                (profile.clone(), policy.clone())
            };
            agent::runnable(client, &effective, &effective_policy).map_err(Error::Validation)?;
            if !profiles.iter().any(|p| p.id == profile.id) {
                profiles.push(profile.clone());
            }
        }

        // Validate any target existing thread before creating a task or run.
        let existing_thread = match &thread_target {
            Some(RunThreadTarget::Existing { thread_id }) => {
                let thread = store.thread(thread_id)?;
                if thread.archived {
                    return Err(Error::Validation("thread_archived"));
                }
                if thread.status.is_active() {
                    return Err(Error::Validation("thread_active"));
                }
                Some(thread)
            }
            _ => None,
        };

        let task: Task = match task_source {
            RunTaskSource::Existing(task_id) => store.get(store::TASK, &task_id)?,
            RunTaskSource::Create(input) => store.create_task(input)?,
        };

        let now = store.now()?;
        let id = store.new_id("run")?;
        let branch = git::run_branch(&task.id, &id).ok_or(Error::Validation("invalid_state"))?;
        let skills = crate::skills::snapshot_for_run(global_skills, &profiles);
        let instructions = crate::instructions::snapshot_for_run(global_instructions, &profiles);
        let endpoints = provider_list
            .iter()
            .filter(|p| providers::is_local(&p.id))
            .filter(|p| profiles.iter().any(|a| a.model_policy.provider == p.id))
            .filter_map(|p| Some((p.id.clone(), p.endpoint.clone()?)))
            .collect();
        let run = Run {
            id,
            branch,
            run_branch_created: false,
            base_commit: repo.head.clone(),
            base_branch: base_branch.clone(),
            task,
            nodes: flow.nodes.iter().map(|n| NodeState::new(&n.id)).collect(),
            rework_loops: vec![0; flow.rework_edges.len()],
            condition_loops: Default::default(),
            rework_notes: Vec::new(),
            plan_revisions: Vec::new(),
            flow,
            profiles,
            skills,
            instructions,
            budget: store.budget()?,
            tool_policy: policy,
            endpoints,
            status: RunStatus::Queued,
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
            cause: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            finished_at: None,
        };
        store.save_run(&run)?;
        store.set_task_status(&run.task.id, TaskStatus::InProgress)?;
        store.add_event(&run.id, Actor::Operator, EventKind::RunCreated, None, None)?;
        if repo.dirty {
            // Agents work from the base commit, so this does not stop the run.
            let detail = Some("uncommitted_changes");
            store.add_event(&run.id, Actor::System, EventKind::Warning, None, detail)?;
        }

        let attached_thread = match (thread_target, existing_thread) {
            (Some(RunThreadTarget::Existing { .. }), Some(mut thread)) => {
                let needs_link = match thread.task_id.as_deref() {
                    None => true,
                    Some(tid) => store.find::<Task>(store::TASK, tid)?.is_none(),
                };
                if needs_link {
                    thread.task_id = Some(run.task.id.clone());
                }
                thread.updated_at = now.clone();
                store.save_thread(&thread)?;
                let seq = store.next_thread_seq(&thread.id)?;
                let item = ThreadItem {
                    id: store.new_id("ti")?,
                    thread_id: thread.id.clone(),
                    turn: thread.active_turn,
                    seq,
                    created_at: now,
                    kind: ThreadItemKind::RunCard {
                        run_id: run.id.clone(),
                    },
                };
                store.save_thread_item(&item)?;
                Some(thread.id)
            }
            (
                Some(RunThreadTarget::New {
                    profile_id,
                    title,
                    location,
                }),
                _,
            ) => {
                let thread_profile = agents
                    .iter()
                    .find(|a| a.id == profile_id)
                    .ok_or(Error::NotFound)?;
                let thread_id = store.new_id("th")?;
                let thread = store.build_thread_with_profile(
                    thread_id,
                    ThreadCreate {
                        profile_id,
                        title: title.or_else(|| Some(run.task.title.clone())),
                        model_override: None,
                        location,
                        task_id: Some(run.task.id.clone()),
                        skill_overrides: ThreadSkillOverrides::default(),
                        instruction_overrides: Default::default(),
                        permission_mode: None,
                    },
                    thread_profile,
                )?;
                store.save_thread(&thread)?;
                let item = ThreadItem {
                    id: store.new_id("ti")?,
                    thread_id: thread.id.clone(),
                    turn: 0,
                    seq: 1,
                    created_at: now,
                    kind: ThreadItemKind::RunCard {
                        run_id: run.id.clone(),
                    },
                };
                store.save_thread_item(&item)?;
                Some(thread.id)
            }
            _ => None,
        };

        Ok((run, attached_thread))
    })
}
