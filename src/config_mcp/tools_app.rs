//! App-wide configuration MCP tools (overview, help, preferences, providers, roles, agents,
//! skills, skill budget, and instructions).

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::model::*;
use crate::project::{AppPreferencesPatch, Registry, ThemePreference};
use crate::providers;
use crate::run::agent;

use super::mcp::{
    Context, opt_bool, opt_str, opt_str_vec, opt_u32, parse_json_field, req_str, schema, tool_def,
};
use super::schema::permission_reason_explanation;

pub(super) fn definitions() -> Vec<Value> {
    vec![
        tool_def(
            "saio_overview",
            "Get a compact overview of SAIO app settings, providers, roles, agents, skills, instructions, workflows, and active project configuration.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_help_reference",
            "Read built-in SAIO reference documentation. Omit topic for overview, or pass a topic name.",
            schema(
                json!({
                    "topic": {"type": "string", "description": "Optional topic name (e.g. workflows, agents, skills, triggers, shortcuts)."}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_get_app_settings",
            "Read safe per-user SAIO app preferences (locale, theme, zoom, update checks, chat limits, project memory).",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_app_settings",
            "Update one or more safe per-user SAIO app preferences atomically in recent.json.",
            schema(
                json!({
                    "locale": {"type": ["string", "null"], "description": "\"en\", \"pt-BR\", \"es\", or \"auto\"/\"\"/null for system locale."},
                    "theme": {"type": "string", "enum": ["system", "light", "dark"]},
                    "zoom": {"type": "integer", "description": "Interface zoom percent (snapped to nearest valid level 50..=200)."},
                    "remember_window": {"type": "boolean"},
                    "check_updates_on_startup": {"type": "boolean"},
                    "show_release_notes_after_update": {"type": "boolean"},
                    "max_queued_messages": {"type": "integer", "description": "1..=100"},
                    "max_attachments": {"type": "integer", "description": "1..=64"},
                    "idle_timeout_minutes": {"type": "integer", "description": "1..=1440"},
                    "send_with_enter": {"type": "boolean"},
                    "project_memory": {"type": "boolean"},
                    "subagents_enabled": {"type": "boolean"},
                    "max_concurrent_subagents": {"type": "integer", "description": "1..=16"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_list_providers",
            "List configured SAIO providers (native clients and local servers), their status, available models, and per-model supported reasoning effort levels.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_provider",
            "Enable/disable a provider or update a local server's loopback HTTP endpoint.",
            schema(
                json!({
                    "id": {"type": "string", "description": "Provider id (e.g. claude-code, codex, antigravity, llama-cpp, lm-studio)."},
                    "enabled": {"type": "boolean"},
                    "endpoint": {"type": "string", "description": "Loopback http:// endpoint for local server providers."}
                }),
                &["id"],
            ),
        ),
        tool_def(
            "saio_list_roles",
            "List app-wide agent roles.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_save_role",
            "Create a new role (omit id) or update an existing role (pass id; renaming cascades to agents, skills, and instructions).",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "description": {"type": "string"}
                }),
                &["name"],
            ),
        ),
        tool_def(
            "saio_delete_role",
            "Delete an app-wide role by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_list_agents",
            "List all app-wide agent profiles with summary metadata.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_get_agent",
            "Get full details of one agent profile by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_save_agent",
            "Create a new agent profile (omit id) or update an existing one (pass id). Omitted fields keep existing values when updating. Also checks workflow permission enforceability against the active project tool policy and includes `workflow_warnings` when non-empty.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "role": {"type": "string"},
                    "model_policy": {"type": "object", "description": "{ provider, model, effort, fallbacks }"},
                    "provider": {"type": "string"},
                    "model": {"type": "string"},
                    "effort": {
                        "type": "string",
                        "enum": ["default", "low", "medium", "high", "xhigh", "max"],
                        "description": "Reasoning effort for models that support it (use \"default\" to let the client decide)."
                    },
                    "fallbacks": {"type": "array", "items": {"type": "string"}},
                    "instructions": {"type": "object"},
                    "custom_instructions": {"type": "string"},
                    "permissions": {
                        "type": "object",
                        "description": "AgentPermissions object. For workflow runs: keep filesystem.allowed_paths empty or [\"**\"] (folder allowlists like [\"leads/**\"] are refused in workflows and apply only to conversations); keep network as \"disabled\" or \"unrestricted\"; keep secrets as \"none\"; Claude Code enforces project denied_paths automatically when shell_execute is false or guarded_shell is true."
                    },
                    "limits": {"type": "object"},
                    "output_schema": {"type": "string"},
                    "skill_ids": {"type": "array", "items": {"type": "string"}},
                    "excluded_skill_ids": {"type": "array", "items": {"type": "string"}},
                    "instruction_ids": {"type": "array", "items": {"type": "string"}},
                    "excluded_instruction_ids": {"type": "array", "items": {"type": "string"}}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_set_agent_enabled",
            "Enable or disable an agent profile.",
            schema(
                json!({
                    "id": {"type": "string"},
                    "enabled": {"type": "boolean"}
                }),
                &["id", "enabled"],
            ),
        ),
        tool_def(
            "saio_delete_agent",
            "Delete an app-wide agent profile by id. Past runs keep their own snapshots; returns any workflows referencing the deleted agent.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_list_skills",
            "List all app-wide reusable agent skills.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_save_skill",
            "Create a new app-wide skill (omit id) or update an existing skill (pass id).",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "category": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "content": {"type": "string"},
                    "activation": {"type": "object", "description": "{\"mode\": \"global\" | \"assigned\"} or {\"mode\": \"by_role\", \"roles\": [...]}"},
                    "priority": {"type": "integer"}
                }),
                &["name", "content"],
            ),
        ),
        tool_def(
            "saio_set_skill_enabled",
            "Enable or disable an app-wide skill.",
            schema(
                json!({"id": {"type": "string"}, "enabled": {"type": "boolean"}}),
                &["id", "enabled"],
            ),
        ),
        tool_def(
            "saio_delete_skill",
            "Delete an app-wide skill by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
        tool_def(
            "saio_get_skill_budget",
            "Get the soft token budget configuration for app-wide skills.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_update_skill_budget",
            "Update the soft token budget configuration for app-wide skills.",
            schema(
                json!({
                    "target_tokens_per_agent": {"type": "integer"},
                    "reference_context_tokens": {"type": "integer"},
                    "warning_threshold_percent": {"type": "integer"}
                }),
                &[],
            ),
        ),
        tool_def(
            "saio_list_instructions",
            "List all app-wide reusable agent instructions.",
            schema(json!({}), &[]),
        ),
        tool_def(
            "saio_save_instruction",
            "Create a new app-wide instruction (omit id) or update an existing one (pass id).",
            schema(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "content": {"type": "string"},
                    "activation": {"type": "object"},
                    "priority": {"type": "integer"}
                }),
                &["name", "content"],
            ),
        ),
        tool_def(
            "saio_set_instruction_enabled",
            "Enable or disable an app-wide instruction.",
            schema(
                json!({"id": {"type": "string"}, "enabled": {"type": "boolean"}}),
                &["id", "enabled"],
            ),
        ),
        tool_def(
            "saio_delete_instruction",
            "Delete an app-wide instruction by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]),
        ),
    ]
}

