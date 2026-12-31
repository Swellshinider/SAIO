use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::model::{SecretMeta, TaskStatus};
use crate::project::tests::{Scratch, plain};
use crate::project::{self, Registry, ThemePreference};
use crate::secrets::{InMemorySecrets, SecretBackend};

fn setup(label: &str) -> (Scratch, std::path::PathBuf, std::path::PathBuf) {
    let scratch = Scratch::new(label);
    let config_dir = scratch.app_db().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&config_dir).unwrap();
    let ws = project::create(&scratch.0, plain("Test Project")).unwrap();
    let root = scratch.0.clone();
    drop(ws);
    (scratch, config_dir, root)
}

fn rpc(config_dir: &Path, root: &Path, request: Value) -> Value {
    let input = format!("{request}\n");
    let mut output = Vec::new();
    mcp::serve(config_dir, root, Cursor::new(input), &mut output).unwrap();
    serde_json::from_slice(&output).unwrap()
}

fn call_tool(config_dir: &Path, root: &Path, name: &str, arguments: Value) -> (Value, bool) {
    let reply = rpc(
        config_dir,
        root,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
    );
    let result = &reply["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let parsed = serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.into()));
    (parsed, is_error)
}

#[test]
fn server_config_builders_and_tool_names() {
    let server = Server::new(
        Path::new("/bin/saio"),
        Path::new("/tmp/cfg"),
        Path::new("/tmp/proj"),
    )
    .unwrap();
    assert_eq!(server.args(), ["--config-mcp", "/tmp/cfg", "/tmp/proj"]);
    assert_eq!(server.claude_entry()["type"], "stdio");
    assert_eq!(server.acp_server()["name"], SERVER);
    assert_eq!(
        server.codex_entry()["default_tools_approval_mode"],
        "approve"
    );

    let names = claude_tools();
    assert_eq!(names.len(), TOOLS.len());
    for name in &names {
        assert!(is_claude_tool(name));
    }
    assert!(!is_claude_tool("mcp__saio_config__nonexistent"));
    assert!(!is_claude_tool("mcp__saio_memory__memory_list"));
}

#[test]
fn protocol_handshake_ping_and_tools_list_drift_check() {
    let (_s, cfg, root) = setup("cfg-mcp-proto");

    let init = rpc(
        &cfg,
        &root,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "saio-config");

    let ping = rpc(
        &cfg,
        &root,
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    );
    assert_eq!(ping["result"], json!({}));

    let listed = rpc(
        &cfg,
        &root,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    let tool_objs = listed["result"]["tools"].as_array().unwrap();
    let listed_names: BTreeSet<&str> = tool_objs
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let const_names: BTreeSet<&str> = TOOLS.iter().copied().collect();
    assert_eq!(
        listed_names, const_names,
        "TOOLS constant must match tools/list 1-to-1"
    );
    assert_eq!(tool_objs.len(), TOOLS.len(), "no duplicate tool names");

    // Every advertised tool has a handler (none returns JSON-RPC -32602 unknown tool).
    for &tool in TOOLS {
        let reply = rpc(
            &cfg,
            &root,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {"name": tool, "arguments": {}}
            }),
        );
        assert!(
            reply.get("error").is_none(),
            "tool {tool} returned protocol error: {reply}"
        );
    }
}

#[test]
fn app_settings_update_and_reload_preferences_preserve_other_fields() {
    let (_s, cfg, root) = setup("cfg-mcp-prefs");
    let recent_path = cfg.join("recent.json");
    let mut reg = Registry::default().saving_to(recent_path.clone());
    reg.chat_provider = Some("claude-code".into());
    reg.sidebar_collapsed = true;
    reg.save_to(&recent_path).unwrap();

    let (before, err) = call_tool(&cfg, &root, "saio_get_app_settings", json!({}));
    assert!(!err);
    assert_eq!(before["theme"], "system");

    let (updated, err) = call_tool(
        &cfg,
        &root,
        "saio_update_app_settings",
        json!({
            "locale": "pt-BR",
            "theme": "dark",
            "zoom": 122,
            "max_queued_messages": 25,
            "project_memory": false
        }),
    );
    assert!(!err, "unexpected error: {updated}");
    assert_eq!(updated["locale"], "pt-BR");
    assert_eq!(updated["theme"], "dark");
    assert_eq!(updated["zoom"], 125);
    assert_eq!(updated["max_queued_messages"], 25);
    assert_eq!(updated["project_memory"], false);

    assert!(reg.reload_preferences());
    assert_eq!(reg.locale.as_deref(), Some("pt-BR"));
    assert_eq!(reg.theme, ThemePreference::Dark);
    assert_eq!(reg.zoom, 125);
    assert_eq!(reg.max_queued_messages, 25);
    assert!(!reg.project_memory);
    // Unrelated fields preserved.
    assert_eq!(reg.chat_provider.as_deref(), Some("claude-code"));
    assert!(reg.sidebar_collapsed);
    // Second reload with no changes returns false.
    assert!(!reg.reload_preferences());
}

