//! The scheduler. One engine owns one project's runs, one active run at a time.
//!
//! Every change goes through `update`: load the run, apply the change, let
//! `advance` start whatever is ready, and save, all in one transaction. Jobs
//! are only started after it commits, so a failed update leaves the stored run
//! and the running agents agreeing. The stored run is the truth, so a crash
//! loses nothing but the agents that were running.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::agent;
use super::dynamic::{self, Instances};
use super::git::{is_safe_name, one_line, tree_name, worker_branch};
use super::report;
use super::{
    AgentFailure, AgentJob, AgentResult, Author, Backend, Command, Failure, Finished,
    MAX_LIMIT_EXTENSION, Msg, Notice, Outcome, PrChecksStatus, QuestionTarget, Remote, SyncOutcome,
    TestJob, TreeSpec, Vcs,
};
use crate::error::{Error, Result};
use crate::model::*;
use crate::store::{Store, actor};

mod actions;
mod denylist;
mod files;
mod graph;
mod launch;
mod queue;
mod results;
mod revision;
mod schedule;

pub(crate) use denylist::is_denied;
pub(super) use denylist::{file_name, normalize};
use graph::{
    add_usage, after_integration, author, blocked_node, budget_left, charge, checkpoint_worktrees,
    ci_failure_text, concurrency_limit, condition_rework_feedback, dependencies_done, feedback_for,
    findings_text, flow_node, has_downstream_checks_condition, has_downstream_review_condition,
    is_condition_agent, live, max_questions, node_actor, over, questions_available, spent,
    upstream_reports, writer_branches, writes,
};
pub(super) use graph::{downstream, upstream};
pub(super) use launch::{Continuation, Launch, execute};

/// The failure of a client stopped for going over its turns or tool calls.
const LIMIT: &str = "limit_exceeded";

/// Failures that come from what was asked and not from a bad moment: the report did not fit
/// (and the attempt was paid for), the client could not be started, found or trusted to be as
/// asked, or a command cannot run. A limit stop is here too, because a retry would throw
/// away the work the operator can still continue. They block the node at once, whatever its
/// failure action.
const DETERMINISTIC: [&str; 9] = [
    LIMIT,
    "invalid_report",
    "permission_not_enforceable",
    "client_missing",
    "client_unsafe",
    "client_mismatch",
    "command_unsupported",
    "command_missing",
    "command_denied",
];

/// Seconds a job gets past its timeout, or after it was told to stop, before
/// the engine stops waiting for the backend and treats it as gone.
const WATCHDOG_GRACE_SECONDS: u64 = 5;

/// Tries and the pause between them when a run's worktrees cannot be removed
/// yet, because a stopped process still holds a file.
const CLEANUP_TRIES: u32 = 5;
const CLEANUP_PAUSE: Duration = Duration::from_secs(2);
/// On shutdown, how long agents that were told to stop are given to end before their worktrees
/// are removed (a client whose working folder is a worktree holds it), and how long the removal
/// is waited for (Git may be busy for minutes). Whatever is left is removed when the project is
/// opened again, or when the run resumes or is cancelled.
const STOP_GRACE: Duration = Duration::from_secs(3);
const REMOVE_WAIT: Duration = Duration::from_secs(5);
const MAX_ANSWER_HISTORY: usize = 33;
const DECLINED: &str =
    "Choose a reasonable option yourself and state your assumptions in the report.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Agent,
    Tests,
    Integration,
    Remote,
    Push,
    PullRequest,
    CiWait,
    Merge,
    BaseSync,
    Action,
}

impl JobKind {
    /// What a job that did not report back is recorded as.
    fn failed(self, code: Failure) -> Outcome {
        match self {
            Self::Agent => Outcome::Agent(Err(code.into())),
            Self::Tests => Outcome::Tests(Err(code)),
            Self::Integration => Outcome::Integration(Err(code)),
            Self::Remote => Outcome::Remote(Err(code)),
            Self::Push => Outcome::Push(Err(code)),
            Self::PullRequest => Outcome::PullRequest(Err(code)),
            Self::CiWait => Outcome::CiWait(Err(code)),
            Self::Merge => Outcome::Merge(Err(code)),
            Self::BaseSync => Outcome::BaseSync(Err(code)),
            Self::Action => Outcome::Action(Err((String::new(), code))),
        }
    }
}

