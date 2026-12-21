//! Isolated single-node debugging runner and `ActionJob` builder.
//!
//! External actions default to `simulate_external = true` so debugging never sends accidental
//! HTTP requests, GitHub mutations, or Discord messages, and never mutates the original run.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::model::{
    EffectRecord, EffectStatus, FlowNode, NodeKind, NodeTestRequest, NodeTestResult,
    ProjectDestination, Taint, ToolPolicy, TypedValue, ValueType,
};
use crate::run::dynamic::condition;
use crate::run::expr::{ExprContext, SinkKind, eval_bool, eval_expr, render_template};
use crate::run::nodes::{ActionJob, execute_file_node, execute_transform_node, simulate_action};
use crate::secrets::SecretBackend;

/// Builds an `ActionJob` from `node` and `ctx`, enforcing taint checks on URLs, paths, and args.
pub fn build_action_job(
    node: &FlowNode,
    ctx: &ExprContext,
    project_root: &Path,
    workdir: &Path,
    policy: &ToolPolicy,
    destinations: &[ProjectDestination],
) -> Result<ActionJob, &'static str> {
    match node.kind {
        NodeKind::Command => {
            let (program, _) = render_template(
                node.config.command.program.trim(),
                ctx,
                SinkKind::CommandArg,
            )?;
            let mut args = Vec::with_capacity(node.config.command.args.len());
            for raw in &node.config.command.args {
                let (rendered, _) = render_template(raw, ctx, SinkKind::CommandArg)?;
                args.push(rendered);
            }
            let cwd = if node.config.command.cwd.trim().is_empty() {
                workdir.to_path_buf()
            } else {
                let (rel, _) =
                    render_template(node.config.command.cwd.trim(), ctx, SinkKind::UrlOrPath)?;
                if !crate::run::workspace::is_safe_rel_path(&rel) {
                    return Err("unsafe_path");
                }
                workdir.join(rel)
            };
            Ok(ActionJob::Command {
                node_id: node.id.clone(),
                program,
                args,
                project_root: project_root.to_path_buf(),
                cwd,
                denied_commands: policy.denied_commands.clone(),
                inherit_env: policy.inherit_env.clone(),
                timeout_seconds: node.timeout_seconds,
            })
        }
        NodeKind::HttpRequest => {
            let dest_id = node.config.http.destination_id.trim();
            let destination = destinations
                .iter()
                .find(|d| d.id == dest_id)
                .cloned()
                .ok_or("destination_not_found")?;
            let (path, _) = render_template(&node.config.http.path, ctx, SinkKind::UrlOrPath)?;
            let mut headers = BTreeMap::new();
            for (k, v) in &node.config.http.headers {
                let (rendered, _) = render_template(v, ctx, SinkKind::FileOrBody)?;
                headers.insert(k.clone(), rendered);
            }
            let body = if node.config.http.body_template.is_empty() {
                None
            } else {
                let (rendered, _) =
                    render_template(&node.config.http.body_template, ctx, SinkKind::FileOrBody)?;
                Some(rendered)
            };
            Ok(ActionJob::HttpRequest {
                node_id: node.id.clone(),
                destination,
                project_root: project_root.to_path_buf(),
                method: node.config.http.method,
                path,
                headers,
                body,
            })
        }
        NodeKind::GitHub => {
            let cfg = &node.config.github;
            let number = if cfg.number.trim().is_empty() {
                None
            } else {
                let (rendered, _) = render_template(cfg.number.trim(), ctx, SinkKind::CommandArg)?;
                rendered.trim().parse::<u64>().ok()
            };
            let (title, _) = render_template(&cfg.title_template, ctx, SinkKind::Message)?;
            let (body, _) = render_template(&cfg.body_template, ctx, SinkKind::Message)?;
            let (branch, _) = render_template(&cfg.branch, ctx, SinkKind::UrlOrPath)?;
            Ok(ActionJob::GitHub {
                node_id: node.id.clone(),
                op: cfg.op,
                project_root: project_root.to_path_buf(),
                workdir: workdir.to_path_buf(),
                number,
                title,
                body,
                branch,
                labels: cfg.labels.clone(),
                state: cfg.state.clone(),
                inherit_env: policy.inherit_env.clone(),
                timeout_seconds: node.timeout_seconds,
            })
        }
        NodeKind::DiscordWebhook => {
            let dest_id = node.config.discord.destination_id.trim();
            let destination = destinations
                .iter()
                .find(|d| d.id == dest_id)
                .ok_or("destination_not_found")?;
            let crate::model::DestinationKind::DiscordWebhook { secret_id } = &destination.kind
            else {
                return Err("destination_not_allowed");
            };
            let (message, _) = render_template(
                &node.config.discord.message_template,
                ctx,
                SinkKind::Message,
            )?;
            Ok(ActionJob::DiscordWebhook {
                node_id: node.id.clone(),
                secret_id: secret_id.clone(),
                project_root: project_root.to_path_buf(),
                message,
            })
        }
        _ => Err("node_not_runnable"),
    }
}

