//! Deterministic local token estimator for skills and agent prompts.

use crate::model::{Skill, SkillBudgetConfig};
use crate::theme::Tone;

use super::SkillTokenStats;

/// Weight band for quick visual token feedback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillWeight {
    Light,
    Medium,
    Heavy,
    VeryHeavy,
}

impl SkillWeight {
    pub fn from_tokens(tokens: u32) -> Self {
        match tokens {
            0..=300 => Self::Light,
            301..=900 => Self::Medium,
            901..=2_000 => Self::Heavy,
            _ => Self::VeryHeavy,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Medium => "medium",
            Self::Heavy => "heavy",
            Self::VeryHeavy => "very_heavy",
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Light => Tone::Success,
            Self::Medium => Tone::Info,
            Self::Heavy => Tone::Warning,
            Self::VeryHeavy => Tone::Danger,
        }
    }
}

/// Zero-dependency, deterministic BPE-like token estimator calibrated for mixed prose, Markdown,
/// code identifiers, and accented/Unicode text.
///
/// Clearly presented in the UI as `~N tok` so operators get immediate visual intuition without
/// any external tokenizer crate or provider API call.
pub fn estimate_tokens(text: &str) -> u32 {
    if text.trim().is_empty() {
        return 0;
    }

    let mut total: u32 = 0;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\n' {
            // Consecutive newlines usually merge into one token; single newlines add slight overhead.
            let mut nl = 1u32;
            while matches!(chars.peek(), Some('\n' | '\r')) {
                chars.next();
                nl += 1;
            }
            if nl >= 2 {
                total = total.saturating_add(1);
            }
            continue;
        }
        if c.is_whitespace() {
            while chars
                .peek()
                .is_some_and(|next| next.is_whitespace() && *next != '\n')
            {
                chars.next();
            }
            continue;
        }

        if c.is_ascii_alphabetic() {
            let mut len = 1usize;
            let mut camel_breaks = 0u32;
            let mut prev_lower = c.is_ascii_lowercase();
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() {
                    chars.next();
                    len += 1;
                    if prev_lower && next.is_ascii_uppercase() {
                        camel_breaks += 1;
                    }
                    prev_lower = next.is_ascii_lowercase();
                } else {
                    break;
                }
            }
            // Typical English/PT/ES words <= 7 chars are ~1 token; longer words & camelCase split.
            let base = if len <= 7 { 1 } else { len.div_ceil(4) as u32 };
            total = total.saturating_add(base.max(1 + camel_breaks));
            continue;
        }

        if c.is_ascii_digit() {
            let mut len = 1usize;
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
                len += 1;
            }
            // BPE groups up to 3 digits per token.
            total = total.saturating_add(len.div_ceil(3) as u32);
            continue;
        }

        if c.is_ascii_punctuation() {
            // Group short runs of repeated punctuation (e.g. `---`, `::`, `->`, `**`).
            let mut run = 1usize;
            while chars.peek().is_some_and(|next| next.is_ascii_punctuation()) && run < 3 {
                chars.next();
                run += 1;
            }
            total = total.saturating_add(1);
            continue;
        }

        // Non-ASCII: accented Latin words vs CJK/emoji.
        if is_cjk_or_symbol(c) {
            // CJK characters / emojis average ~1–2 BPE tokens each.
            total = total.saturating_add(1);
        } else {
            // Accented Latin / Cyrillic / Greek word segments (~3 chars per token).
            let mut len = 1usize;
            while chars.peek().is_some_and(|next| {
                !next.is_whitespace() && !next.is_ascii_punctuation() && !is_cjk_or_symbol(*next)
            }) {
                chars.next();
                len += 1;
            }
            total = total.saturating_add(len.div_ceil(3) as u32);
        }
    }

    total.max(1)
}

fn is_cjk_or_symbol(c: char) -> bool {
    let u = c as u32;
    matches!(
        u,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF | 0x1F300..=0x1FAFF
    )
}

/// Computes body, wrapper, total tokens, char/line counts, and weight tier for a skill's fields.
pub fn skill_token_stats(name: &str, description: &str, content: &str) -> SkillTokenStats {
    let trimmed_body = content.trim();
    let body_tokens = estimate_tokens(trimmed_body);
    let mut header = format!("## {}\n", name.trim());
    if !description.trim().is_empty() {
        header.push_str(description.trim());
        header.push('\n');
    }
    let wrapper_tokens = if trimmed_body.is_empty() && name.trim().is_empty() {
        0
    } else {
        estimate_tokens(&header).saturating_add(2)
    };
    let total_tokens = body_tokens.saturating_add(wrapper_tokens);
    let chars = content.chars().count();
    let lines = if content.is_empty() {
        0
    } else {
        content.lines().count()
    };
    SkillTokenStats {
        body_tokens,
        wrapper_tokens,
        total_tokens,
        chars,
        lines,
        weight: SkillWeight::from_tokens(total_tokens),
    }
}

pub fn stats_for_skill(skill: &Skill) -> SkillTokenStats {
    skill_token_stats(&skill.name, &skill.description, &skill.content)
}

/// Formats an estimated token count compactly (e.g. `~340`, `~1.4k`).
pub fn format_tokens(tokens: u32) -> String {
    if tokens >= 10_000 {
        format!("~{:.0}k", f64::from(tokens) / 1000.0)
    } else if tokens >= 1_000 {
        format!("~{:.1}k", f64::from(tokens) / 1000.0)
    } else {
        format!("~{tokens}")
    }
}

/// Evaluates the semantic tone for a total token count against `budget`.
pub fn budget_tone(tokens: u32, budget: &SkillBudgetConfig) -> Tone {
    let target = budget.target_tokens_per_agent.max(1);
    let warn_at =
        ((u64::from(target) * u64::from(budget.warning_threshold_percent.min(100))) / 100) as u32;
    if tokens > target {
        Tone::Danger
    } else if tokens >= warn_at && tokens > 0 {
        Tone::Warning
    } else if tokens > 0 {
        Tone::Info
    } else {
        Tone::Neutral
    }
}

/// Computes percentage share of a reference budget or context window (0.0..=100.0+ unclamped).
pub fn percent_of(tokens: u32, reference: u32) -> f64 {
    if reference == 0 {
        return 0.0;
    }
    (f64::from(tokens) / f64::from(reference)) * 100.0
}
