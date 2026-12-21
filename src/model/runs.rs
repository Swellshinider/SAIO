use serde::{Deserialize, Serialize};

use super::*;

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
    /// The code of the status, as in the `runs.status.*` catalog keys.
    pub fn key(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Interrupted => "interrupted",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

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
    Succeeded,
    /// Stopped because the whole run failed.
    Failed,
    Skipped,
    Blocked,
}

impl NodeStatus {
    /// The code of the status, as in the `runs.node_status.*` catalog keys.
    pub fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::AwaitingAnswer => "awaiting_answer",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Blocked => "blocked",
        }
    }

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

/// The most plan items the Runs view lists for one node. The project's
/// `Budget::max_plan_items` bounds what a `DynamicFanout` node accepts.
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
    /// The dispatch that owns the current worktree.
    pub dispatch: u32,
    pub checkpoint: Option<String>,
    pub resume_worktree: bool,
    pub asked: u32,
    pub history: Vec<AnsweredQuestion>,
    pub usage: AgentUsage,
    pub budget_usd: Option<f64>,
    pub spent_usd: f64,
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
    /// Outcome of CI checks for a `SourceControl` node (`Some(true)` passed, `Some(false)` failed).
    #[serde(default)]
    pub ci_passed: Option<bool>,
    /// Typed runtime outputs produced by this node, keyed by port name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub outputs: std::collections::BTreeMap<String, TypedValue>,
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
            question: None,
            answer: None,
            asked: 0,
            agent_instances: Vec::new(),
            dispatch: 0,
            agent_log_round: 0,
            ci_passed: None,
            outputs: std::collections::BTreeMap::new(),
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
        } else {
            NodeStatus::Running
        }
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

/// An operator's request to revise a result before passing its approval gate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlanRevision {
    pub node_id: String,
    pub target: String,
    pub round: u32,
    pub feedback: String,
    /// The target's latest result, which its next start revises.
    pub previous_reports: Vec<String>,
}

/// How a run isolates agent and test working directories.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    GitWorktree,
    DirectorySnapshot,
}

/// What started a workflow run.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunTriggerKind {
    #[default]
    Manual,
    Schedule,
    FileWatch,
    TaskEvent,
    GitEvent,
    FlowCompleted,
}

/// Provenance recorded on a run when it starts (manual, schedule, file watch, etc.).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RunTriggerMeta {
    pub kind: RunTriggerKind,
    pub label: String,
    pub source_run_id: Option<String>,
    /// Workflow ids already visited in a chain of `FlowCompleted` triggers.
    pub chain: Vec<String>,
}

/// State of a file produced or modified by a node outside Git integration.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileWriteStatus {
    #[default]
    RunOnly,
    Applied,
    AwaitingReview,
    Conflict,
    KeptOriginal,
    KeptBoth,
    Rejected,
}

/// One file produced by a step (stored in `.saio/runs/<run_id>/` artifacts/conflicts).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingFileWrite {
    pub node_id: String,
    pub rel_path: String,
    /// SHA-256 of the project file at snapshot time (`None` when the file did not exist).
    #[serde(default)]
    pub baseline_sha256: Option<String>,
    pub proposed_sha256: String,
    /// Relative path under `.saio/runs/<run_id>/` holding the proposed output.
    pub artifact_rel_path: String,
    /// Relative path under `.saio/runs/<run_id>/` preserved when a conflict occurred.
    #[serde(default)]
    pub conflict_rel_path: Option<String>,
    /// Bounded, sanitized, redacted unified diff.
    #[serde(default)]
    pub diff: String,
    pub status: FileWriteStatus,
}

/// Operator decision when resolving a file write conflict.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileConflictResolution {
    Replace,
    KeepCurrent,
    KeepBoth,
}

/// Serializable task target stored inside a persistent queue entry.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueuedTaskSource {
    #[default]
    None,
    Existing {
        task_id: String,
    },
}

/// Serializable thread target stored inside a persistent queue entry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueuedThreadTarget {
    Existing {
        thread_id: String,
    },
    New {
        profile_id: String,
        title: Option<String>,
        location: ExecutionLocation,
    },
}

/// One persisted run request waiting for a project or workflow concurrency slot.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RunQueueEntry {
    pub id: String,
    pub seq: u64,
    pub flow_id: String,
    /// Pinned workflow version resolved when the request was enqueued.
    pub flow_version: u32,
    #[serde(default)]
    pub task: QueuedTaskSource,
    #[serde(default)]
    pub run_inputs: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub trigger: RunTriggerMeta,
    #[serde(default)]
    pub thread_target: Option<QueuedThreadTarget>,
    /// When set, this queue entry resumes an interrupted run instead of creating a new one.
    #[serde(default)]
    pub resume_run_id: Option<String>,
    pub enqueued_at: Iso8601,
}

/// Persisted pause state of the project's run queue (starts paused when reopening with items).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct QueueState {
    pub paused: bool,
    pub paused_reason: Option<String>,
}

