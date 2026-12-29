use serde::{Deserialize, Serialize};

use super::*;

// ---- Agent roles -----------------------------------------------------------

/// A user-configurable role label shared across agents, skills and instructions.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentRole {
    pub id: String,
    pub name: String,
    pub description: String,
    pub updated_at: Iso8601,
}

/// What the operator edits on a role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleInput {
    pub name: String,
    pub description: String,
}

// ---- Agent profiles --------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Disabled,
    Allowlist,
    Restricted,
    Unrestricted,
}

impl NetworkMode {
    pub const ALL: [NetworkMode; 4] = [
        Self::Disabled,
        Self::Allowlist,
        Self::Restricted,
        Self::Unrestricted,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Allowlist => "allowlist",
            Self::Restricted => "restricted",
            Self::Unrestricted => "unrestricted",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretsMode {
    None,
    Selected,
    RuntimeInjected,
}

impl SecretsMode {
    pub const ALL: [SecretsMode; 3] = [Self::None, Self::Selected, Self::RuntimeInjected];

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Selected => "selected",
            Self::RuntimeInjected => "runtime_injected",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FilesystemPermissions {
    pub read: bool,
    pub write: bool,
    pub delete: bool,
    pub allowed_paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GitPermissions {
    pub read: bool,
    /// The agent may commit on its own ("autonomous"); off, only the operator commits ("manual").
    pub commit: bool,
    /// The agent may push on its own; off, only the operator pushes.
    pub push: bool,
    /// The agent may open a pull request on its own; off, only the operator opens one.
    #[serde(default)]
    pub pull_request: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentPermissions {
    pub filesystem: FilesystemPermissions,
    pub shell_execute: bool,
    pub git: GitPermissions,
    pub network: NetworkMode,
    pub secrets: SecretsMode,
    /// Ids of the project's custom tools this agent may run, see `ToolPolicy::tools`.
    #[serde(default)]
    pub tools: Vec<String>,
    /// The agent may end a step with a question for the operator and carry on, in the same
    /// client session, once it is answered. Off unless the profile says so.
    #[serde(default)]
    pub can_ask: bool,
    /// The shell runs even where the client cannot hold it to the file and network rules:
    /// destructive commands SAIO recognizes ask the operator in a conversation and are denied
    /// in a workflow, and the agent is told to ask before anything destructive.
    #[serde(default)]
    pub guarded_shell: bool,
    /// The client loads the operator's own settings, MCP servers, hooks, rules and commands.
    #[serde(default)]
    pub load_user_config: bool,
    /// Extra folders a Codex sandbox may write, beside the worktree.
    #[serde(default)]
    pub writable_roots: Vec<String>,
}

impl AgentPermissions {
    /// Read access to the repository and nothing else.
    pub fn read_only() -> Self {
        Self {
            filesystem: FilesystemPermissions {
                read: true,
                write: false,
                delete: false,
                allowed_paths: vec!["**".into()],
            },
            shell_execute: false,
            git: GitPermissions {
                read: true,
                commit: false,
                push: false,
                pull_request: false,
            },
            network: NetworkMode::Disabled,
            secrets: SecretsMode::None,
            tools: Vec::new(),
            can_ask: false,
            guarded_shell: false,
            load_user_config: false,
            writable_roots: Vec::new(),
        }
    }

    pub fn can_write(&self) -> bool {
        self.filesystem.write || self.filesystem.delete || self.git.commit || self.git.push
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentLimits {
    pub max_turns: Option<u32>,
    pub max_runtime_seconds: Option<u32>,
    pub max_tool_calls: Option<u32>,
    /// Most parallel instances a flow may run for this profile.
    pub max_instances: u32,
    /// Questions a step of this agent may ask the operator before it must report.
    #[serde(default = "default_max_questions")]
    pub max_questions: Option<u32>,
}

fn default_max_questions() -> Option<u32> {
    Some(3)
}

impl Default for AgentLimits {
    fn default() -> Self {
        Self {
            max_turns: None,
            max_runtime_seconds: None,
            max_tool_calls: None,
            max_instances: 1,
            max_questions: default_max_questions(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModelPolicy {
    /// Provider id (`claude-code`, `codex`, `antigravity`, `llama-cpp`, `lm-studio`).
    pub provider: String,
    pub model: String,
    /// Reasoning effort for models that support it (`Default` lets the client decide).
    #[serde(default)]
    pub effort: ReasoningEffort,
    pub fallbacks: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Instructions {
    pub preset: String,
    pub custom: Option<String>,
}

impl Instructions {
    /// The instruction text the agent editor shows for `role` (lowercase): a preset that
    /// differs from the role name leads the custom text, one that equals it adds nothing.
    pub fn editable_text(&self, role: &str) -> String {
        let preset = self.preset.trim();
        let custom = self.custom.as_deref().unwrap_or_default();
        if preset.is_empty() || preset.to_lowercase() == role {
            custom.to_owned()
        } else if custom.trim().is_empty() {
            preset.to_owned()
        } else {
            format!("{preset}\n\n{custom}")
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentChange {
    Created,
    Edited,
    Enabled,
    Disabled,
}

impl AgentChange {
    pub fn key(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Edited => "edited",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentVersion {
    pub version: u32,
    pub created_at: Iso8601,
    pub actor: String,
    pub change: AgentChange,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: String,
    pub version: u32,
    pub enabled: bool,
    pub model_policy: ModelPolicy,
    pub instructions: Instructions,
    pub permissions: AgentPermissions,
    pub limits: AgentLimits,
    pub output_schema: String,
    /// Ids of app-wide skills explicitly assigned to this profile.
    #[serde(default)]
    pub skill_ids: Vec<String>,
    /// Ids of inherited global or role-matched skills opted out for this profile.
    #[serde(default)]
    pub excluded_skill_ids: Vec<String>,
    #[serde(default)]
    pub instruction_ids: Vec<String>,
    #[serde(default)]
    pub excluded_instruction_ids: Vec<String>,
    pub updated_at: Iso8601,
    pub versions: Vec<AgentVersion>,
}

/// What the operator edits on a profile: everything but identity and history.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentInput {
    pub name: String,
    pub description: String,
    pub role: String,
    pub model_policy: ModelPolicy,
    pub instructions: Instructions,
    pub permissions: AgentPermissions,
    pub limits: AgentLimits,
    pub output_schema: String,
    pub skill_ids: Vec<String>,
    pub excluded_skill_ids: Vec<String>,
    pub instruction_ids: Vec<String>,
    pub excluded_instruction_ids: Vec<String>,
}

impl AgentInput {
    pub fn from_profile(profile: &AgentProfile) -> Self {
        Self {
            name: profile.name.clone(),
            description: profile.description.clone(),
            role: profile.role.clone(),
            model_policy: profile.model_policy.clone(),
            instructions: profile.instructions.clone(),
            permissions: profile.permissions.clone(),
            limits: profile.limits.clone(),
            output_schema: profile.output_schema.clone(),
            skill_ids: profile.skill_ids.clone(),
            excluded_skill_ids: profile.excluded_skill_ids.clone(),
            instruction_ids: profile.instruction_ids.clone(),
            excluded_instruction_ids: profile.excluded_instruction_ids.clone(),
        }
    }
}
