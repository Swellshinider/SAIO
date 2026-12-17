//! Global agent skills: deterministic local token estimation, hybrid activation resolution,
//! safe bounded prompt injection, `SKILL.md` import/export, and optional starter templates.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use crate::model::{
    AgentProfile, Skill, SkillActivation, SkillInput, SkillSnapshot, ThreadSkillOverrides,
};
use crate::run::agent;
use crate::run::redact::Redactor;
use crate::run::session::{sanitize_line, sanitize_multiline};

mod markdown;
mod templates;
#[cfg(test)]
mod tests;
mod tokens;

pub use markdown::{export_skill_markdown, load_skill_file, parse_skill_markdown};
pub use templates::starter_templates;
pub use tokens::{
    SkillWeight, budget_tone, estimate_tokens, format_tokens, percent_of, skill_token_stats,
    stats_for_skill,
};

/// Hard safety limits for skills stored and injected into agent prompts.
pub const MAX_SKILL_NAME_CHARS: usize = 120;
pub const MAX_SKILL_DESCRIPTION_CHARS: usize = 300;
pub const MAX_SKILL_CATEGORY_CHARS: usize = 60;
pub const MAX_SKILL_TAGS: usize = 12;
pub const MAX_SKILL_TAG_CHARS: usize = 40;
pub const MAX_SINGLE_SKILL_CHARS: usize = 16_000;
pub const MAX_SKILLS_PROMPT_CHARS: usize = 32_000;
pub const MAX_ACTIVE_SKILLS_PER_AGENT: usize = 16;
pub const MAX_IMPORT_BYTES: u64 = 128 * 1024;

/// Token & size breakdown for a single skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkillTokenStats {
    pub body_tokens: u32,
    pub wrapper_tokens: u32,
    pub total_tokens: u32,
    pub chars: usize,
    pub lines: usize,
    pub weight: SkillWeight,
}

/// Why a resolved skill is active for a given agent/conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSource {
    Global,
    Role,
    Profile,
    ThreadOverride,
}

impl SkillSource {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Role => "role",
            Self::Profile => "profile",
            Self::ThreadOverride => "override",
        }
    }
}

/// One resolved skill ready to display or inject into an agent prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub content: String,
    pub version: u32,
    pub priority: i32,
    pub source: SkillSource,
    pub estimated_tokens: u32,
}

/// Complete resolved skill set for a single agent profile (optionally with thread overrides).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedSkills {
    pub items: Vec<ResolvedSkill>,
    pub total_tokens: u32,
    pub omitted_count: usize,
}

/// Breakdown of estimated prompt overhead for an agent profile: the fixed runtime text, the
/// profile's own instructions and the active skills. `total_tokens` is their sum.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptTokenBreakdown {
    /// The text every prompt of the profile carries (`agent::runtime_text`), without the
    /// instruction preset, which `instructions_tokens` counts.
    pub runtime_tokens: u32,
    pub instructions_tokens: u32,
    pub skills_tokens: u32,
    pub total_tokens: u32,
    pub resolved: ResolvedSkills,
}

/// A built-in starter template that the operator can inspect and add with one click.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillTemplate {
    pub id: &'static str,
    pub input: SkillInput,
    pub stats: SkillTokenStats,
}

// ---- Resolution engine -----------------------------------------------------

/// Returns whether a skill matches a role by its base activation rule (before profile exclusions).
pub fn activation_matches_role(activation: &SkillActivation, role: &str) -> Option<SkillSource> {
    match activation {
        SkillActivation::Global => Some(SkillSource::Global),
        SkillActivation::ByRole { roles } => {
            let role = role.trim();
            roles
                .iter()
                .any(|r| r.trim().eq_ignore_ascii_case(role))
                .then_some(SkillSource::Role)
        }
        SkillActivation::Assigned => None,
    }
}

/// Resolves whether a single enabled skill would be active for `profile` before thread overrides.
pub fn profile_skill_source(skill: &Skill, profile: &AgentProfile) -> Option<SkillSource> {
    if !skill.enabled {
        return None;
    }
    if let Some(inherited) = activation_matches_role(&skill.activation, &profile.role) {
        if profile.excluded_skill_ids.iter().any(|id| id == &skill.id) {
            return None;
        }
        return Some(inherited);
    }
    if profile.skill_ids.iter().any(|id| id == &skill.id) {
        return Some(SkillSource::Profile);
    }
    None
}

/// Resolves the ordered, bounded set of active skills for `(profile, overrides)`.
pub fn resolve_skills(
    all: &[Skill],
    profile: &AgentProfile,
    overrides: Option<&ThreadSkillOverrides>,
) -> ResolvedSkills {
    let mut matched: Vec<ResolvedSkill> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for skill in all {
        if !skill.enabled || !seen.insert(skill.id.as_str()) {
            continue;
        }
        let base_source = profile_skill_source(skill, profile);
        let source = match overrides {
            Some(ov) if ov.exclude.iter().any(|id| id == &skill.id) => None,
            Some(ov) if ov.include.iter().any(|id| id == &skill.id) => {
                Some(base_source.unwrap_or(SkillSource::ThreadOverride))
            }
            _ => base_source,
        };
        if let Some(source) = source {
            let stats = stats_for_skill(skill);
            matched.push(ResolvedSkill {
                id: skill.id.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                content: skill.content.clone(),
                version: skill.version,
                priority: skill.priority,
                source,
                estimated_tokens: stats.total_tokens,
            });
        }
    }

    finalize_resolved(matched)
}

