//! Log header, test results, agent transcript, raw log and events tabs.

use super::*;
use crate::theme::px;

mod activity;

// ---- Shared log/transcript header & test results ---------------------------

struct LogHeadResult {
    header: AnyElement,
    has_tail: bool,
}

fn render_log_head(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> LogHeadResult {
    let s = theme::surfaces(cx);
    let (node_opt, files, shown_file, has_tail, tail_cut) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.files.clone(),
            data.log.shown.clone(),
            data.log.tail.is_some(),
            data.log.tail.as_ref().is_some_and(|t| t.cut),
        )
    };

    let Some(node) = node_opt else {
        return LogHeadResult {
            header: div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(theme::empty_state(
                    theme::icon::INFO,
                    locale.text("runs.log.title").to_owned(),
                    locale.text("runs.log.choose").to_owned(),
                    None,
                    cx,
                ))
                .into_any_element(),
            has_tail: false,
        };
    };

    let mut head = v_flex().w_full().gap(px(8.0));

    let mut top_row = h_flex()
        .w_full()
        .items_center()
        .gap(px(10.0))
        .child(theme::mono_chip(node.clone(), cx));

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
        top_row = top_row.child(
            Button::new("runs-log-file-picker")
                .outline()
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

    head = head.child(top_row);

    // Failure cause comes before any line, so a step with no log still says why it stopped.
    let node_state = run.node(&node);
    let mut explained = false;
    if let Some(code) = node_state.and_then(|n| n.failure.as_ref()) {
        head = head.child(theme::notice(
            Tone::Danger,
            lookup(locale, "runs.code", code),
            cx,
        ));
        explained = true;
    }

    if let Some(state) = node_state
        && run
            .flow
            .nodes
            .iter()
            .any(|n| n.id == node && n.kind == NodeKind::TestPipeline)
        && let Some(test_el) =
            render_test_results(app, index, &run.id, state, root, "inspector", cx)
    {
        head = head.child(test_el);
        explained = true;
    }

    if !has_tail {
        if !(files.is_empty() && explained) {
            let key = if files.is_empty() {
                "runs.log.empty"
            } else {
                "runs.log.unreadable"
            };
            head = head.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text(key).to_owned()),
            );
        }
        return LogHeadResult {
            header: head.into_any_element(),
            has_tail: false,
        };
    }

    if tail_cut {
        head = head.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.log.cut").to_owned()),
        );
    }

    LogHeadResult {
        header: head.into_any_element(),
        has_tail: true,
    }
}

fn render_test_results(
    app: &mut SaioApp,
    index: usize,
    run_id: &str,
    node: &NodeState,
    root: &Path,
    scope: &str,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let Some(raw) = node.reports.first() else {
        return test_step_finished(node).then(|| {
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.tests.none").to_owned())
                .into_any_element()
        });
    };

    let parsed = app.projects[index].screens.runs.parsed_test_report(raw);
    let Some(report) = parsed.as_ref() else {
        return test_step_finished(node).then(|| {
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.tests.none").to_owned())
                .into_any_element()
        });
    };

    let mut box_el = v_flex()
        .w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("runs.tests.title").to_owned()),
        );

    for (n, result) in report.results.iter().enumerate() {
        let code = result.exit_code.map_or("-".to_owned(), |c| c.to_string());
        let head_text = locale.format(
            "runs.tests.command",
            &[("command", &logs::plain(&result.command)), ("code", &code)],
        );
        let (tone, key) = if result.passed {
            (Tone::Success, "runs.tests.passed")
        } else {
            (Tone::Danger, "runs.tests.failed")
        };
        let fold_key = format!("run:{run_id}:test:{}:{}:{n}", node.node_id, node.round);
        let default_open = !result.passed;
        let open = app.projects[index]
            .screens
            .runs
            .fold_open(&fold_key, default_open);
        let root_fold = root.to_path_buf();
        let key_fold = fold_key.clone();

        let mut cmd_card = v_flex()
            .w_full()
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .p(px(8.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .id(ElementId::Name(format!("cmd-{scope}-{fold_key}").into()))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_fold) {
                            app.projects[idx]
                                .screens
                                .runs
                                .toggle_fold(key_fold.clone(), default_open);
                            cx.notify();
                        }
                    }))
                    .child(
                        Icon::new(if open {
                            theme::icon::CHEVRON_DOWN
                        } else {
                            theme::icon::CHEVRON_RIGHT
                        })
                        .xsmall()
                        .text_color(s.muted),
                    )
                    .child(theme::badge(tone, locale.text(key).to_owned(), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(s.text)
                            .truncate()
                            .child(head_text),
                    ),
            );

        if open {
            let mut out = v_flex()
                .w_full()
                .pl(px(18.0))
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(s.secondary)
                .gap(px(2.0));
            for line in result.output.lines() {
                out = out.child(div().child(logs::plain(line)));
            }
            cmd_card = cmd_card.child(out);
        }
        box_el = box_el.child(cmd_card);
    }

    if report.not_run > 0 {
        let count = report.not_run.to_string();
        let text = locale.format("runs.tests.not_run", &[("count", &count)]);
        box_el = box_el.child(div().text_xs().text_color(s.muted).child(text));
    }

    Some(box_el.into_any_element())
}