pub(super) fn call(ctx: &Context<'_>, name: &str, args: &Value) -> Option<Result<Value>> {
    Some(match name {
        "saio_overview" => overview(ctx),
        "saio_help_reference" => Ok(Value::String(crate::saio_help::topic_section(opt_str(
            args, "topic",
        )))),
        "saio_get_app_settings" => get_app_settings(ctx),
        "saio_update_app_settings" => update_app_settings(ctx, args),
        "saio_list_providers" => list_providers(ctx),
        "saio_update_provider" => update_provider(ctx, args),
        "saio_list_roles" => list_roles(ctx),
        "saio_save_role" => save_role(ctx, args),
        "saio_delete_role" => delete_role(ctx, args),
        "saio_list_agents" => list_agents(ctx),
        "saio_get_agent" => get_agent(ctx, args),
        "saio_save_agent" => save_agent(ctx, args),
        "saio_set_agent_enabled" => set_agent_enabled(ctx, args),
        "saio_delete_agent" => delete_agent(ctx, args),
        "saio_list_skills" => list_skills(ctx),
        "saio_save_skill" => save_skill(ctx, args),
        "saio_set_skill_enabled" => set_skill_enabled(ctx, args),
        "saio_delete_skill" => delete_skill(ctx, args),
        "saio_get_skill_budget" => get_skill_budget(ctx),
        "saio_update_skill_budget" => update_skill_budget(ctx, args),
        "saio_list_instructions" => list_instructions(ctx),
        "saio_save_instruction" => save_instruction(ctx, args),
        "saio_set_instruction_enabled" => set_instruction_enabled(ctx, args),
        "saio_delete_instruction" => delete_instruction(ctx, args),
        _ => return None,
    })
}

