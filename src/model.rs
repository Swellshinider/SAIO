//! Domain types. They serialize to the JSON stored in `.saio/saio.db`.
//! Agent execution is not part of this slice, so there are no run types.

use serde::{Deserialize, Serialize};

pub type Iso8601 = String;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Canonical path of the project directory.
    pub path: String,
    pub created_at: Iso8601,
}

/// A settings section that can be copied from another project.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Agents,
    Flows,
    Providers,
    Budget,
    ToolPolicy,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Agents,
        Section::Flows,
        Section::Providers,
        Section::Budget,
        Section::ToolPolicy,
    ];

    /// Catalog key suffix: `setup.section.<key>`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Flows => "flows",
            Self::Providers => "providers",
            Self::Budget => "budget",
            Self::ToolPolicy => "tool_policy",
        }
    }
}

// ---- Tasks -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    InProgress,
    Blocked,
    Done,
}

impl TaskStatus {
    pub const ALL: [TaskStatus; 4] = [Self::Open, Self::InProgress, Self::Blocked, Self::Done];

    pub fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    Medium,
    High,
    Critical,
}

impl Priority {
    pub const ALL: [Priority; 4] = [Self::Low, Self::Medium, Self::High, Self::Critical];

    pub fn key(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub acceptance_criteria: Vec<String>,
    pub priority: Priority,
    pub status: TaskStatus,
    pub labels: Vec<String>,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
}

/// What the operator sets when creating or editing a task.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskInput {
    pub title: String,
    pub description: String,
    pub acceptance_criteria: Vec<String>,
    pub priority: Priority,
    pub labels: Vec<String>,
}

// ---- Agent profiles --------------------------------------------------------

/// Roles SAIO ships names for. Custom roles are allowed.
pub const STANDARD_ROLES: [&str; 10] = [
    "manager",
    "orchestrator",
    "explorer",
    "context_synthesizer",
    "planner",
    "worker",
    "integrator",
    "test_agent",
    "reviewer",
    "review_synthesizer",
];

