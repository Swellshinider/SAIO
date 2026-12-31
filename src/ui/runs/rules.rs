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

/// `room` is what `Store::can_admit_run` says, the rule the engine resumes by.
pub fn can_resume(run: &Run, room: bool) -> bool {
    run.status == RunStatus::Interrupted && room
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

/// Why a start is refused: the catalog key of the reason, the step it is about (`{node}`),
/// and any extra formatting parameters (`{agent}`, `{provider}`, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub key: String,
    pub node: String,
    pub params: Vec<(&'static str, String)>,
}

impl Refusal {
    pub fn plain(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            node: String::new(),
            params: Vec::new(),
        }
    }

    pub fn for_error(code: &str) -> Self {
        Self::plain(&format!("error.{code}"))
    }

    pub fn for_permission(issue: &crate::run::agent::PermissionIssue) -> Self {
        Self {
            key: format!("runs.refusal.permission.{}", issue.reason),
            node: issue.node_id.clone(),
            params: vec![
                ("agent", issue.agent_name.clone()),
                ("provider", issue.provider.clone()),
            ],
        }
    }

    /// The reason in the operator's language.
    pub fn text(&self, locale: Locale) -> String {
        let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(self.params.len() + 1);
        pairs.push(("node", &self.node));
        for (name, value) in &self.params {
            pairs.push((name, value.as_str()));
        }
        locale.format(&self.key, &pairs)
    }
}

/// Why a workflow cannot start structurally, before Git, tool policy or any provider is asked.
/// Used to separate startable workflows in pickers; permission enforceability against the active
/// project's `ToolPolicy` is checked separately in [`check_flow_start`].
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
            params: Vec::new(),
        })
}

/// Why `flow_id` cannot start right now, looking at the app store and (when provided) the
/// project's tool policy without requiring a task yet.
pub fn check_flow_start(
    project_store: Option<&Store>,
    app_store: &Store,
    flow_id: &str,
) -> Option<Refusal> {
    let flow = match project_store {
        Some(store) => match store.resolve_project_flow(app_store, flow_id) {
            Ok(flow) => flow,
            Err(crate::error::Error::NotFound) => {
                return Some(Refusal::plain("runs.refusal.flow_gone"));
            }
            Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
        },
        None => match app_store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
            Ok(Some(flow)) => flow,
            Ok(None) => return Some(Refusal::plain("runs.refusal.flow_gone")),
            Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
        },
    };
    let agents = app_store.agents().ok()?;
    if let Some(refusal) = start_refusal(&flow, &agents) {
        return Some(refusal);
    }
    let policy = match project_store {
        Some(store) => match store.tool_policy() {
            Ok(policy) => Some(policy),
            Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
        },
        None => None,
    };
    crate::run::agent::check_flow_permissions(&flow.nodes, &agents, policy.as_ref())
        .into_iter()
        .next()
        .map(|issue| Refusal::for_permission(&issue))
}

/// Why a run of `flow_id` on `task_id` cannot start now, as a catalog key, looking at the
/// project task, project tool policy and global workflow as they are at this moment. `None` when
/// nothing stands in the way that can be seen without Git: the rest is decided by `run::prepare`.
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
    check_flow_start(Some(project_store), app_store, flow_id)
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