fn preferences_json(reg: &Registry) -> Value {
    json!({
        "locale": reg.locale.as_deref().unwrap_or("auto"),
        "theme": reg.theme.key(),
        "zoom": reg.zoom,
        "remember_window": reg.remember_window,
        "check_updates_on_startup": reg.check_updates_on_startup,
        "show_release_notes_after_update": reg.show_release_notes_after_update,
        "max_queued_messages": reg.max_queued_messages,
        "max_attachments": reg.max_attachments,
        "idle_timeout_minutes": reg.idle_timeout_minutes,
        "send_with_enter": reg.send_with_enter,
        "project_memory": reg.project_memory,
        "subagents_enabled": reg.subagents_enabled,
        "max_concurrent_subagents": reg.max_concurrent_subagents,
    })
}

fn overview(ctx: &Context<'_>) -> Result<Value> {
    let prefs = Registry::load_preferences_in(ctx.config_dir)?;
    let app = ctx.open_app_store()?;
    let provider_list = app.providers()?;
    let roles = app.roles()?;
    let agents = app.agents()?;
    let (skills, _) = app.skills_lenient()?;
    let (instructions, _) = app.instructions_lenient()?;
    let flows = app.flows()?;

    let project_section = match ctx.open_project_store() {
        Ok(proj) => {
            let info = proj.project()?;
            let budget = proj.budget()?;
            let automation = proj.automation_config()?;
            let triggers = proj.triggers()?;
            let destinations = proj.destinations()?;
            let secrets = proj.secret_metas()?;
            let tasks = proj.tasks()?;
            let open_tasks = tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Open)
                .count();
            json!({
                "id": info.id,
                "name": info.name,
                "description": info.description,
                "path": info.path,
                "budget": {
                    "max_concurrency": budget.max_concurrency,
                    "max_concurrent_runs": budget.max_concurrent_runs,
                    "max_cost_per_task": budget.max_cost_per_task
                },
                "automation": {
                    "enabled": automation.enabled,
                    "workflow_id": automation.workflow_id,
                    "interval_minutes": automation.interval_minutes
                },
                "counts": {
                    "triggers": triggers.len(),
                    "destinations": destinations.len(),
                    "secrets": secrets.len(),
                    "tasks_total": tasks.len(),
                    "tasks_open": open_tasks
                }
            })
        }
        Err(Error::NotInitialized) => json!(null),
        Err(error) => return Err(error),
    };

    Ok(json!({
        "app_settings": preferences_json(&prefs),
        "providers": provider_list.iter().map(|p| json!({
            "id": p.id, "name": p.name, "enabled": p.enabled, "status": p.status.key()
        })).collect::<Vec<_>>(),
        "roles": roles.iter().map(|r| json!({"id": r.id, "name": r.name})).collect::<Vec<_>>(),
        "agents": agents.iter().map(|a| json!({
            "id": a.id, "name": a.name, "role": a.role, "enabled": a.enabled,
            "provider": a.model_policy.provider, "model": a.model_policy.model,
            "effort": a.model_policy.effort.key()
        })).collect::<Vec<_>>(),
        "workflows": flows.iter().map(|f| json!({
            "id": f.id, "name": f.name, "version": f.version, "nodes": f.nodes.len()
        })).collect::<Vec<_>>(),
        "counts": {
            "skills": skills.len(),
            "instructions": instructions.len()
        },
        "project": project_section,
    }))
}

