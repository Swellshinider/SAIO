use super::*;

impl SaioApp {
    // ---- Rendering ---------------------------------------------------------

    pub(super) fn render_title_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let (running, attention) = self.fleet_summary();
        let attention_root = self
            .projects
            .iter()
            .find(|e| e.attention_count > 0)
            .or_else(|| self.projects.iter().find(|e| e.live))
            .map(|e| e.root.clone());

        let mut crumb = Breadcrumb::new().child(BreadcrumbItem::new("SAIO"));
        if self.global_view == GlobalView::Inbox {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.inbox").to_owned()));
        } else if self.global_view == GlobalView::Instructions {
            crumb = crumb.child(BreadcrumbItem::new(
                locale.text("instructions.title").to_owned(),
            ));
        } else if self.global_view == GlobalView::Skills {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.skills").to_owned()));
        } else if self.global_view == GlobalView::Settings {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.settings").to_owned()));
        } else if self.global_view == GlobalView::ReleaseNotes {
            crumb = crumb.child(BreadcrumbItem::new(
                locale.text("update.release_notes").to_owned(),
            ));
        } else if let Some(entry) = self.current() {
            crumb = crumb.child(BreadcrumbItem::new(entry.name()));
            if matches!(entry.mode, Mode::Project(_)) {
                let area = match (entry.tab, entry.settings_tab) {
                    (Tab::Threads, _) => {
                        if entry.screens.threads.shown_thread_id().is_some() {
                            locale.text("nav.threads")
                        } else {
                            locale.text("nav.new_thread")
                        }
                    }
                    (Tab::Tasks, _) => locale.text("nav.tasks"),
                    (Tab::Runs, _) => locale.text("runs.title"),
                    (Tab::Settings, SettingsTab::Agents) => locale.text("settings.agents"),
                    (Tab::Settings, SettingsTab::Workflows) => locale.text("settings.workflows"),
                    (Tab::Settings, SettingsTab::Policies) => locale.text("settings.policies"),
                };
                crumb = crumb.child(BreadcrumbItem::new(area.to_owned()));
            }
        }

        let toggle_icon = if self.sidebar_open {
            theme::icon::SIDEBAR_CLOSE
        } else {
            theme::icon::SIDEBAR_OPEN
        };
        let toggle_tip = locale.text(if self.sidebar_open {
            "nav.collapse"
        } else {
            "nav.expand"
        });

        let shortcut_label = if cfg!(target_os = "macos") {
            "⌘K"
        } else {
            "Ctrl+K"
        };

