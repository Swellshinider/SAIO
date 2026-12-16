//! Reusable prompt content and token estimates for the current draft.

use super::*;
use crate::theme::px;
use crate::ui::agents::prompt_content::{
    assignment_label, instructions_section, prompt_counter, skills_section,
};

fn render_instruction_assignments(
    app: &SaioApp,
    items: crate::error::Result<Vec<crate::model::AgentInstruction>>,
    counter: Div,
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let form = &app.agents_ui.form;
    let mut body = v_flex().w_full().gap(px(8.0));
    match items {
        Err(err) => body = body.child(theme::notice(Tone::Danger, error_text(locale, &err), cx)),
        Ok(items) => {
            let role = form.role_name();
            for (idx, item) in items.into_iter().filter(|item| item.enabled).enumerate() {
                let inherited =
                    crate::skills::activation_matches_role(&item.activation, &role).is_some();
                let active = !form.excluded_instruction_ids.contains(&item.id)
                    && (inherited || form.instruction_ids.contains(&item.id));
                let stats =
                    crate::skills::skill_token_stats(&item.name, &item.description, &item.content);
                let label = assignment_label(&item.name, stats.total_tokens);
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
    instructions_section(
        locale,
        Some(locale.text("instructions.profile_hint").to_owned().into()),
        body,
        counter,
        cx,
    )
}

pub(super) fn render_assignments(app: &SaioApp, cx: &mut Context<SaioApp>) -> (Div, Div) {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let items = app.instructions();
    let all_skills = app.skills().unwrap_or_default();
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
    let counter = prompt_counter(
        locale,
        &draft_overhead,
        reusable_tokens,
        app.skill_budget().reference_context_tokens,
        cx,
    );
    let instructions_section = render_instruction_assignments(app, items, counter, cx);

    let (inherited_skills, assignable_skills): (Vec<_>, Vec<_>) = all_skills
        .into_iter()
        .filter(|sk| sk.enabled)
        .partition(|sk| {
            crate::skills::activation_matches_role(&sk.activation, &draft_profile.role).is_some()
        });

    let skills_section = skills_section(
        locale,
        v_flex()
            .w_full()
            .gap(px(12.0))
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
                            let label = assignment_label(&sk.name, stats.total_tokens);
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
                            let label = assignment_label(&sk.name, stats.total_tokens);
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