/// One execution of a workflow, optionally linked to a task. It carries a snapshot of everything
/// it reads, so editing the project later never changes a run or its history.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    #[serde(default)]
    pub task: Option<Task>,
    /// Optional structured inputs supplied for an ad-hoc or triggered run.
    #[serde(default)]
    pub run_inputs: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub trigger: RunTriggerMeta,
    #[serde(default)]
    pub workspace_mode: WorkspaceMode,
    /// Files produced or modified by steps under `DirectorySnapshot` / file output policies.
    #[serde(default)]
    pub file_changes: Vec<PendingFileWrite>,
    pub flow: WorkflowDefinition,
    pub profiles: Vec<AgentProfile>,
    /// Immutable snapshot of active global skills resolved when this run started.
    #[serde(default)]
    pub skills: Vec<SkillSnapshot>,
    #[serde(default)]
    pub instructions: Vec<InstructionSnapshot>,
    pub budget: Budget,
    pub tool_policy: ToolPolicy,
    /// The address of each local server provider the run's agents use, by provider id, as it
    /// was when the run started.
    #[serde(default)]
    pub endpoints: std::collections::BTreeMap<String, String>,
    pub status: RunStatus,
    /// `HEAD` of the project when the run started. Agents work from this commit.
    #[serde(default)]
    pub base_commit: String,
    /// The branch the project was on when the run started; its pull request targets it.
    /// Empty when the project was on no branch, and then the repository default is used.
    #[serde(default)]
    pub base_branch: String,
    /// The run branch, `saio/<task>-<run>`, which integration creates.
    #[serde(default)]
    pub branch: String,
    /// Whether an `Integration` step has already created `branch` in this run,
    /// so rework rounds build incrementally on top of it.
    #[serde(default)]
    pub run_branch_created: bool,
    pub nodes: Vec<NodeState>,
    /// Loops used by each entry of `flow.rework_edges`, in the same order.
    pub rework_loops: Vec<u32>,
    /// Bounded rework loops triggered by `Condition` branches, keyed by `"<condition_id>-><target_id>"`.
    #[serde(default)]
    pub condition_loops: std::collections::BTreeMap<String, u32>,
    /// What the reviewers asked for at each rework, newest last, for the prompts of the
    /// nodes that run again. Node resets do not clear it. At most `MAX_REWORK_NOTES`.
    #[serde(default)]
    pub rework_notes: Vec<ReworkNote>,
    #[serde(default)]
    pub plan_revisions: Vec<PlanRevision>,
    pub totals: RunTotals,
    /// The budget threshold was already reached and handled.
    pub budget_noticed: bool,
    /// New nodes wait for this approval, raised by the budget threshold.
    pub budget_approval: Option<String>,
    /// External effect ledger (HTTP, GitHub, Discord, Command) for uncertainty tracking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectRecord>,
    /// Per-run interactive debugger state (breakpoints, step mode, simulation default).
    #[serde(default)]
    pub debug: DebugState,
    /// Why the run failed, as a code.
    pub cause: Option<String>,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    pub finished_at: Option<Iso8601>,
}

/// Lifecycle of one external side effect invoked by a workflow node.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EffectStatus {
    #[default]
    Planned,
    Simulated,
    Uncertain,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EffectRecord {
    pub id: String,
    pub node_id: String,
    pub kind: String,
    pub summary: String,
    pub status: EffectStatus,
    pub external_ref: Option<String>,
    pub recorded_at: Iso8601,
}

/// Interactive debugging configuration and pause state scoped to a single run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DebugState {
    pub enabled: bool,
    pub breakpoints: Vec<String>,
    pub paused_at_node: Option<String>,
    /// Node allowed to proceed once after `DebugStepOver` or `DebugContinue`.
    pub resume_node: Option<String>,
    pub step_mode: bool,
    /// Simulate external actions by default during debugging so no unintended messages/PRs fire.
    pub simulate_external: bool,
    /// One-shot override permitting a single real external send on this node id.
    pub real_once_node: Option<String>,
}

impl Default for DebugState {
    fn default() -> Self {
        Self {
            enabled: false,
            breakpoints: Vec::new(),
            paused_at_node: None,
            resume_node: None,
            step_mode: false,
            simulate_external: true,
            real_once_node: None,
        }
    }
}

/// Request to execute one node in isolation with editable or replayed upstream outputs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NodeTestRequest {
    pub node_id: String,
    pub inputs: std::collections::BTreeMap<String, std::collections::BTreeMap<String, TypedValue>>,
    pub run_inputs: std::collections::BTreeMap<String, serde_json::Value>,
    pub simulate_external: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NodeTestResult {
    pub node_id: String,
    pub ok: bool,
    pub simulated: bool,
    pub error_code: Option<String>,
    pub outputs: std::collections::BTreeMap<String, TypedValue>,
    pub effect: Option<EffectRecord>,
    pub file_changes: Vec<PendingFileWrite>,
    pub preview: String,
}

