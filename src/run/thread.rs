//! Per-project thread supervisor for interactive multi-turn conversations.
//!
//! Runs on its own worker thread with its own SQLite `Store` connection alongside the
//! workflow `Runner`. Serializes turn admission, enforces profile/policy/mode gates,
//! binds inline one-time approvals to `(session_epoch, turn, request_id)`, tracks per-thread
//! budget and active runtime, closes idle sessions after a timeout, and reconciles active
//! turns cleanly on shutdown before `.saio/lock` is released.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::agent;
use super::redact::Redactor;
use super::session::{
    ApprovalReply, EffectDecision, InteractiveSession, MAX_DIFF_CHARS, MAX_MESSAGE_CHARS,
    MAX_NAME_CHARS, MAX_OPERATOR_MESSAGE_CHARS, MAX_REASONING_CHARS, MAX_SUMMARY_CHARS,
    MAX_TOOL_IO_CHARS, SessionEvent, SessionOpen, SessionTurn, append_stream_delta,
    default_redactor, evaluate_effect, sanitize_line, sanitize_multiline,
};
use super::{Backend, Failure, Waker};
use crate::error::{Error, Result};
use crate::model::*;
use crate::providers;
use crate::store::{Store, clean_thread_title};

/// Close idle interactive sessions after 10 minutes of inactivity (ADR-0015).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Wait briefly for a client to confirm `Stop` before closing the session and reconciling.
const DEFAULT_INTERRUPT_GRACE: Duration = Duration::from_secs(2);
/// Supervisor internal poll cadence for active turn timers, interrupt grace and idle checks.
const TICK_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadCommand {
    SendMessage {
        thread_id: String,
        text: String,
    },
    Stop {
        thread_id: String,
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
    Shutdown,
}

#[derive(Debug)]
pub enum ThreadNotice {
    /// Thread state or transcript items changed. Re-read from `Store`.
    Changed(String),
    Failed {
        thread_id: Option<String>,
        error: Error,
    },
}

enum Msg {
    Command(ThreadCommand),
    Event {
        thread_id: String,
        epoch: u64,
        event: SessionEvent,
    },
}

/// Tracks one active interactive session owned by the supervisor.
struct LiveSession {
    epoch: u64,
    session: Box<dyn InteractiveSession>,
    profile: AgentProfile,
    policy: ToolPolicy,
    permission_mode: PermissionMode,
    model_override: Option<String>,
    /// Active turn number if a turn is currently in progress.
    active_turn: Option<u32>,
    /// When the current turn started, for active-runtime accounting.
    turn_started: Option<Instant>,
    /// Whole seconds already charged from the current turn.
    turn_charged_secs: u64,
    /// When the thread last became idle (for `idle_timeout` shutdown).
    idle_since: Option<Instant>,
    /// Set when the operator pressed Stop and we await confirmation before force-closing.
    interrupt_requested: Option<Instant>,
    /// Current streaming `AgentMessage` item ID for the active turn.
    streaming_message_id: Option<String>,
    /// Current streaming `Reasoning` item ID for the active turn.
    streaming_reasoning_id: Option<String>,
    /// Active `ToolCall` item IDs indexed by client `call_id`.
    tool_items: HashMap<String, String>,
    /// Pending inline approvals bound strictly to `(epoch, turn, request_id)`.
    pending_approvals: HashMap<String, PendingApproval>,
}

struct PendingApproval {
    turn: u32,
    item_id: String,
    #[allow(dead_code)]
    action: ThreadApprovalAction,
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
}

impl ThreadSupervisor {
    pub fn spawn(database: &Path, root: &Path, backend: Arc<dyn Backend>) -> Result<Self> {
        Self::spawn_with_timeouts(
            database,
            root,
            backend,
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_INTERRUPT_GRACE,
        )
    }

    pub fn spawn_with_timeouts(
        database: &Path,
        root: &Path,
        backend: Arc<dyn Backend>,
        idle_timeout: Duration,
        interrupt_grace: Duration,
    ) -> Result<Self> {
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
        let admitting = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let closing = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            store,
            root: root.to_path_buf(),
            backend,
            tx: tx.clone(),
            notices: notice_tx,
            redactor: default_redactor(),
            sessions: HashMap::new(),
            next_epoch: 1,
            idle_timeout,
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
        })
    }

    pub fn on_notice(&self, wake: Waker) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    pub fn send(&self, command: ThreadCommand) {
        if matches!(command, ThreadCommand::SendMessage { .. }) {
            self.admitting.fetch_add(1, Ordering::SeqCst);
        }
        if self.tx.send(Msg::Command(command)).is_err() {
            // Worker already stopped; ensure admitting does not leak.
            self.admitting.store(0, Ordering::SeqCst);
        }
    }

    pub fn notices(&self) -> impl Iterator<Item = ThreadNotice> + '_ {
        self.notices.try_iter()
    }

    /// True if a `SendMessage` command is queued or any thread has an active turn in memory.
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
    root: PathBuf,
    backend: Arc<dyn Backend>,
    tx: Sender<Msg>,
    notices: Sender<ThreadNotice>,
    redactor: Redactor,
    sessions: HashMap<String, LiveSession>,
    next_epoch: u64,
    idle_timeout: Duration,
    interrupt_grace: Duration,
    admitting: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
}

impl Worker {
    fn run_loop(mut self, rx: Receiver<Msg>, closing: Arc<AtomicBool>) {
        loop {
            match rx.recv_timeout(TICK_INTERVAL) {
                Ok(Msg::Command(ThreadCommand::Shutdown)) => {
                    self.shutdown_all();
                    break;
                }
                Ok(Msg::Command(cmd)) => {
                    let was_send = matches!(cmd, ThreadCommand::SendMessage { .. });
                    if closing.load(Ordering::SeqCst) {
                        if was_send {
                            self.dec_admitting();
                        }
                        self.shutdown_all();
                        break;
                    }
                    self.handle_command(cmd);
                    if was_send {
                        self.dec_admitting();
                    }
                    self.sync_active_count();
                }
                Ok(Msg::Event {
                    thread_id,
                    epoch,
                    event,
                }) => {
                    self.handle_event(&thread_id, epoch, event);
                    self.sync_active_count();
                }
                Err(RecvTimeoutError::Timeout) => {
                    if closing.load(Ordering::SeqCst) {
                        self.shutdown_all();
                        break;
                    }
                    self.tick();
                    self.sync_active_count();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.shutdown_all();
                    break;
                }
            }
        }
        self.admitting.store(0, Ordering::SeqCst);
        self.active.store(0, Ordering::SeqCst);
    }

