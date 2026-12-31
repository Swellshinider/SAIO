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
pub mod expr;
pub(crate) mod file_context;
pub mod git;
pub mod logs;
pub mod models;
pub mod nodes;
mod prepare;
pub mod process;
pub(crate) mod redact;
pub mod report;
pub mod revision;
mod run_context;
pub mod session;
mod session_antigravity;
mod session_claude;
mod session_codex;
mod session_wire;
pub mod thread;
pub mod transcript;
pub mod triggers;
pub mod usage;
pub mod workspace;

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
pub(crate) use engine::{conflict_agent, is_denied, step_has_instructions, step_writes_text};
pub use engine::{conflict_sides, publication};
#[cfg(test)]
pub use prepare::flow_requires_git;
pub use prepare::{
    Admission, StartRequest, host_thread, prepare_or_enqueue, prepare_with_guidance,
};
#[cfg(test)]
pub use prepare::{prepare, prepare_with};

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
    /// The agent may end with a question instead of its report.
    pub asking: bool,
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
    /// run then waits for the answer.
    pub question: Option<String>,
    pub usage: crate::model::AgentUsage,
    pub checkpoint: Option<String>,
    /// File changes captured from a `DirectorySnapshot` workspace according to `file_output`.
    pub file_changes: Vec<PendingFileWrite>,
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
}

