//! Domain types. They serialize to the JSON stored in `.saio/saio.db`.

use std::collections::BTreeMap;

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
    Budget,
    ToolPolicy,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::Agents,
        Section::Flows,
        Section::Budget,
        Section::ToolPolicy,
    ];

    /// Catalog key suffix: `setup.section.<key>`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Flows => "flows",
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
    /// Ids of the project's custom tools this agent may run, see `ToolPolicy::tools`.
    #[serde(default)]
    pub tools: Vec<String>,
    /// The agent may end a step with a question for the operator and carry on, in the same
    /// client session, once it is answered. Off unless the profile says so.
    #[serde(default)]
    pub can_ask: bool,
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
            tools: Vec::new(),
            can_ask: false,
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
            max_turns: 150,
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
    /// Ids of app-wide skills explicitly assigned to this profile.
    #[serde(default)]
    pub skill_ids: Vec<String>,
    /// Ids of inherited global or role-matched skills opted out for this profile.
    #[serde(default)]
    pub excluded_skill_ids: Vec<String>,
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
    /// Stage instructions a guided thread hands its chat agent (see `run::guide`).
    #[serde(default)]
    pub brief: String,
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
    /// Where the canvas draws each node, by node id. Cosmetic: it is not part of `FlowInput`,
    /// so moving a node never creates a version. Old records have none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout: BTreeMap<String, [f32; 2]>,
}

/// The furthest a card may sit from the origin, in canvas points.
pub const LAYOUT_LIMIT: f32 = 1_000_000.0;

/// A stored canvas position kept within `LAYOUT_LIMIT`, or `None` for one that is not a number.
pub fn clamp_position(at: [f32; 2]) -> Option<[f32; 2]> {
    at.iter()
        .all(|v| v.is_finite())
        .then(|| at.map(|v| v.clamp(-LAYOUT_LIMIT, LAYOUT_LIMIT)))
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

// ---- Runs --------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    AwaitingApproval,
    Interrupted,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    /// A run that still owns the project: only one can exist at a time.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::AwaitingApproval)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Pending,
    Ready,
    Running,
    AwaitingApproval,
    /// The agent asked the operator a question and waits for the answer.
    AwaitingAnswer,
    AwaitingResume,
    Succeeded,
    /// Stopped because the whole run failed.
    Failed,
    Skipped,
    Blocked,
}

impl NodeStatus {
    /// A dependent may start once this node is done or was skipped.
    pub fn satisfies_dependents(self) -> bool {
        matches!(self, Self::Succeeded | Self::Skipped)
    }
}

/// What a reviewer concluded.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approved,
    ChangesRequested,
}

/// The most plan items a `DynamicFanout` node records.
pub const MAX_PLAN_ITEMS: usize = 16;

/// One item of a plan, as a `DynamicFanout` node recorded it: untrusted text, cut to bounds,
/// that a `PerPlanItem` node hands to one instance.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkItem {
    pub title: String,
    pub description: String,
    pub paths: Vec<String>,
}

