//! The stream column and the inspector pane of a run's detail.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_stream_column(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    problem: Option<&str>,
    problem_node: &str,
    skipped: usize,
    confirm_cancel: bool,
    inspector_open: bool,
    tab: Tab,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let asking = confirm_cancel && can_cancel(run);

    let (active_node, files, shown_file) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.files.clone(),
            data.log.shown.clone(),
        )
    };

    let mut step_pills = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(4.0))
        .overflow_x_scrollbar();

    for node in &run.nodes {
        let selected = active_node.as_deref() == Some(node.node_id.as_str());
        let tone = node_tone(node.status);
        let r_pick = root.to_path_buf();
        let nid = node.node_id.clone();
        let indicator: AnyElement = if node.status == NodeStatus::Running {
            Spinner::new().xsmall().into_any_element()
        } else {
            theme::status_dot(tone, cx).into_any_element()
        };
        step_pills = step_pills.child(
            h_flex()
                .id(SharedString::from(format!("stream-step-{}", node.node_id)))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .flex_shrink_0()
                .bg(if selected {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &r_pick, Act::Node(nid.clone()), cx);
                }))
                .child(indicator)
                .child(
                    div()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { s.text } else { s.secondary })
                        .child(node.node_id.clone()),
                ),
        );
    }

    let mut sub_controls = h_flex().flex_shrink_0().items_center().gap(px(6.0));
    if files.len() > 1 {
        let current_label = shown_file
            .as_ref()
            .map(|f| {
                locale.format(
                    "runs.log.file",
                    &[
                        ("instance", &f.instance.to_string()),
                        ("round", &f.round.to_string()),
                    ],
                )
            })
            .unwrap_or_default();
        let files_menu = files.clone();
        let shown_menu = shown_file.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        sub_controls = sub_controls.child(
            Button::new("runs-stream-file-picker")
                .ghost()
                .xsmall()
                .dropdown_caret(true)
                .label(current_label)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for file in &files_menu {
                        let name = locale.format(
                            "runs.log.file",
                            &[
                                ("instance", &file.instance.to_string()),
                                ("round", &file.round.to_string()),
                            ],
                        );
                        let checked = shown_menu.as_ref() == Some(file);
                        let picked = file.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(
                            move |_, _, cx| {
                                view_item.update(cx, |app, cx| {
                                    dispatch_act(app, &root_item, Act::Log(picked.clone()), cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        );
    }

    if !inspector_open {
        let root_tab = root.to_path_buf();
        sub_controls = sub_controls.child(
            TabBar::new("runs-center-tabs")
                .segmented()
                .xsmall()
                .selected_index(tab.index())
                .on_click(cx.listener(move |app, selected: &usize, _, cx| {
                    if let Some(idx) = app.entry_index(&root_tab) {
                        let picked = Tab::from_index(*selected);
                        app.projects[idx].screens.runs.tab = picked;
                        match picked {
                            Tab::Overview => {
                                app.projects[idx].screens.runs.inspector_tab =
                                    InspectorTab::Overview;
                            }
                            Tab::Log => {
                                app.projects[idx].screens.runs.inspector_tab = InspectorTab::Log;
                            }
                            Tab::Events => {
                                app.projects[idx].screens.runs.inspector_tab = InspectorTab::Events;
                            }
                            Tab::Agent => {}
                        }
                        cx.notify();
                    }
                }))
                .children(
                    Tab::ALL
                        .iter()
                        .map(|t| UiTab::new().label(locale.text(t.key()).to_owned())),
                ),
        );
    }

    let step_bar = h_flex()
        .w_full()
        .px(px(20.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(s.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(step_pills)
        .child(sub_controls);

    let center_mode = if inspector_open { Tab::Agent } else { tab };

    let approval_cards = render_approvals(app, index, run, root, locale, cx);
    let resume_cards = render_interrupted_agents(run, root, locale, cx);
    let question_dock = render_questions(app, index, run, root, locale, cx);

    let mut column = v_flex()
        .w_full()
        .max_w(px(theme::STREAM_MAX_WIDTH))
        .gap(px(16.0));

    if let Some(key) = problem {
        column = column.child(render_problem_banner(key, problem_node, root, locale, cx));
    }
    if skipped > 0 {
        let count = skipped.to_string();
        let text = locale.format("runs.skipped", &[("count", &count)]);
        column = column.child(theme::notice(Tone::Warning, text, cx));
    }
    if asking {
        column = column.child(theme::notice(
            Tone::Danger,
            locale.text("runs.cancel.confirm").to_owned(),
            cx,
        ));
    }
    if let Some(cause) = &run.cause {
        let text = locale.format(
            "runs.meta.cause",
            &[("cause", &lookup(locale, "runs.code", cause))],
        );
        column = column.child(theme::notice(Tone::Danger, text, cx));
    }
    let (failures, more_failures) = header_failure_notices(locale, run);
    for notice in failures {
        column = column.child(theme::notice(Tone::Danger, notice, cx));
    }
    if let Some(more) = more_failures {
        column = column.child(div().text_xs().text_color(s.muted).child(more));
    }

    for card in approval_cards {
        column = column.child(card);
    }
    column = column.child(crate::ui::plan_revision::render_history(app, run, cx));
    for card in resume_cards {
        column = column.child(card);
    }

    let primary_body = match center_mode {
        Tab::Agent => render_agent_stream(app, index, run, root, locale, cx),
        Tab::Overview => render_overview(app, index, run, root, locale, cx),
        Tab::Log => render_log_tab(app, index, run, root, locale, cx),
        Tab::Events => render_events_tab(app, index, locale, cx),
    };
    column = column.child(primary_body);

    let scroll = app.projects[index].screens.runs.chat_scroll.clone();
    let stream_scroll = div()
        .id("runs-chat-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(&scroll)
        .overflow_y_scroll()
        .lock_scroll_axis()
        .child(
            v_flex()
                .w_full()
                .items_center()
                .px(px(28.0))
                .py(px(20.0))
                .child(column)
                .child(div().h(px(16.0))),
        );

    let bottom_dock: Option<AnyElement> = if !question_dock.is_empty() {
        let mut dock_col = v_flex()
            .w_full()
            .max_w(px(theme::STREAM_MAX_WIDTH))
            .gap(px(10.0));
        for card in question_dock {
            dock_col = dock_col.child(card);
        }
        Some(
            v_flex()
                .w_full()
                .max_h(px(320.0))
                .overflow_y_scrollbar()
                .flex_shrink_0()
                .items_center()
                .border_t_1()
                .border_color(s.border)
                .bg(s.canvas)
                .px(px(28.0))
                .py(px(12.0))
                .child(dock_col)
                .into_any_element(),
        )
    } else if matches!(
        run.status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
    ) {
        let r_another = root.to_path_buf();
        Some(
            h_flex()
                .w_full()
                .flex_shrink_0()
                .px(px(24.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(header_meta_text(locale, run)),
                )
                .child(
                    Button::new("runs-start-another")
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::PLUS)
                        .label(locale.text("runs.stream.start_another").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_new_workflow(r_another.clone(), cx);
                        })),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.canvas)
        .child(step_bar)
        .child(
            widgets::scroll_area("runs-chat-bounce", &scroll, stream_scroll)
                .debug_selector(|| "runs-stream".into())
                .flex_1()
                .min_h_0()
                .w_full(),
        )
        .when_some(bottom_dock, |col, dock| col.child(dock))
        .into_any_element()
}

pub(super) fn render_inspector_pane(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    active_tab: InspectorTab,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let root_tab = root.to_path_buf();

    let tab_bar = TabBar::new("runs-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(active_tab.index())
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(idx) = app.entry_index(&root_tab) {
                app.projects[idx].screens.runs.inspector_tab = InspectorTab::from_index(*selected);
                cx.notify();
            }
        }))
        .children(
            InspectorTab::ALL
                .iter()
                .map(|t| UiTab::new().label(locale.text(t.key()).to_owned())),
        );

    let body = match active_tab {
        InspectorTab::Overview => render_overview(app, index, run, root, locale, cx),
        InspectorTab::Log => render_log_tab(app, index, run, root, locale, cx),
        InspectorTab::Events => render_events_tab(app, index, locale, cx),
    };

    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .child(
            h_flex()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .border_b_1()
                .border_color(s.border)
                .items_center()
                .child(tab_bar),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .p(px(14.0))
                .child(body),
        )
        .into_any_element()
}
