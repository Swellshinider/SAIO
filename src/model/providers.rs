use serde::{Deserialize, Serialize};

use super::*;

// ---- Providers -------------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Api,
    NativeClient,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    /// Never checked. API providers stay here: SAIO makes no provider calls.
    Configured,
    /// The client is installed and answered `--version`.
    Available,
    /// The client is missing or failed to answer.
    Unavailable,
}

impl ProviderStatus {
    pub fn key(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub enabled: bool,
    pub status: ProviderStatus,
    pub last_checked_at: Option<Iso8601>,
    /// First line of the client's `--version` output, when it answered.
    pub version: Option<String>,
}

/// One model the registry lists for a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub provider_id: &'static str,
    pub name: &'static str,
}

// ---- Project settings ------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BudgetAction {
    Warn,
    PauseForApproval,
    Stop,
}

impl BudgetAction {
    pub const ALL: [BudgetAction; 3] = [Self::Warn, Self::PauseForApproval, Self::Stop];

    pub fn key(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::PauseForApproval => "pause_for_approval",
            Self::Stop => "stop",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Budget {
    pub max_cost_per_task: f64,
    pub max_agent_runs: u32,
    pub max_total_tokens: u64,
    pub max_runtime_minutes: u32,
    /// 1 to 100.
    pub warning_threshold_percent: u32,
    pub on_threshold: BudgetAction,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_cost_per_task: 10.0,
            max_agent_runs: 10,
            max_total_tokens: 500_000,
            max_runtime_minutes: 60,
            warning_threshold_percent: 80,
            on_threshold: BudgetAction::Warn,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Escalation {
    AutoDeny,
    AutoAllow,
    HumanApproval,
}

impl Escalation {
    pub const ALL: [Escalation; 3] = [Self::AutoDeny, Self::AutoAllow, Self::HumanApproval];

    pub fn key(self) -> &'static str {
        match self {
            Self::AutoDeny => "auto_deny",
            Self::AutoAllow => "auto_allow",
            Self::HumanApproval => "human_approval",
        }
    }
}

/// A custom command an agent may run: one exact shell command the operator wrote.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tool {
    /// Empty until the first save, which makes one from the name.
    pub id: String,
    pub name: String,
    pub description: String,
    pub command: String,
    pub enabled: bool,
}

impl Tool {
    /// The longest command a tool holds.
    pub const MAX_COMMAND: usize = 200;

    /// Whether `command` is one plain command: 1 to 200 characters, each a letter or digit
    /// (ASCII) or one of ` _./:=,+@%-`. Nothing else, so no shell syntax, glob, control or
    /// invisible character, and the line a client matches is the command that runs.
    pub fn command_ok(command: &str) -> bool {
        (1..=Self::MAX_COMMAND).contains(&command.chars().count())
            && command
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || " _./:=,+@%-".contains(c))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolPolicy {
    pub network_mode: NetworkMode,
    pub allowlist: Vec<String>,
    pub denied_paths: Vec<String>,
    pub denied_commands: Vec<String>,
    pub escalation_default: Escalation,
    /// Custom tools. Older documents have none.
    #[serde(default)]
    pub tools: Vec<Tool>,
}

/// The enabled tools of `policy` that `profile` is assigned.
pub fn assigned<'a>(
    profile: &'a AgentPermissions,
    policy: &'a ToolPolicy,
) -> impl Iterator<Item = &'a Tool> {
    policy
        .tools
        .iter()
        .filter(|t| t.enabled && profile.tools.contains(&t.id))
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            network_mode: NetworkMode::Disabled,
            allowlist: Vec::new(),
            denied_paths: vec!["/etc/**".into(), "~/.ssh/**".into(), "**/.env".into()],
            denied_commands: vec!["rm -rf /".into(), "sudo *".into()],
            escalation_default: Escalation::HumanApproval,
            tools: Vec::new(),
        }
    }
}
