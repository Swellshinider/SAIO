//! Engine runners for `File`, `Transform`, and external action nodes (`Command`,
//! `HttpRequest`, `GitHub`, `DiscordWebhook`) with `EffectRecord` tracking.

use super::*;
use crate::run::expr::ExprContext;
use crate::run::nodes;

impl Engine {
    pub(super) fn run_file_node(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let Some(root) = self
            .backend
            .project_root()
            .map(std::path::Path::to_path_buf)
        else {
            self.block(run, i, "worktree_failed")?;
            return Ok(true);
        };
        let ctx = ExprContext::from_run(run, &node.id);
        match nodes::execute_file_node(
            &root,
            &run.id,
            &node.id,
            &node.config.file,
            node.config.file_output,
            &run.tool_policy.denied_paths,
            &ctx,
        ) {
            Ok((outputs, changes)) => {
                run.nodes[i].outputs = outputs;
                if !changes.is_empty()
                    && self.record_file_changes(run, i, &node.id, changes, true)?
                {
                    return Ok(true);
                }
                run.nodes[i].reports = vec![format!("file: {}", node.config.file.path)];
                self.succeed(run, i)?;
                Ok(true)
            }
            Err(code) => {
                self.block(run, i, code)?;
                Ok(true)
            }
        }
    }

    pub(super) fn run_transform_node(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let ctx = ExprContext::from_run(run, &node.id);
        match nodes::execute_transform_node(&node.config.transform, &ctx) {
            Ok(outputs) => {
                let preview = outputs
                    .get("text")
                    .and_then(|v| v.value.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(2000)
                    .collect::<String>();
                run.nodes[i].outputs = outputs;
                run.nodes[i].reports = vec![preview];
                self.succeed(run, i)?;
                Ok(true)
            }
            Err(code) => {
                self.block(run, i, code)?;
                Ok(true)
            }
        }
    }

    pub(super) fn launch_action(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let Some(root) = self
            .backend
            .project_root()
            .map(std::path::Path::to_path_buf)
        else {
            self.block(run, i, "worktree_failed")?;
            return Ok(true);
        };
        let destinations = self.store.destinations().unwrap_or_default();
        let ctx = ExprContext::from_run(run, &node.id);
        let job = match nodes::build_action_job(
            node,
            &ctx,
            &root,
            &root,
            &run.tool_policy,
            &destinations,
        ) {
            Ok(job) => job,
            Err(code) => {
                self.block(run, i, code)?;
                return Ok(true);
            }
        };

        let state = &mut run.nodes[i];
        state.status = NodeStatus::Running;
        state.round += 1;
        state.instances = 1;
        state.launched = 1;
        state.finished = 0;
        state.cleared = false;
        state.approval_id = None;
        state.failure = None;
        let round = state.round;
        let effect_id = format!("eff-{}-{round}", node.id);
        let now = self.store.now().unwrap_or_default();
        run.effects.push(EffectRecord {
            id: effect_id.clone(),
            node_id: node.id.clone(),
            kind: job.kind_key().to_owned(),
            summary: job.summary(),
            status: EffectStatus::Uncertain,
            external_ref: None,
            recorded_at: now,
        });
        self.event(
            run,
            Actor::System,
            EventKind::NodeStarted,
            Some(&node.id),
            None,
        )?;
        let launch = Launch::Action {
            job: Box::new(job),
            effect_id,
        };
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            node.timeout_seconds,
            Arc::new(AtomicBool::new(false)),
        );
        self.stage(flight, launch);
        Ok(true)
    }

    pub(super) fn finish_action(
        &mut self,
        run: &mut Run,
        i: usize,
        node_id: &str,
        result: std::result::Result<(String, nodes::ActionResult), (String, Failure)>,
    ) -> Result<()> {
        match result {
            Ok((effect_id, res)) => {
                if let Some(rec) = run.effects.iter_mut().find(|e| e.id == effect_id) {
                    rec.status = EffectStatus::Succeeded;
                    rec.external_ref = res.external_ref;
                }
                let state = &mut run.nodes[i];
                state.outputs = res.outputs;
                state.reports = vec![res.preview];
                state.finished = 1;
                state.status = NodeStatus::Succeeded;
                self.event(
                    run,
                    Actor::System,
                    EventKind::NodeSucceeded,
                    Some(node_id),
                    None,
                )
            }
            Err((effect_id, code)) => {
                if let Some(rec) = run.effects.iter_mut().find(|e| e.id == effect_id) {
                    // Keep `Uncertain` when the failure happened after the external request might
                    // have been sent (e.g. HTTP timeout/network failure), otherwise mark Failed.
                    rec.status =
                        if matches!(code, "http_failed" | "timeout" | "crashed" | "cancelled") {
                            EffectStatus::Uncertain
                        } else {
                            EffectStatus::Failed
                        };
                }
                run.nodes[i].finished = 1;
                self.event(
                    run,
                    Actor::System,
                    EventKind::NodeFailed,
                    Some(node_id),
                    Some(code),
                )?;
                self.block(run, i, code)
            }
        }
    }

    pub(super) fn output(
        &self,
        run: &mut Run,
        i: usize,
        port: &str,
        value_type: ValueType,
        value: serde_json::Value,
        taint: Taint,
    ) {
        let value = TypedValue::new(value_type, value, taint);
        run.nodes[i].outputs.insert(port.to_owned(), value);
    }

    pub(super) fn record_agent_outputs(&self, run: &mut Run, i: usize, report_text: &str) {
        let schema = run
            .flow
            .nodes
            .get(i)
            .and_then(|n| n.profile_id.as_ref())
            .and_then(|id| run.profiles.iter().find(|p| &p.id == id))
            .map(|p| p.output_schema.as_str())
            .unwrap_or("");
        let extracted = crate::run::expr::extract_agent_outputs(schema, report_text);
        run.nodes[i].outputs.extend(extracted);
    }
}
