//! Starting a step on the first of its connections, and stopping what only served the others.

use super::*;
use crate::run::dynamic::race::{self, Race};

impl Engine {
    /// Whether a pending step may start now. A step that starts on the first of its
    /// connections records the winner and stops the rest here, before anything of it starts.
    pub(super) fn can_start(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        let node = flow_node(run, i)?;
        match race::race(run, &node) {
            Race::Wait => Ok(false),
            Race::All => {
                run.nodes[i].winner = None;
                Ok(dependencies_done(run, i))
            }
            Race::Won(winner) => {
                let new = run.nodes[i].winner.as_ref() != Some(&winner);
                run.nodes[i].winner = Some(winner);
                let losers = race::losers(run, &node.id);
                if new {
                    self.leave_run_branch(run, &node.id, &losers)?;
                }
                for id in losers {
                    self.stop_loser(run, &id)?;
                }
                Ok(true)
            }
        }
    }

    fn stop_loser(&mut self, run: &mut Run, id: &str) -> Result<()> {
        let Some(j) = run.node_index(id) else {
            return Ok(());
        };
        // An action decided on and not started yet is never sent: it is no effect.
        for staged in &self.staged {
            if let Launch::Action { effect_id, .. } = &staged.launch
                && staged.flight.run_id == run.id
                && staged.flight.node_id == id
            {
                run.effects.retain(|e| e.id != *effect_id);
            }
        }
        self.cancel_flights(&run.id, Some(id));
        self.withdraw_approvals(run, Some(id))?;
        crate::run::workspace::reject_file_writes(id, &mut run.file_changes);
        run.nodes[j].reset();
        run.nodes[j].status = NodeStatus::Skipped;
        run.nodes[j].skip_reason = Some(dynamic::OTHER_FIRST.to_owned());
        self.event(
            run,
            Actor::System,
            EventKind::NodeSkipped,
            Some(id),
            Some(dynamic::OTHER_FIRST),
        )
    }

    /// A join on the losing side put its work on the run branch. When no other join ran and
    /// the branch was never pushed, the next join starts it again from the base commit.
    /// Otherwise the work stays, and the run says so: history is not rewritten.
    fn leave_run_branch(&mut self, run: &mut Run, id: &str, losers: &[String]) -> Result<()> {
        if !run.run_branch_created {
            return Ok(());
        }
        let mut lost = race::beaten(run);
        lost.extend(losers.iter().cloned());
        let (events, _) = self.store.events_lenient(&run.id)?;
        // A join that started may have merged, whatever it is waiting for or became since.
        let (beaten, other): (Vec<&FlowNode>, Vec<&FlowNode>) = run
            .flow
            .nodes
            .iter()
            .filter(|n| joins(n))
            .filter(|n| {
                events.iter().any(|e| {
                    e.kind == EventKind::NodeStarted && e.node_id.as_deref() == Some(&n.id)
                })
            })
            .partition(|n| lost.contains(&n.id));
        if beaten.is_empty() {
            return Ok(());
        }
        // A push that was stopped may still land.
        let pushed = events.iter().any(|e| {
            e.kind == EventKind::BranchPushed
                || (e.kind == EventKind::Reconciled && e.detail.as_deref() == Some("push"))
        }) || self
            .jobs()
            .any(|f| f.run_id == run.id && f.kind == JobKind::Push);
        // Inside a loop, an earlier item's work may be on the branch too.
        let repeated = dynamic::loops::owner(&run.flow.nodes, id).is_some();
        if !other.is_empty() || pushed || repeated {
            return self.event(
                run,
                Actor::System,
                EventKind::Warning,
                Some(id),
                Some("loser_on_run_branch"),
            );
        }
        run.run_branch_created = false;
        Ok(())
    }

    /// An action that ended after it was told to stop still did what it did: its record says
    /// so. One that failed stays uncertain, as it may have reached the outside.
    pub(super) fn late_action(
        &self,
        run_id: &str,
        result: std::result::Result<(String, crate::run::nodes::ActionResult), (String, Failure)>,
    ) -> Result<()> {
        let Ok((effect_id, result)) = result else {
            return Ok(());
        };
        self.store.atomic(|store| {
            let mut run = store.run(run_id)?;
            let Some(record) = run.effects.iter_mut().find(|e| e.id == effect_id) else {
                return Ok(());
            };
            record.status = EffectStatus::Succeeded;
            record.external_ref = result.external_ref;
            let node = record.node_id.clone();
            store.save_run(&run)?;
            store.add_event(
                run_id,
                Actor::System,
                EventKind::Warning,
                Some(&node),
                Some("after_stop"),
            )
        })?;
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
        Ok(())
    }
}
