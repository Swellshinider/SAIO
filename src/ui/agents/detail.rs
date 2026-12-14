//! The read-only agent detail with its version history.

use super::*;
use crate::theme::px;

pub(super) fn render_detail(
    app: &mut SaioApp,
    index: usize,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };

    let agent = match ws.store.agent(id) {
        Ok(agent) => agent,
        Err(e) => {
            let r_back = root.clone();
            return theme::page(
                locale.text("settings.agents").to_owned(),
                None,
                None,
                v_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(
                        Button::new("agent-missing-back")
                            .ghost()
                            .small()
                            .icon(theme::icon::ARROW_LEFT)
                            .label(locale.text("common.back").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_back) {
                                    app.projects[i].screens.agents.view = View::List;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(theme::notice(Tone::Danger, error_text(locale, &e), cx)),
                cx,
            )
            .into_any_element();
        }
    };

    let providers = app.providers().unwrap_or_default();
    let tools = ws.store.tool_policy().map(|p| p.tools).unwrap_or_default();

    let subtitle = format!(
        "{} · v{} · {}",
        role_label(locale, &agent.role),
        agent.version,
        locale.format(
            "agents.updated",
            &[("date", &short_date(&agent.updated_at))]
        )
    );

    let r_back = root.clone();
    let r_toggle = root.clone();
    let r_dup = root.clone();
    let r_edit = root.clone();
    let agent_toggle_id = agent.id.clone();
    let next_enabled = !agent.enabled;
    let agent_for_dup = agent.clone();
    let agent_for_edit = agent.clone();

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("agent-toggle")
                .secondary()
                .small()
                .label(
                    locale
                        .text(if agent.enabled {
                            "agents.disable"
                        } else {
                            "agents.enable"
                        })
                        .to_owned(),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let Some(i) = app.entry_index(&r_toggle) else {
                        return;
                    };
                    let ProjectEntry {
                        mode: Mode::Project(ws),
                        ..
                    } = &app.projects[i]
                    else {
                        return;
                    };
                    match ws.store.set_agent_enabled(&agent_toggle_id, next_enabled) {
                        Ok(_) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.projects[i].screens.threads.refresh();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("agent-duplicate")
                .secondary()
                .small()
                .icon(theme::icon::COPY)
                .label(locale.text("agents.duplicate").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_dup) {
                        let mut input = AgentInput::from_profile(&agent_for_dup);
                        input.name = copy_name(app.locale, &agent_for_dup.name);
                        app.projects[i].screens.agents.form = Form::from_input(&input);
                        app.projects[i].screens.agents.view = View::Form(None);
                        app.projects[i].screens.agents.inputs = None;
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("agent-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_edit) {
                        app.projects[i].screens.agents.form =
                            Form::from_input(&AgentInput::from_profile(&agent_for_edit));
                        app.projects[i].screens.agents.view =
                            View::Form(Some(agent_for_edit.id.clone()));
                        app.projects[i].screens.agents.inputs = None;
                        cx.notify();
                    }
                })),
        )
        .into_any_element();

    let viewport_w = theme::viewport_width(window, cx);
    let wide = viewport_w >= SPLIT_WIDTH;
    let none = locale.text("common.none");
    let perms = &agent.permissions;
    let fs = &perms.filesystem;

    let identity_card = theme::section(
        locale.text("agents.identity").to_owned(),
        None,
        theme::kv_grid(
            &[
                (locale.text("agents.name"), agent.name.clone()),
                (locale.text("agents.role"), role_label(locale, &agent.role)),
                (
                    locale.text("agents.description"),
                    or_none(locale, &agent.description),
                ),
            ],
            cx,
        ),
        cx,
    );

    let model_card = theme::section(
        locale.text("agents.model_policy").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.provider"),
                    provider_name(&providers, &agent.model_policy.provider),
                ),
                (
                    locale.text("agents.model"),
                    agent.model_policy.model.clone(),
                ),
                (
                    locale.text("agents.fallbacks"),
                    or_none(locale, &agent.model_policy.fallbacks.join(", ")),
                ),
            ],
            cx,
        ),
        cx,
    );

    let perms_card = theme::section(
        locale.text("agents.permissions").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.filesystem"),
                    granted(
                        &[
                            (fs.read, locale.text("agents.read")),
                            (fs.write, locale.text("agents.write")),
                            (fs.delete, locale.text("agents.delete")),
                        ],
                        none,
                    ),
                ),
                (
                    locale.text("agents.paths"),
                    or_none(locale, &fs.allowed_paths.join(", ")),
                ),
                (
                    locale.text("agents.shell"),
                    locale
                        .text(if perms.shell_execute {
                            "agents.allowed"
                        } else {
                            "agents.denied"
                        })
                        .to_owned(),
                ),
                (
                    locale.text("agents.tools"),
                    tool_names(locale, perms, &tools),
                ),
                (
                    locale.text("agents.git"),
                    granted(
                        &[
                            (perms.git.read, locale.text("agents.read")),
                            (perms.git.commit, locale.text("agents.commit")),
                            (perms.git.push, locale.text("agents.push")),
                            (perms.git.pull_request, locale.text("agents.pull_request")),
                        ],
                        none,
                    ),
                ),
                (
                    locale.text("agents.network"),
                    locale
                        .text(&format!("network.{}", perms.network.key()))
                        .to_owned(),
                ),
                (
                    locale.text("agents.secrets"),
                    locale
                        .text(&format!("agents.secrets.{}", perms.secrets.key()))
                        .to_owned(),
                ),
                (
                    locale.text("agents.can_ask"),
                    locale
                        .text(if perms.can_ask {
                            "agents.allowed"
                        } else {
                            "agents.denied"
                        })
                        .to_owned(),
                ),
            ],
            cx,
        ),
        cx,
    );

    let seconds = agent.limits.max_runtime_seconds.to_string();
    let limits_card = theme::section(
        locale.text("agents.limits").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.max_turns"),
                    agent.limits.max_turns.to_string(),
                ),
                (
                    locale.text("agents.max_runtime"),
                    locale.format("agents.seconds", &[("count", &seconds)]),
                ),
                (
                    locale.text("agents.max_tool_calls"),
                    agent.limits.max_tool_calls.to_string(),
                ),
                (
                    locale.text("agents.max_instances"),
                    agent.limits.max_instances.to_string(),
                ),
            ],
            cx,
        ),
        cx,
    );

    let instructions_card = theme::section(
        locale.text("agents.instructions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(theme::kv_grid(
                &[(
                    locale.text("agents.preset"),
                    agent.instructions.preset.clone(),
                )],
                cx,
            ))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("agents.custom_instructions").to_owned()),
                    )
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .text_sm()
                            .text_color(s.text)
                            .child(or_none(
                                locale,
                                agent.instructions.custom.as_deref().unwrap_or_default(),
                            )),
                    ),
            ),
        cx,
    );

    let all_skills = app.skills().unwrap_or_default();
    let skill_budget = app.skill_budget();
    let overhead = crate::skills::profile_prompt_overhead(&agent, &all_skills, None);
    let resolved_instructions = crate::instructions::resolve_instructions(
        &app.instructions().unwrap_or_default(),
        &agent,
        None,
    );
    let target = skill_budget.target_tokens_per_agent.max(1);
    let bar_denom = (target.max(overhead.skills_tokens) as f32).max(1.0);
    let skill_segments: Vec<(f32, Hsla)> = overhead
        .resolved
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();
    let skill_tone = crate::skills::budget_tone(overhead.skills_tokens, &skill_budget);

    let skills_card = theme::section(
        locale.text("agents.skills").to_owned(),
        Some(
            locale
                .format(
                    "instructions.overhead",
                    &[
                        (
                            "base",
                            &crate::skills::format_tokens(overhead.instructions_tokens),
                        ),
                        (
                            "skills",
                            &crate::skills::format_tokens(overhead.skills_tokens),
                        ),
                        (
                            "instructions",
                            &crate::skills::format_tokens(resolved_instructions.total_tokens),
                        ),
                        (
                            "total",
                            &crate::skills::format_tokens(
                                overhead
                                    .total_tokens
                                    .saturating_add(resolved_instructions.total_tokens),
                            ),
                        ),
                    ],
                )
                .into(),
        ),
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(theme::badge(
                        skill_tone,
                        format!(
                            "{} / {} tok",
                            crate::skills::format_tokens(overhead.skills_tokens),
                            crate::skills::format_tokens(target)
                        ),
                        cx,
                    ))
                    .child(
                        Button::new("agent-detail-manage-skills")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::SKILLS)
                            .label(locale.text("agents.skills_manage").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.open_skills(cx);
                            })),
                    ),
            )
            .child(theme::token_bar(
                &skill_segments,
                7.0,
                overhead.skills_tokens > target,
                cx,
            ))
            .when(overhead.resolved.items.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("agents.skills_none_active").to_owned()),
                )
            })
            .when(!overhead.resolved.items.is_empty(), |col| {
                col.child(v_flex().w_full().gap(px(4.0)).children(
                    overhead.resolved.items.iter().enumerate().map(|(i, sk)| {
                        h_flex()
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(theme::segment_color(i, cx))
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(s.text)
                                            .truncate()
                                            .child(sk.name.clone()),
                                    )
                                    .child(theme::chip(
                                        locale
                                            .text(&format!("skills.source.{}", sk.source.key()))
                                            .to_owned(),
                                        cx,
                                    )),
                            )
                            .child(theme::mono_chip(
                                format!(
                                    "{} tok",
                                    crate::skills::format_tokens(sk.estimated_tokens)
                                ),
                                cx,
                            ))
                    }),
                ))
            }),
        cx,
    );

    let schema_card = theme::section(
        locale.text("agents.output_schema").to_owned(),
        None,
        div()
            .p(px(10.0))
            .rounded(px(6.0))
            .bg(s.elevated)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.secondary)
            .child(or_none(locale, &agent.output_schema)),
        cx,
    );

    let versions_card = theme::section(
        locale.text("agents.versions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(4.0))
            .children(agent.versions.iter().rev().enumerate().map(|(i, v)| {
                h_flex()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(if i % 2 == 0 {
                        s.elevated
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .items_center()
                    .gap(px(14.0))
                    .child(theme::mono_chip(format!("v{}", v.version), cx))
                    .child(
                        div()
                            .w(px(120.0))
                            .text_xs()
                            .text_color(s.muted)
                            .child(short_date(&v.created_at)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(s.secondary)
                            .truncate()
                            .child(v.actor.clone()),
                    )
                    .child(
                        div().text_xs().text_color(s.text).child(
                            locale
                                .text(&format!("agents.change.{}", v.change.key()))
                                .to_owned(),
                        ),
                    )
            })),
        cx,
    );

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("agent-detail-back")
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(locale.text("common.back").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_back) {
                                app.projects[i].screens.agents.view = View::List;
                                cx.notify();
                            }
                        })),
                )
                .child(enabled_badge(locale, agent.enabled, cx)),
        )
        .child(two_columns(
            wide,
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(identity_card)
                .child(model_card),
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(perms_card)
                .child(limits_card),
        ))
        .child(instructions_card)
        .child(skills_card)
        .child(crate::ui::instructions::resolved_card(
            &resolved_instructions,
            locale,
            cx,
        ))
        .child(two_columns(wide, schema_card, versions_card));

    theme::page(
        agent.name.clone(),
        Some(subtitle.into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}