/// One job running on a worker thread.
struct Flight {
    vcs: Arc<dyn Vcs>,
    run_id: String,
    node_id: String,
    round: u32,
    instance: u32,
    dispatch: u32,
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    /// Backend clock second after which the job counts as lost.
    deadline: Option<u64>,
    /// The engine told it to stop and only waits for it to end. It still
    /// counts against the concurrency limit, because the process still exists.
    stopping: bool,
}

type Dispatch = (String, String, u32, u32);

impl Flight {
    fn dispatch_key(&self) -> Dispatch {
        (
            self.run_id.clone(),
            self.node_id.clone(),
            self.instance,
            self.dispatch,
        )
    }
}

/// A job decided on during an update. It starts only if the update commits.
struct Staged {
    flight: Flight,
    launch: Launch,
}

/// How an approval ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Approved,
    Rejected,
    Expired,
}

pub struct Engine {
    store: Store,
    backend: Arc<dyn Backend>,
    inbox: Sender<Msg>,
    notices: Sender<Notice>,
    flights: Vec<Flight>,
    /// Writers that may outlive their scheduler flight or bounded shutdown wait.
    workers: Vec<thread::JoinHandle<()>>,
    closing: Arc<AtomicBool>,
    late_agents: HashSet<Dispatch>,
    staged: Vec<Staged>,
    /// Live runs mapped to each run's own last monotonic clock second.
    active_runs: BTreeMap<String, u64>,
    /// Whether draining `run_queue` is currently paused (set on reopen with pending entries).
    queue_paused: bool,
    /// Path to `<config_dir>/saio.db` for admitting queued runs with pinned versions.
    app_db: Option<PathBuf>,
    /// Bumped each time a run goes live again, so a clean up that was already
    /// under way for its earlier stop knows it must leave the new worktrees alone.
    epochs: Arc<Mutex<HashMap<String, u64>>>,
    /// The pause between two tries to remove a run's worktrees.
    pub(super) cleanup_pause: Duration,
    /// Clean ups that ran to their end.
    pub(super) cleanups_done: Arc<AtomicUsize>,
    pub(super) stop_grace: Duration,
    pub(super) remove_wait: Duration,
    /// Agents started now get the project memory tool. The runner switches it.
    pub(super) memory: Arc<AtomicBool>,
    /// Shared ledger of files written by this runner so `FileWatch` ignores self-writes.
    pub(super) self_writes: super::triggers::SelfWriteLedger,
}

impl Engine {
    pub fn new(
        store: Store,
        backend: Arc<dyn Backend>,
        inbox: Sender<Msg>,
        notices: Sender<Notice>,
    ) -> Self {
        let queue_paused = store.queue_state().map(|s| s.paused).unwrap_or(false);
        Self {
            store,
            backend,
            inbox,
            notices,
            flights: Vec::new(),
            workers: Vec::new(),
            closing: Arc::default(),
            late_agents: HashSet::new(),
            staged: Vec::new(),
            active_runs: BTreeMap::new(),
            queue_paused,
            app_db: None,
            epochs: Arc::default(),
            cleanup_pause: CLEANUP_PAUSE,
            cleanups_done: Arc::default(),
            stop_grace: STOP_GRACE,
            remove_wait: REMOVE_WAIT,
            memory: Arc::new(AtomicBool::new(true)),
            self_writes: super::triggers::SelfWriteLedger::default(),
        }
    }

    pub fn set_app_db(&mut self, path: PathBuf) {
        self.app_db = Some(path);
    }