fn get_app_settings(ctx: &Context<'_>) -> Result<Value> {
    let reg = Registry::load_preferences_in(ctx.config_dir)?;
    Ok(preferences_json(&reg))
}

fn update_app_settings(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let locale = match args.get("locale") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        Some(_) => return Err(Error::Validation("policy_invalid")),
    };
    let theme = match args.get("theme") {
        None => None,
        Some(Value::String(s)) => match s.as_str() {
            "system" => Some(ThemePreference::System),
            "light" => Some(ThemePreference::Light),
            "dark" => Some(ThemePreference::Dark),
            _ => return Err(Error::Validation("policy_invalid")),
        },
        Some(_) => return Err(Error::Validation("policy_invalid")),
    };
    let patch = AppPreferencesPatch {
        locale,
        theme,
        zoom: opt_u32(args, "zoom")?,
        remember_window: opt_bool(args, "remember_window"),
        check_updates_on_startup: opt_bool(args, "check_updates_on_startup"),
        show_release_notes_after_update: opt_bool(args, "show_release_notes_after_update"),
        max_queued_messages: opt_u32(args, "max_queued_messages")?,
        max_attachments: opt_u32(args, "max_attachments")?,
        idle_timeout_minutes: opt_u32(args, "idle_timeout_minutes")?,
        send_with_enter: opt_bool(args, "send_with_enter"),
        project_memory: opt_bool(args, "project_memory"),
        subagents_enabled: opt_bool(args, "subagents_enabled"),
        max_concurrent_subagents: opt_u32(args, "max_concurrent_subagents")?,
    };
    let updated = Registry::apply_preferences_patch_in(ctx.config_dir, patch)?;
    Ok(preferences_json(&updated))
}

fn list_providers(ctx: &Context<'_>) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let list = app.providers()?;
    let items: Vec<Value> = list
        .iter()
        .map(|p| {
            let models: Vec<Value> = providers::provider_models(&list, &p.id)
                .into_iter()
                .map(|m| {
                    json!({
                        "id": m.id,
                        "display_name": m.display_name,
                        "supported_efforts": m.supported_efforts.iter().map(|e| e.key()).collect::<Vec<_>>(),
                        "default_effort": m.default_effort.map(ReasoningEffort::key),
                    })
                })
                .collect();
            json!({
                "id": p.id,
                "name": p.name,
                "kind": p.kind,
                "enabled": p.enabled,
                "status": p.status,
                "version": p.version,
                "endpoint": p.endpoint,
                "available_models": providers::model_names(&list, &p.id),
                "models": models,
                "last_checked_at": p.last_checked_at,
            })
        })
        .collect();
    Ok(json!({"providers": items}))
}

fn update_provider(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "provider_not_runnable")?;
    let app = ctx.open_app_store()?;
    let mut provider = app.provider(id)?;
    if let Some(enabled) = opt_bool(args, "enabled") {
        provider = app.set_provider_enabled(id, enabled)?;
    }
    if let Some(endpoint) = opt_str(args, "endpoint") {
        provider = app.set_provider_endpoint(id, endpoint)?;
    }
    Ok(serde_json::to_value(provider)?)
}

fn list_roles(ctx: &Context<'_>) -> Result<Value> {
    let app = ctx.open_app_store()?;
    Ok(json!({"roles": app.roles()?}))
}

fn save_role(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let input = RoleInput {
        name: req_str(args, "name", "role_name_required")?.to_owned(),
        description: opt_str(args, "description").unwrap_or_default().to_owned(),
    };
    let role = match opt_str(args, "id").filter(|id| !id.trim().is_empty()) {
        Some(id) => app.update_role(id, input)?,
        None => app.create_role(input)?,
    };
    Ok(serde_json::to_value(role)?)
}

