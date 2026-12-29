use super::*;

/// A host such as `api.example.com` or `*.example.com`, optionally with a port. No scheme or path.
pub fn is_host(value: &str) -> bool {
    let (host, port) = match value.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (value, None),
    };
    if let Some(port) = port
        && (port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let host = host.strip_prefix("*.").unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(super) fn clean_task(mut input: TaskInput) -> Result<TaskInput> {
    input.title = input.title.trim().to_owned();
    input.description = input.description.trim().to_owned();
    input.acceptance_criteria = trimmed(input.acceptance_criteria);
    input.labels = trimmed(input.labels);
    if input.title.is_empty() {
        return Err(Error::Validation("title_required"));
    }
    Ok(input)
}

pub(super) fn clean_role(mut input: RoleInput) -> Result<RoleInput> {
    input.name = input.name.trim().to_lowercase();
    input.description = input
        .description
        .trim()
        .chars()
        .take(MAX_ROLE_DESCRIPTION)
        .collect();
    if input.name.is_empty() {
        return Err(Error::Validation("role_name_required"));
    }
    if input.name.chars().count() > MAX_ROLE_NAME {
        return Err(Error::Validation("role_name_too_long"));
    }
    Ok(input)
}

pub(super) fn clean_agent(mut input: AgentInput, providers: &[Provider]) -> Result<AgentInput> {
    input.name = input.name.trim().to_owned();
    input.description = input.description.trim().to_owned();
    input.role = input.role.trim().to_lowercase();
    input.output_schema = input.output_schema.trim().to_owned();
    input.model_policy.provider = input.model_policy.provider.trim().to_owned();
    input.model_policy.model = input.model_policy.model.trim().to_owned();
    input.model_policy.fallbacks = dedup_trimmed(input.model_policy.fallbacks);
    input.permissions.filesystem.allowed_paths =
        trimmed(input.permissions.filesystem.allowed_paths);
    input.skill_ids = dedup_trimmed(input.skill_ids);
    input.excluded_skill_ids = dedup_trimmed(input.excluded_skill_ids);
    input
        .skill_ids
        .retain(|id| !input.excluded_skill_ids.contains(id));
    input.instruction_ids = dedup_trimmed(input.instruction_ids);
    input.excluded_instruction_ids = dedup_trimmed(input.excluded_instruction_ids);
    input
        .instruction_ids
        .retain(|id| !input.excluded_instruction_ids.contains(id));
    if input.name.is_empty() {
        return Err(Error::Validation("name_required"));
    }
    if input.role.is_empty() {
        return Err(Error::Validation("role_required"));
    }
    if input.model_policy.provider.is_empty() || input.model_policy.model.is_empty() {
        return Err(Error::Validation("model_required"));
    }
    if !providers::is_known_model_in(
        providers,
        &input.model_policy.provider,
        &input.model_policy.model,
    ) {
        return Err(Error::Validation("model_invalid"));
    }
    input.model_policy.effort = clean_agent_effort(
        providers,
        &input.model_policy.provider,
        &input.model_policy.model,
        input.model_policy.effort,
    )?;
    if input.model_policy.effort != ReasoningEffort::Default
        && let Some(meta) = providers::find_model(
            providers,
            &input.model_policy.provider,
            &input.model_policy.model,
        )
        && !meta.effort_models.is_empty()
    {
        input.model_policy.model = meta.id;
    }
    input
        .model_policy
        .fallbacks
        .retain(|m| m != &input.model_policy.model);
    if !input
        .model_policy
        .fallbacks
        .iter()
        .all(|m| providers::is_known_model_in(providers, &input.model_policy.provider, m))
    {
        return Err(Error::Validation("model_invalid"));
    }
    let limits = &input.limits;
    if limits.max_instances == 0
        || [
            limits.max_turns,
            limits.max_runtime_seconds,
            limits.max_tool_calls,
        ]
        .contains(&Some(0))
    {
        return Err(Error::Validation("limits_invalid"));
    }
    Ok(input)
}

fn clean_agent_effort(
    providers: &[Provider],
    provider_id: &str,
    model_id: &str,
    effort: ReasoningEffort,
) -> Result<ReasoningEffort> {
    if effort == ReasoningEffort::Default {
        return Ok(ReasoningEffort::Default);
    }
    if providers::is_local(provider_id) {
        return Err(Error::Validation("effort_invalid"));
    }
    let Some(meta) = providers::find_model(providers, provider_id, model_id) else {
        return Err(Error::Validation("effort_invalid"));
    };
    if !meta.supports_effort() {
        return Err(Error::Validation("effort_invalid"));
    }
    if meta.supported_efforts.contains(&effort) {
        return Ok(effort);
    }
    if effort == ReasoningEffort::Max && meta.supported_efforts.contains(&ReasoningEffort::XHigh) {
        return Ok(ReasoningEffort::XHigh);
    }
    if effort == ReasoningEffort::XHigh && meta.supported_efforts.contains(&ReasoningEffort::Max) {
        return Ok(ReasoningEffort::Max);
    }
    Err(Error::Validation("effort_invalid"))
}

pub(super) fn trimmed(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect()
}

pub(super) fn dedup_trimmed(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty() && seen.insert(e.clone()))
        .collect()
}