/// What an `OrchestratorDecision` node decided: one of its options and, when the report asked
/// for one, how many instances.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NodeDecision {
    pub choice: String,
    pub count: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstanceStatus {
    #[default]
    Queued,
    Running,
    AwaitingAnswer,
    AwaitingResume,
    Answered,
    Finished,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AnsweredQuestion {
    pub question: String,
    pub answer: String,
    pub declined: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentUsage {
    pub turns: u32,
    pub tool_calls: u32,
    pub seconds: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentInstance {
    pub status: InstanceStatus,
    pub started: bool,
    pub question: Option<String>,
    pub question_id: u32,
    pub session: Option<String>,
    /// The dispatch that owns the current worktree and native session.
    pub dispatch: u32,
    pub native_recovery: bool,
    pub resume_failure: Option<String>,
    pub checkpoint: Option<String>,
    pub resume_worktree: bool,
    pub asked: u32,
    pub history: Vec<AnsweredQuestion>,
    pub usage: AgentUsage,
    pub budget_usd: Option<f64>,
    pub spent_usd: f64,
    pub session_cost_usd: f64,
    /// Turns and tool calls the operator added on top of the profile's limits.
    pub extra_limit: u32,
    /// The agent was stopped at its limit and its work is kept, so it can be continued.
    pub stopped_at_limit: bool,
}

/// The progress of one flow node inside a run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NodeState {
    pub node_id: String,
    pub status: NodeStatus,
    /// Automatic retries used since the node last started fresh.
    pub attempts: u32,
    /// Bumped each time the node starts or is reset, so a late result from an
    /// earlier start is recognised and dropped.
    pub round: u32,
    /// Instances this start runs, and how many have launched and finished.
    pub instances: u32,
    pub launched: u32,
    pub finished: u32,
    /// The operator approved the next start of this node.
    pub cleared: bool,
    pub approval_id: Option<String>,
    /// Code of the last failure or of the reason the node is blocked.
    pub failure: Option<String>,
    pub verdict: Option<Verdict>,
    /// The validated reports of this start of the node: one per instance that finished,
    /// or the test report. Compact JSON (or text, for a free-form profile), bounded
    /// and redacted. Later steps read them in their prompts.
    #[serde(default)]
    pub reports: Vec<String>,
    /// The plan items a `DynamicFanout` node recorded, in order. Empty for every other kind.
    #[serde(default)]
    pub items: Vec<WorkItem>,
    /// What an `OrchestratorDecision` node decided.
    #[serde(default)]
    pub decision: Option<NodeDecision>,
    /// Why the node was left out without anyone asking, as a code (`not_chosen`).
    #[serde(default)]
    pub skip_reason: Option<String>,
    /// The client session of the last start, kept only while the agent may be resumed.
    #[serde(default)]
    pub session: Option<String>,
    /// What the agent asked, untrusted text, bounded and redacted, while the node waits.
    #[serde(default)]
    pub question: Option<String>,
    /// What the operator answered, held until the resumed start takes it.
    #[serde(default)]
    pub answer: Option<String>,
    /// Questions asked since the node last started fresh.
    #[serde(default)]
    pub asked: u32,
    #[serde(default)]
    pub agent_instances: Vec<AgentInstance>,
    /// The last agent log suffix, independent of the node's round.
    #[serde(default)]
    pub dispatch: u32,
    #[serde(default)]
    pub agent_log_round: u32,
}

impl NodeState {
    pub fn new(node_id: &str) -> Self {
        Self {
            node_id: node_id.to_owned(),
            status: NodeStatus::Pending,
            attempts: 0,
            round: 0,
            instances: 0,
            launched: 0,
            finished: 0,
            cleared: false,
            approval_id: None,
            failure: None,
            verdict: None,
            reports: Vec::new(),
            items: Vec::new(),
            decision: None,
            skip_reason: None,
            session: None,
            question: None,
            answer: None,
            asked: 0,
            agent_instances: Vec::new(),
            dispatch: 0,
            agent_log_round: 0,
        }
    }

    /// Back to the start. The round grows so results of the old start are ignored.
    pub fn reset(&mut self) {
        *self = Self {
            round: self.round + 1,
            dispatch: self.dispatch,
            ..Self::new(&self.node_id)
        };
    }

    /// Retry the node's work while keeping decisions the operator already made.
    pub fn reset_for_retry(&mut self) {
        let mut instances = std::mem::take(&mut self.agent_instances);
        for instance in &mut instances {
            *instance = AgentInstance {
                history: std::mem::take(&mut instance.history),
                ..AgentInstance::default()
            };
        }
        self.reset();
        self.agent_instances = instances;
    }

    pub fn restore_legacy_question(&mut self, redact: impl FnOnce(&str) -> String) {
        let awaiting = self.status == NodeStatus::AwaitingAnswer && self.question.is_some();
        let answered = self.status == NodeStatus::Ready && self.answer.is_some();
        if !self.agent_instances.is_empty() || !(awaiting || answered) {
            return;
        }
        let history = self.answer.take().map(|answer| AnsweredQuestion {
            answer: redact(&answer),
            ..AnsweredQuestion::default()
        });
        self.agent_instances.push(AgentInstance {
            status: if history.is_some() {
                InstanceStatus::Answered
            } else {
                InstanceStatus::AwaitingAnswer
            },
            question: self.question.take(),
            question_id: self.round,
            started: true,
            session: self.session.take(),
            asked: std::mem::take(&mut self.asked),
            history: history.into_iter().collect(),
            ..AgentInstance::default()
        });
        self.instances = 1;
        self.dispatch = self.dispatch.max(self.round);
        self.agent_log_round = self.round;
        self.launched = 1;
        self.status = self.agent_status();
    }

    pub fn agent_status(&self) -> NodeStatus {
        if self
            .agent_instances
            .iter()
            .any(|instance| instance.status == InstanceStatus::AwaitingAnswer)
        {
            NodeStatus::AwaitingAnswer
        } else if self
            .agent_instances
            .iter()
            .any(|instance| instance.status == InstanceStatus::AwaitingResume)
        {
            NodeStatus::AwaitingResume
        } else {
            NodeStatus::Running
        }
    }

    pub fn can_restart_interrupted(&self) -> bool {
        self.status == NodeStatus::AwaitingResume
            && self.agent_instances.iter().all(|agent| match agent.status {
                InstanceStatus::AwaitingResume => agent.session.is_none(),
                InstanceStatus::Finished | InstanceStatus::Queued => true,
                _ => false,
            })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RunTotals {
    pub cost_usd: f64,
    pub tokens: u64,
    pub agent_runs: u32,
    /// Seconds with at least one agent or test running. Waiting on the operator is free.
    pub runtime_seconds: u64,
}

/// The most rework notes a run keeps, and the most bytes of findings in each.
pub const MAX_REWORK_NOTES: usize = 8;
pub const MAX_NOTE_BYTES: usize = 4096;

/// What a reviewer asked for when the run went back along a rework edge.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReworkNote {
    /// The reviewing node.
    pub from: String,
    /// The node the run went back to. It and everything after it read the note.
    pub to: String,
    /// Which loop of the edge this was, from 1.
    pub loop_number: u32,
    /// The findings, one per line, as `path: message`.
    pub findings: String,
}

/// One execution of a workflow on a task. It carries a snapshot of everything
/// it reads, so editing the project later never changes a run or its history.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    pub task: Task,
    pub flow: WorkflowDefinition,
    pub profiles: Vec<AgentProfile>,
    /// Immutable snapshot of active global skills resolved when this run started.
    #[serde(default)]
    pub skills: Vec<SkillSnapshot>,
    pub budget: Budget,
    pub tool_policy: ToolPolicy,
    pub status: RunStatus,
    /// `HEAD` of the project when the run started. Agents work from this commit.
    #[serde(default)]
    pub base_commit: String,
    /// The run branch, `saio/<task>-<run>`, which integration creates.
    #[serde(default)]
    pub branch: String,
    pub nodes: Vec<NodeState>,
    /// Loops used by each entry of `flow.rework_edges`, in the same order.
    pub rework_loops: Vec<u32>,
    /// What the reviewers asked for at each rework, newest last, for the prompts of the
    /// nodes that run again. Node resets do not clear it. At most `MAX_REWORK_NOTES`.
    #[serde(default)]
    pub rework_notes: Vec<ReworkNote>,
    pub totals: RunTotals,
    /// The budget threshold was already reached and handled.
    pub budget_noticed: bool,
    /// New nodes wait for this approval, raised by the budget threshold.
    pub budget_approval: Option<String>,
    /// Why the run failed, as a code.
    pub cause: Option<String>,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    pub finished_at: Option<Iso8601>,
}

impl Run {
    pub fn node(&self, id: &str) -> Option<&NodeState> {
        self.nodes.iter().find(|n| n.node_id == id)
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.node_id == id)
    }

    pub fn flow_node(&self, id: &str) -> Option<&FlowNode> {
        self.flow.nodes.iter().find(|n| n.id == id)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Operator,
    Agent,
    System,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    RunCreated,
    RunStarted,
    RunResumed,
    RunInterrupted,
    AgentPaused,
    AgentResumed,
    RunSucceeded,
    RunFailed,
    RunCancelled,
    NodeStarted,
    NodeSucceeded,
    NodeFailed,
    NodeRetried,
    NodeBlocked,
    NodeSkipped,
    Rework,
    ApprovalRequested,
    ApprovalApproved,
    ApprovalRejected,
    ApprovalExpired,
    ApprovalWithdrawn,
    BudgetWarning,
    BudgetExceeded,
    /// Something the operator should know that does not stop the run. The detail is a code.
    Warning,
    /// The project's `HEAD` moved off the base commit. The detail is where it was noticed.
    Drift,
    /// An external effect was already done on the remote and was skipped.
    Reconciled,
    BranchPushed,
    PullRequestOpened,
    /// An agent asked the operator a question. The question itself is on the node.
    QuestionAsked,
    QuestionAnswered,
    QuestionDeclined,
    /// The operator let the agents stopped at their limit continue. The detail is by how much.
    LimitExtended,
}

/// One entry of a run's audit trail. Append-only.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RunEvent {
    pub id: String,
    pub run_id: String,
    pub at: Iso8601,
    pub actor: Actor,
    pub kind: EventKind,
    pub node_id: Option<String>,
    /// A code or a number for the kind, never prose.
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalAction {
    /// Start a node that needs the operator's go-ahead.
    StartNode,
    /// A `HumanApproval` node: the approval is the node's result.
    Gate,
    /// Keep going after the budget threshold.
    Budget,
    /// Push the run branch. Asked in every approval mode.
    Push,
    /// Open the pull request. Asked in every approval mode, apart from the push.
    OpenPullRequest,
}

impl ApprovalAction {
    /// The code the event trail records for it.
    pub fn key(self) -> &'static str {
        match self {
            Self::StartNode => "start_node",
            Self::Gate => "gate",
            Self::Budget => "budget",
            Self::Push => "push",
            Self::OpenPullRequest => "open_pull_request",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Expired,
    /// The run ended or was interrupted before the operator decided.
    Withdrawn,
}

/// A decision for one action. It covers that action once.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Approval {
    pub id: String,
    pub run_id: String,
    pub node_id: Option<String>,
    pub action: ApprovalAction,
    /// The branch a push or a pull request is for: the action's scope.
    #[serde(default)]
    pub branch: Option<String>,
    pub status: ApprovalStatus,
    pub requested_at: Iso8601,
    pub expires_at: Option<Iso8601>,
    pub decided_at: Option<Iso8601>,
    pub decided_by: Option<String>,
}

// ---- Threads (interactive multi-turn conversations) ------------------------

/// How side effects are authorized during an interactive thread turn.
/// Never grants permissions beyond the profile and project `ToolPolicy`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    ReadOnly,
    #[default]
    Ask,
    Auto,
}

impl PermissionMode {
    pub const ALL: [Self; 3] = [Self::ReadOnly, Self::Ask, Self::Auto];

    pub const fn key(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Ask => "ask",
            Self::Auto => "auto",
        }
    }

    /// Profiles without write permission default to `ReadOnly`, others to `Ask` (ADR-0015).
    pub fn default_for(profile: &AgentProfile) -> Self {
        if profile.permissions.can_write() {
            Self::Ask
        } else {
            Self::ReadOnly
        }
    }
}

