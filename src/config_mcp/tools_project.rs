//! Per-project configuration MCP tools (project metadata, budget, tool policy, workflow
//! bindings, automation, triggers, destinations, secret names, and tasks).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::model::*;
use crate::run::agent;
use crate::store::FLOW_BINDING;

use super::mcp::{
    Context, opt_bool, opt_f64, opt_str, opt_str_vec, opt_u32, opt_u64, parse_json_field, req_str,
    schema, tool_def,
};
use super::schema::permission_reason_explanation;

pub(super) fn definitions() -> Vec<Value> {
    vec![
        tool_def(
            "saio_get_project",
            "Get active project metadata (id, name, description, path, created_at).",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_project",
            "Update active project name and/or description.",
            schema(
                json!({
                    "name": {"type": "string"},
                    "description": {"type": "string"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_get_project_budget",
            "Get active project budget and concurrency limits.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_project_budget",
            "Update active project budget and concurrency limits.",
            schema(
                json!({
                    "max_cost_per_task": {"type": ["number", "null"]},
                    "max_agent_runs": {"type": ["integer", "null"]},
                    "max_total_tokens": {"type": ["integer", "null"]},
                    "max_runtime_minutes": {"type": ["integer", "null"]},
                    "warning_threshold_percent": {"type": "integer"},
                    "on_threshold": {"type": "string", "enum": ["warn", "pause_for_approval", "stop"]},
                    "max_concurrency": {"type": "integer"},
                    "max_concurrent_runs": {"type": "integer"},
                    "max_plan_items": {"type": "integer"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_get_tool_policy",
            "Get active project tool policy (network mode, allowlist, denied paths/commands, custom tools, git hooks/signing, remote).",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_tool_policy",
            "Update active project tool policy fields and custom tools. Returns the saved policy plus `workflow_run_blockers` if any active project workflow becomes unrunnable.",
            schema(
                json!({
                    "network_mode": {"type": "string", "enum": ["disabled", "allowlist", "restricted", "unrestricted"]},
                    "allowlist": {"type": "array", "items": {"type": "string"}},
                    "denied_paths": {"type": "array", "items": {"type": "string"}},
                    "denied_commands": {"type": "array", "items": {"type": "string"}},
                    "escalation_default": {"type": "string", "enum": ["auto_deny", "auto_allow", "human_approval"]},
                    "tools": {"type": "array", "items": {"type": "object"}},
                    "codex_features": {"type": "array", "items": {"type": "string"}},
                    "inherit_env": {"type": "array", "items": {"type": "string"}},
                    "git_hooks": {"type": "boolean"},
                    "git_signing": {"type": "boolean"},
                    "remote": {"type": "string"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_list_workflow_bindings",
            "List per-project workflow version pins, concurrency overrides, and destination bindings.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_workflow_binding",
            "Create or update a per-project workflow binding (version pin, max_concurrency, destination_bindings).",
            schema(
                json!({
                    "flow_id": {"type": "string"},
                    "active_version": {"type": ["integer", "null"], "description": "Pin to version >= 1, or null to follow latest."},
                    "max_concurrency": {"type": ["integer", "null"], "description": "1..=16, or null for project default."},
                    "destination_bindings": {"type": "object"}
                }),
                &["flow_id"],
            ),
        ),
        tool_def(
            "saio_get_automation",
            "Get active project task-picker automation configuration and recent automation logs.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_automation",
            "Update active project task-picker automation configuration.",
            schema(
                json!({
                    "enabled": {"type": "boolean"},
                    "workflow_id": {"type": "string"},
                    "interval_minutes": {"type": "integer"},
                    "chain_on_success": {"type": "boolean"},
                    "picker_mode": {"type": "string", "enum": ["priority", "agent"]},
                    "picker_profile_id": {"type": ["string", "null"]},
                    "picker_prompt": {"type": "string"},
                    "mark_task_done_on_success": {"type": "boolean"},
                    "pause_on_failure": {"type": "boolean"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_list_triggers",
            "List active project local triggers and trigger pause state.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_save_trigger",
            "Create (omit id) or update (pass id) a project trigger.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "flow_id": {"type": "string"},
                    "enabled": {"type": "boolean"},
                    "spec": {"type": "object", "description": "Tagged TriggerSpec object with \"type\": schedule | file_watch | task_event | git_event | flow_completed."}
                }),
                &["name", "flow_id", "spec"],
            ),
        ),
        tool_def(
            "saio_delete_trigger",
            "Delete a project trigger by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_list_destinations",
            "List authorized external HTTP API and Discord webhook destinations for the active project.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_save_destination",
            "Create (omit id) or update (pass id) a project destination.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "kind": {"type": "object", "description": "Tagged DestinationKind object with \"type\": http_api | discord_webhook."},
                    "enabled": {"type": "boolean"}
                }),
                &["name", "kind"],
            ),
        ),
        tool_def(
            "saio_delete_destination",
            "Delete a project destination by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_list_secret_names",
            "List project secret metadata (id, name, description, created_at). Never reads or exposes secret values.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_list_tasks",
            "List tasks in the active project, optionally filtered by status.",
            schema(
                json!({
                    "status": {"type": "string", "enum": ["open", "in_progress", "blocked", "done"]}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_save_task",
            "Create (omit id) or update (pass id) a project task.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "title": {"type": "string"},
                    "description": {"type": "string"},
                    "acceptance_criteria": {"type": "array", "items": {"type": "string"}},
                    "priority": {"type": "string", "enum": ["low", "medium", "high", "critical"]},
                    "labels": {"type": "array", "items": {"type": "string"}},
                    "status": {"type": "string", "enum": ["open", "in_progress", "blocked", "done"]}
                }),
                &["title"],
            ),
        ),
        tool_def(
            "saio_delete_task",
            "Delete a project task by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
    ]
}

pub(super) fn call(ctx: &Context<'_>, name: &str, args: &Value) -> Option<Result<Value>> {
    Some(match name {
        "saio_get_project" => get_project(ctx),
        "saio_update_project" => update_project(ctx, args),
        "saio_get_project_budget" => get_project_budget(ctx),
        "saio_update_project_budget" => update_project_budget(ctx, args),
        "saio_get_tool_policy" => get_tool_policy(ctx),
        "saio_update_tool_policy" => update_tool_policy(ctx, args),
        "saio_list_workflow_bindings" => list_workflow_bindings(ctx),
        "saio_update_workflow_binding" => update_workflow_binding(ctx, args),
        "saio_get_automation" => get_automation(ctx),
        "saio_update_automation" => update_automation(ctx, args),
        "saio_list_triggers" => list_triggers(ctx),
        "saio_save_trigger" => save_trigger(ctx, args),
        "saio_delete_trigger" => delete_trigger(ctx, args),
        "saio_list_destinations" => list_destinations(ctx),
        "saio_save_destination" => save_destination(ctx, args),
        "saio_delete_destination" => delete_destination(ctx, args),
        "saio_list_secret_names" => list_secret_names(ctx),
        "saio_list_tasks" => list_tasks(ctx, args),
        "saio_save_task" => save_task(ctx, args),
        "saio_delete_task" => delete_task(ctx, args),
        _ => return None,
    })
}

fn get_project(ctx: &Context<'_>) -> Result<Value> {
    Ok(serde_json::to_value(ctx.open_project_store()?.project()?)?)
}

fn update_project(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let mut project = store.project()?;
    if let Some(name) = opt_str(args, "name") {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::Validation("name_required"));
        }
        project.name = trimmed.to_owned();
    }
    if let Some(desc) = opt_str(args, "description") {
        project.description = desc.trim().to_owned();
    }
    store.set_project(&project)?;
    Ok(serde_json::to_value(project)?)
}

fn get_project_budget(ctx: &Context<'_>) -> Result<Value> {
    Ok(serde_json::to_value(ctx.open_project_store()?.budget()?)?)
}

fn update_project_budget(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let mut budget = store.budget()?;
    if args.get("max_cost_per_task").is_some() {
        budget.max_cost_per_task = opt_f64(args, "max_cost_per_task")?;
    }
    if args.get("max_agent_runs").is_some() {
        budget.max_agent_runs = opt_u32(args, "max_agent_runs")?;
    }
    if args.get("max_total_tokens").is_some() {
        budget.max_total_tokens = opt_u64(args, "max_total_tokens")?;
    }
    if args.get("max_runtime_minutes").is_some() {
        budget.max_runtime_minutes = opt_u32(args, "max_runtime_minutes")?;
    }
    if let Some(v) = opt_u32(args, "warning_threshold_percent")? {
        budget.warning_threshold_percent = v;
    }
    if let Some(v) = parse_json_field::<BudgetAction>(args, "on_threshold", "budget_invalid")? {
        budget.on_threshold = v;
    }
    if let Some(v) = opt_u32(args, "max_concurrency")? {
        budget.max_concurrency = v;
    }
    if let Some(v) = opt_u32(args, "max_concurrent_runs")? {
        budget.max_concurrent_runs = v;
    }
    if let Some(v) = opt_u32(args, "max_plan_items")? {
        budget.max_plan_items = v;
    }
    store.save_budget(&budget)?;
    Ok(serde_json::to_value(budget)?)
}

fn get_tool_policy(ctx: &Context<'_>) -> Result<Value> {
    Ok(serde_json::to_value(
        ctx.open_project_store()?.tool_policy()?,
    )?)
}

fn update_tool_policy(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let mut policy = store.tool_policy()?;
    if let Some(v) = parse_json_field::<NetworkMode>(args, "network_mode", "policy_invalid")? {
        policy.network_mode = v;
    }
    if let Some(v) = opt_str_vec(args, "allowlist")? {
        policy.allowlist = v;
    }
    if let Some(v) = opt_str_vec(args, "denied_paths")? {
        policy.denied_paths = v;
    }
    if let Some(v) = opt_str_vec(args, "denied_commands")? {
        policy.denied_commands = v;
    }
    if let Some(v) = parse_json_field::<Escalation>(args, "escalation_default", "policy_invalid")? {
        policy.escalation_default = v;
    }
    if let Some(v) = parse_json_field::<Vec<Tool>>(args, "tools", "policy_invalid")? {
        policy.tools = v;
    }
    if let Some(v) = opt_str_vec(args, "codex_features")? {
        policy.codex_features = v;
    }
    if let Some(v) = opt_str_vec(args, "inherit_env")? {
        policy.inherit_env = v;
    }
    if let Some(v) = opt_bool(args, "git_hooks") {
        policy.git_hooks = v;
    }
    if let Some(v) = opt_bool(args, "git_signing") {
        policy.git_signing = v;
    }
    if let Some(v) = opt_str(args, "remote") {
        policy.remote = v.to_owned();
    }
    let saved = store.save_tool_policy(&policy)?;
    let mut out = serde_json::to_value(&saved)?;
    if let Ok(app) = ctx.open_app_store()
        && let (Ok(flows), Ok(agents)) = (app.flows(), app.agents())
    {
        let mut blockers = Vec::new();
        for flow in &flows {
            let resolved = store
                .resolve_project_flow(&app, &flow.id)
                .unwrap_or_else(|_| flow.clone());
            for perm in agent::check_flow_permissions(&resolved.nodes, &agents, Some(&saved)) {
                blockers.push(json!({
                    "flow_id": resolved.id,
                    "flow_name": resolved.name,
                    "node_id": perm.node_id,
                    "agent_id": perm.agent_id,
                    "agent_name": perm.agent_name,
                    "provider": perm.provider,
                    "reason": perm.reason,
                    "conflict_resolver": perm.conflict_resolver,
                    "explanation": permission_reason_explanation(perm.reason, &perm.provider),
                }));
            }
        }
        if !blockers.is_empty()
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("workflow_run_blockers".to_owned(), Value::Array(blockers));
        }
    }
    Ok(out)
}

fn list_workflow_bindings(ctx: &Context<'_>) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let (bindings, _) = store.list_lenient::<ProjectWorkflowBinding>(FLOW_BINDING)?;
    Ok(json!({"bindings": bindings}))
}

fn update_workflow_binding(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let flow_id = req_str(args, "flow_id", "flow_invalid")?.trim();
    if flow_id.is_empty() {
        return Err(Error::Validation("flow_invalid"));
    }
    let app = ctx.open_app_store()?;
    let store = ctx.open_project_store()?;
    let mut binding = store
        .workflow_binding(flow_id)?
        .unwrap_or_else(|| ProjectWorkflowBinding {
            flow_id: flow_id.to_owned(),
            ..ProjectWorkflowBinding::default()
        });
    if args.get("active_version").is_some() {
        let ver = opt_u32(args, "active_version")?;
        if let Some(v) = ver
            && (v < 1 || app.flow_version(flow_id, v)?.is_none())
        {
            return Err(Error::Validation("version_content_unavailable"));
        }
        binding.active_version = ver;
    }
    if args.get("max_concurrency").is_some() {
        binding.max_concurrency = opt_u32(args, "max_concurrency")?;
    }
    if let Some(dests) = parse_json_field::<BTreeMap<String, String>>(
        args,
        "destination_bindings",
        "policy_invalid",
    )? {
        binding.destination_bindings = dests;
    }
    let saved = store.save_workflow_binding(&binding)?;
    Ok(serde_json::to_value(saved)?)
}

fn get_automation(ctx: &Context<'_>) -> Result<Value> {
    let store = ctx.open_project_store()?;
    Ok(json!({
        "config": store.automation_config()?,
        "logs": store.automation_logs()?,
    }))
}

fn update_automation(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let mut cfg = store.automation_config()?;
    if let Some(v) = opt_bool(args, "enabled") {
        cfg.enabled = v;
    }
    if let Some(v) = opt_str(args, "workflow_id") {
        cfg.workflow_id = v.to_owned();
    }
    if let Some(v) = opt_u32(args, "interval_minutes")? {
        cfg.interval_minutes = v;
    }
    if let Some(v) = opt_bool(args, "chain_on_success") {
        cfg.chain_on_success = v;
    }
    if let Some(v) = parse_json_field::<TaskPickerMode>(args, "picker_mode", "policy_invalid")? {
        cfg.picker_mode = v;
    }
    if let Some(val) = args.get("picker_profile_id") {
        cfg.picker_profile_id = if val.is_null() {
            None
        } else {
            val.as_str().map(str::to_owned)
        };
    }
    if let Some(v) = opt_str(args, "picker_prompt") {
        cfg.picker_prompt = v.to_owned();
    }
    if let Some(v) = opt_bool(args, "mark_task_done_on_success") {
        cfg.mark_task_done_on_success = v;
    }
    if let Some(v) = opt_bool(args, "pause_on_failure") {
        cfg.pause_on_failure = v;
    }
    let saved = store.save_automation_config(&cfg)?;
    Ok(serde_json::to_value(saved)?)
}

fn list_triggers(ctx: &Context<'_>) -> Result<Value> {
    let store = ctx.open_project_store()?;
    Ok(json!({
        "triggers": store.triggers()?,
        "state": store.trigger_state()?,
    }))
}

fn save_trigger(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let store = ctx.open_project_store()?;
    let id = opt_str(args, "id").unwrap_or_default().trim().to_owned();
    let existing = if id.is_empty() {
        None
    } else {
        store.triggers()?.into_iter().find(|t| t.id == id)
    };
    let spec = parse_json_field::<TriggerSpec>(args, "spec", "trigger_invalid")?
        .ok_or(Error::Validation("trigger_invalid"))?;
    let trigger = ProjectTrigger {
        id,
        name: req_str(args, "name", "name_required")?.to_owned(),
        flow_id: req_str(args, "flow_id", "trigger_invalid")?.to_owned(),
        enabled: opt_bool(args, "enabled")
            .unwrap_or_else(|| existing.as_ref().is_some_and(|t| t.enabled)),
        spec,
        last_fired_at: existing.as_ref().and_then(|t| t.last_fired_at.clone()),
        created_at: existing
            .as_ref()
            .map(|t| t.created_at.clone())
            .unwrap_or_default(),
        updated_at: String::new(),
    };
    let saved = store.save_usable_trigger(Some(&app), &trigger)?;
    Ok(serde_json::to_value(saved)?)
}

fn delete_trigger(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "trigger_invalid")?;
    ctx.open_project_store()?.delete_trigger(id)?;
    Ok(json!({"deleted": id}))
}

fn list_destinations(ctx: &Context<'_>) -> Result<Value> {
    Ok(json!({"destinations": ctx.open_project_store()?.destinations()?}))
}

fn save_destination(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let id = opt_str(args, "id").unwrap_or_default().trim().to_owned();
    let existing = if id.is_empty() {
        None
    } else {
        store.destination(&id)?
    };
    let kind = parse_json_field::<DestinationKind>(args, "kind", "destination_not_allowed")?
        .ok_or(Error::Validation("destination_not_allowed"))?;
    let dest = ProjectDestination {
        id,
        name: req_str(args, "name", "name_required")?.to_owned(),
        kind,
        enabled: opt_bool(args, "enabled")
            .unwrap_or_else(|| existing.as_ref().is_none_or(|d| d.enabled)),
        created_at: existing
            .as_ref()
            .map(|d| d.created_at.clone())
            .unwrap_or_default(),
        updated_at: String::new(),
    };
    let saved = store.save_destination(&dest)?;
    Ok(serde_json::to_value(saved)?)
}

fn delete_destination(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "destination_not_found")?;
    ctx.open_project_store()?.delete_destination(id)?;
    Ok(json!({"deleted": id}))
}

fn list_secret_names(ctx: &Context<'_>) -> Result<Value> {
    let metas = ctx.open_project_store()?.secret_metas()?;
    let items: Vec<Value> = metas
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "name": m.name,
                "description": m.description,
                "created_at": m.created_at,
            })
        })
        .collect();
    Ok(json!({"secrets": items}))
}

fn list_tasks(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let filter: Option<TaskStatus> = parse_json_field(args, "status", "invalid_state")?;
    let mut tasks = ctx.open_project_store()?.tasks()?;
    if let Some(status) = filter {
        tasks.retain(|t| t.status == status);
    }
    Ok(json!({"tasks": tasks}))
}

fn save_task(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let store = ctx.open_project_store()?;
    let existing_id = opt_str(args, "id").filter(|id| !id.trim().is_empty());
    let existing = existing_id
        .map(|id| {
            store
                .tasks()
                .and_then(|list| list.into_iter().find(|t| t.id == id).ok_or(Error::NotFound))
        })
        .transpose()?;

    let priority = parse_json_field::<Priority>(args, "priority", "policy_invalid")?
        .unwrap_or_else(|| existing.as_ref().map_or(Priority::Medium, |t| t.priority));
    let input = TaskInput {
        title: req_str(args, "title", "title_required")?.to_owned(),
        description: opt_str(args, "description")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map_or_else(String::new, |t| t.description.clone())
            }),
        acceptance_criteria: opt_str_vec(args, "acceptance_criteria")?.unwrap_or_else(|| {
            existing
                .as_ref()
                .map_or_else(Vec::new, |t| t.acceptance_criteria.clone())
        }),
        priority,
        labels: opt_str_vec(args, "labels")?.unwrap_or_else(|| {
            existing
                .as_ref()
                .map_or_else(Vec::new, |t| t.labels.clone())
        }),
    };

    let mut task = match existing_id {
        Some(id) => store.update_task(id, input)?,
        None => store.create_task(input)?,
    };
    if let Some(status) = parse_json_field::<TaskStatus>(args, "status", "invalid_state")? {
        task = store.set_task_status(&task.id, status)?;
    }
    Ok(serde_json::to_value(task)?)
}

fn delete_task(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "title_required")?;
    ctx.open_project_store()?.delete_task(id)?;
    Ok(json!({"deleted": id}))
}
