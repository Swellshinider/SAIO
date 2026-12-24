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
    /// Feeds the workflow with the task the project's picker automation chose.
    TaskPicker,
    /// Kept for saved workflows and stored runs; the editor does not offer it.
    Join,
}

impl NodeKind {
    pub const ALL: [NodeKind; 17] = [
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
        Self::TaskPicker,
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
            Self::TaskPicker => "task_picker",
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

/// Bounds of the seconds between two automated starts: a schedule trigger and a task picker step.
pub const INTERVAL_SECONDS: std::ops::RangeInclusive<u32> = 10..=86_400;

fn default_picker_interval() -> u32 {
    60
}

fn default_ci_poll_seconds() -> u32 {
    30
}

/// What a document without the key waits, unlike `NodeConfig::default()`.
fn default_ci_timeout_minutes() -> Option<u32> {
    Some(30)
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
    /// Commit the work onto the run branch. The remote is never contacted.
    Commit,
    /// Commit and push the run branch.
    Push,
    /// Wait for the CI checks of a pull request an earlier step opened.
    WaitCi,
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
    /// Maximum minutes to wait for CI checks before timing out. None: no limit.
    #[serde(default = "default_ci_timeout_minutes")]
    pub ci_timeout_minutes: Option<u32>,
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
    /// What a joining step does when branches conflict.
    #[serde(default)]
    pub on_conflict: ConflictPolicy,
    /// The agent that resolves them. None: the one whose branch conflicted.
    #[serde(default)]
    pub conflict_profile_id: Option<String>,
    /// Seconds a task picker step waits between checks for an open task.
    #[serde(default = "default_picker_interval")]
    pub interval_seconds: u32,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Wait for the operator.
    #[default]
    Ask,
    /// An agent resolves and the operator approves before the commit.
    AgentReview,
    /// An agent resolves and it is committed at once.
    AgentAuto,
}

/// What a source control step does, from its action and flags.
impl NodeConfig {
    /// It puts the writers' work on the run branch.
    pub fn commits(&self) -> bool {
        use SourceControlAction as A;
        !matches!(self.sc_action, A::WaitCiAndMerge | A::WaitCi)
    }

    pub fn pushes(&self) -> bool {
        use SourceControlAction as A;
        matches!(self.sc_action, A::Full | A::PublishPr | A::Push)
    }

    pub fn opens_pr(&self) -> bool {
        use SourceControlAction as A;
        matches!(self.sc_action, A::Full | A::PublishPr)
    }

    pub fn waits_ci(&self) -> bool {
        use SourceControlAction as A;
        match self.sc_action {
            A::WaitCi => true,
            A::Full | A::WaitCiAndMerge => self.wait_for_ci,
            A::PublishPr | A::Commit | A::Push => false,
        }
    }

    pub fn merges(&self) -> bool {
        use SourceControlAction as A;
        match self.sc_action {
            A::WaitCiAndMerge => true,
            A::Full => self.merge_pr,
            A::PublishPr | A::Commit | A::Push | A::WaitCi => false,
        }
    }

    /// It asks GitHub something, so it needs `gh`.
    pub fn needs_gh(&self) -> bool {
        self.opens_pr() || self.waits_ci() || self.merges()
    }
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
            ci_timeout_minutes: None,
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
            on_conflict: ConflictPolicy::default(),
            conflict_profile_id: None,
            interval_seconds: default_picker_interval(),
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
    /// When a step with several incoming connections starts.
    #[serde(default)]
    pub start_when: StartWhen,
}

impl FlowNode {
    /// Where the stepper starts from an empty timeout.
    pub const DEFAULT_TIMEOUT_SECONDS: u32 = 1800;

    pub fn new(id: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            id: id.into(),
            kind,
            profile_id: None,
            depends_on: Vec::new(),
            spawn: Spawn::default(),
            timeout_seconds: None,
            on_failure: OnFailure {
                action: FailureAction::Block,
                max_retries: 0,
            },
            approval_required: false,
            write_override: false,
            config: NodeConfig::default(),
            start_when: StartWhen::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartWhen {
    /// Once every dependency is done or left out.
    #[default]
    All,
    /// As soon as one dependency succeeds. The work that only served the others is stopped.
    First,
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
    /// None: no limit of its own.
    pub budget_usd: Option<f64>,
    /// 1 to 10.
    pub max_rework_loops: u32,
    pub mode: FlowMode,
    pub default_on_failure: FailureAction,
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            max_concurrency: 6,
            budget_usd: None,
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

fn de_opt_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    let v = Option::<u32>::deserialize(deserializer)?;
    Ok(v.filter(|n| *n >= 1))
}

/// Per-project activation and runtime limits for a global workflow definition.
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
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
    pub updated_at: Iso8601,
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
impl WorkflowDefinition {
    /// The check interval of the task picker step, when the workflow has one.
    pub fn picker_seconds(&self) -> Option<u32> {
        let picker = self.nodes.iter().find(|n| n.kind == NodeKind::TaskPicker)?;
        let (min, max) = INTERVAL_SECONDS.into_inner();
        Some(picker.config.interval_seconds.clamp(min, max))
    }
}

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