// ---- Center Stream: Agent transcript (Antigravity editorial layout) --------

pub(super) fn render_agent_stream(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    said: &[String],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let (node_opt, has_tail, tail_cut, files_empty, shown_file) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.tail.is_some(),
            data.log.tail.as_ref().is_some_and(|t| t.cut),
            data.log.files.is_empty(),
            data.log.shown.clone(),
        )
    };

    let Some(node) = node_opt else {
        return theme::empty_state(
            theme::icon::INFO,
            locale.text("runs.log.title").to_owned(),
            locale.text("runs.log.choose").to_owned(),
            None,
            cx,
        )
        .into_any_element();
    };

    let mut feed = v_flex().w_full().gap(px(12.0));
    let node_state = run.node(&node);
    if crate::run::revision::can_request(run, &node) {
        return div()
            .debug_selector(|| "runs-gate-hint".into())
            .text_sm()
            .text_color(s.secondary)
            .child(locale.text("runs.stream.gate_hint").to_owned())
            .into_any_element();
    }
    let running = node_state
        .is_some_and(|node| activity::owner_running(run.status, node, shown_file.as_ref()));

    let mut explained = false;
    if let Some(code) = node_state.and_then(|n| n.failure.as_ref()) {
        // `said` are the steps whose failure the caller already states above.
        if !said.contains(&node) {
            feed = feed.child(theme::notice(
                Tone::Danger,
                lookup(locale, "runs.code", code),
                cx,
            ));
        }
        explained = true;
    }

    if let Some(state) = node_state
        && run
            .flow
            .nodes
            .iter()
            .any(|n| n.id == node && n.kind == NodeKind::TestPipeline)
        && let Some(test_el) = render_test_results(app, index, &run.id, state, root, "stream", cx)
    {
        feed = feed.child(test_el);
        explained = true;
    }

    if !has_tail {
        if !(files_empty && explained) {
            let key = if running {
                "runs.stream.no_activity"
            } else if files_empty {
                "runs.log.empty"
            } else {
                "runs.log.unreadable"
            };
            feed = feed.child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(12.0))
                    .when(running, |row| row.child(Spinner::new().xsmall()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.muted)
                            .child(locale.text(key).to_owned()),
                    ),
            );
        }
        return feed.into_any_element();
    }

    if tail_cut {
        feed = feed.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.log.cut").to_owned()),
        );
    }

    let runs = &app.projects[index].screens.runs;
    let data = runs.data.as_ref().unwrap();

    if data.log.chat.is_empty() {
        let tail_empty = data.log.tail.as_ref().is_none_or(|t| t.lines.is_empty());
        let key = if running {
            "runs.stream.no_activity"
        } else if tail_empty {
            "runs.log.empty"
        } else {
            "runs.chat.empty"
        };
        return feed
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(12.0))
                    .when(running, |row| row.child(Spinner::new().xsmall()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.muted)
                            .child(locale.text(key).to_owned()),
                    ),
            )
            .into_any_element();
    }

    let (round, instance) = data
        .log
        .shown
        .as_ref()
        .map_or((0, 0), |f| (f.round, f.instance));
    let chat = &data.log.chat;
    let attempt_running = activity::attempt_running(chat, running);
    let mut group_live = false;
    let mut i = 0;
    while i < chat.len() {
        let key = format!("run:{}:chat:{node}:{round}:{instance}:{i}", run.id);
        if activity::is_activity(&chat[i]) {
            let group = activity::group(chat, i, attempt_running);
            group_live |= group.live;
            feed = feed.child(activity::render_group(
                runs, chat, &group, &key, root, locale, cx,
            ));
            i = group.end;
        } else {
            feed = feed.child(render_chat_entry(
                runs, &chat[i], &key, false, root, locale, cx,
            ));
            i += 1;
        }
    }
    if attempt_running && !group_live {
        feed = feed.child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(Spinner::new().xsmall()),
        );
    }

    feed.into_any_element()
}

