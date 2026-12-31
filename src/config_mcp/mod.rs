//! Local stdio MCP server (`saio --config-mcp <config_dir> <project_root>`) for `/config`
//! chat sessions. Exposes structured tools to inspect and update SAIO's own app-wide and
//! per-project configuration without modifying the project's source repository.

use std::path::Path;

use serde_json::{Value, json};

pub mod mcp;
pub mod schema;
#[cfg(test)]
mod tests;
mod tools_app;
mod tools_project;
mod tools_workflows;

/// The name of the MCP server in client configurations.
pub const SERVER: &str = "saio_config";

/// Every tool exposed by the `saio_config` MCP server.
pub const TOOLS: &[&str] = &[
    // App-wide tools
    "saio_overview",
    "saio_help_reference",
    "saio_get_app_settings",
    "saio_update_app_settings",
    "saio_list_providers",
    "saio_update_provider",
    "saio_list_roles",
    "saio_save_role",
    "saio_delete_role",
    "saio_list_agents",
    "saio_get_agent",
    "saio_save_agent",
    "saio_set_agent_enabled",
    "saio_delete_agent",
    "saio_list_skills",
    "saio_save_skill",
    "saio_set_skill_enabled",
    "saio_delete_skill",
    "saio_get_skill_budget",
    "saio_update_skill_budget",
    "saio_list_instructions",
    "saio_save_instruction",
    "saio_set_instruction_enabled",
    "saio_delete_instruction",
    // Workflow tools
    "saio_list_workflows",
    "saio_get_workflow",
    "saio_list_workflow_templates",
    "saio_get_workflow_schema",
    "saio_validate_workflow",
    "saio_save_workflow",
    "saio_delete_workflow",
    // Project tools
    "saio_get_project",
    "saio_update_project",
    "saio_get_project_budget",
    "saio_update_project_budget",
    "saio_get_tool_policy",
    "saio_update_tool_policy",
    "saio_list_workflow_bindings",
    "saio_update_workflow_binding",
    "saio_get_automation",
    "saio_update_automation",
    "saio_list_triggers",
    "saio_save_trigger",
    "saio_delete_trigger",
    "saio_list_destinations",
    "saio_save_destination",
    "saio_delete_destination",
    "saio_list_secret_names",
    "saio_list_tasks",
    "saio_save_task",
    "saio_delete_task",
];

/// System instructions injected into `/config` chat sessions.
pub const PROMPT_NOTE: &str = "You are in SAIO `/config` mode, configuring SAIO itself through \
    the `saio_config` MCP tools. The user's project workspace is strictly read-only and must \
    never be modified. Always inspect existing configuration first (`saio_overview` or the \
    relevant `saio_list_*` / `saio_get_*` tool) before making changes. Before creating or \
    updating a workflow, inspect `saio_get_workflow_schema` (or `saio_list_workflow_templates`) \
    and verify with `saio_validate_workflow` until there are zero errors AND zero `run_blockers` \
    so the workflow can actually start in the active project. For workflow agents, NEVER set \
    restricted `permissions.filesystem.allowed_paths` (such as `[\"src/**\"]` or `[\"leads/**\"]`): \
    clients cannot enforce folder allowlists in headless workflow runs, so leave `allowed_paths` \
    as `[\"**\"]` or empty (folder allowlists apply only to interactive conversations). Claude Code \
    already enforces project `denied_paths` (such as `**/.env`, `~/.ssh/**`) when `shell_execute` \
    is off or `guarded_shell` is on — do NOT clear `denied_paths` for non-shell Claude Code \
    workflows; Codex and Antigravity require empty `denied_paths`. Confirm with the user in chat \
    before destructive deletions (deleting workflows, agents, roles, skills, instructions, \
    triggers, destinations, or tasks). After applying changes, summarize clearly what you \
    changed and where the user can view or use it in SAIO.";

/// How a client is told to start the configuration MCP server: this executable, with the
/// app config directory and the active project directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    command: String,
    config_dir: String,
    root: String,
}

impl Server {
    /// `None` when a path is not plain text a client configuration can carry.
    pub fn new(command: &Path, config_dir: &Path, root: &Path) -> Option<Self> {
        let text = |path: &Path| {
            path.to_str()
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
                .map(str::to_owned)
        };
        Some(Self {
            command: text(command)?,
            config_dir: text(config_dir)?,
            root: text(root)?,
        })
    }

    /// This executable serving `config_dir` and the project at `root`.
    pub fn current(config_dir: &Path, root: &Path) -> Option<Self> {
        Self::new(&std::env::current_exe().ok()?, config_dir, root)
    }

    pub fn args(&self) -> [&str; 3] {
        ["--config-mcp", &self.config_dir, &self.root]
    }

    /// One server entry for Claude Code's `--mcp-config`.
    pub fn claude_entry(&self) -> Value {
        json!({
            "type": "stdio",
            "command": self.command,
            "args": self.args(),
        })
    }

    /// One server entry for Antigravity ACP `session/new` `mcpServers`.
    pub fn acp_server(&self) -> Value {
        json!({
            "name": SERVER,
            "command": self.command,
            "args": self.args(),
            "env": [],
        })
    }

    /// One server entry for Codex's `mcp_servers` table.
    pub fn codex_entry(&self) -> Value {
        json!({
            "command": self.command,
            "args": self.args(),
            "default_tools_approval_mode": "approve",
        })
    }
}

/// `mcp__saio_config__<tool>` names Claude Code gives these tools.
pub fn claude_tools() -> Vec<String> {
    TOOLS
        .iter()
        .map(|tool| format!("mcp__{SERVER}__{tool}"))
        .collect()
}

/// Whether `name` is one of this server's Claude Code tool names.
pub fn is_claude_tool(name: &str) -> bool {
    name.strip_prefix(&format!("mcp__{SERVER}__"))
        .is_some_and(|tool| TOOLS.contains(&tool))
}
