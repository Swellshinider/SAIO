//! Scrolling to new output, the limit inputs and copying a run's summary.

use super::*;

/// Scrolls `chat` and the raw log to new output of the running step, from their end only.
pub(super) fn follow_output(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    chat: &ScrollHandle,
    cx: &App,
) {
    let runs = &mut app.projects[index].screens.runs;
    if let Some(opened) = runs.new_output.take()
        && let Some(data) = &runs.data
    {
        let running = data
            .node
            .as_deref()
            .and_then(|n| run.node(n))
            .is_some_and(|n| n.status == NodeStatus::Running);
        if running && widgets::at_end(chat, theme::scale(cx)) {
            chat.scroll_to_bottom();
        }
        if running && (opened || widgets::at_end(&runs.log_scroll, theme::scale(cx))) {
            runs.log_scroll.scroll_to_bottom();
        }
    }
}

/// The limit inputs of the steps of `shown` that stopped at their limit, and only those.
pub(super) fn sync_extend_inputs(
    app: &mut SaioApp,
    index: usize,
    shown: &[&Run],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    // Sync limit-extension NumberInputs for blocked limit_exceeded nodes.
    let active_extends: Vec<ExtendKey> = shown
        .iter()
        .flat_map(|run| {
            run.nodes
                .iter()
                .filter(|node| can_extend(run, &node.node_id))
                .map(|node| (run.id.clone(), node.node_id.clone()))
        })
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
}

/// Puts a run's Markdown summary on the clipboard.
pub(crate) fn copy_run_summary(app: &mut SaioApp, run: &Run, cx: &mut Context<SaioApp>) {
    let md = crate::run::export::format_run_markdown(run, app.locale);
    cx.write_to_clipboard(ClipboardItem::new_string(md));
    app.toasts
        .push(app.locale.text("runs.export.copied"), Tone::Success);
    cx.notify();
}