fn delete_role(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "role_required")?;
    ctx.open_app_store()?.delete_role(id)?;
    Ok(json!({"deleted": id}))
}

fn list_agents(ctx: &Context<'_>) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let agents: Vec<Value> = app
        .agents()?
        .into_iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "description": a.description,
                "role": a.role,
                "enabled": a.enabled,
                "version": a.version,
                "provider": a.model_policy.provider,
                "model": a.model_policy.model,
                "effort": a.model_policy.effort.key(),
                "output_schema": a.output_schema,
            })
        })
        .collect();
    Ok(json!({"agents": agents}))
}

fn get_agent(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "name_required")?;
    let agent = ctx.open_app_store()?.agent(id)?;
    Ok(serde_json::to_value(agent)?)
}

fn save_agent(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let existing_id = opt_str(args, "id").filter(|id| !id.trim().is_empty());
    let mut input = if let Some(id) = existing_id {
        AgentInput::from_profile(&app.agent(id)?)
    } else {
        let providers = app.providers()?;
        let default_client = providers::preferred_native(&providers);
        let default_provider = default_client.provider_id().to_owned();
        let default_model = providers::model_names(&providers, &default_provider)
            .into_iter()
            .next()
            .unwrap_or_else(|| "default".to_owned());
        AgentInput {
            name: String::new(),
            description: String::new(),
            role: String::new(),
            model_policy: ModelPolicy {
                provider: default_provider,
                model: default_model,
                effort: ReasoningEffort::Default,
                fallbacks: Vec::new(),
            },
            instructions: Instructions {
                preset: String::new(),
                custom: None,
            },
            permissions: AgentPermissions::read_only(),
            limits: AgentLimits::default(),
            output_schema: String::new(),
            skill_ids: Vec::new(),
            excluded_skill_ids: Vec::new(),
            instruction_ids: Vec::new(),
            excluded_instruction_ids: Vec::new(),
        }
    };

    if let Some(v) = opt_str(args, "name") {
        input.name = v.to_owned();
    }
    if let Some(v) = opt_str(args, "description") {
        input.description = v.to_owned();
    }
    if let Some(v) = opt_str(args, "role") {
        input.role = v.to_owned();
        if existing_id.is_none() && input.instructions.preset.is_empty() {
            input.instructions.preset = v.to_lowercase();
        }
    }
    let prev_provider = input.model_policy.provider.clone();
    let prev_model = input.model_policy.model.clone();
    let explicit_effort = args.get("effort").is_some()
        || args
            .get("model_policy")
            .and_then(|v| v.get("effort"))
            .is_some();
    if let Some(mp) = parse_json_field::<ModelPolicy>(args, "model_policy", "model_required")? {
        input.model_policy = mp;
    }
    if let Some(v) = opt_str(args, "provider") {
        input.model_policy.provider = v.to_owned();
    }
    if let Some(v) = opt_str(args, "model") {
        input.model_policy.model = v.to_owned();
    }
    if let Some(raw) = args.get("effort") {
        let Some(text) = raw.as_str() else {
            return Err(Error::Validation("effort_invalid"));
        };
        input.model_policy.effort = parse_effort_arg(text)?;
    }
    if !explicit_effort
        && (input.model_policy.provider != prev_provider || input.model_policy.model != prev_model)
        && input.model_policy.effort != ReasoningEffort::Default
    {
        let provider_list = app.providers().unwrap_or_default();
        input.model_policy.effort = if providers::is_local(&input.model_policy.provider) {
            ReasoningEffort::Default
        } else {
            providers::find_model(
                &provider_list,
                &input.model_policy.provider,
                &input.model_policy.model,
            )
            .and_then(|m| m.effective_effort(Some(input.model_policy.effort)))
            .unwrap_or(ReasoningEffort::Default)
        };
    }
    if let Some(v) = opt_str_vec(args, "fallbacks")? {
        input.model_policy.fallbacks = v;
    }
    if let Some(ins) = parse_json_field::<Instructions>(args, "instructions", "policy_invalid")? {
        input.instructions = ins;
    }
    if let Some(v) = opt_str(args, "custom_instructions") {
        input.instructions.custom = (!v.trim().is_empty()).then(|| v.to_owned());
    }
    if let Some(perms) =
        parse_json_field::<AgentPermissions>(args, "permissions", "policy_invalid")?
    {
        input.permissions = perms;
    }
    if let Some(limits) = parse_json_field::<AgentLimits>(args, "limits", "limits_invalid")? {
        input.limits = limits;
    }
    if let Some(v) = opt_str(args, "output_schema") {
        input.output_schema = v.to_owned();
    }
    if let Some(v) = opt_str_vec(args, "skill_ids")? {
        input.skill_ids = v;
    }
    if let Some(v) = opt_str_vec(args, "excluded_skill_ids")? {
        input.excluded_skill_ids = v;
    }
    if let Some(v) = opt_str_vec(args, "instruction_ids")? {
        input.instruction_ids = v;
    }
    if let Some(v) = opt_str_vec(args, "excluded_instruction_ids")? {
        input.excluded_instruction_ids = v;
    }

    let saved = match existing_id {
        Some(id) => app.update_agent(id, input)?,
        None => app.create_agent(input)?,
    };
    let policy = ctx
        .open_project_store()
        .ok()
        .and_then(|proj| proj.tool_policy().ok());
    let effective_policy = policy
        .as_ref()
        .cloned()
        .unwrap_or_else(agent::permissive_baseline_policy);
    let mut workflow_warnings = Vec::new();
    if let Err(reason) = agent::check_profile_permissions(&saved, &effective_policy) {
        workflow_warnings.push(json!({
            "code": "permission_not_enforceable",
            "reason": reason,
            "provider": saved.model_policy.provider,
            "explanation": permission_reason_explanation(reason, &saved.model_policy.provider),
        }));
    }
    let mut out = serde_json::to_value(saved)?;
    if let Some(obj) = out.as_object_mut()
        && !workflow_warnings.is_empty()
    {
        obj.insert(
            "workflow_warnings".to_owned(),
            Value::Array(workflow_warnings),
        );
    }
    Ok(out)
}