fn render_chat_entry(
    runs: &State,
    entry: &Entry,
    fold_key: &str,
    live: bool,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    match entry {
        Entry::Text(text) => div()
            .w_full()
            .min_w_0()
            .child(markdown::render(
                &format!("run-text-{fold_key}"),
                text,
                false,
                locale,
                cx,
            ))
            .into_any_element(),
        Entry::Thinking(text) => {
            let key = if live {
                "runs.chat.thinking_live"
            } else {
                "runs.chat.thinking"
            };
            let open = runs.fold_open(fold_key, false);
            let root_fold = root.to_path_buf();
            let key_fold = fold_key.to_owned();
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .id(ElementId::Name(format!("think-{fold_key}").into()))
                        .items_center()
                        .gap(px(6.0))
                        .py(px(2.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(idx) = app.entry_index(&root_fold) {
                                app.projects[idx]
                                    .screens
                                    .runs
                                    .toggle_fold(key_fold.clone(), false);
                                cx.notify();
                            }
                        }))
                        .child(
                            Icon::new(if open {
                                theme::icon::CHEVRON_DOWN
                            } else {
                                theme::icon::CHEVRON_RIGHT
                            })
                            .xsmall()
                            .text_color(s.muted),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.muted)
                                .child(locale.text(key).to_owned()),
                        ),
                )
                .when(open, |this| {
                    this.child(
                        div()
                            .ml(px(6.0))
                            .pl(px(14.0))
                            .border_l_2()
                            .border_color(s.border)
                            .child(markdown::render(
                                &format!("run-think-{fold_key}"),
                                text,
                                true,
                                locale,
                                cx,
                            )),
                    )
                })
                .into_any_element()
        }
        Entry::Tool(tool) => render_tool_row(runs, tool, fold_key, root, locale, cx),
        Entry::Started { model } => {
            let mut text = locale.text("runs.chat.started").to_owned();
            if !model.is_empty() {
                text = format!("{text} · {model}");
            }
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .py(px(4.0))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(s.muted)
                        .child(text),
                )
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .into_any_element()
        }
        Entry::Finished {
            failed,
            turns,
            cost,
            message,
        } => {
            let key = if *failed {
                "runs.chat.failed"
            } else {
                "runs.chat.finished"
            };
            let mut text = locale.text(key).to_owned();
            if let Some(turns) = turns {
                let t = locale.format("runs.chat.turns", &[("n", &turns.to_string())]);
                text = format!("{text} · {t}");
            }
            if let Some(cost) = cost {
                text = format!("{text} · ${cost:.2}");
            }
            v_flex()
                .w_full()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.0))
                        .child(theme::status_dot(
                            if *failed { Tone::Danger } else { Tone::Success },
                            cx,
                        ))
                        .child(div().text_xs().text_color(s.muted).child(text)),
                )
                .when_some(message.as_ref(), |this, msg| {
                    this.child(theme::notice(Tone::Danger, msg.clone(), cx))
                })
                .into_any_element()
        }
        Entry::Raw(text) => div()
            .w_full()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.secondary)
            .child(text.clone())
            .into_any_element(),
        Entry::Full => div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("runs.chat.full").to_owned())
            .into_any_element(),
        Entry::Cut => div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("runs.chat.cut").to_owned())
            .into_any_element(),
    }
}

fn render_tool_row(
    runs: &State,
    tool: &Tool,
    fold_key: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let tone = match tool.state {
        ToolState::Running => Tone::Info,
        ToolState::Done => Tone::Success,
        ToolState::Failed => Tone::Danger,
    };
    let indicator: AnyElement = if tool.state == ToolState::Running {
        Spinner::new().xsmall().into_any_element()
    } else {
        theme::status_dot(tone, cx).into_any_element()
    };
    let open = runs.fold_open(fold_key, false);
    let root_fold = root.to_path_buf();
    let key_fold = fold_key.to_owned();

    v_flex()
        .w_full()
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .id(ElementId::Name(format!("tool-{fold_key}").into()))
                .w_full()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(idx) = app.entry_index(&root_fold) {
                        app.projects[idx]
                            .screens
                            .runs
                            .toggle_fold(key_fold.clone(), false);
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(if open {
                        theme::icon::CHEVRON_DOWN
                    } else {
                        theme::icon::CHEVRON_RIGHT
                    })
                    .xsmall()
                    .text_color(s.muted),
                )
                .child(indicator)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.text)
                        .child(tool.name.clone()),
                )
                .when(!tool.summary.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(s.muted)
                            .truncate()
                            .child(tool.summary.clone()),
                    )
                }),
        )
        .when(open, |this| {
            this.child(render_chat_block(
                locale.text("runs.chat.input"),
                &tool.input,
                None,
                cx,
            ))
            .when_some(tool.output.as_ref(), |this, output| {
                this.child(render_chat_block(
                    locale.text("runs.chat.output"),
                    output,
                    Some(fold_key),
                    cx,
                ))
            })
        })
        .into_any_element()
}

