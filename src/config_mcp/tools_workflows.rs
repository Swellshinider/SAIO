//! Workflow MCP tools (list, get, templates, schema, validate, save with auto-layout, delete).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::defaults;
use crate::error::{Error, Result};
use crate::flow::{self, Severity};
use crate::model::*;
use crate::providers;
use crate::run::{agent, dynamic};

use super::mcp::{Context, opt_str, opt_u32, parse_json_field, req_str, schema, tool_def};
use super::schema::{auto_layout_flow, permission_reason_explanation, workflow_schema};

pub(super) fn definitions() -> Vec<Value> {
    vec![
        tool_def(
            "saio_list_workflows",
            "List all app-wide workflows with version and step summary.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_get_workflow",
            "Get a full workflow definition by id, optionally at a specific historical version.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "version": {"type": "integer", "description": "Optional version number."}
                }),
                &["id"],
            ),
        ),
        tool_def(
            "saio_list_workflow_templates",
            "List built-in starter workflow templates populated with the current agent profiles.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_get_workflow_schema",
            "Return the complete JSON schema, enum values, and examples for SAIO workflows.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_validate_workflow",
            "Validate a workflow definition (graph, node configs, profiles, dynamic wiring, and client permission enforceability against the active project tool policy) without saving. Returns `valid`, `runnable`, `errors`, `warnings`, and `run_blockers`.",
            schema(
                json!({
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "nodes": {"type": "array", "items": {"type": "object"}},
                    "rework_edges": {"type": "array", "items": {"type": "object"}},
                    "settings": {"type": "object"}
                }),
                &["name", "nodes"],
            ),
        ),
        tool_def(
            "saio_save_workflow",
            "Validate and save a workflow (omit id to create, pass id to update). Automatically computes canvas layout when layout is omitted or empty. Returns `workflow`, `runnable`, `warnings`, and `run_blockers`.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "nodes": {"type": "array", "items": {"type": "object"}},
                    "rework_edges": {"type": "array", "items": {"type": "object"}},
                    "settings": {"type": "object"},
                    "layout": {"type": "object", "description": "Optional map of node_id -> [x, y] canvas coordinates."}
                }),
                &["name", "nodes"],
            ),
        ),
        tool_def(
            "saio_delete_workflow",
            "Delete a workflow by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
    ]
}

pub(super) fn call(ctx: &Context<'_>, name: &str, args: &Value) -> Option<Result<Value>> {
    Some(match name {
        "saio_list_workflows" => list_workflows(ctx),
        "saio_get_workflow" => get_workflow(ctx, args),
        "saio_list_workflow_templates" => list_workflow_templates(ctx),
        "saio_get_workflow_schema" => Ok(workflow_schema()),
        "saio_validate_workflow" => validate_workflow(ctx, args),
        "saio_save_workflow" => save_workflow(ctx, args),
        "saio_delete_workflow" => delete_workflow(ctx, args),
        _ => return None,
    })
}