impl From<Failure> for AgentFailure {
    fn from(code: Failure) -> Self {
        Self {
            code,
            cost_usd: None,
            tokens: None,
            usage: Default::default(),
            checkpoint: None,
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
    /// The pull request exists, but GitHub has not reported any check runs yet.
    NoChecks,
    Pending,
    Passed,
    Failed {
        summary: String,
    },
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
    /// Replaces the message of the merge commit `commit`, keeping its tree and parents, only
    /// while it is the tip of `branch` and no other branch has it. `false`: left as it was.
    fn reword(
        &self,
        _branch: &str,
        _commit: &str,
        _message: &str,
    ) -> std::result::Result<bool, Failure> {
        Err("git_failed")
    }
    fn head(&self) -> std::result::Result<String, Failure>;
    /// Pushes `commit`, which was the tip of `branch`, as that branch: what was joined since
    /// stays behind.
    fn push_commit(
        &self,
        branch: &str,
        _commit: &str,
        force: bool,
    ) -> std::result::Result<(), Failure> {
        self.push(branch, force)
    }
    /// Makes the worktree, replacing a stale one of the same name. A conflict
    /// while merging fails with `merge_conflict` and leaves nothing half merged.
    fn worktree(&self, spec: &TreeSpec) -> std::result::Result<PathBuf, Failure>;
    /// `worktree` for a join: a conflict is not aborted, the merge stays open in the worktree
    /// and is returned.
    fn join(
        &self,
        spec: &TreeSpec,
    ) -> std::result::Result<(PathBuf, Option<MergeConflict>), Failure> {
        Ok((self.worktree(spec)?, None))
    }
    /// The verified worktree of an open conflict on the run branch `branch`.
    fn conflict_tree(
        &self,
        _run_id: &str,
        _branch: &str,
        _conflict: &MergeConflict,
    ) -> std::result::Result<PathBuf, Failure> {
        Err("worktree_failed")
    }
    /// `conflict_unresolved` unless every conflicted file is resolved and nothing else changed.
    fn check_merge(
        &self,
        _run_id: &str,
        _branch: &str,
        _conflict: &MergeConflict,
    ) -> std::result::Result<(), Failure> {
        Err("git_failed")
    }
    /// `check_merge`, commit the merge and merge what is left, which may conflict again.
    fn conclude_merge(
        &self,
        _run_id: &str,
        _branch: &str,
        _conflict: &MergeConflict,
    ) -> std::result::Result<(PathBuf, Option<MergeConflict>), Failure> {
        Err("git_failed")
    }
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
    /// The project root folder on disk, used by non-Git `DirectorySnapshot` workspaces.
    fn project_root(&self) -> Option<&Path> {
        None
    }
    /// A failure carries what the agent spent before it, so the run's budget sees it.
    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure>;
    /// `passed` when every command passed, not when a test failed, and `Err`
    /// when the commands could not run.
    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure>;
    /// Executes an external action node (`Command`, `HttpRequest`, `GitHub`, `DiscordWebhook`).
    fn execute_action(
        &self,
        job: &nodes::ActionJob,
        cancel: &AtomicBool,
    ) -> std::result::Result<nodes::ActionResult, Failure> {
        nodes::execute_action_os(job, cancel)
    }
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
    /// Continue an interrupted run immediately (refuses with `run_active` if limits are full).
    Resume(String),
    /// Remove a pending request from the persistent queue.
    CancelQueued(String),
    /// Resume draining the persistent queue (e.g. after reopening a project).
    ResumeQueue,
    /// Pause draining the persistent queue without cancelling running runs.
    #[cfg(test)]
    PauseQueue,
    /// Try to admit the oldest eligible queued request if not paused.
    #[cfg(test)]
    DrainQueue,
    /// Resolve a `ResolveFileConflict` (or `ApplyFiles`) approval with an explicit file choice.
    ResolveFileConflict {
        approval_id: String,
        resolution: FileConflictResolution,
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
    /// Resolve the merge conflict a blocked join is stopped on. `Retry` starts the join over.
    ResolveConflict {
        run: String,
        node: String,
        how: ResolveHow,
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

/// Which task (if any) a workflow run targets.
#[derive(Clone, Debug)]
pub enum RunTaskSource {
    Existing(String),
    /// A task the picker chose: admitted only while it is still open.
    Claim(String),
    Create(TaskInput),
    /// Ad-hoc or triggered execution without creating or linking a task.
    None {
        inputs: std::collections::BTreeMap<String, serde_json::Value>,
        trigger: RunTriggerMeta,
    },
}

impl From<&String> for RunTaskSource {
    fn from(task_id: &String) -> Self {
        Self::Existing(task_id.clone())
    }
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
        /// The operator asked for this run just now, so the app may move to it. Not so for
        /// triggers, the automation worker and queued requests.
        operator: bool,
    },
    /// A run the operator asked for just now started without a conversation.
    Started(String),
    /// The run changed. Read it from the store.
    Changed(String),
    /// A start the operator asked for just now went to the queue instead.
    StartQueued,
    /// The persistent run queue changed (enqueued, cancelled, drained or paused).
    QueueChanged,
    Failed(Error),
    /// A run start was refused with structured context (e.g. which step, agent and permission
    /// field prevented execution).
    StartRefused {
        error: Error,
        issue: Option<agent::PermissionIssue>,
        flow_id: String,
        flow_name: Option<String>,
        background: bool,
        claim: bool,
    },
    /// A failure of work nobody is waiting on (a trigger, the queue, the engine's own
    /// progress), so a pending start of the operator's keeps its place.
    BackgroundFailed(Error),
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
    /// The worker branches were merged into the run branch.
    Integration(std::result::Result<Joined, Failure>),
    /// What the source control step found on the remote before acting.
    Remote(std::result::Result<Remote, Failure>),
    /// Push completed. `true` when an open pull request already exists for the branch.
    Push(std::result::Result<bool, Failure>),
    PullRequest(std::result::Result<(), Failure>),
    CiWait(std::result::Result<PrChecksStatus, Failure>),
    Merge(std::result::Result<(), Failure>),
    BaseSync(std::result::Result<SyncOutcome, Failure>),
    /// The merge commit took the step's message. `false` when it was left as it was.
    Reword(std::result::Result<bool, Failure>),
    Action(std::result::Result<(String, nodes::ActionResult), (String, Failure)>),
}

/// What merging the worker branches into the run branch found.
pub struct Joined {
    /// The project's `HEAD` is not the base commit.
    pub drift: bool,
    /// The changed files and patch against the base commit, bounded. Empty unless the job
    /// was asked for it.
    pub changes: String,
    /// The run branch's new tip, when a job asked for `changes` moved it.
    pub tip: Option<String>,
    /// The join stopped on a conflict, left open in its worktree.
    pub conflict: Option<Box<MergeConflict>>,
}

/// How the operator wants an open merge conflict resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveHow {
    /// An agent of the run resolves it: `profile`, else the step's, else the one whose
    /// branch conflicted.
    Agent { profile: Option<String> },
    /// The files in the conflict's folder are resolved: check them and go on.
    Continue,
}

/// The state of the remote when the source control step reaches it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    /// Where the run branch is, unless its pull request is merged.
    pub head: Option<String>,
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
    /// When a screen test sets it, commands stay here and never reach the engine.
    #[cfg(test)]
    pub(crate) held: RefCell<Option<Vec<Command>>>,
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
    /// Concurrent `start_request` preparations in flight.
    preparing_count: Arc<AtomicUsize>,
    preparing: RefCell<Option<JoinHandle<()>>>,
    /// Join handles for `start_request` worker threads, awaited in `Drop` before lock release.
    preparing_requests: Mutex<Vec<JoinHandle<()>>>,
    pending_resumes: Arc<AtomicUsize>,
    /// The runner is being dropped, so a start that finishes now must not begin its run.
    closing: Arc<AtomicBool>,
    /// Shared with the engine: whether the agents it starts get the project memory tool.
    memory: Arc<AtomicBool>,
    /// Shared ledger of files written by this runner so `FileWatch` ignores self-writes.
    self_writes: triggers::SelfWriteLedger,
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
        let mut engine = Engine::new(store, backend.clone(), tx.clone(), notice_tx.clone());
        engine.set_app_db(app_db.to_path_buf());
        let memory = engine.memory.clone();
        let self_writes = engine.self_writes.clone();
        let closing = Arc::<AtomicBool>::default();
        let stop = closing.clone();
        let thread = std::thread::spawn(move || engine.run_loop(rx, stop));
        Ok(Self {
            #[cfg(test)]
            held: RefCell::default(),
            tx,
            notices,
            notice_tx,
            waker,
            thread: Some(thread),
            database: database.to_path_buf(),
            app_db: app_db.to_path_buf(),
            backend,
            starting: Arc::default(),
            preparing_count: Arc::default(),
            preparing: RefCell::default(),
            preparing_requests: Mutex::default(),
            pending_resumes: Arc::default(),
            closing,
            memory,
            self_writes,
        })
    }

    /// Returns the shared self-write ledger so `TriggerEvaluator` skips files written by runs.
    pub fn self_writes(&self) -> triggers::SelfWriteLedger {
        self.self_writes.clone()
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
        #[cfg(test)]
        if let Some(held) = self.held.borrow_mut().as_mut() {
            held.push(command);
            return;
        }
        let msg = match command {
            Command::Resume(id) => Msg::Resume(id, PendingResume::new(&self.pending_resumes)),
            command => Msg::Command(command),
        };
        let _ = self.tx.send(msg);
    }

    /// Starts a run of `flow_id` on `task` without blocking the caller: `prepare`
    /// waits on Git, so it runs on its own thread with its own connection. A run it
    /// makes is begun, and a refusal arrives as `Notice::StartRefused` (`claim: true`
    /// for a `RunTaskSource::Claim`). Only one
    /// start prepares at a time, and a second is refused with `run_active`. A start that
    /// panics reports `invalid_state`, and one that finishes while the runner is being
    /// dropped leaves its run `interrupted` instead of beginning it.
    pub fn start(&self, task: impl Into<RunTaskSource>, flow_id: &str) -> Result<()> {
        self.start_for_thread(task.into(), flow_id, None)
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
        let claim = matches!(task, RunTaskSource::Claim(_));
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
                        operator: !claim,
                    });
                }
                Ok(Some((run, None))) => {
                    let _ = tx.send(Msg::Command(Command::Begin(run.id.clone())));
                    let _ = notices.send(if claim {
                        Notice::Changed(run.id)
                    } else {
                        Notice::Started(run.id)
                    });
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = notices.send(start_refusal_notice(
                        &database, &app_db, &flow_id, None, error, false, claim,
                    ));
                }
            }
        });
        // An earlier preparation can only have cleared `starting` after it last wrote.
        *self.preparing.borrow_mut() = Some(worker);
        Ok(())
    }

    /// Starts a run using `StartRequest`, supporting ad-hoc (taskless) runs, pinned workflow
    /// versions, and persistent queuing when project or workflow limits are full.
    pub fn start_request(&self, req: StartRequest) -> Result<()> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(Error::Validation("invalid_state"));
        }
        self.preparing_count.fetch_add(1, Ordering::SeqCst);
        let counter = self.preparing_count.clone();
        let (database, app_db) = (self.database.clone(), self.app_db.clone());
        let backend = self.backend.clone();
        let (tx, notices) = (self.tx.clone(), self.notice_tx.clone());
        let closing = self.closing.clone();
        // A workflow with a task picker step takes no taskless run: a trigger on one reports
        // nothing, or it would at every firing.
        let triggered = matches!(
            &req.task,
            RunTaskSource::None { trigger, .. } if trigger.kind != RunTriggerKind::Manual
        );
        let flow_id_for_err = req.flow_id.clone();
        let flow_ver_for_err = req.flow_version;
        let handle = std::thread::spawn(move || {
            struct Dec(Arc<AtomicUsize>);
            impl Drop for Dec {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _dec = Dec(counter);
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
                let admission = prepare_or_enqueue(
                    &store,
                    &app_store,
                    backend.vcs(),
                    &provider_list,
                    &global_skills,
                    &global_instructions,
                    req,
                )?;
                if closing.load(Ordering::SeqCst) {
                    if let Admission::Started(ref run, _) = admission {
                        store.interrupt_run(&run.id)?;
                    }
                    return Ok(None);
                }
                Ok(Some(admission))
            });
            let made =
                std::panic::catch_unwind(work).unwrap_or(Err(Error::Validation("invalid_state")));
            match made {
                Ok(Some(Admission::Started(run, Some(thread_id)))) => {
                    let _ = tx.send(Msg::Command(Command::Begin(run.id.clone())));
                    let _ = notices.send(Notice::ThreadRunStarted {
                        run_id: run.id,
                        thread_id,
                        operator: !triggered,
                    });
                }
                Ok(Some(Admission::Started(run, None))) => {
                    let _ = tx.send(Msg::Command(Command::Begin(run.id.clone())));
                    let _ = notices.send(if triggered {
                        Notice::Changed(run.id)
                    } else {
                        Notice::Started(run.id)
                    });
                }
                Ok(Some(Admission::Queued(_entry))) => {
                    let _ = notices.send(if triggered {
                        Notice::QueueChanged
                    } else {
                        Notice::StartQueued
                    });
                }
                Ok(None) => {}
                Err(error) if triggered && error.code() == "task_required" => {}
                Err(error) => {
                    let _ = notices.send(start_refusal_notice(
                        &database,
                        &app_db,
                        &flow_id_for_err,
                        flow_ver_for_err,
                        error,
                        triggered,
                        false,
                    ));
                }
            }
        });
        let mut reqs = self
            .preparing_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reqs.retain(|h| !h.is_finished());
        reqs.push(handle);
        Ok(())
    }

    /// Starts what a project trigger fired, queued when the project is busy.
    pub fn start_trigger(&self, fired: triggers::FiredTrigger) -> Result<()> {
        self.start_request(StartRequest {
            flow_id: fired.flow_id,
            flow_version: None,
            task: RunTaskSource::None {
                inputs: fired.inputs,
                trigger: fired.meta,
            },
            thread_target: None,
            queue_if_full: true,
            from_queue_id: None,
        })
    }

    /// A start is still preparing its run, so the run is not in the store yet.
    pub fn starting(&self) -> bool {
        self.starting.load(Ordering::SeqCst) || self.preparing_count.load(Ordering::SeqCst) > 0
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
        let reqs = std::mem::take(
            self.preparing_requests
                .get_mut()
                .unwrap_or_else(|e| e.into_inner()),
        );
        for handle in reqs {
            let _ = handle.join();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Builds a `Notice::StartRefused` for any run-start refusal, enriching permission/tool/provider
/// refusals with the exact matching step, agent, and field details.
pub(in crate::run) fn start_refusal_notice_with_stores(
    store: &Store,
    app_store: &Store,
    flow_id: &str,
    flow_version: Option<u32>,
    error: Error,
    background: bool,
    claim: bool,
) -> Notice {
    let code = error.code();
    let reason_matches_error = |reason: &str| match code {
        "node_not_runnable" => matches!(reason, "model_invalid" | "review_report_required"),
        "provider_not_runnable" => reason == "provider_not_runnable",
        c if c.starts_with("tool_") => reason == c,
        "permission_not_enforceable" => {
            !matches!(
                reason,
                "model_invalid" | "review_report_required" | "provider_not_runnable"
            ) && !reason.starts_with("tool_")
        }
        _ => false,
    };
    let wants_permission_detail = code == "permission_not_enforceable"
        || code == "node_not_runnable"
        || code == "provider_not_runnable"
        || code.starts_with("tool_");
    let mut flow_name = None;
    let mut matched_issue = None;
    if let Ok((flow, agents)) = app_store.snapshot(|app| {
        let flow = match flow_version {
            Some(version) => app.flow_at_version(flow_id, version)?,
            None => store.resolve_project_flow(app, flow_id)?,
        };
        Ok((flow, app.agents()?))
    }) {
        flow_name = Some(flow.name.clone());
        if wants_permission_detail && let Ok(policy) = store.tool_policy() {
            // `prepare_or_enqueue` rejects disabled agents before permission checks, so match
            // only enabled agents here to avoid misattributing an unrelated disabled step.
            let enabled_agents: Vec<AgentProfile> =
                agents.into_iter().filter(|a| a.enabled).collect();
            matched_issue =
                agent::check_flow_permissions(&flow.nodes, &enabled_agents, Some(&policy))
                    .into_iter()
                    .find(|issue| reason_matches_error(issue.reason));
        }
    }
    Notice::StartRefused {
        error,
        issue: matched_issue,
        flow_id: flow_id.to_owned(),
        flow_name,
        background,
        claim,
    }
}

fn start_refusal_notice(
    database: &Path,
    app_db: &Path,
    flow_id: &str,
    flow_version: Option<u32>,
    error: Error,
    background: bool,
    claim: bool,
) -> Notice {
    if let (Ok(store), Ok(app_store)) = (Store::open(database), Store::open_app(app_db)) {
        return start_refusal_notice_with_stores(
            &store,
            &app_store,
            flow_id,
            flow_version,
            error,
            background,
            claim,
        );
    }
    Notice::StartRefused {
        error,
        issue: None,
        flow_id: flow_id.to_owned(),
        flow_name: None,
        background,
        claim,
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