/// Where an interactive thread runs: an isolated Git worktree (default) or directly in the
/// project checkout (`Local`, requires explicit choice and allows one active Local turn per project).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLocation {
    #[default]
    Worktree,
    Local,
}

impl ExecutionLocation {
    pub const ALL: [Self; 2] = [Self::Worktree, Self::Local];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Local => "local",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    #[default]
    Idle,
    Running,
    AwaitingApproval,
    Interrupted,
    BudgetExceeded,
    Archived,
}

impl ThreadStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Interrupted => "interrupted",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Archived => "archived",
        }
    }

    /// True while a turn is running or waiting on an inline operator approval.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::AwaitingApproval)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BudgetDimension {
    Cost,
    Turns,
    Tokens,
    Runtime,
}

impl BudgetDimension {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Cost => "cost",
            Self::Turns => "turns",
            Self::Tokens => "tokens",
            Self::Runtime => "runtime",
        }
    }
}

/// Usage recorded for a single turn or accumulated across a thread.
/// `cost_usd` stays `None` when the client did not report cost, keeping unavailable cost
/// distinct from measured usage (ADR-0015).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThreadUsage {
    pub turns: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: Option<f64>,
    pub runtime_seconds: u64,
}

impl ThreadUsage {
    pub fn add(&mut self, delta: &ThreadUsage) {
        self.turns = self.turns.saturating_add(delta.turns);
        self.input_tokens = self.input_tokens.saturating_add(delta.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(delta.output_tokens);
        let delta_total = if delta.total_tokens > 0 {
            delta.total_tokens
        } else {
            delta.input_tokens.saturating_add(delta.output_tokens)
        };
        self.total_tokens = self.total_tokens.saturating_add(delta_total);
        if let Some(cost) = delta.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
        }
        self.runtime_seconds = self.runtime_seconds.saturating_add(delta.runtime_seconds);
    }
}