#[test]
fn app_wide_tools_end_to_end() {
    let (_s, cfg, root) = setup("cfg-mcp-app");

    let (ov, err) = call_tool(&cfg, &root, "saio_overview", json!({}));
    assert!(!err, "{ov}");
    assert_eq!(ov["project"]["name"], "Test Project");

    let (help, err) = call_tool(&cfg, &root, "saio_help_reference", json!({}));
    assert!(!err);
    assert!(help.as_str().is_some_and(|s| !s.is_empty()));

    // Providers (including per-model effort metadata)
    let (provs, err) = call_tool(&cfg, &root, "saio_list_providers", json!({}));
    assert!(!err);
    let prov_list = provs["providers"].as_array().unwrap();
    assert!(!prov_list.is_empty());
    let claude = prov_list
        .iter()
        .find(|p| p["id"] == "claude-code")
        .expect("claude-code provider");
    let opus = claude["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "opus")
        .expect("opus model metadata");
    assert!(
        opus["supported_efforts"]
            .as_array()
            .unwrap()
            .contains(&json!("max"))
    );

    let (prov, err) = call_tool(
        &cfg,
        &root,
        "saio_update_provider",
        json!({"id": "llama-cpp", "enabled": true, "endpoint": "http://127.0.0.1:9090"}),
    );
    assert!(!err, "{prov}");
    assert_eq!(prov["enabled"], true);
    assert_eq!(prov["endpoint"], "http://127.0.0.1:9090");

    // Roles + rename cascade
    let (role, err) = call_tool(
        &cfg,
        &root,
        "saio_save_role",
        json!({"name": "auditor", "description": "Security audit role"}),
    );
    assert!(!err, "{role}");
    let role_id = role["id"].as_str().unwrap().to_owned();

    // Agent using that role + reasoning effort
    let (agent, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "name": "Audit Bot",
            "role": "auditor",
            "provider": "claude-code",
            "model": "sonnet",
            "effort": "high",
            "custom_instructions": "Check for security issues."
        }),
    );
    assert!(!err, "{agent}");
    let agent_id = agent["id"].as_str().unwrap().to_owned();
    assert_eq!(agent["model_policy"]["effort"], "high");

    // Invalid effort for haiku is rejected.
    let (_, bad_effort_err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "id": agent_id,
            "model": "haiku",
            "effort": "high"
        }),
    );
    assert!(bad_effort_err, "haiku should reject non-default effort");

    // Switching model to haiku without passing effort resets effort to default cleanly.
    let (switched, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "id": agent_id,
            "model": "haiku"
        }),
    );
    assert!(!err, "{switched}");
    assert_eq!(switched["model_policy"]["effort"], "default");

    // Switching from gemini-4-neon (xhigh) to gemini-4-carbon (no xhigh) without passing effort
    // adjusts cleanly instead of failing with effort_invalid.
    let (neon_agent, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "id": agent_id,
            "provider": "antigravity",
            "model": "gemini-4-neon",
            "effort": "xhigh"
        }),
    );
    assert!(!err, "{neon_agent}");
    assert_eq!(neon_agent["model_policy"]["effort"], "xhigh");

    let (carbon_agent, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "id": agent_id,
            "model": "gemini-4-carbon"
        }),
    );
    assert!(!err, "{carbon_agent}");
    assert_eq!(carbon_agent["model_policy"]["model"], "gemini-4-carbon");
    assert_eq!(carbon_agent["model_policy"]["effort"], "medium");

    let (renamed, err) = call_tool(
        &cfg,
        &root,
        "saio_save_role",
        json!({"id": role_id, "name": "sec-auditor", "description": "Renamed"}),
    );
    assert!(!err, "{renamed}");
    let (fetched_agent, err) = call_tool(&cfg, &root, "saio_get_agent", json!({"id": agent_id}));
    assert!(!err);
    assert_eq!(fetched_agent["role"], "sec-auditor");

    let (disabled, err) = call_tool(
        &cfg,
        &root,
        "saio_set_agent_enabled",
        json!({"id": agent_id, "enabled": false}),
    );
    assert!(!err);
    assert_eq!(disabled["enabled"], false);

    // Delete agent via MCP and verify not-found error on repeat.
    let (deleted_agent, err) = call_tool(&cfg, &root, "saio_delete_agent", json!({"id": agent_id}));
    assert!(!err, "{deleted_agent}");
    assert_eq!(deleted_agent["deleted"], agent_id);
    assert_eq!(
        deleted_agent["affected_workflows"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let (_, repeat_err) = call_tool(&cfg, &root, "saio_delete_agent", json!({"id": agent_id}));
    assert!(repeat_err);

    let (_, err) = call_tool(&cfg, &root, "saio_delete_role", json!({"id": role_id}));
    assert!(!err);

    // Skills + skill budget
    let (skill, err) = call_tool(
        &cfg,
        &root,
        "saio_save_skill",
        json!({
            "name": "Rust Idioms",
            "content": "Prefer iterators.",
            "activation": {"mode": "global"}
        }),
    );
    assert!(!err, "{skill}");
    let skill_id = skill["id"].as_str().unwrap().to_owned();
    let (sk_dis, err) = call_tool(
        &cfg,
        &root,
        "saio_set_skill_enabled",
        json!({"id": skill_id, "enabled": false}),
    );
    assert!(!err);
    assert_eq!(sk_dis["enabled"], false);
    let (_, err) = call_tool(&cfg, &root, "saio_delete_skill", json!({"id": skill_id}));
    assert!(!err);

    let (sb, err) = call_tool(
        &cfg,
        &root,
        "saio_update_skill_budget",
        json!({"target_tokens_per_agent": 6000}),
    );
    assert!(!err);
    assert_eq!(sb["target_tokens_per_agent"], 6000);

    // Instructions
    let (ins, err) = call_tool(
        &cfg,
        &root,
        "saio_save_instruction",
        json!({"name": "Concise", "content": "Be brief.", "activation": {"mode": "global"}}),
    );
    assert!(!err, "{ins}");
    let ins_id = ins["id"].as_str().unwrap().to_owned();
    let (_, err) = call_tool(
        &cfg,
        &root,
        "saio_set_instruction_enabled",
        json!({"id": ins_id, "enabled": false}),
    );
    assert!(!err);
    let (_, err) = call_tool(
        &cfg,
        &root,
        "saio_delete_instruction",
        json!({"id": ins_id}),
    );
    assert!(!err);
}

#[test]
fn workflow_tools_schema_validate_save_autolayout_and_delete() {
    let (_s, cfg, root) = setup("cfg-mcp-wf");

    let (schema, err) = call_tool(&cfg, &root, "saio_get_workflow_schema", json!({}));
    assert!(!err);
    assert!(schema["enums"]["node_kinds"].as_array().unwrap().len() >= 16);
    assert_eq!(
        schema["enums"]["reasoning_efforts"]
            .as_array()
            .unwrap()
            .len(),
        crate::model::ReasoningEffort::ALL.len()
    );

    let (templates, err) = call_tool(&cfg, &root, "saio_list_workflow_templates", json!({}));
    assert!(!err);
    assert_eq!(templates["templates"].as_array().unwrap().len(), 3);

    // Invalid workflow (missing agent profile)
    let (bad, err) = call_tool(
        &cfg,
        &root,
        "saio_validate_workflow",
        json!({
            "name": "Bad Flow",
            "nodes": [{"id": "step1", "kind": "agent", "depends_on": []}]
        }),
    );
    assert!(!err);
    assert_eq!(bad["valid"], false);
    assert!(!bad["errors"].as_array().unwrap().is_empty());

    // Fetch an existing seeded agent to build a valid workflow.
    let (agents, _) = call_tool(&cfg, &root, "saio_list_agents", json!({}));
    let agent_id = agents["agents"][0]["id"].as_str().unwrap().to_owned();

    let flow_args = json!({
        "name": "Two Step Flow",
        "description": "Created via MCP",
        "nodes": [
            {"id": "step_a", "kind": "agent", "profile_id": agent_id, "depends_on": []},
            {"id": "step_b", "kind": "human_approval", "depends_on": ["step_a"]}
        ]
    });
    let (good, err) = call_tool(&cfg, &root, "saio_validate_workflow", flow_args.clone());
    assert!(!err);
    assert_eq!(good["valid"], true);

    let (saved, err) = call_tool(&cfg, &root, "saio_save_workflow", flow_args);
    assert!(!err, "{saved}");
    let wf_id = saved["workflow"]["id"].as_str().unwrap().to_owned();
    let layout = saved["workflow"]["layout"].as_object().unwrap();
    assert!(layout.contains_key("step_a"));
    assert!(layout.contains_key("step_b"));
    assert!(
        layout["step_b"][0].as_f64().unwrap() > layout["step_a"][0].as_f64().unwrap(),
        "downstream node should sit in a later column"
    );

    let (fetched, err) = call_tool(&cfg, &root, "saio_get_workflow", json!({"id": wf_id}));
    assert!(!err);
    assert_eq!(fetched["name"], "Two Step Flow");

    let (_, err) = call_tool(&cfg, &root, "saio_delete_workflow", json!({"id": wf_id}));
    assert!(!err);
}

#[test]
fn workflow_schema_documents_all_node_config_fields_and_roundtrips_source_control() {
    let (_s, cfg, root) = setup("cfg-mcp-sc-schema");

    let (schema, err) = call_tool(&cfg, &root, "saio_get_workflow_schema", json!({}));
    assert!(!err);

    // Every serialized NodeConfig field is documented under flow_node.config.
    let documented = schema["flow_node"]["config"].as_object().unwrap();
    let default_cfg = serde_json::to_value(crate::model::NodeConfig::default()).unwrap();
    let actual_keys: BTreeSet<&str> = default_cfg
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let documented_keys: BTreeSet<&str> = documented.keys().map(String::as_str).collect();
    assert_eq!(
        documented_keys, actual_keys,
        "flow_node.config in workflow_schema() must stay 1-to-1 with NodeConfig fields"
    );

    for key in [
        "skip_approval",
        "merge_pr",
        "wait_for_ci",
        "update_base_branch",
        "force_push",
        "ci_poll_seconds",
        "ci_timeout_minutes",
        "expiry_hours",
        "prompt_template",
        "on_conflict",
        "conflict_profile_id",
        "commands",
        "options",
    ] {
        assert!(
            documented.contains_key(key),
            "expected flow_node.config to document {key}"
        );
    }

    let conflict_policies = schema["enums"]["conflict_policies"].as_array().unwrap();
    assert_eq!(conflict_policies.len(), 3);

    // Find a writable agent profile to use for the build step and conflict resolution.
    let (agents, _) = call_tool(&cfg, &root, "saio_list_agents", json!({}));
    let writer_id = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|a| {
            let id = a["id"].as_str()?;
            let (full, err) = call_tool(&cfg, &root, "saio_get_agent", json!({"id": id}));
            (!err && full["permissions"]["filesystem"]["write"].as_bool() == Some(true))
                .then(|| id.to_owned())
        })
        .expect("seeded agents include a writable profile");

    let sc_flow = json!({
        "name": "Source Control Roundtrip",
        "description": "Verifies SourceControl NodeConfig fields round-trip cleanly",
        "nodes": [
            {
                "id": "build",
                "kind": "agent",
                "profile_id": writer_id,
                "depends_on": []
            },
            {
                "id": "ship",
                "kind": "source_control",
                "profile_id": writer_id,
                "depends_on": ["build"],
                "approval_required": false,
                "config": {
                    "sc_action": "full",
                    "skip_approval": true,
                    "merge_pr": true,
                    "merge_method": "squash",
                    "wait_for_ci": true,
                    "ci_poll_seconds": 15,
                    "ci_timeout_minutes": 45,
                    "update_base_branch": true,
                    "force_push": true,
                    "expiry_hours": 12,
                    "prompt_template": "Summarize the changes concisely.",
                    "on_conflict": "agent_review",
                    "conflict_profile_id": writer_id
                }
            }
        ]
    });

    let (val, err) = call_tool(&cfg, &root, "saio_validate_workflow", sc_flow.clone());
    assert!(!err, "{val}");
    assert_eq!(val["valid"], true, "validation errors: {val}");

    let (saved, err) = call_tool(&cfg, &root, "saio_save_workflow", sc_flow);
    assert!(!err, "{saved}");
    let wf_id = saved["workflow"]["id"].as_str().unwrap().to_owned();

    let (fetched, err) = call_tool(&cfg, &root, "saio_get_workflow", json!({"id": wf_id}));
    assert!(!err, "{fetched}");
    let ship = fetched["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "ship")
        .unwrap();
    let cfg_out = &ship["config"];
    assert_eq!(cfg_out["sc_action"], "full");
    assert_eq!(cfg_out["skip_approval"], true);
    assert_eq!(cfg_out["merge_pr"], true);
    assert_eq!(cfg_out["merge_method"], "squash");
    assert_eq!(cfg_out["wait_for_ci"], true);
    assert_eq!(cfg_out["ci_poll_seconds"], 15);
    assert_eq!(cfg_out["ci_timeout_minutes"], 45);
    assert_eq!(cfg_out["update_base_branch"], true);
    assert_eq!(cfg_out["force_push"], true);
    assert_eq!(cfg_out["expiry_hours"], 12);
    assert_eq!(
        cfg_out["prompt_template"],
        "Summarize the changes concisely."
    );
    assert_eq!(cfg_out["on_conflict"], "agent_review");
    assert_eq!(cfg_out["conflict_profile_id"], writer_id);
}

#[test]
fn project_tools_and_secret_redaction_end_to_end() {
    let (_s, cfg, root) = setup("cfg-mcp-proj");

    let (proj, err) = call_tool(
        &cfg,
        &root,
        "saio_update_project",
        json!({"name": "Renamed Project", "description": "Updated"}),
    );
    assert!(!err, "{proj}");
    assert_eq!(proj["name"], "Renamed Project");

    let (budget, err) = call_tool(
        &cfg,
        &root,
        "saio_update_project_budget",
        json!({"max_concurrency": 4, "max_concurrent_runs": 2, "max_cost_per_task": 5.0}),
    );
    assert!(!err, "{budget}");
    assert_eq!(budget["max_concurrency"], 4);

    let (policy, err) = call_tool(
        &cfg,
        &root,
        "saio_update_tool_policy",
        json!({
            "git_hooks": true,
            "tools": [{"id": "", "name": "Tests", "description": "Run tests", "command": "cargo test", "enabled": true, "agent_ids": []}]
        }),
    );
    assert!(!err, "{policy}");
    assert_eq!(policy["git_hooks"], true);
    assert_eq!(policy["tools"].as_array().unwrap().len(), 1);

    // Workflow binding
    let (flows, _) = call_tool(&cfg, &root, "saio_list_workflows", json!({}));
    let flow_id = flows["workflows"][0]["id"].as_str().unwrap().to_owned();
    let (binding, err) = call_tool(
        &cfg,
        &root,
        "saio_update_workflow_binding",
        json!({"flow_id": flow_id, "active_version": 1, "max_concurrency": 2}),
    );
    assert!(!err, "{binding}");
    assert_eq!(binding["active_version"], 1);
    let (bindings, err) = call_tool(&cfg, &root, "saio_list_workflow_bindings", json!({}));
    assert!(!err);
    assert_eq!(bindings["bindings"].as_array().unwrap().len(), 1);

    // Automation
    let (auto, err) = call_tool(
        &cfg,
        &root,
        "saio_update_automation",
        json!({"enabled": true, "workflow_id": flow_id, "interval_minutes": 30}),
    );
    assert!(!err, "{auto}");
    assert_eq!(auto["interval_minutes"], 30);

    // Trigger
    let (trg, err) = call_tool(
        &cfg,
        &root,
        "saio_save_trigger",
        json!({
            "name": "Hourly",
            "flow_id": flow_id,
            "enabled": true,
            "spec": {"type": "schedule", "interval_seconds": 3600}
        }),
    );
    assert!(!err, "{trg}");
    let trg_id = trg["id"].as_str().unwrap().to_owned();
    let (_, err) = call_tool(&cfg, &root, "saio_delete_trigger", json!({"id": trg_id}));
    assert!(!err);

    // Destination
    let (dst, err) = call_tool(
        &cfg,
        &root,
        "saio_save_destination",
        json!({
            "name": "API",
            "enabled": true,
            "kind": {"type": "http_api", "base_url": "https://api.example.com", "allowed_methods": ["get"]}
        }),
    );
    assert!(!err, "{dst}");
    let dst_id = dst["id"].as_str().unwrap().to_owned();
    let (_, err) = call_tool(
        &cfg,
        &root,
        "saio_delete_destination",
        json!({"id": dst_id}),
    );
    assert!(!err);

    // Secret names: store metadata + in-memory secret value, verify value is never exposed.
    {
        let store = crate::store::Store::open(&project::db_path(&root)).unwrap();
        let meta = store
            .save_secret_meta(&SecretMeta {
                name: "Deploy Token".into(),
                description: "CI token".into(),
                ..SecretMeta::default()
            })
            .unwrap();
        let backend = InMemorySecrets::default();
        backend
            .put(&root, &meta.id, "SUPER_SECRET_VALUE_999")
            .unwrap();
    }
    let (secrets, err) = call_tool(&cfg, &root, "saio_list_secret_names", json!({}));
    assert!(!err);
    let raw_text = secrets.to_string();
    assert!(raw_text.contains("Deploy Token"));
    assert!(!raw_text.contains("SUPER_SECRET_VALUE_999"));

    // Tasks
    let (task, err) = call_tool(
        &cfg,
        &root,
        "saio_save_task",
        json!({"title": "Ship feature", "priority": "high", "status": "in_progress"}),
    );
    assert!(!err, "{task}");
    let task_id = task["id"].as_str().unwrap().to_owned();
    assert_eq!(task["status"], TaskStatus::InProgress.key());
    let (tasks, err) = call_tool(
        &cfg,
        &root,
        "saio_list_tasks",
        json!({"status": "in_progress"}),
    );
    assert!(!err);
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    let (_, err) = call_tool(&cfg, &root, "saio_delete_task", json!({"id": task_id}));
    assert!(!err);
}

#[test]
fn errors_unknown_tool_invalid_json_and_validation_failures() {
    let (_s, cfg, root) = setup("cfg-mcp-err");

    // Invalid JSON -> -32700
    let mut output = Vec::new();
    mcp::serve(&cfg, &root, Cursor::new("not valid json\n"), &mut output).unwrap();
    let reply: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(reply["error"]["code"], -32700);

    // Unknown tool -> -32602
    let unknown = rpc(
        &cfg,
        &root,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "saio_does_not_exist", "arguments": {}}
        }),
    );
    assert_eq!(unknown["error"]["code"], -32602);

    // Validation failure -> isError: true
    let (_, is_err) = call_tool(
        &cfg,
        &root,
        "saio_update_app_settings",
        json!({"max_queued_messages": 9999}),
    );
    assert!(is_err);
}

