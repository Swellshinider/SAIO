use super::sidebar::project_menu_tabs;
use super::*;
use crate::theme::px;

impl SaioApp {
    pub(super) fn render_sidebar_rail(
        &mut self,
        allow_expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let in_inbox = self.global_view == GlobalView::Inbox;
        let in_agents = self.global_view == GlobalView::AgentsHub;
        let in_workflows = self.global_view == GlobalView::Workflows;
        let (new_thread_root, new_thread_active) = self.new_thread_target();
        let (fleet_running, fleet_attention) = self.fleet_summary();
        let current = self.current();
        let current_name = current.map(ProjectEntry::name);
        let current_status = current.and_then(|e| e.status(locale)).map(str::to_owned);
        let open_root = current
            .filter(|e| matches!(e.mode, Mode::Project(_)))
            .map(|e| e.root.clone());
        let current_open = open_root.is_some();
        let initial = current_name
            .as_deref()
            .and_then(|name| name.trim().chars().next())
            .map(|c| c.to_uppercase().next().unwrap_or(c).to_string());
        let project_tip = match (&current_name, &current_status) {
            (Some(name), Some(status)) => format!("{name} · {status}"),
            (Some(name), None) => format!("{name} · {}", locale.text("nav.workspaces")),
            (None, _) => locale.text("nav.workspaces").to_owned(),
        };

        let projects_snapshot: Vec<(PathBuf, String, Option<String>, bool, bool)> = self
            .projects
            .iter()
            .map(|e| {
                (
                    e.root.clone(),
                    e.name(),
                    e.status(locale).map(str::to_owned),
                    self.selected.as_ref() == Some(&e.root),
                    !matches!(e.mode, Mode::Closing(_)),
                )
            })
            .collect();
        let app_handle = cx.entity().clone();
        let empty_label = locale.text("nav.empty_projects").to_owned();

        let project_trigger = match initial {
            Some(letter) => Button::new("rail-project-menu")
                .ghost()
                .w(px(32.0))
                .h(px(32.0))
                .px_0()
                .overflow_hidden()
                .rounded(theme::pixels(8.0, cx))
                .bg(if current_open {
                    s.active_row
                } else {
                    s.elevated
                })
                .border_1()
                .border_color(s.border_strong)
                .text_color(if current_open { s.text } else { s.secondary })
                .font_weight(FontWeight::SEMIBOLD)
                .label(letter)
                .tooltip(project_tip),
            None => Button::new("rail-project-menu")
                .ghost()
                .icon(theme::icon::FOLDER)
                .tooltip(project_tip),
        };

        let divider = || div().my(px(4.0)).w(px(24.0)).h(px(1.0)).bg(s.border);

        let inbox_btn = div()
            .relative()
            .child(
                Button::new("rail-inbox")
                    .ghost()
                    .icon(theme::icon::INBOX)
                    .tooltip(locale.text("nav.inbox").to_owned())
                    .selected(in_inbox)
                    .when(in_inbox, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_inbox(cx);
                    })),
            )
            .when(fleet_attention > 0 || fleet_running > 0, |wrap| {
                let tone = if fleet_attention > 0 {
                    Tone::Warning
                } else {
                    Tone::Success
                };
                wrap.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .child(theme::status_dot(tone, cx)),
                )
            });

        let new_thread_btn = Button::new("rail-new-thread")
            .ghost()
            .icon(theme::icon::PLUS)
            .tooltip(locale.text("nav.new_thread").to_owned())
            .disabled(new_thread_root.is_none())
            .selected(new_thread_active)
            .when(new_thread_active, |b| b.bg(s.active_row).text_color(s.text))
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(root) = new_thread_root.clone() {
                    app.open_new_thread(root, cx);
                }
            }));
        let add_project_btn = Button::new("rail-add-project")
            .ghost()
            .icon(theme::icon::FOLDER_OPEN)
            .tooltip(locale.text("nav.add_project").to_owned())
            .on_click(cx.listener(|app, _, window, cx| {
                app.prompt_add_project(window, cx);
            }));

        // Same items and order as the expanded sidebar.
        let mut rail = v_flex()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(s.sidebar)
            .border_r_1()
            .border_color(s.border)
            .py(px(10.0))
            .items_center()
            .gap(px(4.0))
            .child(
                Button::new("rail-search")
                    .ghost()
                    .icon(theme::icon::SEARCH)
                    .tooltip(locale.text("nav.sidebar.search").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.open_sidebar_search(window, cx);
                    })),
            )
            .child(new_thread_btn)
            .child(add_project_btn)
            .child(inbox_btn)
            .child(
                Button::new("rail-agents")
                    .debug_selector(|| "rail-agents".into())
                    .ghost()
                    .icon(theme::icon::ROBOT)
                    .tooltip(locale.text("nav.agents").to_owned())
                    .selected(in_agents)
                    .when(in_agents, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_agents_hub(app.agents_hub_tab, cx);
                    })),
            )
            .child(
                Button::new("rail-workflows")
                    .debug_selector(|| "rail-workflows".into())
                    .ghost()
                    .icon(theme::icon::WORKFLOW)
                    .tooltip(locale.text("nav.workflows").to_owned())
                    .selected(in_workflows)
                    .when(in_workflows, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_workflows(cx);
                    })),
            )
            .child(divider())
            .child(project_trigger.dropdown_menu(move |mut menu, _, _| {
                if projects_snapshot.is_empty() {
                    return menu.label(empty_label.clone());
                }
                for (root, name, status, selected, enabled) in &projects_snapshot {
                    let label = match status {
                        Some(st) => format!("{name} · {st}"),
                        None => name.clone(),
                    };
                    let handle = app_handle.clone();
                    let root = root.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(*selected)
                            .disabled(!enabled)
                            .on_click(move |_, window, cx| {
                                handle.update(cx, |app, cx| {
                                    app.global_view = GlobalView::Project;
                                    app.select(root.clone());
                                    let focus = app.focus_handle();
                                    window.focus(&focus, cx);
                                    cx.notify();
                                });
                            }),
                    );
                }
                if let Some(root) = &open_root {
                    menu = menu.separator();
                    for (tab, icon, label) in project_menu_tabs(locale) {
                        let handle = app_handle.clone();
                        let root = root.clone();
                        menu = menu.item(PopupMenuItem::new(label).icon(icon).on_click(
                            move |_, window, cx| {
                                handle.update(cx, |app, cx| {
                                    app.open_project_tab(root.clone(), tab, cx);
                                    let focus = app.focus_handle();
                                    window.focus(&focus, cx);
                                });
                            },
                        ));
                    }
                }
                menu
            }));

        let settings_selected = self.global_view == GlobalView::Settings;
        rail = rail
            .child(div().flex_1())
            .when(allow_expanded, |rail| {
                rail.child(
                    Button::new("sidebar-toggle")
                        .debug_selector(|| "sidebar-toggle".into())
                        .ghost()
                        .xsmall()
                        .text_color(s.muted)
                        .icon(theme::icon::SIDEBAR_OPEN)
                        .tooltip(format!(
                            "{} ({SIDEBAR_SHORTCUT})",
                            locale.text("nav.expand")
                        ))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.set_sidebar_open(true);
                            cx.notify();
                        })),
                )
            })
            .child(divider())
            .child(
                Button::new("rail-settings")
                    .debug_selector(|| "rail-settings".into())
                    .ghost()
                    .icon(theme::icon::SETTINGS)
                    .tooltip(locale.text("nav.settings").to_owned())
                    .selected(settings_selected)
                    .when(settings_selected, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_app_settings(cx);
                    })),
            );

        rail.into_any_element()
    }
}
