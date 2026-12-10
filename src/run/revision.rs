//! Eligibility shared by the executor and every presentation of an approval gate.

use crate::model::{NodeKind, NodeStatus, Run, RunStatus, SpawnPolicy};

pub const MAX_FEEDBACK_CHARS: usize = 4_000;

pub fn can_request(run: &Run, gate: &str) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
        && run
            .flow_node(gate)
            .is_some_and(|n| n.kind == NodeKind::HumanApproval)
        && run.node(gate).is_some_and(|n| {
            (n.status == NodeStatus::AwaitingApproval && n.approval_id.is_some())
                || (n.status == NodeStatus::Blocked
                    && n.failure.as_deref() == Some("approval_rejected"))
        })
}

/// Completed upstream agents whose dependents can safely be computed again.
pub fn targets(run: &Run, gate: &str) -> Vec<String> {
    if !can_request(run, gate) {
        return Vec::new();
    }
    super::engine::upstream(&run.flow.nodes, gate)
        .into_iter()
        .filter(|node| {
            node.kind == NodeKind::Agent && node.spawn.policy != SpawnPolicy::PerPlanItem
        })
        .filter(|node| {
            run.node(&node.id).is_some_and(|state| {
                state.status == NodeStatus::Succeeded && !state.reports.is_empty()
            })
        })
        .filter(|node| {
            super::engine::downstream(&run.flow.nodes, &node.id)
                .iter()
                .all(|id| {
                    let effect = run.flow_node(id).is_some_and(|n| {
                        matches!(n.kind, NodeKind::Integration | NodeKind::SourceControl)
                    });
                    !effect
                        || run.node(id).is_some_and(|state| {
                            state.launched == 0
                                && matches!(state.status, NodeStatus::Pending | NodeStatus::Ready)
                        })
                })
        })
        .map(|node| node.id.clone())
        .collect()
}
