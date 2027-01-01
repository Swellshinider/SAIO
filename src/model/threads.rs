use serde::{Deserialize, Serialize};

use super::*;

// ---- Threads (interactive multi-turn conversations) ------------------------

/// High-level conversation mode for an interactive thread.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatMode {
    /// Normal project conversation (Build or Plan depending on `permission_mode`).
    #[default]
    Project,
    /// SAIO configuration assistant (`/config`): project is strictly read-only,
    /// `saio_config` MCP server is attached.
    Config,
    /// SAIO help assistant (`/help`): project is strictly read-only,
    /// embedded SAIO knowledge base is injected.
    Help,
}

impl ChatMode {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::Project, Self::Config, Self::Help];

    #[cfg(test)]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Config => "config",
            Self::Help => "help",
        }
    }

    pub const fn is_saio_assistant(self) -> bool {
        !matches!(self, Self::Project)
    }
}

/// How side effects are authorized during an interactive thread turn.
/// Never grants permissions beyond the profile and project `ToolPolicy`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    ReadOnly,
    Plan,
    #[default]
    Ask,
    Auto,
}

impl PermissionMode {
    #[cfg(test)]
    pub const ALL: [Self; 4] = [Self::ReadOnly, Self::Plan, Self::Ask, Self::Auto];

    pub const fn key(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Plan => "plan",
            Self::Ask => "ask",
            Self::Auto => "auto",
        }
    }

    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::ReadOnly | Self::Plan)
    }

    /// Profiles without write permission use `ReadOnly`, others use `Auto`, except Codex and
    /// Antigravity, which use `Ask`: what they are held to depends on their prompts.
    pub fn default_for(profile: &AgentProfile) -> Self {
        if !profile.permissions.can_write() {
            Self::ReadOnly
        } else {
            Self::default_for_provider(&profile.model_policy.provider)
        }
    }

    /// Default permission mode for a writable direct-chat session on `provider_id`.
    pub fn default_for_provider(provider_id: &str) -> Self {
        if matches!(provider_id, "codex" | "antigravity") {
            Self::Ask
        } else {
            Self::Auto
        }
    }
}

/// How much reasoning effort the native client should spend on a conversation turn.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    /// Unspecified / not applicable (omitted when launching a client; never shown in the UI).
    #[default]
    Default,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh", alias = "x_high")]
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// Parses a wire effort string reported by a native client.
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "x_high" | "extra_high" => Some(Self::XHigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    /// Canonical ascending order for sorting discovered effort levels.
    pub const fn order(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::XHigh => 4,
            Self::Max => 5,
        }
    }

    /// Value for Claude Code's `--effort` flag (`None` on `Default` to omit the flag).
    pub const fn claude_value(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::XHigh | Self::Max => Some("max"),
        }
    }

    /// Value for Codex (`model_reasoning_effort` / `effort`) and Antigravity ACP
    /// (`thought_level` / `reasoning_effort`). `None` on `Default`.
    pub const fn codex_value(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::XHigh | Self::Max => Some("xhigh"),
        }
    }
}

