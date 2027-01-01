use super::super::*;
use super::project_menu_tabs;
use crate::model::AutomationPhase;
use crate::theme::px;

/// Whether a pause needs the operator. One they asked for, or the routine one after reopening
/// SAIO, does not.
fn paused_by_problem(reason: &str) -> bool {
    !matches!(reason, "operator" | "reopened")
}

pub(super) fn render_projects_list(
    app: &SaioApp,
    recents_rows: &[SidebarRecentsRow],
    search_query: &str,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let selected_root = &app.selected;
    let in_global = app.global_view != GlobalView::Project;
    let app_handle = cx.entity().clone();
    let filter = app.sidebar_filter;
    let has_active_filter = app.sidebar_has_active_filter();
    let searching = !search_query.is_empty();
    let query_lower = search_query.to_lowercase();
    let mut projects_list = v_flex().w_full().gap(px(4.0));
    for (idx, entry) in app.projects.iter().enumerate() {
        let root = entry.root.clone();
        let name = entry.name();
        let is_selected = !in_global && selected_root.as_ref() == Some(&root);
        let is_project = matches!(entry.mode, Mode::Project(_));
        let is_opening = matches!(entry.mode, Mode::Opening(_));
        let is_closing = matches!(entry.mode, Mode::Closing(_));
        let status = entry.status(locale).map(str::to_owned);
        let expanded = entry.expanded;
        let live = entry.live;
        let attention = entry.attention_count;
        let tab = entry.tab;
        let shown_thread = entry.screens.threads.shown_thread_id().map(str::to_owned);

        let (proj_threads, proj_total, proj_loaded): (Vec<SidebarRecentsRow>, usize, usize) =
            if !is_project {
                (Vec::new(), 0, 0)
            } else if searching {
                let matching: Vec<SidebarRecentsRow> = recents_rows
                    .iter()
                    .filter(|r| r.project_root == root)
                    .cloned()
                    .collect();
                let n = matching.len();
                (matching, n, n)
            } else {
                let (src, total) = if filter == SidebarThreadFilter::Archived {
                    (
                        &entry.sidebar_archived_threads,
                        entry.sidebar_total_archived_threads,
                    )
                } else {
                    (&entry.sidebar_threads, entry.sidebar_total_threads)
                };
                let loaded = src.len();
                let rows = src
                    .iter()
                    .filter(|th| {
                        matches_sidebar_filter(filter, th.status, th.archived, th.attention_count)
                    })
                    .map(|th| SidebarRecentsRow {
                        project_root: root.clone(),
                        project_name: name.clone(),
                        id: th.id.clone(),
                        title: th.title.clone(),
                        profile_name: th.profile_name.clone(),
                        status: th.status,
                        archived: th.archived,
                        updated_at: th.updated_at.clone(),
                        attention_count: th.attention_count,
                        snippet: None,
                    })
                    .collect();
                (rows, total, loaded)
            };

        if searching && !name.to_lowercase().contains(&query_lower) && proj_threads.is_empty() {
            continue;
        }

        let show_project_chats =
            is_project && (expanded || (searching && !proj_threads.is_empty()));
        let proj_threads_expanded = entry.sidebar_threads_expanded || searching;

        let root_toggle = root.clone();
        let root_select = root.clone();
        let root_new = root.clone();
        let root_new_btn = root.clone();
        let root_auto = root.clone();
        let root_close = root.clone();
        let auto_indicator = is_project
            .then_some(entry.automation.as_ref())
            .flatten()
            .and_then(|handle| {
                let status = handle.status();
                match status.phase {
                    AutomationPhase::Waiting { .. } => Some((
                        Tone::Info,
                        locale.text("runs.automation.sidebar.waiting").to_owned(),
                    )),
                    AutomationPhase::Picking => Some((
                        Tone::Info,
                        locale.text("runs.automation.sidebar.picking").to_owned(),
                    )),
                    AutomationPhase::Running { .. } => Some((
                        Tone::Success,
                        locale.text("runs.automation.sidebar.running").to_owned(),
                    )),
                    AutomationPhase::Paused { reason } if paused_by_problem(&reason) => {
                        let key = if reason == "workflow_not_found" {
                            "runs.automation.sidebar.workflow_not_found"
                        } else {
                            "runs.automation.sidebar.paused"
                        };
                        Some((Tone::Warning, locale.text(key).to_owned()))
                    }
                    AutomationPhase::Paused { .. } | AutomationPhase::Stopped => None,
                }
            });
        let root_menu = root.clone();
        let menu_handle = app_handle.clone();
        let menu_labels = project_menu_tabs(locale);
        let new_thread_label = locale.text("nav.new_thread").to_owned();
        let close_project_label = locale.text("nav.close_project").to_owned();

        let mut block = v_flex().w_full().gap(px(2.0)).child(
            h_flex()
                .id(("project-row", idx))
                .w_full()
                .h(px(30.0))
                .px(px(6.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .bg(if is_selected {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if is_selected { s.active_row } else { s.hover }))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .items_center()
                        .gap(px(4.0))
                        .when(is_project, |row| {
                            let chevron = if show_project_chats {
                                theme::icon::CHEVRON_DOWN
                            } else {
                                theme::icon::CHEVRON_RIGHT
                            };
                            row.child(
                                div()
                                    .id(("project-expand", idx))
                                    .debug_selector(|| format!("project-expand-{idx}"))
                                    .size(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|st| st.bg(s.elevated))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&root_toggle) {
                                            app.projects[i].expanded = !app.projects[i].expanded;
                                            cx.notify();
                                        }
                                    }))
                                    .child(Icon::new(chevron).xsmall().text_color(s.muted)),
                            )
                        })
                        .child(
                            h_flex()
                                .id(("project-select", idx))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .items_center()
                                .gap(px(6.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if !is_closing {
                                        app.global_view = GlobalView::Project;
                                        if app.selected.as_ref() == Some(&root_select) {
                                            if let Some(i) = app.entry_index(&root_select) {
                                                app.projects[i].expanded =
                                                    !app.projects[i].expanded;
                                            }
                                        } else {
                                            app.select(root_select.clone());
                                        }
                                        cx.notify();
                                    }
                                }))
                                .child(if is_opening {
                                    Spinner::new().xsmall().into_any_element()
                                } else {
                                    Icon::new(if show_project_chats {
                                        theme::icon::FOLDER_OPEN
                                    } else {
                                        theme::icon::FOLDER
                                    })
                                    .xsmall()
                                    .text_color(if is_selected { s.text } else { s.muted })
                                    .into_any_element()
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .font_weight(if is_selected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_closing {
                                            s.muted
                                        } else if is_selected {
                                            s.text
                                        } else {
                                            s.secondary
                                        })
                                        .truncate()
                                        .child(name),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .when(!show_project_chats && attention > 0, |row| {
                            row.child(theme::status_dot(Tone::Warning, cx))
                        })
                        .when(!show_project_chats && attention == 0 && live, |row| {
                            row.child(theme::status_dot(Tone::Info, cx))
                        })
                        .when_some(auto_indicator, |row, (tone, tip)| {
                            let tc = theme::tone_colors(tone, cx);
                            row.child(
                                h_flex()
                                    .id(("project-auto-indicator", idx))
                                    .debug_selector(|| format!("project-auto-indicator-{idx}"))
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(tc.bg)
                                    .border_1()
                                    .border_color(tc.border)
                                    .items_center()
                                    .cursor_pointer()
                                    .tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_project_tab(root_auto.clone(), Tab::Runs, cx);
                                    }))
                                    .child(theme::status_dot(tone, cx)),
                            )
                        })
                        .when(is_project && show_project_chats, |row| {
                            row.child(
                                Button::new(("project-new-thread", idx))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::PLUS)
                                    .tooltip(locale.text("nav.new_thread").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_new_thread(root_new_btn.clone(), cx);
                                    })),
                            )
                        })
                        .when(is_project, |row| {
                            let r_new = root_new.clone();
                            let r_close = root_close.clone();
                            row.child(
                                Button::new(("project-menu", idx))
                                    .debug_selector(|| format!("project-menu-{idx}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::MORE)
                                    .tooltip(locale.text("nav.project_menu").to_owned())
                                    .dropdown_menu(move |mut menu, _, _| {
                                        // Keep Tasks / Runs / Project settings as items 1-3.
                                        for (tab, icon, label) in &menu_labels {
                                            let (handle, root, tab) =
                                                (menu_handle.clone(), root_menu.clone(), *tab);
                                            menu = menu.item(
                                                PopupMenuItem::new(label.to_owned())
                                                    .icon(icon.clone())
                                                    .on_click(move |_, window, cx| {
                                                        handle.update(cx, |app, cx| {
                                                            app.open_project_tab(
                                                                root.clone(),
                                                                tab,
                                                                cx,
                                                            );
                                                            let focus = app.focus_handle();
                                                            window.focus(&focus, cx);
                                                        });
                                                    }),
                                            );
                                        }
                                        let h_new = menu_handle.clone();
                                        let rn = r_new.clone();
                                        let h_close = menu_handle.clone();
                                        let rc = r_close.clone();
                                        menu.separator()
                                            .item(
                                                PopupMenuItem::new(new_thread_label.clone())
                                                    .icon(theme::icon::PLUS)
                                                    .on_click(move |_, window, cx| {
                                                        h_new.update(cx, |app, cx| {
                                                            app.open_new_thread(rn.clone(), cx);
                                                            let focus = app.focus_handle();
                                                            window.focus(&focus, cx);
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new(close_project_label.clone())
                                                    .icon(theme::icon::CLOSE)
                                                    .on_click(move |_, _, cx| {
                                                        h_close.update(cx, |app, cx| {
                                                            app.request_project_close(
                                                                rc.clone(),
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            )
                                    }),
                            )
                        })
                        .when(!is_project, |row| {
                            row.child(
                                Button::new(("project-close", idx))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .tooltip(locale.text("nav.close_project").to_owned())
                                    .disabled(is_closing)
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.request_project_close(root_close.clone(), cx);
                                    })),
                            )
                        }),
                ),
        );

        if let Some(status) = status
            && !is_project
        {
            block = block.child(
                div()
                    .pl(px(30.0))
                    .pb(px(2.0))
                    .text_xs()
                    .text_color(s.muted)
                    .child(status),
            );
        }

        if show_project_chats {
            let mut chats = v_flex().w_full().pl(px(14.0)).gap(px(2.0));
            let visible_count = if proj_threads_expanded {
                proj_threads.len()
            } else {
                proj_threads.len().min(SIDEBAR_RUNS_PREVIEW)
            };

            if proj_threads.is_empty() {
                let empty_key = if searching || has_active_filter {
                    "nav.sidebar.no_matches"
                } else {
                    "nav.sidebar.empty_recents"
                };
                chats = chats.child(
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text(empty_key).to_owned()),
                );
            } else {
                for (t_idx, th) in proj_threads.iter().take(visible_count).enumerate() {
                    let th_active = is_selected
                        && tab == Tab::Threads
                        && shown_thread.as_deref() == Some(th.id.as_str());
                    let tone = ui::threads::thread_tone(th.status);
                    let indicator: AnyElement = if th.status == ThreadStatus::Running {
                        Spinner::new().xsmall().into_any_element()
                    } else {
                        theme::status_dot(tone, cx).into_any_element()
                    };
                    let title = if th.title.is_empty() {
                        locale.text("threads.untitled").to_owned()
                    } else {
                        th.title.clone()
                    };
                    let r_open = root.clone();
                    let tid = th.id.clone();
                    let sub = th.snippet.clone().or_else(|| {
                        th.archived
                            .then(|| locale.text("threads.status.archived").to_owned())
                    });

                    chats = chats.child(
                        h_flex()
                            .id(SharedString::from(format!("sidebar-thread-{idx}-{t_idx}")))
                            .w_full()
                            .min_h(px(28.0))
                            .px(px(8.0))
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
                                            .when_some(sub, |col, text| {
                                                col.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(s.muted)
                                                        .truncate()
                                                        .child(text),
                                                )
                                            }),
                                    ),
                            )
                            .when(th.attention_count > 0, |row| {
                                row.child(theme::tone_chip(
                                    Tone::Warning,
                                    th.attention_count.to_string(),
                                    cx,
                                ))
                            })
                            .when(th_active, |row| {
                                row.child(ui::threads::render_row_actions(
                                    &root,
                                    &th.id,
                                    th.status,
                                    th.archived,
                                    "project",
                                    locale,
                                    cx,
                                ))
                            }),
                    );
                }
            }

            if !searching && proj_threads.len() > SIDEBAR_RUNS_PREVIEW {
                let r_more = root.clone();
                let toggle_label = if proj_threads_expanded {
                    locale.text("nav.show_less").to_owned()
                } else {
                    locale.format(
                        "nav.see_all",
                        &[("count", &proj_total.max(proj_threads.len()).to_string())],
                    )
                };
                chats = chats.child(
                    div()
                        .id(("sidebar-threads-toggle", idx))
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .text_xs()
                        .text_color(s.muted)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_more) {
                                app.projects[i].sidebar_threads_expanded =
                                    !app.projects[i].sidebar_threads_expanded;
                                cx.notify();
                            }
                        }))
                        .child(toggle_label),
                );
            }

            if !searching && proj_total > proj_loaded {
                let r_older = root.clone();
                chats = chats.child(
                    div()
                        .id(("sidebar-threads-older", idx))
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .text_xs()
                        .text_color(s.muted)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_older) {
                                app.projects[i].sidebar_threads_limit += SIDEBAR_RUNS_PAGE;
                                app.projects[i].refresh_summary(app.locale);
                                app.bump_search_revision();
                                cx.notify();
                            }
                        }))
                        .child(locale.text("nav.show_older_threads").to_owned()),
                );
            }

            block = block.child(chats);
        }

        projects_list = projects_list.child(block);
    }
    projects_list
}

#[cfg(test)]
mod tests {
    use super::paused_by_problem;

    #[test]
    fn only_a_pause_caused_by_a_problem_is_flagged() {
        assert!(!paused_by_problem("operator"));
        assert!(!paused_by_problem("reopened"));
        assert!(paused_by_problem("run_failed"));
        assert!(paused_by_problem("run_awaiting_approval"));
    }
}
