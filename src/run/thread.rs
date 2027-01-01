//! Per-project thread supervisor for interactive multi-turn conversations.
//!
//! Runs on its own worker thread with its own SQLite `Store` connection alongside the
//! workflow `Runner`. Serializes turn admission and thread metadata mutations, enforces
//! profile/policy/mode gates, binds inline one-time approvals to `(session_epoch, turn,
//! request_id)` without replay, tracks active runtime paused during operator approvals,
//! avoids double-counting usage, applies `Warn`/`PauseForApproval`/`Stop` budget actions,
//! closes idle sessions after a timeout, and denies pending approvals before shutdown.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::agent;
use super::file_context;
use super::redact::Redactor;
use super::run_context::{format_active_run, format_run_results};
use super::session::{
    ApprovalReply, EffectDecision, InteractiveSession, MAX_DIFF_CHARS, MAX_MESSAGE_CHARS,
    MAX_NAME_CHARS, MAX_OPERATOR_MESSAGE_CHARS, MAX_REASONING_CHARS, MAX_SUMMARY_CHARS,
    MAX_TOOL_IO_CHARS, SessionEvent, SessionOpen, SessionTurn, StreamRedactor, default_redactor,
    evaluate_effect, sanitize_line, sanitize_multiline,
};
use super::{Author, Backend, Changes, Failure, FileDiff, TreeSpec, Vcs, Waker};
use crate::error::{Error, Result};
use crate::model::*;
use crate::project::Registry;
use crate::providers;
use crate::store::{Store, clean_thread_title};

mod events;
mod finish;
mod git;
mod open;
mod plan;
mod prompt;
mod subagents;
#[cfg(test)]
mod tests;
mod turns;
mod worker;

use finish::*;
pub(crate) use open::direct_chat_profile;
use plan::update_pending_plan_proposals;
use prompt::*;
use subagents::{LiveSubagent, PendingWait, SubagentOpenOutcome};

/// Conversation limits the user sets in App Settings. `ThreadSupervisor::set_limits` applies new
/// values to an open project without a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadLimits {
    /// Most follow-up messages a conversation queues (`queue_full` past it).
    pub max_queued: usize,
    /// Most files one message attaches (`too_many_attachments` past it).
    pub max_attachments: usize,
    /// How long an idle conversation keeps its client session open.
    pub idle_timeout: Duration,
    /// Agents get the project memory tool.
    pub project_memory: bool,
    /// Interactive conversations can invoke delegated subagents.
    pub subagents_enabled: bool,
    /// Maximum concurrent subagents per conversation.
    pub max_concurrent_subagents: usize,
}

impl ThreadLimits {
    pub fn from_registry(registry: &Registry) -> Self {
        Self {
            max_queued: registry.max_queued_messages.max(1) as usize,
            max_attachments: registry.max_attachments.max(1) as usize,
            idle_timeout: Duration::from_secs(u64::from(registry.idle_timeout_minutes.max(1)) * 60),
            project_memory: registry.project_memory,
            subagents_enabled: registry.subagents_enabled,
            max_concurrent_subagents: registry.max_concurrent_subagents.clamp(1, 16) as usize,
        }
    }
}

impl Default for ThreadLimits {
    fn default() -> Self {
        Self::from_registry(&Registry::default())
    }
}

/// Wait briefly for a client to confirm `Stop` before closing the session and reconciling.
const DEFAULT_INTERRUPT_GRACE: Duration = Duration::from_secs(2);
/// Supervisor internal poll cadence for active turn timers, interrupt grace and idle checks.
const TICK_INTERVAL: Duration = Duration::from_millis(100);
/// Tries, and the pause between them, to remove a thread's worktree when it is archived.
const TREE_REMOVE_TRIES: u32 = 4;
const TREE_REMOVE_PAUSE: Duration = Duration::from_millis(250);
/// Bounded conversation history carried into a freshly opened session on an existing thread.
const MAX_HISTORY_TOTAL_CHARS: usize = 12_000;
const MAX_HISTORY_ITEM_CHARS: usize = 2_000;
pub(crate) const MAX_SESSION_INSTRUCTION_CHARS: usize = 4_000;

