use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::*;

// ---- Workflow definitions --------------------------------------------------

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Agent,
    HumanApproval,
    TestPipeline,
    OrchestratorDecision,
    Condition,
    Loop,
    File,
    Transform,
    Command,
    HttpRequest,
    GitHub,
    DiscordWebhook,
    Integration,
    SourceControl,
    DynamicFanout,
    Join,
}

impl NodeKind {
    pub const ALL: [NodeKind; 16] = [
        Self::Agent,
        Self::HumanApproval,
        Self::TestPipeline,
        Self::OrchestratorDecision,
        Self::Condition,
        Self::Loop,
        Self::File,
        Self::Transform,
        Self::Command,
        Self::HttpRequest,
        Self::GitHub,
        Self::DiscordWebhook,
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
            Self::Condition => "condition",
            Self::Loop => "loop",
            Self::File => "file",
            Self::Transform => "transform",
            Self::Command => "command",
            Self::HttpRequest => "http_request",
            Self::GitHub => "github",
            Self::DiscordWebhook => "discord_webhook",
            Self::Integration => "integration",
            Self::SourceControl => "source_control",
            Self::DynamicFanout => "dynamic_fanout",
            Self::Join => "join",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionMode {
    /// Evaluates a structured outcome from an upstream step without calling a model.
    #[default]
    Rule,
    /// Uses an AI agent (either this node's own profile or the nearest upstream DecisionReport.v1 agent) to pick a branch.
    AgentDecision,
}

impl ConditionMode {
    pub const ALL: [Self; 2] = [Self::Rule, Self::AgentDecision];

    pub fn key(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::AgentDecision => "agent_decision",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionRule {
    /// Upstream Reviewer verdict: "approved" vs "changes_requested".
    #[default]
    ReviewApproved,
    /// Upstream TestPipeline (or CI) outcome: "passed" vs "failed".
    ChecksPassed,
    /// Nearest upstream DecisionReport.v1 choice matches branch `when`.
    DecisionChoice,
    /// Evaluates `ConditionConfig::expression` against typed upstream outputs (`true`/`false`).
    Expression,
}

impl ConditionRule {
    pub const ALL: [Self; 4] = [
        Self::ReviewApproved,
        Self::ChecksPassed,
        Self::DecisionChoice,
        Self::Expression,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::ReviewApproved => "review_approved",
            Self::ChecksPassed => "checks_passed",
            Self::DecisionChoice => "decision_choice",
            Self::Expression => "expression",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConditionBranch {
    /// Human-readable label shown on the canvas edge pill (e.g., "Approved", "Needs fixes", "Frontend", "Backend").
    pub label: String,
    /// Match key ("approved", "changes_requested", "passed", "failed", or custom option slug).
    pub when: String,
    /// Target step id to activate, or empty string `""` meaning finish/end this path.
    /// May be a forward dependent OR an ancestor step (for a bounded rework loop!).
    pub target: String,
    /// Bounded loop limit when `target` is an ancestor of the Condition node.
    #[serde(default)]
    pub max_loops: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ConditionConfig {
    pub mode: ConditionMode,
    pub rule: ConditionRule,
    /// Natural-language routing criteria (used when `mode == AgentDecision` with this node's own `profile_id`).
    pub criteria: String,
    /// Boolean expression evaluated when `mode == Rule` and `rule == ConditionRule::Expression`.
    #[serde(default)]
    pub expression: String,
    pub branches: Vec<ConditionBranch>,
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

fn default_ci_poll_seconds() -> u32 {
    30
}

fn default_ci_timeout_minutes() -> u32 {
    30
}

/// Which stage of remote publishing a `SourceControl` step performs.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceControlAction {
    /// Push, open PR, and (when `merge_pr`) optionally wait for CI, merge, and sync base.
    #[default]
    Full,
    /// Push the run branch and open a PR if none exists yet (updates the PR on rework rounds).
    PublishPr,
    /// Wait for CI checks, merge the PR, and optionally fast-forward the local base branch.
    WaitCiAndMerge,
}

impl SourceControlAction {
    pub const ALL: [Self; 3] = [Self::Full, Self::PublishPr, Self::WaitCiAndMerge];

    pub fn key(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::PublishPr => "publish_pr",
            Self::WaitCiAndMerge => "wait_ci_and_merge",
        }
    }
}

/// How a step handles files it creates or modifies relative to the project folder.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileOutputPolicy {
    /// Keep produced files only inside the run's isolated artifact storage.
    #[default]
    RunOnly,
    /// Write produced files automatically into the project folder when unchanged on disk.
    AutoWrite,
    /// Hold produced files for operator diff review before writing to the project folder.
    AwaitDiffReview,
}

impl FileOutputPolicy {
    pub const ALL: [Self; 3] = [Self::RunOnly, Self::AutoWrite, Self::AwaitDiffReview];

    pub fn key(self) -> &'static str {
        match self {
            Self::RunOnly => "run_only",
            Self::AutoWrite => "auto_write",
            Self::AwaitDiffReview => "await_diff_review",
        }
    }
}

/// Kind-specific fields: approval expiry, test commands, decision options.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NodeConfig {
    pub expiry_hours: Option<u32>,
    pub commands: Vec<String>,
    pub options: Vec<String>,
    /// A source control step pushes, opens and merges without asking the operator.
    #[serde(default)]
    pub skip_approval: bool,
    /// A source control step merges its pull request into the repository's default branch.
    #[serde(default)]
    pub merge_pr: bool,
    /// A source control step pushes with `--force-with-lease` against the remote tip it saw.
    #[serde(default)]
    pub force_push: bool,
    /// How a source control step merges its pull request.
    #[serde(default)]
    pub merge_method: MergeMethod,
    /// Which source control stage this step performs (`full`, `publish_pr`, `wait_ci_and_merge`).
    #[serde(default)]
    pub sc_action: SourceControlAction,
    /// Wait for GitHub pull request CI checks to pass before merging.
    #[serde(default)]
    pub wait_for_ci: bool,
    /// Seconds between `gh pr checks` polls while waiting for CI.
    #[serde(default = "default_ci_poll_seconds")]
    pub ci_poll_seconds: u32,
    /// Maximum minutes to wait for CI checks before timing out.
    #[serde(default = "default_ci_timeout_minutes")]
    pub ci_timeout_minutes: u32,
    /// Fast-forward the local base branch from the remote after merging the pull request.
    #[serde(default)]
    pub update_base_branch: bool,
    /// Condition routing configuration for `NodeKind::Condition`.
    #[serde(default)]
    pub condition: ConditionConfig,
    /// File output policy for nodes that produce or edit files.
    #[serde(default)]
    pub file_output: FileOutputPolicy,
    /// Extra instruction template appended to agent prompts (supports `{{step.field}}`).
    #[serde(default)]
    pub prompt_template: String,
    #[serde(default)]
    pub loop_cfg: LoopConfig,
    #[serde(default)]
    pub file: FileNodeConfig,
    #[serde(default)]
    pub transform: TransformNodeConfig,
    #[serde(default)]
    pub command: CommandNodeConfig,
    #[serde(default)]
    pub http: HttpNodeConfig,
    #[serde(default)]
    pub github: GitHubNodeConfig,
    #[serde(default)]
    pub discord: DiscordNodeConfig,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            expiry_hours: None,
            commands: Vec::new(),
            options: Vec::new(),
            skip_approval: false,
            merge_pr: false,
            force_push: false,
            merge_method: MergeMethod::default(),
            sc_action: SourceControlAction::default(),
            wait_for_ci: false,
            ci_poll_seconds: default_ci_poll_seconds(),
            ci_timeout_minutes: default_ci_timeout_minutes(),
            update_base_branch: false,
            condition: ConditionConfig::default(),
            file_output: FileOutputPolicy::default(),
            prompt_template: String::new(),
            loop_cfg: LoopConfig::default(),
            file: FileNodeConfig::default(),
            transform: TransformNodeConfig::default(),
            command: CommandNodeConfig::default(),
            http: HttpNodeConfig::default(),
            github: GitHubNodeConfig::default(),
            discord: DiscordNodeConfig::default(),
        }
    }
}

/// How `gh` merges a pull request.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [MergeMethod; 3] = [Self::Merge, Self::Squash, Self::Rebase];

