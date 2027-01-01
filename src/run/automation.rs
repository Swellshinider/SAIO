//! Per-project local Task Picker & Automation worker.
//!
//! Runs on its own OS thread with its own SQLite connection (`recv_timeout`, zero async runtime,
//! zero idle polling). Supports both deterministic priority picking (zero tokens) and a strictly
//! read-only AI Task Picker validated against `TaskPickReport.v1`.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::agent;
use super::git::one_line;
use super::report::{self, Report};
use super::session::default_redactor;
use super::{AgentJob, Backend, Waker};
use crate::error::{Error, Result};
use crate::model::*;
use crate::providers;
use crate::store::Store;

mod prompt;
#[cfg(test)]
mod tests;

use prompt::build_picker_prompt;
pub(crate) use prompt::{task_picker_policy, task_picker_profile};

/// Safe node identifier used for AI Task Picker `AgentJob` runs and test scripting.
pub const PICKER_NODE_ID: &str = "task_picker";

/// Short delay before checking for the next task when `chain_on_success` is enabled.
const DEFAULT_CHAIN_DELAY: Duration = Duration::from_secs(5);

/// Maximum runtime for a single AI Task Picker invocation.
const PICKER_TIMEOUT_SECONDS: u32 = 120;

/// How long a call that started no run, an answer of "none" included, keeps identical input
/// from being sent again.
const PICKER_RETRY_COOLDOWN: Duration = Duration::from_secs(30 * 60);

/// Input the client was already called with. Sending it again would be paid for again.
struct Unpicked {
    input: String,
    until: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationNotice {
    TriggerRun {
        task_id: String,
        workflow_id: String,
    },
    Changed,
}

enum Cmd {
    StartLoop,
    PauseLoop,
    CheckNow,
    ReloadConfig,
    /// The wait ran out.
    #[cfg(test)]
    Tick,
    /// This much of the retry cooldown went by.
    #[cfg(test)]
    Elapse(Duration),
    RunStarted {
        run_id: String,
        task_id: String,
    },
    RunStatus {
        run_id: String,
        status: RunStatus,
        task_id: String,
    },
    StartRefused {
        code: String,
    },
    Shutdown,
}

#[derive(Default)]
struct SharedState {
    status: AutomationStatus,
    next_check_at: Option<Instant>,
    /// The last refused claim the operator was told about.
    last_refused: Option<String>,
}

struct TrackedRun {
    run_id: Option<String>,
    task_id: String,
    task_title: String,
    mode: TaskPickerMode,
    /// Why the task was picked, until the run binds and `started` is logged. A refused start
    /// logs only its error.
    pick_reason: Option<String>,
    /// Run IDs already present in `.saio/saio.db` when this trigger was emitted, preventing
    /// stale notices from an earlier run on the same task from binding this pending trigger.
    ignored_run_ids: HashSet<String>,
}

impl TrackedRun {
    fn matches(&self, run_id: &str, task_id: &str) -> bool {
        match self.run_id.as_deref() {
            Some(id) => id == run_id,
            None => self.task_id == task_id && !self.ignored_run_ids.contains(run_id),
        }
    }
}

/// Handle to the per-project automation worker thread.
pub struct AutomationHandle {
    tx: Sender<Cmd>,
    notices: Receiver<AutomationNotice>,
    shared: Arc<Mutex<SharedState>>,
    closing: Arc<AtomicBool>,
    picker_cancel: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AutomationHandle {
    pub fn start(
        project_db: PathBuf,
        app_db: PathBuf,
        root: PathBuf,
        backend: Arc<dyn Backend>,
        waker: Waker,
    ) -> Result<Self> {
        Self::start_inner(
            project_db,
            app_db,
            root,
            backend,
            waker,
            DEFAULT_CHAIN_DELAY,
        )
    }

    #[cfg(test)]
    pub fn start_with_chain_delay(
        project_db: PathBuf,
        app_db: PathBuf,
        root: PathBuf,
        backend: Arc<dyn Backend>,
        waker: Waker,
        chain_delay: Duration,
    ) -> Result<Self> {
        Self::start_inner(project_db, app_db, root, backend, waker, chain_delay)
    }

    fn start_inner(
        project_db: PathBuf,
        app_db: PathBuf,
        root: PathBuf,
        backend: Arc<dyn Backend>,
        waker: Waker,
        chain_delay: Duration,
    ) -> Result<Self> {
        let store = Store::open(&project_db)?;
        let config = store.automation_config()?;
        // Boot safety: never auto-fire runs when reopening a project with `enabled = true`.
        let (initial_phase, paused_reason) = if config.enabled {
            (
                AutomationPhase::Paused {
                    reason: "reopened".into(),
                },
                Some("reopened".to_owned()),
            )
        } else {
            (AutomationPhase::Stopped, None)
        };
        let shared = Arc::new(Mutex::new(SharedState {
            status: AutomationStatus {
                phase: initial_phase,
                last_error: None,
                last_check_at: None,
            },
            next_check_at: None,
            last_refused: None,
        }));
        let closing = Arc::new(AtomicBool::new(false));
        let picker_cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (notice_tx, notices) = mpsc::channel();

        let worker = AutomationWorker {
            store,
            app_db,
            app_store: OnceCell::new(),
            root,
            backend,
            config,
            shared: shared.clone(),
            notices: notice_tx,
            waker,
            closing: closing.clone(),
            picker_cancel: picker_cancel.clone(),
            tracked: None,
            paused_reason,
            next_check_at: None,
            pick_seq: 0,
            unpicked: None,
            chain_delay,
        };
        let handle = std::thread::Builder::new()
            .name("saio-automation".into())
            .spawn(move || worker.run_loop(rx))?;

        Ok(Self {
            tx,
            notices,
            shared,
            closing,
            picker_cancel,
            thread: Mutex::new(Some(handle)),
        })
    }

    /// Snapshot of current automation status (O(1), never hits SQLite).
    pub fn status(&self) -> AutomationStatus {
        let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let mut status = guard.status.clone();
        if let AutomationPhase::Waiting { next_check_in_secs } = &mut status.phase {
            *next_check_in_secs = guard.next_check_at.map_or(0, |at| {
                at.saturating_duration_since(Instant::now()).as_secs()
            });
        }
        status
    }

    pub fn start_loop(&self) {
        let _ = self.tx.send(Cmd::StartLoop);
    }

    pub fn pause_loop(&self) {
        self.picker_cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::PauseLoop);
    }