/// Roles that stay read-only unless a flow node confirms an override.
pub const READ_ONLY_ROLES: [&str; 3] = ["planner", "explorer", "reviewer"];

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
    pub commit: bool,
    pub push: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentPermissions {
    pub filesystem: FilesystemPermissions,
    pub shell_execute: bool,
    pub git: GitPermissions,
    pub network: NetworkMode,
    pub secrets: SecretsMode,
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
            },
            network: NetworkMode::Disabled,
            secrets: SecretsMode::None,
        }
    }

    pub fn can_write(&self) -> bool {
        self.filesystem.write || self.filesystem.delete || self.git.commit || self.git.push
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentLimits {
    pub max_turns: u32,
    pub max_runtime_seconds: u32,
    pub max_tool_calls: u32,
    /// Most parallel instances a flow may run for this profile.
    pub max_instances: u32,
}

impl Default for AgentLimits {
    fn default() -> Self {
        Self {
            max_turns: 50,
            max_runtime_seconds: 1800,
            max_tool_calls: 200,
            max_instances: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModelPolicy {
    /// Provider id (`claude-code`, `anthropic`, ...).
    pub provider: String,
    pub model: String,
    pub fallbacks: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Instructions {
    pub preset: String,
    pub custom: Option<String>,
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
        }
    }
}

// ---- Workflow definitions --------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Agent,
    HumanApproval,
    TestPipeline,
    OrchestratorDecision,
    Integration,
    SourceControl,
    DynamicFanout,
    Join,
}

impl NodeKind {
    pub const ALL: [NodeKind; 8] = [
        Self::Agent,
        Self::HumanApproval,
        Self::TestPipeline,
        Self::OrchestratorDecision,
        Self::Integration,
        Self::SourceControl,
        Self::DynamicFanout,
        Self::Join,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::HumanApproval => "human_approval",
            Self::TestPipeline => "test_pipeline",
            Self::OrchestratorDecision => "orchestrator_decision",
            Self::Integration => "integration",
            Self::SourceControl => "source_control",
            Self::DynamicFanout => "dynamic_fanout",
            Self::Join => "join",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpawnPolicy {
    Fixed,
    Orchestrator,
    PerPlanItem,
    Conditional,
}

impl SpawnPolicy {
    pub const ALL: [SpawnPolicy; 4] = [
        Self::Fixed,
        Self::Orchestrator,
        Self::PerPlanItem,
        Self::Conditional,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Orchestrator => "orchestrator",
            Self::PerPlanItem => "per_plan_item",
            Self::Conditional => "conditional",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureAction {
    Retry,
    Block,
    AwaitDecision,
}

impl FailureAction {
    pub const ALL: [FailureAction; 3] = [Self::Retry, Self::Block, Self::AwaitDecision];

    pub fn key(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Block => "block",
            Self::AwaitDecision => "await_decision",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlowMode {
    Manual,
    Recommended,
    Automatic,
}

impl FlowMode {
    pub const ALL: [FlowMode; 3] = [Self::Manual, Self::Recommended, Self::Automatic];

    pub fn key(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Recommended => "recommended",
            Self::Automatic => "automatic",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Spawn {
    pub policy: SpawnPolicy,
    pub min_instances: u32,
    pub max_instances: u32,
    pub concurrency_cap: u32,
}

impl Default for Spawn {
    fn default() -> Self {
        Self {
            policy: SpawnPolicy::Fixed,
            min_instances: 1,
            max_instances: 1,
            concurrency_cap: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OnFailure {
    pub action: FailureAction,
    pub max_retries: u32,
}

/// Kind-specific fields: approval expiry, test commands, decision options.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct NodeConfig {
    pub expiry_hours: Option<u32>,
    pub commands: Vec<String>,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FlowNode {
    pub id: String,
    pub kind: NodeKind,
    /// Required for `agent` nodes, `None` for every other kind.
    pub profile_id: Option<String>,
    /// Ids of the nodes this one waits for.
    pub depends_on: Vec<String>,
    pub spawn: Spawn,
    pub timeout_seconds: u32,
    pub on_failure: OnFailure,
    pub approval_required: bool,
    /// The operator confirmed that this read-only role may write.
    pub write_override: bool,
    pub config: NodeConfig,
}

impl FlowNode {
    pub fn new(id: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            id: id.into(),
            kind,
            profile_id: None,
            depends_on: Vec::new(),
            spawn: Spawn::default(),
            timeout_seconds: 1800,
            on_failure: OnFailure {
                action: FailureAction::Block,
                max_retries: 0,
            },
            approval_required: false,
            write_override: false,
            config: NodeConfig::default(),
        }
    }
}

/// A back edge that sends the flow to an earlier node. Always bounded.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReworkEdge {
    pub from: String,
    pub to: String,
    pub max_loops: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FlowSettings {
    pub max_concurrency: u32,
    pub budget_usd: f64,
    /// 1 to 10.
    pub max_rework_loops: u32,
    pub mode: FlowMode,
    pub default_on_failure: FailureAction,
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            max_concurrency: 6,
            budget_usd: 25.0,
            max_rework_loops: 3,
            mode: FlowMode::Recommended,
            default_on_failure: FailureAction::Block,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FlowVersion {
    pub version: u32,
    pub created_at: Iso8601,
    pub actor: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkflowDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: u32,
    pub nodes: Vec<FlowNode>,
    pub rework_edges: Vec<ReworkEdge>,
    pub settings: FlowSettings,
    pub updated_at: Iso8601,
    pub versions: Vec<FlowVersion>,
}

/// What the operator edits on a flow: everything but identity and history.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowInput {
    pub name: String,
    pub description: String,
    pub nodes: Vec<FlowNode>,
    pub rework_edges: Vec<ReworkEdge>,
    pub settings: FlowSettings,
}

impl FlowInput {
    pub fn from_definition(flow: &WorkflowDefinition) -> Self {
        Self {
            name: flow.name.clone(),
            description: flow.description.clone(),
            nodes: flow.nodes.clone(),
            rework_edges: flow.rework_edges.clone(),
            settings: flow.settings.clone(),
        }
    }
}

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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolPolicy {
    pub network_mode: NetworkMode,
    pub allowlist: Vec<String>,
    pub denied_paths: Vec<String>,
    pub denied_commands: Vec<String>,
    pub escalation_default: Escalation,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            network_mode: NetworkMode::Disabled,
            allowlist: Vec::new(),
            denied_paths: vec!["/etc/**".into(), "~/.ssh/**".into(), "**/.env".into()],
            denied_commands: vec!["rm -rf /".into(), "sudo *".into()],
            escalation_default: Escalation::HumanApproval,
        }
    }
}
