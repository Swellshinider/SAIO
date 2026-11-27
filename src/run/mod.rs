//! The workflow runner. See `docs/agents/runner.md`.
//!
//! The engine runs on its own thread with its own database connection. The UI
//! sends it `Command`s and reads `Notice`s, and everything it decides is stored,
//! so a screen only ever reads runs, events and approvals from the `Store`.
//! What touches the outside world (agents, test commands, the clock) goes
//! through `Backend`, so the engine is tested with a fake and no provider.

mod engine;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::error::{Error, Result};
use crate::flow;
use crate::model::*;
use crate::providers;
use crate::store::{self, Store};

pub use engine::Engine;

#[cfg(test)]
mod tests;

/// Why a job failed, as a machine-readable code such as `timeout`.
pub type Failure = &'static str;

/// One agent instance to run.
pub struct AgentJob {
    pub run_id: String,
    pub node_id: String,
    pub instance: u32,
    pub profile: AgentProfile,
    /// The lower of the node timeout and the profile's runtime limit.
    pub timeout_seconds: u32,
    /// Set when the run is cancelled or interrupted. The backend must then
    /// stop the agent and everything it started.
    pub cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug, Default)]
pub struct AgentResult {
    pub verdict: Option<Verdict>,
    /// `None` when the client does not report it. The run then counts runs and time only.
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
}

/// The commands of one `TestPipeline` node, already checked against the tool policy.
pub struct TestJob {
    pub run_id: String,
    pub node_id: String,
    pub commands: Vec<String>,
    pub timeout_seconds: u32,
    pub cancel: Arc<AtomicBool>,
}

/// What the engine needs from the outside world. Called from worker threads.
pub trait Backend: Send + Sync {
    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, Failure>;
    /// `Ok(true)` when every command passed, `Ok(false)` when a test failed,
    /// `Err` when the commands could not run.
    fn run_tests(&self, job: &TestJob) -> std::result::Result<bool, Failure>;
    /// A clock that only moves forward, for the runtime budget.
    fn seconds(&self) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs()
    }
}

/// What the operator can ask of the engine. Errors come back as `Notice::Failed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Start a run made by `prepare`.
    Begin(String),
    /// Continue an interrupted run.
    Resume(String),
    Cancel(String),
    Approve(String),
    Reject(String),
    /// Run a blocked node again. It asks for approval again if it needs one.
    Retry {
        run: String,
        node: String,
    },
    /// Leave out a blocked node whose failure action is `await_decision`.
    Skip {
        run: String,
        node: String,
    },
    /// Stop everything and mark the active run interrupted.
    Shutdown,
}

pub enum Notice {
    /// The run changed. Read it from the store.
    Changed(String),
    Failed(Error),
}

pub enum Msg {
    Command(Command),
    Finished(Finished),
    Tick,
}

pub struct Finished {
    pub run_id: String,
    pub node_id: String,
    pub round: u32,
    /// Which instance of the node, `0` for a test pipeline.
    pub instance: u32,
    pub outcome: Outcome,
}

pub enum Outcome {
    Agent(std::result::Result<AgentResult, Failure>),
    Tests(std::result::Result<bool, Failure>),
}

/// The engine thread, seen from the UI.
pub struct Runner {
    tx: Sender<Msg>,
    notices: Receiver<Notice>,
    thread: Option<JoinHandle<()>>,
}

impl Runner {
    pub fn spawn(database: &Path, backend: Arc<dyn Backend>) -> Result<Self> {
        let store = Store::open(database)?;
        let (tx, rx) = mpsc::channel();
        let (notice_tx, notices) = mpsc::channel();
        let engine = Engine::new(store, backend, tx.clone(), notice_tx);
        let thread = std::thread::spawn(move || engine.run_loop(rx));
        Ok(Self {
            tx,
            notices,
            thread: Some(thread),
        })
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(Msg::Command(command));
    }

    /// What happened since the last call.
    pub fn notices(&self) -> impl Iterator<Item = Notice> + '_ {
        self.notices.try_iter()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Checks that `flow_id` can run on `task_id` and creates the run, queued.
/// Nothing is created when it is refused.
pub fn prepare(store: &Store, task_id: &str, flow_id: &str) -> Result<Run> {
    store.atomic(|store| {
        if store.active_run()?.is_some() {
            return Err(Error::Validation("run_active"));
        }
        let task: Task = store.get(store::TASK, task_id)?;
        let flow = store.flow(flow_id)?;
        let agents = store.agents()?;
        if flow::has_errors(&flow::validate(&FlowInput::from_definition(&flow), &agents)) {
            return Err(Error::Validation("flow_invalid"));
        }

        let mut profiles: Vec<AgentProfile> = Vec::new();
        for node in &flow.nodes {
            let kind_runs = matches!(
                node.kind,
                NodeKind::Agent | NodeKind::HumanApproval | NodeKind::TestPipeline | NodeKind::Join
            );
            if !kind_runs || node.spawn.policy != SpawnPolicy::Fixed {
                return Err(Error::Validation("node_not_runnable"));
            }
            if node.kind != NodeKind::Agent {
                continue;
            }
            let profile = agents
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .ok_or(Error::Validation("flow_invalid"))?;
            if !profile.enabled {
                return Err(Error::Validation("agent_disabled"));
            }
            let provider = store
                .find::<Provider>(store::PROVIDER, &profile.model_policy.provider)?
                .filter(|p| {
                    p.kind == ProviderKind::NativeClient && providers::command(&p.id).is_some()
                })
                .ok_or(Error::Validation("provider_not_runnable"))?;
            if !provider.enabled || provider.status != ProviderStatus::Available {
                return Err(Error::Validation("provider_not_checked"));
            }
            if !profiles.iter().any(|p| p.id == profile.id) {
                profiles.push(profile.clone());
            }
        }

        let now = store.now()?;
        let run = Run {
            id: store.new_id("run")?,
            task,
            nodes: flow.nodes.iter().map(|n| NodeState::new(&n.id)).collect(),
            rework_loops: vec![0; flow.rework_edges.len()],
            flow,
            profiles,
            budget: store.budget()?,
            tool_policy: store.tool_policy()?,
            status: RunStatus::Queued,
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
            cause: None,
            created_at: now.clone(),
            updated_at: now,
            finished_at: None,
        };
        store.save_run(&run)?;
        store.set_task_status(&run.task.id, TaskStatus::InProgress)?;
        store.add_event(&run.id, Actor::Operator, EventKind::RunCreated, None, None)?;
        Ok(run)
    })
}
