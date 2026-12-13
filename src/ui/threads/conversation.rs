//! Active thread view: top bar, search, and the conversation stream pane.

use super::actions::commit_title_edit;
use super::activity::{self, Search};
use super::composer::render_reply_dock;
use super::guide_stage::render_budget_exceeded_banner;
use super::inspector::render_thread_inspector;
use super::launcher::render_new_thread_launcher;
use super::*;
use gpui_kit::component::InteractiveElementExt as _;

// ---- Active Thread Conversation View ---------------------------------------

pub(super) fn render_thread_view(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let Some((thread, items, skipped)) = app.projects[index].screens.threads.cached_thread.clone()
    else {
        return render_new_thread_launcher(app, index, window, cx);
    };
    app.projects[index]
        .screens
        .runs
        .revisions
        .reconcile_guide(&thread);

    let inspector_open = app.inspector_open;
    let top_bar = render_thread_top_bar(app, index, &thread, &items, inspector_open, cx);
    let stream_pane = render_thread_stream_pane(app, index, &thread, &items, skipped, window, cx);

    let workspace: AnyElement = if inspector_open {
        let split_state = app.projects[index]
            .screens
            .threads
            .split
            .clone()
            .expect("split initialized");
        let inspector = render_thread_inspector(app, index, &thread, &items, window, cx);
        let initial_width = app.inspector_width;
        let app_handle = cx.entity().clone();
        h_resizable("threads-inspector-split")
            .with_state(&split_state)
            .on_resize(move |state, _window, cx| {
                let st = state.read(cx);
                if !st.is_resizing()
                    && let Some(right) = st.sizes().get(1)
                {
                    let width: f32 = (*right).into();
                    app_handle.update(cx, |app, cx| {
                        app.remember_inspector_width(width);
                        cx.notify();
                    });
                }
            })
            .child(resizable_panel().child(stream_pane))
            .child(
                resizable_panel()
                    .size(px(initial_width))
                    .size_range(px(*INSPECTOR_RANGE.start())..px(*INSPECTOR_RANGE.end()))
                    .child(inspector),
            )
            .into_any_element()
    } else {
        stream_pane
    };

    v_flex()
        .size_full()
        .bg(s.canvas)
        .child(top_bar)
        .child(div().flex_1().min_h_0().w_full().child(workspace))
        .into_any_element()
}

/// Opens or closes the inline find-in-conversation search bar for the active thread.
pub(crate) fn toggle_thread_search(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let currently_open = app.projects[index].screens.threads.search_open;
    if currently_open {
        app.projects[index].screens.threads.search_open = false;
        app.projects[index].screens.threads.search_query.clear();
        app.projects[index].screens.threads.search_active_match = 0;
        app.projects[index].screens.threads.search_input = None;
        let focus = app.focus_handle();
        window.focus(&focus, cx);
    } else {
        app.projects[index].screens.threads.search_open = true;
        let input = ensure_thread_search_input(app, index, window, cx);
        input.update(cx, |st, cx| st.focus(window, cx));
    }
    cx.notify();
}