/// Per-thread budget allowance seeded from the project's `Budget` and extendable per dimension.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThreadBudget {
    pub max_cost_usd: f64,
    pub max_turns: u32,
    pub max_total_tokens: u64,
    pub max_runtime_minutes: u32,
    pub warning_threshold_percent: u32,
    pub on_threshold: BudgetAction,
    pub warning_noticed: bool,
    pub exhausted: Option<BudgetDimension>,
}

impl Default for ThreadBudget {
    fn default() -> Self {
        Self::from_project_budget(&Budget::default())
    }
}

impl ThreadBudget {
    pub fn from_project_budget(budget: &Budget) -> Self {
        Self {
            max_cost_usd: budget.max_cost_per_task,
            max_turns: budget.max_agent_runs,
            max_total_tokens: budget.max_total_tokens,
            max_runtime_minutes: budget.max_runtime_minutes,
            warning_threshold_percent: budget.warning_threshold_percent,
            on_threshold: budget.on_threshold,
            warning_noticed: false,
            exhausted: None,
        }
    }

    /// Returns the first dimension whose hard limit has been reached or exceeded.
    pub fn hard_exceeded(&self, usage: &ThreadUsage) -> Option<BudgetDimension> {
        if usage.turns >= self.max_turns {
            Some(BudgetDimension::Turns)
        } else if usage.cost_usd.is_some_and(|c| c >= self.max_cost_usd) {
            Some(BudgetDimension::Cost)
        } else if usage.total_tokens >= self.max_total_tokens {
            Some(BudgetDimension::Tokens)
        } else if usage.runtime_seconds >= u64::from(self.max_runtime_minutes).saturating_mul(60) {
            Some(BudgetDimension::Runtime)
        } else {
            None
        }
    }

