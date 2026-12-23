//! The `Loop` step: runs the steps linked to "for each item" once per item, in order.

use super::*;
use crate::run::dynamic::loops;
use crate::run::expr::{ExprContext, eval_expr};
use serde_json::Value;

/// The most the report of a finished loop holds, for the prompts of the steps after it.
const MAX_LOOP_REPORT: usize = 16 * 1024;

fn typed(value_type: ValueType, value: Value, taint: Taint) -> TypedValue {
    TypedValue::new(value_type, value, taint)
}

impl Engine {
    pub(super) fn run_loop_node(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let cfg = &node.config.loop_cfg;
        let list = match eval_expr(&cfg.items_expr, &ExprContext::from_run(run, &node.id)) {
            Ok(list) => list,
            Err(code) => {
                self.block(run, i, code)?;
                return Ok(true);
            }
        };
        let body = loops::body(&run.flow.nodes, node);
        // A new round of the loop: what an earlier one left on the branches is not joined.
        for state in &mut run.nodes {
            if body.contains(&state.node_id) {
                state.loop_instances = 0;
                (state.kept_instances, state.kept_joined) = (0, false);
            }
        }
        let repeats = !body.is_empty();
        let max = cfg.max_iterations.clamp(1, 500) as usize;
        let mut items = match list.value {
            Value::Array(items) => items,
            _ if repeats => {
                self.block(run, i, "loop_not_a_list")?;
                return Ok(true);
            }
            Value::Null => Vec::new(),
            other => vec![other],
        };
        if repeats && items.len() > max {
            self.block(run, i, "loop_too_many_items")?;
            return Ok(true);
        }
        items.truncate(max);
        let total = items.len();
        let state = &mut run.nodes[i];
        let items = typed(ValueType::List, Value::Array(items), list.taint);
        let count = typed(ValueType::Number, Value::from(total), Taint::Trusted);
        state.outputs.insert("items".into(), items);
        state.outputs.insert("count".into(), count);
        if !repeats {
            state.reports = vec![format!("loop: {total} item(s)")];
            return self.succeed(run, i);
        }
        if total == 0 {
            return self.finish_loop(run, i, Vec::new());
        }
        state.round += 1;
        state.status = NodeStatus::Running;
        state.failure = None;
        state.reports.clear();
        state.loop_pass = Some(LoopPass {
            index: 0,
            total: total as u32,
            results: Vec::new(),
        });
        let id = Some(node.id.as_str());
        self.event(run, Actor::System, EventKind::NodeStarted, id, None)?;
        begin_pass(run, node);
        Ok(true)
    }

    /// Moves every loop whose repeated steps are all done on to its next item, or ends it.
    pub(super) fn advance_loops(&mut self, run: &mut Run) -> Result<bool> {
        let mut progressed = false;
        for i in 0..run.nodes.len() {
            if !live(run) || !loops::repeating(run, &run.nodes[i].node_id) {
                continue;
            }
            let node = flow_node(run, i)?;
            let done = loops::body(&run.flow.nodes, &node)
                .iter()
                .filter_map(|id| run.node(id))
                .all(|s| s.status.satisfies_dependents());
            if !done {
                continue;
            }
            let Some(mut pass) = run.nodes[i].loop_pass.take() else {
                continue;
            };
            let result = loops::pass_result(run, &node, pass.total as usize);
            pass.results.push(result);
            if pass.index + 1 < pass.total {
                pass.index += 1;
                run.nodes[i].loop_pass = Some(pass);
                begin_pass(run, &node);
            } else {
                self.finish_loop(run, i, pass.results)?;
            }
            progressed = true;
        }
        Ok(progressed)
    }

    fn finish_loop(&mut self, run: &mut Run, i: usize, results: Vec<String>) -> Result<bool> {
        let mut report = String::new();
        for (n, result) in results.iter().enumerate() {
            let line = format!("Item {}: {result}\n", n + 1);
            if report.len() + line.len() > MAX_LOOP_REPORT {
                report.push_str("(the results of the other items were left out)");
                break;
            }
            report.push_str(&line);
        }
        let state = &mut run.nodes[i];
        state.loop_pass = None;
        state.reports = (!report.is_empty()).then_some(report).into_iter().collect();
        let list = Value::from(results);
        let results = typed(ValueType::List, list, Taint::UntrustedAgent);
        state.outputs.insert("results".into(), results);
        self.succeed(run, i)
    }
}

