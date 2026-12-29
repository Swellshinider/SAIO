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
    /// Discovered models and their per-model reasoning effort metadata for native clients.
    #[serde(default)]
    pub model_catalog: Vec<ProviderModel>,
}

/// Maps one reasoning effort level to an effort-suffixed native model ID
/// (for example `gemini-4-neon-high` grouped under base model `gemini-4-neon`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EffortModelVariant {
    pub effort: ReasoningEffort,
    pub model_id: String,
}

/// One discovered or fallback model for a provider, including its supported effort levels.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderModel {
    /// Canonical model ID (or base ID when effort-suffixed variants are grouped).
    pub id: String,
    /// Human-readable label displayed in pickers and inspector rows.
    pub display_name: String,
    /// Reasoning effort levels supported by this model. Empty when effort is unsupported.
    #[serde(default)]
    pub supported_efforts: Vec<ReasoningEffort>,
    /// Provider's recommended default effort for this model, when effort is supported.
    #[serde(default)]
    pub default_effort: Option<ReasoningEffort>,
    /// Effort-suffixed native model IDs grouped under this base model, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_models: Vec<EffortModelVariant>,
}

impl ProviderModel {
    /// Whether this model exposes selectable reasoning effort levels.
    pub fn supports_effort(&self) -> bool {
        !self.supported_efforts.is_empty()
    }

    /// Resolves `requested` to a level supported by this model, preferring `requested`
    /// (with `Max <-> XHigh` equivalence), then `default_effort`, then the first supported level.
    /// Returns `None` when this model does not support reasoning effort.
    pub fn effective_effort(&self, requested: Option<ReasoningEffort>) -> Option<ReasoningEffort> {
        if self.supported_efforts.is_empty() {
            return None;
        }
        if let Some(req) = requested.filter(|e| *e != ReasoningEffort::Default) {
            if self.supported_efforts.contains(&req) {
                return Some(req);
            }
            if req == ReasoningEffort::Max
                && self.supported_efforts.contains(&ReasoningEffort::XHigh)
            {
                return Some(ReasoningEffort::XHigh);
            }
            if req == ReasoningEffort::XHigh
                && self.supported_efforts.contains(&ReasoningEffort::Max)
            {
                return Some(ReasoningEffort::Max);
            }
        }
        if let Some(def) = self
            .default_effort
            .filter(|e| self.supported_efforts.contains(e))
        {
            return Some(def);
        }
        self.supported_efforts.first().copied()
    }

    /// Resolves the native model ID to pass to the client for `effort`.
    /// For grouped effort-suffixed models, returns the matching variant's ID.
    pub fn resolve_model_id(&self, effort: ReasoningEffort) -> &str {
        if self.effort_models.is_empty() {
            return &self.id;
        }
        let target = self.effective_effort(Some(effort));
        if let Some(level) = target
            && let Some(variant) = self.effort_models.iter().find(|v| v.effort == level)
        {
            return &variant.model_id;
        }
        self.effort_models
            .first()
            .map(|v| v.model_id.as_str())
            .unwrap_or(&self.id)
    }

    /// True if `model_id` matches this model's canonical ID or any of its effort variants.
    pub fn matches_model_id(&self, model_id: &str) -> bool {
        self.id == model_id || self.effort_models.iter().any(|v| v.model_id == model_id)
    }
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