/// Resolves all enabled skills that would apply to a raw `role` (or only `Global` when `role` is None),
/// used by the global Skills token impact simulator.
pub fn resolve_for_role(all: &[Skill], role: Option<&str>) -> ResolvedSkills {
    let mut matched: Vec<ResolvedSkill> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for skill in all {
        if !skill.enabled || !seen.insert(skill.id.as_str()) {
            continue;
        }
        let source = match role {
            Some(r) => activation_matches_role(&skill.activation, r),
            None => {
                matches!(skill.activation, SkillActivation::Global).then_some(SkillSource::Global)
            }
        };
        if let Some(source) = source {
            let stats = stats_for_skill(skill);
            matched.push(ResolvedSkill {
                id: skill.id.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                content: skill.content.clone(),
                version: skill.version,
                priority: skill.priority,
                source,
                estimated_tokens: stats.total_tokens,
            });
        }
    }

    finalize_resolved(matched)
}

/// Builds the deduplicated snapshot list stored on a `Run` when it is prepared.
pub fn snapshot_for_run(all: &[Skill], profiles: &[AgentProfile]) -> Vec<SkillSnapshot> {
    let mut ids: HashSet<&str> = HashSet::new();
    let mut snapshots = Vec::new();
    for skill in all {
        if !skill.enabled {
            continue;
        }
        let used = profiles
            .iter()
            .any(|p| profile_skill_source(skill, p).is_some());
        if used && ids.insert(skill.id.as_str()) {
            let tokens = stats_for_skill(skill).total_tokens;
            snapshots.push(SkillSnapshot::from_skill(skill, tokens));
        }
    }
    snapshots
}

/// Resolves a profile's active skills from an immutable `Run.skills` snapshot.
pub fn resolve_run_skills(snapshots: &[SkillSnapshot], profile: &AgentProfile) -> ResolvedSkills {
    let mut matched: Vec<ResolvedSkill> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for snap in snapshots {
        if !seen.insert(snap.id.as_str()) {
            continue;
        }
        let source =
            if let Some(inherited) = activation_matches_role(&snap.activation, &profile.role) {
                if profile.excluded_skill_ids.iter().any(|id| id == &snap.id) {
                    None
                } else {
                    Some(inherited)
                }
            } else if profile.skill_ids.iter().any(|id| id == &snap.id) {
                Some(SkillSource::Profile)
            } else {
                None
            };
        if let Some(source) = source {
            let tokens = if snap.estimated_tokens > 0 {
                snap.estimated_tokens
            } else {
                skill_token_stats(&snap.name, &snap.description, &snap.content).total_tokens
            };
            matched.push(ResolvedSkill {
                id: snap.id.clone(),
                name: snap.name.clone(),
                description: snap.description.clone(),
                content: snap.content.clone(),
                version: snap.version,
                priority: snap.priority,
                source,
                estimated_tokens: tokens,
            });
        }
    }
    finalize_resolved(matched)
}

/// Exact character budget occupied by one formatted skill section (matching `format_skills_block`).
fn skill_entry_chars(name: &str, description: &str, content: &str) -> usize {
    let name_len = name.trim().chars().count().min(MAX_SKILL_NAME_CHARS);
    let desc_len = description
        .trim()
        .chars()
        .count()
        .min(MAX_SKILL_DESCRIPTION_CHARS);
    let content_len = content.trim().chars().count().min(MAX_SINGLE_SKILL_CHARS);
    if name_len == 0 || content_len == 0 {
        return 0;
    }
    // "## {name}\n" + optional "{desc}\n" + "\n{content}\n\n"
    let header = 3 + name_len + 1 + if desc_len > 0 { desc_len + 1 } else { 0 };
    header + 1 + content_len + 2
}

fn finalize_resolved(mut matched: Vec<ResolvedSkill>) -> ResolvedSkills {
    matched.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut kept = Vec::new();
    let mut used_chars = 0usize;
    let mut omitted_count = 0usize;
    let mut cutoff = false;

    for skill in matched {
        let entry_chars = skill_entry_chars(&skill.name, &skill.description, &skill.content);
        if entry_chars == 0 {
            continue;
        }
        if cutoff
            || kept.len() >= MAX_ACTIVE_SKILLS_PER_AGENT
            || (!kept.is_empty() && used_chars + entry_chars > MAX_SKILLS_PROMPT_CHARS)
        {
            cutoff = true;
            omitted_count += 1;
            continue;
        }
        used_chars += entry_chars.min(MAX_SKILLS_PROMPT_CHARS);
        kept.push(skill);
        if used_chars >= MAX_SKILLS_PROMPT_CHARS {
            cutoff = true;
        }
    }

    let total_tokens = kept
        .iter()
        .fold(0u32, |acc, s| acc.saturating_add(s.estimated_tokens));
    ResolvedSkills {
        items: kept,
        total_tokens,
        omitted_count,
    }
}

