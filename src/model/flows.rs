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
    /// Required for `agent` nodes, `None` for every other kind.
    pub profile_id: Option<String>,
    /// Ids of the nodes this one waits for.
    pub depends_on: Vec<String>,
    pub spawn: Spawn,
    pub timeout_seconds: u32,
    pub on_failure: OnFailure,
    pub approval_required: bool,
    /// Ignored: kept so older documents still load. Whether a step's changes are kept
    /// depends only on its profile's file permissions.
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