#[derive(Clone, Debug, PartialEq)]
pub enum ThreadCommand {
    /// Atomically validates, opens the session, creates the thread, and dispatches turn 1.
    /// Avoids creating empty orphan threads when `open_session` fails (e.g. `session_unsupported`).
    StartThread {
        input: ThreadCreate,
        text: String,
        attachments: Vec<String>,
    },
    SendMessage {
        thread_id: String,
        text: String,
        attachments: Vec<String>,
    },
    /// Appends a follow-up message to the thread's FIFO queue (or dispatches immediately when
    /// `auto_send_if_idle` is set and the turn finished cleanly with an empty queue).
    QueueMessage {
        thread_id: String,
        text: String,
        attachments: Vec<String>,
        auto_send_if_idle: bool,
    },
    /// Lists readable workspace files for the composer `@file` picker off the UI thread.
    ListFiles {
        thread_id: Option<String>,
        profile_id: Option<String>,
    },
    UpdateQueuedMessage {
        thread_id: String,
        message_id: String,
        text: String,
    },
    RemoveQueuedMessage {
        thread_id: String,
        message_id: String,
    },
    ClearQueue {
        thread_id: String,
    },
    SendNextQueued {
        thread_id: String,
    },
    Rename {
        thread_id: String,
        title: String,
    },
    UpdateControls {
        thread_id: String,
        /// Target provider id when updating a direct-chat thread (`None` keeps the current one).
        provider_id: Option<String>,
        model_override: Option<String>,
        effort: ReasoningEffort,
    },
    UpdateSkills {
        thread_id: String,
        overrides: ThreadSkillOverrides,
    },
    UpdateInstructions {
        thread_id: String,
        overrides: ThreadSkillOverrides,
    },
    SetPermissionMode {
        thread_id: String,
        mode: PermissionMode,
    },
    SetChatMode {
        thread_id: String,
        mode: ChatMode,
    },
    ApprovePlan {
        thread_id: String,
        proposal_id: String,
        build_profile_id: Option<String>,
        note: Option<String>,
    },
    DismissPlan {
        thread_id: String,
        proposal_id: String,
    },
    Stop {
        thread_id: String,
    },
    /// Stops one active subagent without interrupting the parent conversation.
    StopSubagent {
        thread_id: String,
        subagent_id: String,
    },
    Approve {
        thread_id: String,
        request_id: String,
    },
    Deny {
        thread_id: String,
        request_id: String,
    },
    ExtendBudget {
        thread_id: String,
        dimension: BudgetDimension,
        delta: u64,
    },
    Archive {
        thread_id: String,
    },
    Unarchive {
        thread_id: String,
    },
    /// Permanently removes an idle conversation. `delete_branch` also drops its Worktree branch,
    /// with any unmerged work on it.
    Delete {
        thread_id: String,
        delete_branch: bool,
    },
    RefreshChanges {
        thread_id: String,
    },
    LoadDiff {
        thread_id: String,
        path: String,
    },
    Commit {
        thread_id: String,
        message: String,
    },
    Merge {
        thread_id: String,
    },
    Discard {
        thread_id: String,
    },
    RequestGit {
        thread_id: String,
        action: GitJobAction,
    },
    // Dispatched directly in thread Git tests; the UI uses single-click RequestGit jobs.
    #[cfg_attr(not(test), allow(dead_code))]
    ApproveGit {
        thread_id: String,
        request_id: String,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    DenyGit {
        thread_id: String,
        request_id: String,
    },
    Shutdown,
}

#[derive(Debug)]
pub enum ThreadNotice {
    /// A brand-new thread was created and its first turn admitted.
    Created(String),
    /// Thread state or transcript items changed. Re-read from `Store`.
    Changed(String),
    /// Thread was archived by the supervisor.
    Archived(String),
    /// Thread and its transcript were deleted by the supervisor.
    Deleted(String),
    Changes {
        thread_id: String,
        changes: Changes,
    },
    Diff {
        thread_id: String,
        diff: FileDiff,
    },
    /// Workspace file listing for the composer `@file` picker.
    Files {
        thread_id: Option<String>,
        files: Vec<String>,
        truncated: bool,
    },
    /// SAIO configuration (app DB, project settings, or user preferences) may have been
    /// modified by a `/config` session; the shell reloads caches and preferences.
    SaioConfigChanged,
    Failed {
        thread_id: Option<String>,
        error: Error,
        /// Original operator message to restore in the UI if admission failed before sending.
        restore_text: Option<String>,
        /// Original attached file paths to restore in the UI if admission failed before sending.
        restore_attachments: Vec<String>,
    },
}

enum Msg {
    Command(ThreadCommand),
    GitFinished {
        thread_id: String,
        result: std::result::Result<(), Failure>,
    },
    Event {
        thread_id: String,
        epoch: u64,
        event: SessionEvent,
    },
    SubagentOpened {
        subagent_id: String,
        epoch: u64,
        result: std::result::Result<SubagentOpenOutcome, Failure>,
    },
    SubagentEvent {
        subagent_id: String,
        epoch: u64,
        event: SessionEvent,
    },
}

/// The worktree of a thread: `.saio/worktrees/<thread>/<thread>`, on branch
/// `saio/<thread>/<thread>`. The name is the thread's, so Git's own folder for it never gets a
/// numeric suffix and the checkpoint (the `.git` file) stays valid when the tree is rebuilt.
fn tree_spec(thread_id: &str, base: &str) -> TreeSpec {
    TreeSpec {
        run_id: thread_id.to_owned(),
        name: thread_id.to_owned(),
        branch: Some(format!("saio/{thread_id}/{thread_id}")),
        start: None,
        base: base.to_owned(),
        merge: Vec::new(),
    }
}

fn tree_dir(root: &Path, thread_id: &str) -> PathBuf {
    root.join(crate::project::DIR)
        .join("worktrees")
        .join(thread_id)
        .join(thread_id)
}

/// Whether a command takes a turn or touches a thread's worktree, so the window asks before closing.
fn admits(command: &ThreadCommand) -> bool {
    matches!(
        command,
        ThreadCommand::StartThread { .. }
            | ThreadCommand::SendMessage { .. }
            | ThreadCommand::ApprovePlan { .. }
            | ThreadCommand::QueueMessage {
                auto_send_if_idle: true,
                ..
            }
            | ThreadCommand::SendNextQueued { .. }
            | ThreadCommand::Archive { .. }
            | ThreadCommand::Delete { .. }
            | ThreadCommand::Commit { .. }
            | ThreadCommand::Merge { .. }
            | ThreadCommand::Discard { .. }
            | ThreadCommand::RequestGit { .. }
            | ThreadCommand::ApproveGit { .. }
    )
}

/// Tracks one active interactive session owned by the supervisor.
struct LiveSession {
    epoch: u64,
    session: Box<dyn InteractiveSession>,
    /// Where the client works: the thread's worktree, or the project folder for a Local thread.
    workdir: PathBuf,
    profile: AgentProfile,
    policy: ToolPolicy,
    permission_mode: PermissionMode,
    pub(super) chat_mode: ChatMode,
    model_override: Option<String>,
    effort: ReasoningEffort,
    /// Clamped effort actually sent to the live client session and its turns.
    session_effort: ReasoningEffort,
    /// Deterministic fingerprint of resolved global skills when this session process opened.
    skills_fingerprint: String,
    instructions_fingerprint: String,
    /// Whether the session process was opened with the project memory tool.
    memory: bool,
    /// The app config directory passed to the `saio_config` MCP server, if active.
    pub(super) config_mcp: Option<PathBuf>,
    /// Whether the session was opened with subagents enabled.
    pub(super) subagents_enabled: bool,
    /// Per-session authentication token for `saio_subagents` IPC.
    pub(super) subagent_token: Option<String>,
    /// Symlink-checked IPC directory for `saio_subagents`.
    pub(super) subagent_ipc: Option<PathBuf>,
    /// The local server address the session process was opened with.
    endpoint: Option<String>,
    /// Active turn number if a turn is currently in progress.
    active_turn: Option<u32>,
    /// Active runtime accumulator (paused while awaiting operator approval).
    active_segment_started: Option<Instant>,
    turn_active_elapsed: Duration,
    /// Whole seconds already charged into `thread.usage.runtime_seconds` for the active turn.
    turn_charged_secs: u64,
    /// Tokens & cost already added to `thread.usage` during this turn via `UsageUpdated`.
    turn_usage_recorded: ThreadUsage,
    /// When the thread last became idle (for `idle_timeout` shutdown).
    idle_since: Option<Instant>,
    /// Set when the operator pressed Stop and we await confirmation before force-closing.
    interrupt_requested: Option<Instant>,
    /// Current streaming `AgentMessage` item ID + stateful PEM/boundary redactor.
    streaming_message_id: Option<String>,
    message_redactor: StreamRedactor,
    /// Current streaming `Reasoning` item ID + stateful PEM/boundary redactor.
    streaming_reasoning_id: Option<String>,
    reasoning_redactor: StreamRedactor,
    /// Active `ToolCall` item IDs indexed by client `call_id`.
    tool_items: HashMap<String, String>,
    /// Pending inline approvals bound strictly to `(epoch, turn, request_id)`.
    pending_approvals: HashMap<String, PendingApproval>,
    /// Every `request_id` already seen in the current turn (prevents replay after resolution).
    seen_request_ids: HashSet<String>,
}

impl LiveSession {
    fn start_turn_state(&mut self, turn: u32, mode: PermissionMode) {
        self.permission_mode = mode;
        self.active_turn = Some(turn);
        self.active_segment_started = Some(Instant::now());
        self.turn_active_elapsed = Duration::ZERO;
        self.turn_charged_secs = 0;
        self.turn_usage_recorded = ThreadUsage::default();
        self.idle_since = None;
        self.interrupt_requested = None;
        self.streaming_message_id = None;
        self.message_redactor = StreamRedactor::default();
        self.streaming_reasoning_id = None;
        self.reasoning_redactor = StreamRedactor::default();
        self.tool_items.clear();
        self.pending_approvals.clear();
        self.seen_request_ids.clear();
    }