    pub fn key(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FlowNode {
    pub id: String,
    pub kind: NodeKind,
    /// Required for `agent` nodes, optional for `condition` nodes in `agent_decision` mode,
    /// and `None` for every other kind.
    pub profile_id: Option<String>,
    /// Ids of the nodes this one waits for.
    pub depends_on: Vec<String>,
    pub spawn: Spawn,
    pub timeout_seconds: Option<u32>,
    pub on_failure: OnFailure,
    pub approval_required: bool,
    /// Ignored: kept so older documents still load. Whether a step's changes are kept
    /// depends only on its profile's file permissions.
    pub write_override: bool,
    pub config: NodeConfig,
}

impl FlowNode {
    pub const DEFAULT_TIMEOUT_SECONDS: u32 = 1800;

    pub fn new(id: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            id: id.into(),
            kind,
            profile_id: None,
            depends_on: Vec::new(),
            spawn: Spawn::default(),
            timeout_seconds: Some(Self::DEFAULT_TIMEOUT_SECONDS),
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

/// Immutable full snapshot of one global workflow version, stored in the app database under
/// `kind = "flow_version"` so projects can pin and execute older versions independently.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkflowVersionSnapshot {
    pub flow_id: String,
    pub version: u32,
    pub created_at: Iso8601,
    pub actor: String,
    pub name: String,
    pub description: String,
    pub nodes: Vec<FlowNode>,
    pub rework_edges: Vec<ReworkEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_edges: Vec<DataEdge>,
    pub settings: FlowSettings,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout: BTreeMap<String, [f32; 2]>,
}

impl WorkflowVersionSnapshot {
    pub fn from_definition(def: &WorkflowDefinition) -> Self {
        let meta = def.versions.iter().find(|v| v.version == def.version);
        Self {
            flow_id: def.id.clone(),
            version: def.version,
            created_at: meta
                .map(|m| m.created_at.clone())
                .unwrap_or_else(|| def.updated_at.clone()),
            actor: meta.map(|m| m.actor.clone()).unwrap_or_default(),
            name: def.name.clone(),
            description: def.description.clone(),
            nodes: def.nodes.clone(),
            rework_edges: def.rework_edges.clone(),
            data_edges: def.data_edges.clone(),
            settings: def.settings.clone(),
            layout: def.layout.clone(),
        }
    }

    pub fn to_definition(&self, versions: Vec<FlowVersion>) -> WorkflowDefinition {
        WorkflowDefinition {
            id: self.flow_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            version: self.version,
            nodes: self.nodes.clone(),
            rework_edges: self.rework_edges.clone(),
            data_edges: self.data_edges.clone(),
            settings: self.settings.clone(),
            updated_at: self.created_at.clone(),
            versions,
            layout: self.layout.clone(),
        }
    }
}

/// Version metadata paired with whether its full snapshot content is available to activate.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowVersionStatus {
    pub version: FlowVersion,
    pub has_content: bool,
}

fn default_true() -> bool {
    true
}

fn de_opt_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    let v = Option::<u32>::deserialize(deserializer)?;
    Ok(v.filter(|n| *n >= 1))
}

/// Per-project activation and runtime limits for a global workflow definition.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProjectWorkflowBinding {
    pub flow_id: String,
    /// Global version pinned for this project (`None` follows the latest global version).
    /// Saving a newer global version never changes a pinned version.
    #[serde(deserialize_with = "de_opt_version")]
    pub active_version: Option<u32>,
    /// Optional per-workflow concurrent run limit in this project (`1..=16`).
    pub max_concurrency: Option<u32>,
    /// Mapping from logical aliases inside the workflow to local project destination ids.
    /// Never copied by project `copy-from`.
    pub destination_bindings: BTreeMap<String, String>,
    /// Editor breakpoints persisted per project for this workflow (seeded into new runs).
    pub breakpoints: Vec<String>,
    /// Whether new runs of this workflow simulate external actions by default while debugging.
    #[serde(default = "default_true")]
    pub debug_simulate_external: bool,
    pub updated_at: Iso8601,
}

impl Default for ProjectWorkflowBinding {
    fn default() -> Self {
        Self {
            flow_id: String::new(),
            active_version: None,
            max_concurrency: None,
            destination_bindings: BTreeMap::new(),
            breakpoints: Vec::new(),
            debug_simulate_external: true,
            updated_at: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkflowDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: u32,
    pub nodes: Vec<FlowNode>,
    pub rework_edges: Vec<ReworkEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_edges: Vec<DataEdge>,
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