    pub fn check_now(&self) {
        let _ = self.tx.send(Cmd::CheckNow);
    }

    #[cfg(test)]
    pub fn tick(&self) {
        let _ = self.tx.send(Cmd::Tick);
    }

    #[cfg(test)]
    pub fn elapse(&self, time: Duration) {
        let _ = self.tx.send(Cmd::Elapse(time));
    }

    pub fn reload_config(&self) {
        let _ = self.tx.send(Cmd::ReloadConfig);
    }

    pub fn notify_run_started(&self, run_id: String, task_id: String) {
        let _ = self.tx.send(Cmd::RunStarted { run_id, task_id });
    }

    pub fn notify_run_status(&self, run_id: String, status: RunStatus, task_id: String) {
        let _ = self.tx.send(Cmd::RunStatus {
            run_id,
            status,
            task_id,
        });
    }

    /// Whether a refused claim is news: its code differs from the last one, or a run started
    /// or the loop was resumed since. The loop retries every few seconds.
    pub fn new_refusal(&self, code: &str) -> bool {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.last_refused.replace(code.to_owned()).as_deref() != Some(code)
    }

    /// The claim of the picked task was refused.
    pub fn notify_start_refused(&self, code: String) {
        let _ = self.tx.send(Cmd::StartRefused { code });
    }

    pub fn drain_notices(&self) -> Vec<AutomationNotice> {
        self.notices.try_iter().collect()
    }

    pub fn request_shutdown(&self) {
        self.picker_cancel.store(true, Ordering::SeqCst);
        if !self.closing.swap(true, Ordering::SeqCst) {
            let _ = self.tx.send(Cmd::Shutdown);
        }
    }

