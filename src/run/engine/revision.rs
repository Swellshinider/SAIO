use super::*;
use crate::run::dynamic::race;

impl Engine {
    pub(super) fn request_changes(
        &mut self,
        run: &mut Run,
        node: &str,
        round: u32,
        target: &str,
        text: &str,
    ) -> Result<()> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > crate::run::revision::MAX_FEEDBACK_CHARS {
            return Err(Error::Validation("invalid_answer"));
        }
        let i = run
            .node_index(node)
            .ok_or(Error::Validation("invalid_state"))?;
        if run.nodes[i].round != round
            || !crate::run::revision::targets(run, node)
                .iter()
                .any(|id| id == target)
        {
            return Err(Error::Validation("invalid_state"));
        }
        if let Some(id) = &run.nodes[i].approval_id {
            let mut approval = self.store.approval(id)?;
            if approval.status != ApprovalStatus::Pending || approval.action != ApprovalAction::Gate
            {
                return Err(Error::Validation("approval_decided"));
            }
            let now = self.store.now()?;
            if approval.expires_at.as_ref().is_some_and(|at| *at <= now) {
                return Err(Error::Validation("approval_expired"));
            }
            approval.status = ApprovalStatus::ChangesRequested;
            approval.decided_at = Some(self.store.now()?);
            approval.decided_by = Some(actor());
            self.store.save_approval(&approval)?;
        }
        let previous_reports = run.node(target).unwrap().reports.clone();
        run.plan_revisions.push(PlanRevision {
            node_id: node.to_owned(),
            target: target.to_owned(),
            round,
            feedback: crate::run::redact_answer(text),
            previous_reports,
            settled: false,
        });
        let extra = run.plan_revisions.len().saturating_sub(MAX_REWORK_NOTES);
        run.plan_revisions.drain(..extra);
        let kept = kept_work(run, target, node);
        let ids = downstream(&run.flow.nodes, target);
        let held = race::held_winners(run, &ids);
        for id in ids {
            if let Some(j) = run.node_index(&id) {
                self.cancel_flights(&run.id, Some(&id));
                self.withdraw_approvals(run, Some(&id))?;
                // Answers carry over, except for plan items: the new plan has other items.
                let per_item = run
                    .flow_node(&id)
                    .is_some_and(|n| n.spawn.policy == SpawnPolicy::PerPlanItem);
                if per_item {
                    run.nodes[j].reset();
                } else {
                    run.nodes[j].reset_for_retry();
                }
                run.nodes[j].winner = None;
                // What the other steps did answered the result that is being revised.
                (run.nodes[j].kept_instances, run.nodes[j].kept_joined) =
                    if id == target { kept } else { (0, false) };
            }
        }
        race::hold(run, held);
        self.event(
            run,
            Actor::Operator,
            EventKind::PlanChangesRequested,
            Some(node),
            None,
        )
    }
}
