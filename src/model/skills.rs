use serde::{Deserialize, Serialize};

use super::*;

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
    #[cfg(test)]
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
