use super::super::*;
use crate::theme::px;

pub(super) fn render_top_nav(
    app: &SaioApp,
    active_open_root: Option<PathBuf>,
    new_thread_active: bool,
    fleet_running: usize,
    fleet_attention: usize,
    skills_badge: Option<String>,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let in_inbox = app.global_view == GlobalView::Inbox;
    let in_instructions = app.global_view == GlobalView::Instructions;
    let in_skills = app.global_view == GlobalView::Skills;
    v_flex()
        .w_full()
        .px(px(8.0))
        .pt(px(4.0))
        .pb(px(8.0))
        .gap(px(2.0))
        .child({
            let target_root = active_open_root.clone();
            let enabled = target_root.is_some();
            h_flex()
                .id("sidebar-new-thread")
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .gap(px(8.0))
                .bg(if new_thread_active {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .when(enabled, |row| {
                    row.cursor_pointer()
                        .hover(|st| {
                            st.bg(if new_thread_active {
                                s.active_row
                            } else {
                                s.hover
                            })
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(root) = target_root.clone() {
                                app.open_new_thread(root, cx);
                            }
                        }))
                })
                .child(
                    Icon::new(theme::icon::PLUS)
                        .xsmall()
                        .text_color(if !enabled {
                            s.muted
                        } else if new_thread_active {
                            s.text
                        } else {
                            s.secondary
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(if new_thread_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if !enabled {
                            s.muted
                        } else if new_thread_active {
                            s.text
                        } else {
                            s.secondary
                        })
                        .truncate()
                        .child(locale.text("nav.new_thread").to_owned()),
                )
        })
        .child(
            h_flex()
                .id("sidebar-add-project")
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|st| st.bg(s.hover))
                .on_click(cx.listener(|app, _, window, cx| {
                    app.prompt_add_project(window, cx);
                }))
                .child(
                    Icon::new(theme::icon::FOLDER_OPEN)
                        .xsmall()
                        .text_color(s.secondary),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(s.secondary)
                        .truncate()
                        .child(locale.text("nav.add_project").to_owned()),
                ),
        )
        .child(
            h_flex()
                .id("sidebar-inbox")
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .bg(if in_inbox {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if in_inbox { s.active_row } else { s.hover }))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_inbox(cx);
                }))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(theme::icon::INBOX)
                                .xsmall()
                                .text_color(if in_inbox { s.text } else { s.secondary }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .font_weight(if in_inbox {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if in_inbox { s.text } else { s.secondary })
                                .truncate()
                                .child(locale.text("nav.inbox").to_owned()),
                        ),
                )
                .when(fleet_attention > 0, |row| {
                    row.child(theme::tone_chip(
                        Tone::Warning,
                        fleet_attention.to_string(),
                        cx,
                    ))
                })
                .when(fleet_attention == 0 && fleet_running > 0, |row| {
                    row.child(theme::status_dot(Tone::Success, cx))
                }),
        )
        .child(
            h_flex()
                .id("sidebar-skills")
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .bg(if in_skills {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if in_skills { s.active_row } else { s.hover }))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_skills(cx);
                }))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(theme::icon::SKILLS)
                                .xsmall()
                                .text_color(if in_skills { s.text } else { s.secondary }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .font_weight(if in_skills {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if in_skills { s.text } else { s.secondary })
                                .truncate()
                                .child(locale.text("nav.skills").to_owned()),
                        ),
                )
                .when_some(skills_badge, |row, label| {
                    row.child(theme::mono_hint(label, cx))
                }),
        )
        .child(
            h_flex()
                .id("sidebar-instructions")
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .bg(if in_instructions {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| {
                    st.bg(if in_instructions {
                        s.active_row
                    } else {
                        s.hover
                    })
                })
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_instructions(cx);
                }))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(theme::icon::SKILLS)
                                .xsmall()
                                .text_color(if in_instructions { s.text } else { s.secondary }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .font_weight(if in_instructions {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if in_instructions { s.text } else { s.secondary })
                                .truncate()
                                .child(locale.text("instructions.title").to_owned()),
                        ),
                ),
        )
}

pub(super) fn render_footer(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let settings_active = app.global_view == GlobalView::Settings;
    v_flex()
        .w_full()
        .border_t_1()
        .border_color(s.border)
        .p(px(8.0))
        .gap(px(2.0))
        .child(
            h_flex()
                .id("sidebar-settings")
                .debug_selector(|| "sidebar-settings".into())
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .bg(if settings_active {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| {
                    st.bg(if settings_active {
                        s.active_row
                    } else {
                        s.hover
                    })
                })
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_app_settings(cx);
                }))
                .child(
                    Icon::new(theme::icon::SETTINGS)
                        .xsmall()
                        .text_color(if settings_active { s.text } else { s.muted }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(if settings_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if settings_active { s.text } else { s.secondary })
                        .truncate()
                        .child(locale.text("nav.settings").to_owned()),
                ),
        )
}

pub(super) fn render_collapse_button(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    div().w_full().px(px(8.0)).py(px(4.0)).child(
        h_flex()
            .id("sidebar-toggle")
            .debug_selector(|| "sidebar-toggle".into())
            .w_full()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(|st| st.bg(s.hover))
            .on_click(cx.listener(|app, _, _, cx| {
                app.set_sidebar_open(false);
                cx.notify();
            }))
            .child(
                Icon::new(theme::icon::SIDEBAR_CLOSE)
                    .xsmall()
                    .text_color(s.muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(s.secondary)
                    .truncate()
                    .child(locale.text("nav.collapse").to_owned()),
            )
            .child(theme::mono_hint(SIDEBAR_SHORTCUT, cx)),
    )
}