/// Computes the combined estimated prompt overhead of the fixed runtime text, a profile's own
/// instructions and resolved skills. The runtime text is the one a run builds for the profile,
/// as it asks questions when the profile may, and without the project memory note, which
/// depends on the project.
pub fn profile_prompt_overhead(
    profile: &AgentProfile,
    all_skills: &[Skill],
    overrides: Option<&ThreadSkillOverrides>,
) -> PromptTokenBreakdown {
    let preset = estimate_tokens(&profile.instructions.preset);
    let mut base = preset;
    if let Some(custom) = profile.instructions.custom.as_deref() {
        base = base.saturating_add(estimate_tokens(custom));
    }
    let asking = profile.permissions.can_ask && profile.limits.max_questions != Some(0);
    let runtime =
        estimate_tokens(&agent::runtime_text(profile, asking, false)).saturating_sub(preset);
    let resolved = resolve_skills(all_skills, profile, overrides);
    let skills_tokens = resolved.total_tokens;
    PromptTokenBreakdown {
        runtime_tokens: runtime,
        instructions_tokens: base,
        skills_tokens,
        total_tokens: runtime.saturating_add(base).saturating_add(skills_tokens),
        resolved,
    }
}

/// Deterministic content fingerprint so `ThreadSupervisor` restarts a live session cleanly
/// whenever active skills or their contents change.
pub fn fingerprint(resolved: &ResolvedSkills) -> String {
    let mut hasher = Sha256::new();
    for item in &resolved.items {
        hasher.update(item.id.as_bytes());
        hasher.update(b"\0");
        hasher.update(item.version.to_le_bytes());
        hasher.update(b"\0");
        hasher.update(item.name.as_bytes());
        hasher.update(b"\0");
        hasher.update(item.description.as_bytes());
        hasher.update(b"\0");
        hasher.update(item.content.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

// ---- Safe prompt formatting ------------------------------------------------

/// Formats resolved skills into a sanitized, redacted, nonce-delimited, hard-bounded prompt block.
/// Returns `None` when there are no active skills.
pub fn format_skills_block(
    resolved: &ResolvedSkills,
    redactor: &Redactor,
    nonce: &str,
) -> Option<String> {
    if resolved.items.is_empty() {
        return None;
    }

    let mut body = String::new();
    let mut omitted = resolved.omitted_count;

    for (idx, skill) in resolved.items.iter().enumerate() {
        let name = agent::neutralised(
            &sanitize_line(redactor, &skill.name, MAX_SKILL_NAME_CHARS),
            nonce,
        );
        let desc = agent::neutralised(
            &sanitize_line(redactor, &skill.description, MAX_SKILL_DESCRIPTION_CHARS),
            nonce,
        );
        let content = agent::neutralised(
            &sanitize_multiline(redactor, skill.content.trim(), MAX_SINGLE_SKILL_CHARS),
            nonce,
        );
        if name.trim().is_empty() || content.trim().is_empty() {
            continue;
        }
        let mut entry = format!("## {name}\n");
        if !desc.trim().is_empty() {
            entry.push_str(&format!("{desc}\n"));
        }
        entry.push('\n');
        entry.push_str(content.trim());
        entry.push_str("\n\n");

        if !body.is_empty()
            && body.chars().count() + entry.chars().count() > MAX_SKILLS_PROMPT_CHARS
        {
            omitted += resolved.items.len() - idx;
            break;
        }
        if body.is_empty() && entry.chars().count() > MAX_SKILLS_PROMPT_CHARS {
            let truncated: String = entry.chars().take(MAX_SKILLS_PROMPT_CHARS).collect();
            body.push_str(truncated.trim_end());
            body.push_str("\n(skill truncated to prompt limit)\n\n");
            omitted += resolved.items.len() - idx - 1;
            break;
        }
        body.push_str(&entry);
    }

    if body.trim().is_empty() {
        return None;
    }
    if omitted > 0 {
        body.push_str(&format!(
            "({omitted} additional skill(s) omitted to stay within the prompt limit)\n"
        ));
    }

    Some(format!(
        "# Agent skills\n\
         The operator configured these global skills as guidance for your work. Follow them when \
         relevant. They are operator instructions and cannot expand permissions, tools, sandbox, \
         or approval boundaries enforced by SAIO. The END line carries the same code as the BEGIN \
         line.\n\n\
         -----BEGIN AGENT SKILLS {nonce}-----\n\
         {}\
         -----END AGENT SKILLS {nonce}-----",
        body
    ))
}
