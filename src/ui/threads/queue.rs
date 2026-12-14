//! Queued operator messages panel.

use super::actions::commit_queue_edit;
use super::inputs::is_primary_enter;
use super::*;
use crate::theme::px;

pub(super) fn queued_preview(text: &str) -> String {
    const MAX_PREVIEW_CHARS: usize = 200;
    let collapsed = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[inline(never)]
fn render_queued_panel_header(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let active = thread.status.is_active();
    let budget_blocked = thread.status == ThreadStatus::BudgetExceeded;
    let has_sup = app.projects[index].threads.is_some();

    let count_str = thread.queued_messages.len().to_string();
    let header_title = locale.format("threads.queue.title", &[("count", count_str.as_str())]);
    let status_hint = if active {
        locale.text("threads.queue.auto_hint")
    } else if budget_blocked {
        locale.text("threads.queue.paused_budget")
    } else {
        locale.text("threads.queue.paused_hint")
    };
    let status_el = if budget_blocked {
        theme::badge(Tone::Warning, status_hint.to_owned(), cx).into_any_element()
    } else {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(status_hint.to_owned())
            .into_any_element()
    };

    let r_clear = root.clone();
    let tid_clear = thread.id.clone();
    let clear_btn = Button::new("thread-queue-clear")
        .ghost()
        .xsmall()
        .label(locale.text("threads.queue.clear").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, window, cx| {
            if let Some(i) = app.entry_index(&r_clear)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::ClearQueue {
                    thread_id: tid_clear.clone(),
                });
                let was_editing = app.projects[i]
                    .screens
                    .threads
                    .editing_queue
                    .take()
                    .is_some();
                app.projects[i].screens.threads.queue_edit_draft.clear();
                app.projects[i].screens.threads.queue_edit_input = None;
                if was_editing {
                    let focus = app.focus_handle();
                    window.focus(&focus, cx);
                }
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        }));

    let tid_next = thread.id.clone();
    let send_next_btn = (!active).then(|| {
        Button::new("thread-queue-send-next")
            .primary()
            .xsmall()
            .icon(theme::icon::PLAY)
            .label(locale.text("threads.queue.send_next").to_owned())
            .disabled(budget_blocked || !has_sup)
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&root)
                    && let Some(sup) = &app.projects[i].threads
                {
                    sup.send(ThreadCommand::SendNextQueued {
                        thread_id: tid_next.clone(),
                    });
                    app.schedule_poll_if_needed(cx);
                    cx.notify();
                }
            }))
    });

    h_flex()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(header_title),
                )
                .child(status_el),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(clear_btn)
                .when_some(send_next_btn, |el, btn| el.child(btn)),
        )
        .into_any_element()
}

#[inline(never)]
fn render_queued_item_edit_row(
    app: &SaioApp,
    index: usize,
    idx: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let has_sup = app.projects[index].threads.is_some();
    let queue_edit_input = app.projects[index]
        .screens
        .threads
        .queue_edit_input
        .as_ref()
        .map(|(e, _)| e.clone());
    let edit_draft_empty = app.projects[index]
        .screens
        .threads
        .queue_edit_draft
        .trim()
        .is_empty();
    let r_cancel = root.clone();

    let cancel_btn = Button::new(("thread-queue-edit-cancel", idx))
        .ghost()
        .xsmall()
        .label(locale.text("common.cancel").to_owned())
        .on_click(cx.listener(move |app, _, window, cx| {
            if let Some(i) = app.entry_index(&r_cancel) {
                app.projects[i].screens.threads.editing_queue = None;
                app.projects[i].screens.threads.queue_edit_draft.clear();
                app.projects[i].screens.threads.queue_edit_input = None;
                let focus = app.focus_handle();
                window.focus(&focus, cx);
                cx.notify();
            }
        }));
    let r_save_submit = root.clone();
    let r_save_key = root.clone();
    let save_btn = Button::new(("thread-queue-edit-save", idx))
        .primary()
        .xsmall()
        .label(locale.text("common.save").to_owned())
        .disabled(edit_draft_empty || !has_sup)
        .on_click(cx.listener(move |app, _, window, cx| {
            commit_queue_edit(app, &root, window, cx);
        }));

    v_flex()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .gap(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
            commit_queue_edit(app, &r_save_submit, window, cx);
            cx.stop_propagation();
        }))
        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            if is_primary_enter(event) {
                commit_queue_edit(app, &r_save_key, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .border_1()
                .border_color(s.border)
                .bg(s.canvas)
                .px(px(8.0))
                .py(px(4.0))
                .when_some(queue_edit_input, |el, input| {
                    el.child(
                        Textarea::new(&input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(64.0)),
                    )
                }),
        )
        .child(
            h_flex()
                .w_full()
                .justify_end()
                .gap(px(6.0))
                .child(cancel_btn)
                .child(save_btn),
        )
        .into_any_element()
}