impl Run {
    /// Human-readable identification: linked task title, or `<flow> · <YYYY-MM-DD HH:MM>` for
    /// ad-hoc runs without a task.
    pub fn display_title(&self) -> String {
        if let Some(task) = &self.task {
            return task.title.clone();
        }
        let stamp: String = self
            .created_at
            .chars()
            .take(16)
            .collect::<String>()
            .replace('T', " ");
        if stamp.is_empty() {
            self.flow.name.clone()
        } else {
            format!("{} \u{b7} {stamp}", self.flow.name)
        }
    }

    pub fn task_id(&self) -> Option<&str> {
        self.task.as_ref().map(|t| t.id.as_str())
    }

    /// Only Claude Code reports cost. A run that uses another client has unreported cost.
    pub fn cost_unreported(&self) -> bool {
        self.flow
            .nodes
            .iter()
            .filter(|node| {
                node.kind == NodeKind::Agent
                    || (node.kind == NodeKind::Condition
                        && node.config.condition.mode == ConditionMode::AgentDecision
                        && node.profile_id.is_some())
            })
            .filter_map(|node| {
                self.profiles
                    .iter()
                    .find(|profile| Some(&profile.id) == node.profile_id.as_ref())
            })
            .any(|profile| profile.model_policy.provider != "claude-code")
    }

    /// Waiting only on a blocked step. The stored status stays `AwaitingApproval`, but there
    /// is nothing to approve or answer.
    pub fn is_blocked(&self) -> bool {
        self.status == RunStatus::AwaitingApproval
            && self.budget_approval.is_none()
            && self.nodes.iter().any(|n| n.status == NodeStatus::Blocked)
            && !self.nodes.iter().any(|n| {
                matches!(
                    n.status,
                    NodeStatus::AwaitingApproval | NodeStatus::AwaitingAnswer
                )
            })
    }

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
    PlanChangesRequested,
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
    PullRequestMerged,
    CiWaiting,
    CiPassed,
    CiFailed,
    BaseBranchSynced,
    /// An agent asked the operator a question. The question itself is on the node.
    QuestionAsked,
    QuestionAnswered,
    QuestionDeclined,
    /// The operator let the agents stopped at their limit continue. The detail is by how much.
    LimitExtended,
    FileApplied,
    FileConflict,
    FileKeptBoth,
    FileRejected,
}

impl EventKind {
    /// The code of the event kind, as in the `runs.event.*` catalog keys.
    pub fn key(self) -> &'static str {
        match self {
            Self::RunCreated => "run_created",
            Self::RunStarted => "run_started",
            Self::RunResumed => "run_resumed",
            Self::RunInterrupted => "run_interrupted",
            Self::RunSucceeded => "run_succeeded",
            Self::RunFailed => "run_failed",
            Self::RunCancelled => "run_cancelled",
            Self::NodeStarted => "node_started",
            Self::NodeSucceeded => "node_succeeded",
            Self::NodeFailed => "node_failed",
            Self::NodeRetried => "node_retried",
            Self::NodeBlocked => "node_blocked",
            Self::NodeSkipped => "node_skipped",
            Self::Rework => "rework",
            Self::ApprovalRequested => "approval_requested",
            Self::ApprovalApproved => "approval_approved",
            Self::ApprovalRejected => "approval_rejected",
            Self::PlanChangesRequested => "plan_changes_requested",
            Self::ApprovalExpired => "approval_expired",
            Self::ApprovalWithdrawn => "approval_withdrawn",
            Self::BudgetWarning => "budget_warning",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Warning => "warning",
            Self::Drift => "drift",
            Self::Reconciled => "reconciled",
            Self::BranchPushed => "branch_pushed",
            Self::PullRequestOpened => "pull_request_opened",
            Self::PullRequestMerged => "pull_request_merged",
            Self::CiWaiting => "ci_waiting",
            Self::CiPassed => "ci_passed",
            Self::CiFailed => "ci_failed",
            Self::BaseBranchSynced => "base_branch_synced",
            Self::QuestionAsked => "question_asked",
            Self::QuestionAnswered => "question_answered",
            Self::QuestionDeclined => "question_declined",
            Self::LimitExtended => "limit_extended",
            Self::FileApplied => "file_applied",
            Self::FileConflict => "file_conflict",
            Self::FileKeptBoth => "file_kept_both",
            Self::FileRejected => "file_rejected",
        }
    }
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
    /// Push the run branch. Asked unless the step skips approvals.
    Push,
    /// Open the pull request. Asked unless the step skips approvals, apart from the push.
    OpenPullRequest,
    /// Merge the pull request. Asked unless the step skips approvals, apart from the others.
    MergePullRequest,
    /// Write files held under `FileOutputPolicy::AwaitDiffReview` to the project folder.
    ApplyFiles,
    /// Resolve a conflict where an original file changed on disk during the run.
    ResolveFileConflict,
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
            Self::MergePullRequest => "merge_pull_request",
            Self::ApplyFiles => "apply_files",
            Self::ResolveFileConflict => "resolve_file_conflict",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    ChangesRequested,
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
