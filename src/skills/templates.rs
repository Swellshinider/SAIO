//! Optional built-in starter templates browsable from the Skills screen.

use crate::i18n::Locale;
use crate::model::{SkillActivation, SkillInput};

use super::{SkillTemplate, skill_token_stats};

/// Built-in starter templates browsable from the Skills screen (never auto-inserted).
pub fn starter_templates(locale: Locale) -> Vec<SkillTemplate> {
    let make = |id: &'static str,
                key_prefix: &str,
                category_key: &str,
                tags: &[&str],
                activation: SkillActivation,
                priority: i32| {
        let name = locale
            .text(&format!("skills.tpl.{key_prefix}.name"))
            .to_owned();
        let description = locale
            .text(&format!("skills.tpl.{key_prefix}.desc"))
            .to_owned();
        let content = locale
            .text(&format!("skills.tpl.{key_prefix}.content"))
            .to_owned();
        let category = locale.text(category_key).to_owned();
        let stats = skill_token_stats(&name, &description, &content);
        SkillTemplate {
            id,
            input: SkillInput {
                name,
                description,
                category,
                tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                content,
                activation,
                priority,
            },
            stats,
        }
    };

    vec![
        make(
            "minimal-diffs",
            "minimal_diffs",
            "skills.cat.engineering",
            &["diffs", "clean-code"],
            SkillActivation::Global,
            10,
        ),
        make(
            "security-review",
            "security_review",
            "skills.cat.review",
            &["security", "audit"],
            SkillActivation::ByRole {
                roles: vec!["reviewer".into(), "review_synthesizer".into()],
            },
            20,
        ),
        make(
            "structured-plan",
            "structured_plan",
            "skills.cat.planning",
            &["architecture", "planning"],
            SkillActivation::ByRole {
                roles: vec!["planner".into()],
            },
            20,
        ),
        make(
            "focused-tests",
            "focused_tests",
            "skills.cat.testing",
            &["tests", "verification"],
            SkillActivation::Assigned,
            30,
        ),
        make(
            "concise-comms",
            "concise_comms",
            "skills.cat.style",
            &["communication", "clarity"],
            SkillActivation::Assigned,
            40,
        ),
    ]
}