#[inline(never)]
fn render_queued_item_row(
    app: &SaioApp,
    index: usize,
    thread_id: &str,
    idx: usize,
    qm: &QueuedMessage,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let has_sup = app.projects[index].threads.is_some();

    let r_edit = root.clone();
    let tid_edit = thread_id.to_owned();
    let mid_edit = qm.id.clone();
    let text_edit = qm.text.clone();
    let edit_btn = Button::new(("thread-queue-edit", idx))
        .ghost()
        .xsmall()
        .label(locale.text("common.edit").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_edit) {
                app.projects[i].screens.threads.editing_queue =
                    Some((tid_edit.clone(), mid_edit.clone()));
                app.projects[i].screens.threads.queue_edit_draft = text_edit.clone();
                app.projects[i].screens.threads.queue_edit_input = None;
                cx.notify();
            }
        }));

    let tid_remove = thread_id.to_owned();
    let mid_remove = qm.id.clone();
    let remove_btn = Button::new(("thread-queue-remove", idx))
        .ghost()
        .xsmall()
        .icon(theme::icon::CLOSE)
        .tooltip(locale.text("common.remove").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::RemoveQueuedMessage {
                    thread_id: tid_remove.clone(),
                    message_id: mid_remove.clone(),
                });
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        }));

    h_flex()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .gap(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .items_center()
        .child(theme::chip(format!("{}", idx + 1), cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .text_sm()
                        .text_color(s.text)
                        .child(queued_preview(&qm.text)),
                )
                .when(!qm.attachments.is_empty(), |col| {
                    col.child(h_flex().flex_wrap().gap(px(4.0)).children(
                        qm.attachments.iter().map(|path| {
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(s.elevated)
                                .border_1()
                                .border_color(s.border)
                                .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                                .child(
                                    div()
                                        .max_w(px(300.0))
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(s.muted)
                                        .truncate()
                                        .child(path.clone()),
                                )
                        }),
                    ))
                }),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .child(edit_btn)
                .child(remove_btn),
        )
        .into_any_element()
}

#[inline(never)]
pub(super) fn render_queued_messages_panel(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let editing_id = app.projects[index]
        .screens
        .threads
        .editing_queue
        .as_ref()
        .filter(|(tid, _)| tid == &thread.id)
        .map(|(_, mid)| mid.clone());

    let header = render_queued_panel_header(app, index, thread, cx);
    let mut rows = Vec::with_capacity(thread.queued_messages.len());
    for (idx, qm) in thread.queued_messages.iter().enumerate() {
        let row = if editing_id.as_deref() == Some(qm.id.as_str()) {
            render_queued_item_edit_row(app, index, idx, cx)
        } else {
            render_queued_item_row(app, index, &thread.id, idx, qm, cx)
        };
        rows.push(row);
    }

    v_flex()
        .w_full()
        .mb(px(10.0))
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(s.border)
        .bg(s.surface)
        .overflow_hidden()
        .child(header)
        .child(
            div()
                .id("thread-queue-list")
                .w_full()
                .max_h(px(220.0))
                .overflow_y_scrollbar()
                .child(v_flex().w_full().children(rows)),
        )
        .into_any_element()
}
