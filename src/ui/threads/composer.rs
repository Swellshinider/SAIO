//! Composer attachments, character hint, file picker popover, and the reply dock.

use super::actions::send_reply;
use super::conversation::copy_thread_transcript;
use super::inputs::{
    confirm_selected_file, is_primary_enter, open_manual_file_picker, pick_file_from_picker,
    request_workspace_files,
};
use super::queue::render_queued_messages_panel;
use super::reply_controls::render_reply_composer_card;
use super::*;

#[inline(never)]
pub(super) fn render_attach_button(
    app: &SaioApp,
    index: usize,
    id: &'static str,
    extra_disabled: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let count = app.projects[index]
        .screens
        .threads
        .current_attachments()
        .len();
    let max = app.registry.max_attachments as usize;
    let full = count >= max;
    let max_str = max.to_string();
    let tip = if full {
        locale.format("threads.files.limit_tip", &[("max", max_str.as_str())])
    } else {
        locale.text("threads.files.attach_tip").to_owned()
    };
    Button::new(id)
        .debug_selector(move || id.into())
        .ghost()
        .xsmall()
        .icon(theme::icon::FILE)
        .label(locale.text("threads.files.attach").to_owned())
        .tooltip(tip)
        .disabled(extra_disabled || full)
        .on_click(cx.listener(move |app, _, _, cx| {
            open_manual_file_picker(app, &root, cx);
        }))
        .into_any_element()
}

#[inline(never)]
pub(super) fn render_char_limit_hint(
    char_count: usize,
    locale: Locale,
    cx: &App,
) -> Option<AnyElement> {
    if char_count < CHAR_HINT_THRESHOLD {
        return None;
    }
    let tone = if char_count > MAX_OPERATOR_MESSAGE_CHARS {
        Tone::Danger
    } else {
        Tone::Warning
    };
    let tc = theme::tone_colors(tone, cx);
    let label = locale.format(
        "threads.composer.char_count",
        &[
            ("used", &char_count.to_string()),
            ("max", &MAX_OPERATOR_MESSAGE_CHARS.to_string()),
        ],
    );
    Some(
        div()
            .text_xs()
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(tc.fg)
            .child(label)
            .into_any_element(),
    )
}

#[inline(never)]
pub(super) fn render_composer_attachments(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let attachments = app.projects[index]
        .screens
        .threads
        .current_attachments()
        .to_vec();
    if attachments.is_empty() {
        return None;
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let count = attachments.len();
    let show_counter = count >= 5;
    let max = app.registry.max_attachments;

    Some(
        h_flex()
            .debug_selector(|| "composer-attachments-bar".into())
            .w_full()
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(2.0))
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(attachments.into_iter().enumerate().map(|(idx, path)| {
                let r_rem = root.clone();
                let p_rem = path.clone();
                let display = path.clone();
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(8.0))
                    .pr(px(3.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border_strong)
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .max_w(px(260.0))
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(s.text)
                            .truncate()
                            .child(display),
                    )
                    .child(
                        Button::new(("composer-attachment-remove", idx))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .tooltip(locale.text("threads.files.remove").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_rem) {
                                    app.projects[i].screens.threads.remove_attachment(&p_rem);
                                    cx.notify();
                                }
                            })),
                    )
            }))
            .when(show_counter, |row| {
                row.child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(s.muted)
                        .child(format!("{count}/{max}")),
                )
            })
            .into_any_element(),
    )
}

#[inline(never)]
pub(super) fn render_file_picker_popover(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let picker = &app.projects[index].screens.threads.file_picker;
    if !picker.open {
        return None;
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let mode = picker.mode;
    let loading = picker.loading;
    let truncated = picker.truncated;
    let query = picker.query.clone();
    let search_input = picker.search_input.as_ref().map(|(e, _)| e.clone());
    let matches = app.projects[index].screens.threads.filtered_picker_files();
    let selected = picker.selected.min(matches.len().saturating_sub(1));

    let r_refresh = root.clone();
    let r_close = root.clone();
    let header: AnyElement = match mode {
        Some(PickerMode::Manual) => h_flex()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(s.border)
            .items_center()
            .gap(px(6.0))
            .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
            .child(div().flex_1().min_w_0().when_some(search_input, |el, inp| {
                el.child(Input::new(&inp).appearance(false).bordered(false).xsmall())
            }))
            .child(
                Button::new("file-picker-refresh")
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::REFRESH)
                    .tooltip(locale.text("threads.changes.refresh").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_refresh) {
                            request_workspace_files(app, i, true, cx);
                            cx.notify();
                        }
                    })),
            )
            .child(Kbd::label("Esc"))
            .into_any_element(),
        _ => h_flex()
            .w_full()
            .px(px(12.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(s.border)
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.secondary)
                            .truncate()
                            .child(if query.is_empty() {
                                locale.text("threads.files.picker_title").to_owned()
                            } else {
                                format!("@{query}")
                            }),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(Kbd::label("↵"))
                    .child(Kbd::label("Esc"))
                    .child(
                        Button::new("file-picker-close")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_close) {
                                    let target = app.projects[i].screens.threads.selected.clone();
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .file_picker
                                        .close(target, true);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element(),
    };

    let body: AnyElement = if loading && matches.is_empty() {
        h_flex()
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .items_center()
            .gap(px(8.0))
            .child(Spinner::new().xsmall())
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.files.loading").to_owned()),
            )
            .into_any_element()
    } else if matches.is_empty() {
        div()
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("threads.files.empty").to_owned())
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .max_h(px(220.0))
            .overflow_y_scrollbar()
            .p(px(4.0))
            .gap(px(1.0))
            .children(matches.into_iter().enumerate().map(|(idx, path)| {
                let is_sel = idx == selected;
                let (dir_part, file_name) = match path.rsplit_once('/') {
                    Some((d, f)) => (Some(d.to_owned()), f.to_owned()),
                    None => (None, path.clone()),
                };
                let r_pick = root.clone();
                let p_pick = path.clone();
                h_flex()
                    .id(("file-picker-row", idx))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(if is_sel {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        pick_file_from_picker(app, &r_pick, p_pick.clone(), Some(window), cx);
                    }))
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .flex_shrink_0()
                            .child(file_name),
                    )
                    .when_some(dir_part, |row, dir| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(s.muted)
                                .truncate()
                                .child(dir),
                        )
                    })
            }))
            .into_any_element()
    };

    Some(
        v_flex()
            .debug_selector(|| "composer-file-picker".into())
            .w_full()
            .mb(px(6.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border_strong)
            .shadow_md()
            .overflow_hidden()
            .child(header)
            .child(body)
            .when(truncated, |col| {
                col.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(5.0))
                        .border_t_1()
                        .border_color(s.border)
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("threads.files.list_cut").to_owned()),
                )
            })
            .into_any_element(),
    )
}

