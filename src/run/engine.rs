//! The scheduler. One engine owns one project's runs, one active run at a time.
//!
//! Every change goes through `update`: load the run, apply the change, let
//! `advance` start whatever is ready, and save, all in one transaction. Jobs
//! are only started after it commits, so a failed update leaves the stored run
//! and the running agents agreeing. The stored run is the truth, so a crash
//! loses nothing but the agents that were running.

use std::collections::HashMap;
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
    AgentFailure, AgentJob, AgentResult, Author, Backend, Command, Failure, Finished, Msg, Notice,
    Outcome, Remote, TestJob, TreeSpec,
};
use crate::error::{Error, Result};
use crate::flow::PROJECT_CONCURRENCY_CAP;
use crate::model::*;
use crate::store::{Store, actor};

/// Failures that come from what was asked and not from a bad moment: the report did not fit
/// (and the attempt was paid for), the client could not be started, found or trusted to be as
/// asked, or a command cannot run. They block the node at once, whatever its failure action.
const DETERMINISTIC: [&str; 8] = [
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
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    /// Backend clock second after which the job counts as lost.
    deadline: u64,
    /// The engine told it to stop and only waits for it to end. It still
    /// counts against the concurrency limit, because the process still exists.
    stopping: bool,
}

/// What a worker thread does. Git work happens here, never in a transaction.
pub(super) enum Launch {
    /// A worktree, the agent, then a commit (a writer) or a discard (the rest).
    Agent {
        job: Box<AgentJob>,
        tree: TreeSpec,
        commit: Option<Author>,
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
        } => Outcome::Agent((|| -> std::result::Result<AgentResult, AgentFailure> {
            // A stop that came before this thread started leaves nothing behind.
            if stopped() {
                return Err("cancelled".into());
            }
            job.workdir = vcs.worktree(&tree)?;
            // The backend sees the stop signal at once, so once it is made it is called.
            let result = backend.run_agent(&job)?;
            let kept = match commit {
                Some(author) => {
                    let message = format!("saio: {} {}", tree.run_id, tree.name);
                    vcs.commit(&job.workdir, &author, &message)
                }
                None => vcs.discard(&job.workdir),
            };
            // What the agent spent counts even when keeping its work failed.
            kept.map_err(|code| AgentFailure {
                code,
                cost_usd: result.cost_usd,
                tokens: result.tokens,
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
    pub fn run_loop(mut self, rx: Receiver<Msg>) {
        self.sweep();
        loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Msg::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => self.handle(Msg::Tick),
            }
        }
        self.shutdown_waiting(Some(&rx));
    }

    pub fn handle(&mut self, msg: Msg) {
        let result = match msg {
            Msg::Command(command) => self.command(command),
            Msg::Finished(finished) => self.finished(finished),
            Msg::Tick => self.tick(),
        };
        if let Err(error) = result {
            let _ = self.notices.send(Notice::Failed(error));
        }
    }

    /// Removes what runs that were interrupted earlier left behind: the worktrees of a run
    /// that could not be removed when the window closed (a client still held one, or Git was
    /// busy) or that a crash left. A run that resumes meanwhile is left alone. Branches stay.
    fn sweep(&mut self) {
        let ids: Vec<String> = self
            .store
            .list_lenient::<Run>(crate::store::RUN)
            .map(|(runs, _)| runs)
            .unwrap_or_default()
            .into_iter()
            .filter(|run| run.status == RunStatus::Interrupted)
            .map(|run| run.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let epochs: Vec<(String, u64)> =
            ids.iter().map(|id| (id.clone(), self.epoch(id))).collect();
        let (backend, shared) = (self.backend.clone(), self.epochs.clone());
        thread::spawn(move || {
            for (id, epoch) in epochs {
                let current = || {
                    let map = shared.lock().unwrap_or_else(|e| e.into_inner());
                    map.get(&id).copied().unwrap_or(0) == epoch
                };
                backend.vcs().remove_worktrees(&id, &current);
            }
        });
    }

    /// Stops every agent and leaves the active run interrupted.
    fn shutdown(&mut self) {
        self.shutdown_waiting(None);
    }

    /// Stops every agent, gives them a bounded time to end (`inbox` is where they report),
    /// leaves the active run interrupted and removes its worktrees, waiting for that for a
    /// bounded time too. What is left is removed by the next `sweep`.
    pub(super) fn shutdown_waiting(&mut self, inbox: Option<&Receiver<Msg>>) {
        let mut running = self.flights.len();
        for flight in self.flights.drain(..) {
            flight.cancel.store(true, Ordering::SeqCst);
        }
        self.staged.clear();
        self.active = None;
        if let Some(inbox) = inbox {
            let deadline = Instant::now() + self.stop_grace;
            while running > 0 {
                let left = deadline.saturating_duration_since(Instant::now());
                match inbox.recv_timeout(left) {
                    Ok(Msg::Finished(_)) => running -= 1,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        let ids = self.store.interrupt_runs().unwrap_or_default();
        if !ids.is_empty() {
            let (backend, list) = (self.backend.clone(), ids.clone());
            let (done, finished) = std::sync::mpsc::channel();
            thread::spawn(move || {
                for id in &list {
                    backend.vcs().remove_worktrees(id, &|| true);
                }
                let _ = done.send(());
            });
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
    fn clean_up(&self, run_id: &str) {
        let epoch = self.epoch(run_id);
        let (backend, epochs, pause) = (
            self.backend.clone(),
            self.epochs.clone(),
            self.cleanup_pause,
        );
        let run_id = run_id.to_owned();
        let done = self.cleanups_done.clone();
        thread::spawn(move || {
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
        });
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
                me.event(run, Actor::Operator, EventKind::RunResumed, None, None)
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
                let i = blocked_node(run, &node)?;
                // A plan or a decision that could not be used is made again, so the planner
                // or orchestrator behind it starts over too. They ask for approval again if
                // they need one, and retries, budget and limits apply as for any start.
                for id in dynamic::sources_to_reset(run, &node) {
                    if let Some(j) = run.node_index(&id) {
                        me.withdraw_approvals(run, Some(&id))?;
                        run.nodes[j].reset();
                        me.event(
                            run,
                            Actor::Operator,
                            EventKind::NodeRetried,
                            Some(&id),
                            None,
                        )?;
                    }
                }
                run.nodes[i].reset();
                me.event(
                    run,
                    Actor::Operator,
                    EventKind::NodeRetried,
                    Some(&node),
                    None,
                )
            }),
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
            Command::Answer { run, node, text } => self.update(&run, |me, run| {
                let text = text.trim();
                if text.is_empty() || text.chars().count() > report::MAX_ANSWER {
                    return Err(Error::Validation("invalid_answer"));
                }
                let i = match run.node_index(&node) {
                    Some(i) if live(run) && run.nodes[i].status == NodeStatus::AwaitingAnswer => i,
                    _ => return Err(invalid()),
                };
                // The node starts again as an approved start does, and the agent is continued.
                let state = &mut run.nodes[i];
                state.answer = Some(text.to_owned());
                state.question = None;
                state.cleared = true;
                state.status = NodeStatus::Ready;
                me.event(
                    run,
                    Actor::Operator,
                    EventKind::QuestionAnswered,
                    Some(&node),
                    None,
                )
            }),
            Command::Shutdown => {
                self.shutdown();
                Ok(())
            }
        }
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
        self.flights.retain(|f| !(f.stopping && f.deadline <= now));
        let overdue: Vec<(String, String, u32, u32, JobKind)> = self
            .flights
            .iter()
            .filter(|f| f.deadline <= now)
            .map(|f| {
                (
                    f.run_id.clone(),
                    f.node_id.clone(),
                    f.round,
                    f.instance,
                    f.kind,
                )
            })
            .collect();
        let mut first_error = Ok(());
        for (run_id, node_id, round, instance, kind) in overdue {
            for flight in &self.flights {
                if flight.run_id == run_id
                    && flight.node_id == node_id
                    && flight.round == round
                    && flight.instance == instance
                {
                    flight.cancel.store(true, Ordering::SeqCst);
                }
            }
            let result = self.finished(Finished {
                run_id,
                node_id,
                round,
                instance,
                outcome: kind.failed("timeout"),
            });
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
        };
        let Some(position) = self.flights.iter().position(matches) else {
            return Ok(()); // given up on, or from before a restart
        };
        if self.flights[position].stopping {
            // It was told to stop and has now ended. Its result no longer changes the
            // run, but an effect that reached the outside is still written down.
            self.flights.remove(position);
            self.charge_late(&done.run_id, &done.outcome)?;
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
        self.clean_up(run_id);
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
    }

    /// Starts the jobs an update staged, now that it is saved.
    fn start_staged(&mut self) {
        for Staged { flight, launch } in std::mem::take(&mut self.staged) {
            let (backend, inbox) = (self.backend.clone(), self.inbox.clone());
            let (run_id, node_id) = (flight.run_id.clone(), flight.node_id.clone());
            let (round, instance) = (flight.round, flight.instance);
            let (kind, cancel) = (flight.kind, flight.cancel.clone());
            self.flights.push(flight);
            thread::spawn(move || {
                let outcome =
                    catch_unwind(AssertUnwindSafe(|| execute(&*backend, launch, &cancel)))
                        .unwrap_or_else(|_| kind.failed("crashed"));
                let _ = inbox.send(Msg::Finished(Finished {
                    run_id,
                    node_id,
                    round,
                    instance,
                    outcome,
                }));
            });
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
                    NodeStatus::Running => self.top_up(run, i)?,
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
            (n.status == NodeStatus::Ready && n.answer.is_none())
                || (n.status == NodeStatus::Running
                    && n.launched < n.instances
                    && n.answer.is_none())
        });
        let idle = !self.jobs().any(|f| f.run_id == run.id);
        if live(run)
            && run.budget_approval.is_none()
            && run.totals.agent_runs >= run.budget.max_agent_runs
            && idle
            && waiting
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
        let next = if any(NodeStatus::Running) {
            RunStatus::Running
        } else if run.nodes.iter().all(|n| n.status.satisfies_dependents()) {
            RunStatus::Succeeded
        } else if any(NodeStatus::AwaitingApproval)
            || any(NodeStatus::AwaitingAnswer)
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
                let answered = run.nodes[i].answer.is_some();
                if self.agent_jobs() >= concurrency_limit(run)
                    || (run.totals.agent_runs >= run.budget.max_agent_runs && !answered)
                {
                    return Ok(false);
                }
                let state = &mut run.nodes[i];
                state.status = NodeStatus::Running;
                state.round += 1;
                state.cleared = false;
                state.approval_id = None;
                state.instances = count;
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
            && run.nodes[i].status == NodeStatus::Running
            && run.nodes[i].launched < run.nodes[i].instances
        {
            let on_node = self
                .jobs()
                .filter(|f| f.kind == JobKind::Agent && f.run_id == run.id && f.node_id == node.id)
                .count();
            let answered = run.nodes[i].answer.is_some();
            if on_node >= node.spawn.concurrency_cap.max(1) as usize
                || self.agent_jobs() >= concurrency_limit(run)
                || (run.totals.agent_runs >= run.budget.max_agent_runs && !answered)
            {
                break;
            }
            let profile = run
                .profiles
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .cloned()
                .ok_or(Error::Validation("flow_invalid"))?;
            let cancel = Arc::new(AtomicBool::new(false));
            let timeout_seconds = node.timeout_seconds.min(profile.limits.max_runtime_seconds);
            let instance = run.nodes[i].launched;
            let tree = TreeSpec {
                run_id: run.id.clone(),
                name: tree_name(&node.id, instance),
                branch: Some(worker_branch(&run.id, &node.id, instance)),
                // Later stages build on the run branch, the first on the base commit.
                start: after_integration(run, &node.id).then(|| run.branch.clone()),
                base: run.base_commit.clone(),
                merge: Vec::new(),
            };
            let commit = writes(&profile, &node).then(|| author(&profile));
            // An agent that may ask has one instance, and a few questions. An answer continues
            // the session that asked, on the branch its work was saved to.
            let asking = profile.permissions.can_ask
                && run.nodes[i].instances == 1
                && run.nodes[i].asked < report::MAX_QUESTIONS;
            let state = &mut run.nodes[i];
            let resume = state.answer.take().zip(state.session.take());
            let tree = TreeSpec {
                start: resume
                    .as_ref()
                    .map(|_| worker_branch(&run.id, &node.id, instance))
                    .or(tree.start),
                ..tree
            };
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
            let job = AgentJob {
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                instance,
                round: run.nodes[i].round,
                workdir: PathBuf::new(),
                timeout_seconds,
                policy: run.tool_policy.clone(),
                prompt: match &resume {
                    Some((answer, _)) => {
                        agent::answer_prompt(answer, asking, profile.output_schema.trim())
                    }
                    None => agent::prompt(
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
                        },
                    ),
                },
                budget_left_usd: budget_left(run),
                profile,
                cancel: cancel.clone(),
                asking,
                session: resume.map(|(_, session)| session),
            };
            run.totals.agent_runs += 1;
            run.nodes[i].launched += 1;
            let launch = Launch::Agent {
                job: Box::new(job),
                tree,
                commit,
            };
            let key = (run.nodes[i].round, run.nodes[i].launched - 1);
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
        })
    }

    fn apply_outcome(&mut self, run: &mut Run, done: Finished) -> Result<()> {
        let Some(i) = run.node_index(&done.node_id) else {
            return Ok(());
        };
        let state = &run.nodes[i];
        if state.round != done.round || state.status != NodeStatus::Running {
            return Ok(());
        }
        match done.outcome {
            // A question that cannot be continued is a client that was not as asked.
            Outcome::Agent(Ok(result)) if result.question.is_some() && result.session.is_none() => {
                let state = &mut run.nodes[i];
                state
                    .failure
                    .get_or_insert_with(|| "client_mismatch".to_owned());
                state.finished += 1;
            }
            Outcome::Agent(Ok(result)) if result.question.is_some() => {
                // The agent asks instead of reporting. The node waits for the operator, and the
                // session, kept with the work its commit saved, is what the answer continues.
                let state = &mut run.nodes[i];
                state.status = NodeStatus::AwaitingAnswer;
                state.question = result.question;
                state.session = result.session;
                state.asked += 1;
                return self.event(
                    run,
                    Actor::Agent,
                    EventKind::QuestionAsked,
                    Some(&done.node_id),
                    None,
                );
            }
            Outcome::Agent(Ok(result)) => {
                let state = &mut run.nodes[i];
                // One reviewer asking for changes is enough to ask for them.
                if result.verdict == Some(Verdict::ChangesRequested) || state.verdict.is_none() {
                    state.verdict = result.verdict.or(state.verdict);
                }
                state.reports.extend(result.report);
                state.finished += 1;
            }
            Outcome::Agent(Err(failure)) => {
                let state = &mut run.nodes[i];
                state.failure.get_or_insert_with(|| failure.code.to_owned());
                state.finished += 1;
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
            run.nodes[i].reset();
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
                | NodeStatus::AwaitingAnswer => NodeStatus::Skipped,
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

fn normalize(part: &str) -> String {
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
