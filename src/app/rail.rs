use super::*;

impl SaioApp {
    pub(super) fn render_sidebar_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let in_inbox = self.global_view == GlobalView::Inbox;
        let in_instructions = self.global_view == GlobalView::Instructions;
        let in_skills = self.global_view == GlobalView::Skills;
        let in_global = self.global_view != GlobalView::Project;
        let (fleet_running, fleet_attention) = self.fleet_summary();
        let current = self.current();
        let current_name = current.map(ProjectEntry::name);
        let current_status = current.and_then(|e| e.status(locale)).map(str::to_owned);
        let current_open = current.is_some_and(|e| matches!(e.mode, Mode::Project(_)));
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
                .rounded(px(8.0))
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
            .child(inbox_btn)
            .child(
                Button::new("rail-skills")
                    .ghost()
                    .icon(theme::icon::SKILLS)
                    .tooltip(locale.text("nav.skills").to_owned())
                    .selected(in_skills)
                    .when(in_skills, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_skills(cx);
                    })),
            )
            .child(
                Button::new("rail-instructions")
                    .ghost()
                    .icon(theme::icon::SKILLS)
                    .tooltip(locale.text("instructions.title").to_owned())
                    .selected(in_instructions)
                    .when(in_instructions, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_instructions(cx);
                    })),
            )
            .child(
                Button::new("rail-search")
                    .ghost()
                    .icon(theme::icon::SEARCH)
                    .tooltip(locale.text("nav.sidebar.search").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.open_sidebar_search(window, cx);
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
                menu
            }))
            .child(
                Button::new("rail-add-project")
                    .ghost()
                    .icon(theme::icon::PLUS)
                    .tooltip(locale.text("nav.add_project").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.prompt_add_project(window, cx);
                    })),
            );

        if let Some(entry) = self
            .current()
            .filter(|e| matches!(e.mode, Mode::Project(_)))
        {
            let root = entry.root.clone();
            let tab = entry.tab;
            let run_live = entry.run_live;
            let run_attention = entry.run_attention;
            let thread_live = entry.thread_live;
            let thread_attention = entry.thread_attention;

            rail = rail.child(divider());
            for (item_tab, icon, key, item_live, item_attention) in [
                (
                    Tab::Threads,
                    theme::icon::PLUS,
                    "nav.new_thread",
                    thread_live,
                    thread_attention,
                ),
                (Tab::Tasks, theme::icon::CHECK_CIRCLE, "nav.tasks", false, 0),
                (
                    Tab::Runs,
                    theme::icon::PLAY,
                    "runs.title",
                    run_live,
                    run_attention,
                ),
            ] {
                let selected = !in_global && tab == item_tab;
                let mut tip = locale.text(key).to_owned();
                if item_attention > 0 {
                    tip = format!("{tip}: {}", locale.text("runs.status.awaiting_approval"));
                } else if item_live {
                    tip = format!("{tip}: {}", locale.text("runs.status.running"));
                }
                let root = root.clone();
                let id = SharedString::from(format!("rail-{item_tab:?}"));
                let btn = Button::new(id)
                    .ghost()
                    .icon(icon)
                    .tooltip(tip)
                    .selected(selected)
                    .when(selected, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.global_view = GlobalView::Project;
                        if let Some(i) = app.entry_index(&root) {
                            app.projects[i].tab = item_tab;
                            if item_tab == Tab::Threads {
                                app.projects[i].screens.threads.open_new();
                            }
                            cx.notify();
                        }
                    }));

                rail = rail.child(div().relative().child(btn).when(
                    item_attention > 0 || item_live,
                    |wrap| {
                        let tone = if item_attention > 0 {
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
                    },
                ));
            }
        }

        let settings_selected = self.global_view == GlobalView::Settings;
        rail = rail
            .child(div().flex_1())
            .child(self.sidebar_toggle_button(cx))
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