    fn pause_active_timer(&mut self) {
        if let Some(started) = self.active_segment_started.take() {
            self.turn_active_elapsed += started.elapsed();
        }
    }

    fn resume_active_timer(&mut self) {
        if self.active_turn.is_some()
            && self.pending_approvals.is_empty()
            && self.active_segment_started.is_none()
        {
            self.active_segment_started = Some(Instant::now());
        }
    }

    fn total_active_secs(&self) -> u64 {
        let extra = self
            .active_segment_started
            .map_or(Duration::ZERO, |s| s.elapsed());
        (self.turn_active_elapsed + extra).as_secs()
    }

    fn take_uncharged_secs(&mut self) -> (u64, u64) {
        self.pause_active_timer();
        let total = self.turn_active_elapsed.as_secs();
        let remainder = total.saturating_sub(self.turn_charged_secs);
        self.turn_charged_secs = total;
        (total, remainder)
    }

    /// Denies all live pending approvals in the client session before closing it.
    fn deny_pending_and_shutdown(&mut self, reason: &'static str) {
        for (request_id, pending) in &self.pending_approvals {
            let _ = self.session.respond_approval(ApprovalReply {
                request_id: request_id.clone(),
                turn: pending.turn,
                approved: false,
                reason: Some(reason),
            });
        }
        self.session.shutdown();
    }
}

struct PendingApproval {
    turn: u32,
    item_id: String,
}

/// Handle held by each open project (`ProjectEntry`) alongside `Runner`.
pub struct ThreadSupervisor {
    tx: Sender<Msg>,
    notices: Receiver<ThreadNotice>,
    waker: Arc<Mutex<Option<Waker>>>,
    thread: Option<JoinHandle<()>>,
    admitting: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    closing: Arc<AtomicBool>,
    /// Thread IDs where `Stop` was sent on the UI thread, visible immediately to `finish_turn`
    /// even if a `TurnCompleted` event was already buffered ahead of `ThreadCommand::Stop`.
    stop_requested: Arc<Mutex<HashSet<String>>>,
    limits: Arc<Mutex<ThreadLimits>>,
}

impl ThreadSupervisor {
    pub fn spawn(
        database: &Path,
        app_db: &Path,
        root: &Path,
        backend: Arc<dyn Backend>,
    ) -> Result<Self> {
        Self::spawn_with_timeouts(
            database,
            app_db,
            root,
            backend,
            ThreadLimits::default().idle_timeout,
            DEFAULT_INTERRUPT_GRACE,
        )
    }

