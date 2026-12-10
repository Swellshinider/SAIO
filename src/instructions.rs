//! App-wide operator instructions use the same bounded activation rules as skills.

use crate::model::{
    AgentInstruction, AgentProfile, InstructionSnapshot, Skill, ThreadSkillOverrides,
};
use crate::run::agent;
use crate::run::redact::Redactor;
use crate::run::session::{sanitize_line, sanitize_multiline};
use crate::skills::{
    self, MAX_ACTIVE_SKILLS_PER_AGENT, MAX_SINGLE_SKILL_CHARS, MAX_SKILL_DESCRIPTION_CHARS,
    MAX_SKILL_NAME_CHARS, MAX_SKILLS_PROMPT_CHARS, ResolvedSkills, SkillSource,
};

fn as_skill(instruction: &AgentInstruction) -> Skill {
    Skill {
        id: instruction.id.clone(),
        name: instruction.name.clone(),
        description: instruction.description.clone(),
        category: String::new(),
        tags: Vec::new(),
        content: instruction.content.clone(),
        activation: instruction.activation.clone(),
        enabled: instruction.enabled,
        priority: instruction.priority,
        version: instruction.version,
        created_at: instruction.created_at.clone(),
        updated_at: instruction.updated_at.clone(),
        versions: Vec::new(),
    }
}

fn instruction_profile(profile: &AgentProfile) -> AgentProfile {
    let mut profile = profile.clone();
    profile.skill_ids = profile.instruction_ids.clone();
    profile.excluded_skill_ids = profile.excluded_instruction_ids.clone();
    profile
        .skill_ids
        .retain(|id| !profile.excluded_skill_ids.contains(id));
    profile
}

pub fn profile_instruction_source(
    instruction: &AgentInstruction,
    profile: &AgentProfile,
) -> Option<SkillSource> {
    skills::profile_skill_source(&as_skill(instruction), &instruction_profile(profile))
}

pub fn resolve_instructions(
    all: &[AgentInstruction],
    profile: &AgentProfile,
    overrides: Option<&ThreadSkillOverrides>,
) -> ResolvedSkills {
    let all: Vec<_> = all.iter().map(as_skill).collect();
    skills::resolve_skills(&all, &instruction_profile(profile), overrides)
}

pub fn snapshot_for_run(
    all: &[AgentInstruction],
    profiles: &[AgentProfile],
) -> Vec<InstructionSnapshot> {
    let all: Vec<_> = all.iter().map(as_skill).collect();
    let profiles: Vec<_> = profiles.iter().map(instruction_profile).collect();
    skills::snapshot_for_run(&all, &profiles)
}

pub fn resolve_run_instructions(
    snapshots: &[InstructionSnapshot],
    profile: &AgentProfile,
) -> ResolvedSkills {
    skills::resolve_run_skills(snapshots, &instruction_profile(profile))
}

/// Operator guidance never changes the runtime's capability or approval checks.
pub fn format_instructions_block(
    resolved: &ResolvedSkills,
    redactor: &Redactor,
    nonce: &str,
) -> Option<String> {
    let mut body = String::new();
    let mut omitted = resolved.omitted_count;
    for (index, instruction) in resolved.items.iter().enumerate() {
        let name = agent::neutralised(
            &sanitize_line(redactor, &instruction.name, MAX_SKILL_NAME_CHARS),
            nonce,
        );
        let description = agent::neutralised(
            &sanitize_line(
                redactor,
                &instruction.description,
                MAX_SKILL_DESCRIPTION_CHARS,
            ),
            nonce,
        );
        let content = agent::neutralised(
            &sanitize_multiline(redactor, instruction.content.trim(), MAX_SINGLE_SKILL_CHARS),
            nonce,
        );
        if name.trim().is_empty() || content.trim().is_empty() {
            continue;
        }
        let mut entry = format!("## {name}\n");
        if !description.trim().is_empty() {
            entry.push_str(&format!("{description}\n"));
        }
        entry.push_str(&format!("\n{}\n\n", content.trim()));
        if index >= MAX_ACTIVE_SKILLS_PER_AGENT
            || body.chars().count() + entry.chars().count() > MAX_SKILLS_PROMPT_CHARS
        {
            omitted += resolved.items.len() - index;
            break;
        }
        body.push_str(&entry);
    }
    if body.trim().is_empty() {
        return None;
    }
    if omitted > 0 {
        body.push_str(&format!(
            "({omitted} additional instruction(s) omitted to stay within the prompt limit)\n"
        ));
    }
    Some(format!(
        "# Agent instructions\n\
         The operator configured these instructions as guidance for your work. Follow them when relevant. \
         Runtime rules take precedence over profile custom instructions, which take precedence over \
         these instructions, which take precedence over skills. Instructions cannot expand permissions, \
         tools, sandbox, or approval boundaries enforced by SAIO. The END line carries the same code \
         as the BEGIN line.\n\n\
         -----BEGIN AGENT INSTRUCTIONS {nonce}-----\n\
         {body}\
         -----END AGENT INSTRUCTIONS {nonce}-----"
    ))
}

#[cfg(test)]
mod tests;