#[inline(never)]
pub(super) fn render_reply_dock(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;

    if thread.archived {
        let root = app.projects[index].root.clone();
        let tid = thread.id.clone();
        let th_copy = thread.clone();
        let items_copy = items.to_vec();
        return div()
            .w_full()
            .px(px(28.0))
            .py(px(14.0))
            .border_t_1()
            .border_color(s.border)
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(theme::STREAM_MAX_WIDTH))
                    .mx_auto()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(theme::notice(
                        Tone::Neutral,
                        locale.text("threads.archived_notice").to_owned(),
                        cx,
                    )))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(
                                Button::new("thread-archived-copy")
                                    .secondary()
                                    .small()
                                    .icon(theme::icon::COPY)
                                    .label(locale.text("threads.copy_transcript").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        copy_thread_transcript(app, &th_copy, &items_copy, cx);
                                    })),
                            )
                            .child(
                                Button::new("thread-restore-archived")
                                    .debug_selector(|| "thread-restore-archived".into())
                                    .primary()
                                    .small()
                                    .label(locale.text("threads.restore").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&root)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Unarchive {
                                                thread_id: tid.clone(),
                                            });
                                            app.toasts.push(
                                                app.locale.text("threads.restored"),
                                                Tone::Success,
                                            );
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element();
    }

    let queue_panel = (!thread.queued_messages.is_empty())
        .then(|| render_queued_messages_panel(app, index, thread, cx));
    let file_picker = render_file_picker_popover(app, index, cx);
    let composer_card = render_reply_composer_card(app, index, thread, cx);
    let root = app.projects[index].root.clone();
    let r_down = root.clone();
    let r_up = root.clone();
    let r_enter = root.clone();
    let r_tab = root.clone();
    let r_submit = root.clone();
    let r_key = root.clone();
    let active = thread.status.is_active();
    let budget_blocked = thread.status == ThreadStatus::BudgetExceeded;

    div()
        .w_full()
        .px(px(28.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(s.border)
        .bg(s.canvas)
        .child(
            div()
                .w_full()
                .max_w(px(theme::STREAM_MAX_WIDTH))
                .mx_auto()
                .capture_action(cx.listener(move |app, _: &MoveDown, _, cx| {
                    if let Some(i) = app.entry_index(&r_down)
                        && app.projects[i].screens.threads.file_picker.open
                    {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &MoveUp, _, cx| {
                    if let Some(i) = app.entry_index(&r_up)
                        && app.projects[i].screens.threads.file_picker.open
                    {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(-1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &InputEnter, window, cx| {
                    if let Some(i) = app.entry_index(&r_enter)
                        && app.projects[i].screens.threads.file_picker.open
                        && confirm_selected_file(app, &r_enter, Some(window), cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &IndentInline, window, cx| {
                    if let Some(i) = app.entry_index(&r_tab)
                        && app.projects[i].screens.threads.file_picker.open
                        && confirm_selected_file(app, &r_tab, Some(window), cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
                    if let Some(i) = app.entry_index(&r_submit) {
                        if app.projects[i].screens.threads.file_picker.open
                            || app.projects[i].screens.threads.editing_queue.is_some()
                        {
                            return;
                        }
                        if active {
                            queue_reply(app, &r_submit, true, Some(window), cx);
                        } else if !budget_blocked {
                            send_reply(app, &r_submit, Some(window), cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                    let Some(i) = app.entry_index(&r_key) else {
                        return;
                    };
                    if app.projects[i].screens.threads.file_picker.open {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        let unmodified = !event.keystroke.modifiers.modified();
                        match event.keystroke.key.as_str() {
                            "down" if unmodified => {
                                app.projects[i]
                                    .screens
                                    .threads
                                    .file_picker
                                    .move_selection(1, count);
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "up" if unmodified => {
                                app.projects[i]
                                    .screens
                                    .threads
                                    .file_picker
                                    .move_selection(-1, count);
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "enter" | "tab"
                                if unmodified
                                    && confirm_selected_file(app, &r_key, Some(window), cx) =>
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    } else if is_primary_enter(event) {
                        if app.projects[i].screens.threads.editing_queue.is_some() {
                            return;
                        }
                        if active {
                            queue_reply(app, &r_key, true, Some(window), cx);
                        } else if !budget_blocked {
                            send_reply(app, &r_key, Some(window), cx);
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .when_some(queue_panel, |el, panel| el.child(panel))
                .when_some(file_picker, |el, pop| el.child(pop))
                .child(composer_card),
        )
        .into_any_element()
}
