//! The scheduler. One engine owns one project's runs, one active run at a time.
//!
//! Every change goes through `update`: load the run, apply the change, let
//! `advance` start whatever is ready, and save, all in one transaction. Jobs
//! are only started after it commits, so a failed update leaves the stored run
//! and the running agents agreeing. The stored run is the truth, so a crash
//! loses nothing but the agents that were running.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use super::{AgentJob, Backend, Command, Finished, Msg, Notice, Outcome, TestJob};
use crate::error::{Error, Result};
use crate::flow::PROJECT_CONCURRENCY_CAP;
use crate::model::*;
use crate::store::{Store, actor};

/// Seconds a job gets past its timeout, or after it was told to stop, before
/// the engine stops waiting for the backend and treats it as gone.
const WATCHDOG_GRACE_SECONDS: u64 = 5;

/// One job running on a worker thread.
struct Flight {
    run_id: String,
    node_id: String,
    round: u32,
    instance: u32,
    agent: bool,
    cancel: Arc<AtomicBool>,
    /// Backend clock second after which the job counts as lost.
    deadline: u64,
    /// The engine told it to stop and only waits for it to end. It still
    /// counts against the concurrency limit, because the process still exists.
    stopping: bool,
}

enum Launch {
    Agent(Box<AgentJob>),
    Tests(TestJob),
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
        }
    }

    /// Handles messages until shutdown. A quiet second counts as a tick, which
    /// is how expiring approvals, the runtime budget and lost jobs are noticed.
    pub fn run_loop(mut self, rx: Receiver<Msg>) {
        loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Msg::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => self.handle(Msg::Tick),
            }
        }
        self.shutdown();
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

    /// Stops every agent and leaves the active run interrupted.
    fn shutdown(&mut self) {
        for flight in self.flights.drain(..) {
            flight.cancel.store(true, Ordering::SeqCst);
        }
        self.staged.clear();
        self.active = None;
        for id in self.store.interrupt_runs().unwrap_or_default() {
            let _ = self.notices.send(Notice::Changed(id));
        }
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
            Command::Resume(id) => {
                if self.store.active_run()?.is_some() {
                    return Err(Error::Validation("run_active"));
                }
                self.update(&id, |me, run| {
                    if run.status != RunStatus::Interrupted {
                        return Err(invalid());
                    }
                    run.status = RunStatus::Running;
                    me.event(run, Actor::Operator, EventKind::RunResumed, None, None)
                })
            }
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
        let overdue: Vec<(String, String, u32, u32, bool)> = self
            .flights
            .iter()
            .filter(|f| f.deadline <= now)
            .map(|f| {
                (
                    f.run_id.clone(),
                    f.node_id.clone(),
                    f.round,
                    f.instance,
                    f.agent,
                )
            })
            .collect();
        let mut first_error = Ok(());
        for (run_id, node_id, round, instance, agent) in overdue {
            for flight in &self.flights {
                if flight.run_id == run_id
                    && flight.node_id == node_id
                    && flight.round == round
                    && flight.instance == instance
                {
                    flight.cancel.store(true, Ordering::SeqCst);
                }
            }
            let outcome = if agent {
                Outcome::Agent(Err("timeout"))
            } else {
                Outcome::Tests(Err("timeout"))
            };
            let result = self.finished(Finished {
                run_id,
                node_id,
                round,
                instance,
                outcome,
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
            // It was told to stop and has now ended. Its result no longer matters.
            self.flights.remove(position);
            return Ok(());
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
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
    }

    /// Starts the jobs an update staged, now that it is saved.
    fn start_staged(&mut self) {
        for Staged { flight, launch } in std::mem::take(&mut self.staged) {
            let (backend, inbox) = (self.backend.clone(), self.inbox.clone());
            let (run_id, node_id) = (flight.run_id.clone(), flight.node_id.clone());
            let (round, instance) = (flight.round, flight.instance);
            self.flights.push(flight);
            thread::spawn(move || {
                let outcome = match launch {
                    Launch::Agent(job) => Outcome::Agent(
                        catch_unwind(AssertUnwindSafe(|| backend.run_agent(&job)))
                            .unwrap_or(Err("crashed")),
                    ),
                    Launch::Tests(job) => Outcome::Tests(
                        catch_unwind(AssertUnwindSafe(|| backend.run_tests(&job)))
                            .unwrap_or(Err("crashed")),
                    ),
                };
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
        self.jobs().filter(|f| f.agent).count()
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
            agent: matches!(launch, Launch::Agent(_)),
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
        let waiting = run.nodes.iter().any(|n| {
            n.status == NodeStatus::Ready
                || (n.status == NodeStatus::Running && n.launched < n.instances)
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
            NodeKind::Join => {
                run.nodes[i].status = NodeStatus::Succeeded;
                self.event(
                    run,
                    Actor::System,
                    EventKind::NodeSucceeded,
                    Some(&node.id),
                    None,
                )?;
                Ok(true)
            }
            NodeKind::TestPipeline => self.launch_tests(run, i, &node),
            NodeKind::Agent => {
                if self.agent_jobs() >= concurrency_limit(run)
                    || run.totals.agent_runs >= run.budget.max_agent_runs
                {
                    return Ok(false);
                }
                let state = &mut run.nodes[i];
                state.status = NodeStatus::Running;
                state.round += 1;
                state.cleared = false;
                state.approval_id = None;
                state.instances = node.spawn.min_instances.max(1);
                state.launched = 0;
                state.finished = 0;
                state.failure = None;
                state.verdict = None;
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
                .filter(|f| f.agent && f.run_id == run.id && f.node_id == node.id)
                .count();
            if on_node >= node.spawn.concurrency_cap.max(1) as usize
                || self.agent_jobs() >= concurrency_limit(run)
                || run.totals.agent_runs >= run.budget.max_agent_runs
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
            let job = AgentJob {
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                instance: run.nodes[i].launched,
                timeout_seconds,
                profile,
                cancel: cancel.clone(),
            };
            run.totals.agent_runs += 1;
            run.nodes[i].launched += 1;
            let launch = Launch::Agent(Box::new(job));
            let key = (run.nodes[i].round, run.nodes[i].launched - 1);
            let flight = self.new_flight(run, &node.id, key, &launch, timeout_seconds, cancel);
            self.stage(flight, launch);
            staged_any = true;
        }
        Ok(staged_any)
    }

    fn launch_tests(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        let state = &mut run.nodes[i];
        state.status = NodeStatus::Running;
        state.round += 1;
        state.cleared = false;
        state.approval_id = None;
        (state.instances, state.launched, state.finished) = (1, 1, 0);
        state.failure = None;
        state.verdict = None;
        let round = state.round;
        self.event(
            run,
            Actor::System,
            EventKind::NodeStarted,
            Some(&node.id),
            None,
        )?;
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
            timeout_seconds: node.timeout_seconds,
            cancel: cancel.clone(),
        };
        let launch = Launch::Tests(job);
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

    fn apply_outcome(&mut self, run: &mut Run, done: Finished) -> Result<()> {
        let Some(i) = run.node_index(&done.node_id) else {
            return Ok(());
        };
        let state = &run.nodes[i];
        if state.round != done.round || state.status != NodeStatus::Running {
            return Ok(());
        }
        match done.outcome {
            Outcome::Agent(Ok(result)) => {
                run.totals.cost_usd += result.cost_usd.unwrap_or(0.0);
                run.totals.tokens += result.tokens.unwrap_or(0);
                let state = &mut run.nodes[i];
                // One reviewer asking for changes is enough to ask for them.
                if result.verdict == Some(Verdict::ChangesRequested) || state.verdict.is_none() {
                    state.verdict = result.verdict.or(state.verdict);
                }
                state.finished += 1;
            }
            Outcome::Agent(Err(code)) => {
                let state = &mut run.nodes[i];
                state.failure.get_or_insert_with(|| code.to_owned());
                state.finished += 1;
            }
            Outcome::Tests(Ok(true)) => run.nodes[i].finished += 1,
            Outcome::Tests(Ok(false)) => {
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
            Outcome::Tests(Err(code)) => {
                let state = &mut run.nodes[i];
                state.failure = Some(code.to_owned());
                state.finished += 1;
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
        self.event(run, Actor::Agent, EventKind::NodeSucceeded, Some(&id), None)
    }

    fn node_failed(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let code = run.nodes[i].failure.clone().unwrap_or_default();
        self.event(
            run,
            Actor::Agent,
            EventKind::NodeFailed,
            Some(&id),
            Some(&code),
        )?;
        let on_failure = flow_node(run, i)?.on_failure;
        if on_failure.action == FailureAction::Retry
            && run.nodes[i].attempts < on_failure.max_retries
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
            None,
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
                | NodeStatus::AwaitingApproval => NodeStatus::Skipped,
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

fn live(run: &Run) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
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
pub(super) fn is_denied(command: &str, denied: &[String]) -> bool {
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
        .any(|part| denied.iter().any(|entry| matches_entry(&part, entry)))
}

fn normalize(part: &str) -> String {
    let text: String = part.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
    let mut words = text.split_whitespace().peekable();
    let mut wrapped = false;
    while let Some(word) = words.peek() {
        let assignment = word.contains('=') && !word.starts_with('-');
        let wrapper = WRAPPERS.contains(&file_name(word));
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
            out.push_str(file_name(word));
        } else {
            out.push(' ');
            out.push_str(word);
        }
    }
    out
}

/// The last path segment, without a `.exe`.
fn file_name(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe") => {
            &name[..at]
        }
        _ => name,
    }
}

fn matches_entry(command: &str, entry: &str) -> bool {
    let entry = entry.trim();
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