    pub fn spawn_with_timeouts(
        database: &Path,
        app_db: &Path,
        root: &Path,
        backend: Arc<dyn Backend>,
        idle_timeout: Duration,
        interrupt_grace: Duration,
    ) -> Result<Self> {
        let store = Store::open(database)?;
        // Without the app database no provider can be checked, so a start is refused while stop,
        // archive and the Git actions keep working.
        let app_store = Store::open_app(app_db).ok();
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
        let admitting = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let closing = Arc::new(AtomicBool::new(false));
        let stop_requested: Arc<Mutex<HashSet<String>>> = Arc::default();
        let limits = Arc::new(Mutex::new(ThreadLimits {
            idle_timeout,
            ..ThreadLimits::default()
        }));
        let worker = Worker {
            store,
            app_store,
            app_db: Some(app_db.to_path_buf()),
            root: root.to_path_buf(),
            backend,
            tx: tx.clone(),
            notices: notice_tx,
            redactor: default_redactor(),
            sessions: HashMap::new(),
            subagents: HashMap::new(),
            pending_waits: HashMap::new(),
            pending_wakeups: HashMap::new(),
            git_jobs: HashMap::new(),
            paused_queues: HashSet::new(),
            stop_requested: stop_requested.clone(),
            stop_consumed_by_finish: HashSet::new(),
            next_epoch: 1,
            limits: limits.clone(),
            interrupt_grace,
            admitting: admitting.clone(),
            active: active.clone(),
        };
        let stop = closing.clone();
        let handle = std::thread::spawn(move || worker.run_loop(rx, stop));
        Ok(Self {
            tx,
            notices,
            waker,
            thread: Some(handle),
            admitting,
            active,
            closing,
            stop_requested,
            limits,
        })
    }

