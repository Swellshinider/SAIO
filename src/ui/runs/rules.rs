//! What the operator may do with a run, and why a workflow cannot start.

use super::*;

// ---- What the operator may do ------------------------------------------------

/// The engine acts on a run that is running or waiting. Queued and interrupted ones are not live.
pub(crate) fn is_live(run: &Run) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
}

pub fn can_cancel(run: &Run) -> bool {
    run.status.is_active() || run.status == RunStatus::Interrupted
}

/// Whether something else owns the project, so an interrupted run has to wait: another run
/// is active, or a start is preparing one that is not in the store yet.
pub fn other_active(active: Option<&str>, run: &Run, starting: bool) -> bool {
    starting || active.is_some_and(|id| id != run.id)
}

/// Another active run keeps the project, so an interrupted one waits.
pub fn can_resume(run: &Run, other_active: bool) -> bool {
    run.status == RunStatus::Interrupted && !other_active
}

pub fn can_decide(run: &Run, approval: &Approval) -> bool {
    is_live(run) && approval.status == ApprovalStatus::Pending
}

pub fn can_retry(run: &Run, node: &str) -> bool {
    is_live(run)
        && run
            .node(node)
            .is_some_and(|n| n.status == NodeStatus::Blocked)
}

/// Agents stopped at their limit can go on from the work that was kept.
pub fn can_extend(run: &Run, node: &str) -> bool {
    can_retry(run, node)
        && run.node(node).is_some_and(|n| {
            n.failure.as_deref() == Some("limit_exceeded")
                && n.agent_instances.iter().any(|a| a.stopped_at_limit)
        })
}

/// Only a node whose failure action is `await_decision` can be left out.
pub fn can_skip(run: &Run, node: &str) -> bool {
    can_retry(run, node)
        && run
            .flow_node(node)
            .is_some_and(|n| n.on_failure.action == FailureAction::AwaitDecision)
}

/// Why a start is refused: the catalog key of the reason, and the step it is about (the
/// `{node}` of the text, empty when it is about no step).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub key: String,
    pub node: String,
}

impl Refusal {
    fn plain(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            node: String::new(),
        }
    }

    /// The reason in the operator's language.
    pub fn text(&self, locale: Locale) -> String {
        locale.format(&self.key, &[("node", &self.node)])
    }
}

/// Why a workflow cannot start, before Git or any provider is asked. The rest is
/// decided by `run::prepare`, and its refusal is shown when the start is tried.
pub fn start_refusal(flow: &WorkflowDefinition, agents: &[AgentProfile]) -> Option<Refusal> {
    if flow::has_errors(&flow::validate(&FlowInput::from_definition(flow), agents)) {
        return Some(Refusal::plain("runs.refusal.flow_invalid"));
    }
    // The dynamic steps need what they read, which `run::prepare` checks the same way. The
    // message names the step and the rule, so the operator knows what to change.
    dynamic::check(&flow.nodes, agents)
        .err()
        .map(|refusal| Refusal {
            key: format!("runs.refusal.rule.{}", refusal.rule),
            node: refusal.node,
        })
}

/// Why `flow_id` cannot start right now, looking at the app store without requiring a task yet.
pub fn check_flow_start(app_store: &Store, flow_id: &str) -> Option<Refusal> {
    let flow = match app_store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
        Ok(Some(flow)) => flow,
        Ok(None) => return Some(Refusal::plain("runs.refusal.flow_gone")),
        Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
    };
    let agents = app_store.agents().ok()?;
    start_refusal(&flow, &agents)
}

/// Why a run of `flow_id` on `task_id` cannot start now, as a catalog key, looking at the
/// project task and global workflow as they are at this moment. `None` when nothing stands in
/// the way that can be seen without Git: the rest is decided by `run::prepare`.
pub fn check_start(
    project_store: &Store,
    app_store: &Store,
    task_id: &str,
    flow_id: &str,
) -> Option<Refusal> {
    let task = match project_store.find::<Task>(crate::store::TASK, task_id) {
        Ok(Some(task)) => task,
        Ok(None) => return Some(Refusal::plain("runs.refusal.task_gone")),
        Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
    };
    if !startable(&task) {
        return Some(Refusal::plain("runs.task.done"));
    }
    check_flow_start(app_store, flow_id)
}

/// A task can take a new run unless it is done.
pub fn startable(task: &Task) -> bool {
    task.status != TaskStatus::Done
}

/// The workflows that can start, and for each one that cannot its name and the reason.
pub type Unstartable = Vec<(String, Refusal)>;

pub fn startable_flows(store: &Store) -> Result<(Vec<WorkflowDefinition>, Unstartable)> {
    let agents = store.agents()?;
    let mut ok = Vec::new();
    let mut no = Vec::new();
    for flow in store.flows()? {
        match start_refusal(&flow, &agents) {
            None => ok.push(flow),
            Some(refusal) => no.push((flow.name, refusal)),
        }
    }
    Ok((ok, no))
}

/// Picks an enabled agent profile to own a newly created workflow thread: first an enabled agent
/// referenced by `flow_id`, falling back to any enabled agent in the project.
pub(crate) fn preferred_thread_profile(store: &Store, flow_id: &str) -> Option<String> {
    let agents = store.agents().ok()?;
    let enabled: Vec<&AgentProfile> = agents.iter().filter(|a| a.enabled).collect();
    if enabled.is_empty() {
        return None;
    }
    if let Ok(Some(flow)) = store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
        for node in &flow.nodes {
            if let Some(pid) = node.profile_id.as_deref()
                && enabled.iter().any(|a| a.id == pid)
            {
                return Some(pid.to_owned());
            }
        }
    }
    enabled.first().map(|a| a.id.clone())
}