/// Starts the repeated steps fresh for the loop's current item. What reviewers and the operator
/// asked for on the item before, and the rework loops it used inside the loop, do not reach this
/// one.
fn begin_pass(run: &mut Run, node: &FlowNode) {
    let body = loops::body(&run.flow.nodes, node);
    let beaten = crate::run::dynamic::race::beaten(run);
    for state in &mut run.nodes {
        if body.contains(&state.node_id) && state.status != NodeStatus::Pending {
            if state.status == NodeStatus::Succeeded && !beaten.contains(&state.node_id) {
                state.loop_instances = state.loop_instances.max(state.instances);
            }
            // A step the operator skipped keeps what finished.
            // ponytail: a count, so with several instances a success after a failed one is
            // dropped when the item ends; a set of instances would keep it.
            let skipped = state.status == NodeStatus::Skipped && state.skip_reason.is_none();
            if skipped && !beaten.contains(&state.node_id) {
                let done = state.agent_instances.iter().take_while(|a| a.succeeded);
                state.loop_instances = state.loop_instances.max(done.count() as u32);
            }
            state.reset();
        }
    }
    // Going back to before the loop runs the whole loop again, so those keep counting: they would
    // never reach their limit otherwise.
    let within: Vec<String> = body
        .iter()
        .flat_map(|from| body.iter().map(move |to| format!("{from}->{to}")))
        .collect();
    run.condition_loops.retain(|key, _| !within.contains(key));
    for (edge, used) in run.flow.rework_edges.iter().zip(&mut run.rework_loops) {
        if body.contains(&edge.from) && body.contains(&edge.to) {
            *used = 0;
        }
    }
    run.rework_notes.retain(|note| !body.contains(&note.to));
    for revision in &mut run.plan_revisions {
        revision.settled |= body.contains(&revision.target);
    }
}

/// Where a writer starts when its own branch holds work to go on from, left by an earlier item of
/// a loop or by the round a rework corrects: there.
pub(super) fn writer_start(run: &Run, id: &str, instance: u32) -> Option<String> {
    let state = run.node(id)?;
    // Joined work is found on the run branch, unless that branch was started over.
    let joined = state.kept_joined && run.run_branch_created;
    let kept = if joined { 0 } else { state.kept_instances };
    if instance >= state.loop_instances.max(kept) {
        return None;
    }
    Some(worker_branch(&run.id, id, instance))
}

/// The branches a repeated step merges beside the writers before it, from the second item on:
/// the writers after it in the loop, which hold the earlier items of those steps, and, for a
/// writer that goes on from its own branch (`own`), the run branch when a join comes before it
/// or after it in the loop. A join that did not run leaves the own branch as the only copy.
pub(super) fn carried(run: &Run, id: &str, own: bool) -> (Option<String>, Vec<String>) {
    let nodes = &run.flow.nodes;
    let Some(owner) = loops::owner(nodes, id) else {
        return (None, Vec::new());
    };
    let body = loops::body(nodes, owner);
    let after = downstream(nodes, id);
    let joined_after = nodes
        .iter()
        .any(|n| joins(n) && body.contains(&n.id) && after.contains(&n.id));
    let run_branch = (own && (joined_after || after_join(run, id))).then(|| run.branch.clone());
    let later = after
        .into_iter()
        .filter(|n| n != id && body.contains(n))
        .filter(|n| {
            run.flow_node(n)
                .filter(|f| f.kind == NodeKind::Agent)
                .and_then(|f| {
                    let mut profiles = run.profiles.iter();
                    profiles.find(|p| Some(&p.id) == f.profile_id.as_ref())
                })
                .is_some_and(writes)
        })
        .flat_map(|n| {
            let count = run.node(&n).map_or(0, |s| s.loop_instances);
            (0..count).map(move |i| worker_branch(&run.id, &n, i))
        })
        .collect();
    (run_branch, later)
}
