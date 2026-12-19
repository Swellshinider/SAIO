use crate::run::session::default_redactor;

use super::*;

pub const MIN_AUTOMATION_INTERVAL_MINUTES: u32 = 1;
pub const MAX_AUTOMATION_INTERVAL_MINUTES: u32 = 1440;
pub const MAX_PICKER_PROMPT_CHARS: usize = 2000;
pub const MAX_AUTOMATION_LOG_ENTRIES: usize = 20;
pub const MAX_AUTOMATION_REASON_CHARS: usize = 512;
const MAX_AUTOMATION_TITLE_CHARS: usize = 200;
const MAX_AUTOMATION_OUTCOME_CHARS: usize = 64;

fn clean_multiline(raw: &str, max_chars: usize) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let stripped: String = normalized
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect();
    let trimmed = stripped.trim();
    let redacted = default_redactor().text(trimmed);
    redacted.chars().take(max_chars).collect()
}

fn clean_single_line(raw: &str, max_chars: usize) -> String {
    let redacted = default_redactor().text(raw);
    let plain = crate::run::git::one_line(&redacted, max_chars);
    plain.chars().take(max_chars).collect()
}

fn clean_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

impl Store {
    /// Returns the project's automation configuration, or sensible defaults if unset.
    pub fn automation_config(&self) -> Result<AutomationConfig> {
        Ok(self.find(AUTOMATION, AUTOMATION_ID)?.unwrap_or_default())
    }

    /// Validates, clamps, sanitizes, and stores the project's automation configuration.
    pub fn save_automation_config(&self, config: &AutomationConfig) -> Result<AutomationConfig> {
        let mut cleaned = config.clone();
        cleaned.workflow_id = clean_id(&cleaned.workflow_id);
        cleaned.interval_minutes = cleaned.interval_minutes.clamp(
            MIN_AUTOMATION_INTERVAL_MINUTES,
            MAX_AUTOMATION_INTERVAL_MINUTES,
        );
        cleaned.picker_profile_id = cleaned
            .picker_profile_id
            .as_deref()
            .map(clean_id)
            .filter(|id| !id.is_empty());
        cleaned.picker_prompt = clean_multiline(&cleaned.picker_prompt, MAX_PICKER_PROMPT_CHARS);
        self.put(AUTOMATION, AUTOMATION_ID, &cleaned)?;
        Ok(cleaned)
    }

    /// Returns up to `MAX_AUTOMATION_LOG_ENTRIES` recent automation log entries (newest first).
    pub fn automation_logs(&self) -> Result<Vec<AutomationLogEntry>> {
        Ok(self
            .find(AUTOMATION_LOG, AUTOMATION_ID)?
            .unwrap_or_default())
    }

    /// Prepends an automation log entry (sanitized and redacted), keeping at most 20 newest entries.
    pub fn append_automation_log(&self, mut entry: AutomationLogEntry) -> Result<()> {
        entry.at = clean_id(&entry.at);
        entry.task_id = entry
            .task_id
            .as_deref()
            .map(clean_id)
            .filter(|id| !id.is_empty());
        entry.task_title = entry
            .task_title
            .as_deref()
            .map(|t| clean_single_line(t, MAX_AUTOMATION_TITLE_CHARS))
            .filter(|t| !t.is_empty());
        entry.reason = clean_single_line(&entry.reason, MAX_AUTOMATION_REASON_CHARS);
        entry.outcome = clean_single_line(&entry.outcome, MAX_AUTOMATION_OUTCOME_CHARS);
        self.atomic(|store| {
            let mut logs: Vec<AutomationLogEntry> = store
                .find(AUTOMATION_LOG, AUTOMATION_ID)?
                .unwrap_or_default();
            logs.insert(0, entry);
            logs.truncate(MAX_AUTOMATION_LOG_ENTRIES);
            store.put(AUTOMATION_LOG, AUTOMATION_ID, &logs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    fn test_store(label: &str) -> (Scratch, Store) {
        let dir = Scratch::new(label);
        let store = Store::open(&dir.0.join("saio.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn automation_config_defaults_and_sanitizes_bounds() {
        let (_dir, store) = test_store("auto-cfg");
        assert_eq!(
            store.automation_config().unwrap(),
            AutomationConfig::default()
        );

        let too_low = AutomationConfig {
            enabled: true,
            workflow_id: "  wf-auto\x00\n ".into(),
            interval_minutes: 0,
            chain_on_success: false,
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some("   ".into()),
            picker_prompt: format!(
                "  Pick bugs first\r\napi_key=secret123456\x07 {}",
                "a".repeat(2500)
            ),
            mark_task_done_on_success: false,
            pause_on_failure: false,
        };
        let saved = store.save_automation_config(&too_low).unwrap();
        assert!(saved.enabled);
        assert_eq!(saved.workflow_id, "wf-auto");
        assert_eq!(saved.interval_minutes, MIN_AUTOMATION_INTERVAL_MINUTES);
        assert_eq!(saved.picker_profile_id, None);
        assert!(!saved.picker_prompt.contains("secret123456"));
        assert!(saved.picker_prompt.contains("[redacted]"));
        assert!(!saved.picker_prompt.contains('\x07'));
        assert!(!saved.picker_prompt.contains('\r'));
        assert_eq!(saved.picker_prompt.chars().count(), MAX_PICKER_PROMPT_CHARS);
        assert_eq!(store.automation_config().unwrap(), saved);

        let too_high = AutomationConfig {
            interval_minutes: 99_999,
            picker_profile_id: Some(" agent-1 ".into()),
            ..AutomationConfig::default()
        };
        let saved = store.save_automation_config(&too_high).unwrap();
        assert_eq!(saved.interval_minutes, MAX_AUTOMATION_INTERVAL_MINUTES);
        assert_eq!(saved.picker_profile_id.as_deref(), Some("agent-1"));
    }

    #[test]
    fn automation_logs_cap_at_twenty_newest_and_redact_reason() {
        let (_dir, store) = test_store("auto-log");
        assert!(store.automation_logs().unwrap().is_empty());

        for i in 0..25 {
            store
                .append_automation_log(AutomationLogEntry {
                    at: format!("2026-01-01T00:00:{i:02}Z"),
                    mode: TaskPickerMode::Priority,
                    task_id: Some(format!("t-{i}")),
                    task_title: Some(format!("Task {i}\nwith newline")),
                    reason: format!(
                        "picked #{i} token=ghp_abcdefghijklmnopqrstuvwxyz0123 {}",
                        "x".repeat(600)
                    ),
                    outcome: "started".into(),
                })
                .unwrap();
        }

        let logs = store.automation_logs().unwrap();
        assert_eq!(logs.len(), MAX_AUTOMATION_LOG_ENTRIES);
        // Newest entry first (24 down to 5).
        assert_eq!(logs[0].task_id.as_deref(), Some("t-24"));
        assert_eq!(logs[19].task_id.as_deref(), Some("t-5"));
        assert!(
            !logs[0]
                .reason
                .contains("ghp_abcdefghijklmnopqrstuvwxyz0123")
        );
        assert!(logs[0].reason.contains("[redacted]"));
        assert!(logs[0].reason.chars().count() <= MAX_AUTOMATION_REASON_CHARS);
        assert_eq!(logs[0].task_title.as_deref(), Some("Task 24 with newline"));
    }
}
