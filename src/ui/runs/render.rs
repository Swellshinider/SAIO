//! The Runs screen: entity sync, the screen, its problem banner and the run's top bar.

use super::*;
use crate::theme::px;

// ---- GPUI Screen -----------------------------------------------------------

/// Ensures GPUI inputs (question textareas, limit extend steppers, resizable split) stay in
/// sync with the current run snapshot without recreating them on every render.
fn sync_entities(app: &mut SaioApp, index: usize, window: &mut Window, cx: &mut Context<SaioApp>) {
    let root = app.projects[index].root.clone();

    if app.projects[index].screens.runs.split.is_none() {
        app.projects[index].screens.runs.split = Some(cx.new(|_| ResizableState::default()));
    }

    let Some(run) = app.projects[index]
        .screens
        .runs
        .data
        .as_ref()
        .and_then(Data::run)
        .cloned()
    else {
        return;
    };
    app.projects[index]
        .screens
        .runs
        .revisions
        .reconcile_run(&run);

    // Prune drafts & textarea entities for answered or gone questions on this run.
    let run_id_for_q = run.id.clone();
    let active_questions: Vec<AnswerKey> = run
        .nodes
        .iter()
        .filter(|node| node.status == NodeStatus::AwaitingAnswer)
        .flat_map(|node| {
            let run_id = run_id_for_q.clone();
            let node_id = node.node_id.clone();
            let round = node.round;
            node.agent_instances
                .iter()
                .enumerate()
                .filter_map(move |(i, inst)| {
                    inst.question.as_ref()?;
                    Some((
                        run_id.clone(),
                        node_id.clone(),
                        QuestionTarget {
                            instance: i as u32,
                            round,
                            question: inst.question_id,
                        },
                    ))
                })
        })
        .collect();

    {
        let runs = &mut app.projects[index].screens.runs;
        runs.answers
            .retain(|k, _| k.0 != run.id || active_questions.contains(k));
        runs.answer_inputs
            .retain(|k, _| k.0 == run.id && active_questions.contains(k));
    }

    for key in active_questions {
        let exists = app.projects[index]
            .screens
            .runs
            .answer_inputs
            .contains_key(&key);
        if exists {
            continue;
        }
        let initial = app.projects[index]
            .screens
            .runs
            .answers
            .entry(key.clone())
            .or_default()
            .clone();
        let placeholder = app.locale.text("runs.questions.answer").to_owned();
        let entity = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let root_sub = root.to_path_buf();
        let key_sub = key.clone();
        let sub = cx.subscribe(&entity, move |app, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let text = input.read(cx).value().to_string();
                if let Some(idx) = app.entry_index(&root_sub) {
                    app.projects[idx]
                        .screens
                        .runs
                        .answers
                        .insert(key_sub.clone(), text);
                    cx.notify();
                }
            }
        });
        let runs = &mut app.projects[index].screens.runs;
        runs.answer_inputs.insert(key, (entity, sub));
    }

    // Sync limit-extension NumberInputs for blocked limit_exceeded nodes.
    let active_extends: Vec<ExtendKey> = run
        .nodes
        .iter()
        .filter(|node| can_extend(&run, &node.node_id))
        .map(|node| (run.id.clone(), node.node_id.clone()))
        .collect();

    app.projects[index]
        .screens
        .runs
        .extend_inputs
        .retain(|k, _| active_extends.contains(k));

    for key in active_extends {
        let exists = app.projects[index]
            .screens
            .runs
            .extend_inputs
            .contains_key(&key);
        if exists {
            continue;
        }
        let val = *app.projects[index]
            .screens
            .runs
            .extend
            .entry(key.clone())
            .or_insert(EXTEND_BY);
        let entity = cx.new(|cx| InputState::new(window, cx).default_value(val.to_string()));
        let root_change = root.to_path_buf();
        let key_change = key.clone();
        let sub_change = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let raw = input.read(cx).value().to_string();
                    if let Ok(parsed) = raw.trim().parse::<u32>() {
                        let clamped = parsed.clamp(1, MAX_LIMIT_EXTENSION);
                        if let Some(idx) = app.entry_index(&root_change) {
                            app.projects[idx]
                                .screens
                                .runs
                                .extend
                                .insert(key_change.clone(), clamped);
                            cx.notify();
                        }
                    }
                }
                InputEvent::Blur => {
                    if let Some(idx) = app.entry_index(&root_change) {
                        let stored = *app.projects[idx]
                            .screens
                            .runs
                            .extend
                            .entry(key_change.clone())
                            .or_insert(EXTEND_BY);
                        let raw = input.read(cx).value().to_string();
                        let next = raw
                            .trim()
                            .parse::<u32>()
                            .map(|v| v.clamp(1, MAX_LIMIT_EXTENSION))
                            .unwrap_or(stored);
                        app.projects[idx]
                            .screens
                            .runs
                            .extend
                            .insert(key_change.clone(), next);
                        let canonical = next.to_string();
                        if raw != canonical {
                            input.update(cx, |state, cx| {
                                state.set_value(canonical, window, cx);
                            });
                        }
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        let root_step = root.to_path_buf();
        let key_step = key.clone();
        let sub_step = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = event;
                let Some(idx) = app.entry_index(&root_step) else {
                    return;
                };
                let current = *app.projects[idx]
                    .screens
                    .runs
                    .extend
                    .entry(key_step.clone())
                    .or_insert(EXTEND_BY);
                let next = match action {
                    StepAction::Increment => current.saturating_add(10).min(MAX_LIMIT_EXTENSION),
                    StepAction::Decrement => current.saturating_sub(10).max(1),
                };
                app.projects[idx]
                    .screens
                    .runs
                    .extend
                    .insert(key_step.clone(), next);
                input.update(cx, |state, cx| {
                    state.set_value(next.to_string(), window, cx);
                });
                cx.notify();
            },
        );
        let runs = &mut app.projects[index].screens.runs;
        runs.extend_inputs
            .insert(key, (entity, [sub_change, sub_step]));
    }

    // Follow live output: a log that came on screen opens at its end, and later lines are
    // followed only from the end, so reading higher up stays put.
    let inspector_open = app.inspector_open;
    let runs = &mut app.projects[index].screens.runs;
    if let Some(opened) = runs.new_output.take()
        && let Some(data) = &runs.data
    {
        let running = data
            .node
            .as_deref()
            .and_then(|n| run.node(n))
            .is_some_and(|n| n.status == NodeStatus::Running);
        // The other center tabs share the column's handle and are not output.
        let chat_shown = inspector_open || runs.tab == Tab::Agent;
        if running
            && ((opened && chat_shown) || widgets::at_end(&runs.chat_scroll, theme::scale(cx)))
        {
            runs.chat_scroll.scroll_to_bottom();
        }
        if running && (opened || widgets::at_end(&runs.log_scroll, theme::scale(cx))) {
            runs.log_scroll.scroll_to_bottom();
        }
    }
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();

    // Refresh store snapshot if stale or due.
    let next_wait = {
        let app_store = app.app_store.as_ref();
        let toasts = &mut app.toasts;
        let entry = &mut app.projects[index];
        let ProjectEntry {
            root: project_root,
            runner,
            mode,
            screens,
            ..
        } = entry;
        match mode {
            Mode::Project(ws) => {
                let mut ctx = Ctx {
                    ws,
                    app_store,
                    locale,
                    toasts,
                    root: project_root,
                    runner: runner.as_ref(),
                };
                screens.runs.refresh(&mut ctx)
            }
            _ => None,
        }
    };

    // If initial load failed (`data.is_none()`), schedule a one-shot retry timer.
    let needs_retry_timer = app.projects[index].screens.runs.data.is_none();
    if needs_retry_timer && app.projects[index].screens.runs.retry_task.is_none() {
        let wait = next_wait.unwrap_or(RETRY);
        let root_retry = root.to_path_buf();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(idx) = app.entry_index(&root_retry) {
                    app.projects[idx].screens.runs.retry_task = None;
                    cx.notify();
                }
            });
        });
        app.projects[index].screens.runs.retry_task = Some(task);
    } else if !needs_retry_timer {
        app.projects[index].screens.runs.retry_task = None;
    }

    // Keep start-form task/workflow picks valid on every render.
    let start_opts = {
        let runs = &mut app.projects[index].screens.runs;
        let data = runs.data.take();
        let opts = data.as_ref().map(|d| start_options(runs, d));
        runs.data = data;
        opts
    };

    sync_entities(app, index, window, cx);
    automation::sync_entities(app, index, window, cx);

    let starting = app.projects[index]
        .runner
        .as_ref()
        .is_some_and(Runner::starting);
    let has_runner = app.projects[index].runner.is_some();
    let has_data = app.projects[index].screens.runs.data.is_some();
    let start_open = app.projects[index].screens.runs.start_open;
    let problem = app.projects[index].screens.runs.problem.clone();
    let problem_node = app.projects[index].screens.runs.problem_node.clone();
    let s = theme::surfaces(cx);

    let mut page = v_flex().relative().size_full().bg(s.canvas);

    if !has_data {
        if let Some(key) = problem {
            page = page.child(render_problem_banner(
                &key,
                &problem_node,
                &root,
                locale,
                cx,
            ));
        }
        return page.into_any_element();
    }

    let (skipped, runs_empty, run_opt, queue_strip) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.skipped,
            data.runs.is_empty(),
            data.run().cloned(),
            queue::render_queue_strip(data, &root, locale, cx),
        )
    };
    triggers::ensure_trigger_inputs(app, index, window, cx);
    let triggers_strip = triggers::render_triggers_strip(app, index, &root, locale, cx);

    if let Some(run) = run_opt.filter(|_| !runs_empty) {
        let (active_id, tab, inspector_tab) = {
            let runs = &app.projects[index].screens.runs;
            (
                runs.data.as_ref().and_then(|d| d.active.clone()),
                runs.tab,
                runs.inspector_tab,
            )
        };
        let others = other_active(active_id.as_deref(), &run, starting);
        let inspector_open = app.inspector_open;

        let top_bar = render_run_top_bar(&run, others, starting, inspector_open, &root, locale, cx);
        let auto_card = automation::render_card(app, index, &root, locale, cx);

        let stream_pane = render_stream_column(
            app,
            index,
            &run,
            &root,
            locale,
            problem.as_deref(),
            &problem_node,
            skipped,
            inspector_open,
            tab,
            cx,
        );

        let workspace: AnyElement = if inspector_open {
            let split_state = app.projects[index]
                .screens
                .runs
                .split
                .clone()
                .expect("split initialized in sync_entities");
            let inspector_pane =
                render_inspector_pane(app, index, &run, &root, locale, inspector_tab, cx);
            let initial_inspector_width = app.inspector_width;
            let app_handle = cx.entity().clone();
            h_resizable("runs-inspector-split")
                .with_state(&split_state)
                .on_resize(move |state, _window, cx| {
                    let st = state.read(cx);
                    if !st.is_resizing()
                        && let Some(right) = st.sizes().get(1)
                    {
                        let width = f32::from(*right) / theme::scale(cx);
                        app_handle.update(cx, |app, cx| {
                            app.remember_inspector_width(width);
                            cx.notify();
                        });
                    }
                })
                .child(resizable_panel().child(stream_pane))
                .child(
                    resizable_panel()
                        .size(theme::pixels(initial_inspector_width, cx))
                        .size_range(
                            theme::pixels(*INSPECTOR_RANGE.start(), cx)
                                ..theme::pixels(*INSPECTOR_RANGE.end(), cx),
                        )
                        .child(inspector_pane),
                )
                .into_any_element()
        } else {
            stream_pane
        };

        page = page
            .child(top_bar)
            .when_some(queue_strip, |p, strip| p.child(strip))
            .when_some(triggers_strip, |p, strip| p.child(strip))
            .child(auto_card)
            .child(div().flex_1().min_h_0().w_full().child(workspace));
    } else {
        let auto_card = automation::render_card(app, index, &root, locale, cx);
        page = page
            .when_some(queue_strip, |p, strip| p.child(strip))
            .when_some(triggers_strip, |p, strip| p.child(strip))
            .child(auto_card);
        let root_start = root.to_path_buf();
        let cta = has_runner.then(|| {
            Button::new("runs-empty-start")
                .primary()
                .small()
                .icon(theme::icon::PLAY)
                .label(locale.text("runs.start.button").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&root_start) {
                        app.projects[i].screens.runs.open_start_dialog();
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        if let Some(key) = problem {
            page = page.child(render_problem_banner(
                &key,
                &problem_node,
                &root,
                locale,
                cx,
            ));
        }
        if skipped > 0 {
            let count = skipped.to_string();
            let text = locale.format("runs.skipped", &[("count", &count)]);
            page = page.child(div().px(px(28.0)).pt(px(12.0)).child(theme::notice(
                Tone::Warning,
                text,
                cx,
            )));
        }
        page = page.child(v_flex().flex_1().items_center().justify_center().child(
            theme::empty_state(
                theme::icon::PLAY,
                locale.text("runs.empty.title").to_owned(),
                locale.text("runs.empty.body").to_owned(),
                cta,
                cx,
            ),
        ));
    }

    if start_open && let Some((tasks, flows)) = start_opts {
        let modal = render_start_dialog(
            app, index, &root, locale, starting, has_runner, &tasks, &flows, cx,
        );
        page = page.child(modal);
    }

    page.into_any_element()
}

pub(super) fn render_problem_banner(
    key: &str,
    problem_node: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let why = locale.format(key, &[("node", problem_node)]);
    let text = locale.format("runs.problem", &[("error", &why)]);
    let root_dismiss = root.to_path_buf();
    h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(theme::notice(Tone::Danger, text, cx)),
        )
        .child(
            Button::new("runs-dismiss-problem")
                .ghost()
                .small()
                .label(locale.text("runs.dismiss").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_dismiss, Act::Dismiss, cx);
                })),
        )
        .into_any_element()
}

