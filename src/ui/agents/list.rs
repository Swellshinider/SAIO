//! The app-wide agent profile list.

use super::*;
use crate::theme::px;
use gpui_kit::component::Icon;

pub(super) fn render_list(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let danger = theme::tone_colors(Tone::Danger, cx).fg;
    let providers_res = app.providers();
    let agents_res = app.agents();
    let roles_for_new = app.roles().unwrap_or_default();
    let providers_for_new = providers_res.as_ref().ok().cloned().unwrap_or_default();

    let action_btn = Button::new("agents-new")
        .primary()
        .small()
        .icon(theme::icon::PLUS)
        .label(locale.text("agents.new").to_owned())
        .on_click(cx.listener(move |app, _, _, cx| {
            app.agents_ui.open_new(&providers_for_new, &roles_for_new);
            cx.notify();
        }))
        .into_any_element();

    let body: AnyElement = match agents_res {
        Err(e) => theme::notice(Tone::Danger, error_text(locale, &e), cx).into_any_element(),
        Ok(agents) => {
            let providers = providers_res.unwrap_or_default();
            if agents.is_empty() {
                theme::empty_state(
                    theme::icon::ROBOT,
                    locale.text("settings.agents").to_owned(),
                    locale.text("agents.empty").to_owned(),
                    None,
                    cx,
                )
                .into_any_element()
            } else {
                let avail = theme::viewport_width(window, cx);
                let cols = theme::grid_columns((avail - 320.0).max(320.0), 320.0, 14.0);
                let mut grid = div().w_full().grid().grid_cols(cols as u16).gap(px(14.0));
                for agent in &agents {
                    let aid = agent.id.clone();
                    let hover_id = agent.id.clone();
                    let delete_id = agent.id.clone();
                    let delete_name = agent.name.clone();
                    let hovered = app.agents_ui.hovered_agent.as_deref() == Some(agent.id.as_str());
                    let selector = format!("agent-card-{}", agent.name.to_lowercase());
                    let model_part = if agent.model_policy.effort == ReasoningEffort::Default {
                        format!(
                            "{} / {}",
                            provider_name(&providers, &agent.model_policy.provider),
                            agent.model_policy.model,
                        )
                    } else {
                        format!(
                            "{} / {} ({})",
                            provider_name(&providers, &agent.model_policy.provider),
                            agent.model_policy.model,
                            effort_label(locale, agent.model_policy.effort),
                        )
                    };
                    let meta = format!(
                        "{} · {} · v{}",
                        role_label(locale, &agent.role),
                        model_part,
                        agent.version
                    );
                    grid = grid.child(
                        v_flex()
                            .id(SharedString::from(format!("agent-card-{}", agent.id)))
                            .debug_selector(move || selector.clone())
                            .w_full()
                            .min_w_0()
                            .p(px(16.0))
                            .rounded(px(theme::CARD_RADIUS))
                            .bg(s.surface)
                            .border_1()
                            .border_color(s.border)
                            .hover(|st| st.bg(s.elevated).border_color(s.border_strong))
                            .cursor_pointer()
                            .gap(px(8.0))
                            .on_hover(cx.listener(move |app, over: &bool, _, cx| {
                                let current = app.agents_ui.hovered_agent.as_ref();
                                if *over && current != Some(&hover_id) {
                                    app.agents_ui.hovered_agent = Some(hover_id.clone());
                                    cx.notify();
                                } else if !*over && current == Some(&hover_id) {
                                    app.agents_ui.hovered_agent = None;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.agents_ui.view = View::Detail(aid.clone());
                                cx.notify();
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(s.text)
                                            .truncate()
                                            .child(agent.name.clone()),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .flex_shrink_0()
                                            .when(hovered, |row| {
                                                row.child(
                                                    Button::new(SharedString::from(format!(
                                                        "agent-card-delete-{}",
                                                        agent.id
                                                    )))
                                                    .debug_selector(|| "agent-card-delete".into())
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(
                                                        Icon::new(theme::icon::TRASH)
                                                            .text_color(danger),
                                                    )
                                                    .tooltip(
                                                        locale.text("common.delete").to_owned(),
                                                    )
                                                    .on_click(cx.listener(move |app, _, _, cx| {
                                                        cx.stop_propagation();
                                                        app.agents_ui.confirm_delete = Some((
                                                            delete_id.clone(),
                                                            delete_name.clone(),
                                                        ));
                                                        cx.notify();
                                                    })),
                                                )
                                            })
                                            .child(enabled_badge(locale, agent.enabled, cx)),
                                    ),
                            )
                            .child(div().text_xs().text_color(s.muted).truncate().child(meta))
                            .when(!agent.description.is_empty(), |card| {
                                card.child(
                                    div()
                                        .text_sm()
                                        .text_color(s.secondary)
                                        .truncate()
                                        .child(agent.description.clone()),
                                )
                            }),
                    );
                }
                grid.into_any_element()
            }
        }
    };

    theme::page(
        locale.text("settings.agents").to_owned(),
        None,
        Some(action_btn),
        body,
        cx,
    )
    .into_any_element()
}
