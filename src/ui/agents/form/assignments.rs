//! Reusable prompt content and token estimates for the current draft.

use super::*;
use crate::theme::px;

fn render_instruction_assignments(
    app: &SaioApp,
    items: crate::error::Result<Vec<crate::model::AgentInstruction>>,
    overhead_summary: String,
    overhead_bar: Div,
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let form = &app.agents_ui.form;
    let mut body = v_flex().w_full().gap(px(8.0));
    match items {
        Err(err) => body = body.child(theme::notice(Tone::Danger, error_text(locale, &err), cx)),
        Ok(items) => {
            for (idx, item) in items.into_iter().filter(|item| item.enabled).enumerate() {
                let inherited =
                    crate::skills::activation_matches_role(&item.activation, &form.role_name())
                        .is_some();
                let active = !form.excluded_instruction_ids.contains(&item.id)
                    && (inherited || form.instruction_ids.contains(&item.id));
                let stats =
                    crate::skills::skill_token_stats(&item.name, &item.description, &item.content);
                let label = format!(
                    "{} ({} tok)",
                    item.name,
                    crate::skills::format_tokens(stats.total_tokens)
                );
                let id = item.id;
                body = body.child(widgets::checkbox(
                    ("agent-instruction", idx),
                    label,
                    active,
                    cx.listener(move |app, checked: &bool, _, cx| {
                        let form = &mut app.agents_ui.form;
                        form.instruction_ids.retain(|entry| entry != &id);
                        form.excluded_instruction_ids.retain(|entry| entry != &id);
                        if *checked && !inherited {
                            form.instruction_ids.push(id.clone());
                        } else if !*checked && inherited {
                            form.excluded_instruction_ids.push(id.clone());
                        }
                        cx.notify();
                    }),
                ));
            }
        }
    }
    theme::section(
        locale.text("instructions.title").to_owned(),
        Some(locale.text("instructions.profile_hint").to_owned().into()),
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme::surfaces(cx).muted)
                    .child(overhead_summary),
            )
            .child(overhead_bar)
            .child(body),
        cx,
    )
}

pub(super) fn render_assignments(app: &SaioApp, cx: &mut Context<SaioApp>) -> (Div, Div) {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let items = app.instructions();
    let all_skills = app.skills().unwrap_or_default();
    let skill_budget = app.skill_budget();
    let draft_input = app.agents_ui.form.to_input();
    let draft_profile = crate::model::AgentProfile {
        id: "draft".into(),
        name: draft_input.name,
        description: draft_input.description,
        role: draft_input.role,
        version: 1,
        enabled: true,
        model_policy: draft_input.model_policy,
        instructions: draft_input.instructions,
        permissions: draft_input.permissions,
        limits: draft_input.limits,
        output_schema: draft_input.output_schema,
        skill_ids: draft_input.skill_ids,
        excluded_skill_ids: draft_input.excluded_skill_ids,
        instruction_ids: draft_input.instruction_ids,
        excluded_instruction_ids: draft_input.excluded_instruction_ids,
        updated_at: String::new(),
        versions: Vec::new(),
    };
    let draft_overhead = crate::skills::profile_prompt_overhead(&draft_profile, &all_skills, None);
    let reusable_tokens = crate::instructions::resolve_instructions(
        items.as_deref().unwrap_or_default(),
        &draft_profile,
        None,
    )
    .total_tokens;
    let target = skill_budget.target_tokens_per_agent.max(1);
    let bar_denom = (target.max(draft_overhead.skills_tokens) as f32).max(1.0);
    let form_segments: Vec<(f32, Hsla)> = draft_overhead
        .resolved
        .items
        .iter()
        .enumerate()
        .map(|(i, sk)| {
            (
                sk.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();
    let form_skill_tone = crate::skills::budget_tone(draft_overhead.skills_tokens, &skill_budget);

    let overhead_summary = locale.format(
        "instructions.overhead",
        &[
            (
                "base",
                &crate::skills::format_tokens(draft_overhead.instructions_tokens),
            ),
            (
                "skills",
                &crate::skills::format_tokens(draft_overhead.skills_tokens),
            ),
            (
                "instructions",
                &crate::skills::format_tokens(reusable_tokens),
            ),
            (
                "total",
                &crate::skills::format_tokens(
                    draft_overhead.total_tokens.saturating_add(reusable_tokens),
                ),
            ),
        ],
    );
    let overhead_bar = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(div().child(theme::badge(
            form_skill_tone,
            format!(
                "{} / {} tok",
                crate::skills::format_tokens(draft_overhead.skills_tokens),
                crate::skills::format_tokens(target)
            ),
            cx,
        )))
        .child(theme::token_bar(
            &form_segments,
            7.0,
            draft_overhead.skills_tokens > target,
            cx,
        ));
    let instructions_section =
        render_instruction_assignments(app, items, overhead_summary, overhead_bar, cx);

    let (inherited_skills, assignable_skills): (Vec<_>, Vec<_>) = all_skills
        .into_iter()
        .filter(|sk| sk.enabled)
        .partition(|sk| {
            crate::skills::activation_matches_role(&sk.activation, &draft_profile.role).is_some()
        });

    let skills_section = theme::section(
        locale.text("agents.skills").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("agent-form-manage-skills")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::SKILLS)
                            .label(locale.text("agents.skills_manage").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.open_skills(cx);
                            })),
                    ),
            )
            .when(
                inherited_skills.is_empty() && assignable_skills.is_empty(),
                |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("agents.skills_none_library").to_owned()),
                    )
                },
            )
            .when(!inherited_skills.is_empty(), |col| {
                col.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.secondary)
                                .child(locale.text("agents.skills_inherited").to_owned()),
                        )
                        .children(inherited_skills.into_iter().enumerate().map(|(idx, sk)| {
                            let is_excluded = draft_profile
                                .excluded_skill_ids
                                .iter()
                                .any(|id| id == &sk.id);
                            let stats = crate::skills::stats_for_skill(&sk);
                            let sid = sk.id.clone();
                            let label = format!(
                                "{} ({} tok)",
                                sk.name,
                                crate::skills::format_tokens(stats.total_tokens)
                            );
                            widgets::checkbox(
                                ("agent-skill-inherited", idx),
                                label,
                                !is_excluded,
                                cx.listener(move |app, checked: &bool, _, cx| {
                                    app.agents_ui.form.set_inherited_skill(&sid, *checked);
                                    cx.notify();
                                }),
                            )
                        })),
                )
            })
            .when(!assignable_skills.is_empty(), |col| {
                col.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.secondary)
                                .child(locale.text("agents.skills_assigned").to_owned()),
                        )
                        .children(assignable_skills.into_iter().enumerate().map(|(idx, sk)| {
                            let is_assigned = draft_profile.skill_ids.iter().any(|id| id == &sk.id);
                            let stats = crate::skills::stats_for_skill(&sk);
                            let sid = sk.id.clone();
                            let label = format!(
                                "{} ({} tok)",
                                sk.name,
                                crate::skills::format_tokens(stats.total_tokens)
                            );
                            widgets::checkbox(
                                ("agent-skill-assigned", idx),
                                label,
                                is_assigned,
                                cx.listener(move |app, checked: &bool, _, cx| {
                                    app.agents_ui.form.set_assigned_skill(&sid, *checked);
                                    cx.notify();
                                }),
                            )
                        })),
                )
            }),
        cx,
    );

    (instructions_section, skills_section)
}
