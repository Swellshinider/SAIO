//! Domain types. They serialize to the JSON stored in `.saio/saio.db`.

mod agents;
mod automation;
mod flows;
mod instructions;
mod nodes;
mod providers;
mod runs;
mod skills;
mod subagents;
mod threads;
mod triggers;

pub use agents::*;
pub use automation::*;
pub use flows::*;
pub use instructions::*;
pub use nodes::*;
pub use providers::*;
pub use runs::*;
pub use skills::*;
pub use subagents::*;
pub use threads::*;
pub use triggers::*;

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
    Budget,
    ToolPolicy,
}

impl Section {
    pub const ALL: [Section; 2] = [Section::Budget, Section::ToolPolicy];

    /// Catalog key suffix: `setup.section.<key>`.
    pub fn key(self) -> &'static str {
        match self {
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