#[test]
fn symlink_config_dir_or_recent_json_is_refused() {
    let (_s, cfg, root) = setup("cfg-mcp-sym");
    let target = cfg.join("real.json");
    std::fs::write(&target, "{}").unwrap();
    let link = cfg.join("recent.json");

    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(&target, &link).is_ok();
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(&target, &link).is_ok();

    if created {
        let (_, is_err) = call_tool(&cfg, &root, "saio_get_app_settings", json!({}));
        assert!(is_err, "symlinked recent.json must be refused");
    }
}

#[test]
fn config_mcp_reports_permission_enforceability_blockers_on_agent_workflow_and_policy() {
    let (_s, cfg, root) = setup("cfg-mcp-perms");

    // Workflow schema documents agent permission constraints.
    let (schema_val, err) = call_tool(&cfg, &root, "saio_get_workflow_schema", json!({}));
    assert!(!err);
    assert!(schema_val["agent_permission_constraints"]["allowed_paths"].is_string());
    assert!(schema_val["agent_permission_constraints"]["denied_paths"].is_string());

    // Saving an agent with restricted allowed_paths returns workflow_warnings.
    let (agent_val, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "name": "Lead Scraper",
            "role": "worker",
            "provider": "claude-code",
            "model": "sonnet",
            "permissions": {
                "filesystem": {
                    "read": true,
                    "write": true,
                    "delete": false,
                    "allowed_paths": ["leads/**"]
                },
                "shell_execute": false,
                "guarded_shell": false,
                "load_user_config": false,
                "writable_roots": [],
                "git": { "read": false, "commit": false, "push": false, "pull_request": false },
                "network": "unrestricted",
                "secrets": "none",
                "can_ask": false
            }
        }),
    );
    assert!(!err, "{agent_val}");
    let agent_id = agent_val["id"].as_str().unwrap().to_owned();
    let warnings = agent_val["workflow_warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{agent_val}");
    assert_eq!(warnings[0]["reason"], "allowed_paths");

    // Validating a workflow using that agent marks runnable=false and lists the exact blocker.
    let wf = json!({
        "name": "Lead flow",
        "nodes": [{ "id": "scrape", "kind": "agent", "profile_id": agent_id }]
    });
    let (val, err) = call_tool(&cfg, &root, "saio_validate_workflow", wf.clone());
    assert!(!err, "{val}");
    assert_eq!(val["valid"], true);
    assert_eq!(val["runnable"], false);
    let blockers = val["run_blockers"].as_array().unwrap();
    assert!(
        blockers.iter().any(|b| b["node_id"] == "scrape"
            && b["agent_name"] == "Lead Scraper"
            && b["reason"] == "allowed_paths"),
        "{blockers:?}"
    );

    // Clearing allowed_paths to ["**"] with factory denied_paths + unrestricted network clears the blocker on Claude Code!
    let (fixed, err) = call_tool(
        &cfg,
        &root,
        "saio_save_agent",
        json!({
            "id": agent_id,
            "permissions": {
                "filesystem": {
                    "read": true,
                    "write": true,
                    "delete": false,
                    "allowed_paths": ["**"]
                },
                "shell_execute": false,
                "guarded_shell": false,
                "load_user_config": false,
                "writable_roots": [],
                "git": { "read": false, "commit": false, "push": false, "pull_request": false },
                "network": "unrestricted",
                "secrets": "none",
                "can_ask": false
            }
        }),
    );
    assert!(!err, "{fixed}");
    assert!(fixed.get("workflow_warnings").is_none(), "{fixed}");

    let (saved_wf, err) = call_tool(&cfg, &root, "saio_save_workflow", wf);
    assert!(!err, "{saved_wf}");

    // Updating project tool policy to an unenforceable network mode reports workflow_run_blockers.
    let (pol, err) = call_tool(
        &cfg,
        &root,
        "saio_update_tool_policy",
        json!({"network_mode": "allowlist"}),
    );
    assert!(!err, "{pol}");
    let pol_blockers = pol["workflow_run_blockers"].as_array().unwrap();
    assert!(
        pol_blockers
            .iter()
            .any(|b| b["node_id"] == "scrape" && b["reason"] == "network_hosts"),
        "{pol_blockers:?}"
    );
}

#[test]
fn every_permission_reason_has_dedicated_mcp_explanation_and_will_not_start_blocks_runnable() {
    for reason in crate::run::agent::ALL_PERMISSION_REASONS {
        let explanation = super::schema::permission_reason_explanation(reason, "codex");
        assert!(
            !explanation.starts_with("Client cannot enforce permission ("),
            "missing dedicated explanation for {reason}: {explanation}"
        );
    }

    // A dynamic::check WillNotStart refusal must set runnable=false in saio_validate_workflow.
    let (_s, cfg, root) = setup("cfg-mcp-will-not-start");
    let (agents, _) = call_tool(&cfg, &root, "saio_list_agents", json!({}));
    let builder_id = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["role"] == "worker")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let unwired = json!({
        "name": "Unwired Fanout",
        "nodes": [
            { "id": "work", "kind": "agent", "profile_id": builder_id },
            { "id": "split", "kind": "dynamic_fanout", "depends_on": ["work"] }
        ]
    });
    let (val, err) = call_tool(&cfg, &root, "saio_validate_workflow", unwired);
    assert!(!err, "{val}");
    assert_eq!(val["runnable"], false, "{val}");
    assert!(
        val["run_blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "will_not_start"),
        "{val}"
    );
}