pub(super) fn clean_skill_overrides(overrides: ThreadSkillOverrides) -> ThreadSkillOverrides {
    let exclude = dedup_trimmed(overrides.exclude);
    let mut include = dedup_trimmed(overrides.include);
    include.retain(|id| !exclude.contains(id));
    ThreadSkillOverrides { include, exclude }
}

pub(super) fn clean_skill(mut input: SkillInput) -> Result<SkillInput> {
    use crate::skills::{
        MAX_SINGLE_SKILL_CHARS, MAX_SKILL_CATEGORY_CHARS, MAX_SKILL_DESCRIPTION_CHARS,
        MAX_SKILL_NAME_CHARS, MAX_SKILL_TAG_CHARS, MAX_SKILL_TAGS,
    };
    input.name = input.name.trim().to_owned();
    input.description = input
        .description
        .trim()
        .chars()
        .take(MAX_SKILL_DESCRIPTION_CHARS)
        .collect();
    input.category = input
        .category
        .trim()
        .chars()
        .take(MAX_SKILL_CATEGORY_CHARS)
        .collect();
    input.tags = dedup_trimmed(input.tags)
        .into_iter()
        .map(|t| t.chars().take(MAX_SKILL_TAG_CHARS).collect::<String>())
        .take(MAX_SKILL_TAGS)
        .collect();
    input.content = input
        .content
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    input.priority = input.priority.clamp(-100, 1000);

    if input.name.is_empty() {
        return Err(Error::Validation("skill_name_required"));
    }
    if input.name.chars().count() > MAX_SKILL_NAME_CHARS {
        return Err(Error::Validation("skill_name_too_long"));
    }
    if input.content.is_empty() {
        return Err(Error::Validation("skill_content_required"));
    }
    if input.content.chars().count() > MAX_SINGLE_SKILL_CHARS {
        return Err(Error::Validation("skill_content_too_long"));
    }
    if let SkillActivation::ByRole { roles } = &mut input.activation {
        *roles = dedup_trimmed(std::mem::take(roles));
        if roles.is_empty() {
            return Err(Error::Validation("skill_roles_required"));
        }
    }
    Ok(input)
}

pub(super) fn clean_skill_budget(config: SkillBudgetConfig) -> Result<SkillBudgetConfig> {
    if config.target_tokens_per_agent == 0
        || config.target_tokens_per_agent > 200_000
        || config.reference_context_tokens < 4_000
        || config.reference_context_tokens > 2_000_000
        || config.warning_threshold_percent == 0
        || config.warning_threshold_percent > 100
    {
        return Err(Error::Validation("skill_budget_invalid"));
    }
    Ok(config)
}

pub(crate) fn clean_thread_title(raw: &str) -> String {
    let plain = crate::run::logs::plain(raw);
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_THREAD_TITLE)
        .collect()
}

pub(super) fn clean_model_override(override_model: Option<String>) -> Result<Option<String>> {
    match override_model {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if crate::run::agent::safe_model(trimmed) {
                Ok(Some(trimmed.to_owned()))
            } else {
                Err(Error::Validation("model_required"))
            }
        }
    }
}

pub(super) fn slug(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out.to_owned()
    }
}
