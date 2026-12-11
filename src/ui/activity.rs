//! Presentation-only summaries shared by conversations and workflow transcripts.

use crate::i18n::Locale;

pub(crate) const OUTPUT_MAX_HEIGHT: f32 = 320.0;

#[derive(Default)]
pub(crate) struct Summary {
    counts: [usize; 5],
    pub running: bool,
    pub failed: usize,
}

impl Summary {
    pub fn tool(&mut self, name: &str, running: bool, failed: bool) {
        let category = match name {
            "Read" => 0,
            "Glob" | "Grep" | "WebSearch" | "web_search" => 1,
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "apply_patch" | "file_change" => 2,
            "Bash" | "command" => 3,
            _ => 4,
        };
        self.counts[category] += 1;
        self.running |= running;
        self.failed += usize::from(failed);
    }

    pub fn live(&self, owner_active: bool, trailing: bool) -> bool {
        owner_active && (self.running || trailing)
    }

    pub fn label(&self, locale: Locale, live: bool) -> String {
        let mut parts = if live {
            vec![locale.text("activity.thinking").to_owned()]
        } else {
            ["read", "search", "edit", "command", "other"]
                .into_iter()
                .zip(self.counts)
                .filter(|(_, count)| *count > 0)
                .map(|(category, count)| count_label(locale, category, count))
                .collect::<Vec<_>>()
        };
        if parts.is_empty() {
            parts.push(locale.text("activity.reasoning").to_owned());
        }
        if self.failed > 0 {
            parts.push(count_label(locale, "failed", self.failed));
        }
        parts.join(" · ")
    }
}

fn count_label(locale: Locale, category: &str, count: usize) -> String {
    let number = if count == 1 { "one" } else { "many" };
    locale.format(
        &format!("activity.{category}.{number}"),
        &[("count", &count.to_string())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_count_calls_in_order_without_interpreting_commands() {
        let mut summary = Summary::default();
        for name in ["Read", "Read", "Glob", "Grep", "WebSearch", "web_search"] {
            summary.tool(name, false, false);
        }
        for name in [
            "Write",
            "Edit",
            "MultiEdit",
            "NotebookEdit",
            "apply_patch",
            "file_change",
        ] {
            summary.tool(name, false, false);
        }
        for name in [
            "Bash",
            "command",
            "mcp",
            "server.Read",
            "unknown",
            "todo_list",
        ] {
            summary.tool(name, false, false);
        }
        assert_eq!(summary.counts, [2, 4, 6, 2, 4]);
        assert_eq!(
            summary.label(Locale::English, false),
            "2 reads · 4 searches · 6 edits · 2 commands · 4 tools"
        );
    }

    #[test]
    fn live_groups_track_all_tools_but_terminal_owner_overrides_them() {
        let mut summary = Summary::default();
        summary.tool("Read", true, false);
        summary.tool("Bash", false, true);
        assert!(summary.live(true, false));
        assert!(!summary.live(false, true));
        assert_eq!(
            summary.label(Locale::English, true),
            "Thinking… · 1 failure"
        );
        assert_eq!(
            summary.label(Locale::English, false),
            "1 read · 1 command · 1 failure"
        );
        assert!(Summary::default().live(true, true));
        assert!(!Summary::default().live(true, false));
    }

    #[test]
    fn labels_are_localized_with_singular_plural_and_reasoning_fallback() {
        for (locale, read, reads, reasoning) in [
            (Locale::English, "1 read", "2 reads", "Reasoning"),
            (
                Locale::PortugueseBrazil,
                "1 leitura",
                "2 leituras",
                "Raciocínio",
            ),
            (Locale::Spanish, "1 lectura", "2 lecturas", "Razonamiento"),
        ] {
            let mut summary = Summary::default();
            assert_eq!(summary.label(locale, false), reasoning);
            summary.tool("Read", false, false);
            assert_eq!(summary.label(locale, false), read);
            summary.tool("Read", false, false);
            assert_eq!(summary.label(locale, false), reads);
        }
    }
}
