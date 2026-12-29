//! The read-only agent detail with its version history.

use super::prompt_content::{
    assignment_label, instructions_section, prompt_counter, skills_section,
};
use super::*;
use crate::model::AgentProfile;
use crate::skills::ResolvedSkills;
use crate::theme::px;
use gpui_kit::component::Icon;

pub(super) fn render_detail(
    app: &mut SaioApp,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let agent = match app.agent(id) {
        Ok(agent) => agent,
        Err(e) => {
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
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.agents_ui.view = View::List;
                                cx.notify();
                            })),
                    )
                    .child(theme::notice(Tone::Danger, error_text(locale, &e), cx)),
                cx,
            )
            .into_any_element();
        }
    };

    let providers = app.providers().unwrap_or_default();

    let subtitle = format!(
        "{} · v{} · {}",
        role_label(locale, &agent.role),
        agent.version,
        locale.format(
            "agents.updated",
            &[("date", &short_date(&agent.updated_at))]
        )
    );

    let agent_toggle_id = agent.id.clone();
    let next_enabled = !agent.enabled;
    let agent_for_dup = agent.clone();
    let agent_for_edit = agent.clone();
    let agent_del_id = agent.id.clone();
    let agent_del_name = agent.name.clone();
    let danger = theme::tone_colors(Tone::Danger, cx).fg;

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("agent-delete")
                .debug_selector(|| "agent-delete".into())
                .ghost()
                .small()
                .icon(Icon::new(theme::icon::TRASH).text_color(danger))
                .tooltip(locale.text("common.delete").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.agents_ui.confirm_delete =
                        Some((agent_del_id.clone(), agent_del_name.clone()));
                    cx.notify();
                })),
        )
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
                    let res = match &app.app_store {
                        Some(store) => store.set_agent_enabled(&agent_toggle_id, next_enabled),
                        None => Err(Error::Validation("app_db_unavailable")),
                    };
                    match res {
                        Ok(_) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.global_config_changed();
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
                    let mut input = AgentInput::from_profile(&agent_for_dup);
                    input.name = copy_name(app.locale, &agent_for_dup.name);
                    let list = app.providers().unwrap_or_default();
                    app.agents_ui.form = Form::from_input_in(&input, &list);
                    app.agents_ui.view = View::Form(None);
                    app.agents_ui.inputs = None;
                    cx.notify();
                })),
        )
        .child(
            Button::new("agent-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let list = app.providers().unwrap_or_default();
                    app.agents_ui.form =
                        Form::from_input_in(&AgentInput::from_profile(&agent_for_edit), &list);
                    app.agents_ui.view = View::Form(Some(agent_for_edit.id.clone()));
                    app.agents_ui.inputs = None;
                    cx.notify();
                })),
        )
        .into_any_element();

    let viewport_w = theme::viewport_width(window, cx);
    let wide = viewport_w >= SPLIT_WIDTH;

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
    )
    .debug_selector(|| "agent-identity".into());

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
                    locale.text("agents.effort"),
                    effort_label(locale, agent.model_policy.effort),
                ),
                (
                    locale.text("agents.fallbacks"),
                    or_none(locale, &agent.model_policy.fallbacks.join(", ")),
                ),
            ],
            cx,
        ),
        cx,
    )
    .debug_selector(|| "agent-model-policy".into());

    let permissions_card = render_permissions(&agent, locale, cx);
    let custom_instructions = theme::section(
        locale.text("agents.custom_instructions"),
        None,
        div()
            .p(px(10.0))
            .rounded(px(6.0))
            .bg(s.elevated)
            .text_sm()
            .text_color(s.text)
            .whitespace_normal()
            .child(or_none(
                locale,
                &agent.instructions.editable_text(&agent.role),
            )),
        cx,
    )
    .debug_selector(|| "agent-custom-instructions".into());

    let overhead =
        crate::skills::profile_prompt_overhead(&agent, &app.skills().unwrap_or_default(), None);
    let resolved_instructions = crate::instructions::resolve_instructions(
        &app.instructions().unwrap_or_default(),
        &agent,
        None,
    );
    let counter = prompt_counter(
        locale,
        &overhead,
        resolved_instructions.total_tokens,
        app.skill_budget().reference_context_tokens,
        cx,
    );
    let instructions = resolved_assignments(
        &resolved_instructions,
        locale,
        "instructions.none_active",
        cx,
    )
    .when(resolved_instructions.omitted_count > 0, |body| {
        body.child(theme::notice(
            Tone::Warning,
            locale.format(
                "instructions.omitted",
                &[("count", &resolved_instructions.omitted_count.to_string())],
            ),
            cx,
        ))
    });
    let instructions_card = instructions_section(locale, None, instructions, counter, cx);
    let skills_card = skills_section(
        locale,
        resolved_assignments(&overhead.resolved, locale, "agents.skills_none_active", cx),
        cx,
    );
    let schema_card = schema_section(
        locale,
        &agent.output_schema,
        div()
            .p(px(10.0))
            .rounded(px(6.0))
            .bg(s.elevated)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.secondary)
            .child(schema_label(locale, &agent.output_schema)),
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
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.agents_ui.view = View::List;
                            cx.notify();
                        })),
                )
                .child(enabled_badge(locale, agent.enabled, cx)),
        )
        .child(two_columns(wide, identity_card, model_card))
        .child(permissions_card)
        .child(custom_instructions)
        .child(instructions_card)
        .child(skills_card)
        .child(schema_card)
        .child(versions_card);

    theme::page(
        agent.name.clone(),
        Some(subtitle.into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}

fn resolved_assignments(
    resolved: &ResolvedSkills,
    locale: Locale,
    empty_key: &'static str,
    cx: &App,
) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(8.0))
        .when(resolved.items.is_empty(), |body| {
            body.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text(empty_key)),
            )
        })
        .children(resolved.items.iter().map(|item| {
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .text_color(s.text)
                        .child(assignment_label(&item.name, item.estimated_tokens)),
                )
                .child(theme::chip(
                    locale.text(&format!("skills.source.{}", item.source.key())),
                    cx,
                ))
        }))
}