    fn dec_admitting(&self) {
        let _ = self
            .admitting
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                Some(v.saturating_sub(1))
            });
    }

    fn sync_active_count(&self) {
        let count = self
            .sessions
            .values()
            .filter(|s| s.active_turn.is_some())
            .count();
        self.active.store(count, Ordering::SeqCst);
    }

    fn emit_changed(&self, thread_id: &str) {
        let _ = self
            .notices
            .send(ThreadNotice::Changed(thread_id.to_owned()));
    }

    fn emit_failed(&self, thread_id: Option<&str>, error: Error) {
        let _ = self.notices.send(ThreadNotice::Failed {
            thread_id: thread_id.map(str::to_owned),
            error,
        });
    }

    fn handle_command(&mut self, cmd: ThreadCommand) {
        match cmd {
            ThreadCommand::SendMessage { thread_id, text } => {
                if let Err(err) = self.send_message(&thread_id, &text) {
                    self.emit_failed(Some(&thread_id), err);
                }
            }
            ThreadCommand::Stop { thread_id } => {
                if let Err(err) = self.stop_turn(&thread_id) {
                    self.emit_failed(Some(&thread_id), err);
                }
            }
            ThreadCommand::Approve {
                thread_id,
                request_id,
            } => {
                if let Err(err) = self.resolve_approval(&thread_id, &request_id, true) {
                    self.emit_failed(Some(&thread_id), err);
                }
            }
            ThreadCommand::Deny {
                thread_id,
                request_id,
            } => {
                if let Err(err) = self.resolve_approval(&thread_id, &request_id, false) {
                    self.emit_failed(Some(&thread_id), err);
                }
            }
            ThreadCommand::ExtendBudget {
                thread_id,
                dimension,
                delta,
            } => match self
                .store
                .extend_thread_budget(&thread_id, dimension, delta)
            {
                Ok(_) => self.emit_changed(&thread_id),
                Err(err) => self.emit_failed(Some(&thread_id), err),
            },
            ThreadCommand::Archive { thread_id } => {
                if let Err(err) = self.archive_thread(&thread_id) {
                    self.emit_failed(Some(&thread_id), err);
                }
            }
            ThreadCommand::Shutdown => self.shutdown_all(),
        }
    }

    fn send_message(&mut self, thread_id: &str, raw_text: &str) -> Result<()> {
        let cleaned =
            sanitize_multiline(&self.redactor, raw_text.trim(), MAX_OPERATOR_MESSAGE_CHARS);
        if cleaned.trim().is_empty() {
            return Err(Error::Validation("empty_message"));
        }

        let mut thread = self.store.thread(thread_id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active()
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        if thread.location == ExecutionLocation::Local
            && self.store.has_active_local_thread(Some(thread_id))?
        {
            return Err(Error::Validation("local_turn_active"));
        }
        if let Some(dim) = thread.budget.hard_exceeded(&thread.usage) {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
            thread.updated_at = self.store.now()?;
            self.store.save_thread(&thread)?;
            self.emit_changed(thread_id);
            return Err(Error::Validation("thread_budget_exceeded"));
        }

        let profile = self.store.agent(&thread.profile_id)?;
        if !profile.enabled {
            return Err(Error::Validation("agent_disabled"));
        }
        let provider = self
            .store
            .find::<Provider>(crate::store::PROVIDER, &profile.model_policy.provider)?
            .filter(|p| p.kind == ProviderKind::NativeClient && providers::command(&p.id).is_some())
            .ok_or(Error::Validation("provider_not_runnable"))?;
        if !provider.enabled {
            return Err(Error::Validation("provider_disabled"));
        }
        if provider.status != ProviderStatus::Available {
            return Err(Error::Validation("provider_not_checked"));
        }
        if let Some(ref model) = thread.model_override
            && !agent::safe_model(model)
        {
            return Err(Error::Validation("model_required"));
        }
        let policy = self.store.tool_policy()?;

        // Check if an existing live session can be reused (must match profile/model/policy/mode).
        let needs_new_session = match self.sessions.get(thread_id) {
            Some(live) => {
                live.profile != profile
                    || live.policy != policy
                    || live.model_override != thread.model_override
            }
            None => true,
        };
        if needs_new_session {
            if let Some(mut old) = self.sessions.remove(thread_id) {
                old.session.shutdown();
            }
            let epoch = self.next_epoch;
            self.next_epoch += 1;
            let (ev_tx, ev_rx) = mpsc::channel();
            let config = SessionOpen {
                thread_id: thread_id.to_owned(),
                profile: profile.clone(),
                model_override: thread.model_override.clone(),
                policy: policy.clone(),
                permission_mode: thread.permission_mode,
                location: thread.location,
                workdir: self.root.clone(),
                idle_timeout: self.idle_timeout,
            };
            let session = self
                .backend
                .open_session(config, ev_tx)
                .map_err(Error::Validation)?;
            // Bridge session events into the supervisor loop tagged with `(thread_id, epoch)`.
            let bridge_tx = self.tx.clone();
            let bridge_thread = thread_id.to_owned();
            std::thread::spawn(move || {
                for event in ev_rx {
                    if bridge_tx
                        .send(Msg::Event {
                            thread_id: bridge_thread.clone(),
                            epoch,
                            event,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.sessions.insert(
                thread_id.to_owned(),
                LiveSession {
                    epoch,
                    session,
                    profile: profile.clone(),
                    policy: policy.clone(),
                    permission_mode: thread.permission_mode,
                    model_override: thread.model_override.clone(),
                    active_turn: None,
                    turn_started: None,
                    turn_charged_secs: 0,
                    idle_since: None,
                    interrupt_requested: None,
                    streaming_message_id: None,
                    streaming_reasoning_id: None,
                    tool_items: HashMap::new(),
                    pending_approvals: HashMap::new(),
                },
            );
        }

        // Persist operator message and admit the turn atomically before calling `send_turn`.
        let next_turn = thread.active_turn.saturating_add(1);
        let now = self.store.now()?;
        if thread.title_is_default || thread.title.trim().is_empty() {
            let derived = derive_title_from_message(&cleaned);
            if !derived.is_empty() {
                thread.title = derived;
                thread.title_is_default = false;
            }
        }
        thread.active_turn = next_turn;
        thread.usage.turns = thread.usage.turns.saturating_add(1);
        thread.status = ThreadStatus::Running;
        thread.updated_at = now.clone();
        thread.last_turn_at = Some(now.clone());

        let seq = self.store.next_thread_seq(thread_id)?;
        let item = ThreadItem {
            id: self.store.new_id("ti")?,
            thread_id: thread_id.to_owned(),
            turn: next_turn,
            seq,
            created_at: now,
            kind: ThreadItemKind::OperatorMessage {
                text: cleaned.clone(),
            },
        };
        self.store.atomic(|store| {
            store.save_thread(&thread)?;
            store.save_thread_item(&item)?;
            Ok(())
        })?;

        let send_res = {
            let live = self
                .sessions
                .get_mut(thread_id)
                .ok_or(Error::Validation("invalid_state"))?;
            live.permission_mode = thread.permission_mode;
            live.active_turn = Some(next_turn);
            live.turn_started = Some(Instant::now());
            live.turn_charged_secs = 0;
            live.idle_since = None;
            live.interrupt_requested = None;
            live.streaming_message_id = None;
            live.streaming_reasoning_id = None;
            live.tool_items.clear();
            live.pending_approvals.clear();
            live.session.send_turn(SessionTurn {
                turn: next_turn,
                text: cleaned,
                permission_mode: thread.permission_mode,
                model_override: thread.model_override.clone(),
            })
        };

        if let Err(code) = send_res {
            self.fail_active_turn(thread_id, code, None, None);
            return Err(Error::Validation(code));
        }

        self.emit_changed(thread_id);
        Ok(())
    }

    fn stop_turn(&mut self, thread_id: &str) -> Result<()> {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            // Reconcile DB if stuck active without a live session.
            let thread = self.store.thread(thread_id)?;
            if thread.status.is_active() {
                self.reconcile_interrupted(thread_id, None);
                return Ok(());
            }
            return Err(Error::Validation("invalid_state"));
        };
        if live.active_turn.is_none() {
            return Err(Error::Validation("invalid_state"));
        }
        let interrupt_result = live.session.interrupt();
        if interrupt_result.is_ok() {
            live.interrupt_requested = Some(Instant::now());
            Ok(())
        } else {
            // Client cannot confirm interruption: close session and reconcile turn (ADR-0015).
            if let Some(mut removed) = self.sessions.remove(thread_id) {
                removed.session.shutdown();
            }
            self.reconcile_interrupted(thread_id, None);
            Ok(())
        }
    }

    fn resolve_approval(
        &mut self,
        thread_id: &str,
        request_id: &str,
        approved: bool,
    ) -> Result<()> {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(active_turn) = live.active_turn else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(pending) = live.pending_approvals.remove(request_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        if pending.turn != active_turn {
            return Err(Error::Validation("approval_stale"));
        }

        let now = self.store.now()?;
        let mut item: ThreadItem = self
            .store
            .get(crate::store::THREAD_ITEM, &pending.item_id)?;
        if let ThreadItemKind::Approval {
            status, decided_at, ..
        } = &mut item.kind
        {
            if *status != ThreadApprovalStatus::Pending {
                return Err(Error::Validation("approval_decided"));
            }
            *status = if approved {
                ThreadApprovalStatus::Approved
            } else {
                ThreadApprovalStatus::Denied
            };
            *decided_at = Some(now.clone());
        } else {
            return Err(Error::Validation("invalid_state"));
        }

        let mut thread = self.store.thread(thread_id)?;
        let still_waiting = !live.pending_approvals.is_empty();
        if !still_waiting && thread.status == ThreadStatus::AwaitingApproval {
            thread.status = ThreadStatus::Running;
        }
        thread.updated_at = now;
        self.store.atomic(|store| {
            store.save_thread_item(&item)?;
            store.save_thread(&thread)?;
            Ok(())
        })?;

        let reply = ApprovalReply {
            request_id: request_id.to_owned(),
            turn: pending.turn,
            approved,
            reason: (!approved).then_some("operator_denied"),
        };
        if let Err(code) = live.session.respond_approval(reply) {
            if let Some(mut dead) = self.sessions.remove(thread_id) {
                dead.session.shutdown();
            }
            self.fail_active_turn(thread_id, code, None, None);
            return Err(Error::Validation(code));
        }

        self.emit_changed(thread_id);
        Ok(())
    }

    fn archive_thread(&mut self, thread_id: &str) -> Result<()> {
        if self
            .sessions
            .get(thread_id)
            .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        self.store.archive_thread(thread_id)?;
        if let Some(mut live) = self.sessions.remove(thread_id) {
            live.session.shutdown();
        }
        self.emit_changed(thread_id);
        Ok(())
    }

    fn handle_event(&mut self, thread_id: &str, epoch: u64, event: SessionEvent) {
        let Some(live_epoch) = self.sessions.get(thread_id).map(|s| s.epoch) else {
            return;
        };
        if live_epoch != epoch {
            // Late event from a replaced or closed session: ignore safely.
            return;
        }
        match event {
            SessionEvent::Started { session_ref } => {
                if let Ok(mut thread) = self.store.thread(thread_id) {
                    thread.session = session_ref;
                    if let Ok(now) = self.store.now() {
                        thread.updated_at = now;
                    }
                    let _ = self.store.save_thread(&thread);
                    self.emit_changed(thread_id);
                }
            }
            SessionEvent::TextDelta { turn, text } => {
                self.append_streaming_item(thread_id, turn, &text, false);
            }
            SessionEvent::ReasoningDelta { turn, text } => {
                self.append_streaming_item(thread_id, turn, &text, true);
            }
            SessionEvent::ToolStarted {
                turn,
                call_id,
                name,
                summary,
                input,
            } => {
                self.handle_tool_started(thread_id, turn, &call_id, &name, &summary, &input);
            }
            SessionEvent::ToolUpdated {
                turn,
                call_id,
                output,
                state,
            } => {
                self.handle_tool_updated(thread_id, turn, &call_id, output.as_deref(), state);
            }
            SessionEvent::FileChanged {
                turn,
                path,
                kind,
                diff,
            } => {
                self.handle_file_changed(thread_id, turn, &path, kind, diff.as_deref());
            }
            SessionEvent::ApprovalRequested {
                turn,
                request_id,
                action,
                description,
            } => {
                self.handle_approval_requested(thread_id, turn, request_id, action, &description);
            }
            SessionEvent::UsageUpdated { turn, usage } => {
                self.handle_usage_updated(thread_id, turn, usage);
            }
            SessionEvent::TurnCompleted { turn, usage } => {
                self.finish_turn(thread_id, turn, usage, false);
            }
            SessionEvent::TurnInterrupted { turn, usage } => {
                self.finish_turn(thread_id, turn, usage, true);
            }
            SessionEvent::TurnFailed {
                turn,
                code,
                detail,
                usage,
            } => {
                if self
                    .sessions
                    .get(thread_id)
                    .is_some_and(|s| s.active_turn == Some(turn))
                {
                    self.fail_active_turn(thread_id, code, detail.as_deref(), usage);
                }
            }
            SessionEvent::SessionClosed { reason } => {
                let was_active = self
                    .sessions
                    .remove(thread_id)
                    .is_some_and(|s| s.active_turn.is_some());
                if was_active {
                    if let Some(code) = reason {
                        self.fail_active_turn(thread_id, code, None, None);
                    } else {
                        self.reconcile_interrupted(thread_id, None);
                    }
                }
            }
        }
    }

    fn append_streaming_item(&mut self, thread_id: &str, turn: u32, delta: &str, reasoning: bool) {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let existing_id = if reasoning {
            live.streaming_reasoning_id.clone()
        } else {
            live.streaming_message_id.clone()
        };
        if let Some(item_id) = existing_id
            && let Ok(mut item) = self
                .store
                .get::<ThreadItem>(crate::store::THREAD_ITEM, &item_id)
        {
            match &mut item.kind {
                ThreadItemKind::AgentMessage { text, streaming } if !reasoning => {
                    append_stream_delta(&self.redactor, text, delta, MAX_MESSAGE_CHARS);
                    *streaming = true;
                }
                ThreadItemKind::Reasoning { summary, streaming } if reasoning => {
                    append_stream_delta(&self.redactor, summary, delta, MAX_REASONING_CHARS);
                    *streaming = true;
                }
                _ => {}
            }
            let _ = self.store.save_thread_item(&item);
            self.emit_changed(thread_id);
            return;
        }

        let cap = if reasoning {
            MAX_REASONING_CHARS
        } else {
            MAX_MESSAGE_CHARS
        };
        let sanitized = sanitize_multiline(&self.redactor, delta, cap);
        if sanitized.is_empty() {
            return;
        }
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let kind = if reasoning {
            ThreadItemKind::Reasoning {
                summary: sanitized,
                streaming: true,
            }
        } else {
            ThreadItemKind::AgentMessage {
                text: sanitized,
                streaming: true,
            }
        };
        let item = ThreadItem {
            id: id.clone(),
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind,
        };
        if self.store.save_thread_item(&item).is_ok() {
            if let Some(live) = self.sessions.get_mut(thread_id) {
                if reasoning {
                    live.streaming_reasoning_id = Some(id);
                } else {
                    live.streaming_message_id = Some(id);
                }
            }
            self.emit_changed(thread_id);
        }
    }

    fn handle_tool_started(
        &mut self,
        thread_id: &str,
        turn: u32,
        call_id: &str,
        name: &str,
        summary: &str,
        input: &str,
    ) {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        // Close any open streaming text block before inserting a tool call so chronological order holds.
        let prev_msg = live.streaming_message_id.take();
        let prev_reason = live.streaming_reasoning_id.take();
        self.close_streaming_item(prev_msg.as_deref());
        self.close_streaming_item(prev_reason.as_deref());

        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id: id.clone(),
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind: ThreadItemKind::ToolCall {
                call_id: sanitize_line(&self.redactor, call_id, MAX_NAME_CHARS),
                name: sanitize_line(&self.redactor, name, MAX_NAME_CHARS),
                summary: sanitize_line(&self.redactor, summary, MAX_SUMMARY_CHARS),
                input: sanitize_multiline(&self.redactor, input, MAX_TOOL_IO_CHARS),
                output: None,
                state: ToolItemState::Running,
            },
        };
        if self.store.save_thread_item(&item).is_ok() {
            if let Some(live) = self.sessions.get_mut(thread_id) {
                live.tool_items.insert(call_id.to_owned(), id);
            }
            self.emit_changed(thread_id);
        }
    }

    fn handle_tool_updated(
        &mut self,
        thread_id: &str,
        turn: u32,
        call_id: &str,
        output: Option<&str>,
        state: ToolItemState,
    ) {
        let item_id = {
            let Some(live) = self.sessions.get(thread_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            live.tool_items.get(call_id).cloned()
        };
        let Some(item_id) = item_id else {
            return;
        };
        if let Ok(mut item) = self
            .store
            .get::<ThreadItem>(crate::store::THREAD_ITEM, &item_id)
        {
            if let ThreadItemKind::ToolCall {
                output: slot,
                state: st,
                ..
            } = &mut item.kind
            {
                if let Some(text) = output {
                    let clean = sanitize_multiline(&self.redactor, text, MAX_TOOL_IO_CHARS);
                    *slot = (!clean.is_empty()).then_some(clean);
                }
                *st = state;
            }
            let _ = self.store.save_thread_item(&item);
            self.emit_changed(thread_id);
        }
    }

    fn handle_file_changed(
        &mut self,
        thread_id: &str,
        turn: u32,
        path: &str,
        kind: FileChangeKind,
        diff: Option<&str>,
    ) {
        if !self
            .sessions
            .get(thread_id)
            .is_some_and(|s| s.active_turn == Some(turn))
        {
            return;
        }
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id,
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind: ThreadItemKind::FileChange {
                path: sanitize_line(&self.redactor, path, MAX_SUMMARY_CHARS),
                kind,
                diff: diff
                    .map(|d| sanitize_multiline(&self.redactor, d, MAX_DIFF_CHARS))
                    .filter(|d| !d.is_empty()),
            },
        };
        if self.store.save_thread_item(&item).is_ok() {
            self.emit_changed(thread_id);
        }
    }

    fn handle_approval_requested(
        &mut self,
        thread_id: &str,
        turn: u32,
        request_id: String,
        action: ThreadApprovalAction,
        description: &str,
    ) {
        let decision = {
            let Some(live) = self.sessions.get(thread_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            // Reject duplicate/replayed request IDs in the same turn.
            if live.pending_approvals.contains_key(&request_id) {
                return;
            }
            evaluate_effect(&action, &live.profile, &live.policy, live.permission_mode)
        };

        let safe_action = sanitize_action(&self.redactor, &action);
        let safe_desc = sanitize_multiline(&self.redactor, description, MAX_SUMMARY_CHARS * 4);
        let Ok(now) = self.store.now() else {
            return;
        };
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };

        match decision {
            EffectDecision::PolicyDenied(reason) => {
                // Policy denials NEVER prompt: immediately deny back to session and record audit item.
                let item = ThreadItem {
                    id,
                    thread_id: thread_id.to_owned(),
                    turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: request_id.clone(),
                        turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::PolicyDenied,
                        decided_at: Some(now),
                        reason: Some(reason.to_owned()),
                    },
                };
                let _ = self.store.save_thread_item(&item);
                if let Some(live) = self.sessions.get_mut(thread_id) {
                    let _ = live.session.respond_approval(ApprovalReply {
                        request_id,
                        turn,
                        approved: false,
                        reason: Some(reason),
                    });
                }
                self.emit_changed(thread_id);
            }
            EffectDecision::Allow => {
                // Auto mode within profile & policy: authorize immediately without pausing.
                if let Some(live) = self.sessions.get_mut(thread_id) {
                    let _ = live.session.respond_approval(ApprovalReply {
                        request_id,
                        turn,
                        approved: true,
                        reason: None,
                    });
                }
            }
            EffectDecision::Ask => {
                let item = ThreadItem {
                    id: id.clone(),
                    thread_id: thread_id.to_owned(),
                    turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: request_id.clone(),
                        turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::Pending,
                        decided_at: None,
                        reason: None,
                    },
                };
                if let Ok(mut thread) = self.store.thread(thread_id) {
                    thread.status = ThreadStatus::AwaitingApproval;
                    thread.updated_at = now;
                    let saved = self.store.atomic(|store| {
                        store.save_thread_item(&item)?;
                        store.save_thread(&thread)?;
                        Ok(())
                    });
                    if saved.is_ok() {
                        if let Some(live) = self.sessions.get_mut(thread_id) {
                            live.pending_approvals.insert(
                                request_id,
                                PendingApproval {
                                    turn,
                                    item_id: id,
                                    action,
                                },
                            );
                        }
                        self.emit_changed(thread_id);
                    }
                }
            }
        }
    }

    fn handle_usage_updated(&mut self, thread_id: &str, turn: u32, delta: ThreadUsage) {
        if !self
            .sessions
            .get(thread_id)
            .is_some_and(|s| s.active_turn == Some(turn))
        {
            return;
        }
        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let mut clean_delta = delta;
        clean_delta.turns = 0; // Turns are counted on admission.
        thread.usage.add(&clean_delta);
        if let Ok(now) = self.store.now() {
            thread.updated_at = now;
        }
        let exceeded = thread.budget.hard_exceeded(&thread.usage);
        let warning =
            !thread.budget.warning_noticed && thread.budget.warning_reached(&thread.usage);
        if warning {
            thread.budget.warning_noticed = true;
        }
        let _ = self.store.save_thread(&thread);

        if let Some(dim) = exceeded {
            self.enforce_budget_exceeded(thread_id, dim);
            return;
        }
        if warning && thread.budget.on_threshold == BudgetAction::Stop {
            self.enforce_budget_exceeded(thread_id, BudgetDimension::Cost);
            return;
        }
        self.emit_changed(thread_id);
    }

    fn finish_turn(
        &mut self,
        thread_id: &str,
        turn: u32,
        usage: Option<ThreadUsage>,
        interrupted: bool,
    ) {
        let elapsed_remainder = {
            let Some(live) = self.sessions.get_mut(thread_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            let prev_msg = live.streaming_message_id.take();
            let prev_reason = live.streaming_reasoning_id.take();
            let pending = std::mem::take(&mut live.pending_approvals);
            let elapsed = live
                .turn_started
                .take()
                .map_or(0, |s| s.elapsed().as_secs())
                .saturating_sub(live.turn_charged_secs);
            live.turn_charged_secs = 0;
            live.active_turn = None;
            live.interrupt_requested = None;
            live.idle_since = Some(Instant::now());
            live.tool_items.clear();
            (prev_msg, prev_reason, pending, elapsed)
        };
        self.close_streaming_item(elapsed_remainder.0.as_deref());
        self.close_streaming_item(elapsed_remainder.1.as_deref());
        self.withdraw_pending_items(elapsed_remainder.2.values().map(|p| p.item_id.as_str()));

        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let mut turn_usage = usage.unwrap_or_default();
        turn_usage.turns = 0;
        if turn_usage.runtime_seconds == 0 {
            turn_usage.runtime_seconds = elapsed_remainder.3;
        }
        thread.usage.add(&turn_usage);

        let exceeded = thread.budget.hard_exceeded(&thread.usage);
        if let Some(dim) = exceeded {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
        } else if interrupted {
            thread.status = ThreadStatus::Interrupted;
        } else {
            thread.status = ThreadStatus::Idle;
        }
        if !thread.budget.warning_noticed && thread.budget.warning_reached(&thread.usage) {
            thread.budget.warning_noticed = true;
        }

        let Ok(now) = self.store.now() else {
            return;
        };
        thread.updated_at = now.clone();
        let summary_item = self.store.next_thread_seq(thread_id).ok().and_then(|seq| {
            self.store.new_id("ti").ok().map(|id| ThreadItem {
                id,
                thread_id: thread_id.to_owned(),
                turn,
                seq,
                created_at: now,
                kind: ThreadItemKind::TurnSummary {
                    usage: turn_usage,
                    interrupted,
                },
            })
        });
        let _ = self.store.atomic(|store| {
            store.save_thread(&thread)?;
            if let Some(item) = &summary_item {
                store.save_thread_item(item)?;
            }
            Ok(())
        });
        self.emit_changed(thread_id);
    }

    fn fail_active_turn(
        &mut self,
        thread_id: &str,
        code: Failure,
        detail: Option<&str>,
        usage: Option<ThreadUsage>,
    ) {
        let state = self.sessions.get_mut(thread_id).map(|live| {
            let turn = live.active_turn.take().unwrap_or(0);
            let prev_msg = live.streaming_message_id.take();
            let prev_reason = live.streaming_reasoning_id.take();
            let pending = std::mem::take(&mut live.pending_approvals);
            let elapsed = live
                .turn_started
                .take()
                .map_or(0, |s| s.elapsed().as_secs())
                .saturating_sub(live.turn_charged_secs);
            live.turn_charged_secs = 0;
            live.interrupt_requested = None;
            live.idle_since = Some(Instant::now());
            live.tool_items.clear();
            (turn, prev_msg, prev_reason, pending, elapsed)
        });
        let (turn, elapsed) = if let Some((turn, msg, reason, pending, elapsed)) = state {
            self.close_streaming_item(msg.as_deref());
            self.close_streaming_item(reason.as_deref());
            self.withdraw_pending_items(pending.values().map(|p| p.item_id.as_str()));
            (turn, elapsed)
        } else {
            (0, 0)
        };

        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let turn = if turn > 0 { turn } else { thread.active_turn };
        if let Some(mut u) = usage {
            u.turns = 0;
            if u.runtime_seconds == 0 {
                u.runtime_seconds = elapsed;
            }
            thread.usage.add(&u);
        } else if elapsed > 0 {
            thread.usage.runtime_seconds = thread.usage.runtime_seconds.saturating_add(elapsed);
        }
        if let Some(dim) = thread.budget.hard_exceeded(&thread.usage) {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
        } else {
            thread.status = ThreadStatus::Idle;
        }
        let Ok(now) = self.store.now() else {
            return;
        };
        thread.updated_at = now.clone();
        let safe_detail = detail
            .map(|d| sanitize_line(&self.redactor, d, MAX_SUMMARY_CHARS))
            .filter(|d| !d.is_empty());
        let err_item = self.store.next_thread_seq(thread_id).ok().and_then(|seq| {
            self.store.new_id("ti").ok().map(|id| ThreadItem {
                id,
                thread_id: thread_id.to_owned(),
                turn,
                seq,
                created_at: now,
                kind: ThreadItemKind::Error {
                    code: code.to_owned(),
                    detail: safe_detail,
                },
            })
        });
        let _ = self.store.atomic(|store| {
            store.save_thread(&thread)?;
            if let Some(item) = &err_item {
                store.save_thread_item(item)?;
            }
            Ok(())
        });
        self.emit_changed(thread_id);
    }

    fn enforce_budget_exceeded(&mut self, thread_id: &str, dim: BudgetDimension) {
        if let Some(mut live) = self.sessions.remove(thread_id) {
            for (req_id, pending) in &live.pending_approvals {
                let _ = live.session.respond_approval(ApprovalReply {
                    request_id: req_id.clone(),
                    turn: pending.turn,
                    approved: false,
                    reason: Some("budget_exceeded"),
                });
            }
            let _ = live.session.interrupt();
            live.session.shutdown();
            self.close_streaming_item(live.streaming_message_id.as_deref());
            self.close_streaming_item(live.streaming_reasoning_id.as_deref());
            self.withdraw_pending_items(
                live.pending_approvals.values().map(|p| p.item_id.as_str()),
            );
        }
        if let Ok(mut thread) = self.store.thread(thread_id) {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
            if let Ok(now) = self.store.now() {
                thread.updated_at = now;
            }
            let _ = self.store.save_thread(&thread);
        }
        self.emit_changed(thread_id);
    }

    fn reconcile_interrupted(&mut self, thread_id: &str, usage: Option<ThreadUsage>) {
        if let Ok(mut thread) = self.store.thread(thread_id) {
            if let Some(mut u) = usage {
                u.turns = 0;
                thread.usage.add(&u);
            }
            let Ok(now) = self.store.now() else {
                return;
            };
            let (mut items, _) = self
                .store
                .thread_items_lenient(thread_id)
                .unwrap_or_default();
            for item in &mut items {
                let mut dirty = false;
                match &mut item.kind {
                    ThreadItemKind::AgentMessage { streaming, .. }
                    | ThreadItemKind::Reasoning { streaming, .. }
                        if *streaming =>
                    {
                        *streaming = false;
                        dirty = true;
                    }
                    ThreadItemKind::ToolCall { state, .. } if *state == ToolItemState::Running => {
                        *state = ToolItemState::Failed;
                        dirty = true;
                    }
                    ThreadItemKind::Approval {
                        status, decided_at, ..
                    } if *status == ThreadApprovalStatus::Pending => {
                        *status = ThreadApprovalStatus::Withdrawn;
                        *decided_at = Some(now.clone());
                        dirty = true;
                    }
                    _ => {}
                }
                if dirty {
                    let _ = self.store.save_thread_item(item);
                }
            }
            thread.status = ThreadStatus::Interrupted;
            thread.updated_at = now;
            let _ = self.store.save_thread(&thread);
            self.emit_changed(thread_id);
        }
    }

    fn close_streaming_item(&self, item_id: Option<&str>) {
        let Some(id) = item_id else {
            return;
        };
        if let Ok(mut item) = self.store.get::<ThreadItem>(crate::store::THREAD_ITEM, id) {
            let changed = match &mut item.kind {
                ThreadItemKind::AgentMessage { streaming, .. }
                | ThreadItemKind::Reasoning { streaming, .. }
                    if *streaming =>
                {
                    *streaming = false;
                    true
                }
                _ => false,
            };
            if changed {
                let _ = self.store.save_thread_item(&item);
            }
        }
    }

    fn withdraw_pending_items<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        let Ok(now) = self.store.now() else {
            return;
        };
        for id in ids {
            if let Ok(mut item) = self.store.get::<ThreadItem>(crate::store::THREAD_ITEM, id)
                && let ThreadItemKind::Approval {
                    status, decided_at, ..
                } = &mut item.kind
                && *status == ThreadApprovalStatus::Pending
            {
                *status = ThreadApprovalStatus::Withdrawn;
                *decided_at = Some(now.clone());
                let _ = self.store.save_thread_item(&item);
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let mut timed_out_interrupts = Vec::new();
        let mut timed_out_idle = Vec::new();
        let mut budget_runtime_exceeded = Vec::new();

        for (thread_id, live) in &mut self.sessions {
            if let Some(requested) = live.interrupt_requested
                && now.duration_since(requested) >= self.interrupt_grace
            {
                timed_out_interrupts.push(thread_id.clone());
                continue;
            }
            if live.active_turn.is_none()
                && let Some(since) = live.idle_since
                && now.duration_since(since) >= self.idle_timeout
            {
                timed_out_idle.push(thread_id.clone());
                continue;
            }
            // Charge elapsed active runtime seconds (while not waiting on operator approval).
            if live.active_turn.is_some()
                && live.pending_approvals.is_empty()
                && let Some(started) = live.turn_started
            {
                let elapsed = started.elapsed().as_secs();
                if elapsed > live.turn_charged_secs {
                    let delta = elapsed - live.turn_charged_secs;
                    live.turn_charged_secs = elapsed;
                    if let Ok(mut thread) = self.store.thread(thread_id) {
                        thread.usage.runtime_seconds =
                            thread.usage.runtime_seconds.saturating_add(delta);
                        let exceeded = thread.budget.hard_exceeded(&thread.usage);
                        let _ = self.store.save_thread(&thread);
                        if let Some(dim) = exceeded {
                            budget_runtime_exceeded.push((thread_id.clone(), dim));
                        }
                    }
                }
            }
        }

        for thread_id in timed_out_interrupts {
            if let Some(mut live) = self.sessions.remove(&thread_id) {
                live.session.shutdown();
            }
            self.reconcile_interrupted(&thread_id, None);
        }
        for thread_id in timed_out_idle {
            if let Some(mut live) = self.sessions.remove(&thread_id) {
                live.session.shutdown();
            }
        }
        for (thread_id, dim) in budget_runtime_exceeded {
            self.enforce_budget_exceeded(&thread_id, dim);
        }
    }

    fn shutdown_all(&mut self) {
        let sessions: Vec<(String, LiveSession)> = self.sessions.drain().collect();
        for (_, mut live) in sessions {
            // Deny every live pending approval before shutting down (ADR-0015).
            for (request_id, pending) in &live.pending_approvals {
                let _ = live.session.respond_approval(ApprovalReply {
                    request_id: request_id.clone(),
                    turn: pending.turn,
                    approved: false,
                    reason: Some("shutdown"),
                });
            }
            live.session.shutdown();
        }
        let _ = self.store.interrupt_threads();
    }
}

fn sanitize_action(redactor: &Redactor, action: &ThreadApprovalAction) -> ThreadApprovalAction {
    match action {
        ThreadApprovalAction::WriteFile { path } => ThreadApprovalAction::WriteFile {
            path: sanitize_line(redactor, path, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::DeleteFile { path } => ThreadApprovalAction::DeleteFile {
            path: sanitize_line(redactor, path, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::ExecCommand { command } => ThreadApprovalAction::ExecCommand {
            command: sanitize_line(redactor, command, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::NetworkAccess { host } => ThreadApprovalAction::NetworkAccess {
            host: sanitize_line(redactor, host, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::ToolCall { tool, summary } => ThreadApprovalAction::ToolCall {
            tool: sanitize_line(redactor, tool, MAX_NAME_CHARS),
            summary: sanitize_line(redactor, summary, MAX_SUMMARY_CHARS),
        },
    }
}

fn derive_title_from_message(message: &str) -> String {
    let first_line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    clean_thread_title(first_line)
        .chars()
        .take(72)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{self, tests::Scratch};
    use crate::run::fake::{Scripted, ScriptedTurn, wait};
    use crate::store::tests::agent_input;

    fn setup_project(label: &str, writable: bool) -> (Scratch, project::Workspace, String) {
        let dir = Scratch::new(label);
        let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
        ws.store.set_provider_enabled("claude-code", true).unwrap();
        ws.store
            .record_check("claude-code", ProviderStatus::Available, Some("2.1".into()))
            .unwrap();
        let mut input = agent_input("Builder", "worker");
        input.permissions.filesystem.write = writable;
        input.permissions.filesystem.delete = writable;
        input.permissions.shell_execute = writable;
        let profile = ws.store.create_agent(input).unwrap();
        (dir, ws, profile.id)
    }

    #[test]
    fn multi_turn_streaming_tools_files_and_secret_redaction() {
        let (dir, ws, profile_id) = setup_project("th-stream", true);
        let fake = Scripted::shared();
        fake.sessions.push(ScriptedTurn::Reply {
            deltas: vec![
                "Secret is sk-ant-api03-".into(),
                "AbCdEfGhIjKlMnOpQrStUv done".into(),
            ],
            reasoning: vec!["Checking src/lib.rs".into()],
            tools: vec![(
                "call-1".into(),
                "Read".into(),
                "src/lib.rs".into(),
                "path: src/lib.rs".into(),
                Some("fn main() {}".into()),
                ToolItemState::Done,
            )],
            files: vec![(
                "src/lib.rs".into(),
                FileChangeKind::Modified,
                Some("+let token=supersecret123456".into()),
            )],
            usage: ThreadUsage {
                turns: 0,
                input_tokens: 100,
                output_tokens: 50,
                total_tokens: 150,
                cost_usd: Some(0.05),
                runtime_seconds: 2,
            },
        });

        let thread = ws
            .store
            .create_thread(ThreadCreate {
                profile_id,
                title: None,
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Worktree,
                task_id: None,
            })
            .unwrap();

        let sup = ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.0, fake.clone()).unwrap();
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Inspect the crate and update lib.rs".into(),
        });

        wait("turn 1 completes", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 1 && th.status == ThreadStatus::Idle
        });

        let th = ws.store.thread(&thread.id).unwrap();
        assert_eq!(th.title, "Inspect the crate and update lib.rs");
        assert_eq!(th.usage.turns, 1);
        assert_eq!(th.usage.total_tokens, 150);
        assert_eq!(th.usage.cost_usd, Some(0.05));

        let (items, skipped) = ws.store.thread_items_lenient(&thread.id).unwrap();
        assert_eq!(skipped, 0);
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::AgentMessage { text, streaming: false }
                if text.contains("[redacted]") && !text.contains("AbCdEfGhIjKlMnOpQrStUv")
        )));
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::FileChange { diff: Some(d), .. }
                if d.contains("[redacted]") && !d.contains("supersecret123456")
        )));
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::Reasoning {
                streaming: false,
                ..
            }
        )));
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::ToolCall {
                state: ToolItemState::Done,
                ..
            }
        )));

        // Second turn fails -> records sanitized Error item and returns thread to Idle.
        fake.sessions.push(ScriptedTurn::Fail {
            code: "client_mismatch",
            detail: Some("token=secret999999".into()),
            usage: Some(ThreadUsage {
                total_tokens: 12,
                cost_usd: Some(0.01),
                ..ThreadUsage::default()
            }),
        });
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Follow up".into(),
        });
        wait("turn 2 fails and settles", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 2 && th.status == ThreadStatus::Idle
        });
        assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
        let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::Error { code, detail: Some(d) }
                if code == "client_mismatch" && d.contains("[redacted]") && !d.contains("secret999999")
        )));
    }

    #[test]
    fn ask_mode_approval_deny_stale_and_policy_denial_without_prompt() {
        let (dir, ws, profile_id) = setup_project("th-approvals", true);
        let fake = Scripted::shared();

        // Turn 1: Policy-denied path (.env) must be denied immediately without prompting.
        fake.sessions.push(ScriptedTurn::RequestApproval {
            request_id: "req-policy".into(),
            action: ThreadApprovalAction::WriteFile {
                path: ".env".into(),
            },
            description: "Write .env".into(),
            after_approve: "should never happen".into(),
            after_deny: "Policy blocked .env write.".into(),
            usage: ThreadUsage {
                total_tokens: 20,
                cost_usd: None,
                ..ThreadUsage::default()
            },
        });
        // Turn 2: Allowed path in Ask prompts once and resumes on Approve.
        fake.sessions.push(ScriptedTurn::RequestApproval {
            request_id: "req-ok".into(),
            action: ThreadApprovalAction::WriteFile {
                path: "src/main.rs".into(),
            },
            description: "Update main.rs".into(),
            after_approve: "Updated src/main.rs.".into(),
            after_deny: "Denied.".into(),
            usage: ThreadUsage {
                total_tokens: 40,
                cost_usd: Some(0.02),
                ..ThreadUsage::default()
            },
        });

        let thread = ws
            .store
            .create_thread(ThreadCreate {
                profile_id,
                title: Some("Approvals".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Worktree,
                task_id: None,
            })
            .unwrap();
        let sup = ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.0, fake.clone()).unwrap();

        // Turn 1 completes without ever waiting for operator approval.
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Write .env".into(),
        });
        wait("turn 1 auto-denied by policy", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 1 && th.status == ThreadStatus::Idle
        });
        let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::Approval {
                request_id,
                status: ThreadApprovalStatus::PolicyDenied,
                ..
            } if request_id == "req-policy"
        )));
        assert_eq!(ws.store.thread(&thread.id).unwrap().usage.cost_usd, None);

        // Turn 2 pauses in AwaitingApproval until operator approves once.
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Edit main.rs".into(),
        });
        wait("turn 2 awaits approval", || {
            ws.store.thread(&thread.id).unwrap().status == ThreadStatus::AwaitingApproval
        });

        // Stale request id is rejected cleanly.
        sup.send(ThreadCommand::Approve {
            thread_id: thread.id.clone(),
            request_id: "req-wrong".into(),
        });
        wait("stale approval rejected", || {
            sup.notices().any(|n| {
                matches!(
                    n,
                    ThreadNotice::Failed {
                        error: Error::Validation("approval_stale"),
                        ..
                    }
                )
            })
        });

        // Approving the live request completes turn 2.
        sup.send(ThreadCommand::Approve {
            thread_id: thread.id.clone(),
            request_id: "req-ok".into(),
        });
        wait("turn 2 finishes after approval", || {
            ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
        });
        let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
        assert!(items.iter().any(|i| matches!(
            &i.kind,
            ThreadItemKind::Approval {
                request_id,
                status: ThreadApprovalStatus::Approved,
                ..
            } if request_id == "req-ok"
        )));
    }

    #[test]
    fn stop_confirmed_and_unconfirmed_reconciles_thread_and_keeps_it_usable() {
        let (dir, ws, profile_id) = setup_project("th-stop", true);
        let fake = Scripted::shared();
        fake.sessions.hold_turn.store(true, Ordering::SeqCst);
        fake.sessions.push(ScriptedTurn::Hold {
            confirm_interrupt: true,
            initial_delta: Some("Working...".into()),
        });
        fake.sessions.push(ScriptedTurn::Hold {
            confirm_interrupt: false,
            initial_delta: Some("Unresponsive...".into()),
        });

        let thread = ws
            .store
            .create_thread(ThreadCreate {
                profile_id,
                title: Some("Stop test".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Worktree,
                task_id: None,
            })
            .unwrap();
        let sup = ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.0, fake.clone()).unwrap();

        // Confirmed interrupt keeps thread usable.
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Start long task".into(),
        });
        wait("turn 1 running", || {
            ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
        });
        sup.send(ThreadCommand::Stop {
            thread_id: thread.id.clone(),
        });
        wait("turn 1 interrupted", || {
            ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Interrupted
        });

        // Unconfirmed interrupt closes session and still reconciles cleanly.
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Start unresponsive task".into(),
        });
        wait("turn 2 running", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 2 && th.status == ThreadStatus::Running
        });
        sup.send(ThreadCommand::Stop {
            thread_id: thread.id.clone(),
        });
        wait("turn 2 force-reconciled", || {
            ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Interrupted
        });
        assert!(fake.sessions.shut_down.load(Ordering::SeqCst) >= 1);

        // Thread remains usable after Stop.
        fake.sessions.hold_turn.store(false, Ordering::SeqCst);
        sup.send(ThreadCommand::SendMessage {
            thread_id: thread.id.clone(),
            text: "Continue".into(),
        });
        wait("turn 3 completes", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 3 && th.status == ThreadStatus::Idle
        });
    }

    #[test]
    fn local_turn_limit_idle_timeout_budget_extension_and_shutdown_withdraws_pending() {
        let (dir, ws, profile_id) = setup_project("th-limits", true);
        let mut budget = ws.store.budget().unwrap();
        budget.max_agent_runs = 1;
        ws.store.save_budget(&budget).unwrap();

        let fake = Scripted::shared();
        fake.sessions.hold_turn.store(true, Ordering::SeqCst);
        fake.sessions.push(ScriptedTurn::Hold {
            confirm_interrupt: true,
            initial_delta: None,
        });

        let th_a = ws
            .store
            .create_thread(ThreadCreate {
                profile_id: profile_id.clone(),
                title: Some("Local A".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Local,
                task_id: None,
            })
            .unwrap();
        let th_b = ws
            .store
            .create_thread(ThreadCreate {
                profile_id,
                title: Some("Local B".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Local,
                task_id: None,
            })
            .unwrap();

        let sup = ThreadSupervisor::spawn_with_timeouts(
            &project::db_path(&dir.0),
            &dir.0,
            fake.clone(),
            Duration::from_millis(150),
            Duration::from_millis(200),
        )
        .unwrap();

        // Start Local A; second Local B must be refused with local_turn_active.
        sup.send(ThreadCommand::SendMessage {
            thread_id: th_a.id.clone(),
            text: "Work locally".into(),
        });
        wait("Local A active", || {
            ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::Running
        });
        sup.send(ThreadCommand::SendMessage {
            thread_id: th_b.id.clone(),
            text: "Second local".into(),
        });
        wait("Local B refused", || {
            sup.notices().any(|n| {
                matches!(
                    n,
                    ThreadNotice::Failed {
                        error: Error::Validation("local_turn_active"),
                        ..
                    }
                )
            })
        });

        // Complete Local A -> hits max_turns (1) -> BudgetExceeded; ExtendBudget restores Idle.
        fake.sessions.hold_turn.store(false, Ordering::SeqCst);
        wait("Local A hits turn budget", || {
            ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::BudgetExceeded
        });
        // Idle timeout closes the idle process automatically.
        wait("idle session shut down", || {
            fake.sessions.shut_down.load(Ordering::SeqCst) >= 1
        });

        sup.send(ThreadCommand::ExtendBudget {
            thread_id: th_a.id.clone(),
            dimension: BudgetDimension::Turns,
            delta: 5,
        });
        wait("Local A budget extended", || {
            ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::Idle
        });

        // Start a turn awaiting approval, then drop supervisor -> denies approval & reconciles.
        fake.sessions.push(ScriptedTurn::RequestApproval {
            request_id: "req-shutdown".into(),
            action: ThreadApprovalAction::WriteFile {
                path: "README.md".into(),
            },
            description: "Edit README".into(),
            after_approve: "done".into(),
            after_deny: "denied".into(),
            usage: ThreadUsage::default(),
        });
        sup.send(ThreadCommand::SendMessage {
            thread_id: th_a.id.clone(),
            text: "Ask before shutdown".into(),
        });
        wait("Local A awaits approval", || {
            ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::AwaitingApproval
        });

        drop(sup);
        assert_eq!(
            ws.store.thread(&th_a.id).unwrap().status,
            ThreadStatus::Interrupted
        );
        let replies = fake.sessions.replies.lock().unwrap();
        assert!(
            replies
                .iter()
                .any(|r| r.request_id == "req-shutdown" && !r.approved)
        );
    }
}