fn ensure_thread_search_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Entity<InputState> {
    if let Some((input, _)) = &app.projects[index].screens.threads.search_input {
        return input.clone();
    }
    let root = app.projects[index].root.clone();
    let placeholder = app.locale.text("threads.search.placeholder").to_owned();
    let initial = app.projects[index].screens.threads.search_query.clone();
    let input = cx.new(|cx| {
        let mut st = InputState::new(window, cx).placeholder(placeholder);
        if !initial.is_empty() {
            st.set_value(initial, window, cx);
        }
        st
    });
    let sub = cx.subscribe_in(
        &input,
        window,
        move |app, input, event: &InputEvent, _window, cx| {
            let Some(i) = app.entry_index(&root) else {
                return;
            };
            match event {
                InputEvent::Change => {
                    let q = input.read(cx).value().to_string();
                    let st = &mut app.projects[i].screens.threads;
                    if st.search_query != q {
                        st.search_query = q;
                        st.search_active_match = 0;
                        st.search_scroll_pending = true;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let st = &mut app.projects[i].screens.threads;
                    if let Some((_, items, _)) = &st.cached_thread {
                        let count = matching_item_indices(items, &st.search_query).len();
                        if count > 0 {
                            st.search_active_match = (st.search_active_match + 1) % count;
                            st.search_scroll_pending = true;
                            cx.notify();
                        }
                    }
                }
                _ => {}
            }
        },
    );
    app.projects[index].screens.threads.search_input = Some((input.clone(), sub));
    input
}

/// Indices into `items` whose searchable text matches all whitespace-separated query terms.
pub(crate) fn matching_item_indices(items: &[ThreadItem], query: &str) -> Vec<usize> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let haystack = match &item.kind {
                ThreadItemKind::OperatorMessage { text, attachments } => {
                    let mut buf = text.clone();
                    for a in attachments {
                        buf.push(' ');
                        buf.push_str(&a.path);
                    }
                    buf
                }
                ThreadItemKind::AgentMessage { text, .. } => text.clone(),
                ThreadItemKind::Reasoning { summary, .. } => summary.clone(),
                ThreadItemKind::ToolCall {
                    name,
                    summary,
                    output,
                    ..
                } => format!("{name} {summary} {}", output.as_deref().unwrap_or_default()),
                ThreadItemKind::FileChange { path, .. } => path.clone(),
                ThreadItemKind::Approval { description, .. } => description.clone(),
                ThreadItemKind::GuideStage { title, brief, .. } => format!("{title} {brief}"),
                ThreadItemKind::Error { code, detail } => {
                    format!("{code} {}", detail.as_deref().unwrap_or_default())
                }
                ThreadItemKind::GitJob { branch, detail, .. } => {
                    format!("{branch} {}", detail.as_deref().unwrap_or_default())
                }
                ThreadItemKind::RunCard { run_id } => run_id.clone(),
                ThreadItemKind::TurnSummary { .. } => return None,
            };
            let lower = haystack.to_lowercase();
            terms
                .iter()
                .all(|t| lower.contains(t.as_str()))
                .then_some(idx)
        })
        .collect()
}

pub(super) fn copy_thread_transcript(
    app: &mut SaioApp,
    thread: &Thread,
    items: &[ThreadItem],
    cx: &mut Context<SaioApp>,
) {
    let md = crate::run::export::format_thread_markdown(thread, items, app.locale);
    cx.write_to_clipboard(ClipboardItem::new_string(md));
    app.toasts
        .push(app.locale.text("threads.transcript_copied"), Tone::Success);
    cx.notify();
}

/// The trash button that opens the delete confirmation.
fn delete_button(
    root: &Path,
    thread: &Thread,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let root = root.to_path_buf();
    let target = DeleteTarget {
        thread_id: thread.id.clone(),
        title: if thread.title.is_empty() {
            locale.text("threads.untitled").to_owned()
        } else {
            thread.title.clone()
        },
        branch: thread.worktree_branch.clone(),
    };
    Button::new("thread-delete")
        .debug_selector(|| "thread-delete".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::TRASH)
        .tooltip(locale.text("threads.delete").to_owned())
        .disabled(thread.status.is_active())
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root) {
                let state = &mut app.projects[i].screens.threads;
                state.confirm_archive = false;
                state.confirm_delete = Some(DeleteTarget {
                    thread_id: target.thread_id.clone(),
                    title: target.title.clone(),
                    branch: target.branch.clone(),
                });
                state.delete_branch = false;
                cx.notify();
            }
        }))
        .into_any_element()
}