fn render_permissions(agent: &AgentProfile, locale: Locale, cx: &App) -> Div {
    let perms = &agent.permissions;
    let fs = &perms.filesystem;
    let allowed = |enabled| {
        locale
            .text(if enabled {
                "agents.allowed"
            } else {
                "agents.denied"
            })
            .to_owned()
    };
    let git_mode = |autonomous| {
        locale
            .text(if autonomous {
                "agents.git_autonomous"
            } else {
                "agents.git_manual"
            })
            .to_owned()
    };
    let permissions = theme::kv_grid(
        &[
            (
                locale.text("agents.filesystem"),
                granted(
                    &[
                        (fs.read, locale.text("agents.read")),
                        (fs.write, locale.text("agents.write")),
                        (fs.delete, locale.text("agents.delete")),
                    ],
                    locale.text("common.none"),
                ),
            ),
            (locale.text("agents.shell"), allowed(perms.shell_execute)),
            (locale.text("agents.git_read"), allowed(perms.git.read)),
            (locale.text("agents.can_ask"), allowed(perms.can_ask)),
            (locale.text("agents.git_commit"), git_mode(perms.git.commit)),
            (locale.text("agents.git_push"), git_mode(perms.git.push)),
            (
                locale.text("agents.git_pull_request"),
                git_mode(perms.git.pull_request),
            ),
            (
                locale.text("agents.guarded_shell"),
                allowed(perms.guarded_shell),
            ),
            (
                locale.text("agents.load_user_config"),
                allowed(perms.load_user_config),
            ),
            (
                locale.text("agents.tools"),
                locale.text("agents.tools_project_hint").to_owned(),
            ),
            (
                locale.text("agents.paths"),
                or_none(locale, &fs.allowed_paths.join(", ")),
            ),
            (
                locale.text("agents.writable_roots"),
                or_none(locale, &perms.writable_roots.join(", ")),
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
        ],
        cx,
    );
    let unlimited = || locale.text("common.no_limit").to_owned();
    let limit_text = |limit: Option<u32>| limit.map_or_else(unlimited, |value| value.to_string());
    let limits = &agent.limits;
    let limit_rows = theme::kv_grid(
        &[
            (
                locale.text("agents.max_turns"),
                limit_text(limits.max_turns),
            ),
            (
                locale.text("agents.max_runtime"),
                limits
                    .max_runtime_seconds
                    .map_or_else(unlimited, |seconds| {
                        locale.format("agents.seconds", &[("count", &seconds.to_string())])
                    }),
            ),
            (
                locale.text("agents.max_tool_calls"),
                limit_text(limits.max_tool_calls),
            ),
            (
                locale.text("agents.max_instances"),
                limits.max_instances.to_string(),
            ),
            (
                locale.text("agents.max_questions"),
                limit_text(limits.max_questions),
            ),
        ],
        cx,
    );
    theme::section(
        locale.text("agents.permissions"),
        None,
        v_flex().w_full().gap(px(12.0)).child(permissions).child(
            v_flex()
                .w_full()
                .gap(px(12.0))
                .debug_selector(|| "agent-limits".into())
                .child(theme::subheading(locale.text("agents.limits"), cx))
                .child(limit_rows),
        ),
        cx,
    )
    .debug_selector(|| "agent-permissions".into())
}
