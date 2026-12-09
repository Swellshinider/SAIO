//! The scheduler. One engine owns one project's runs, one active run at a time.
//!
//! Every change goes through `update`: load the run, apply the change, let
//! `advance` start whatever is ready, and save, all in one transaction. Jobs
//! are only started after it commits, so a failed update leaves the stored run
//! and the running agents agreeing. The stored run is the truth, so a crash
//! loses nothing but the agents that were running.

use std::collections::{HashMap, HashSet};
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
    MAX_LIMIT_EXTENSION, Msg, Notice, Outcome, QuestionTarget, Remote, TestJob, TreeSpec,
};
use crate::error::{Error, Result};
use crate::flow::PROJECT_CONCURRENCY_CAP;
use crate::model::*;
use crate::store::{Store, actor};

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
        }
    }
}

/// One job running on a worker thread.
struct Flight {
    run_id: String,
    node_id: String,
    round: u32,
    instance: u32,
    dispatch: u32,
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    /// Backend clock second after which the job counts as lost.
    deadline: u64,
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

/// What a worker thread does. Git work happens here, never in a transaction.
pub(super) enum Launch {
    /// A worktree, the agent, then a commit (a writer) or a discard (the rest).
    Agent {
        job: Box<AgentJob>,
        tree: TreeSpec,
        commit: Option<Author>,
        continuation: Option<Continuation>,
    },
    Tests {
        job: TestJob,
        tree: TreeSpec,
    },
    /// The run branch with the worker branches merged into it.
    Integration {
        tree: TreeSpec,
        base: String,
    },
    /// What the remote already has, before anything is pushed.
    Remote {
        branch: String,
        base: String,
    },
    Push {
        branch: String,
    },
    PullRequest {
        branch: String,
        title: String,
        body: String,
    },
}

pub(super) struct Continuation {
    checkpoint: Option<String>,
    prompt: String,
    reported_cost_usd: f64,
    interrupted: bool,
}

impl Launch {
    fn kind(&self) -> JobKind {
        match self {
            Self::Agent { .. } => JobKind::Agent,
            Self::Tests { .. } => JobKind::Tests,
            Self::Integration { .. } => JobKind::Integration,
            Self::Remote { .. } => JobKind::Remote,
            Self::Push { .. } => JobKind::Push,
            Self::PullRequest { .. } => JobKind::PullRequest,
        }
    }
}

/// Runs one job to its outcome.
pub(super) fn execute(backend: &dyn Backend, launch: Launch, cancel: &AtomicBool) -> Outcome {
    let vcs = backend.vcs();
    let moved = |base: &str| -> std::result::Result<bool, Failure> {
        Ok(!base.is_empty() && vcs.head()? != base)
    };
    let stopped = || cancel.load(Ordering::SeqCst);
    match launch {
        Launch::Agent {
            mut job,
            tree,
            commit,
            continuation,
        } => Outcome::Agent((|| -> std::result::Result<AgentResult, AgentFailure> {
            // A stop that came before this thread started leaves nothing behind.
            if stopped() {
                if let Some(continuation) = continuation.filter(|c| c.interrupted) {
                    return Err(AgentFailure {
                        checkpoint: continuation.checkpoint,
                        session: job.session.map(String::into_boxed_str),
                        .."cancelled".into()
                    });
                }
                return Err("cancelled".into());
            }
            let interrupted = continuation.as_ref().is_some_and(|c| c.interrupted);
            job.workdir = if interrupted {
                let checkpoint = continuation
                    .as_ref()
                    .and_then(|c| c.checkpoint.as_deref())
                    .ok_or("session_unavailable")?;
                vcs.resume_existing_worktree(&tree, checkpoint)
                    .map_err(|_| "session_unavailable")?
            } else if let Some(continuation) = &continuation {
                vcs.resume_worktree(&tree, continuation.checkpoint.as_deref())?
            } else {
                vcs.worktree(&tree)?
            };
            if job.recovery_checkpoint.is_some() {
                job.recovery_checkpoint = Some(vcs.checkpoint_worktree(&job.workdir)?);
            }
            let mut previous_cost_usd = 0.0;
            if let Some(continuation) = continuation {
                if job
                    .session
                    .as_deref()
                    .is_some_and(|id| backend.session_available(&job, id))
                {
                    job.prompt = continuation.prompt;
                    previous_cost_usd = continuation.reported_cost_usd;
                } else if interrupted {
                    return Err("session_unavailable".into());
                } else {
                    job.session = None;
                }
            }
            // The backend sees the stop signal at once, so once it is made it is called.
            let mut result = backend.run_agent(&job);
            if backend.cumulative_session_cost(&job) {
                match &mut result {
                    Ok(result) => {
                        result.reported_session_cost_usd =
                            cumulative_cost(&mut result.cost_usd, previous_cost_usd);
                    }
                    Err(failure) => {
                        failure.reported_session_cost_usd =
                            cumulative_cost(&mut failure.cost_usd, previous_cost_usd);
                    }
                }
            }
            // Commits a writer's work and says where to continue from.
            let keep = |dir: &std::path::Path| -> std::result::Result<String, Failure> {
                if let Some(author) = &commit {
                    let message = format!("saio: {} {}", tree.run_id, tree.name);
                    vcs.commit(dir, author, &message)?;
                }
                vcs.checkpoint_worktree(dir)
            };
            let mut result = match result {
                Ok(result) => result,
                Err(mut failure) => {
                    if matches!(
                        failure.code,
                        "session_interrupted" | "session_unavailable" | "cancelled"
                    ) && job.recovery_checkpoint.is_some()
                    {
                        failure.checkpoint = job.recovery_checkpoint.clone();
                    }
                    if failure.code == LIMIT && !stopped() {
                        match keep(&job.workdir) {
                            Ok(checkpoint) => failure.checkpoint = Some(checkpoint),
                            Err(code) => failure.code = code,
                        }
                    }
                    return Err(failure);
                }
            };
            if stopped() {
                return Err(AgentFailure {
                    code: "cancelled",
                    cost_usd: result.cost_usd,
                    tokens: result.tokens,
                    usage: result.usage,
                    checkpoint: job.recovery_checkpoint,
                    session: result.session.map(String::into_boxed_str),
                    reported_session_cost_usd: result.reported_session_cost_usd,
                });
            }
            let kept = if result.question.is_some() {
                keep(&job.workdir).map(|checkpoint| result.checkpoint = Some(checkpoint))
            } else if let Some(author) = &commit {
                let message = format!("saio: {} {}", tree.run_id, tree.name);
                vcs.commit(&job.workdir, author, &message)
            } else {
                vcs.discard(&job.workdir)
            };
            // What the agent spent counts even when keeping its work failed.
            kept.map_err(|code| AgentFailure {
                code,
                cost_usd: result.cost_usd,
                tokens: result.tokens,
                usage: result.usage,
                ..code.into()
            })?;
            Ok(result)
        })()),
        Launch::Tests { mut job, tree } => Outcome::Tests((|| {
            if stopped() {
                return Err("cancelled");
            }
            job.workdir = vcs.worktree(&tree)?;
            backend.run_tests(&job)
        })()),
        Launch::Integration { tree, base } => Outcome::Integration((|| {
            let drift = moved(&base)?;
            if stopped() {
                return Err("cancelled");
            }
            vcs.worktree(&tree)?;
            Ok(drift)
        })()),
        Launch::Remote { branch, base } => Outcome::Remote((|| {
            let drift = moved(&base)?;
            let pushed = vcs.remote_has(&branch)?;
            let pull_request = pushed && vcs.pull_request_exists(&branch)?;
            Ok(Remote {
                drift,
                pushed,
                pull_request,
            })
        })()),
        Launch::Push { branch } => Outcome::Push((|| {
            if stopped() {
                return Err("cancelled");
            }
            // Repeating it after an interruption must not push twice.
            if !vcs.remote_has(&branch)? {
                vcs.push(&branch)?;
            }
            Ok(())
        })()),
        Launch::PullRequest {
            branch,
            title,
            body,
        } => Outcome::PullRequest((|| {
            if stopped() {
                return Err("cancelled");
            }
            if !vcs.pull_request_exists(&branch)? {
                vcs.open_pull_request(&branch, &title, &body)?;
            }
            Ok(())
        })()),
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
    /// The run that is running or waiting for the operator.
    active: Option<String>,
    last_clock: u64,
    /// Bumped each time a run goes live again, so a clean up that was already
    /// under way for its earlier stop knows it must leave the new worktrees alone.
    epochs: Arc<Mutex<HashMap<String, u64>>>,
    /// The pause between two tries to remove a run's worktrees.
    pub(super) cleanup_pause: Duration,
    /// Clean ups that ran to their end.
    pub(super) cleanups_done: Arc<AtomicUsize>,
    pub(super) stop_grace: Duration,
    pub(super) remove_wait: Duration,
}

impl Engine {
    pub fn new(
        store: Store,
        backend: Arc<dyn Backend>,
        inbox: Sender<Msg>,
        notices: Sender<Notice>,
    ) -> Self {
        let last_clock = backend.seconds();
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
            active: None,
            last_clock,
            epochs: Arc::default(),
            cleanup_pause: CLEANUP_PAUSE,
            cleanups_done: Arc::default(),
            stop_grace: STOP_GRACE,
            remove_wait: REMOVE_WAIT,
        }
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
            Msg::Finished(finished) => self.finished(finished),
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
            .filter(|run| run.status == RunStatus::Interrupted || over(run.status))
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
                if run.status == RunStatus::Interrupted {
                    backend
                        .vcs()
                        .remove_worktrees_except(&run.id, &keep, &current);
                }
                backend.cleanup_sessions(&run, &current);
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
        self.active = None;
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
                if !current() || backend.vcs().remove_worktrees(&run_id, &current) {
                    break;
                }
            }
            done.fetch_add(1, Ordering::SeqCst);
        }));
    }

    fn clean_up_sessions(&mut self, run: Run) {
        let epoch = self.epoch(&run.id);
        let (backend, epochs) = (self.backend.clone(), self.epochs.clone());
        self.workers.push(thread::spawn(move || {
            backend.cleanup_sessions(&run, &|| {
                let map = epochs.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&run.id).copied().unwrap_or(0) == epoch
            });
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
                // Inside the transaction: a start on another connection may have committed a
                // queued run since the command was sent.
                if me
                    .store
                    .active_run()?
                    .is_some_and(|other| other.id != run.id)
                {
                    return Err(Error::Validation("run_active"));
                }
                run.status = RunStatus::Running;
                for node in &mut run.nodes {
                    let mut resumed = false;
                    for instance in &mut node.agent_instances {
                        if instance.status == InstanceStatus::AwaitingResume
                            && instance.session.is_some()
                            && instance.checkpoint.is_some()
                        {
                            instance.status = InstanceStatus::Answered;
                            resumed = true;
                        }
                    }
                    if resumed {
                        node.status = node.agent_status();
                    }
                }
                me.event(run, Actor::Operator, EventKind::RunResumed, None, None)
            }),
            Command::ResumeAgent {
                run,
                node,
                instance,
                dispatch,
            } => self.update(&run, |me, run| {
                let i = run
                    .node_index(&node)
                    .filter(|_| live(run))
                    .ok_or_else(invalid)?;
                let state = &mut run.nodes[i];
                let agent = state
                    .agent_instances
                    .get_mut(instance as usize)
                    .filter(|agent| {
                        agent.status == InstanceStatus::AwaitingResume
                            && agent.dispatch == dispatch
                            && agent.session.is_some()
                            && agent.checkpoint.is_some()
                    })
                    .ok_or_else(invalid)?;
                agent.status = InstanceStatus::Answered;
                state.status = state.agent_status();
                me.event(
                    run,
                    Actor::Operator,
                    EventKind::AgentResumed,
                    Some(&node),
                    Some(&(instance + 1).to_string()),
                )
            }),
            Command::Cancel(id) => self.update(&id, |me, run| {
                if !run.status.is_active() && run.status != RunStatus::Interrupted {
                    return Err(invalid());
                }
                me.stop_run(run, RunStatus::Cancelled, None, Actor::Operator)
            }),
            Command::Approve(id) => self.decide(&id, true),
            Command::Reject(id) => self.decide(&id, false),
            Command::Retry { run, node } => self.update(&run, |me, run| {
                let i = run
                    .node_index(&node)
                    .filter(|&i| {
                        live(run)
                            && (run.nodes[i].status == NodeStatus::Blocked
                                || run.nodes[i].can_restart_interrupted())
                    })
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
        let state = &mut run.nodes[i];
        let instance = state
            .agent_instances
            .get_mut(target.instance as usize)
            .filter(|instance| {
                state.round == target.round
                    && instance.question_id == target.question
                    && instance.status == InstanceStatus::AwaitingAnswer
                    && instance.history.len() < MAX_ANSWER_HISTORY
            })
            .ok_or_else(invalid)?;
        let question = instance.question.take().ok_or_else(invalid)?;
        instance.history.push(AnsweredQuestion {
            question,
            answer: text.map_or_else(|| DECLINED.to_owned(), super::redact_answer),
            declined: text.is_none(),
        });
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
            usage.turns = usage.turns.min(limits.max_turns.saturating_add(had));
            usage.tool_calls = usage
                .tool_calls
                .min(limits.max_tool_calls.saturating_add(had));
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

    /// Once a second: look at the active run (expiry, runtime budget), then
    /// give up on jobs the backend never ended.
    fn tick(&mut self) -> Result<()> {
        let looked = match self.active.clone() {
            Some(id) => self.update(&id, |_, _| Ok(())),
            None => Ok(()),
        };
        let reaped = self.reap();
        looked.and(reaped)
    }

    /// The backend is meant to enforce timeouts and honor a stop. When it does
    /// not, a job past its deadline is reported as a `timeout`, or dropped when
    /// it was only being stopped, so a hung backend cannot wedge the run.
    fn reap(&mut self) -> Result<()> {
        let now = self.backend.seconds();
        // Jobs that were told to stop and never ended are given up on.
        self.flights.retain(|f| {
            let expired = f.stopping && f.deadline <= now;
            if expired && f.kind == JobKind::Agent {
                self.late_agents.insert(f.dispatch_key());
            }
            !expired
        });
        let overdue: Vec<_> = self
            .flights
            .iter()
            .filter(|f| f.deadline <= now)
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
            if !self.jobs().any(|f| f.run_id == done.run_id)
                && let Ok(run) = self.store.run(&done.run_id)
                && over(run.status)
            {
                self.clean_up_sessions(run);
            }
            let kind = match done.outcome {
                Outcome::Push(Ok(())) => EventKind::BranchPushed,
                Outcome::PullRequest(Ok(())) => EventKind::PullRequestOpened,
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
        // A late result of another run must not touch the active run's clock.
        let ours = self.active.as_deref().is_none_or(|id| id == run.id);
        let ran = self.flights.iter().any(|f| f.run_id == run.id);
        let elapsed = if ours && ran {
            now.saturating_sub(self.last_clock)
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
        if ours {
            self.last_clock = now;
        }
        if live(&run) {
            self.active = Some(run.id.clone());
        } else if self.active.as_deref() == Some(run.id.as_str()) {
            self.active = None;
        }
        if run != before {
            let _ = self.notices.send(Notice::Changed(run.id.clone()));
        }
        if over(run.status) && !over(before.status) {
            self.clean_up(&run.id);
        }
        let sweep = if over(run.status) {
            !over(before.status) && !self.jobs().any(|job| job.run_id == run.id)
        } else {
            run.nodes.iter().zip(&before.nodes).any(|(node, old)| {
                node.status.satisfies_dependents() && !old.status.satisfies_dependents()
            })
        };
        if sweep {
            self.clean_up_sessions(run);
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
        if self.active.as_deref() == Some(run_id) {
            self.active = None;
        }
        let _ = self.store.interrupt_runs();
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
            self.flights.push(flight);
            self.workers.push(thread::spawn(move || {
                let outcome =
                    catch_unwind(AssertUnwindSafe(|| execute(&*backend, launch, &cancel)))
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

    fn stage(&mut self, flight: Flight, launch: Launch) {
        self.staged.push(Staged { flight, launch });
    }

    fn new_flight(
        &self,
        run: &Run,
        node_id: &str,
        (round, instance): (u32, u32),
        launch: &Launch,
        timeout_seconds: u32,
        cancel: Arc<AtomicBool>,
    ) -> Flight {
        Flight {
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
            deadline: self.backend.seconds() + u64::from(timeout_seconds) + WATCHDOG_GRACE_SECONDS,
            stopping: false,
        }
    }

    // ---- Scheduling ------------------------------------------------------------

    fn advance(&mut self, run: &mut Run) -> Result<()> {
        if !live(run) {
            return Ok(());
        }
        self.expire_approvals(run)?;
        self.check_budget(run)?;
        while live(run) {
            let mut progressed = false;
            for i in 0..run.nodes.len() {
                if run.nodes[i].status == NodeStatus::Pending && dependencies_done(run, i) {
                    run.nodes[i].status = NodeStatus::Ready;
                    progressed = true;
                }
            }
            for i in 0..run.nodes.len() {
                if !live(run) {
                    break;
                }
                progressed |= match run.nodes[i].status {
                    NodeStatus::Ready => self.start_node(run, i)?,
                    NodeStatus::Running
                    | NodeStatus::AwaitingAnswer
                    | NodeStatus::AwaitingResume
                        if !run.nodes[i].agent_instances.is_empty() =>
                    {
                        self.top_up(run, i)?
                    }
                    _ => false,
                };
            }
            if !progressed {
                break;
            }
        }
        self.check_run_limit(run)?;
        self.settle(run)
    }

    /// The run limit never stops an agent that is already running. It fails the
    /// run once nothing is running and an agent still waits for a run to spend.
    fn check_run_limit(&mut self, run: &mut Run) -> Result<()> {
        // An answered node is not held by the run limit: it continues a start already counted.
        let waiting = run.nodes.iter().any(|n| {
            n.status == NodeStatus::Ready
                || (n.status == NodeStatus::Running
                    && n.agent_instances
                        .iter()
                        .any(|a| a.status == InstanceStatus::Queued))
        });
        let pending_question = run.nodes.iter().any(|n| {
            matches!(
                n.status,
                NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume
            )
        });
        let idle = !self.jobs().any(|f| f.run_id == run.id);
        if live(run)
            && run.budget_approval.is_none()
            && run.totals.agent_runs >= run.budget.max_agent_runs
            && idle
            && waiting
            && !pending_question
        {
            return self.budget_exceeded(run);
        }
        Ok(())
    }

    /// Derives the run's status from its nodes and mirrors it on the task.
    fn settle(&mut self, run: &mut Run) -> Result<()> {
        if !live(run) {
            return Ok(());
        }
        let any = |status| run.nodes.iter().any(|n| n.status == status);
        let busy = self.jobs().any(|job| job.run_id == run.id && !job.stopping);
        let next = if busy {
            RunStatus::Running
        } else if run.nodes.iter().all(|n| n.status.satisfies_dependents()) {
            RunStatus::Succeeded
        } else if any(NodeStatus::AwaitingApproval)
            || any(NodeStatus::AwaitingAnswer)
            || any(NodeStatus::AwaitingResume)
            || any(NodeStatus::Blocked)
            || run.budget_approval.is_some()
        {
            RunStatus::AwaitingApproval
        } else {
            // Nothing runs and nothing can: a bug, never a wait.
            return self.stop_run(run, RunStatus::Failed, Some("stalled"), Actor::System);
        };
        let blocked = any(NodeStatus::Blocked);
        let previous = run.status;
        run.status = next;
        if next == RunStatus::Succeeded {
            // A budget hold raised for nodes that then did not need to start is moot.
            self.withdraw_approvals(run, None)?;
            run.budget_approval = None;
            run.finished_at = Some(self.store.now()?);
            self.event(run, Actor::System, EventKind::RunSucceeded, None, None)?;
        }
        if previous != next {
            let task_status = match next {
                RunStatus::Running => Some(TaskStatus::InProgress),
                RunStatus::AwaitingApproval if blocked => Some(TaskStatus::Blocked),
                _ => None,
            };
            if let Some(status) = task_status {
                // The task may have been deleted meanwhile. The run goes on without it.
                let _ = self.store.set_task_status(&run.task.id, status);
            }
        }
        Ok(())
    }

    fn start_node(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        let node = flow_node(run, i)?;
        if run.budget_approval.is_some() {
            return Ok(false);
        }
        if node.kind == NodeKind::HumanApproval {
            self.request_node_approval(run, i, ApprovalAction::Gate, node.config.expiry_hours)?;
            return Ok(true);
        }
        // What a dynamic node does is settled before it asks for anything: a node that is left
        // out or cannot start does not ask for an approval.
        if let Some(reason) = dynamic::left_out(run, &node) {
            run.nodes[i].status = NodeStatus::Skipped;
            run.nodes[i].skip_reason = Some(reason.to_owned());
            self.event(
                run,
                Actor::System,
                EventKind::NodeSkipped,
                Some(&node.id),
                Some(reason),
            )?;
            return Ok(true);
        }
        let mut count = 0;
        if node.kind == NodeKind::Agent {
            match dynamic::instances(run, &node) {
                Instances::Run(n) => count = n,
                Instances::Block(code) => {
                    self.block(run, i, code)?;
                    return Ok(true);
                }
            }
        }
        let executes = matches!(node.kind, NodeKind::Agent | NodeKind::TestPipeline);
        let manual = run.flow.settings.mode == FlowMode::Manual;
        if (node.approval_required || (executes && manual)) && !run.nodes[i].cleared {
            self.request_node_approval(
                run,
                i,
                ApprovalAction::StartNode,
                node.config.expiry_hours,
            )?;
            return Ok(true);
        }
        match node.kind {
            NodeKind::Join => self.succeed(run, i),
            NodeKind::DynamicFanout => {
                match dynamic::plan_items(run, &node) {
                    Ok(items) => {
                        run.nodes[i].items = items;
                        self.succeed(run, i)?;
                    }
                    Err(code) => self.block(run, i, code)?,
                }
                Ok(true)
            }
            NodeKind::OrchestratorDecision => {
                match dynamic::decision(run, &node) {
                    Ok(decision) => {
                        run.nodes[i].decision = Some(decision);
                        self.succeed(run, i)?;
                    }
                    Err(code) => self.block(run, i, code)?,
                }
                Ok(true)
            }
            NodeKind::TestPipeline => self.launch_tests(run, i, &node),
            NodeKind::Integration => self.launch_integration(run, i, &node),
            NodeKind::SourceControl => self.launch_remote(run, i, &node),
            NodeKind::Agent => {
                if self.agent_jobs() >= concurrency_limit(run)
                    || run.totals.agent_runs >= run.budget.max_agent_runs
                {
                    return Ok(false);
                }
                let state = &mut run.nodes[i];
                state.status = NodeStatus::Running;
                state.round += 1;
                state.dispatch = state.dispatch.saturating_add(1).max(state.round);
                state.agent_log_round = state.dispatch;
                state.cleared = false;
                state.approval_id = None;
                state.instances = count;
                state
                    .agent_instances
                    .resize(count as usize, AgentInstance::default());
                state.launched = 0;
                state.finished = 0;
                state.failure = None;
                state.verdict = None;
                state.reports.clear();
                self.event(
                    run,
                    Actor::System,
                    EventKind::NodeStarted,
                    Some(&node.id),
                    None,
                )?;
                self.top_up(run, i)?;
                Ok(true)
            }
            _ => Err(Error::Validation("node_not_runnable")),
        }
    }

    /// A node that ends the moment it starts: a join, or a fan-out or decision that read its
    /// upstream report.
    fn succeed(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        run.nodes[i].status = NodeStatus::Succeeded;
        let id = run.nodes[i].node_id.clone();
        let event = EventKind::NodeSucceeded;
        self.event(run, Actor::System, event, Some(&id), None)?;
        Ok(true)
    }

    /// Stages the instances of a running agent node that fit under the limits.
    fn top_up(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        let node = flow_node(run, i)?;
        let mut staged_any = false;
        while live(run)
            && run.budget_approval.is_none()
            && matches!(
                run.nodes[i].status,
                NodeStatus::Running | NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume
            )
        {
            let state = &run.nodes[i];
            let continuation = state
                .agent_instances
                .iter()
                .position(|a| a.status == InstanceStatus::Answered);
            let Some(index) = continuation.or_else(|| {
                state
                    .agent_instances
                    .iter()
                    .position(|a| a.status == InstanceStatus::Queued)
            }) else {
                break;
            };
            let on_node = self
                .jobs()
                .filter(|f| f.kind == JobKind::Agent && f.run_id == run.id && f.node_id == node.id)
                .count();
            let answered = continuation.is_some();
            if on_node >= node.spawn.concurrency_cap.max(1) as usize
                || self.agent_jobs() >= concurrency_limit(run)
                || (run.totals.agent_runs >= run.budget.max_agent_runs && !answered)
            {
                break;
            }
            let mut profile = run
                .profiles
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .cloned()
                .ok_or(Error::Validation("flow_invalid"))?;
            let cancel = Arc::new(AtomicBool::new(false));
            let run_budget = budget_left(run);
            let state = &mut run.nodes[i];
            let progress = &mut state.agent_instances[index];
            let interrupted = answered && progress.native_recovery && progress.session.is_some();
            let native_recovery = interrupted || self.backend.recovery_configured(&profile);
            if !answered {
                progress.budget_usd = run_budget;
            }
            let timeout_seconds = node
                .timeout_seconds
                .min(profile.limits.max_runtime_seconds)
                .saturating_sub(progress.usage.seconds);
            profile.limits.max_turns = profile
                .limits
                .max_turns
                .saturating_add(progress.extra_limit)
                .saturating_sub(progress.usage.turns);
            profile.limits.max_tool_calls = profile
                .limits
                .max_tool_calls
                .saturating_add(progress.extra_limit)
                .saturating_sub(progress.usage.tool_calls);
            let budget_left_usd = match (run_budget, progress.budget_usd) {
                (Some(current), Some(start)) => Some(current.min(start - progress.spent_usd)),
                (current, _) => current,
            };
            let failure = if timeout_seconds == 0 {
                Some("timeout")
            } else if profile.limits.max_turns == 0 {
                Some(LIMIT)
            } else if budget_left_usd.is_some_and(|usd| usd <= 0.0) {
                Some("budget_exceeded")
            } else {
                None
            };
            if let Some(code) = failure {
                if interrupted {
                    pause_instance(state, index, &code.into());
                } else {
                    self.finish_instance(run, i, index, Some(code))?;
                }
                staged_any = true;
                continue;
            }
            let instance = index as u32;
            let asking = profile.permissions.can_ask
                && progress.asked < report::MAX_QUESTIONS
                && progress.history.len() < MAX_ANSWER_HISTORY;
            let recover_work =
                answered || progress.checkpoint.is_some() || progress.resume_worktree;
            let continuation = recover_work.then(|| Continuation {
                checkpoint: progress.checkpoint.clone(),
                reported_cost_usd: progress.session_cost_usd,
                prompt: if interrupted {
                    agent::recovery_prompt(asking, profile.output_schema.trim())
                } else {
                    agent::answer_prompt(
                        progress
                            .history
                            .last()
                            .map_or("", |pair| pair.answer.as_str()),
                        asking,
                        profile.output_schema.trim(),
                    )
                },
                interrupted,
            });
            let history = progress.history.clone();
            let session = progress.session.clone();
            let stopped_at_limit = progress.stopped_at_limit;
            let round = state.round;
            let dispatch = if progress.started {
                state.dispatch = state.dispatch.saturating_add(1);
                state.dispatch
            } else {
                state.launched += 1;
                progress.started = true;
                state.agent_log_round
            };
            progress.status = InstanceStatus::Running;
            progress.resume_worktree = recover_work;
            progress.native_recovery = native_recovery;
            progress.resume_failure = None;
            progress.dispatch = dispatch;
            state.status = state.agent_status();
            let tree = TreeSpec {
                run_id: run.id.clone(),
                name: tree_name(&node.id, instance),
                branch: Some(worker_branch(&run.id, &node.id, instance)),
                // Later stages build on the run branch, the first on the base commit.
                start: if recover_work {
                    Some(worker_branch(&run.id, &node.id, instance))
                } else {
                    after_integration(run, &node.id).then(|| run.branch.clone())
                },
                base: run.base_commit.clone(),
                merge: Vec::new(),
            };
            let commit = writes(&profile, &node).then(|| author(&profile));
            // A plan item goes to its own instance, which is not shown the others, and an
            // agent that a decision reads is told what it may choose.
            let items = dynamic::items_of(run, &node);
            let item = items
                .get(instance as usize)
                .map(|i| (instance as usize + 1, items.len(), i));
            let options = dynamic::options_for(run, &node);
            let mut upstream = upstream_reports(run, &node.id);
            if item.is_some() {
                let hidden = dynamic::hidden_from_item(run, &node);
                upstream.retain(|(id, _)| !hidden.contains(id));
            }
            let resolved_skills = crate::skills::resolve_run_skills(&run.skills, &profile);
            let mut prompt = agent::prompt(
                &run.task,
                &profile,
                &upstream,
                &feedback_for(run, &node.id),
                &agent::Dynamic {
                    item,
                    options: &options,
                    nonce: None,
                    tools: assigned(&profile.permissions, &run.tool_policy).collect(),
                    asking,
                    skills: resolved_skills,
                },
            );
            agent::append_question_history(&mut prompt, &history);
            if stopped_at_limit {
                prompt.push_str(agent::LIMIT_NOTE);
            }
            let job = AgentJob {
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                instance,
                round: dispatch,
                workdir: PathBuf::new(),
                timeout_seconds,
                policy: run.tool_policy.clone(),
                prompt,
                budget_left_usd,
                profile,
                cancel: cancel.clone(),
                asking,
                session,
                recovery_checkpoint: native_recovery.then(String::new),
            };
            run.totals.agent_runs += 1;
            let launch = Launch::Agent {
                job: Box::new(job),
                tree,
                commit,
                continuation,
            };
            let key = (round, instance);
            let flight = self.new_flight(run, &node.id, key, &launch, timeout_seconds, cancel);
            self.stage(flight, launch);
            staged_any = true;
        }
        Ok(staged_any)
    }

    /// Starts a node that runs one job: a test pipeline, integration or source
    /// control. Returns the round its job reports under.
    fn begin_single(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<u32> {
        let state = &mut run.nodes[i];
        state.status = NodeStatus::Running;
        state.round += 1;
        state.cleared = false;
        state.approval_id = None;
        (state.instances, state.launched, state.finished) = (1, 1, 0);
        state.failure = None;
        state.verdict = None;
        state.reports.clear();
        let round = state.round;
        self.event(
            run,
            Actor::System,
            EventKind::NodeStarted,
            Some(&node.id),
            None,
        )?;
        Ok(round)
    }

    /// Stages the one job of a node that runs one.
    fn stage_single(&mut self, run: &Run, node: &FlowNode, round: u32, launch: Launch) {
        let cancel = Arc::new(AtomicBool::new(false));
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            node.timeout_seconds,
            cancel,
        );
        self.stage(flight, launch);
    }

    /// The run branch, built in its own worktree from the base commit with every
    /// upstream writer's branch merged in, in node order.
    fn launch_integration(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        let round = self.begin_single(run, i, node)?;
        let tree = TreeSpec {
            run_id: run.id.clone(),
            name: tree_name(&node.id, 0),
            branch: Some(run.branch.clone()),
            start: None,
            base: run.base_commit.clone(),
            merge: writer_branches(run, &node.id),
        };
        let base = run.base_commit.clone();
        self.stage_single(run, node, round, Launch::Integration { tree, base });
        Ok(true)
    }

    /// First look at the remote, so a push or pull request that already
    /// happened is not asked for again.
    fn launch_remote(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        let round = self.begin_single(run, i, node)?;
        let launch = Launch::Remote {
            branch: run.branch.clone(),
            base: run.base_commit.clone(),
        };
        self.stage_single(run, node, round, launch);
        Ok(true)
    }

    fn launch_tests(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        let round = self.begin_single(run, i, node)?;
        let denied = &run.tool_policy.denied_commands;
        if let Some(index) = node
            .config
            .commands
            .iter()
            .position(|c| is_denied(c, denied))
        {
            // The position, not the text: a command may carry a secret.
            self.event(
                run,
                Actor::System,
                EventKind::NodeFailed,
                Some(&node.id),
                Some(&index.to_string()),
            )?;
            self.block(run, i, "command_denied")?;
            return Ok(true);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let job = TestJob {
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            commands: node.config.commands.clone(),
            denied_commands: denied.clone(),
            workdir: PathBuf::new(),
            timeout_seconds: node.timeout_seconds,
            cancel: cancel.clone(),
        };
        // The tests run on the work they follow: the run branch when there is
        // one, with every upstream writer's branch merged in. They never commit.
        let tree = TreeSpec {
            run_id: run.id.clone(),
            name: tree_name(&node.id, 0),
            branch: None,
            start: after_integration(run, &node.id).then(|| run.branch.clone()),
            base: run.base_commit.clone(),
            merge: writer_branches(run, &node.id),
        };
        let launch = Launch::Tests { job, tree };
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            node.timeout_seconds,
            cancel,
        );
        self.stage(flight, launch);
        Ok(true)
    }

    // ---- Results ---------------------------------------------------------------

    /// An agent that was told to stop, in a run that has since ended, still spent what it spent.
    fn charge_late(&self, run_id: &str, outcome: &Outcome) -> Result<()> {
        if spent(outcome) == (0.0, 0) {
            return Ok(());
        }
        self.store.atomic(|store| {
            let mut run = store.run(run_id)?;
            charge(&mut run, outcome);
            store.save_run(&run)
        })?;
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
        Ok(())
    }

    fn keep_on_shutdown(&self, done: &Finished) -> Result<()> {
        self.store.atomic(|store| {
            let mut run = store.run(&done.run_id)?;
            charge(&mut run, &done.outcome);
            if let Outcome::Agent(Err(failure)) = &done.outcome
                && let Some(i) = run.node_index(&done.node_id)
                && run.nodes[i].round == done.round
                && let Some(agent) = run.nodes[i].agent_instances.get(done.instance as usize)
                && agent.native_recovery
                && agent.status == InstanceStatus::Running
                && agent.dispatch == done.dispatch
            {
                pause_instance(&mut run.nodes[i], done.instance as usize, failure);
            }
            store.save_run(&run)
        })
    }

    fn apply_outcome(&mut self, run: &mut Run, done: Finished) -> Result<()> {
        let Some(i) = run.node_index(&done.node_id) else {
            return Ok(());
        };
        let state = &run.nodes[i];
        if state.round != done.round
            || !matches!(
                state.status,
                NodeStatus::Running | NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume
            )
        {
            return Ok(());
        }
        let index = done.instance as usize;
        match done.outcome {
            Outcome::Agent(Ok(result)) if result.question.is_some() => {
                let state = &mut run.nodes[i];
                let instance = &mut state.agent_instances[index];
                if instance.asked >= report::MAX_QUESTIONS
                    || instance.history.len() >= MAX_ANSWER_HISTORY
                {
                    return self.finish_instance(run, i, index, Some("invalid_report"));
                }
                add_usage(instance, result.usage, result.cost_usd);
                instance.status = InstanceStatus::AwaitingAnswer;
                instance.question = result.question;
                instance.question_id = done.dispatch;
                instance.session = result.session;
                instance.session_cost_usd = result.reported_session_cost_usd.unwrap_or(0.0);
                instance.checkpoint = result.checkpoint;
                instance.asked += 1;
                state.status = NodeStatus::AwaitingAnswer;
                return self.event(
                    run,
                    Actor::Agent,
                    EventKind::QuestionAsked,
                    Some(&done.node_id),
                    Some(&(done.instance + 1).to_string()),
                );
            }
            Outcome::Agent(Ok(result)) => {
                let state = &mut run.nodes[i];
                add_usage(
                    &mut state.agent_instances[index],
                    result.usage,
                    result.cost_usd,
                );
                // One reviewer asking for changes is enough to ask for them.
                if result.verdict == Some(Verdict::ChangesRequested) || state.verdict.is_none() {
                    state.verdict = result.verdict.or(state.verdict);
                }
                state.reports.extend(result.report);
                return self.finish_instance(run, i, index, None);
            }
            Outcome::Agent(Err(failure)) => {
                if matches!(failure.code, "session_interrupted" | "session_unavailable")
                    || (run.nodes[i].agent_instances[index].native_recovery
                        && matches!(failure.code, "timeout" | "budget_exceeded"))
                {
                    pause_instance(&mut run.nodes[i], index, &failure);
                    return self.event(
                        run,
                        Actor::System,
                        EventKind::AgentPaused,
                        Some(&done.node_id),
                        Some(&(done.instance + 1).to_string()),
                    );
                }
                let instance = &mut run.nodes[i].agent_instances[index];
                add_usage(instance, failure.usage, failure.cost_usd);
                if failure.code == LIMIT {
                    instance.checkpoint = failure.checkpoint;
                }
                return self.finish_instance(run, i, index, Some(failure.code));
            }
            Outcome::Tests(Ok(result)) if result.passed => {
                run.nodes[i].reports.extend(result.report);
                run.nodes[i].finished += 1;
            }
            Outcome::Tests(Ok(result)) => {
                run.nodes[i].reports.extend(result.report);
                // A failing test is deterministic: never retried.
                self.event(
                    run,
                    Actor::Agent,
                    EventKind::NodeFailed,
                    Some(&done.node_id),
                    Some("tests_failed"),
                )?;
                return self.block(run, i, "tests_failed");
            }
            // The tests could not run at all (a timeout, a crash). That is the
            // runtime failing, not the tests, so the node's failure action applies.
            Outcome::Tests(Err(code))
            | Outcome::Integration(Err(code))
            | Outcome::Remote(Err(code))
            | Outcome::Push(Err(code))
            | Outcome::PullRequest(Err(code)) => {
                let state = &mut run.nodes[i];
                state.failure = Some(code.to_owned());
                state.finished += 1;
            }
            Outcome::Integration(Ok(drift)) => {
                if drift {
                    self.drift(run, &done.node_id, "integration")?;
                }
                run.nodes[i].finished += 1;
            }
            Outcome::Remote(Ok(remote)) => return self.after_remote(run, i, remote),
            Outcome::Push(Ok(())) => {
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::BranchPushed, node, None)?;
                // The pull request is its own action with its own approval.
                return self.ask(run, i, ApprovalAction::OpenPullRequest);
            }
            Outcome::PullRequest(Ok(())) => {
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::PullRequestOpened, node, None)?;
                run.nodes[i].finished += 1;
            }
        }
        // The node ends when its last instance does, so retries rerun it whole.
        if run.nodes[i].finished < run.nodes[i].instances {
            return Ok(());
        }
        if run.nodes[i].failure.is_some() {
            self.node_failed(run, i)
        } else {
            self.node_succeeded(run, i)
        }
    }

    fn finish_instance(
        &mut self,
        run: &mut Run,
        i: usize,
        index: usize,
        failure: Option<Failure>,
    ) -> Result<()> {
        let state = &mut run.nodes[i];
        let instance = &mut state.agent_instances[index];
        instance.status = InstanceStatus::Finished;
        instance.session = None;
        instance.native_recovery = false;
        instance.stopped_at_limit = failure == Some(LIMIT);
        if !instance.stopped_at_limit {
            instance.checkpoint = None;
        }
        if let Some(failure) = failure {
            // The first failure names the node's, but any other outranks a limit stop:
            // extending the limit would leave that one behind.
            if matches!(state.failure.as_deref(), None | Some(LIMIT)) {
                state.failure = Some(failure.to_owned());
            }
        }
        state.finished += 1;
        state.status = state.agent_status();
        if state.finished < state.instances {
            Ok(())
        } else if state.failure.is_some() {
            self.node_failed(run, i)
        } else {
            self.node_succeeded(run, i)
        }
    }

    fn node_succeeded(&mut self, run: &mut Run, i: usize) -> Result<()> {
        if run.nodes[i].verdict == Some(Verdict::ChangesRequested) {
            return self.rework(run, i);
        }
        run.nodes[i].status = NodeStatus::Succeeded;
        let id = run.nodes[i].node_id.clone();
        let by = node_actor(run, i);
        self.event(run, by, EventKind::NodeSucceeded, Some(&id), None)
    }

    /// The project's `HEAD` is not the base commit. Recorded, never fixed: the
    /// run works from the base commit and does not rebase.
    fn drift(&mut self, run: &Run, node_id: &str, at: &str) -> Result<()> {
        self.event(
            run,
            Actor::System,
            EventKind::Drift,
            Some(node_id),
            Some(at),
        )
    }

    /// What the source control step found on the remote decides what it asks.
    fn after_remote(&mut self, run: &mut Run, i: usize, remote: Remote) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        if remote.drift {
            self.drift(run, &id, "push")?;
        }
        for (done, what) in [
            (remote.pushed, "push"),
            (remote.pull_request, "pull_request"),
        ] {
            if done {
                let kind = EventKind::Reconciled;
                self.event(run, Actor::System, kind, Some(&id), Some(what))?;
            }
        }
        if !remote.pushed {
            self.ask(run, i, ApprovalAction::Push)
        } else if !remote.pull_request {
            self.ask(run, i, ApprovalAction::OpenPullRequest)
        } else {
            run.nodes[i].finished += 1;
            self.node_succeeded(run, i)
        }
    }

    /// Waits for the operator before an external effect. This is asked in every mode.
    fn ask(&mut self, run: &mut Run, i: usize, action: ApprovalAction) -> Result<()> {
        let expiry = flow_node(run, i)?.config.expiry_hours;
        self.request_node_approval(run, i, action, expiry)
    }

    /// The operator approved a push or a pull request: do just that.
    fn start_effect(&mut self, run: &mut Run, i: usize, action: ApprovalAction) -> Result<()> {
        let node = flow_node(run, i)?;
        let launch = match action {
            ApprovalAction::Push => Launch::Push {
                branch: run.branch.clone(),
            },
            _ => {
                let description: String = run.task.description.chars().take(4000).collect();
                Launch::PullRequest {
                    branch: run.branch.clone(),
                    title: run.task.title.clone(),
                    body: format!("{description}\n\nSAIO run {}", run.id),
                }
            }
        };
        run.nodes[i].status = NodeStatus::Running;
        let round = run.nodes[i].round;
        self.stage_single(run, &node, round, launch);
        Ok(())
    }

    fn node_failed(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let code = run.nodes[i].failure.clone().unwrap_or_default();
        let by = node_actor(run, i);
        self.event(run, by, EventKind::NodeFailed, Some(&id), Some(&code))?;
        let on_failure = flow_node(run, i)?.on_failure;
        // A failure that the same start would only repeat is not tried again.
        if on_failure.action == FailureAction::Retry
            && run.nodes[i].attempts < on_failure.max_retries
            && !DETERMINISTIC.contains(&code.as_str())
        {
            let attempts = run.nodes[i].attempts + 1;
            run.nodes[i].reset_for_retry();
            run.nodes[i].attempts = attempts;
            self.event(
                run,
                Actor::System,
                EventKind::NodeRetried,
                Some(&id),
                Some(&attempts.to_string()),
            )
        } else {
            self.block(run, i, &code)
        }
    }

    fn block(&mut self, run: &mut Run, i: usize, code: &str) -> Result<()> {
        run.nodes[i].status = NodeStatus::Blocked;
        run.nodes[i].failure = Some(code.to_owned());
        let id = run.nodes[i].node_id.clone();
        self.event(
            run,
            Actor::System,
            EventKind::NodeBlocked,
            Some(&id),
            Some(code),
        )
    }

    /// A reviewer asked for changes: send the run back along one of the node's
    /// rework edges that has loops left. Each loop starts its nodes fresh.
    fn rework(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let from_here: Vec<usize> = (0..run.flow.rework_edges.len())
            .filter(|&e| run.flow.rework_edges[e].from == id)
            .collect();
        if from_here.is_empty() {
            return self.block(run, i, "changes_requested");
        }
        let Some(&e) = from_here
            .iter()
            .find(|&&e| run.rework_loops[e] < run.flow.rework_edges[e].max_loops)
        else {
            return self.block(run, i, "rework_exhausted");
        };
        let edge = run.flow.rework_edges[e].clone();
        run.rework_loops[e] += 1;
        // What the reviewer asked for outlives the reset that follows, for the prompts of
        // the nodes that run again.
        let findings = findings_text(&run.nodes[i].reports);
        run.rework_notes.push(ReworkNote {
            from: id.clone(),
            to: edge.to.clone(),
            loop_number: run.rework_loops[e],
            findings,
        });
        let extra = run.rework_notes.len().saturating_sub(MAX_REWORK_NOTES);
        run.rework_notes.drain(..extra);
        for node_id in downstream(&run.flow.nodes, &edge.to) {
            if let Some(j) = run.node_index(&node_id) {
                self.cancel_flights(&run.id, Some(&node_id));
                self.withdraw_approvals(run, Some(&node_id))?;
                run.nodes[j].reset();
            }
        }
        let loops = run.rework_loops[e].to_string();
        self.event(
            run,
            Actor::System,
            EventKind::Rework,
            Some(&edge.to),
            Some(&loops),
        )
    }

    // ---- Approvals -------------------------------------------------------------

    fn request_node_approval(
        &mut self,
        run: &mut Run,
        i: usize,
        action: ApprovalAction,
        expiry_hours: Option<u32>,
    ) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let approval = self.new_approval(run, Some(&id), action, expiry_hours)?;
        run.nodes[i].status = NodeStatus::AwaitingApproval;
        run.nodes[i].approval_id = Some(approval);
        Ok(())
    }

    fn new_approval(
        &mut self,
        run: &Run,
        node_id: Option<&str>,
        action: ApprovalAction,
        expiry_hours: Option<u32>,
    ) -> Result<String> {
        let approval = Approval {
            id: self.store.new_id("ap")?,
            run_id: run.id.clone(),
            node_id: node_id.map(str::to_owned),
            action,
            branch: matches!(
                action,
                ApprovalAction::Push | ApprovalAction::OpenPullRequest
            )
            .then(|| run.branch.clone()),
            status: ApprovalStatus::Pending,
            requested_at: self.store.now()?,
            expires_at: expiry_hours
                .map(|h| self.store.now_plus_hours(h))
                .transpose()?,
            decided_at: None,
            decided_by: None,
        };
        self.store.save_approval(&approval)?;
        self.event(
            run,
            Actor::System,
            EventKind::ApprovalRequested,
            node_id,
            Some(action.key()),
        )?;
        Ok(approval.id)
    }

    /// Applies a decision once, and its effect on the node or the run.
    fn resolve(&mut self, run: &mut Run, mut approval: Approval, decision: Decision) -> Result<()> {
        let (status, kind, by) = match decision {
            Decision::Approved => (
                ApprovalStatus::Approved,
                EventKind::ApprovalApproved,
                Actor::Operator,
            ),
            Decision::Rejected => (
                ApprovalStatus::Rejected,
                EventKind::ApprovalRejected,
                Actor::Operator,
            ),
            Decision::Expired => (
                ApprovalStatus::Expired,
                EventKind::ApprovalExpired,
                Actor::System,
            ),
        };
        approval.status = status;
        approval.decided_at = Some(self.store.now()?);
        approval.decided_by = (by == Actor::Operator).then(actor);
        self.store.save_approval(&approval)?;
        self.event(run, by, kind, approval.node_id.as_deref(), None)?;

        let approved = decision == Decision::Approved;
        let reason = if approved {
            ""
        } else if decision == Decision::Expired {
            "approval_expired"
        } else {
            "approval_rejected"
        };
        if approval.action == ApprovalAction::Budget {
            run.budget_approval = None;
            if !approved {
                self.stop_run(
                    run,
                    RunStatus::Failed,
                    Some("budget_stopped"),
                    Actor::System,
                )?;
            }
            return Ok(());
        }
        let Some(i) = approval
            .node_id
            .as_deref()
            .and_then(|id| run.node_index(id))
        else {
            return Ok(());
        };
        if run.nodes[i].approval_id.as_deref() != Some(approval.id.as_str()) {
            return Ok(()); // the node moved on without it
        }
        run.nodes[i].approval_id = None;
        if !approved {
            return self.block(run, i, reason);
        }
        match approval.action {
            ApprovalAction::Gate => {
                run.nodes[i].status = NodeStatus::Succeeded;
                let id = run.nodes[i].node_id.clone();
                self.event(
                    run,
                    Actor::Operator,
                    EventKind::NodeSucceeded,
                    Some(&id),
                    None,
                )
            }
            ApprovalAction::Push | ApprovalAction::OpenPullRequest => {
                self.start_effect(run, i, approval.action)
            }
            _ => {
                run.nodes[i].cleared = true;
                run.nodes[i].status = NodeStatus::Ready;
                Ok(())
            }
        }
    }

    fn expire_approvals(&mut self, run: &mut Run) -> Result<()> {
        let now = self.store.now()?;
        for approval in self.store.approvals(&run.id)? {
            let due = approval.expires_at.as_ref().is_some_and(|at| *at <= now);
            if approval.status == ApprovalStatus::Pending && due {
                self.resolve(run, approval, Decision::Expired)?;
            }
        }
        Ok(())
    }

    fn withdraw_approvals(&mut self, run: &Run, node_id: Option<&str>) -> Result<()> {
        for mut approval in self.store.approvals(&run.id)? {
            let wanted = node_id.is_none() || approval.node_id.as_deref() == node_id;
            if approval.status == ApprovalStatus::Pending && wanted {
                approval.status = ApprovalStatus::Withdrawn;
                self.store.save_approval(&approval)?;
                self.event(
                    run,
                    Actor::System,
                    EventKind::ApprovalWithdrawn,
                    approval.node_id.as_deref(),
                    None,
                )?;
            }
        }
        Ok(())
    }

    // ---- Budget ----------------------------------------------------------------

    fn check_budget(&mut self, run: &mut Run) -> Result<()> {
        // A run with nothing left to start has nothing left to spend on.
        if run.nodes.iter().all(|n| n.status.satisfies_dependents()) {
            return Ok(());
        }
        let budget = &run.budget;
        let totals = &run.totals;
        let share = |used: f64, limit: f64| if limit > 0.0 { used / limit } else { 1.0 };
        // The flow's own budget can only tighten the project's.
        let cost_limit = budget.max_cost_per_task.min(run.flow.settings.budget_usd);
        let cost = share(totals.cost_usd, cost_limit);
        let tokens = share(totals.tokens as f64, budget.max_total_tokens as f64);
        let time = share(
            totals.runtime_seconds as f64,
            f64::from(budget.max_runtime_minutes) * 60.0,
        );
        let runs = share(
            f64::from(totals.agent_runs),
            f64::from(budget.max_agent_runs),
        );
        // The run count is a limit on starting an agent, see `check_run_limit`.
        if cost >= 1.0 || tokens >= 1.0 || time >= 1.0 {
            return self.budget_exceeded(run);
        }
        let threshold = f64::from(budget.warning_threshold_percent) / 100.0;
        let reached = [cost, tokens, time, runs].iter().any(|r| *r >= threshold);
        if run.budget_noticed || !reached {
            return Ok(());
        }
        run.budget_noticed = true;
        let action = run.budget.on_threshold;
        self.event(run, Actor::System, EventKind::BudgetWarning, None, None)?;
        match action {
            BudgetAction::Warn => Ok(()),
            BudgetAction::Stop => self.stop_run(
                run,
                RunStatus::Failed,
                Some("budget_stopped"),
                Actor::System,
            ),
            BudgetAction::PauseForApproval => {
                run.budget_approval =
                    Some(self.new_approval(run, None, ApprovalAction::Budget, None)?);
                Ok(())
            }
        }
    }

    fn budget_exceeded(&mut self, run: &mut Run) -> Result<()> {
        self.event(run, Actor::System, EventKind::BudgetExceeded, None, None)?;
        self.stop_run(
            run,
            RunStatus::Failed,
            Some("budget_exceeded"),
            Actor::System,
        )
    }

    // ---- Ending ----------------------------------------------------------------

    /// Ends a run as failed or cancelled. Running agents are stopped, open
    /// approvals withdrawn, and nodes that never finished are left out.
    fn stop_run(
        &mut self,
        run: &mut Run,
        status: RunStatus,
        cause: Option<&str>,
        by: Actor,
    ) -> Result<()> {
        self.cancel_flights(&run.id, None);
        self.withdraw_approvals(run, None)?;
        for node in &mut run.nodes {
            node.status = match node.status {
                NodeStatus::Running if status == RunStatus::Failed => NodeStatus::Failed,
                NodeStatus::Pending
                | NodeStatus::Ready
                | NodeStatus::Running
                | NodeStatus::AwaitingApproval
                | NodeStatus::AwaitingAnswer
                | NodeStatus::AwaitingResume => NodeStatus::Skipped,
                other => other,
            };
            node.approval_id = None;
        }
        run.budget_approval = None;
        run.status = status;
        run.cause = cause.map(str::to_owned);
        run.finished_at = Some(self.store.now()?);
        let kind = if status == RunStatus::Failed {
            EventKind::RunFailed
        } else {
            EventKind::RunCancelled
        };
        self.event(run, by, kind, None, cause)?;
        if status == RunStatus::Failed {
            let _ = self
                .store
                .set_task_status(&run.task.id, TaskStatus::Blocked);
        }
        Ok(())
    }

    /// Tells the jobs to stop. They stay listed until they end, or the watchdog
    /// gives up on them, so the concurrency limit sees the processes that exist.
    fn cancel_flights(&mut self, run_id: &str, node_id: Option<&str>) {
        let hit = |f: &Flight| f.run_id == run_id && node_id.is_none_or(|id| f.node_id == id);
        let deadline = self.backend.seconds() + WATCHDOG_GRACE_SECONDS;
        for flight in self.flights.iter_mut().filter(|f| hit(f)) {
            flight.cancel.store(true, Ordering::SeqCst);
            flight.stopping = true;
            flight.deadline = deadline;
        }
        self.staged.retain(|s| !hit(&s.flight));
    }

    fn event(
        &self,
        run: &Run,
        actor: Actor,
        kind: EventKind,
        node_id: Option<&str>,
        detail: Option<&str>,
    ) -> Result<()> {
        self.store.add_event(&run.id, actor, kind, node_id, detail)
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

/// What an agent job cost, finished or failed: a cost that is not a number counts as nothing.
fn spent(outcome: &Outcome) -> (f64, u64) {
    let (cost, tokens) = match outcome {
        Outcome::Agent(Ok(r)) => (r.cost_usd, r.tokens),
        Outcome::Agent(Err(f)) => (f.cost_usd, f.tokens),
        _ => (None, None),
    };
    let cost = cost.filter(|c| c.is_finite() && *c > 0.0);
    (cost.unwrap_or(0.0), tokens.unwrap_or(0))
}

fn charge(run: &mut Run, outcome: &Outcome) {
    let (cost, tokens) = spent(outcome);
    run.totals.cost_usd += cost;
    run.totals.tokens += tokens;
}

fn cumulative_cost(reported: &mut Option<f64>, previous: f64) -> Option<f64> {
    let total = reported.filter(|total| total.is_finite() && *total >= previous);
    *reported = total.map(|total| total - previous);
    Some(total.unwrap_or(previous))
}

fn add_usage(instance: &mut AgentInstance, usage: AgentUsage, cost: Option<f64>) {
    instance.usage.turns = instance.usage.turns.saturating_add(usage.turns);
    instance.usage.tool_calls = instance.usage.tool_calls.saturating_add(usage.tool_calls);
    instance.usage.seconds = instance.usage.seconds.saturating_add(usage.seconds);
    instance.spent_usd += cost
        .filter(|cost| cost.is_finite() && *cost > 0.0)
        .unwrap_or(0.0);
}

fn pause_instance(state: &mut NodeState, index: usize, failure: &AgentFailure) {
    let agent = &mut state.agent_instances[index];
    add_usage(agent, failure.usage, failure.cost_usd);
    agent.checkpoint = failure
        .checkpoint
        .clone()
        .or_else(|| agent.checkpoint.take());
    agent.session = failure
        .session
        .as_deref()
        .filter(|_| agent.checkpoint.is_some())
        .map(str::to_owned);
    agent.resume_failure = (!matches!(
        failure.code,
        "cancelled" | "session_interrupted" | "session_unavailable"
    ))
    .then(|| failure.code.to_owned());
    if let Some(cost) = failure.reported_session_cost_usd {
        agent.session_cost_usd = cost;
    }
    agent.native_recovery = true;
    agent.resume_worktree = true;
    agent.status = InstanceStatus::AwaitingResume;
    state.status = state.agent_status();
}

fn checkpoint_worktrees(run: &Run) -> Vec<String> {
    run.nodes
        .iter()
        .flat_map(|node| {
            node.agent_instances
                .iter()
                .enumerate()
                .filter(|(_, instance)| instance.checkpoint.is_some() || instance.native_recovery)
                .map(|(index, _)| tree_name(&node.node_id, index as u32))
        })
        .collect()
}

fn live(run: &Run) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
}

/// The run ended for good.
fn over(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
    )
}

/// Who a node's transitions are recorded as: the runner for its own steps.
fn node_actor(run: &Run, i: usize) -> Actor {
    match run.flow_node(&run.nodes[i].node_id).map(|n| n.kind) {
        Some(NodeKind::Integration | NodeKind::SourceControl) => Actor::System,
        _ => Actor::Agent,
    }
}

/// Every node `id` waits for, directly or not, in flow order.
fn ancestors<'a>(run: &'a Run, id: &str) -> Vec<&'a FlowNode> {
    let mut found = upstream(&run.flow.nodes, id);
    found.retain(|node| node.id != id);
    found
}

/// `from` and the nodes it depends on, directly or not.
pub(super) fn upstream<'a>(nodes: &'a [FlowNode], from: &str) -> Vec<&'a FlowNode> {
    let mut wanted = vec![from.to_owned()];
    loop {
        let before = wanted.len();
        let deps: Vec<&String> = nodes
            .iter()
            .filter(|n| wanted.contains(&n.id))
            .flat_map(|n| &n.depends_on)
            .collect();
        let new: Vec<String> = deps
            .into_iter()
            .filter(|d| !wanted.contains(*d))
            .cloned()
            .collect();
        wanted.extend(new);
        if wanted.len() == before {
            return nodes.iter().filter(|n| wanted.contains(&n.id)).collect();
        }
    }
}

/// The reports of the steps `id` comes after, in flow order, for its prompt.
fn upstream_reports(run: &Run, id: &str) -> Vec<(String, Vec<String>)> {
    ancestors(run, id)
        .iter()
        .filter_map(|node| {
            let reports = &run.node(&node.id)?.reports;
            (!reports.is_empty()).then(|| (node.id.clone(), reports.clone()))
        })
        .collect()
}

/// What reviewers asked for at earlier reworks that concerns `id`, newest first: the
/// notes whose rework target `id` is, or comes after.
fn feedback_for(run: &Run, id: &str) -> Vec<(String, u32, String)> {
    run.rework_notes
        .iter()
        .rev()
        .filter(|note| {
            downstream(&run.flow.nodes, &note.to)
                .iter()
                .any(|n| n == id)
        })
        .map(|note| (note.from.clone(), note.loop_number, note.findings.clone()))
        .collect()
}

/// The findings of a reviewer's reports as lines of `path: message`, bounded in count and
/// size. A report that is not a review report is kept as text, cut short.
fn findings_text(reports: &[String]) -> String {
    const MAX_FINDINGS: usize = 30;
    let mut lines: Vec<String> = Vec::new();
    for text in reports {
        match report::validate(report::REVIEW, text) {
            Ok(report::Report::Review(review)) => {
                for finding in review.findings {
                    let message = one_line(&finding.message, 600);
                    let path = one_line(&finding.path, 200);
                    lines.push(if path.is_empty() {
                        message
                    } else {
                        format!("{path}: {message}")
                    });
                }
            }
            _ => lines.push(one_line(text, 600)),
        }
    }
    lines.truncate(MAX_FINDINGS);
    if lines.is_empty() {
        return "(the reviewer gave no findings)".into();
    }
    let mut text = String::new();
    for line in lines {
        if text.len() + line.len() + 1 > MAX_NOTE_BYTES {
            text.push_str("(more findings were left out)");
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    text.trim_end().to_owned()
}

/// What the run may still spend, when it is above nothing: the cap of a client
/// that can limit its own cost.
fn budget_left(run: &Run) -> Option<f64> {
    let limit = run
        .budget
        .max_cost_per_task
        .min(run.flow.settings.budget_usd);
    let left = limit - run.totals.cost_usd;
    (left.is_finite() && left > 0.0).then_some(left)
}

/// An integration comes before this node, so the run branch exists for it.
fn after_integration(run: &Run, id: &str) -> bool {
    ancestors(run, id)
        .iter()
        .any(|n| n.kind == NodeKind::Integration)
}

/// A writer's changes are kept. A read-only role's are discarded, unless the
/// node confirms that it may write.
fn writes(profile: &AgentProfile, node: &FlowNode) -> bool {
    let files = &profile.permissions.filesystem;
    let read_only_role = READ_ONLY_ROLES.contains(&profile.role.as_str());
    (files.write || files.delete) && (!read_only_role || node.write_override)
}

/// The profile's name as author, with an address that cannot be a real one.
fn author(profile: &AgentProfile) -> Author {
    let name = one_line(&profile.name, 100).replace(['<', '>'], "");
    let local = if is_safe_name(&profile.id) {
        profile.id.as_str()
    } else {
        "agent"
    };
    Author {
        name: if name.is_empty() {
            local.to_owned()
        } else {
            name
        },
        email: format!("{local}@saio.invalid"),
    }
}

/// Branches of the writing instances upstream of `id`, in flow order.
fn writer_branches(run: &Run, id: &str) -> Vec<String> {
    let mut branches = Vec::new();
    for node in ancestors(run, id) {
        let profile = run
            .profiles
            .iter()
            .find(|p| Some(&p.id) == node.profile_id.as_ref());
        let writer = node.kind == NodeKind::Agent && profile.is_some_and(|p| writes(p, node));
        let instances = run.node(&node.id).map_or(0, |n| n.instances);
        if writer {
            branches.extend((0..instances).map(|n| worker_branch(&run.id, &node.id, n)));
        }
    }
    branches
}

fn flow_node(run: &Run, i: usize) -> Result<FlowNode> {
    run.flow_node(&run.nodes[i].node_id)
        .cloned()
        .ok_or(Error::Validation("flow_invalid"))
}

/// Most agents at once: the flow's limit, never above the project's.
fn concurrency_limit(run: &Run) -> usize {
    run.flow
        .settings
        .max_concurrency
        .min(PROJECT_CONCURRENCY_CAP) as usize
}

/// Every dependency is done or left out. A dependency that is not in the flow cannot block.
fn dependencies_done(run: &Run, i: usize) -> bool {
    run.flow_node(&run.nodes[i].node_id).is_some_and(|node| {
        node.depends_on
            .iter()
            .all(|id| run.node(id).is_none_or(|n| n.status.satisfies_dependents()))
    })
}

fn blocked_node(run: &Run, node_id: &str) -> Result<usize> {
    match run.node_index(node_id) {
        Some(i) if live(run) && run.nodes[i].status == NodeStatus::Blocked => Ok(i),
        _ => Err(Error::Validation("invalid_state")),
    }
}

/// `from` and every node that depends on it, directly or not.
fn downstream(nodes: &[FlowNode], from: &str) -> Vec<String> {
    let mut found = vec![from.to_owned()];
    loop {
        let before = found.len();
        for node in nodes {
            let after = node.depends_on.iter().any(|d| found.contains(d));
            if after && !found.contains(&node.id) {
                found.push(node.id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Words that run another command without changing which one it is.
const WRAPPERS: [&str; 7] = ["env", "command", "exec", "nohup", "time", "nice", "builtin"];

/// Whether `command` runs something the tool policy denies.
///
/// The command is split at `;`, `&`, `|` and newlines. In each part, leading
/// `NAME=value` words and wrappers such as `env` are skipped, the program is
/// reduced to its file name, and quotes and extra spaces are removed. A part is
/// denied when it equals an entry, continues it after a space, or starts with an
/// entry that ends in `*` (`sudo *` matches `sudo ls` and `sudo`). Command or
/// process substitution hides what runs, so with a policy in force it is denied.
// ponytail: this is text matching, not a shell parser, and a determined author can
// still disguise a command (`su\do`, an alias, a script that calls it). Real
// isolation is the client's sandbox in phase 4; this stops a workflow from asking
// for what the policy forbids in plain words.
pub(crate) fn is_denied(command: &str, denied: &[String]) -> bool {
    if denied.is_empty() {
        return false;
    }
    if ["$(", "`", "<(", ">("].iter().any(|s| command.contains(s)) {
        return true;
    }
    command
        .split([';', '&', '|', '\n', '\r'])
        .map(normalize)
        .filter(|part| !part.is_empty())
        .any(|part| {
            denied
                .iter()
                .any(|entry| matches_entry(&part, &entry_form(entry)))
        })
}

/// A policy entry the way `normalize` writes a command: the program by its plain name, and
/// everything lower case, with single spaces.
fn entry_form(entry: &str) -> String {
    let mut words = entry.split_whitespace();
    let mut out = words.next().map(file_name).unwrap_or_default();
    for word in words {
        out.push(' ');
        out.push_str(&word.to_lowercase());
    }
    out
}

pub(super) fn normalize(part: &str) -> String {
    let text: String = part.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
    let mut words = text.split_whitespace().peekable();
    let mut wrapped = false;
    while let Some(word) = words.peek() {
        let assignment = word.contains('=') && !word.starts_with('-');
        let wrapper = WRAPPERS.contains(&file_name(word).as_str());
        if wrapper {
            wrapped = true;
        }
        if assignment || wrapper || (wrapped && word.starts_with('-')) {
            words.next();
        } else {
            break;
        }
    }
    let mut out = String::new();
    for (position, word) in words.enumerate() {
        if position == 0 {
            out.push_str(&file_name(word));
        } else {
            out.push(' ');
            out.push_str(&word.to_lowercase());
        }
    }
    out
}

/// The program a word names, as the policy compares it: the last path segment in lower
/// case, without trailing dots and spaces (Windows ignores them) and without `.exe`, `.cmd`,
/// `.bat` or `.com`, which it also runs without being asked for. This is done on every
/// platform, so a policy fails closed wherever it is read.
pub(super) fn file_name(word: &str) -> String {
    let mut name = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .to_lowercase();
    loop {
        let before = name.len();
        name = name.trim_end_matches(['.', ' ']).to_owned();
        for extension in [".exe", ".cmd", ".bat", ".com"] {
            if let Some(stem) = name.strip_suffix(extension) {
                name = stem.to_owned();
            }
        }
        if name.len() == before {
            return name;
        }
    }
}

fn matches_entry(command: &str, entry: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(prefix) => command.starts_with(prefix) || command == prefix.trim_end(),
        None => {
            command == entry
                || command.strip_prefix(entry).is_some_and(|rest| {
                    // `rm -rf /` also forbids `rm -rf /*` and `rm -rf //`, not `rm -rf /tmp/x`.
                    rest.starts_with(' ') || (entry.ends_with('/') && rest.starts_with(['*', '/']))
                })
        }
    }
}