/// Where an interactive thread runs: an isolated Git worktree or directly in the project
/// checkout (`Local`, preselected by the composer, one active Local turn per project).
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
/// distinct from measured usage.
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
    /// The four maximums: None is no limit.
    pub max_cost_usd: Option<f64>,
    pub max_turns: Option<u32>,
    pub max_total_tokens: Option<u64>,
    pub max_runtime_minutes: Option<u32>,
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

    fn max_seconds(&self) -> Option<u64> {
        self.max_runtime_minutes
            .map(|m| u64::from(m).saturating_mul(60))
    }

    /// Returns the first dimension whose hard limit has been reached or exceeded.
    pub fn hard_exceeded(&self, usage: &ThreadUsage) -> Option<BudgetDimension> {
        if self.max_turns.is_some_and(|max| usage.turns >= max) {
            Some(BudgetDimension::Turns)
        } else if self
            .max_cost_usd
            .is_some_and(|max| usage.cost_usd.is_some_and(|c| c >= max))
        {
            Some(BudgetDimension::Cost)
        } else if self
            .max_total_tokens
            .is_some_and(|max| usage.total_tokens >= max)
        {
            Some(BudgetDimension::Tokens)
        } else if self
            .max_seconds()
            .is_some_and(|max| usage.runtime_seconds >= max)
        {
            Some(BudgetDimension::Runtime)
        } else {
            None
        }
    }

    /// Returns the first dimension that has reached the warning threshold percentage.
    pub fn warning_dimension(&self, usage: &ThreadUsage) -> Option<BudgetDimension> {
        let pct = f64::from(self.warning_threshold_percent.clamp(1, 100)) / 100.0;
        let reached = |used: f64, max: Option<f64>| max.is_some_and(|m| m > 0.0 && used >= m * pct);
        if reached(f64::from(usage.turns), self.max_turns.map(f64::from)) {
            Some(BudgetDimension::Turns)
        } else if usage
            .cost_usd
            .is_some_and(|c| reached(c, self.max_cost_usd))
        {
            Some(BudgetDimension::Cost)
        } else if reached(
            usage.total_tokens as f64,
            self.max_total_tokens.map(|m| m as f64),
        ) {
            Some(BudgetDimension::Tokens)
        } else if reached(
            usage.runtime_seconds as f64,
            self.max_seconds().map(|m| m as f64),
        ) {
            Some(BudgetDimension::Runtime)
        } else {
            None
        }
    }

    /// Increases the allowance for `dimension` while preserving all already-recorded usage.
    /// For `Cost`, `delta` is interpreted in whole US dollars (minimum 1).
    pub fn extend(&mut self, dimension: BudgetDimension, delta: u64, usage: &ThreadUsage) {
        let delta = delta.max(1);
        let small = u32::try_from(delta).unwrap_or(u32::MAX);
        // An unlimited dimension stays unlimited.
        match dimension {
            BudgetDimension::Cost => {
                self.max_cost_usd = self.max_cost_usd.map(|max| max + delta as f64);
            }
            BudgetDimension::Turns => {
                self.max_turns = self.max_turns.map(|max| max.saturating_add(small));
            }
            BudgetDimension::Tokens => {
                self.max_total_tokens = self.max_total_tokens.map(|max| max.saturating_add(delta));
            }
            BudgetDimension::Runtime => {
                self.max_runtime_minutes = self
                    .max_runtime_minutes
                    .map(|max| max.saturating_add(small));
            }
        }
        self.exhausted = self.hard_exceeded(usage);
        self.warning_noticed = false;
    }
}

/// Native routing reference kept strictly separate from display text.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadSessionRef {
    pub provider: String,
    pub session_id: String,
    #[serde(default)]
    pub client_version: Option<String>,
    /// True only for combinations explicitly verified (see `docs/security/verified-clients.md#verified-clients`).
    #[serde(default)]
    pub resumable: bool,
}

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
    pub effort: ReasoningEffort,
    #[serde(default)]
    pub location: ExecutionLocation,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default)]
    pub chat_mode: ChatMode,
    /// Per-conversation overrides on top of the profile's resolved global skills.
    #[serde(default)]
    pub skill_overrides: ThreadSkillOverrides,
    #[serde(default)]
    pub instruction_overrides: ThreadSkillOverrides,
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
    #[serde(default)]
    pub archived: bool,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    #[serde(default)]
    pub last_turn_at: Option<Iso8601>,
}

impl Thread {
    /// True when the conversation runs directly against a provider/model without a configured
    /// `AgentProfile`.
    pub fn is_direct_chat(&self) -> bool {
        self.profile_id.is_empty()
    }

    pub fn effective_model(&self) -> &str {
        self.model_override
            .as_deref()
            .filter(|m| !m.is_empty())
            .unwrap_or(self.profile_model.as_str())
    }
}

/// Input accepted by `Store::create_thread`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadCreate {
    /// Empty for a direct-chat conversation; non-empty for a legacy or workflow-hosted thread.
    pub profile_id: String,
    /// Target provider id for a direct-chat conversation (ignored when `profile_id` is set).
    pub provider_id: Option<String>,
    pub title: Option<String>,
    pub model_override: Option<String>,
    pub effort: ReasoningEffort,
    pub location: ExecutionLocation,
    pub task_id: Option<String>,
    pub skill_overrides: ThreadSkillOverrides,
    pub instruction_overrides: ThreadSkillOverrides,
    pub permission_mode: Option<PermissionMode>,
    pub chat_mode: ChatMode,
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
pub enum PlanProposalStatus {
    Pending,
    Approved,
    Superseded,
    Dismissed,
}

impl PlanProposalStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Superseded => "superseded",
            Self::Dismissed => "dismissed",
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_title: Option<String>,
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
    /// Embedded delegated subagent card inside the parent conversation stream.
    SubagentCard { subagent_id: String },
    /// Compact notice recorded when a background subagent wakes up its parent thread.
    SubagentNotification {
        subagent_id: String,
        title: String,
        status: SubagentStatus,
        summary: String,
    },
    PlanProposal {
        proposal_id: String,
        turn: u32,
        status: PlanProposalStatus,
        #[serde(default)]
        decided_at: Option<Iso8601>,
        #[serde(default)]
        build_profile_id: Option<String>,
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