/// The modal that asks before a conversation is deleted for good.
pub(crate) fn render_delete_dialog(app: &SaioApp, cx: &mut Context<SaioApp>) -> Option<AnyElement> {
    let root = app.selected.clone()?;
    let entry = app.entry(&root)?;
    let state = &entry.screens.threads;
    let target = state.confirm_delete.as_ref()?;
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;
    let (r_branch, r_no, r_yes, r_back) = (root.clone(), root.clone(), root.clone(), root);
    let tid = target.thread_id.clone();
    let branch = target.branch.clone();
    let delete_branch = state.delete_branch;

    let close = |app: &mut SaioApp, root: &Path| {
        if let Some(i) = app.entry_index(root) {
            let state = &mut app.projects[i].screens.threads;
            state.confirm_delete = None;
            state.delete_branch = false;
        }
    };

    let card = theme::card(cx)
        .w(px(460.0))
        .gap(px(14.0))
        .shadow_xl()
        .child(
            div()
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("threads.delete").to_owned()),
        )
        .child(
            v_flex()
                .gap(px(4.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(locale.text("threads.delete.prompt").to_owned()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .truncate()
                        .child(target.title.clone()),
                ),
        )
        .when_some(branch.clone(), |col, branch| {
            col.child(widgets::checkbox(
                "thread-delete-branch",
                locale
                    .text("threads.delete.branch")
                    .replace("{branch}", &branch),
                delete_branch,
                cx.listener(move |app, checked: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r_branch) {
                        app.projects[i].screens.threads.delete_branch = *checked;
                        cx.notify();
                    }
                }),
            ))
        })
        .child(
            h_flex()
                .w_full()
                .pt(px(8.0))
                .border_t_1()
                .border_color(s.border)
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new("thread-delete-cancel")
                        .secondary()
                        .label(locale.text("common.cancel").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            close(app, &r_no);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("thread-delete-confirm")
                        .debug_selector(|| "thread-delete-confirm".into())
                        .danger()
                        .label(locale.text("threads.delete.confirm").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let Some(i) = app.entry_index(&r_yes) else {
                                return;
                            };
                            let delete_branch =
                                branch.is_some() && app.projects[i].screens.threads.delete_branch;
                            close(app, &r_yes);
                            if let Some(sup) = &app.projects[i].threads {
                                sup.send(ThreadCommand::Delete {
                                    thread_id: tid.clone(),
                                    delete_branch,
                                });
                                app.schedule_poll_if_needed(cx);
                            } else {
                                app.toasts
                                    .push(app.locale.text("threads.unavailable"), Tone::Danger);
                            }
                            cx.notify();
                        })),
                ),
        );

    Some(
        div()
            .id("thread-delete-backdrop")
            .debug_selector(|| "thread-delete-backdrop".into())
            .occlude()
            .absolute()
            .inset_0()
            .bg(overlay_bg)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| {
                    close(app, &r_back);
                    cx.notify();
                }),
            )
            .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            }))
            .into_any_element(),
    )
}

