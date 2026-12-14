use super::*;
use crate::theme::px;

impl SaioApp {
    /// The project **New conversation** opens in, and whether that screen is showing.
    pub(super) fn new_thread_target(&self) -> (Option<PathBuf>, bool) {
        let target = self
            .current()
            .filter(|e| matches!(e.mode, Mode::Project(_)))
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|e| matches!(e.mode, Mode::Project(_)))
            })
            .map(|e| e.root.clone());
        let active = self.global_view == GlobalView::Project
            && self.current().is_some_and(|e| {
                matches!(e.mode, Mode::Project(_))
                    && e.tab == Tab::Threads
                    && e.screens.threads.shown_thread_id().is_none()
            });
        (target, active)
    }

    pub(super) fn render_sidebar_expanded(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_input = if self.sidebar_search_open {
            Some(self.ensure_sidebar_search_input(window, cx))
        } else {
            None
        };
        let (recents_rows, recents_total, recents_loaded) = self.collect_sidebar_recents();

        let s = theme::surfaces(cx);
        let locale = self.locale;
        let selected_root = self.selected.clone();
        let in_inbox = self.global_view == GlobalView::Inbox;
        let in_instructions = self.global_view == GlobalView::Instructions;
        let in_skills = self.global_view == GlobalView::Skills;
        let in_global = self.global_view != GlobalView::Project;
        let skills_badge = self.skills().ok().and_then(|list| {
            let enabled: Vec<&Skill> = list.iter().filter(|sk| sk.enabled).collect();
            if enabled.is_empty() {
                None
            } else {
                let global_tok = crate::skills::resolve_for_role(&list, None).total_tokens;
                if global_tok > 0 {
                    Some(format!("{} tok", crate::skills::format_tokens(global_tok)))
                } else {
                    Some(enabled.len().to_string())
                }
            }
        });
        let app_handle = cx.entity().clone();
        let (fleet_running, fleet_attention) = self.fleet_summary();
        let scope = self.sidebar_scope;
        let filter = self.sidebar_filter;
        let has_active_filter = self.sidebar_has_active_filter();
        let search_open = self.sidebar_search_open;
        let search_query = self.sidebar_search_query.trim().to_owned();
        let searching = !search_query.is_empty();
        let recents_collapsed = self.recents_collapsed && !searching;
        let recents_expanded = self.recents_expanded || searching;

        let (active_open_root, new_thread_active) = self.new_thread_target();

        // 0. Codex/Claude-style top header: wordmark on left, Filter + Search buttons on right.
        let filter_handle = app_handle.clone();
        let filter_btn = div()
            .relative()
            .child(
                Button::new("sidebar-filter-btn")
                    .debug_selector(|| "sidebar-filter-btn".into())
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::POLICY)
                    .tooltip(locale.text("nav.sidebar.filter").to_owned())
                    .when(has_active_filter, |b| b.bg(s.active_row).text_color(s.text))
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.label(locale.text("nav.sidebar.scope").to_owned());
                        for (sc, key) in [
                            (SidebarScope::AllProjects, "nav.sidebar.scope.all"),
                            (SidebarScope::SelectedProject, "nav.sidebar.scope.selected"),
                        ] {
                            let h = filter_handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(locale.text(key).to_owned())
                                    .checked(scope == sc)
                                    .on_click(move |_, _, cx| {
                                        h.update(cx, |app, cx| {
                                            app.sidebar_scope = sc;
                                            app.sidebar_search_cache = None;
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        menu = menu.separator();
                        menu = menu.label(locale.text("nav.sidebar.status").to_owned());
                        for flt in SidebarThreadFilter::ALL {
                            let h = filter_handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(locale.text(flt.key()).to_owned())
                                    .checked(filter == flt)
                                    .on_click(move |_, _, cx| {
                                        h.update(cx, |app, cx| {
                                            app.sidebar_filter = flt;
                                            app.sidebar_search_cache = None;
                                            if flt != SidebarThreadFilter::All {
                                                app.set_recents_collapsed(false);
                                            }
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        if has_active_filter {
                            let h = filter_handle.clone();
                            menu = menu.separator().item(
                                PopupMenuItem::new(
                                    locale.text("nav.sidebar.filter.reset").to_owned(),
                                )
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        app.sidebar_scope = SidebarScope::AllProjects;
                                        app.sidebar_filter = SidebarThreadFilter::All;
                                        app.sidebar_search_cache = None;
                                        cx.notify();
                                    });
                                }),
                            );
                        }
                        menu
                    }),
            )
            .when(has_active_filter, |wrap| {
                wrap.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .right(px(3.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(s.accent),
                )
            });

        let header = h_flex()
            .w_full()
            .px(px(14.0))
            .pt(px(10.0))
            .pb(px(4.0))
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child("SAIO"),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(filter_btn)
                    .child(
                        Button::new("sidebar-search-btn")
                            .debug_selector(|| "sidebar-search-btn".into())
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::SEARCH)
                            .tooltip(locale.text("nav.sidebar.search").to_owned())
                            .when(search_open || searching, |b| {
                                b.bg(s.active_row).text_color(s.text)
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                if app.sidebar_search_open {
                                    app.close_sidebar_search(window, cx);
                                } else {
                                    app.open_sidebar_search(window, cx);
                                }
                            })),
                    ),
            );

        // Optional inline search input right below the sidebar header.
        let search_bar = search_input.map(|input| {
            h_flex()
                .id("sidebar-search-bar")
                .w_full()
                .px(px(10.0))
                .pb(px(6.0))
                .child(
                    h_flex()
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border_strong)
                        .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&input)
                                    .xsmall()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                        )
                        .when(!search_query.is_empty(), |row| {
                            row.child(
                                Button::new("sidebar-search-clear")
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.sidebar_search_query.clear();
                                        app.sidebar_search_cache = None;
                                        if let Some((inp, _)) = &app.sidebar_search_input {
                                            inp.update(cx, |st, cx| {
                                                st.set_value("", window, cx);
                                                st.focus(window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
        });

        // 1. Top global navigation: New conversation + Add project + Inbox.
        let top_nav = v_flex()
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
            );

        // 2. Scrollable Claude/Codex middle area: expandable Projects + collapsible Recents.
        let query_lower = search_query.to_lowercase();
        let mut projects_list = v_flex().w_full().gap(px(4.0));
        for (idx, entry) in self.projects.iter().enumerate() {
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
                            matches_sidebar_filter(
                                filter,
                                th.status,
                                th.archived,
                                th.has_guide,
                                th.attention_count,
                            )
                        })
                        .map(|th| SidebarRecentsRow {
                            project_root: root.clone(),
                            project_name: name.clone(),
                            id: th.id.clone(),
                            title: th.title.clone(),
                            profile_name: th.profile_name.clone(),
                            status: th.status,
                            archived: th.archived,
                            has_guide: th.has_guide,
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
            let root_close = root.clone();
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
                                                app.projects[i].expanded =
                                                    !app.projects[i].expanded;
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

        // Recents section header (matching `Recents >   •` in the reference screenshot).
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
                        && self.entry(&row.project_root).is_some_and(|e| {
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
                        (Some(snippet), true, _) => {
                            Some(format!("{} · {snippet}", row.project_name))
                        }
                        (Some(snippet), false, _) => Some(snippet.clone()),
                        (None, true, true) => Some(format!(
                            "{} · {}",
                            row.project_name,
                            locale.text("threads.status.archived")
                        )),
                        (None, true, false) => Some(row.project_name.clone()),
                        (None, false, true) => {
                            Some(locale.text("threads.status.archived").to_owned())
                        }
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

        // 3. Pinned bottom footer: App Settings.
        let settings_active = self.global_view == GlobalView::Settings;

        let footer = v_flex()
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
            );

        let projects_header = div()
            .w_full()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(s.muted)
            .child(locale.text("nav.projects").to_owned());

        v_flex()
            .size_full()
            .bg(s.sidebar)
            .border_r_1()
            .border_color(s.border)
            .child(header)
            .when_some(search_bar, |col, bar| col.child(bar))
            .child(top_nav)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(8.0))
                    .pb(px(12.0))
                    .child(
                        v_flex()
                            .w_full()
                            .child(projects_header)
                            .child(projects_list)
                            .child(recents_header)
                            .child(recents_body),
                    ),
            )
            .child(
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
                ),
            )
            .child(footer)
            .into_any_element()
    }
}

/// The project screens a project menu opens, in the expanded sidebar and in the rail.
pub(super) fn project_menu_tabs(
    locale: Locale,
) -> [(Tab, gpui_kit::component::IconName, &'static str); 3] {
    [
        (
            Tab::Tasks,
            theme::icon::CHECK_CIRCLE,
            locale.text("nav.tasks"),
        ),
        (Tab::Runs, theme::icon::PLAY, locale.text("runs.title")),
        (
            Tab::Settings,
            theme::icon::SETTINGS,
            locale.text("nav.project_settings"),
        ),
    ]
}
