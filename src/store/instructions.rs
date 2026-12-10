use super::validate::{dedup_trimmed, slug};
use super::*;

fn clean(mut input: AgentInstructionInput) -> Result<AgentInstructionInput> {
    use crate::skills::{
        MAX_SINGLE_SKILL_CHARS, MAX_SKILL_DESCRIPTION_CHARS, MAX_SKILL_NAME_CHARS,
    };

    input.name = input.name.trim().to_owned();
    input.description = input
        .description
        .trim()
        .chars()
        .take(MAX_SKILL_DESCRIPTION_CHARS)
        .collect();
    input.content = input
        .content
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    input.priority = input.priority.clamp(-100, 1000);
    if input.name.is_empty() {
        return Err(Error::Validation("instruction_name_required"));
    }
    if input.name.chars().count() > MAX_SKILL_NAME_CHARS {
        return Err(Error::Validation("instruction_name_too_long"));
    }
    if input.content.is_empty() {
        return Err(Error::Validation("instruction_content_required"));
    }
    if input.content.chars().count() > MAX_SINGLE_SKILL_CHARS {
        return Err(Error::Validation("instruction_content_too_long"));
    }
    if let SkillActivation::ByRole { roles } = &mut input.activation {
        *roles = dedup_trimmed(std::mem::take(roles));
        if roles.is_empty() {
            return Err(Error::Validation("instruction_roles_required"));
        }
    }
    Ok(input)
}

impl Store {
    #[cfg(test)]
    pub fn instructions(&self) -> Result<Vec<AgentInstruction>> {
        self.list(INSTRUCTION)
    }

    pub fn instructions_lenient(&self) -> Result<(Vec<AgentInstruction>, usize)> {
        self.list_lenient(INSTRUCTION)
    }

    pub fn instruction(&self, id: &str) -> Result<AgentInstruction> {
        self.get(INSTRUCTION, id)
    }

    pub fn create_instruction(&self, input: AgentInstructionInput) -> Result<AgentInstruction> {
        let input = clean(input)?;
        let now = self.now()?;
        let instruction = AgentInstruction {
            id: self.new_id(&format!("ins-{}", slug(&input.name, "instruction")))?,
            name: input.name,
            description: input.description,
            content: input.content,
            activation: input.activation,
            priority: input.priority,
            enabled: true,
            version: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
            versions: vec![SkillVersion {
                version: 1,
                created_at: now,
                actor: actor(),
                change: SkillChange::Created,
            }],
        };
        self.put(INSTRUCTION, &instruction.id, &instruction)?;
        Ok(instruction)
    }

    pub fn update_instruction(
        &self,
        id: &str,
        input: AgentInstructionInput,
    ) -> Result<AgentInstruction> {
        let input = clean(input)?;
        let mut instruction = self.instruction(id)?;
        if AgentInstructionInput::from_instruction(&instruction) == input {
            return Ok(instruction);
        }
        instruction.name = input.name;
        instruction.description = input.description;
        instruction.content = input.content;
        instruction.activation = input.activation;
        instruction.priority = input.priority;
        self.bump_instruction(&mut instruction, SkillChange::Edited)?;
        self.put(INSTRUCTION, id, &instruction)?;
        Ok(instruction)
    }

    pub fn set_instruction_enabled(&self, id: &str, enabled: bool) -> Result<AgentInstruction> {
        let mut instruction = self.instruction(id)?;
        if instruction.enabled != enabled {
            instruction.enabled = enabled;
            self.bump_instruction(
                &mut instruction,
                if enabled {
                    SkillChange::Enabled
                } else {
                    SkillChange::Disabled
                },
            )?;
            self.put(INSTRUCTION, id, &instruction)?;
        }
        Ok(instruction)
    }

    pub fn delete_instruction(&self, id: &str) -> Result<()> {
        self.remove(INSTRUCTION, id)
    }

    fn bump_instruction(
        &self,
        instruction: &mut AgentInstruction,
        change: SkillChange,
    ) -> Result<()> {
        let now = self.now()?;
        instruction.version += 1;
        instruction.updated_at = now.clone();
        instruction.versions.push(SkillVersion {
            version: instruction.version,
            created_at: now,
            actor: actor(),
            change,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