fn render_thread_top_bar(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    inspector_open: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let editing = app.projects[index].screens.threads.editing_title;
    let confirm_archive = app.projects[index].screens.threads.confirm_archive;
    let title_input = app.projects[index]
        .screens
        .threads
        .title_input
        .as_ref()
        .map(|(e, _)| e.clone());

    let display_title = if thread.title.is_empty() {
        locale.text("threads.untitled").to_owned()
    } else {
        thread.title.clone()
    };

    let title_block: AnyElement = if editing && let Some(input) = title_input {
        let r_save = root.clone();
        let r_cancel = root.clone();
        h_flex()
            .items_center()
            .gap(px(6.0))
            .flex_1()
            .min_w_0()
            .child(div().w(px(280.0)).child(Input::new(&input).small()))
            .child(
                Button::new("thread-title-save")
                    .primary()
                    .xsmall()
                    .label(locale.text("common.save").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        commit_title_edit(app, &r_save, cx);
                    })),
            )
            .child(
                Button::new("thread-title-cancel")
                    .ghost()
                    .xsmall()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_cancel) {
                            app.projects[i].screens.threads.editing_title = false;
                            app.projects[i].screens.threads.title_input = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    } else {
        let r_edit = root.clone();
        let raw_title = thread.title.clone();
        let can_edit = !thread.archived;
        h_flex()
            .items_center()
            .gap(px(8.0))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .truncate()
                    .child(display_title),
            )
            .when(can_edit, |row| {
                row.child(
                    Button::new("thread-title-edit")
                        .ghost()
                        .xsmall()
                        .label(locale.text("common.edit").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_edit) {
                                app.projects[i].screens.threads.editing_title = true;
                                app.projects[i].screens.threads.title_draft = raw_title.clone();
                                app.projects[i].screens.threads.title_input = None;
                                cx.notify();
                            }
                        })),
                )
            })
            .into_any_element()
    };

    let tone = thread_tone(thread.status);
    let status_chip = theme::badge(tone, status_label(locale, thread.status), cx);
    let loc_label = locale
        .text(&format!("threads.location.{}", thread.location.key()))
        .to_owned();

    let archive_area: AnyElement = if thread.archived {
        delete_button(&root, thread, locale, cx)
    } else if confirm_archive {
        let r_no = root.clone();
        let r_yes = root.clone();
        let tid = thread.id.clone();
        h_flex()
            .items_center()
            .gap(px(6.0))
            .when(thread.worktree_branch.is_some(), |row| {
                row.child(
                    div()
                        .max_w(px(360.0))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("threads.archive.worktree_note").to_owned()),
                )
            })
            .child(
                Button::new("thread-archive-cancel")
                    .secondary()
                    .xsmall()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_no) {
                            app.projects[i].screens.threads.confirm_archive = false;
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("thread-archive-confirm")
                    .danger()
                    .xsmall()
                    .label(locale.text("threads.archive.confirm").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_yes) {
                            app.projects[i].screens.threads.confirm_archive = false;
                            if let Some(sup) = &app.projects[i].threads {
                                sup.send(ThreadCommand::Archive {
                                    thread_id: tid.clone(),
                                });
                                app.schedule_poll_if_needed(cx);
                            } else {
                                app.toasts
                                    .push(app.locale.text("threads.unavailable"), Tone::Danger);
                            }
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    } else {
        let r_ask = root.clone();
        h_flex()
            .items_center()
            .gap(px(4.0))
            .child(
                Button::new("thread-archive")
                    .ghost()
                    .xsmall()
                    .label(locale.text("threads.archive.confirm").to_owned())
                    .tooltip(locale.text("threads.archive").to_owned())
                    .disabled(thread.status.is_active())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_ask) {
                            app.projects[i].screens.threads.confirm_archive = true;
                            cx.notify();
                        }
                    })),
            )
            .child(delete_button(&root, thread, locale, cx))
            .into_any_element()
    };

    let inspector_icon = if inspector_open {
        theme::icon::INSPECTOR_CLOSE
    } else {
        theme::icon::INSPECTOR_OPEN
    };
    let search_open = app.projects[index].screens.threads.search_open;
    let r_search = root.clone();
    let thread_for_copy = thread.clone();
    let items_for_copy = items.to_vec();

    h_flex()
        .w_full()
        .h(px(48.0))
        .px(px(20.0))
        .border_b_1()
        .border_color(s.border)
        .bg(s.canvas)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(title_block)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                // The composer shows these; an archived conversation has no composer.
                .when(thread.archived, |row| {
                    row.child(theme::chip(
                        format!("{} · {}", thread.profile_name, thread.effective_model()),
                        cx,
                    ))
                    .child(theme::chip(loc_label, cx))
                })
                .when(thread.status != ThreadStatus::Idle, |row| {
                    row.child(status_chip)
                })
                .child(
                    Button::new("thread-search-toggle")
                        .debug_selector(|| "thread-search-toggle".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::SEARCH)
                        .tooltip(locale.text("threads.search.toggle").to_owned())
                        .when(search_open, |b| b.bg(s.active_row).text_color(s.text))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if let Some(i) = app.entry_index(&r_search) {
                                toggle_thread_search(app, i, window, cx);
                            }
                        })),
                )
                .child(
                    Button::new("thread-copy-transcript")
                        .debug_selector(|| "thread-copy-transcript".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::COPY)
                        .tooltip(locale.text("threads.copy_transcript").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            copy_thread_transcript(app, &thread_for_copy, &items_for_copy, cx);
                        })),
                )
                .child(archive_area)
                .child(
                    Button::new("thread-toggle-inspector")
                        .ghost()
                        .xsmall()
                        .icon(inspector_icon)
                        .tooltip(locale.text("threads.inspector.toggle").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.set_inspector_open(!app.inspector_open);
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

fn render_thread_stream_pane(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    skipped: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let search_open = app.projects[index].screens.threads.search_open;
    let search_input = if search_open {
        Some(ensure_thread_search_input(app, index, window, cx))
    } else {
        None
    };

    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let problem = app.projects[index].screens.threads.problem.clone();
    let scroll_handle = app.projects[index].screens.threads.scroll.clone();
    let search_query = app.projects[index].screens.threads.search_query.clone();
    let matches = if search_open && !search_query.trim().is_empty() {
        matching_item_indices(items, &search_query)
    } else {
        Vec::new()
    };
    let active_match_pos = if matches.is_empty() {
        0
    } else {
        app.projects[index]
            .screens
            .threads
            .search_active_match
            .min(matches.len() - 1)
    };
    let active_item_idx = matches.get(active_match_pos).copied();

    let search_bar = search_input.map(|input| {
        let count = matches.len();
        let count_label = if search_query.trim().is_empty() {
            String::new()
        } else if count == 0 {
            locale.text("threads.search.no_matches").to_owned()
        } else {
            locale.format(
                "threads.search.count",
                &[
                    ("current", &(active_match_pos + 1).to_string()),
                    ("total", &count.to_string()),
                ],
            )
        };
        let r_prev = root.clone();
        let r_next = root.clone();
        let r_close = root.clone();
        h_flex()
            .id("thread-search-bar")
            .debug_selector(|| "thread-search-bar".into())
            .w_full()
            .px(px(20.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(s.border)
            .bg(s.surface)
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(theme::STREAM_MAX_WIDTH))
                    .items_center()
                    .gap(px(8.0))
                    .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&input)
                                .xsmall()
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .when(!count_label.is_empty(), |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .flex_shrink_0()
                                .child(count_label),
                        )
                    })
                    .child(
                        Button::new("thread-search-prev")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::ARROW_UP)
                            .tooltip(locale.text("threads.search.prev").to_owned())
                            .disabled(count == 0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_prev)
                                    && count > 0
                                {
                                    let st = &mut app.projects[i].screens.threads;
                                    let cur = st.search_active_match.min(count - 1);
                                    st.search_active_match = (cur + count - 1) % count;
                                    st.search_scroll_pending = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("thread-search-next")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::ARROW_DOWN)
                            .tooltip(locale.text("threads.search.next").to_owned())
                            .disabled(count == 0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_next)
                                    && count > 0
                                {
                                    let st = &mut app.projects[i].screens.threads;
                                    st.search_active_match = (st.search_active_match + 1) % count;
                                    st.search_scroll_pending = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("thread-search-close")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if let Some(i) = app.entry_index(&r_close) {
                                    toggle_thread_search(app, i, window, cx);
                                }
                            })),
                    ),
            )
    });

    let mut stream_scroll = v_flex()
        .id("thread-stream-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(&scroll_handle)
        .overflow_y_scroll()
        .lock_scroll_axis()
        .items_center()
        .px(px(28.0))
        .py(px(24.0))
        .gap(px(14.0));
    let mut scroll_child_count = 0usize;
    let wrap_row = |child: AnyElement| {
        div()
            .flex_shrink_0()
            .w_full()
            .max_w(px(theme::STREAM_MAX_WIDTH))
            .child(child)
    };

    if let Some(key) = problem {
        let r_dismiss = root.clone();
        stream_scroll = stream_scroll.child(wrap_row(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(theme::notice(
                    Tone::Danger,
                    locale.text(&key).to_owned(),
                    cx,
                )))
                .child(
                    Button::new("thread-dismiss-problem")
                        .ghost()
                        .xsmall()
                        .label(locale.text("runs.dismiss").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_dismiss) {
                                app.projects[i].screens.threads.problem = None;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    if skipped > 0 {
        stream_scroll = stream_scroll.child(wrap_row(
            theme::notice(
                Tone::Warning,
                locale.format("threads.skipped_items", &[("count", &skipped.to_string())]),
                cx,
            )
            .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    if thread.location == ExecutionLocation::Local {
        stream_scroll = stream_scroll.child(wrap_row(
            theme::notice(
                Tone::Warning,
                locale.text("threads.location.local_warning").to_owned(),
                cx,
            )
            .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    let mut target_scroll_child: Option<usize> = None;
    if items.is_empty() {
        stream_scroll = stream_scroll.child(wrap_row(
            div()
                .py(px(32.0))
                .text_sm()
                .text_color(s.muted)
                .child(locale.text("threads.empty_stream").to_owned())
                .into_any_element(),
        ));
    } else {
        let search = Search {
            matches: &matches,
            active: active_item_idx,
        };
        for range in activity::rows(items) {
            for (item_index, rendered) in
                activity::render_row(app, index, thread, items, range, &search, cx)
            {
                if item_index.is_some() && item_index == active_item_idx {
                    target_scroll_child = Some(scroll_child_count);
                }
                stream_scroll = stream_scroll.child(wrap_row(rendered));
                scroll_child_count += 1;
            }
        }
    }

    if thread.status == ThreadStatus::BudgetExceeded
        && let Some(dim) = thread.budget.exhausted
    {
        stream_scroll = stream_scroll.child(wrap_row(render_budget_exceeded_banner(
            thread, dim, &root, locale, cx,
        )));
    }

    stream_scroll = stream_scroll.child(div().flex_shrink_0().h(px(24.0)));

    if app.projects[index].screens.threads.search_scroll_pending {
        app.projects[index].screens.threads.search_scroll_pending = false;
        if let Some(child_idx) = target_scroll_child {
            scroll_handle.scroll_to_item(child_idx);
        }
    }

    let dock = render_reply_dock(app, index, thread, items, cx);

    v_flex()
        .size_full()
        .when_some(search_bar, |col, bar| col.child(bar))
        .child(
            widgets::scroll_area("thread-stream-bounce", &scroll_handle, stream_scroll)
                .debug_selector(|| "thread-stream".into())
                .flex_1()
                .min_h_0()
                .w_full(),
        )
        .child(dock)
        .into_any_element()
}
