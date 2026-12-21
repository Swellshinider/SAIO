//! Engine runners for `Loop`, `File`, `Transform`, and external action nodes (`Command`,
//! `HttpRequest`, `GitHub`, `DiscordWebhook`) with `EffectRecord` tracking and debug pausing.

use super::*;
use crate::run::debug;
use crate::run::expr::{ExprContext, eval_expr};
use crate::run::nodes;

impl Engine {
    /// Returns `true` when `run.debug` requests pausing before executing `node_id`.
    pub(super) fn should_pause_for_debug(
        &mut self,
        run: &mut Run,
        i: usize,
        node_id: &str,
    ) -> Result<bool> {
        if !run.debug.enabled {
            return Ok(false);
        }
        if run.debug.resume_node.as_deref() == Some(node_id) {
            // One-shot bypass granted by DebugStepOver / DebugContinue.
            run.debug.resume_node = None;
            return Ok(false);
        }
        let hit_bp = run.debug.breakpoints.iter().any(|b| b == node_id);
        let step_pause = run.debug.step_mode;
        if !(hit_bp || step_pause) {
            return Ok(false);
        }
        run.debug.paused_at_node = Some(node_id.to_owned());
        run.nodes[i].status = NodeStatus::AwaitingApproval;
        run.nodes[i].failure = Some("breakpoint_paused".into());
        self.event(
            run,
            Actor::System,
            EventKind::NodeBlocked,
            Some(node_id),
            Some("breakpoint_paused"),
        )?;
        Ok(true)
    }

    pub(super) fn run_loop_node(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let ctx = ExprContext::from_run(run);
        let max_iter = node.config.loop_cfg.max_iterations.clamp(1, 500) as usize;
        match eval_expr(&node.config.loop_cfg.items_expr, &ctx) {
            Ok(tv) => {
                let mut items = match tv.value {
                    serde_json::Value::Array(arr) => arr,
                    serde_json::Value::Null => Vec::new(),
                    other => vec![other],
                };
                items.truncate(max_iter);
                let count = items.len();
                let state = &mut run.nodes[i];
                state.outputs.insert(
                    "items".into(),
                    TypedValue::new(ValueType::List, serde_json::Value::Array(items), tv.taint),
                );
                state.outputs.insert(
                    "count".into(),
                    TypedValue::new(
                        ValueType::Number,
                        serde_json::Value::from(count as u64),
                        Taint::Trusted,
                    ),
                );
                state.reports = vec![format!("loop: {count} item(s)")];
                self.succeed(run, i)?;
                Ok(true)
            }
            Err(code) => {
                self.block(run, i, code)?;
                Ok(true)
            }
        }
    }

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
        let simulate = self.effective_simulate(run, &node.id);
        let ctx = ExprContext::from_run(run);
        match nodes::execute_file_node(
            &root,
            &run.id,
            &node.id,
            &node.config.file,
            node.config.file_output,
            &run.tool_policy.denied_paths,
            &ctx,
            simulate,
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
        let ctx = ExprContext::from_run(run);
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

    fn effective_simulate(&mut self, run: &mut Run, node_id: &str) -> bool {
        if !run.debug.enabled {
            return false;
        }
        if run.debug.real_once_node.as_deref() == Some(node_id) {
            run.debug.real_once_node = None;
            return false;
        }
        run.debug.simulate_external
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
        let ctx = ExprContext::from_run(run);
        let job = match debug::build_action_job(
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
        let simulate = self.effective_simulate(run, &node.id);
        if simulate {
            let sim = nodes::simulate_action(&job);
            let now = self.store.now().unwrap_or_default();
            run.effects.push(EffectRecord {
                id: format!("eff-{}-{}", node.id, run.nodes[i].round + 1),
                node_id: node.id.clone(),
                kind: job.kind_key().to_owned(),
                summary: job.summary(),
                status: EffectStatus::Simulated,
                external_ref: sim.external_ref,
                recorded_at: now,
            });
            run.nodes[i].outputs = sim.outputs;
            run.nodes[i].reports = vec![sim.preview];
            self.succeed(run, i)?;
            return Ok(true);
        }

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
                    rec.status = if matches!(code, "http_failed" | "timeout" | "crashed") {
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
