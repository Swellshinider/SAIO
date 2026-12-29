use super::*;
use crate::theme::px;
use gpui_kit::base::FocusTrapElement as _;

impl SaioApp {
    fn travel_flow_edits(&mut self, undo: bool, cx: &mut Context<Self>) {
        if self.global_view == GlobalView::Workflows
            && !self.modal_active()
            && self.workflows_ui.time_travel(undo)
        {
            cx.notify();
        }
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_recents_probe();
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let recents: Vec<(PathBuf, String)> = self
            .valid_recents()
            .iter()
            .map(|r| (PathBuf::from(&r.path), r.name.clone()))
            .take(5)
            .collect();

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(32.0))
            .child(
                v_flex()
                    .w(px(500.0))
                    .max_w(px(520.0))
                    .gap(px(20.0))
                    .child(theme::empty_state(
                        theme::icon::FOLDER_OPEN,
                        locale.text("nav.welcome_title").to_owned(),
                        locale.text("nav.welcome_body").to_owned(),
                        Some(
                            Button::new("welcome-add-project")
                                .primary()
                                .icon(theme::icon::PLUS)
                                .label(locale.text("nav.add_project").to_owned())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.prompt_add_project(window, cx);
                                }))
                                .into_any_element(),
                        ),
                        cx,
                    ))
                    .when(!recents.is_empty(), |col| {
                        let mut rows = v_flex()
                            .w_full()
                            .rounded(px(theme::CARD_RADIUS))
                            .bg(s.surface)
                            .border_1()
                            .border_color(s.border)
                            .overflow_hidden();
                        for (idx, (path, name)) in recents.into_iter().enumerate() {
                            let display = path.display().to_string();
                            rows = rows.child(
                                h_flex()
                                    .id(("welcome-recent", idx))
                                    .w_full()
                                    .px(px(14.0))
                                    .py(px(12.0))
                                    .when(idx > 0, |el| el.border_t_1().border_color(s.border))
                                    .hover(|st| st.bg(s.hover))
                                    .cursor_pointer()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.start_open_project(path.clone(), cx);
                                    }))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                Icon::new(theme::icon::FOLDER)
                                                    .small()
                                                    .text_color(s.muted),
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(s.text)
                                                            .truncate()
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(s.muted)
                                                            .truncate()
                                                            .child(display),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        Icon::new(theme::icon::CHEVRON_RIGHT)
                                            .xsmall()
                                            .text_color(s.muted),
                                    ),
                            );
                        }
                        col.child(
                            v_flex()
                                .w_full()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.muted)
                                        .child(locale.text("nav.recent_projects").to_owned()),
                                )
                                .child(rows),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_body(
        &mut self,
        available_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.global_view == GlobalView::Inbox {
            return ui::inbox::render(self, window, cx);
        }
        if self.global_view == GlobalView::AgentsHub {
            return ui::agents_hub::render(self, window, cx);
        }
        if self.global_view == GlobalView::Workflows {
            return ui::workflows::render(self, window, cx);
        }
        if self.global_view == GlobalView::Settings {
            return ui::app_settings::render(self, available_width, window, cx);
        }
        if self.global_view == GlobalView::ReleaseNotes {
            return ui::release_notes::render(self, cx);
        }
        let Some(index) = self.current_index() else {
            return self.render_welcome(cx);
        };
        let s = theme::surfaces(cx);
        let locale = self.locale;

        match &self.projects[index].mode {
            Mode::Opening(worker) => {
                let label = locale.text(if worker.creating {
                    "nav.project_creating"
                } else {
                    "nav.project_opening"
                });
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(label.to_owned()),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Setup => return ui::setup::render(self, index, window, cx),
            Mode::Unavailable(error) => {
                let name = self.projects[index].name();
                let path = self.projects[index].root.display().to_string();
                let root = self.projects[index].root.clone();
                let err_text = ui::error_text(locale, error);
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .p(px(32.0))
                    .child(
                        theme::card(cx)
                            .w(px(500.0))
                            .max_w(px(540.0))
                            .gap(px(14.0))
                            .child(
                                v_flex()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(18.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(s.text)
                                            .child(name),
                                    )
                                    .child(theme::mono_chip(path, cx)),
                            )
                            .child(theme::notice(Tone::Danger, err_text, cx))
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child({
                                        let root_remove = root.clone();
                                        Button::new("unavailable-remove")
                                            .secondary()
                                            .label(locale.text("nav.remove_project").to_owned())
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.request_project_close(root_remove.clone(), cx);
                                            }))
                                    })
                                    .child({
                                        let root_retry = root.clone();
                                        Button::new("unavailable-retry")
                                            .primary()
                                            .icon(theme::icon::REFRESH)
                                            .label(locale.text("nav.retry_project").to_owned())
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(idx) = app.entry_index(&root_retry) {
                                                    app.start_retry_project(idx, cx);
                                                }
                                            }))
                                    }),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Closing(_) => {
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(locale.text("nav.project_closing").to_owned()),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Project(_) => {}
        }

        let tab = self.projects[index].tab;
        if self.projects[index].drawn != Some(tab) {
            if tab == Tab::Runs {
                self.projects[index].screens.runs.entered();
            } else if tab == Tab::Threads {
                self.projects[index].screens.threads.refresh();
            }
            self.projects[index].drawn = Some(tab);
        }

        match tab {
            Tab::Threads => ui::threads::render(self, index, window, cx),
            Tab::Tasks => ui::tasks::render(self, index, window, cx),
            Tab::Runs => ui::automations::render(self, index, window, cx),
            Tab::Settings => ui::settings::render(self, index, window, cx),
        }
    }
}