fn parse_effort_arg(raw: &str) -> Result<ReasoningEffort> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return Ok(ReasoningEffort::Default);
    }
    ReasoningEffort::from_wire(trimmed).ok_or(Error::Validation("effort_invalid"))
}

fn set_agent_enabled(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "name_required")?;
    let enabled = opt_bool(args, "enabled").ok_or(Error::Validation("policy_invalid"))?;
    let saved = ctx.open_app_store()?.set_agent_enabled(id, enabled)?;
    Ok(serde_json::to_value(saved)?)
}

fn delete_agent(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "name_required")?;
    let app = ctx.open_app_store()?;
    let affected_workflows: Vec<Value> = app
        .flows()?
        .into_iter()
        .filter(|flow| {
            flow.nodes.iter().any(|n| {
                n.profile_id.as_deref() == Some(id)
                    || n.config.conflict_profile_id.as_deref() == Some(id)
            })
        })
        .map(|flow| json!({"id": flow.id, "name": flow.name}))
        .collect();
    app.delete_agent(id)?;
    Ok(json!({
        "deleted": id,
        "affected_workflows": affected_workflows,
    }))
}

fn list_skills(ctx: &Context<'_>) -> Result<Value> {
    let (skills, _) = ctx.open_app_store()?.skills_lenient()?;
    Ok(json!({"skills": skills}))
}

