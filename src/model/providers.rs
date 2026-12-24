use serde::{Deserialize, Serialize};

use super::*;

// ---- Providers -------------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Api,
    NativeClient,
    /// A local model server (llama.cpp, LM Studio) that Claude Code talks to.
    LocalServer,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    /// Never checked. API providers stay here: SAIO makes no calls to them.
    Configured,
    /// The client is installed and answered `--version` (and a local server listed its models).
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
    /// The subscription limits the client last answered with.
    #[serde(default)]
    pub usage: Option<ProviderUsage>,
    /// A local server's loopback address, such as `http://127.0.0.1:8080`.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The model ids a local server listed at its last check.
    #[serde(default)]
    pub models: Vec<String>,
}

/// One rolling subscription limit.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageWindow {
    /// The model group the window limits, when the client splits them.
    pub scope: Option<String>,
    pub minutes: u32,
    /// 0 to 100.
    pub used_percent: u8,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProviderUsage {
    pub windows: Vec<UsageWindow>,
    pub plan: Option<String>,
    pub checked_at: Iso8601,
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
    /// The four maximums: None is no limit.
    pub max_cost_per_task: Option<f64>,
    pub max_agent_runs: Option<u32>,
    pub max_total_tokens: Option<u64>,
    pub max_runtime_minutes: Option<u32>,
    /// 1 to 100.
    pub warning_threshold_percent: u32,
    pub on_threshold: BudgetAction,
    /// Most agents a run of this project runs at once.
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: u32,
    /// Most workflows that may execute simultaneously in this project (`1..=16`).
    #[serde(default = "default_max_concurrent_runs")]
    pub max_concurrent_runs: u32,
    /// Most items a dynamic node accepts from an agent's plan.
    #[serde(default = "default_max_plan_items")]
    pub max_plan_items: u32,
}

fn default_max_concurrency() -> u32 {
    8
}

fn default_max_concurrent_runs() -> u32 {
    1
}

fn default_max_plan_items() -> u32 {
    16
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_cost_per_task: None,
            max_agent_runs: None,
            max_total_tokens: None,
            max_runtime_minutes: None,
            warning_threshold_percent: 80,
            on_threshold: BudgetAction::Warn,
            max_concurrency: default_max_concurrency(),
            max_concurrent_runs: default_max_concurrent_runs(),
            max_plan_items: default_max_plan_items(),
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
    /// Global agent profile ids permitted to run this project tool.
    #[serde(default)]
    pub agent_ids: Vec<String>,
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
    /// Codex features SAIO leaves on, out of the ones it turns off (`run::agent::CODEX_OFF`).
    #[serde(default)]
    pub codex_features: Vec<String>,
    /// Environment variable names clients inherit beside SAIO's own allowlist.
    #[serde(default)]
    pub inherit_env: Vec<String>,
    /// SAIO's own Git runs the repository's hooks (and push skips `--no-verify`).
    #[serde(default)]
    pub git_hooks: bool,
    /// SAIO's own commits and pushes follow the repository's signing configuration.
    #[serde(default)]
    pub git_signing: bool,
    /// The remote SAIO pushes to and opens pull requests on.
    #[serde(default = "default_remote")]
    pub remote: String,
}

fn default_remote() -> String {
    "origin".into()
}

/// The enabled tools of `policy` that `profile` is assigned.
pub fn assigned<'a>(
    profile: &'a AgentProfile,
    policy: &'a ToolPolicy,
) -> impl Iterator<Item = &'a Tool> {
    policy
        .tools
        .iter()
        .filter(|t| t.enabled && t.agent_ids.contains(&profile.id))
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            network_mode: NetworkMode::Disabled,
            allowlist: Vec::new(),
            denied_paths: vec![
                "/etc/**".into(),
                "~/.ssh/**".into(),
                "**/.env".into(),
                "**/.git/**".into(),
            ],
            denied_commands: vec!["rm -rf /".into(), "sudo *".into()],
            escalation_default: Escalation::HumanApproval,
            tools: Vec::new(),
            codex_features: Vec::new(),
            inherit_env: Vec::new(),
            git_hooks: false,
            git_signing: false,
            remote: default_remote(),
        }
    }
}
