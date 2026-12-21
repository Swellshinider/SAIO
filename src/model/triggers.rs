//! Per-project secrets metadata, authorized external destinations, and unified local triggers.
//! Secret values never live in JSON documents or workflow definitions; they live encrypted in
//! the OS secret store / DPAPI files referenced by `secret_id`.

use serde::{Deserialize, Serialize};

use super::{HttpMethod, Iso8601};

/// Non-secret metadata for a project secret stored in the OS-encrypted `SecretStore`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SecretMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
}

/// Authorized destination configuration owned by a single project (never copied by `copy-from`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DestinationKind {
    HttpApi {
        base_url: String,
        #[serde(default)]
        allowed_methods: Vec<HttpMethod>,
        #[serde(default)]
        secret_id: Option<String>,
        #[serde(default)]
        auth_header: String,
    },
    DiscordWebhook {
        secret_id: String,
    },
}

impl Default for DestinationKind {
    fn default() -> Self {
        Self::DiscordWebhook {
            secret_id: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProjectDestination {
    pub id: String,
    pub name: String,
    pub kind: DestinationKind,
    pub enabled: bool,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
}

/// Local event source that starts a workflow run in a project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TriggerSpec {
    Schedule {
        /// Interval in seconds (`10..=86400`).
        interval_seconds: u64,
    },
    FileWatch {
        /// Relative directory inside the project to watch (empty = project root).
        directory: String,
        /// Optional glob pattern on file names (e.g. `*.csv`, `*.json`).
        #[serde(default)]
        pattern: String,
        /// Debounce window grouping repeated writes to the same file.
        #[serde(default = "default_debounce_ms")]
        debounce_ms: u64,
    },
    TaskEvent {
        /// `created`, `status_changed`, or `any`.
        event: String,
    },
    GitEvent {
        /// `head_changed`, `branch_changed`, or `any`.
        event: String,
    },
    FlowCompleted {
        /// Source workflow id whose completion fires this trigger.
        source_flow_id: String,
        /// `succeeded`, `failed`, or `any`.
        #[serde(default)]
        on_status: String,
    },
}

fn default_debounce_ms() -> u64 {
    500
}

impl Default for TriggerSpec {
    fn default() -> Self {
        Self::Schedule {
            interval_seconds: 300,
        }
    }
}

impl TriggerSpec {
    pub fn kind_key(&self) -> &'static str {
        match self {
            Self::Schedule { .. } => "schedule",
            Self::FileWatch { .. } => "file_watch",
            Self::TaskEvent { .. } => "task_event",
            Self::GitEvent { .. } => "git_event",
            Self::FlowCompleted { .. } => "flow_completed",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProjectTrigger {
    pub id: String,
    pub name: String,
    pub flow_id: String,
    pub enabled: bool,
    pub spec: TriggerSpec,
    pub last_fired_at: Option<Iso8601>,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
}

/// Fail-closed runtime state for local triggers (paused automatically on project reopen).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TriggerState {
    pub paused: bool,
    pub paused_reason: Option<String>,
}