        TitleBar::new()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .pr(px(8.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                Button::new("titlebar-sidebar-toggle")
                                    .debug_selector(|| "titlebar-sidebar-toggle".into())
                                    .ghost()
                                    .xsmall()
                                    .icon(toggle_icon)
                                    .tooltip(toggle_tip.to_owned())
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.set_sidebar_open(!app.sidebar_open);
                                        cx.notify();
                                    })),
                            )
                            .child(crumb),
                    )
                    .child(
                        h_flex()
                            .id("titlebar-command-trigger")
                            .debug_selector(|| "titlebar-command-trigger".into())
                            .occlude()
                            .flex_1()
                            .min_w(px(140.0))
                            .max_w(px(280.0))
                            .h(px(24.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .border_1()
                            .border_color(s.border)
                            .hover(|st| st.bg(s.hover).border_color(s.border_strong))
                            .cursor_pointer()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_palette(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(s.muted)
                                            .truncate()
                                            .child(locale.text("nav.palette.trigger").to_owned()),
                                    ),
                            )
                            .child(Kbd::label(shortcut_label)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .when(running > 0 || attention > 0, |row| {
                                let tone = if attention > 0 {
                                    Tone::Warning
                                } else {
                                    Tone::Info
                                };
                                let label = if attention > 0 {
                                    locale.format(
                                        "nav.fleet_attention",
                                        &[("count", &attention.to_string())],
                                    )
                                } else {
                                    locale.format(
                                        "nav.fleet_running",
                                        &[("count", &running.to_string())],
                                    )
                                };
                                row.child(
                                    div()
                                        .id("titlebar-fleet-pill")
                                        .debug_selector(|| "titlebar-fleet-pill".into())
                                        .occlude()
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(root) = attention_root.clone() {
                                                app.open_active_run(root, cx);
                                            }
                                        }))
                                        .child(theme::badge(tone, label, cx)),
                                )
                            })
                            .when_some(self.render_titlebar_update_button(cx), |row, btn| {
                                row.child(btn)
                            }),
                    ),
            )
            .into_any_element()
    }

    /// VS Code-style accent `Update` button in the right-hand title bar cluster.
    fn render_titlebar_update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.update_state.shows_titlebar_button() {
            return None;
        }
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let label = match &self.update_state {
            UpdateState::Downloading {
                downloaded, total, ..
            } => {
                if let Some(pct) = total
                    .filter(|t| *t > 0)
                    .map(|t| ((*downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as u8)
                {
                    format!("{pct}%")
                } else {
                    locale.text("update.button_updating").to_owned()
                }
            }
            UpdateState::Verifying(_) => locale.text("update.button_updating").to_owned(),
            _ => locale.text("update.button").to_owned(),
        };

        Some(
            div()
                .id("titlebar-update-btn")
                .debug_selector(|| "titlebar-update-btn".into())
                .occlude()
                .h(px(22.0))
                .px(px(10.0))
                .rounded(px(4.0))
                .bg(s.accent)
                .hover(|st| st.opacity(0.9))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xFFFFFF))
                .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                    if app.update_button_hovered != *hovered {
                        app.update_button_hovered = *hovered;
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|app, _, _, cx| match app.update_state.clone() {
                    UpdateState::Available(release) => {
                        app.download_update(release, cx);
                    }
                    UpdateState::ReadyToRestart(_) => {
                        app.request_restart_to_update(cx);
                    }
                    UpdateState::ManualInstallRequired(_) => {
                        app.open_release_notes(cx);
                    }
                    _ => {
                        app.update_popover_pinned = !app.update_popover_pinned;
                        cx.notify();
                    }
                }))
                .child(label)
                .into_any_element(),
        )
    }

    /// Floating VS Code-style update hover card positioned directly below the title bar button.
    pub(super) fn render_update_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open =
            self.update_button_hovered || self.update_card_hovered || self.update_popover_pinned;
        if !open || !self.update_state.shows_titlebar_button() {
            return None;
        }
        let release = self.update_state.release()?;
        let s = theme::surfaces(cx);
        let locale = self.locale;

        let heading = match &self.update_state {
            UpdateState::Available(_) => locale.text("update.available_title"),
            UpdateState::Downloading { .. } => locale.text("update.downloading_title"),
            UpdateState::Verifying(_) => locale.text("update.verifying"),
            UpdateState::ReadyToRestart(_) => locale.text("update.restart_title"),
            UpdateState::ManualInstallRequired(_) => locale.text("update.manual_install_title"),
            _ => locale.text("update.available_title"),
        };

        let current_line = locale.format(
            "update.current_version",
            &[("version", &update::current_version_label())],
        );
        let latest_line = locale.format(
            "update.latest_version",
            &[("version", &release.display_version())],
        );
        let released_line = if release.published_at.is_empty() {
            None
        } else {
            let formatted = update::format_release_date(&release.published_at, locale);
            Some(locale.format("update.released_on", &[("date", &formatted)]))
        };

        let progress_ratio = match &self.update_state {
            UpdateState::Downloading {
                downloaded,
                total: Some(total),
                ..
            } if *total > 0 => Some((*downloaded as f32 / *total as f32).clamp(0.0, 1.0)),
            _ => None,
        };

        let primary_action = match &self.update_state {
            UpdateState::Available(info) => {
                let rel = info.clone();
                Some(
                    Button::new("update-popover-download")
                        .debug_selector(|| "update-popover-download".into())
                        .primary()
                        .small()
                        .label(locale.text("update.download").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.download_update(rel.clone(), cx);
                        })),
                )
            }
            UpdateState::ReadyToRestart(_) => Some(
                Button::new("update-popover-restart")
                    .debug_selector(|| "update-popover-restart".into())
                    .primary()
                    .small()
                    .label(locale.text("update.restart_now").to_owned())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.request_restart_to_update(cx);
                    })),
            ),
            UpdateState::ManualInstallRequired(staged) => {
                let cmd = match &staged.apply_mode {
                    ApplyMode::ManualInstall { command_hint } => command_hint.clone(),
                    _ => staged.artifact_path.display().to_string(),
                };
                Some(
                    Button::new("update-popover-copy-cmd")
                        .debug_selector(|| "update-popover-copy-cmd".into())
                        .primary()
                        .small()
                        .icon(theme::icon::COPY)
                        .label(locale.text("update.copy_command").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                            app.toasts
                                .push(app.locale.text("common.copied"), Tone::Success);
                            app.dismiss_update_popover();
                            cx.notify();
                        })),
                )
            }
            _ => None,
        };

        // Top-right container with an invisible 8px top hover bridge overlapping the title bar
        // so moving the cursor from the `Update` pill into the card never drops hover.
        Some(
            div()
                .id("update-popover-wrapper")
                .debug_selector(|| "update-popover-wrapper".into())
                .absolute()
                .top(px(28.0))
                .right(px(12.0))
                .pt(px(8.0))
                .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                    if app.update_card_hovered != *hovered {
                        app.update_card_hovered = *hovered;
                        cx.notify();
                    }
                }))
                .child(
                    v_flex()
                        .id("update-popover-card")
                        .debug_selector(|| "update-popover-card".into())
                        .occlude()
                        .w(px(340.0))
                        .p(px(16.0))
                        .gap(px(14.0))
                        .rounded(px(10.0))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border_strong)
                        .shadow_xl()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading.to_owned()),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(14.0))
                                .child(ui::release_notes::brand_emblem(44.0, cx))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .child("SAIO"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(current_line),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(latest_line),
                                        )
                                        .when_some(released_line, |col, line| {
                                            col.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(s.muted)
                                                    .truncate()
                                                    .child(line),
                                            )
                                        }),
                                ),
                        )
                        .when_some(progress_ratio, |card, ratio| {
                            card.child(
                                div()
                                    .w_full()
                                    .h(px(4.0))
                                    .rounded_full()
                                    .bg(s.border)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded_full()
                                            .bg(s.accent),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .pt(px(2.0))
                                .child(
                                    Button::new("update-popover-release-notes")
                                        .debug_selector(|| "update-popover-release-notes".into())
                                        .secondary()
                                        .small()
                                        .label(locale.text("update.release_notes").to_owned())
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            app.open_release_notes(cx);
                                        })),
                                )
                                .when_some(primary_action, |row, btn| row.child(btn)),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_close_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let project = self
            .project_close
            .as_ref()
            .and_then(|root| self.entry(root));
        let asking = match self.quit {
            Quit::Asking => true,
            Quit::Idle if project.is_some() => true,
            Quit::Stopping => false,
            Quit::Idle | Quit::Leaving => return None,
        };
        let s = theme::surfaces(cx);
        let overlay_bg = cx.theme().overlay;

        let card = if asking {
            let (title, body, action) = if let Some(entry) = project {
                (
                    self.locale
                        .format("nav.close_project_title", &[("name", &entry.name())]),
                    "nav.close_project_body",
                    "nav.stop_project",
                )
            } else {
                (
                    self.locale.text("nav.close_window_title").to_owned(),
                    "nav.close_window_body",
                    "nav.stop_window",
                )
            };
            theme::card(cx)
                .w(px(460.0))
                .gap(px(14.0))
                .shadow_xl()
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(self.locale.text(body).to_owned()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(s.border)
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("close-guard-stay")
                                .secondary()
                                .label(self.locale.text("runs.close.stay").to_owned())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.answer(Answer::Stay, cx);
                                })),
                        )
                        .child(
                            Button::new("close-guard-stop")
                                .danger()
                                .label(self.locale.text(action).to_owned())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.answer(Answer::Stop, cx);
                                })),
                        ),
                )
        } else {
            theme::card(cx).w(px(420.0)).shadow_xl().child(
                h_flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(Spinner::new().small())
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.text)
                            .child(self.locale.text("nav.window_closing").to_owned()),
                    ),
            )
        };

        Some(
            div()
                .id("close-guard-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(overlay_bg)
                .flex()
                .items_center()
                .justify_center()
                .when(asking, |backdrop| {
                    backdrop.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, _, _, cx| {
                            app.answer(Answer::Stay, cx);
                        }),
                    )
                })
                .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }
}