fn save_skill(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let existing_id = opt_str(args, "id").filter(|id| !id.trim().is_empty());
    let base = existing_id
        .map(|id| app.skill(id).map(|s| SkillInput::from_skill(&s)))
        .transpose()?;

    let activation =
        match parse_json_field::<SkillActivation>(args, "activation", "policy_invalid")? {
            Some(act) => act,
            None => base
                .as_ref()
                .map(|b| b.activation.clone())
                .unwrap_or_default(),
        };
    let priority = args
        .get("priority")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or_else(|| base.as_ref().map_or(0, |b| b.priority));

    let input = SkillInput {
        name: req_str(args, "name", "skill_name_required")?.to_owned(),
        description: opt_str(args, "description")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                base.as_ref()
                    .map_or_else(String::new, |b| b.description.clone())
            }),
        category: opt_str(args, "category")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                base.as_ref()
                    .map_or_else(String::new, |b| b.category.clone())
            }),
        tags: opt_str_vec(args, "tags")?
            .unwrap_or_else(|| base.as_ref().map_or_else(Vec::new, |b| b.tags.clone())),
        content: req_str(args, "content", "skill_content_required")?.to_owned(),
        activation,
        priority,
    };

    let saved = match existing_id {
        Some(id) => app.update_skill(id, input)?,
        None => app.create_skill(input, SkillChange::Created)?,
    };
    Ok(serde_json::to_value(saved)?)
}

fn set_skill_enabled(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "skill_name_required")?;
    let enabled = opt_bool(args, "enabled").ok_or(Error::Validation("policy_invalid"))?;
    let saved = ctx.open_app_store()?.set_skill_enabled(id, enabled)?;
    Ok(serde_json::to_value(saved)?)
}

fn delete_skill(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "skill_name_required")?;
    ctx.open_app_store()?.delete_skill(id)?;
    Ok(json!({"deleted": id}))
}

fn get_skill_budget(ctx: &Context<'_>) -> Result<Value> {
    Ok(serde_json::to_value(ctx.open_app_store()?.skill_budget()?)?)
}

fn update_skill_budget(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let mut cfg = app.skill_budget()?;
    if let Some(v) = opt_u32(args, "target_tokens_per_agent")? {
        cfg.target_tokens_per_agent = v;
    }
    if let Some(v) = opt_u32(args, "reference_context_tokens")? {
        cfg.reference_context_tokens = v;
    }
    if let Some(v) = opt_u32(args, "warning_threshold_percent")? {
        cfg.warning_threshold_percent = v;
    }
    Ok(serde_json::to_value(app.save_skill_budget(cfg)?)?)
}

fn list_instructions(ctx: &Context<'_>) -> Result<Value> {
    let (items, _) = ctx.open_app_store()?.instructions_lenient()?;
    Ok(json!({"instructions": items}))
}

fn save_instruction(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let app = ctx.open_app_store()?;
    let existing_id = opt_str(args, "id").filter(|id| !id.trim().is_empty());
    let base = existing_id
        .map(|id| {
            app.instruction(id)
                .map(|i| AgentInstructionInput::from_instruction(&i))
        })
        .transpose()?;

    let activation =
        match parse_json_field::<SkillActivation>(args, "activation", "policy_invalid")? {
            Some(act) => act,
            None => base
                .as_ref()
                .map(|b| b.activation.clone())
                .unwrap_or_default(),
        };
    let priority = args
        .get("priority")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or_else(|| base.as_ref().map_or(0, |b| b.priority));

    let input = AgentInstructionInput {
        name: req_str(args, "name", "instruction_name_required")?.to_owned(),
        description: opt_str(args, "description")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                base.as_ref()
                    .map_or_else(String::new, |b| b.description.clone())
            }),
        content: req_str(args, "content", "instruction_content_required")?.to_owned(),
        activation,
        priority,
    };

    let saved = match existing_id {
        Some(id) => app.update_instruction(id, input)?,
        None => app.create_instruction(input)?,
    };
    Ok(serde_json::to_value(saved)?)
}

fn set_instruction_enabled(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "instruction_name_required")?;
    let enabled = opt_bool(args, "enabled").ok_or(Error::Validation("policy_invalid"))?;
    let saved = ctx.open_app_store()?.set_instruction_enabled(id, enabled)?;
    Ok(serde_json::to_value(saved)?)
}

fn delete_instruction(ctx: &Context<'_>, args: &Value) -> Result<Value> {
    let id = req_str(args, "id", "instruction_name_required")?;
    ctx.open_app_store()?.delete_instruction(id)?;
    Ok(json!({"deleted": id}))
}