fn render_chat_block(title: &str, text: &str, output_key: Option<&str>, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    let block = div()
        .w_full()
        .p(px(10.0))
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(s.secondary)
        .child(text.to_owned());
    let block = if let Some(key) = output_key {
        let viewport_selector = format!("runs-tool-output-{key}");
        let content_selector = format!("runs-tool-output-content-{key}");
        let height = px(crate::ui::activity::OUTPUT_MAX_HEIGHT);
        div()
            .w_full()
            .max_h(height)
            .debug_selector(move || viewport_selector.clone())
            .child(
                block
                    .max_h(height)
                    .debug_selector(move || content_selector.clone())
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("run-tool-output-{key}"))),
            )
            .into_any_element()
    } else {
        block.into_any_element()
    };
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(div().text_xs().text_color(s.muted).child(title.to_owned()))
        .child(block)
        .into_any_element()
}

// ---- Inspector / Focus Tab: Raw log ----------------------------------------

pub(super) fn render_log_tab(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let head = render_log_head(app, index, run, root, locale, cx);
    if !head.has_tail {
        return v_flex().w_full().child(head.header).into_any_element();
    }

    let s = theme::surfaces(cx);
    let runs = &app.projects[index].screens.runs;
    let lines = runs
        .data
        .as_ref()
        .and_then(|d| d.log.tail.as_ref())
        .map(|t| t.lines.as_slice())
        .unwrap_or(&[]);

    if lines.is_empty() {
        return v_flex()
            .w_full()
            .gap(px(8.0))
            .child(head.header)
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("runs.log.empty").to_owned()),
            )
            .into_any_element();
    }

    let mut content = v_flex()
        .w_full()
        .gap(px(2.0))
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(s.secondary);
    for line in lines {
        content = content.child(div().w_full().child(line.clone()));
    }
    let content = content.debug_selector(|| "runs-log-content".into());

    let scroll = runs.log_scroll.clone();
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(head.header)
        .child(
            div()
                .w_full()
                .max_h(px(640.0))
                .p(px(12.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.canvas)
                .border_1()
                .border_color(s.border)
                .child(
                    widgets::scroll_area(
                        "runs-log-bounce",
                        &scroll,
                        div()
                            .id("runs-log-scroll")
                            .w_full()
                            .max_h(px(600.0))
                            .track_scroll(&scroll)
                            .overflow_y_scroll()
                            .lock_scroll_axis()
                            .child(content),
                    )
                    .debug_selector(|| "runs-log".into())
                    .w_full(),
                ),
        )
        .into_any_element()
}

// ---- Inspector / Focus Tab: Events timeline --------------------------------

pub(super) fn render_events_tab(
    app: &SaioApp,
    index: usize,
    locale: Locale,
    cx: &App,
) -> AnyElement {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    if data.events.is_empty() {
        return theme::empty_state(
            theme::icon::INFO,
            locale.text("runs.events.title").to_owned(),
            locale.text("runs.events.none").to_owned(),
            None,
            cx,
        )
        .into_any_element();
    }

    let s = theme::surfaces(cx);
    let mut timeline = v_flex()
        .w_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .overflow_hidden();

    for (row_idx, event) in data.events.iter().rev().take(MAX_EVENTS).enumerate() {
        let detail = event
            .detail
            .as_deref()
            .map(|d| event_detail(locale, event.kind, d));
        let actor_label = lookup(locale, "runs.actor", actor_key(event.actor));
        let event_label = lookup(locale, "runs.event", event_key(event.kind));
        let mut meta = vec![actor_label];
        if let Some(node) = event.node_id.as_deref() {
            meta.push(node.to_owned());
        }
        if let Some(d) = detail {
            meta.push(d);
        }

        timeline = timeline.child(
            v_flex()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(2.0))
                .when(row_idx > 0, |el| el.border_t_1().border_color(s.border))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .truncate()
                                .child(event_label),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.muted)
                                .child(clock(&event.at)),
                        ),
                )
                .child(div().text_xs().text_color(s.muted).child(meta.join(" · "))),
        );
    }

    v_flex()
        .w_full()
        .pb(px(16.0))
        .child(timeline)
        .into_any_element()
}
