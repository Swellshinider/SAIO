use serde::{Deserialize, Serialize};

use super::*;

// ---- Subagents (delegated child sessions owned by an interactive thread) ----

/// Lifecycle state of one delegated subagent run.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    #[default]
    Opening,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl SubagentStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Opening => "opening",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// True while the subagent is still starting, executing a turn, or awaiting an approval.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Opening | Self::Running | Self::AwaitingApproval)
    }

    /// True once the subagent has reached a resting or terminal outcome.
    pub const fn is_finished(self) -> bool {
        !self.is_active()
    }
}

/// Effective access scope requested for a subagent. Never exceeds the parent's permissions.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubagentAccess {
    #[default]
    ReadOnly,
    ReadWrite,
}

impl SubagentAccess {
    pub const fn key(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReadWrite => "read_write",
        }
    }
}

/// Filesystem workspace mode for a subagent.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubagentWorkspace {
    /// Shares the parent thread's working directory directly.
    #[default]
    Inherit,
    /// Runs in a dedicated Git worktree branched from the parent's base/HEAD.
    Worktree,
}

impl SubagentWorkspace {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Worktree => "worktree",
        }
    }
}

/// One delegated subagent owned by an interactive conversation (`Thread`).
/// Stored under `kind = "subagent"` in `.saio/saio.db` so subagents never clutter
/// the top-level conversation sidebar.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SubagentRun {
    pub id: String,
    pub parent_thread_id: String,
    pub parent_turn: u32,
    pub title: String,
    /// Empty for direct provider/model subagents; non-empty when backed by an `AgentProfile`.
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub profile_name: String,
    pub provider_id: String,
    pub model: String,
    #[serde(default)]
    pub effort: ReasoningEffort,
    #[serde(default)]
    pub access: SubagentAccess,
    #[serde(default)]
    pub workspace: SubagentWorkspace,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default)]
    pub status: SubagentStatus,
    #[serde(default)]
    pub active_turn: u32,
    pub task: String,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_detail: Option<String>,
    #[serde(default)]
    pub usage: ThreadUsage,
    #[serde(default)]
    pub tool_calls_count: u32,
    #[serde(default)]
    pub worktree_branch: Option<String>,
    #[serde(default)]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub worktree_checkpoint: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// True once a background completion has been delivered to or read by the parent agent.
    #[serde(default)]
    pub notified_parent: bool,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    #[serde(default)]
    pub finished_at: Option<Iso8601>,
}

impl SubagentRun {
    pub fn is_profile_backed(&self) -> bool {
        !self.profile_id.is_empty()
    }
}