fn list_workflows(ctx: &Context<'_>) -> Result<Value> {
    let flows = ctx.open_app_store()?.flows()?;
    let items: Vec<Value> = flows
        .into_iter()
        .map(|f| {
            json!({
                "id": f.id,
                "name": f.name,
                "description": f.description,
                "version": f.version,
                "updated_at": f.updated_at,
                "nodes": f.nodes.iter().map(|n| json!({
                    "id": n.id,
                    "kind": n.kind.key(),
                    "profile_id": n.profile_id,
                    "depends_on": n.depends_on,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({"workflows": items}))
}

fn get_workflow(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "flow_invalid")?;
    let app = ctx.open_app_store()?;
    let flow = match opt_u32(args, "version")? {
        Some(ver) => app.flow_at_version(id, ver)?,
        None => app.flow(id)?,
    };
    Ok(serde_json::to_value(flow)?)
}

fn template_json(template_id: &str, flow: FlowInput) -> Value {
    json!({
        "template_id": template_id,
        "name": flow.name,
        "description": flow.description,
        "nodes": flow.nodes,
        "rework_edges": flow.rework_edges,
        "settings": flow.settings,
    })
}

fn list_workflow_templates(ctx: &Context<'_>) -> Result<Value> {
    let agents = ctx.open_app_store()?.agents()?;
    Ok(json!({
        "templates": [
            template_json("plan_build_review", defaults::template_plan_build_review(&agents)),
            template_json("conditional_routing", defaults::template_conditional_routing(&agents)),
            template_json("autonomous_pr_ci", defaults::template_autonomous_pr_ci(&agents)),
        ]
    }))
}

/// Parses a `FlowNode` allowing omitted optional fields to take `FlowNode::new` defaults.
fn parse_node(raw: &Value) -> Result<FlowNode> {
    let id = raw
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Validation("flow_invalid"))?;
    let kind: NodeKind = raw
        .get("kind")
        .ok_or(Error::Validation("flow_invalid"))
        .and_then(|v| {
            serde_json::from_value(v.clone()).map_err(|_| Error::Validation("flow_invalid"))
        })?;

    let mut node = FlowNode::new(id, kind);
    if let Some(pid) = raw.get("profile_id") {
        node.profile_id = if pid.is_null() {
            None
        } else {
            pid.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
    }
    if let Some(deps) = raw.get("depends_on") {
        node.depends_on =
            serde_json::from_value(deps.clone()).map_err(|_| Error::Validation("flow_invalid"))?;
    }
    if let Some(spawn) = raw.get("spawn") {
        node.spawn =
            serde_json::from_value(spawn.clone()).map_err(|_| Error::Validation("flow_invalid"))?;
    }
    if let Some(timeout) = raw.get("timeout_seconds") {
        node.timeout_seconds = serde_json::from_value(timeout.clone())
            .map_err(|_| Error::Validation("flow_invalid"))?;
    }
    if let Some(on_failure) = raw.get("on_failure") {
        node.on_failure = serde_json::from_value(on_failure.clone())
            .map_err(|_| Error::Validation("flow_invalid"))?;
    }
    if let Some(approval) = raw.get("approval_required").and_then(Value::as_bool) {
        node.approval_required = approval;
    }
    if let Some(start_when) = raw.get("start_when") {
        node.start_when = serde_json::from_value(start_when.clone())
            .map_err(|_| Error::Validation("flow_invalid"))?;
    }
    if let Some(cfg) = raw.get("config") {
        node.config = parse_node_config(cfg)?;
    }
    Ok(node)
}

/// Merges a partial `NodeConfig` JSON object onto `NodeConfig::default()` so callers only need
/// to specify the fields relevant to their node kind.
fn parse_node_config(raw: &Value) -> Result<NodeConfig> {
    let mut base = serde_json::to_value(NodeConfig::default())?;
    if let (Some(base_map), Some(patch_map)) = (base.as_object_mut(), raw.as_object()) {
        for (k, v) in patch_map {
            base_map.insert(k.clone(), v.clone());
        }
    } else {
        return Err(Error::Validation("flow_invalid"));
    }
    serde_json::from_value(base).map_err(|_| Error::Validation("flow_invalid"))
}

fn parse_flow_input(args: &Value) -> Result<FlowInput> {
    let name = req_str(args, "name", "name_required")?.trim().to_owned();
    let description = opt_str(args, "description")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let raw_nodes = args
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or(Error::Validation("flow_invalid"))?;
    let mut nodes = Vec::with_capacity(raw_nodes.len());
    for raw in raw_nodes {
        nodes.push(parse_node(raw)?);
    }
    let rework_edges: Vec<ReworkEdge> =
        parse_json_field(args, "rework_edges", "flow_invalid")?.unwrap_or_default();
    let settings: FlowSettings = match args.get("settings") {
        None | Some(Value::Null) => FlowSettings::default(),
        Some(raw) => {
            let mut base = serde_json::to_value(FlowSettings::default())?;
            if let (Some(base_map), Some(patch_map)) = (base.as_object_mut(), raw.as_object()) {
                for (k, v) in patch_map {
                    base_map.insert(k.clone(), v.clone());
                }
            } else {
                return Err(Error::Validation("flow_invalid"));
            }
            serde_json::from_value(base).map_err(|_| Error::Validation("flow_invalid"))?
        }
    };
    Ok(FlowInput {
        name,
        description,
        nodes,
        rework_edges,
        settings,
    })
}

fn issue_json(issue: &flow::FlowIssue) -> Value {
    let params: BTreeMap<&str, &str> = issue.params.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let explanation = match issue.code {
        flow::IssueCode::Cycle => {
            "Forward depends_on edges form a cycle; use Condition branches or rework_edges for loops."
        }
        flow::IssueCode::NoTerminal => {
            "Every node has a dependent; at least one node must be terminal."
        }
        flow::IssueCode::ReworkUnbounded => {
            "Rework edge or loop branch must target an ancestor with 1 <= max_loops <= settings.max_rework_loops."
        }
        flow::IssueCode::ConcurrencyExceeded => {
            "Stage concurrency exceeds settings.max_concurrency."
        }
        flow::IssueCode::Disconnected => "Workflow graph has multiple disconnected components.",
        flow::IssueCode::PerItemWithoutFanout => {
            "per_plan_item agent has no upstream dynamic_fanout step."
        }
        flow::IssueCode::MissingProfile => "Referenced agent profile is missing or disabled.",
        flow::IssueCode::InvalidSpawn => {
            "Spawn counts are invalid or exceed profile.limits.max_instances."
        }
        flow::IssueCode::InvalidSettings => "Workflow settings field is out of range.",
        flow::IssueCode::InvalidCondition => {
            "Condition branches, targets, or expression are invalid."
        }
        flow::IssueCode::InvalidNodeConfig => {
            "A node configuration field is missing, unsafe, or invalid."
        }
        flow::IssueCode::LoopNoTarget => {
            "Loop target_node is missing or not downstream of the loop."
        }
        flow::IssueCode::LoopNested => "Nested loops are not supported.",
        flow::IssueCode::LoopShared => {
            "A step is reachable from both the repeated body and post-loop path."
        }
        flow::IssueCode::LoopBack => "A repeated step routes back to its own loop.",
        flow::IssueCode::WillNotStart => {
            "Dynamic wiring or publishing rule prevents the run from starting."
        }
        flow::IssueCode::PermissionNotEnforceable => {
            "An agent profile on this step asks for permissions its client cannot enforce in a workflow run."
        }
        flow::IssueCode::EmptyFlow => "Workflow must contain at least one node.",
    };
    json!({
        "code": issue.code.key(),
        "node_id": issue.node_id,
        "params": params,
        "explanation": explanation,
    })
}

fn run_validation(
    input: &FlowInput,
    agents: &[AgentProfile],
    policy: Option<&ToolPolicy>,
    provider_list: &[Provider],
) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut run_blockers = Vec::new();
    if input.name.trim().is_empty() {
        errors.push(json!({
            "code": "name_required",
            "node_id": null,
            "params": {},
            "explanation": "Workflow name is required."
        }));
    }
    let issues = flow::validate_with_policy(input, agents, policy);
    let mut has_will_not_start = false;
    for issue in &issues {
        if issue.code == flow::IssueCode::WillNotStart {
            has_will_not_start = true;
            run_blockers.push(issue_json(issue));
            continue;
        }
        if issue.code == flow::IssueCode::PermissionNotEnforceable {
            continue;
        }
        match issue.severity {
            Severity::Error => errors.push(issue_json(issue)),
            Severity::Warning => warnings.push(issue_json(issue)),
        }
    }
    if !has_will_not_start
        && !input.nodes.is_empty()
        && let Err(refusal) = dynamic::check(&input.nodes, agents)
    {
        let item = json!({
            "code": "will_not_start",
            "node_id": refusal.node,
            "params": {"rule": refusal.rule},
            "explanation": "Dynamic wiring or publishing rule prevents the run from starting."
        });
        errors.push(item.clone());
        run_blockers.push(item);
    }
    for perm in agent::check_flow_permissions(&input.nodes, agents, policy) {
        run_blockers.push(json!({
            "code": "permission_not_enforceable",
            "node_id": perm.node_id,
            "agent_id": perm.agent_id,
            "agent_name": perm.agent_name,
            "provider": perm.provider,
            "reason": perm.reason,
            "conflict_resolver": perm.conflict_resolver,
            "explanation": permission_reason_explanation(perm.reason, &perm.provider),
        }));
    }
    let check_active_agent = |blockers: &mut Vec<Value>,
                              node_id: &str,
                              profile: &AgentProfile,
                              conflict_resolver: bool| {
        if !profile.enabled {
            blockers.push(json!({
                "code": "agent_disabled",
                "node_id": node_id,
                "agent_id": profile.id,
                "agent_name": profile.name,
                "provider": profile.model_policy.provider,
                "reason": "agent_disabled",
                "conflict_resolver": conflict_resolver,
                "explanation": "Agent profile is disabled; enable it before running.",
            }));
        } else if !provider_list.is_empty()
            && let Some(code) = providers::not_ready(provider_list, &profile.model_policy.provider)
        {
            blockers.push(json!({
                "code": code,
                "node_id": node_id,
                "agent_id": profile.id,
                "agent_name": profile.name,
                "provider": profile.model_policy.provider,
                "reason": code,
                "conflict_resolver": conflict_resolver,
                "explanation": format!("Provider '{}' is not ready ({code}). Enable and test it in Settings → Providers.", profile.model_policy.provider),
            }));
        }
    };
    for node in &input.nodes {
        if let Some(cid) = crate::run::conflict_agent(node)
            && let Some(profile) = agents.iter().find(|a| a.id == cid)
        {
            check_active_agent(&mut run_blockers, &node.id, profile, true);
            let files = &profile.permissions.filesystem;
            if !files.write && !files.delete {
                run_blockers.push(json!({
                    "code": "conflict_no_agent",
                    "node_id": node.id,
                    "agent_id": profile.id,
                    "agent_name": profile.name,
                    "provider": profile.model_policy.provider,
                    "reason": "conflict_no_agent",
                    "conflict_resolver": true,
                    "explanation": "Conflict resolver agent must have write or delete filesystem permission.",
                }));
            }
        }
        let is_condition_agent = node.kind == NodeKind::Condition
            && node.config.condition.mode == ConditionMode::AgentDecision
            && node.profile_id.is_some();
        let writes_text = crate::run::step_writes_text(node);
        if node.kind != NodeKind::Agent && !is_condition_agent && !writes_text {
            continue;
        }
        let Some(pid) = node.profile_id.as_deref() else {
            continue;
        };
        let Some(profile) = agents.iter().find(|a| a.id == pid) else {
            continue;
        };
        check_active_agent(&mut run_blockers, &node.id, profile, false);
    }
    (errors, warnings, run_blockers)
}

fn validate_workflow(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let input = parse_flow_input(args)?;
    let app = ctx.open_app_store()?;
    let agents = app.agents()?;
    let provider_list = app.providers().unwrap_or_default();
    let policy = ctx
        .open_project_store()
        .ok()
        .and_then(|proj| proj.tool_policy().ok());
    let (errors, warnings, run_blockers) =
        run_validation(&input, &agents, policy.as_ref(), &provider_list);
    Ok(json!({
        "valid": errors.is_empty(),
        "runnable": errors.is_empty() && run_blockers.is_empty(),
        "errors": errors,
        "warnings": warnings,
        "run_blockers": run_blockers,
    }))
}

fn save_workflow(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let input = parse_flow_input(args)?;
    let app = ctx.open_app_store()?;
    let agents = app.agents()?;
    let provider_list = app.providers().unwrap_or_default();
    let policy = ctx
        .open_project_store()
        .ok()
        .and_then(|proj| proj.tool_policy().ok());
    let (errors, warnings, run_blockers) =
        run_validation(&input, &agents, policy.as_ref(), &provider_list);
    if !errors.is_empty() {
        return Err(Error::Validation("flow_invalid"));
    }

    let explicit_layout: Option<BTreeMap<String, [f32; 2]>> =
        parse_json_field(args, "layout", "flow_invalid")?;

    let existing_id = opt_str(args, "id").filter(|id| !id.trim().is_empty());
    let saved = match existing_id {
        Some(id) => app.save_flow(id, input)?,
        None => app.create_flow(input)?,
    };

    let layout = match explicit_layout {
        Some(map) if !map.is_empty() => map,
        _ => auto_layout_flow(&saved.nodes),
    };
    let saved = app.save_flow_layout(&saved.id, &layout)?;

    Ok(json!({
        "workflow": saved,
        "runnable": run_blockers.is_empty(),
        "warnings": warnings,
        "run_blockers": run_blockers,
    }))
}

fn delete_workflow(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "flow_invalid")?;
    ctx.open_app_store()?.delete_flow(id)?;
    Ok(json!({"deleted": id}))
}
