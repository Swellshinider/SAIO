use super::super::*;
use crate::theme::px;

pub(super) fn render_recents_section(
    app: &SaioApp,
    recents_rows: &[SidebarRecentsRow],
    recents_total: usize,
    recents_loaded: usize,
    searching: bool,
    cx: &mut Context<SaioApp>,
) -> (Stateful<Div>, Div) {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let selected_root = &app.selected;
    let in_global = app.global_view != GlobalView::Project;
    let scope = app.sidebar_scope;
    let has_active_filter = app.sidebar_has_active_filter();
    let recents_collapsed = app.recents_collapsed && !searching;
    let recents_expanded = app.recents_expanded || searching;
    let recents_has_attention = recents_rows
        .iter()
        .any(|r| r.attention_count > 0 || r.status == ThreadStatus::AwaitingApproval);
    let recents_has_running = recents_rows
        .iter()
        .any(|r| r.status == ThreadStatus::Running);
    let recents_chevron = if recents_collapsed {
        theme::icon::CHEVRON_RIGHT
    } else {
        theme::icon::CHEVRON_DOWN
    };

    let recents_header = h_flex()
        .id("sidebar-recents-toggle")
        .debug_selector(|| "sidebar-recents-toggle".into())
        .w_full()
        .px(px(10.0))
        .pt(px(14.0))
        .pb(px(6.0))
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .cursor_pointer()
        .on_click(cx.listener(|app, _, _, cx| {
            app.set_recents_collapsed(!app.recents_collapsed);
            cx.notify();
        }))
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.muted)
                        .child(locale.text("nav.recents").to_owned()),
                )
                .child(Icon::new(recents_chevron).xsmall().text_color(s.muted)),
        )
        .child(
            h_flex()
                .items_center()
                .flex_shrink_0()
                .when(recents_has_attention, |row| {
                    row.child(theme::status_dot(Tone::Warning, cx))
                })
                .when(!recents_has_attention && recents_has_running, |row| {
                    row.child(theme::status_dot(Tone::Info, cx))
                }),
        );

    let mut recents_body = v_flex().w_full().gap(px(2.0));
    if !recents_collapsed {
        let visible_count = if recents_expanded {
            recents_rows.len()
        } else {
            recents_rows.len().min(SIDEBAR_RUNS_PREVIEW)
        };
        let show_project_tag = scope == SidebarScope::AllProjects || searching;

        if recents_rows.is_empty() {
            let empty_key = if searching || has_active_filter {
                "nav.sidebar.no_matches"
            } else {
                "nav.sidebar.empty_recents"
            };
            recents_body = recents_body.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text(empty_key).to_owned()),
            );
        } else {
            for (r_idx, row) in recents_rows.iter().take(visible_count).enumerate() {
                let th_active = !in_global
                    && selected_root.as_ref() == Some(&row.project_root)
                    && app.entry(&row.project_root).is_some_and(|e| {
                        e.tab == Tab::Threads
                            && e.screens.threads.shown_thread_id() == Some(row.id.as_str())
                    });
                let tone = ui::threads::thread_tone(row.status);
                let indicator: AnyElement = if row.status == ThreadStatus::Running {
                    Spinner::new().xsmall().into_any_element()
                } else {
                    theme::status_dot(tone, cx).into_any_element()
                };
                let title = if row.title.is_empty() {
                    locale.text("threads.untitled").to_owned()
                } else {
                    row.title.clone()
                };
                let r_open = row.project_root.clone();
                let tid = row.id.clone();
                let secondary = match (&row.snippet, show_project_tag, row.archived) {
                    (Some(snippet), true, _) => Some(format!("{} · {snippet}", row.project_name)),
                    (Some(snippet), false, _) => Some(snippet.clone()),
                    (None, true, true) => Some(format!(
                        "{} · {}",
                        row.project_name,
                        locale.text("threads.status.archived")
                    )),
                    (None, true, false) => Some(row.project_name.clone()),
                    (None, false, true) => Some(locale.text("threads.status.archived").to_owned()),
                    (None, false, false) => None,
                };

                recents_body = recents_body.child(
                    h_flex()
                        .id(("sidebar-recent-thread", r_idx))
                        .w_full()
                        .min_h(px(28.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .bg(if th_active {
                            s.active_row
                        } else {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        })
                        .hover(|st| st.bg(if th_active { s.active_row } else { s.hover }))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_thread(r_open.clone(), tid.clone(), cx);
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap(px(8.0))
                                .child(div().pt(px(4.0)).child(indicator))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(if th_active {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if th_active {
                                                    s.text
                                                } else {
                                                    s.secondary
                                                })
                                                .truncate()
                                                .child(title),
                                        )
                                        .when_some(secondary, |col, sub| {
                                            col.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(s.muted)
                                                    .truncate()
                                                    .child(sub),
                                            )
                                        }),
                                ),
                        )
                        .when(row.attention_count > 0, |r| {
                            r.child(theme::tone_chip(
                                Tone::Warning,
                                row.attention_count.to_string(),
                                cx,
                            ))
                        })
                        .when(th_active, |r| {
                            r.child(ui::threads::render_row_actions(
                                &row.project_root,
                                &row.id,
                                row.status,
                                row.archived,
                                "recent",
                                locale,
                                cx,
                            ))
                        }),
                );
            }

            if !searching && recents_rows.len() > SIDEBAR_RUNS_PREVIEW {
                let toggle_label = if recents_expanded {
                    locale.text("nav.show_less").to_owned()
                } else {
                    locale.format(
                        "nav.see_all",
                        &[("count", &recents_total.max(recents_rows.len()).to_string())],
                    )
                };
                recents_body = recents_body.child(
                    div()
                        .id("sidebar-recents-more")
                        .w_full()
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .text_xs()
                        .text_color(s.muted)
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.recents_expanded = !app.recents_expanded;
                            cx.notify();
                        }))
                        .child(toggle_label),
                );
            }
        }

        if !searching && recents_total > recents_loaded {
            recents_body = recents_body.child(
                div()
                    .id("sidebar-recents-older")
                    .debug_selector(|| "sidebar-recents-older".into())
                    .w_full()
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|st| st.bg(s.hover))
                    .text_xs()
                    .text_color(s.muted)
                    .on_click(cx.listener(|app, _, _, cx| {
                        let loc = app.locale;
                        let sel = app.selected.clone();
                        let sc = app.sidebar_scope;
                        for entry in &mut app.projects {
                            if sc == SidebarScope::SelectedProject
                                && sel.as_ref() != Some(&entry.root)
                            {
                                continue;
                            }
                            entry.sidebar_threads_limit += SIDEBAR_RUNS_PAGE;
                            entry.refresh_summary(loc);
                        }
                        app.bump_search_revision();
                        cx.notify();
                    }))
                    .child(locale.text("nav.show_older_threads").to_owned()),
            );
        }
    }
    (recents_header, recents_body)
}