    /// Returns the first dimension that has reached the warning threshold percentage.
    pub fn warning_dimension(&self, usage: &ThreadUsage) -> Option<BudgetDimension> {
        let pct = f64::from(self.warning_threshold_percent.clamp(1, 100)) / 100.0;
        if self.max_turns > 0 && f64::from(usage.turns) >= f64::from(self.max_turns) * pct {
            Some(BudgetDimension::Turns)
        } else if self.max_cost_usd > 0.0
            && usage.cost_usd.is_some_and(|c| c >= self.max_cost_usd * pct)
        {
            Some(BudgetDimension::Cost)
        } else if self.max_total_tokens > 0
            && (usage.total_tokens as f64) >= (self.max_total_tokens as f64) * pct
        {
            Some(BudgetDimension::Tokens)
        } else {
            let max_secs = u64::from(self.max_runtime_minutes).saturating_mul(60);
            if max_secs > 0 && (usage.runtime_seconds as f64) >= (max_secs as f64) * pct {
                Some(BudgetDimension::Runtime)
            } else {
                None
            }
        }
    }

    /// Increases the allowance for `dimension` while preserving all already-recorded usage.
    /// For `Cost`, `delta` is interpreted in whole US dollars (minimum 1).
    pub fn extend(&mut self, dimension: BudgetDimension, delta: u64, usage: &ThreadUsage) {
        let delta = delta.max(1);
        match dimension {
            BudgetDimension::Cost => {
                self.max_cost_usd += delta as f64;
            }
            BudgetDimension::Turns => {
                self.max_turns = self
                    .max_turns
                    .saturating_add(u32::try_from(delta).unwrap_or(u32::MAX));
            }
            BudgetDimension::Tokens => {
                self.max_total_tokens = self.max_total_tokens.saturating_add(delta);
            }
            BudgetDimension::Runtime => {
                self.max_runtime_minutes = self
                    .max_runtime_minutes
                    .saturating_add(u32::try_from(delta).unwrap_or(u32::MAX));
            }
        }
        self.exhausted = self.hard_exceeded(usage);
        self.warning_noticed = false;
    }
}

