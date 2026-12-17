//! Prompt estimates and assignment presentation shared by the two profile views.

use super::*;
use crate::skills::{PromptTokenBreakdown, format_tokens};
use crate::theme::px;
use gpui_kit::component::tooltip::Tooltip;

pub(super) fn assignment_label(name: &str, tokens: u32) -> String {
    format!("{name} ({} tok)", format_tokens(tokens))
}

pub(super) fn instructions_section(
    locale: Locale,
    hint: Option<SharedString>,
    assignments: Div,
    counter: Div,
    cx: &App,
) -> Div {
    theme::section(
        locale.text("instructions.title"),
        hint,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(counter)
            .child(assignments),
        cx,
    )
    .debug_selector(|| "agent-instructions".into())
}

pub(super) fn prompt_counter(
    locale: Locale,
    overhead: &PromptTokenBreakdown,
    reusable_tokens: u32,
    reference_context_tokens: u32,
    cx: &App,
) -> Div {
    let total = overhead.total_tokens.saturating_add(reusable_tokens);
    let reference = reference_context_tokens.max(1);
    let overflow = total > reference;
    let tone = if overflow {
        Tone::Danger
    } else {
        Tone::Neutral
    };
    let summary = locale.format(
        "instructions.overhead",
        &[
            ("runtime", &format_tokens(overhead.runtime_tokens)),
            ("base", &format_tokens(overhead.instructions_tokens)),
            ("instructions", &format_tokens(reusable_tokens)),
            ("skills", &format_tokens(overhead.skills_tokens)),
            ("total", &format_tokens(total)),
        ],
    );
    let fill = (total as f32 / reference as f32, theme::segment_color(0, cx));

    v_flex()
        .w_full()
        .gap(px(8.0))
        .debug_selector(|| "agent-prompt-counter".into())
        .child(
            div()
                .text_xs()
                .text_color(theme::surfaces(cx).muted)
                .child(summary),
        )
        .child(
            div().child(
                theme::badge(
                    tone,
                    format!(
                        "{} / {} tok",
                        format_tokens(total),
                        format_tokens(reference)
                    ),
                    cx,
                )
                .id("agent-prompt-reference")
                .tooltip(move |window, cx| {
                    Tooltip::new(locale.text("skills.budget.reference")).build(window, cx)
                }),
            ),
        )
        .child(
            theme::token_bar(&[fill], 7.0, overflow, cx)
                .debug_selector(|| "agent-prompt-counter-bar".into()),
        )
}

pub(super) fn skills_section(locale: Locale, skills: Div, cx: &mut Context<SaioApp>) -> Div {
    theme::card(cx)
        .w_full()
        .gap(px(12.0))
        .debug_selector(|| "agent-global-skills".into())
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    theme::subheading(locale.text("agents.skills"), cx)
                        .text_size(px(15.0))
                        .debug_selector(|| "agent-global-skills-heading".into()),
                )
                .child(
                    Button::new("agent-manage-skills")
                        .debug_selector(|| "agent-manage-skills".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::SKILLS)
                        .label(locale.text("agents.skills_manage").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| app.open_skills(cx))),
                ),
        )
        .child(skills)
}
