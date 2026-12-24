use crate::run::is_denied;

use super::validate::slug;
use super::*;

impl Store {
    // ---- Project settings --------------------------------------------------

    pub fn budget(&self) -> Result<Budget> {
        Ok(self.find(SETTINGS, BUDGET_ID)?.unwrap_or_default())
    }

    pub fn save_budget(&self, budget: &Budget) -> Result<()> {
        let valid = budget
            .max_cost_per_task
            .is_none_or(|usd| usd.is_finite() && usd > 0.0)
            && budget.max_agent_runs != Some(0)
            && budget.max_total_tokens != Some(0)
            && budget.max_runtime_minutes != Some(0)
            && (1..=100).contains(&budget.warning_threshold_percent)
            && budget.max_concurrency > 0
            && (1..=16).contains(&budget.max_concurrent_runs)
            && budget.max_plan_items > 0;
        if !valid {
            return Err(Error::Validation("budget_invalid"));
        }
        self.put(SETTINGS, BUDGET_ID, budget)
    }

    pub fn tool_policy(&self) -> Result<ToolPolicy> {
        Ok(self.find(SETTINGS, POLICY_ID)?.unwrap_or_default())
    }

    /// Validates and saves the policy. Returns what was saved: the policy with its new tools
    /// given ids.
    pub fn save_tool_policy(&self, policy: &ToolPolicy) -> Result<ToolPolicy> {
        let list = |entries: &[String], entry: fn(&str) -> bool| {
            let mut seen = std::collections::HashSet::new();
            entries.iter().all(|e| {
                e.trim() == e
                    && !e.is_empty()
                    && e.chars().count() <= MAX_ENTRY
                    && entry(e)
                    && seen.insert(e.as_str())
            })
        };
        let valid = list(&policy.allowlist, is_host)
            && list(&policy.denied_paths, |_| true)
            && list(&policy.denied_commands, |_| true)
            && list(&policy.inherit_env, is_env_name)
            && list(&policy.codex_features, |f| {
                f.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            });
        if !valid {
            return Err(Error::Validation("policy_invalid"));
        }
        if !is_remote(&policy.remote) {
            return Err(Error::Validation("remote_invalid"));
        }
        let mut policy = policy.clone();
        self.clean_tools(&mut policy)?;
        self.put(SETTINGS, POLICY_ID, &policy)?;
        Ok(policy)
    }

    /// Checks the tools of `policy` against its denied commands and each other, gives new
    /// ones an id, and cleans their global agent grants.
    fn clean_tools(&self, policy: &mut ToolPolicy) -> Result<()> {
        let mut names = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for tool in &mut policy.tools {
            tool.name = tool.name.trim().to_owned();
            tool.description = tool.description.trim().to_owned();
            tool.command = tool.command.trim().to_owned();
            tool.agent_ids = super::validate::dedup_trimmed(std::mem::take(&mut tool.agent_ids));
            if tool.name.is_empty() || tool.name.chars().count() > MAX_TOOL_NAME {
                return Err(Error::Validation("tool_name_required"));
            }
            if !names.insert(tool.name.to_lowercase()) {
                return Err(Error::Validation("tool_name_taken"));
            }
            if !Tool::command_ok(&tool.command) {
                return Err(Error::Validation("tool_command_invalid"));
            }
            // One space between words, so the prompt and the allow rule show the same text.
            tool.command = tool
                .command
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if is_denied(&tool.command, &policy.denied_commands) {
                return Err(Error::Validation("tool_command_denied"));
            }
            if tool.id.is_empty() {
                tool.id = self.new_id(&slug(&tool.name, "tool"))?;
            }
            if !ids.insert(tool.id.clone()) {
                return Err(Error::Validation("policy_invalid"));
            }
        }
        Ok(())
    }
}

/// A name such as `JAVA_HOME`: letters, digits and `_`, not starting with a digit.
fn is_env_name(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
}

/// A Git remote name such as `origin`: letters, digits, `-`, `_` and `.`, not starting with `-`
/// or `.`, so it can never read as an option or a relative path.
fn is_remote(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_ENTRY
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