/// Native routing reference kept strictly separate from display text (ADR-0015).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadSessionRef {
    pub provider: String,
    pub session_id: String,
    #[serde(default)]
    pub client_version: Option<String>,
    /// True only for combinations explicitly verified under ADR-0013.
    #[serde(default)]
    pub resumable: bool,
}

/// Maximum follow-up messages queued on a single thread.
pub const MAX_QUEUED_MESSAGES: usize = 10;

/// Maximum project files attached to a single interactive message or queued follow-up.
pub const MAX_ATTACHED_FILES: usize = 8;

/// Metadata persisted on an `OperatorMessage` for an attached workspace file.
/// Raw file contents are never stored in SQLite.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileAttachment {
    pub path: String,
    #[serde(default)]
    pub truncated: bool,
}

/// A follow-up operator message waiting to run on a thread in FIFO order.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    pub created_at: Iso8601,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuideStatus {
    Running,
    Waiting,
    Paused,
    Done,
    Cancelled,
}

/// One stage of a guided thread, snapshotted from a flow node.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GuideStage {
    pub node_id: String,
    pub title: String,
    /// A human approval: the thread waits for the operator instead of the agent.
    pub gate: bool,
    pub prompt: String,
}

/// A thread's progress through a workflow's stages. It snapshots the stages like a run
/// snapshots its flow, so editing the flow later does not change a thread in progress.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ThreadGuide {
    pub flow_id: String,
    pub flow_name: String,
    pub stages: Vec<GuideStage>,
    /// Index into `stages` of the stage in progress (or next to run).
    pub current: usize,
    pub status: GuideStatus,
    /// The turn that runs `current`, once dispatched.
    #[serde(default)]
    pub stage_turn: Option<u32>,
    /// The transcript item showing `current`, once added.
    #[serde(default)]
    pub item_id: Option<String>,
}

/// One multi-turn interactive conversation inside a project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Thread {
    pub id: String,
    pub title: String,
    /// True until the operator manually renames the thread or the first message sets it.
    #[serde(default)]
    pub title_is_default: bool,
    pub profile_id: String,
    pub profile_name: String,
    pub provider_id: String,
    /// The profile's baseline model at creation time (shown when `model_override` is `None`).
    #[serde(default)]
    pub profile_model: String,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub location: ExecutionLocation,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    /// Per-conversation overrides on top of the profile's resolved global skills.
    #[serde(default)]
    pub skill_overrides: ThreadSkillOverrides,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub status: ThreadStatus,
    #[serde(default)]
    pub active_turn: u32,
    #[serde(default)]
    pub session: Option<ThreadSessionRef>,
    #[serde(default)]
    pub usage: ThreadUsage,
    #[serde(default)]
    pub budget: ThreadBudget,
    #[serde(default)]
    pub worktree_branch: Option<String>,
    #[serde(default)]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    /// How Git registered the worktree (its `.git` file), so a later turn can verify and reuse it.
    #[serde(default)]
    pub worktree_checkpoint: Option<String>,
    #[serde(default)]
    pub queued_messages: Vec<QueuedMessage>,
    /// Set when the thread follows a workflow's stages (guided mode).
    #[serde(default)]
    pub guide: Option<ThreadGuide>,
    #[serde(default)]
    pub archived: bool,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    #[serde(default)]
    pub last_turn_at: Option<Iso8601>,
}

