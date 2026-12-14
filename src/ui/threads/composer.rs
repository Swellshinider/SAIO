//! Composer attachments, character hint, file picker popover, and the reply dock.

use super::context_picker::{
    confirm_context_selection, context_open, handle_context_key, move_context_selection,
    render_context_picker,
};
use super::conversation::copy_thread_transcript;
use super::inputs::{confirm_selected_file, handle_composer_enter, pick_file_from_picker};
use super::queue::render_queued_messages_panel;
use super::reply_controls::render_reply_composer_card;
use super::*;
use crate::theme::px;

fn composer_is_composing(app: &SaioApp, index: usize, cx: &App) -> bool {
    let state = &app.projects[index].screens.threads;
    let input = if state.selected.is_some() {
        &state.reply_input
    } else {
        &state.prompt_input
    };
    input
        .as_ref()
        .is_some_and(|(input, _)| input.read(cx).is_composing())
}

pub(super) fn move_picker_selection(
    app: &mut SaioApp,
    index: usize,
    delta: isize,
    cx: &mut Context<SaioApp>,
) -> bool {
    if composer_is_composing(app, index, cx) {
        return false;
    }
    if context_open(app, index) {
        move_context_selection(app, index, delta, cx);
    } else if app.projects[index].screens.threads.file_picker.open {
        let count = app.projects[index]
            .screens
            .threads
            .filtered_picker_files()
            .len();
        app.projects[index]
            .screens
            .threads
            .file_picker
            .move_selection(delta, count);
        cx.notify();
    } else {
        return false;
    }
    cx.stop_propagation();
    true
}

pub(super) fn confirm_picker_selection(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> bool {
    if composer_is_composing(app, index, cx) {
        return false;
    }
    if context_open(app, index) {
        confirm_context_selection(app, index, window, cx);
    } else if app.projects[index].screens.threads.file_picker.open {
        let root = app.projects[index].root.clone();
        confirm_selected_file(app, &root, Some(window), cx);
    } else {
        return false;
    }
    cx.stop_propagation();
    true
}

/// Key bindings dispatch actions before the raw-key fallback on some platforms.
pub(super) fn handle_enter_action(
    app: &mut SaioApp,
    index: usize,
    secondary: bool,
    shift: bool,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let key = match (secondary, shift, cfg!(target_os = "macos")) {
        (true, true, true) => "cmd-shift-enter",
        (true, true, false) => "ctrl-shift-enter",
        (true, false, true) => "cmd-enter",
        (true, false, false) => "ctrl-enter",
        (false, true, _) => "shift-enter",
        (false, false, _) => "enter",
    };
    let event = KeyDownEvent {
        keystroke: Keystroke::parse(key).expect("composer Enter key binding"),
        is_held: false,
        prefer_character_input: false,
    };
    handle_composer_key(app, index, &event, window, cx);
}

pub(super) fn handle_composer_key(
    app: &mut SaioApp,
    index: usize,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let state = &app.projects[index].screens.threads;
    let input = if state.selected.is_some() {
        &state.reply_input
    } else {
        &state.prompt_input
    };
    if !input
        .as_ref()
        .is_some_and(|(input, _)| input.read(cx).focus_handle(cx).is_focused(window))
    {
        return;
    }
    if event.prefer_character_input || composer_is_composing(app, index, cx) {
        return;
    }
    if handle_context_key(app, index, event, window, cx) {
        return;
    }
    if app.projects[index].screens.threads.file_picker.open && !event.keystroke.modifiers.modified()
    {
        let consumed = match event.keystroke.key.as_str() {
            "up" => move_picker_selection(app, index, -1, cx),
            "down" => move_picker_selection(app, index, 1, cx),
            "enter" | "tab" => confirm_picker_selection(app, index, window, cx),
            _ => false,
        };
        if consumed {
            window.prevent_default();
            return;
        }
    }
    handle_composer_enter(app, index, event, window, cx);
}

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
    let loading = picker.loading;
    let truncated = picker.truncated;
    let query = picker.query.clone();
    let matches = app.projects[index].screens.threads.filtered_picker_files();
    let selected = picker.selected.min(matches.len().saturating_sub(1));

    let r_close = root.clone();
    let header: AnyElement = h_flex()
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
        .into_any_element();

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
    let context_picker = render_context_picker(app, index, cx);
    let composer_card = render_reply_composer_card(app, index, thread, cx);
    let root = app.projects[index].root.clone();
    let r_down = root.clone();
    let r_up = root.clone();
    let r_enter = root.clone();
    let r_tab = root.clone();
    let r_submit = root.clone();
    let r_key = root.clone();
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
                    if let Some(i) = app.entry_index(&r_down) {
                        move_picker_selection(app, i, 1, cx);
                    }
                }))
                .capture_action(cx.listener(move |app, _: &MoveUp, _, cx| {
                    if let Some(i) = app.entry_index(&r_up) {
                        move_picker_selection(app, i, -1, cx);
                    }
                }))
                .capture_action(cx.listener(move |app, action: &InputEnter, window, cx| {
                    if let Some(i) = app.entry_index(&r_enter) {
                        handle_enter_action(app, i, action.secondary, action.shift, window, cx);
                    }
                }))
                .capture_action(cx.listener(move |app, _: &IndentInline, window, cx| {
                    if let Some(i) = app.entry_index(&r_tab) {
                        confirm_picker_selection(app, i, window, cx);
                    }
                }))
                .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
                    if let Some(i) = app.entry_index(&r_submit) {
                        handle_enter_action(app, i, true, false, window, cx);
                    }
                }))
                .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                    if let Some(i) = app.entry_index(&r_key) {
                        handle_composer_key(app, i, event, window, cx);
                    }
                }))
                .when_some(queue_panel, |el, panel| el.child(panel))
                .when_some(file_picker, |el, pop| el.child(pop))
                .when_some(context_picker, |el, pop| el.child(pop))
                .child(composer_card),
        )
        .into_any_element()
}