    /// Applies new conversation limits. Running conversations use them from their next check.
    pub fn set_limits(&self, limits: ThreadLimits) {
        *self.limits.lock().unwrap_or_else(|e| e.into_inner()) = limits;
    }

    pub fn on_notice(&self, wake: Waker) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    pub fn send(&self, command: ThreadCommand) {
        if let ThreadCommand::Stop { ref thread_id } = command {
            self.stop_requested
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(thread_id.clone());
        }
        if admits(&command) {
            self.admitting.fetch_add(1, Ordering::SeqCst);
        }
        if self.tx.send(Msg::Command(command)).is_err() {
            self.admitting.store(0, Ordering::SeqCst);
        }
    }

    pub fn notices(&self) -> impl Iterator<Item = ThreadNotice> + '_ {
        self.notices.try_iter()
    }

    /// True if a turn admission is queued or any thread has an active turn in memory.
    pub fn busy(&self) -> bool {
        self.admitting.load(Ordering::SeqCst) > 0 || self.active.load(Ordering::SeqCst) > 0
    }

    pub fn request_shutdown(&self) {
        if !self.closing.swap(true, Ordering::SeqCst) {
            let _ = self.tx.send(Msg::Command(ThreadCommand::Shutdown));
        }
    }
}

impl Drop for ThreadSupervisor {
    fn drop(&mut self) {
        self.request_shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct Worker {
    store: Store,
    /// The app-wide database. Only its provider settings are read. `None` when it cannot open.
    app_store: Option<Store>,
    /// Path to the app-wide database, used to locate `<config_dir>` for `/config` and `/help`.
    app_db: Option<PathBuf>,
    root: PathBuf,
    backend: Arc<dyn Backend>,
    tx: Sender<Msg>,
    notices: Sender<ThreadNotice>,
    redactor: Redactor,
    sessions: HashMap<String, LiveSession>,
    subagents: HashMap<String, LiveSubagent>,
    pending_waits: HashMap<String, PendingWait>,
    pending_wakeups: HashMap<String, Vec<String>>,
    git_jobs: HashMap<String, (String, JoinHandle<std::result::Result<(), Failure>>)>,
    /// Threads whose queue must stay paused (after a turn failure or a Stop that raced with
    /// `TurnCompleted`), even when `thread.status` is `Idle`.
    paused_queues: HashSet<String>,
    /// Shared with `ThreadSupervisor::send` so `Stop` pauses auto-dispatch even if a
    /// `TurnCompleted` event is already queued ahead of `ThreadCommand::Stop`.
    stop_requested: Arc<Mutex<HashSet<String>>>,
    /// Records that `finish_turn` already honored a racing `Stop` so the trailing
    /// `ThreadCommand::Stop` returns `Ok(())` cleanly instead of `invalid_state`.
    stop_consumed_by_finish: HashSet<String>,
    next_epoch: u64,
    /// Shared with `ThreadSupervisor::set_limits`.
    limits: Arc<Mutex<ThreadLimits>>,
    interrupt_grace: Duration,
    admitting: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
}

impl Worker {
    fn limits(&self) -> ThreadLimits {
        *self.limits.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn config_dir(&self) -> Option<PathBuf> {
        self.app_db
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(crate::project::config_dir)
    }
}