    /// Handles messages until shutdown. A quiet second counts as a tick, which
    /// is how expiring approvals, the runtime budget and lost jobs are noticed.
    pub fn run_loop(mut self, rx: Receiver<Msg>, closing: Arc<AtomicBool>) {
        self.closing = closing;
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.sweep();
            loop {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(Msg::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => {
                        break;
                    }
                    Ok(Msg::Command(_) | Msg::Resume(..))
                        if self.closing.load(Ordering::SeqCst) => {}
                    Ok(msg) => self.handle(msg),
                    Err(RecvTimeoutError::Timeout) => self.handle(Msg::Tick),
                }
            }
            self.shutdown_waiting(Some(&rx));
        }));
        // The project cannot release its lock until no writer remains, even after a panic.
        for flight in self.flights {
            flight.cancel.store(true, Ordering::SeqCst);
        }
        for worker in self.workers {
            let _ = worker.join();
        }
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    pub fn handle(&mut self, msg: Msg) {
        let result = match msg {
            Msg::Command(command) => self.command(command),
            Msg::Resume(id, _pending) => self.command(Command::Resume(id)),
            Msg::Finished(finished) => {
                let run_id = finished.run_id.clone();
                let res = self.finished(finished);
                if !self.closing.load(Ordering::SeqCst) {
                    let others: Vec<String> = self
                        .active_runs
                        .keys()
                        .filter(|id| id.as_str() != run_id)
                        .cloned()
                        .collect();
                    for other in others {
                        let _ = self.update(&other, |_, _| Ok(()));
                    }
                }
                res
            }
            Msg::Tick => self.tick(),
        };
        self.workers.retain(|worker| !worker.is_finished());
        if let Err(error) = result {
            let _ = self.notices.send(Notice::Failed(error));
        }
    }

    /// Removes what runs that were interrupted earlier left behind: the worktrees of a run
    /// that could not be removed when the window closed (a client still held one, or Git was
    /// busy) or that a crash left. A run that resumes meanwhile is left alone. Branches stay.
    fn sweep(&mut self) {
        let interrupted: Vec<_> = self
            .store
            .list_lenient::<Run>(crate::store::RUN)
            .map(|(runs, _)| runs)
            .unwrap_or_default()
            .into_iter()
            .filter(|run| run.status == RunStatus::Interrupted)
            .map(|run| {
                let keep = checkpoint_worktrees(&run);
                let epoch = self.epoch(&run.id);
                (run, epoch, keep)
            })
            .collect();
        if interrupted.is_empty() {
            return;
        }
        let (backend, shared) = (self.backend.clone(), self.epochs.clone());
        self.workers.push(thread::spawn(move || {
            for (run, epoch, keep) in interrupted {
                let current = || {
                    let map = shared.lock().unwrap_or_else(|e| e.into_inner());
                    map.get(&run.id).copied().unwrap_or(0) == epoch
                };
                if let Some(root) = backend.project_root()
                    && current()
                {
                    crate::run::workspace::remove_run_workspaces(root, &run.id, &keep);
                }
                backend
                    .vcs()
                    .remove_worktrees_except(&run.id, &keep, &current);
            }
        }));
    }

    /// Stops every agent and leaves the active run interrupted.
    fn shutdown(&mut self) {
        self.shutdown_waiting(None);
    }

    /// Stops every agent, gives them a bounded time to end (`inbox` is where they report),
    /// leaves the active run interrupted and removes its worktrees, waiting for that for a
    /// bounded time too. What is left is removed by the next `sweep`.
    pub(super) fn shutdown_waiting(&mut self, inbox: Option<&Receiver<Msg>>) {
        let mut running = HashSet::new();
        for flight in self.flights.drain(..) {
            running.insert(flight.dispatch_key());
            flight.cancel.store(true, Ordering::SeqCst);
        }
        self.staged.clear();
        self.active_runs.clear();
        if let Some(inbox) = inbox {
            let deadline = Instant::now() + self.stop_grace;
            while !running.is_empty() {
                let left = deadline.saturating_duration_since(Instant::now());
                match inbox.recv_timeout(left) {
                    Ok(Msg::Finished(done)) => {
                        let key = (
                            done.run_id.clone(),
                            done.node_id.clone(),
                            done.instance,
                            done.dispatch,
                        );
                        if running.remove(&key) {
                            let _ = self.keep_on_shutdown(&done);
                        } else if self.late_agents.remove(&key) {
                            let _ = self.charge_late(&done.run_id, &done.outcome);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        let ids = self.store.interrupt_runs().unwrap_or_default();
        if !ids.is_empty() {
            let backend = self.backend.clone();
            let list: Vec<_> = ids
                .iter()
                .filter_map(|id| self.store.run(id).ok())
                .map(|run| {
                    let keep = checkpoint_worktrees(&run);
                    (run.id, keep)
                })
                .collect();
            let (done, finished) = std::sync::mpsc::channel();
            self.workers.push(thread::spawn(move || {
                for (id, keep) in &list {
                    if let Some(root) = backend.project_root() {
                        crate::run::workspace::remove_run_workspaces(root, id, keep);
                    }
                    backend.vcs().remove_worktrees_except(id, keep, &|| true);
                }
                let _ = done.send(());
            }));
            let _ = finished.recv_timeout(self.remove_wait);
        }
        for id in ids {
            let _ = self.notices.send(Notice::Changed(id));
        }
    }

    /// Removes the worktrees of a run that ended or was interrupted, off the
    /// engine's thread. Branches stay. A process that is still stopping may hold
    /// a file, so it tries again a few times, and it stops trying as soon as the
    /// run is live again: its new worktrees are not for this clean up to remove.
    fn clean_up(&mut self, run_id: &str) {
        let epoch = self.epoch(run_id);
        let (backend, epochs, pause) = (
            self.backend.clone(),
            self.epochs.clone(),
            self.cleanup_pause,
        );
        let run_id = run_id.to_owned();
        let done = self.cleanups_done.clone();
        self.workers.push(thread::spawn(move || {
            let current = || {
                let map = epochs.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&run_id).copied().unwrap_or(0) == epoch
            };
            for attempt in 0..CLEANUP_TRIES {
                if attempt > 0 {
                    thread::sleep(pause);
                }
                if !current() {
                    break;
                }
                let ws_clean = backend.project_root().is_none_or(|root| {
                    crate::run::workspace::remove_run_workspaces(root, &run_id, &[])
                });
                let vcs_clean = backend.vcs().remove_worktrees(&run_id, &current);
                if ws_clean && vcs_clean {
                    break;
                }
            }
            done.fetch_add(1, Ordering::SeqCst);
        }));
    }

    fn epoch(&self, run_id: &str) -> u64 {
        let map = self.epochs.lock().unwrap_or_else(|e| e.into_inner());
        map.get(run_id).copied().unwrap_or(0)
    }

    /// The run is live again: a clean up for its earlier stop must give up.
    fn renew(&self, run_id: &str) {
        let mut map = self.epochs.lock().unwrap_or_else(|e| e.into_inner());
        *map.entry(run_id.to_owned()).or_insert(0) += 1;
    }

    // ---- Commands --------------------------------------------------------------

    fn command(&mut self, command: Command) -> Result<()> {
        let invalid = || Error::Validation("invalid_state");
        match command {
            Command::Begin(id) => self.update(&id, |me, run| {
                if run.status != RunStatus::Queued {
                    return Err(invalid());
                }
                run.status = RunStatus::Running;
                me.event(run, Actor::Operator, EventKind::RunStarted, None, None)
            }),
            Command::Resume(id) => self.update(&id, |me, run| {
                if run.status != RunStatus::Interrupted {
                    return Err(invalid());
                }
                // Inside the transaction: enforce both project and per-workflow concurrency limits.
                if !me.store.can_admit_run(&run.flow.id, Some(&run.id))? {
                    return Err(Error::Validation("run_active"));
                }
                run.status = RunStatus::Running;
                me.event(run, Actor::Operator, EventKind::RunResumed, None, None)
            }),
            Command::CancelQueued(queue_id) => {
                self.store.remove_queued_run(&queue_id)?;
                let _ = self.notices.send(Notice::QueueChanged);
                Ok(())
            }
            Command::ResumeQueue => {
                self.queue_paused = false;
                self.store.set_queue_state(&QueueState {
                    paused: false,
                    paused_reason: None,
                })?;
                let _ = self.notices.send(Notice::QueueChanged);
                self.try_drain_queue();
                Ok(())
            }
            #[cfg(test)]
            Command::PauseQueue => {
                self.queue_paused = true;
                self.store.set_queue_state(&QueueState {
                    paused: true,
                    paused_reason: Some("operator".into()),
                })?;
                let _ = self.notices.send(Notice::QueueChanged);
                Ok(())
            }
            #[cfg(test)]
            Command::DrainQueue => {
                self.try_drain_queue();
                Ok(())
            }
            Command::ResolveFileConflict {
                approval_id,
                resolution,
            } => self.resolve_file_conflict(&approval_id, resolution),
            #[cfg(test)]
            Command::DebugToggleBreakpoint { run, node } => self.update(&run, |_, r| {
                r.debug.enabled = true;
                if let Some(pos) = r.debug.breakpoints.iter().position(|b| b == &node) {
                    r.debug.breakpoints.remove(pos);
                } else {
                    r.debug.breakpoints.push(node);
                }
                Ok(())
            }),
            #[cfg(test)]
            Command::DebugSetSimulate { run, simulate } => self.update(&run, |_, r| {
                r.debug.enabled = true;
                r.debug.simulate_external = simulate;
                Ok(())
            }),
            Command::DebugSendRealOnce { run, node } => self.update(&run, |_, r| {
                if !live(r) {
                    return Err(invalid());
                }
                r.debug.enabled = true;
                r.debug.real_once_node = Some(node);
                Ok(())
            }),
            Command::DebugStepOver(run_id) => self.update(&run_id, |me, r| {
                if !live(r) {
                    return Err(invalid());
                }
                r.debug.enabled = true;
                r.debug.step_mode = true;
                if let Some(paused) = r.debug.paused_at_node.take()
                    && let Some(i) = r.node_index(&paused)
                {
                    r.debug.resume_node = Some(paused.clone());
                    r.nodes[i].status = NodeStatus::Ready;
                    r.nodes[i].failure = None;
                    let _ = me.event(
                        r,
                        Actor::Operator,
                        EventKind::NodeRetried,
                        Some(&paused),
                        None,
                    );
                }
                Ok(())
            }),
            Command::DebugContinue(run_id) => self.update(&run_id, |me, r| {
                if !live(r) {
                    return Err(invalid());
                }
                r.debug.step_mode = false;
                if let Some(paused) = r.debug.paused_at_node.take()
                    && let Some(i) = r.node_index(&paused)
                {
                    r.debug.resume_node = Some(paused.clone());
                    r.nodes[i].status = NodeStatus::Ready;
                    r.nodes[i].failure = None;
                    let _ = me.event(
                        r,
                        Actor::Operator,
                        EventKind::NodeRetried,
                        Some(&paused),
                        None,
                    );
                }
                Ok(())
            }),
            Command::Cancel(id) => self.update(&id, |me, run| {
                if !run.status.is_active() && run.status != RunStatus::Interrupted {
                    return Err(invalid());
                }
                me.stop_run(run, RunStatus::Cancelled, None, Actor::Operator)
            }),
            Command::Approve(id) => self.decide(&id, true),
            Command::Reject(id) => self.decide(&id, false),
            Command::RequestChanges {
                run,
                node,
                round,
                target,
                text,
            } => self.update(&run, |me, run| {
                me.request_changes(run, &node, round, &target, &text)
            }),
            Command::Retry { run, node } => self.update(&run, |me, run| {
                let i = run
                    .node_index(&node)
                    .filter(|&i| live(run) && run.nodes[i].status == NodeStatus::Blocked)
                    .ok_or_else(invalid)?;
                // A plan or a decision that could not be used is made again, so the planner
                // or orchestrator behind it starts over too. They ask for approval again if
                // they need one, and retries, budget and limits apply as for any start.
                for id in dynamic::sources_to_reset(run, &node) {
                    if let Some(j) = run.node_index(&id) {
                        me.withdraw_approvals(run, Some(&id))?;
                        run.nodes[j].reset_for_retry();
                        me.event(
                            run,
                            Actor::Operator,
                            EventKind::NodeRetried,
                            Some(&id),
                            None,
                        )?;
                    }
                }
                run.nodes[i].reset_for_retry();
                me.event(
                    run,
                    Actor::Operator,
                    EventKind::NodeRetried,
                    Some(&node),
                    None,
                )
            }),
            Command::ExtendLimit { run, node, by } => {
                self.update(&run, |me, run| me.extend_limit(run, &node, by))
            }
            Command::Skip { run, node } => self.update(&run, |me, run| {
                let i = blocked_node(run, &node)?;
                let awaits = run
                    .flow_node(&node)
                    .is_some_and(|n| n.on_failure.action == FailureAction::AwaitDecision);
                if !awaits {
                    return Err(invalid());
                }
                run.nodes[i].status = NodeStatus::Skipped;
                me.event(
                    run,
                    Actor::Operator,
                    EventKind::NodeSkipped,
                    Some(&node),
                    None,
                )
            }),
            Command::Answer {
                run,
                node,
                target,
                text,
            } => self.update(&run, |me, run| me.answer(run, &node, target, Some(&text))),
            Command::Decline { run, node, target } => {
                self.update(&run, |me, run| me.answer(run, &node, target, None))
            }
            Command::Shutdown => {
                self.shutdown();
                Ok(())
            }
        }
    }

    fn answer(
        &self,
        run: &mut Run,
        node: &str,
        target: QuestionTarget,
        text: Option<&str>,
    ) -> Result<()> {
        let invalid = || Error::Validation("invalid_state");
        let text = text.map(str::trim);
        if text.is_some_and(|text| text.is_empty() || text.chars().count() > report::MAX_ANSWER) {
            return Err(Error::Validation("invalid_answer"));
        }
        let i = run
            .node_index(node)
            .filter(|_| live(run))
            .ok_or_else(invalid)?;
        let unlimited = max_questions(run, node).is_none();
        let state = &mut run.nodes[i];
        let instance = state
            .agent_instances
            .get_mut(target.instance as usize)
            .filter(|instance| {
                state.round == target.round
                    && instance.question_id == target.question
                    && instance.status == InstanceStatus::AwaitingAnswer
                    && (unlimited || instance.history.len() < MAX_ANSWER_HISTORY)
            })
            .ok_or_else(invalid)?;
        let question = instance.question.take().ok_or_else(invalid)?;
        instance.history.push(AnsweredQuestion {
            question,
            answer: text.map_or_else(|| DECLINED.to_owned(), super::redact_answer),
            declined: text.is_none(),
        });
        let excess = instance.history.len().saturating_sub(MAX_ANSWER_HISTORY);
        instance.history.drain(..excess);
        instance.status = InstanceStatus::Answered;
        state.status = state.agent_status();
        let event = if text.is_some() {
            EventKind::QuestionAnswered
        } else {
            EventKind::QuestionDeclined
        };
        self.event(
            run,
            Actor::Operator,
            event,
            Some(node),
            Some(&(target.instance + 1).to_string()),
        )
    }

    /// Queues the instances a blocked node stopped at their limit to continue, as an
    /// answered question would, with `by` more turns and tool calls each.
    fn extend_limit(&self, run: &mut Run, node: &str, by: u32) -> Result<()> {
        let invalid = || Error::Validation("invalid_state");
        let i = blocked_node(run, node)?;
        let profile = flow_node(run, i)?.profile_id;
        let limits = run
            .profiles
            .iter()
            .find(|p| Some(&p.id) == profile.as_ref())
            .map(|p| p.limits.clone())
            .ok_or_else(invalid)?;
        let state = &mut run.nodes[i];
        if state.failure.as_deref() != Some(LIMIT) || !(1..=MAX_LIMIT_EXTENSION).contains(&by) {
            return Err(invalid());
        }
        let mut extended = 0;
        for instance in state
            .agent_instances
            .iter_mut()
            .filter(|a| a.stopped_at_limit)
        {
            // What it used beyond its limit is forgiven, so `by` is what it gets.
            let had = instance.extra_limit;
            let usage = &mut instance.usage;
            if let Some(turns) = limits.max_turns {
                usage.turns = usage.turns.min(turns.saturating_add(had));
            }
            if let Some(calls) = limits.max_tool_calls {
                usage.tool_calls = usage.tool_calls.min(calls.saturating_add(had));
            }
            instance.extra_limit = had.saturating_add(by);
            instance.status = InstanceStatus::Answered;
            extended += 1;
        }
        // A step stopped before work was kept has nothing to continue: only a retry.
        if extended == 0 {
            return Err(invalid());
        }
        state.finished = state.finished.saturating_sub(extended);
        state.failure = None;
        state.status = state.agent_status();
        self.event(
            run,
            Actor::Operator,
            EventKind::LimitExtended,
            Some(node),
            Some(&by.to_string()),
        )
    }

    fn decide(&mut self, approval_id: &str, approve: bool) -> Result<()> {
        let approval = self.store.approval(approval_id)?;
        if approval.status != ApprovalStatus::Pending {
            return Err(Error::Validation("approval_decided"));
        }
        let now = self.store.now()?;
        if approval.expires_at.as_ref().is_some_and(|at| *at <= now) {
            // The update expires it, exactly as a tick would.
            self.update(&approval.run_id, |_, _| Ok(()))?;
            return Err(Error::Validation("approval_expired"));
        }
        let run_id = approval.run_id.clone();
        self.update(&run_id, move |me, run| {
            if !live(run) {
                return Err(Error::Validation("invalid_state"));
            }
            let decision = if approve {
                Decision::Approved
            } else {
                Decision::Rejected
            };
            me.resolve(run, approval, decision)
        })
    }

    /// Once a second: look at every active run independently (expiry, runtime budget),
    /// give up on lost jobs, and admit the oldest eligible queued run if a slot is free.
    fn tick(&mut self) -> Result<()> {
        let mut first_err = Ok(());
        let ids: Vec<String> = self.active_runs.keys().cloned().collect();
        for id in ids {
            if let Err(err) = self.update(&id, |_, _| Ok(()))
                && first_err.is_ok()
            {
                first_err = Err(err);
            }
        }
        let reaped = self.reap();
        self.try_drain_queue();
        first_err.and(reaped)
    }

    /// The backend is meant to enforce timeouts and honor a stop. When it does
    /// not, a job past its deadline is reported as a `timeout`, or dropped when
    /// it was only being stopped, so a hung backend cannot wedge the run.
    fn reap(&mut self) -> Result<()> {
        let now = self.backend.seconds();
        // Jobs that were told to stop and never ended are given up on.
        self.flights.retain(|f| {
            let expired = f.stopping && f.deadline.is_some_and(|deadline| deadline <= now);
            if expired && f.kind == JobKind::Agent {
                self.late_agents.insert(f.dispatch_key());
            }
            !expired
        });
        let overdue: Vec<_> = self
            .flights
            .iter()
            .filter(|f| f.deadline.is_some_and(|deadline| deadline <= now))
            .map(|f| {
                (
                    f.run_id.clone(),
                    f.node_id.clone(),
                    f.round,
                    f.instance,
                    f.dispatch,
                    f.kind,
                )
            })
            .collect();
        let mut first_error = Ok(());
        for (run_id, node_id, round, instance, dispatch, kind) in overdue {
            for flight in &self.flights {
                if flight.run_id == run_id
                    && flight.node_id == node_id
                    && flight.round == round
                    && flight.instance == instance
                    && flight.dispatch == dispatch
                {
                    flight.cancel.store(true, Ordering::SeqCst);
                }
            }
            let late = (kind == JobKind::Agent)
                .then(|| (run_id.clone(), node_id.clone(), instance, dispatch));
            let result = self.finished(Finished {
                run_id,
                node_id,
                round,
                instance,
                dispatch,
                outcome: kind.failed("timeout"),
            });
            self.late_agents.extend(late);
            first_error = first_error.and(result);
        }
        first_error
    }

    fn finished(&mut self, done: Finished) -> Result<()> {
        let matches = |f: &Flight| {
            f.run_id == done.run_id
                && f.node_id == done.node_id
                && f.round == done.round
                && f.instance == done.instance
                && f.dispatch == done.dispatch
        };
        let Some(position) = self.flights.iter().position(matches) else {
            let key = (
                done.run_id.clone(),
                done.node_id,
                done.instance,
                done.dispatch,
            );
            if self.late_agents.remove(&key) {
                return self.charge_late(&done.run_id, &done.outcome);
            }
            return Ok(());
        };
        if self.flights[position].stopping {
            // It was told to stop and has now ended. Its result no longer changes the
            // run, but an effect that reached the outside is still written down.
            self.flights.remove(position);
            self.charge_late(&done.run_id, &done.outcome)?;
            let kind = match done.outcome {
                Outcome::Push(Ok(_)) => EventKind::BranchPushed,
                Outcome::PullRequest(Ok(())) => EventKind::PullRequestOpened,
                Outcome::Merge(Ok(())) => EventKind::PullRequestMerged,
                Outcome::BaseSync(Ok(SyncOutcome::Updated | SyncOutcome::AlreadyUpToDate)) => {
                    EventKind::BaseBranchSynced
                }
                _ => return Ok(()),
            };
            let node = Some(done.node_id.as_str());
            let detail = Some("after_stop");
            return self
                .store
                .add_event(&done.run_id, Actor::System, kind, node, detail);
        }
        let run_id = done.run_id.clone();
        let result = self.update(&run_id, move |me, run| {
            // One job ended. Its siblings, if any, share the same key.
            let ended = me.flights.iter().position(|f| {
                f.run_id == done.run_id
                    && f.node_id == done.node_id
                    && f.round == done.round
                    && f.instance == done.instance
                    && f.dispatch == done.dispatch
            });
            if let Some(ended) = ended {
                me.flights.remove(ended);
            }
            // What an agent spent counts whatever became of its node, or of the run.
            charge(run, &done.outcome);
            if !live(run) {
                return Ok(());
            }
            me.apply_outcome(run, done)
        });
        if result.is_err() {
            self.interrupt_after_failure(&run_id);
        }
        result
    }

    /// Loads a run, applies `change`, advances it and saves it, in one
    /// transaction. `change` may only refuse (a validation error) before it
    /// writes anything. Any other failure rolls back and interrupts the run, so
    /// it is never left half applied.
    fn update(
        &mut self,
        run_id: &str,
        change: impl FnOnce(&mut Self, &mut Run) -> Result<()>,
    ) -> Result<()> {
        let mut run = self.store.run(run_id)?;
        let before = run.clone();
        let now = self.backend.seconds();
        // Each active run tracks its own clock, counting seconds only while its own jobs run.
        let ran = self.flights.iter().any(|f| f.run_id == run.id);
        let elapsed = if ran {
            self.active_runs
                .get(&run.id)
                .map_or(0, |last| now.saturating_sub(*last))
        } else {
            0
        };

        self.staged.clear();
        self.store.begin()?;
        if let Err(error) = change(self, &mut run) {
            self.roll_back();
            if !matches!(error, Error::Validation(_) | Error::NotFound) {
                self.interrupt_after_failure(run_id);
            }
            return Err(error);
        }
        run.totals.runtime_seconds += elapsed;
        let saved = self.advance(&mut run).and_then(|()| {
            if run != before {
                run.updated_at = self.store.now()?;
                self.store.save_run(&run)?;
            }
            self.store.commit()
        });
        if let Err(error) = saved {
            self.roll_back();
            self.interrupt_after_failure(run_id);
            return Err(error);
        }

        if live(&run) && !live(&before) {
            self.renew(&run.id);
        }
        self.start_staged();
        if live(&run) {
            self.active_runs.insert(run.id.clone(), now);
        } else {
            self.active_runs.remove(&run.id);
        }
        if run != before {
            let _ = self.notices.send(Notice::Changed(run.id.clone()));
        }
        if over(run.status) && !over(before.status) {
            self.clean_up(&run.id);
            self.try_drain_queue();
        }
        Ok(())
    }

    fn roll_back(&mut self) {
        let _ = self.store.rollback();
        self.staged.clear();
    }

    /// An update failed in a way that may have lost part of what it decided.
    /// Stop the run's jobs and mark it interrupted, so the operator can resume it.
    fn interrupt_after_failure(&mut self, run_id: &str) {
        self.flights.retain(|f| {
            let ours = f.run_id == run_id;
            if ours {
                f.cancel.store(true, Ordering::SeqCst);
            }
            !ours
        });
        self.staged.clear();
        self.active_runs.remove(run_id);
        let _ = self.store.interrupt_run(run_id);
        if let Ok(run) = self.store.run(run_id) {
            let keep = checkpoint_worktrees(&run);
            if keep.is_empty() {
                self.clean_up(run_id);
            }
        }
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
    }

    /// Starts the jobs an update staged, now that it is saved.
    fn start_staged(&mut self) {
        for Staged { flight, launch } in std::mem::take(&mut self.staged) {
            if self.closing.load(Ordering::SeqCst) {
                break;
            }
            let (backend, inbox) = (self.backend.clone(), self.inbox.clone());
            let (run_id, node_id) = (flight.run_id.clone(), flight.node_id.clone());
            let (round, instance, dispatch) = (flight.round, flight.instance, flight.dispatch);
            let (kind, cancel) = (flight.kind, flight.cancel.clone());
            let vcs = flight.vcs.clone();
            self.flights.push(flight);
            self.workers.push(thread::spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    execute(&*backend, &*vcs, launch, &cancel)
                }))
                .unwrap_or_else(|_| kind.failed("crashed"));
                let _ = inbox.send(Msg::Finished(Finished {
                    run_id,
                    node_id,
                    round,
                    instance,
                    dispatch,
                    outcome,
                }));
            }));
        }
    }

    /// Jobs running and jobs about to start.
    fn jobs(&self) -> impl Iterator<Item = &Flight> {
        self.flights
            .iter()
            .chain(self.staged.iter().map(|s| &s.flight))
    }

    fn agent_jobs(&self) -> usize {
        self.jobs().filter(|f| f.kind == JobKind::Agent).count()
    }

    fn run_agent_jobs(&self, run_id: &str) -> usize {
        self.jobs()
            .filter(|f| f.kind == JobKind::Agent && f.run_id == run_id)
            .count()
    }

    fn stage(&mut self, flight: Flight, launch: Launch) {
        self.staged.push(Staged { flight, launch });
    }

    fn new_flight(
        &self,
        run: &Run,
        node_id: &str,
        (round, instance): (u32, u32),
        launch: &Launch,
        timeout_seconds: Option<u32>,
        cancel: Arc<AtomicBool>,
    ) -> Flight {
        Flight {
            vcs: self.backend.vcs_with_policy(&run.tool_policy),
            run_id: run.id.clone(),
            node_id: node_id.to_owned(),
            round,
            instance,
            dispatch: match launch {
                Launch::Agent { job, .. } => job.round,
                _ => round,
            },
            kind: launch.kind(),
            cancel,
            deadline: timeout_seconds.map(|seconds| {
                self.backend.seconds() + u64::from(seconds) + WATCHDOG_GRACE_SECONDS
            }),
            stopping: false,
        }
    }
}

#[cfg(test)]
impl Engine {
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Jobs started and not yet ended.
    pub fn in_flight(&self) -> usize {
        self.flights.len()
    }

    /// Jobs the engine asked to stop that have not ended yet.
    pub fn stopping(&self) -> usize {
        self.flights.iter().filter(|f| f.stopping).count()
    }
}
