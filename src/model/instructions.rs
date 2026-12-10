use serde::{Deserialize, Serialize};

use super::*;

/// Reusable operator guidance shared across projects.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentInstruction {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub content: String,
    #[serde(default)]
    pub activation: SkillActivation,
    pub enabled: bool,
    pub priority: i32,
    pub version: u32,
    pub created_at: Iso8601,
    pub updated_at: Iso8601,
    #[serde(default)]
    pub versions: Vec<SkillVersion>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentInstructionInput {
    pub name: String,
    pub description: String,
    pub content: String,
    pub activation: SkillActivation,
    pub priority: i32,
}

impl AgentInstructionInput {
    pub fn from_instruction(instruction: &AgentInstruction) -> Self {
        Self {
            name: instruction.name.clone(),
            description: instruction.description.clone(),
            content: instruction.content.clone(),
            activation: instruction.activation.clone(),
            priority: instruction.priority,
        }
    }
}

pub type InstructionSnapshot = SkillSnapshot;
