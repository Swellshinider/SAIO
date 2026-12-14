//! The agent profile list.

use super::*;
use crate::theme::px;

pub(super) fn render_list(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let providers_res = app.providers();
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };
    let agents_res = ws.store.agents();
    let providers_for_new = providers_res.as_ref().ok().cloned().unwrap_or_default();

    let r_new = root.clone();
    let action_btn = Button::new("agents-new")
        .primary()
        .small()
        .icon(theme::icon::PLUS)
        .label(locale.text("agents.new").to_owned())
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_new) {
                app.projects[i].screens.agents.open_new(&providers_for_new);
                cx.notify();
            }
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
                let mut rows = v_flex().w_full().gap(px(14.0));
                for chunk in agents.chunks(cols) {
                    let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                    for agent in chunk {
                        let aid = agent.id.clone();
                        let r_open = root.clone();
                        let meta = format!(
                            "{} · {} / {} · v{}",
                            role_label(locale, &agent.role),
                            provider_name(&providers, &agent.model_policy.provider),
                            agent.model_policy.model,
                            agent.version
                        );
                        row = row.child(
                            v_flex()
                                .id(SharedString::from(format!("agent-card-{}", agent.id)))
                                .flex_1()
                                .min_w_0()
                                .p(px(16.0))
                                .rounded(px(theme::CARD_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .hover(|st| st.bg(s.elevated).border_color(s.border_strong))
                                .cursor_pointer()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_open) {
                                        app.projects[i].screens.agents.view =
                                            View::Detail(aid.clone());
                                        cx.notify();
                                    }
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
                                        .child(enabled_badge(locale, agent.enabled, cx)),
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
                    for _ in chunk.len()..cols {
                        row = row.child(div().flex_1());
                    }
                    rows = rows.child(row);
                }
                rows.into_any_element()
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
