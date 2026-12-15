use super::*;
use crate::theme::px;

mod nav;
mod projects;
mod recents;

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

        let top_nav = nav::render_top_nav(
            self,
            active_open_root,
            new_thread_active,
            fleet_running,
            fleet_attention,
            skills_badge,
            cx,
        );
        let projects_list = projects::render_projects_list(self, &recents_rows, &search_query, cx);
        let (recents_header, recents_body) = recents::render_recents_section(
            self,
            &recents_rows,
            recents_total,
            recents_loaded,
            searching,
            cx,
        );
        let footer = nav::render_footer(self, cx);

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
            .child(nav::render_collapse_button(self, cx))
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