    pub fn shutdown(&self) {
        self.request_shutdown();
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

impl Drop for AutomationHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Deterministic priority picker (zero tokens).
///
/// Picks the highest-priority `TaskStatus::Open` task (`Critical > High > Medium > Low`),
/// breaking ties by `created_at` ascending (oldest first) and then `id` ascending.
pub fn pick_highest_priority(tasks: &[Task]) -> Option<&Task> {
    tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Open)
        .min_by(|a, b| {
            priority_rank(b.priority)
                .cmp(&priority_rank(a.priority))
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        })
}

fn priority_rank(priority: Priority) -> u8 {
    match priority {
        Priority::Low => 0,
        Priority::Medium => 1,
        Priority::High => 2,
        Priority::Critical => 3,
    }
}

struct AutomationWorker {
    store: Store,
    app_db: PathBuf,
    /// Kept open for the workflow's interval, read before every wait.
    app_store: OnceCell<Store>,
    root: PathBuf,
    backend: Arc<dyn Backend>,
    config: AutomationConfig,
    shared: Arc<Mutex<SharedState>>,
    notices: Sender<AutomationNotice>,
    waker: Waker,
    closing: Arc<AtomicBool>,
    picker_cancel: Arc<AtomicBool>,
    tracked: Option<TrackedRun>,
    /// Explicit pause reason while `config.enabled` remains true (e.g., `"reopened"`,
    /// `"operator"`, or a failure/approval code). `"run_awaiting_approval"` clears automatically
    /// when the tracked run resumes or finishes; all other reasons clear only on `StartLoop` or
    /// toggling `enabled: false -> true` via `ReloadConfig`.
    paused_reason: Option<String>,
    next_check_at: Option<Instant>,
    pick_seq: u64,
    unpicked: Option<Unpicked>,
    chain_delay: Duration,
}

impl AutomationWorker {
    fn run_loop(mut self, rx: Receiver<Cmd>) {
        loop {
            if self.closing.load(Ordering::SeqCst) {
                break;
            }
            let msg = match self.next_check_at {
                Some(deadline) => {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        Err(RecvTimeoutError::Timeout)
                    } else {
                        rx.recv_timeout(wait)
                    }
                }
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => self.handle_cmd(cmd),
                Err(RecvTimeoutError::Timeout) => {
                    self.next_check_at = None;
                    if !self.closing.load(Ordering::SeqCst)
                        && self.config.enabled
                        && self.paused_reason.is_none()
                        && self.tracked.is_none()
                    {
                        self.run_check();
                    }
                }
            }
        }
    }