impl Render for SaioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_window_close && self.quit == Quit::Leaving {
            self.pending_window_close = false;
            window.remove_window();
            cx.quit();
        }
        self.focus_lost.get_or_insert_with(|| {
            cx.on_focus_lost(window, |app, window, cx| {
                window.focus(app.modal_focus.as_ref().unwrap_or(&app.focus_handle), cx);
            })
        });
        self.window = Some(window.window_handle());
        if std::mem::take(&mut self.pending_activate) {
            window.activate_window();
            window.focus(&self.focus_handle, cx);
        }

        let title = self.window_title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        self.toasts.flush(window, cx);

        let s = theme::surfaces(cx);
        let resize_state = self
            .sidebar_resize
            .get_or_insert_with(|| cx.new(|_| ResizableState::default()))
            .clone();

        let title_bar = self.render_title_bar(window, cx);

        let main_area: AnyElement = if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            div().flex_1().bg(s.canvas).into_any_element()
        } else {
            let viewport_width = theme::viewport_width(window, cx);
            let allow_expanded = self.global_view != GlobalView::Settings
                || self.sidebar_search_open
                || viewport_width - self.sidebar_width >= ui::app_settings::MIN_CONTENT_WIDTH;
            let show_expanded = self.sidebar_open && allow_expanded;
            let sidebar_width = if show_expanded {
                self.sidebar_width
            } else {
                RAIL_WIDTH
            };
            let body = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(s.canvas)
                .child(self.render_body(viewport_width - sidebar_width, window, cx));

            if show_expanded {
                let sidebar = self.render_sidebar_expanded(window, cx);
                let initial_width = self.sidebar_width;
                let app_handle = cx.entity().clone();
                h_resizable("saio-shell-split")
                    .with_state(&resize_state)
                    .on_resize(move |state, _window, cx| {
                        let st = state.read(cx);
                        if !st.is_resizing()
                            && let Some(first) = st.sizes().first()
                        {
                            let width = f32::from(*first) / theme::scale(cx);
                            app_handle.update(cx, |app, cx| {
                                if width < FOLD_THRESHOLD {
                                    app.set_sidebar_open(false);
                                } else {
                                    app.remember_sidebar_width(width, viewport_width);
                                }
                                cx.notify();
                            });
                        }
                    })
                    .child(
                        resizable_panel()
                            .size(theme::pixels(initial_width, cx))
                            .size_range(
                                theme::pixels(*SIDEBAR_RANGE.start(), cx)
                                    ..theme::pixels(*SIDEBAR_RANGE.end(), cx),
                            )
                            .child(sidebar),
                    )
                    .child(resizable_panel().child(body))
                    .into_any_element()
            } else {
                let rail = self.render_sidebar_rail(allow_expanded, cx);
                h_flex()
                    .size_full()
                    .child(rail)
                    .child(body)
                    .into_any_element()
            }
        };

        let update_popover = self.render_update_popover(cx);
        let palette_overlay = command_palette::render(self, window, cx);
        let modal = self
            .render_close_overlay(cx)
            .or_else(|| ui::confirm::render(self, cx));
        if modal.is_some() {
            let focus = self.modal_focus.get_or_insert_with(|| {
                self.focus_before_modal = window.focused(cx).map(|focus| focus.downgrade());
                cx.focus_handle()
            });
            if !focus.contains_focused(window, cx) {
                window.focus(focus, cx);
            }
        } else if self.modal_focus.take().is_some() {
            let previous = self
                .focus_before_modal
                .take()
                .and_then(|focus| focus.upgrade());
            window.focus(previous.as_ref().unwrap_or(&self.focus_handle), cx);
        }
        let modal_focus = self.modal_focus.clone();

        let app = cx.entity().clone();
        let zoom_listener = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && app.update(cx, |app, cx| app.zoom_wheel(ev, cx))
                    {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0();

        v_flex()
            .id("saio-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(s.canvas)
            .text_color(s.text)
            .child(zoom_listener)
            .on_action(cx.listener(|app, _: &OpenCommandPalette, window, cx| {
                if app.modal_active() {
                    return;
                }
                if app.palette.open {
                    app.close_palette(window, cx);
                } else {
                    app.open_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebar, _, cx| {
                if app.modal_active() {
                    return;
                }
                app.set_sidebar_open(!app.sidebar_open);
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &ToggleInspector, _, cx| {
                if app.modal_active() {
                    return;
                }
                app.set_inspector_open(!app.inspector_open);
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebarSearch, window, cx| {
                if app.modal_active() {
                    return;
                }
                if app.sidebar_open && app.sidebar_search_open {
                    app.close_sidebar_search(window, cx);
                } else {
                    app.open_sidebar_search(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &FindInThread, window, cx| {
                if app.modal_active() {
                    return;
                }
                if app.global_view == GlobalView::Project
                    && let Some(root) = app.selected.clone()
                    && let Some(idx) = app.entry_index(&root)
                    && app.projects[idx].tab == Tab::Threads
                    && app.projects[idx]
                        .screens
                        .threads
                        .shown_thread_id()
                        .is_some()
                {
                    ui::threads::toggle_thread_search(app, idx, window, cx);
                } else {
                    app.open_sidebar_search(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &UndoFlowEdit, _, cx| {
                app.travel_flow_edits(true, cx);
            }))
            .on_action(cx.listener(|app, _: &RedoFlowEdit, _, cx| {
                app.travel_flow_edits(false, cx);
            }))
            .on_action(cx.listener(|app, _: &DismissOverlay, window, cx| {
                let modal_shown = app.modal_focus.is_some();
                if app.quit == Quit::Stopping {
                    return;
                }
                if app.quit == Quit::Asking || app.project_close.is_some() {
                    app.answer(Answer::Stay, cx);
                } else if modal_shown && app.global_view == GlobalView::AgentsHub {
                    match app.agents_hub_tab {
                        AgentsHubTab::Roles => app.roles_ui.dismiss_confirm(),
                        AgentsHubTab::Skills => app.skills_ui.dismiss_confirm(),
                        AgentsHubTab::Instructions => app.instructions_ui.dismiss_confirm(),
                        AgentsHubTab::Agents => app.agents_ui.dismiss_confirm(),
                    }
                    cx.notify();
                } else if app.global_view == GlobalView::Workflows {
                    let was_picker = !modal_shown && app.workflows_ui.picker_open();
                    if app.workflows_ui.dismiss_overlay() {
                        if !modal_shown {
                            if was_picker
                                && let Some(fh) = app.workflows_ui.finish_picker_dismiss(window, cx)
                            {
                                window.focus(&fh, cx);
                            } else {
                                window.focus(&app.focus_handle, cx);
                            }
                        }
                        cx.notify();
                    } else {
                        // The canvas clears its selection with Escape.
                        cx.propagate();
                    }
                } else if !modal_shown && app.palette.open {
                    app.close_palette(window, cx);
                } else if !modal_shown
                    && (app.update_popover_pinned
                        || app.update_button_hovered
                        || app.update_card_hovered)
                {
                    app.dismiss_update_popover();
                    cx.notify();
                } else if !modal_shown && app.sidebar_search_open {
                    app.close_sidebar_search(window, cx);
                } else if app.global_view == GlobalView::Project
                    && let Some(root) = app.selected.clone()
                    && let Some(idx) = app.entry_index(&root)
                {
                    let tab = app.projects[idx].tab;
                    let was_file_picker =
                        tab == Tab::Threads && app.projects[idx].screens.threads.file_picker_open();
                    let handled = match tab {
                        Tab::Threads => {
                            let screens = &mut app.projects[idx].screens;
                            screens.runs.dismiss_conflict_confirm()
                                || screens.threads.dismiss_overlay()
                        }
                        Tab::Tasks => app.projects[idx].screens.tasks.dismiss_overlay(),
                        Tab::Runs => {
                            app.projects[idx].screens.runs.dismiss_overlay()
                                || ui::automations::leave(
                                    app,
                                    idx,
                                    ui::automations::Then::Close,
                                    cx,
                                )
                        }
                        Tab::Settings => false,
                    };
                    if handled {
                        if !modal_shown {
                            if was_file_picker {
                                ui::threads::focus_active_composer(app, idx, window, cx);
                            } else {
                                window.focus(&app.focus_handle, cx);
                            }
                        }
                        cx.notify();
                    }
                }
            }))
            .child(title_bar)
            .child(div().flex_1().min_h_0().w_full().child(main_area))
            .when_some(update_popover, |root, overlay| root.child(overlay))
            .when_some(palette_overlay, |root, overlay| root.child(overlay))
            .when_some(modal.zip(modal_focus), |root, (overlay, focus)| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(overlay)
                        .focus_trap("saio-modal", &focus),
                )
            })
    }
}