/// Puts the shown run's Markdown summary on the clipboard.
pub(super) fn copy_run_summary(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let locale = app.locale;
    let Some(md) = app
        .entry(root)
        .and_then(|entry| entry.screens.runs.data.as_ref())
        .and_then(|data| data.run())
        .map(|run| crate::run::export::format_run_markdown(run, locale))
    else {
        return;
    };
    cx.write_to_clipboard(ClipboardItem::new_string(md));
    app.toasts
        .push(locale.text("runs.export.copied"), Tone::Success);
    cx.notify();
}

#[allow(clippy::too_many_arguments)]
fn render_run_top_bar(
    run: &Run,
    other_active: bool,
    starting: bool,
    inspector_open: bool,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let (tone, status) = run_badge(locale, run.status, run.is_blocked());
    let finished_steps = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Succeeded | NodeStatus::Skipped))
        .count();
    let total_steps = run.nodes.len();
    let compact_stats = format!(
        "{} · {finished_steps}/{total_steps}",
        run_cost(locale, run.totals.cost_usd, run.cost_unreported())
    );

    let identity = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(10.0))
        .child(theme::badge(tone, status, cx))
        .child(
            div()
                .min_w_0()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .truncate()
                .child(run.display_title()),
        )
        .child(
            div()
                .text_xs()
                .text_color(s.muted)
                .truncate()
                .child(run.flow.name.clone()),
        )
        .when(!run.branch.is_empty(), |row| {
            row.child(theme::mono_chip(run.branch.clone(), cx))
        });

    let mut actions = h_flex().flex_shrink_0().items_center().gap(px(6.0)).child(
        div()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.muted)
            .pr(px(4.0))
            .child(compact_stats),
    );

    if starting {
        actions = actions.child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(s.accent_soft)
                .child(Spinner::new().xsmall())
                .child(
                    div()
                        .text_xs()
                        .text_color(s.accent)
                        .child(locale.text("runs.starting").to_owned()),
                ),
        );
    }

    if can_cancel(run) {
        if run.status == RunStatus::Interrupted {
            let root_resume = root.to_path_buf();
            let run_id = run.id.clone();
            let allowed = can_resume(run, other_active);
            let mut resume_btn = Button::new("runs-resume")
                .primary()
                .xsmall()
                .disabled(!allowed)
                .label(locale.text("runs.action.resume").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(
                        app,
                        &root_resume,
                        Act::Send(Command::Resume(run_id.clone())),
                        cx,
                    );
                }));
            if other_active {
                resume_btn = resume_btn.tooltip(locale.text("runs.start.busy").to_owned());
            }
            actions = actions.child(resume_btn);
        }
        let root_ask = root.to_path_buf();
        actions = actions.child(
            Button::new("runs-cancel")
                .ghost()
                .xsmall()
                .label(locale.text("runs.action.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_ask, Act::AskCancel, cx);
                })),
        );
    }

    let root_new = root.to_path_buf();
    let inspector_icon = if inspector_open {
        theme::icon::INSPECTOR_CLOSE
    } else {
        theme::icon::INSPECTOR_OPEN
    };
    let inspector_tip = locale.text(if inspector_open {
        "runs.inspector.hide"
    } else {
        "runs.inspector.show"
    });

    let root_start_top = root.to_path_buf();
    let root_copy = root.to_path_buf();
    actions = actions
        .child(
            Button::new("runs-start-btn")
                .primary()
                .xsmall()
                .icon(theme::icon::PLAY)
                .label(locale.text("runs.start.button").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&root_start_top) {
                        app.projects[i].screens.runs.open_start_dialog();
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("runs-copy-summary")
                .ghost()
                .xsmall()
                .icon(theme::icon::COPY)
                .tooltip(locale.text("runs.export.copy").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    copy_run_summary(app, &root_copy, cx);
                })),
        )
        .child(
            Button::new("runs-new-btn")
                .ghost()
                .xsmall()
                .icon(theme::icon::PLUS)
                .tooltip(locale.text("nav.new_thread").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.open_new_workflow(root_new.clone(), cx);
                })),
        )
        .child(
            Button::new("runs-inspector-toggle")
                .ghost()
                .xsmall()
                .icon(inspector_icon)
                .tooltip(inspector_tip.to_owned())
                .selected(inspector_open)
                .when(inspector_open, |b| b.bg(s.active_row).text_color(s.text))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.set_inspector_open(!app.inspector_open);
                    cx.notify();
                })),
        );

    h_flex()
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .px(px(20.0))
        .border_b_1()
        .border_color(s.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(identity)
        .child(actions)
        .into_any_element()
}