    fn handle_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::StartLoop => self.handle_start_loop(),
            Cmd::PauseLoop => self.handle_pause("operator"),
            Cmd::CheckNow => self.handle_check_now(),
            Cmd::ReloadConfig => self.handle_reload_config(),
            Cmd::RunStarted { run_id, task_id } => self.handle_run_started(run_id, task_id),
            Cmd::RunStatus {
                run_id,
                status,
                task_id,
            } => self.handle_run_status(run_id, status, task_id),
            Cmd::StartRefused { code } => self.handle_start_refused(code),
            #[cfg(test)]
            Cmd::Tick => self.run_check(),
            #[cfg(test)]
            Cmd::Elapse(time) => {
                if let Some(unpicked) = &mut self.unpicked {
                    unpicked.until -= time;
                }
            }
            Cmd::Shutdown => {}
        }
    }

    fn reload_from_store(&mut self) {
        if let Ok(cfg) = self.store.automation_config() {
            self.config = cfg;
        }
    }

    fn handle_start_loop(&mut self) {
        self.reload_from_store();
        if !self.config.enabled {
            self.config.enabled = true;
            if let Ok(saved) = self.store.save_automation_config(&self.config) {
                self.config = saved;
            }
        }
        self.paused_reason = None;
        self.unpicked = None;
        self.clear_error();
        self.forget_refusal();
        if let Some(tracked) = &self.tracked {
            self.set_phase(
                AutomationPhase::Running {
                    run_id: tracked.run_id.clone().unwrap_or_default(),
                    task_id: tracked.task_id.clone(),
                },
                None,
            );
            self.emit(AutomationNotice::Changed);
            return;
        }
        self.run_check();
    }

    fn handle_pause(&mut self, reason: &str) {
        self.paused_reason = Some(reason.to_owned());
        self.next_check_at = None;
        self.set_phase(
            AutomationPhase::Paused {
                reason: reason.to_owned(),
            },
            None,
        );
        self.emit(AutomationNotice::Changed);
    }

    fn handle_check_now(&mut self) {
        self.reload_from_store();
        self.clear_error();
        self.unpicked = None;
        if self.tracked.is_some() {
            return;
        }
        self.run_check();
    }

    fn handle_reload_config(&mut self) {
        let was_enabled = self.config.enabled;
        self.reload_from_store();
        let workflow_id = self.config.workflow_id.trim().to_owned();
        let workflow_check = if workflow_id.is_empty() {
            Ok(())
        } else {
            self.ensure_workflow_exists(&workflow_id)
        };
        let workflow_deleted =
            matches!(workflow_check, Err(Error::Validation("workflow_not_found")));

        if workflow_check.is_ok() {
            self.clear_error_if(|code| matches!(code, "workflow_not_found" | "not_found"));
            if matches!(
                self.paused_reason.as_deref(),
                Some("workflow_not_found" | "not_found")
            ) {
                self.paused_reason = Some("operator".to_owned());
                if self.config.enabled && self.tracked.is_none() {
                    self.next_check_at = None;
                    self.set_phase(
                        AutomationPhase::Paused {
                            reason: "operator".into(),
                        },
                        None,
                    );
                }
            }
        }

        if !self.config.enabled {
            self.paused_reason = None;
            if self.tracked.is_none() {
                self.next_check_at = None;
                self.set_phase(AutomationPhase::Stopped, None);
            }
        } else {
            if !was_enabled {
                self.paused_reason = None;
            }
            if self.tracked.is_none()
                && workflow_deleted
                && matches!(
                    self.paused_reason.as_deref(),
                    None | Some("reopened" | "operator")
                )
            {
                self.fail_check("workflow_not_found", None, None);
                return;
            }
            if self.tracked.is_none() && self.paused_reason.is_none() {
                let current = self.current_phase();
                match current {
                    AutomationPhase::Stopped => {
                        self.schedule_wait(self.interval_duration());
                    }
                    AutomationPhase::Waiting { .. } => {
                        let max_deadline = Instant::now() + self.interval_duration();
                        let next = self
                            .next_check_at
                            .map_or(max_deadline, |cur| cur.min(max_deadline));
                        self.schedule_wait_at(next);
                    }
                    AutomationPhase::Paused { .. }
                    | AutomationPhase::Picking
                    | AutomationPhase::Running { .. } => {}
                }
            }
        }
        self.emit(AutomationNotice::Changed);
    }

    fn handle_run_started(&mut self, run_id: String, task_id: String) {
        self.forget_refusal();
        let bound_task = {
            let Some(tracked) = self.tracked.as_mut() else {
                return;
            };
            if !tracked.matches(&run_id, &task_id) {
                return;
            }
            if tracked.run_id.as_deref() == Some(run_id.as_str()) {
                return;
            }
            tracked.run_id = Some(run_id.clone());
            tracked.task_id.clone()
        };
        self.log_started();
        if self.paused_reason.is_none() {
            self.set_phase(
                AutomationPhase::Running {
                    run_id,
                    task_id: bound_task,
                },
                None,
            );
            self.emit(AutomationNotice::Changed);
        }
    }

    fn handle_run_status(&mut self, run_id: String, status: RunStatus, task_id: String) {
        let matches = self
            .tracked
            .as_ref()
            .is_some_and(|t| t.matches(&run_id, &task_id));
        if !matches {
            return;
        }
        self.log_started();
        match status {
            RunStatus::Queued | RunStatus::Running => {
                if self.paused_reason.as_deref() == Some("run_awaiting_approval") {
                    self.forget_refusal();
                    self.paused_reason = None;
                    let (bound_id, bound_task) = {
                        let tracked = self.tracked.as_mut().expect("checked matches");
                        if tracked.run_id.is_none() {
                            tracked.run_id = Some(run_id.clone());
                        }
                        (
                            tracked.run_id.clone().unwrap_or(run_id),
                            tracked.task_id.clone(),
                        )
                    };
                    self.set_phase(
                        AutomationPhase::Running {
                            run_id: bound_id,
                            task_id: bound_task,
                        },
                        None,
                    );
                    self.emit(AutomationNotice::Changed);
                } else {
                    self.handle_run_started(run_id, task_id);
                }
            }
            RunStatus::Succeeded => {
                let tracked = self.tracked.take().expect("checked matches");
                if self.paused_reason.as_deref() == Some("run_awaiting_approval") {
                    self.paused_reason = None;
                }
                self.unpicked = None;
                self.reload_from_store();
                if self.config.mark_task_done_on_success {
                    let _ = self
                        .store
                        .set_task_status(&tracked.task_id, TaskStatus::Done);
                }
                self.log_entry(
                    tracked.mode,
                    Some(tracked.task_id),
                    Some(tracked.task_title),
                    "run_succeeded",
                    "done",
                );
                if !self.config.enabled {
                    self.paused_reason = None;
                    self.next_check_at = None;
                    self.set_phase(AutomationPhase::Stopped, None);
                } else if let Some(reason) = self.paused_reason.clone() {
                    self.next_check_at = None;
                    self.set_phase(AutomationPhase::Paused { reason }, None);
                } else if !self.config.workflow_id.trim().is_empty()
                    && matches!(
                        self.ensure_workflow_exists(self.config.workflow_id.trim()),
                        Err(Error::Validation("workflow_not_found"))
                    )
                {
                    self.fail_check("workflow_not_found", None, None);
                    return;
                } else {
                    let delay = if self.config.chain_on_success {
                        self.chain_delay
                    } else {
                        self.interval_duration()
                    };
                    self.schedule_wait(delay);
                }
                self.emit(AutomationNotice::Changed);
            }
            RunStatus::AwaitingApproval => {
                let (mode, task_id, task_title) = {
                    let tracked = self.tracked.as_mut().expect("checked matches");
                    if tracked.run_id.is_none() {
                        tracked.run_id = Some(run_id);
                    }
                    (
                        tracked.mode,
                        tracked.task_id.clone(),
                        tracked.task_title.clone(),
                    )
                };
                self.reload_from_store();
                if self.config.pause_on_failure && self.paused_reason.is_none() {
                    self.log_entry(
                        mode,
                        Some(task_id),
                        Some(task_title),
                        "run_awaiting_approval",
                        "paused",
                    );
                    self.handle_pause("run_awaiting_approval");
                }
            }
            RunStatus::Failed | RunStatus::Cancelled | RunStatus::Interrupted => {
                let tracked = self.tracked.take().expect("checked matches");
                if self.paused_reason.as_deref() == Some("run_awaiting_approval") {
                    self.paused_reason = None;
                }
                self.unpicked = None;
                self.reload_from_store();
                let reason = match status {
                    RunStatus::Failed => "run_failed",
                    RunStatus::Cancelled => "run_cancelled",
                    RunStatus::Interrupted => "run_interrupted",
                    _ => unreachable!(),
                };
                if self.config.pause_on_failure {
                    self.log_entry(
                        tracked.mode,
                        Some(tracked.task_id),
                        Some(tracked.task_title),
                        reason,
                        "paused",
                    );
                    self.handle_pause(reason);
                } else {
                    self.log_entry(
                        tracked.mode,
                        Some(tracked.task_id),
                        Some(tracked.task_title),
                        reason,
                        "error",
                    );
                    self.set_error(reason);
                    self.finish_idle_or_wait();
                    self.emit(AutomationNotice::Changed);
                }
            }
        }
    }

    fn log_started(&mut self) {
        let Some(tracked) = self.tracked.as_mut() else {
            return;
        };
        let Some(reason) = tracked.pick_reason.take() else {
            return;
        };
        let (mode, id, title) = (
            tracked.mode,
            tracked.task_id.clone(),
            tracked.task_title.clone(),
        );
        self.log_entry(mode, Some(id), Some(title), &reason, "started");
    }

    fn handle_start_refused(&mut self, code: String) {
        // A bound run here is somebody else's: a manual start of the same task that won the
        // race. It gets no mark-done or pause handling.
        let Some(tracked) = self.tracked.take() else {
            return;
        };
        self.reload_from_store();
        // A busy runner says nothing about the pick.
        if code == "run_active" {
            self.unpicked = None;
        }
        // The task was taken between the pick and the start: nothing went wrong.
        if code != "task_not_open" {
            self.set_error(&code);
            self.log_entry(
                tracked.mode,
                Some(tracked.task_id),
                Some(tracked.task_title),
                &code,
                "error",
            );
        }
        if code != "run_active"
            && code != "task_not_open"
            && (self.config.pause_on_failure
                || (self.config.enabled && code == "workflow_not_found"))
        {
            self.handle_pause(&code);
        } else {
            self.finish_idle_or_wait();
            self.emit(AutomationNotice::Changed);
        }
    }

    fn run_check(&mut self) {
        self.reload_from_store();
        let now = self.store.now().ok();
        self.set_last_check(now);

        // Guard: never double-pick while any run is already active in this project.
        match self.store.active_run() {
            Ok(Some(_)) => {
                self.finish_idle_or_wait();
                self.emit(AutomationNotice::Changed);
                return;
            }
            Err(err) => {
                self.fail_check(err.code(), None, None);
                return;
            }
            Ok(None) => {}
        }

        let workflow_id = self.config.workflow_id.trim().to_owned();
        if workflow_id.is_empty() {
            self.fail_check("workflow_required", None, None);
            return;
        }
        if let Err(err) = self.ensure_workflow_exists(&workflow_id) {
            self.fail_check(err.code(), None, None);
            return;
        }

        let tasks = self.store.tasks().and_then(|mut tasks| {
            let queued = self.store.queued_task_ids()?;
            tasks.retain(|t| !queued.contains(&t.id));
            Ok(tasks)
        });
        let tasks = match tasks {
            Ok(tasks) => tasks,
            Err(err) => {
                self.fail_check(err.code(), None, None);
                return;
            }
        };

        let mut open_tasks: Vec<&Task> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Open)
            .collect();
        open_tasks.sort_by(|a, b| {
            priority_rank(b.priority)
                .cmp(&priority_rank(a.priority))
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        if open_tasks.is_empty() {
            self.log_entry(
                self.config.picker_mode,
                None,
                None,
                "no_open_tasks",
                "none_ready",
            );
            self.finish_idle_or_wait();
            self.emit(AutomationNotice::Changed);
            return;
        }

        self.next_check_at = None;
        self.set_phase(AutomationPhase::Picking, None);
        self.emit(AutomationNotice::Changed);

        let mode = self.config.picker_mode;
        match mode {
            TaskPickerMode::Priority => {
                if let Some(task) = pick_highest_priority(&tasks) {
                    let reason = format!("priority:{}", task.priority.key());
                    self.trigger_picked(mode, task, &reason, workflow_id);
                } else {
                    self.log_entry(mode, None, None, "no_open_tasks", "none_ready");
                    self.finish_idle_or_wait();
                    self.emit(AutomationNotice::Changed);
                }
            }
            TaskPickerMode::Agent => {
                self.run_agent_picker(&open_tasks, workflow_id);
            }
        }
    }

    fn run_agent_picker(&mut self, open_tasks: &[&Task], workflow_id: String) {
        let Some(profile_id) = self
            .config
            .picker_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            self.fail_check("picker_profile_missing", None, None);
            return;
        };

        let app_store = match Store::open_app(&self.app_db) {
            Ok(store) => store,
            Err(err) => {
                self.fail_check(err.code(), None, None);
                return;
            }
        };
        let profile = match app_store.agent(&profile_id) {
            Ok(profile) => profile,
            Err(_) => {
                self.fail_check("picker_profile_missing", None, None);
                return;
            }
        };
        if !profile.enabled {
            self.fail_check("agent_disabled", None, None);
            return;
        }
        let provider_list = match app_store.providers() {
            Ok(list) => list,
            Err(err) => {
                self.fail_check(err.code(), None, None);
                return;
            }
        };
        if let Some(code) = providers::not_ready(&provider_list, &profile.model_policy.provider) {
            self.fail_check(code, None, None);
            return;
        }
        let Some(client) = agent::Client::for_provider(&profile.model_policy.provider) else {
            self.fail_check("provider_not_runnable", None, None);
            return;
        };
        let policy = match self.store.tool_policy() {
            Ok(policy) => policy,
            Err(err) => {
                self.fail_check(err.code(), None, None);
                return;
            }
        };

        let mut hardened_profile = task_picker_profile(&profile);
        providers::resolve_profile_execution(&provider_list, &mut hardened_profile);
        let hardened_policy = task_picker_policy(&policy);
        if let Err(code) = agent::runnable(client, &hardened_profile, &hardened_policy) {
            self.fail_check(code, None, None);
            return;
        }

        let endpoint = providers::is_local(&profile.model_policy.provider)
            .then(|| {
                provider_list
                    .iter()
                    .find(|p| p.id == profile.model_policy.provider)
                    .and_then(|p| p.endpoint.clone())
            })
            .flatten();

        let timeout = hardened_profile
            .limits
            .max_runtime_seconds
            .map_or(PICKER_TIMEOUT_SECONDS, |s| s.min(PICKER_TIMEOUT_SECONDS));

        // Never the built prompt: its markers carry a nonce.
        let tasks_read: Vec<_> = open_tasks
            .iter()
            .map(|t| {
                (
                    &t.id,
                    t.priority.key(),
                    &t.title,
                    &t.labels,
                    &t.description,
                    &t.acceptance_criteria,
                )
            })
            .collect();
        let input = serde_json::to_string(&(
            tasks_read,
            &self.config.picker_prompt,
            &profile.id,
            &profile.model_policy,
        ))
        .unwrap_or_default();
        if self
            .unpicked
            .as_ref()
            .is_some_and(|u| u.input == input && Instant::now() < u.until)
        {
            self.finish_idle_or_wait();
            self.emit(AutomationNotice::Changed);
            return;
        }

        self.pick_seq += 1;
        if self.closing.load(Ordering::SeqCst) {
            return;
        }
        self.picker_cancel.store(false, Ordering::SeqCst);

        let job = AgentJob {
            run_id: format!("autopick-{}", self.pick_seq),
            node_id: PICKER_NODE_ID.to_owned(),
            instance: 0,
            round: 1,
            profile: hardened_profile,
            policy: hardened_policy,
            prompt: build_picker_prompt(open_tasks, &self.config.picker_prompt),
            budget_left_usd: None,
            workdir: self.root.clone(),
            read_only_root: true,
            timeout_seconds: Some(timeout),
            cancel: self.picker_cancel.clone(),
            asking: false,
            memory: false,
            endpoint,
        };

        let result = self.backend.run_agent(&job);
        if self.closing.load(Ordering::SeqCst) || self.picker_cancel.load(Ordering::SeqCst) {
            return;
        }
        // Until the run it picks ends, the input changes or the cooldown is over.
        self.unpicked = Some(Unpicked {
            input,
            until: Instant::now() + PICKER_RETRY_COOLDOWN,
        });
        let agent_result = match result {
            Ok(res) => res,
            Err(failure) => {
                self.fail_check(failure.code, None, None);
                return;
            }
        };

        let Some(text) = agent_result.report.as_deref() else {
            self.fail_check("invalid_report", None, None);
            return;
        };
        let Report::TaskPick(pick) = (match report::validate(report::TASK_PICK, text) {
            Ok(parsed) => parsed,
            Err(code) => {
                self.fail_check(code, None, None);
                return;
            }
        }) else {
            self.fail_check("invalid_report", None, None);
            return;
        };

        let redactor = default_redactor();
        let reason = redactor.text(&pick.reason);
        let picked_id = pick.task_id.trim();

        if picked_id.is_empty() {
            // The next wait is set first, so whoever reads the entry finds the worker settled.
            self.finish_idle_or_wait();
            self.log_entry(TaskPickerMode::Agent, None, None, &reason, "none_ready");
            self.emit(AutomationNotice::Changed);
            return;
        }

        // Fail-closed: picked task_id MUST match an existing Open task.
        let Some(task) = open_tasks.iter().copied().find(|t| t.id == picked_id) else {
            self.fail_check("invalid_task_pick", Some(picked_id.to_owned()), None);
            return;
        };

        self.trigger_picked(TaskPickerMode::Agent, task, &reason, workflow_id);
    }

    fn trigger_picked(
        &mut self,
        mode: TaskPickerMode,
        task: &Task,
        reason: &str,
        workflow_id: String,
    ) {
        self.clear_error();
        let ignored_run_ids: HashSet<String> = self
            .store
            .run_ids()
            .unwrap_or_default()
            .into_iter()
            .collect();
        self.tracked = Some(TrackedRun {
            run_id: None,
            task_id: task.id.clone(),
            task_title: task.title.clone(),
            mode,
            pick_reason: Some(reason.to_owned()),
            ignored_run_ids,
        });
        self.next_check_at = None;
        self.set_phase(
            AutomationPhase::Running {
                run_id: String::new(),
                task_id: task.id.clone(),
            },
            None,
        );
        self.emit(AutomationNotice::TriggerRun {
            task_id: task.id.clone(),
            workflow_id,
        });
    }

    fn fail_check(&mut self, code: &str, task_id: Option<String>, task_title: Option<String>) {
        self.set_error(code);
        self.log_entry(self.config.picker_mode, task_id, task_title, code, "error");
        if self.config.pause_on_failure || (self.config.enabled && code == "workflow_not_found") {
            self.handle_pause(code);
        } else {
            self.finish_idle_or_wait();
            self.emit(AutomationNotice::Changed);
        }
    }

    fn finish_idle_or_wait(&mut self) {
        if !self.config.enabled {
            self.paused_reason = None;
            self.next_check_at = None;
            self.set_phase(AutomationPhase::Stopped, None);
        } else if let Some(reason) = self.paused_reason.clone() {
            self.next_check_at = None;
            self.set_phase(AutomationPhase::Paused { reason }, None);
        } else {
            self.schedule_wait(self.interval_duration());
        }
    }

    fn app_store(&self) -> Result<&Store> {
        if let Some(store) = self.app_store.get() {
            return Ok(store);
        }
        let store = Store::open_app(&self.app_db)?;
        let _ = self.app_store.set(store);
        self.app_store
            .get()
            .ok_or(Error::Validation("app_db_unavailable"))
    }

    fn ensure_workflow_exists(&self, workflow_id: &str) -> Result<()> {
        let app = self.app_store()?;
        self.store
            .resolve_project_flow(app, workflow_id)
            .map(|_| ())
            .map_err(|err| match err {
                Error::NotFound => Error::Validation("workflow_not_found"),
                other => other,
            })
    }

    /// The task picker step of the chosen workflow sets the interval; without one, or when the
    /// workflow cannot be read, the configured minutes do.
    fn interval_duration(&self) -> Duration {
        let card = self
            .app_store()
            .ok()
            .and_then(|app| {
                let id = self.config.workflow_id.trim();
                self.store.resolve_project_flow(app, id).ok()
            })
            .and_then(|flow| flow.picker_seconds());
        Duration::from_secs(card.map_or_else(
            || u64::from(self.config.interval_minutes.max(1)) * 60,
            u64::from,
        ))
    }

    fn schedule_wait(&mut self, delay: Duration) {
        self.schedule_wait_at(Instant::now() + delay);
    }

    fn schedule_wait_at(&mut self, deadline: Instant) {
        self.next_check_at = Some(deadline);
        let secs = deadline.saturating_duration_since(Instant::now()).as_secs();
        self.set_phase(
            AutomationPhase::Waiting {
                next_check_in_secs: secs,
            },
            Some(deadline),
        );
    }

    fn current_phase(&self) -> AutomationPhase {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .phase
            .clone()
    }

    fn set_phase(&self, phase: AutomationPhase, next_check_at: Option<Instant>) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.status.phase = phase;
        guard.next_check_at = next_check_at;
    }

    fn forget_refusal(&self) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.last_refused = None;
    }

    fn set_error(&self, code: &str) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.status.last_error = Some(code.to_owned());
    }

    fn clear_error(&self) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.status.last_error = None;
    }

    fn clear_error_if(&self, pred: impl FnOnce(&str) -> bool) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if guard.status.last_error.as_deref().is_some_and(pred) {
            guard.status.last_error = None;
        }
    }

    fn set_last_check(&self, at: Option<Iso8601>) {
        if at.is_some() {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.status.last_check_at = at;
        }
    }

    fn log_entry(
        &self,
        mode: TaskPickerMode,
        task_id: Option<String>,
        task_title: Option<String>,
        reason: &str,
        outcome: &str,
    ) {
        // Checks can be seconds apart and the log is short: an unchanged outcome is not news.
        // An AI picker words each refusal differently, so its reason is not compared.
        if matches!(outcome, "none_ready" | "error")
            && let Some(last) = self
                .store
                .automation_logs()
                .ok()
                .and_then(|l| l.into_iter().next())
            && last.outcome == outcome
            && (last.reason == reason
                || (outcome == "none_ready"
                    && reason != "no_open_tasks"
                    && last.reason != "no_open_tasks"))
        {
            return;
        }
        let at = self.store.now().unwrap_or_default();
        let _ = self.store.append_automation_log(AutomationLogEntry {
            at,
            mode,
            task_id,
            task_title,
            reason: reason.to_owned(),
            outcome: outcome.to_owned(),
        });
    }

    fn emit(&self, notice: AutomationNotice) {
        let _ = self.notices.send(notice);
        (self.waker)();
    }
}