impl Thread {
    pub fn effective_model(&self) -> &str {
        self.model_override
            .as_deref()
            .filter(|m| !m.is_empty())
            .unwrap_or(self.profile_model.as_str())
    }
}

/// Input accepted by `Store::create_thread`.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadCreate {
    pub profile_id: String,
    pub title: Option<String>,
    pub model_override: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub location: ExecutionLocation,
    pub task_id: Option<String>,
    pub skill_overrides: ThreadSkillOverrides,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolItemState {
    Running,
    Done,
    Failed,
}

impl ToolItemState {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Created,
    Modified,
    Deleted,
}

impl FileChangeKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
        }
    }
}

/// The exact side effect an interactive agent is requesting.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThreadApprovalAction {
    WriteFile { path: String },
    DeleteFile { path: String },
    ExecCommand { command: String },
    NetworkAccess { host: String },
    ToolCall { tool: String, summary: String },
}

impl ThreadApprovalAction {
    pub const fn key(&self) -> &'static str {
        match self {
            Self::WriteFile { .. } => "write_file",
            Self::DeleteFile { .. } => "delete_file",
            Self::ExecCommand { .. } => "exec_command",
            Self::NetworkAccess { .. } => "network_access",
            Self::ToolCall { .. } => "tool_call",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThreadApprovalStatus {
    Pending,
    Approved,
    Denied,
    PolicyDenied,
    Withdrawn,
}

impl ThreadApprovalStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::PolicyDenied => "policy_denied",
            Self::Withdrawn => "withdrawn",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GitJobAction {
    Push,
    PullRequest,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GitJobStatus {
    Pending,
    Approved,
    Denied,
    Done,
    Failed,
    Withdrawn,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadItemKind {
    GitJob {
        request_id: String,
        action: GitJobAction,
        branch: String,
        head: String,
        status: GitJobStatus,
        #[serde(default)]
        decided_at: Option<Iso8601>,
        #[serde(default)]
        detail: Option<String>,
    },
    OperatorMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
    },
    AgentMessage {
        text: String,
        #[serde(default)]
        streaming: bool,
    },
    Reasoning {
        summary: String,
        #[serde(default)]
        streaming: bool,
    },
    ToolCall {
        call_id: String,
        name: String,
        summary: String,
        input: String,
        #[serde(default)]
        output: Option<String>,
        state: ToolItemState,
    },
    FileChange {
        path: String,
        kind: FileChangeKind,
        #[serde(default)]
        diff: Option<String>,
    },
    Approval {
        request_id: String,
        turn: u32,
        action: ThreadApprovalAction,
        description: String,
        status: ThreadApprovalStatus,
        #[serde(default)]
        decided_at: Option<Iso8601>,
        #[serde(default)]
        reason: Option<String>,
    },
    Error {
        code: String,
        #[serde(default)]
        detail: Option<String>,
    },
    TurnSummary {
        usage: ThreadUsage,
        #[serde(default)]
        interrupted: bool,
    },
    /// Embedded workflow run card (populated when workflow-from-thread integration lands).
    RunCard { run_id: String },
    /// A guided thread's stage marker (a gate when `gate` is set).
    GuideStage {
        index: usize,
        total: usize,
        title: String,
        gate: bool,
        status: GuideStatus,
        /// Optional gate review note snapshotted when the card was created.
        #[serde(default)]
        brief: String,
    },
}

/// One ordered entry in a thread's persisted transcript.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ThreadItem {
    pub id: String,
    pub thread_id: String,
    pub turn: u32,
    pub seq: u64,
    pub created_at: Iso8601,
    pub kind: ThreadItemKind,
}

// ---- Global agent skills ---------------------------------------------------

fn default_true() -> bool {
    true
}

fn default_one() -> u32 {
    1
}

/// How an app-wide skill activates across agent profiles.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SkillActivation {
    /// Active for every agent across all projects unless explicitly excluded.
    Global,
    /// Active for agents whose `role` matches one of `roles` (case-insensitive).
    ByRole {
        #[serde(default)]
        roles: Vec<String>,
    },
    /// Active only when explicitly assigned to an agent profile or toggled in a conversation.
    #[default]
    Assigned,
}

impl SkillActivation {
    pub const fn key(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::ByRole { .. } => "by_role",
            Self::Assigned => "assigned",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkillChange {
    Created,
    Edited,
    Enabled,
    Disabled,
    Imported,
}

impl SkillChange {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Edited => "edited",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Imported => "imported",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SkillVersion {
    pub version: u32,
    pub created_at: Iso8601,
    pub actor: String,
    pub change: SkillChange,
}

/// An app-wide reusable agent skill stored in `<config_dir>/saio.db`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Skill {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Markdown instructions injected into the agent prompt.
    pub content: String,
    #[serde(default)]
    pub activation: SkillActivation,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_one")]
    pub version: u32,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    #[serde(default)]
    pub versions: Vec<SkillVersion>,
}

/// Editable fields of a global skill.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillInput {
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub content: String,
    pub activation: SkillActivation,
    pub priority: i32,
}

impl SkillInput {
    pub fn from_skill(skill: &Skill) -> Self {
        Self {
            name: skill.name.clone(),
            description: skill.description.clone(),
            category: skill.category.clone(),
            tags: skill.tags.clone(),
            content: skill.content.clone(),
            activation: skill.activation.clone(),
            priority: skill.priority,
        }
    }
}

/// Soft token budget configuration for global skill visualization (stored in `<config_dir>/saio.db`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SkillBudgetConfig {
    /// Target soft budget for active skill tokens per agent (default: 4,000).
    pub target_tokens_per_agent: u32,
    /// Reference context window used for `% of context` gauges (default: 128,000).
    pub reference_context_tokens: u32,
    /// Warning threshold percentage of `target_tokens_per_agent` (default: 80%).
    pub warning_threshold_percent: u32,
}

impl Default for SkillBudgetConfig {
    fn default() -> Self {
        Self {
            target_tokens_per_agent: 4_000,
            reference_context_tokens: 128_000,
            warning_threshold_percent: 80,
        }
    }
}

/// Per-conversation overrides applied on top of an agent profile's resolved skills.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ThreadSkillOverrides {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl ThreadSkillOverrides {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    pub fn clear(&mut self) {
        self.include.clear();
        self.exclude.clear();
    }

    /// Toggles `skill_id` relative to whether the profile already inherits/assigns it.
    pub fn set_active(&mut self, skill_id: &str, inherited_active: bool, want_active: bool) {
        self.include.retain(|id| id != skill_id);
        self.exclude.retain(|id| id != skill_id);
        if want_active && !inherited_active {
            self.include.push(skill_id.to_owned());
        } else if !want_active && inherited_active {
            self.exclude.push(skill_id.to_owned());
        }
    }
}

/// Immutable snapshot of a skill stored on a workflow `Run` for auditability and determinism.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SkillSnapshot {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub content: String,
    #[serde(default)]
    pub activation: SkillActivation,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_one")]
    pub version: u32,
    #[serde(default)]
    pub estimated_tokens: u32,
}

impl SkillSnapshot {
    pub fn from_skill(skill: &Skill, estimated_tokens: u32) -> Self {
        Self {
            id: skill.id.clone(),
            name: skill.name.clone(),
            description: skill.description.clone(),
            content: skill.content.clone(),
            activation: skill.activation.clone(),
            priority: skill.priority,
            version: skill.version,
            estimated_tokens,
        }
    }
}
