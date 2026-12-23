//! Builds the external action job of a workflow step from its configuration.

use std::collections::BTreeMap;
use std::path::Path;

use super::ActionJob;
use crate::model::{FlowNode, NodeKind, ProjectDestination, ToolPolicy};
use crate::run::expr::{ExprContext, SinkKind, render_template};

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