/// Runs one node in isolation using editable/replayed inputs without touching any stored run.
pub fn run_isolated_node_test(
    node: &FlowNode,
    req: &NodeTestRequest,
    project_root: &Path,
    policy: &ToolPolicy,
    destinations: &[ProjectDestination],
    secrets: &dyn SecretBackend,
) -> NodeTestResult {
    let ctx = ExprContext::from_maps(req.inputs.clone(), req.run_inputs.clone());
    let fail = |code: &'static str| NodeTestResult {
        node_id: node.id.clone(),
        ok: false,
        simulated: req.simulate_external,
        error_code: Some(code.to_owned()),
        outputs: BTreeMap::new(),
        effect: None,
        file_changes: Vec::new(),
        preview: code.to_owned(),
    };

    match node.kind {
        NodeKind::File => {
            match execute_file_node(
                project_root,
                "debug-preview",
                &node.id,
                &node.config.file,
                node.config.file_output,
                &policy.denied_paths,
                &ctx,
                req.simulate_external,
            ) {
                Ok((outputs, file_changes)) => NodeTestResult {
                    node_id: node.id.clone(),
                    ok: true,
                    simulated: req.simulate_external,
                    error_code: None,
                    outputs,
                    effect: None,
                    file_changes,
                    preview: "file_step_completed".into(),
                },
                Err(code) => fail(code),
            }
        }
        NodeKind::Transform => match execute_transform_node(&node.config.transform, &ctx) {
            Ok(outputs) => {
                let preview = outputs
                    .get("text")
                    .and_then(|v| v.value.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(500)
                    .collect();
                NodeTestResult {
                    node_id: node.id.clone(),
                    ok: true,
                    simulated: true,
                    error_code: None,
                    outputs,
                    effect: None,
                    file_changes: Vec::new(),
                    preview,
                }
            }
            Err(code) => fail(code),
        },
        NodeKind::Loop => match eval_expr(&node.config.loop_cfg.items_expr, &ctx) {
            Ok(tv) => {
                let mut items = match tv.value {
                    Value::Array(arr) => arr,
                    Value::Null => Vec::new(),
                    other => vec![other],
                };
                items.truncate(node.config.loop_cfg.max_iterations.clamp(1, 500) as usize);
                let count = items.len();
                let mut outputs = BTreeMap::new();
                outputs.insert(
                    "items".into(),
                    TypedValue::new(ValueType::List, Value::Array(items), tv.taint),
                );
                outputs.insert(
                    "count".into(),
                    TypedValue::new(ValueType::Number, Value::from(count as u64), Taint::Trusted),
                );
                NodeTestResult {
                    node_id: node.id.clone(),
                    ok: true,
                    simulated: true,
                    error_code: None,
                    outputs,
                    effect: None,
                    file_changes: Vec::new(),
                    preview: format!("{count} iteration(s)"),
                }
            }
            Err(code) => fail(code),
        },
        NodeKind::Condition => {
            if node.config.condition.rule == crate::model::ConditionRule::Expression {
                match eval_bool(&node.config.condition.expression, &ctx) {
                    Ok((result, taint)) => {
                        let when = if result { "true" } else { "false" };
                        let mut outputs = BTreeMap::new();
                        outputs.insert(
                            "matched".into(),
                            TypedValue::new(ValueType::Text, Value::String(when.into()), taint),
                        );
                        NodeTestResult {
                            node_id: node.id.clone(),
                            ok: true,
                            simulated: true,
                            error_code: None,
                            outputs,
                            effect: None,
                            file_changes: Vec::new(),
                            preview: format!("expression evaluated to {when}"),
                        }
                    }
                    Err(code) => fail(code),
                }
            } else {
                let _ = condition::WHEN_APPROVED;
                NodeTestResult {
                    node_id: node.id.clone(),
                    ok: true,
                    simulated: true,
                    error_code: None,
                    outputs: BTreeMap::new(),
                    effect: None,
                    file_changes: Vec::new(),
                    preview: "condition_preview".into(),
                }
            }
        }
        NodeKind::Command | NodeKind::HttpRequest | NodeKind::GitHub | NodeKind::DiscordWebhook => {
            let job = match build_action_job(
                node,
                &ctx,
                project_root,
                project_root,
                policy,
                destinations,
            ) {
                Ok(j) => j,
                Err(code) => return fail(code),
            };
            if req.simulate_external {
                let sim = simulate_action(&job);
                let effect = EffectRecord {
                    id: format!("eff-sim-{}", node.id),
                    node_id: node.id.clone(),
                    kind: job.kind_key().to_owned(),
                    summary: job.summary(),
                    status: EffectStatus::Simulated,
                    external_ref: sim.external_ref,
                    recorded_at: String::new(),
                };
                NodeTestResult {
                    node_id: node.id.clone(),
                    ok: true,
                    simulated: true,
                    error_code: None,
                    outputs: sim.outputs,
                    effect: Some(effect),
                    file_changes: Vec::new(),
                    preview: sim.preview,
                }
            } else {
                match crate::run::nodes::execute_real_action(&job, secrets) {
                    Ok(res) => {
                        let effect = EffectRecord {
                            id: format!("eff-real-{}", node.id),
                            node_id: node.id.clone(),
                            kind: job.kind_key().to_owned(),
                            summary: job.summary(),
                            status: EffectStatus::Succeeded,
                            external_ref: res.external_ref,
                            recorded_at: String::new(),
                        };
                        NodeTestResult {
                            node_id: node.id.clone(),
                            ok: true,
                            simulated: false,
                            error_code: None,
                            outputs: res.outputs,
                            effect: Some(effect),
                            file_changes: Vec::new(),
                            preview: res.preview,
                        }
                    }
                    Err(code) => fail(code),
                }
            }
        }
        NodeKind::Agent => {
            let (prompt, _) =
                match render_template(&node.config.prompt_template, &ctx, SinkKind::Prompt) {
                    Ok(v) => v,
                    Err(code) => return fail(code),
                };
            let mut outputs = BTreeMap::new();
            outputs.insert(
                "summary".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(format!("[simulated agent] {prompt}")),
                    Taint::Trusted,
                ),
            );
            NodeTestResult {
                node_id: node.id.clone(),
                ok: true,
                simulated: true,
                error_code: None,
                outputs,
                effect: None,
                file_changes: Vec::new(),
                preview: prompt.chars().take(500).collect(),
            }
        }
        _ => fail("node_not_runnable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        DestinationKind, DiscordNodeConfig, FileFormat, FileNodeConfig, FileOp, FileOutputPolicy,
        ProjectDestination, TransformNodeConfig, TransformOp,
    };
    use crate::project::tests::Scratch;
    use crate::secrets::InMemorySecrets;
    use serde_json::json;

    #[test]
    fn simulated_discord_test_sends_nothing_and_preserves_preview() {
        let dir = Scratch::new("debug-discord");
        let secrets = InMemorySecrets::default();
        secrets.seed(&dir.0, "sec-d", "https://discord.com/api/webhooks/1/tok");
        let dest = ProjectDestination {
            id: "dst-d".into(),
            name: "Alerts".into(),
            kind: DestinationKind::DiscordWebhook {
                secret_id: "sec-d".into(),
            },
            enabled: true,
            ..ProjectDestination::default()
        };
        let mut node = FlowNode::new("notify", NodeKind::DiscordWebhook);
        node.config.discord = DiscordNodeConfig {
            destination_id: "dst-d".into(),
            message_template: "PR #{{ship.pr_number}} · tests {{checks.status}}".into(),
        };
        let mut inputs = BTreeMap::new();
        let mut ship = BTreeMap::new();
        ship.insert(
            "pr_number".into(),
            TypedValue::new(ValueType::Number, json!(42), Taint::Trusted),
        );
        let mut checks = BTreeMap::new();
        checks.insert(
            "status".into(),
            TypedValue::new(ValueType::Text, json!("passed"), Taint::Trusted),
        );
        inputs.insert("ship".into(), ship);
        inputs.insert("checks".into(), checks);

        let res = run_isolated_node_test(
            &node,
            &NodeTestRequest {
                node_id: "notify".into(),
                inputs,
                run_inputs: BTreeMap::new(),
                simulate_external: true,
            },
            &dir.0,
            &ToolPolicy::default(),
            &[dest],
            &secrets,
        );
        assert!(res.ok);
        assert!(res.simulated);
        assert_eq!(res.effect.unwrap().status, EffectStatus::Simulated);
        assert!(res.preview.contains("PR #42 · tests passed"));
    }

    #[test]
    fn file_and_transform_isolated_tests_roundtrip() {
        let dir = Scratch::new("debug-file-transform");
        std::fs::write(dir.0.join("items.csv"), "name,score\nA,10\nB,20\n").unwrap();
        let mut read_node = FlowNode::new("read", NodeKind::File);
        read_node.config.file = FileNodeConfig {
            op: FileOp::Read,
            path: "items.csv".into(),
            format: FileFormat::Csv,
            content_template: String::new(),
        };
        read_node.config.file_output = FileOutputPolicy::RunOnly;

        let read_res = run_isolated_node_test(
            &read_node,
            &NodeTestRequest {
                node_id: "read".into(),
                simulate_external: true,
                ..NodeTestRequest::default()
            },
            &dir.0,
            &ToolPolicy::default(),
            &[],
            &InMemorySecrets::default(),
        );
        assert!(read_res.ok);
        let mut inputs = BTreeMap::new();
        inputs.insert("read".into(), read_res.outputs);

        let mut agg = FlowNode::new("agg", NodeKind::Transform);
        agg.config.transform = TransformNodeConfig {
            op: TransformOp::Aggregate,
            input_expr: "{{read.data}}".into(),
            field: "score".into(),
            ..TransformNodeConfig::default()
        };
        let agg_res = run_isolated_node_test(
            &agg,
            &NodeTestRequest {
                node_id: "agg".into(),
                inputs,
                simulate_external: true,
                ..NodeTestRequest::default()
            },
            &dir.0,
            &ToolPolicy::default(),
            &[],
            &InMemorySecrets::default(),
        );
        assert!(agg_res.ok);
        assert_eq!(agg_res.outputs["data"].value["sum"], json!(30.0));
        assert_eq!(agg_res.outputs["count"].value, json!(2));
    }
}
