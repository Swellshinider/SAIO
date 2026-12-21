//! Engine helpers for non-Git file output approvals and conflict resolution.

use super::*;
use crate::run::workspace;

impl Engine {
    /// Applies collected `PendingFileWrite` results for `node_id` on `run`.
    /// Returns `true` if the node waits on operator approval (`ApplyFiles` or `ResolveFileConflict`).
    pub(super) fn record_file_changes(
        &mut self,
        run: &mut Run,
        i: usize,
        node_id: &str,
        changes: Vec<PendingFileWrite>,
    ) -> Result<bool> {
        if changes.is_empty() {
            return Ok(false);
        }
        let has_conflict = changes
            .iter()
            .any(|c| c.status == FileWriteStatus::Conflict);
        let has_review = changes
            .iter()
            .any(|c| c.status == FileWriteStatus::AwaitingReview);
        let applied = changes
            .iter()
            .filter(|c| c.status == FileWriteStatus::Applied)
            .count();
        run.file_changes.retain(|c| c.node_id != node_id);
        run.file_changes.extend(changes);
        if applied > 0 {
            self.event(
                run,
                Actor::System,
                EventKind::FileApplied,
                Some(node_id),
                Some(&applied.to_string()),
            )?;
        }
        if has_conflict {
            self.event(
                run,
                Actor::System,
                EventKind::FileConflict,
                Some(node_id),
                None,
            )?;
            self.request_node_approval(run, i, ApprovalAction::ResolveFileConflict, None)?;
            return Ok(true);
        }
        if has_review {
            self.request_node_approval(run, i, ApprovalAction::ApplyFiles, None)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Resolves a `ResolveFileConflict` approval with the operator's explicit choice.
    pub(super) fn resolve_file_conflict(
        &mut self,
        approval_id: &str,
        resolution: FileConflictResolution,
    ) -> Result<()> {
        let approval = self.store.approval(approval_id)?;
        if approval.status != ApprovalStatus::Pending
            || !matches!(
                approval.action,
                ApprovalAction::ResolveFileConflict | ApprovalAction::ApplyFiles
            )
        {
            return Err(Error::Validation("approval_decided"));
        }
        let run_id = approval.run_id.clone();
        self.update(&run_id, move |me, run| {
            if !live(run) {
                return Err(Error::Validation("invalid_state"));
            }
            let Some(node_id) = approval.node_id.clone() else {
                return Err(Error::Validation("invalid_state"));
            };
            let Some(i) = run.node_index(&node_id) else {
                return Err(Error::Validation("invalid_state"));
            };
            let Some(root) = me.backend.project_root() else {
                return Err(Error::Validation("worktree_failed"));
            };
            let (applied, _) = workspace::resolve_file_writes(
                root,
                &run.id,
                &node_id,
                &mut run.file_changes,
                Some(resolution),
            )
            .map_err(Error::Validation)?;

            let mut done = approval;
            done.status = ApprovalStatus::Approved;
            done.decided_at = Some(me.store.now()?);
            done.decided_by = Some(actor());
            me.store.save_approval(&done)?;
            me.event(
                run,
                Actor::Operator,
                EventKind::ApprovalApproved,
                Some(&node_id),
                None,
            )?;
            let ev_kind = match resolution {
                FileConflictResolution::Replace => EventKind::FileApplied,
                FileConflictResolution::KeepCurrent => EventKind::FileRejected,
                FileConflictResolution::KeepBoth => EventKind::FileKeptBoth,
            };
            me.event(
                run,
                Actor::Operator,
                ev_kind,
                Some(&node_id),
                Some(&applied.to_string()),
            )?;
            run.nodes[i].approval_id = None;
            run.nodes[i].status = NodeStatus::Succeeded;
            me.event(
                run,
                Actor::Operator,
                EventKind::NodeSucceeded,
                Some(&node_id),
                None,
            )
        })
    }
}
