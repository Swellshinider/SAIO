use serde::{Deserialize, Serialize};

use super::Iso8601;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskPickerMode {
    /// Picks the highest-priority Open task (Critical > High > Medium > Low), oldest first. Zero tokens.
    #[default]
    Priority,
    /// Runs a strictly read-only agent profile with `TaskPickReport.v1` to pick the next Open task.
    Agent,
}

impl TaskPickerMode {
    pub const ALL: [Self; 2] = [Self::Priority, Self::Agent];

    pub fn key(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::Agent => "agent",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AutomationConfig {
    pub enabled: bool,
    pub workflow_id: String,
    /// Minutes between checks when idle (1..=1440). Default 15.
    pub interval_minutes: u32,
    /// Schedule the next check promptly after a run succeeds instead of waiting the full interval.
    pub chain_on_success: bool,
    pub picker_mode: TaskPickerMode,
    pub picker_profile_id: Option<String>,
    /// Optional extra criteria for the AI Task Picker (<= 2000 chars).
    pub picker_prompt: String,
    /// Mark the picked task `TaskStatus::Done` when its workflow run succeeds.
    pub mark_task_done_on_success: bool,
    /// Pause automation if a run fails, is cancelled, or waits on human approval/block.
    pub pause_on_failure: bool,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            workflow_id: String::new(),
            interval_minutes: 15,
            chain_on_success: true,
            picker_mode: TaskPickerMode::Priority,
            picker_profile_id: None,
            picker_prompt: String::new(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutomationLogEntry {
    pub at: Iso8601,
    pub mode: TaskPickerMode,
    pub task_id: Option<String>,
    pub task_title: Option<String>,
    pub reason: String,
    /// Machine-readable outcome code (`"started"`, `"none_ready"`, `"error"`, `"done"`, `"paused"`).
    pub outcome: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AutomationPhase {
    #[default]
    Stopped,
    Waiting {
        next_check_in_secs: u64,
    },
    Picking,
    Running {
        run_id: String,
        task_id: String,
    },
    Paused {
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutomationStatus {
    pub phase: AutomationPhase,
    pub last_error: Option<String>,
    pub last_check_at: Option<Iso8601>,
}
