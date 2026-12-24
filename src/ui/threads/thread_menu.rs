//! Actions on a conversation: the header's "…" menu and the buttons on its selected sidebar row.

use crate::theme::px;
use gpui_kit::component::Icon;

use super::conversation::{copy_thread_transcript, toggle_thread_search};
use super::*;
use crate::ui::confirm::{self, Confirm};

/// Asks before archiving the open conversation.
fn ask_archive(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    if let Some(i) = app.entry_index(root) {
        app.projects[i].screens.threads.confirm_archive = true;
        cx.notify();
    }
}

/// Opens the delete dialog for `thread_id`, which must be the open conversation.
fn ask_delete(app: &mut SaioApp, root: &Path, thread_id: &str, cx: &mut Context<SaioApp>) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let locale = app.locale;
    let state = &mut app.projects[i].screens.threads;
    let Some((thread, ..)) = &state.cached_thread else {
        return;
    };
    if thread.id != thread_id {
        return;
    }
    state.confirm_delete = Some(DeleteTarget {
        thread_id: thread.id.clone(),
        title: display_title(thread, locale),
        branch: thread.worktree_branch.clone(),
        live_run: state
            .cached_runs
            .values()
            .any(|(run, _)| runs::can_cancel(run)),
    });
    state.confirm_archive = false;
    state.delete_branch = false;
    cx.notify();
}

fn display_title(thread: &Thread, locale: Locale) -> String {
    if thread.title.is_empty() {
        locale.text("threads.untitled").to_owned()
    } else {
        thread.title.clone()
    }
}

/// The confirmation the open conversation, its run cards or its changes are waiting on.
pub(crate) fn render_confirm(
    app: &mut SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    render_delete_confirm(app, index, cx)
        .or_else(|| render_archive_confirm(app, index, cx))
        .or_else(|| run_card::render_confirm(app, index, cx))
        .or_else(|| runs::render_conflict_confirm(app, index, cx))
        .or_else(|| changes::render_confirm(app, index, cx))
}

fn render_delete_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let state = &app.projects[index].screens.threads;
    let target = state.confirm_delete.as_ref()?;
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let tid = target.thread_id.clone();
    let branch = target.branch.clone();
    let extra = branch.as_ref().map(|branch| {
        let r_branch = root.clone();
        widgets::checkbox(
            "thread-delete-branch",
            locale
                .text("threads.delete.branch")
                .replace("{branch}", branch),
            state.delete_branch,
            cx.listener(move |app, checked: &bool, _, cx| {
                if let Some(i) = app.entry_index(&r_branch) {
                    app.projects[i].screens.threads.delete_branch = *checked;
                    cx.notify();
                }
            }),
        )
        .into_any_element()
    });
    let ask = Confirm {
        id: "thread-delete",
        title: locale.text("threads.delete").to_owned(),
        prompt: match target.live_run {
            false => locale.text("threads.delete.prompt").to_owned(),
            true => format!(
                "{} {}",
                locale.text("threads.delete.prompt"),
                locale.text("threads.delete.live_run")
            ),
        },
        subject: Some(target.title.clone()),
        extra,
        back: locale.text("common.cancel").to_owned(),
        accept: locale.text("threads.delete.confirm").to_owned(),
        blocked: false,
    };
    let r_close = root.clone();
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&r_close) {
                let state = &mut app.projects[i].screens.threads;
                state.confirm_delete = None;
                state.delete_branch = false;
            }
        },
        move |app, cx| {
            let Some(i) = app.entry_index(&root) else {
                return;
            };
            let delete_branch = branch.is_some() && app.projects[i].screens.threads.delete_branch;
            let command = ThreadCommand::Delete {
                thread_id: tid.clone(),
                delete_branch,
            };
            send(app, i, command, cx);
        },
        cx,
    ))
}

fn render_archive_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let state = &app.projects[index].screens.threads;
    let (thread, ..) = state.cached_thread.as_ref()?;
    if !state.confirm_archive || thread.archived {
        return None;
    }
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let tid = thread.id.clone();
    let muted = theme::surfaces(cx).muted;
    let ask = Confirm {
        id: "thread-archive",
        title: locale.text("threads.archive").to_owned(),
        prompt: locale.text("threads.archive.prompt").to_owned(),
        subject: Some(display_title(thread, locale)),
        extra: thread.worktree_branch.as_ref().map(|_| {
            div()
                .text_xs()
                .text_color(muted)
                .child(locale.text("threads.archive.worktree_note").to_owned())
                .into_any_element()
        }),
        back: locale.text("common.cancel").to_owned(),
        accept: locale.text("threads.archive.confirm").to_owned(),
        blocked: thread.status.is_active(),
    };
    let r_close = root.clone();
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&r_close) {
                app.projects[i].screens.threads.confirm_archive = false;
            }
        },
        move |app, cx| {
            if let Some(i) = app.entry_index(&root) {
                let thread_id = tid.clone();
                send(app, i, ThreadCommand::Archive { thread_id }, cx);
            }
        },
        cx,
    ))
}

fn send(app: &mut SaioApp, index: usize, command: ThreadCommand, cx: &mut Context<SaioApp>) {
    if let Some(sup) = &app.projects[index].threads {
        sup.send(command);
        app.schedule_poll_if_needed(cx);
    } else {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
    }
}

/// The header's "…" button: find, copy transcript, archive and delete.
pub(super) fn render_header_menu(
    root: &Path,
    thread: &Thread,
    locale: Locale,
    search_open: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let handle = cx.entity().clone();
    let root = root.to_path_buf();
    let thread_id = thread.id.clone();
    let archived = thread.archived;
    let active = thread.status.is_active();
    Button::new("thread-menu")
        .debug_selector(|| "thread-menu".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::MORE)
        .tooltip(locale.text("nav.palette.group.actions").to_owned())
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let (h_find, r_find) = (handle.clone(), root.clone());
            let (h_copy, r_copy) = (handle.clone(), root.clone());
            let (h_archive, r_archive) = (handle.clone(), root.clone());
            let (h_delete, r_delete, tid) = (handle.clone(), root.clone(), thread_id.clone());
            let mut menu = menu
                .item(
                    PopupMenuItem::new(locale.text("threads.search.toggle").to_owned())
                        .icon(theme::icon::SEARCH)
                        .checked(search_open)
                        .on_click(move |_, window, cx| {
                            h_find.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r_find) {
                                    toggle_thread_search(app, i, window, cx);
                                }
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(locale.text("threads.copy_transcript").to_owned())
                        .icon(theme::icon::COPY)
                        .on_click(move |_, _, cx| {
                            h_copy.update(cx, |app, cx| {
                                let cached = app
                                    .entry(&r_copy)
                                    .and_then(|e| e.screens.threads.cached_thread.clone());
                                if let Some((thread, items, _)) = cached {
                                    copy_thread_transcript(app, &thread, &items, cx);
                                }
                            });
                        }),
                )
                .separator();
            if !archived {
                menu = menu.item(
                    PopupMenuItem::new(locale.text("threads.archive").to_owned())
                        .icon(theme::icon::ARCHIVE)
                        .disabled(active)
                        .on_click(move |_, _, cx| {
                            h_archive.update(cx, |app, cx| ask_archive(app, &r_archive, cx));
                        }),
                );
            }
            menu.item(
                PopupMenuItem::new(locale.text("threads.delete").to_owned())
                    .icon(theme::icon::TRASH)
                    .danger()
                    .disabled(active)
                    .on_click(move |_, _, cx| {
                        h_delete.update(cx, |app, cx| ask_delete(app, &r_delete, &tid, cx));
                    }),
            )
        })
        .into_any_element()
}

/// Archive and delete buttons for the sidebar row of the open conversation.
/// `list` tells the project list and Recents apart, as both can show it.
pub(crate) fn render_row_actions(
    root: &Path,
    thread_id: &str,
    status: ThreadStatus,
    archived: bool,
    list: &'static str,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let active = status.is_active();
    let (r_archive, r_delete) = (root.to_path_buf(), root.to_path_buf());
    let tid = thread_id.to_owned();
    let mut trash = Icon::new(theme::icon::TRASH);
    if !active {
        trash = trash.text_color(theme::tone_colors(Tone::Danger, cx).fg);
    }
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(2.0))
        .when(!archived, |row| {
            row.child(
                Button::new("sidebar-thread-archive")
                    .debug_selector(move || format!("{list}-thread-archive"))
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::ARCHIVE)
                    .tooltip(locale.text("threads.archive").to_owned())
                    .disabled(active)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        ask_archive(app, &r_archive, cx);
                    })),
            )
        })
        .child(
            Button::new("sidebar-thread-delete")
                .debug_selector(move || format!("{list}-thread-delete"))
                .ghost()
                .xsmall()
                .icon(trash)
                .tooltip(locale.text("threads.delete").to_owned())
                .disabled(active)
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    ask_delete(app, &r_delete, &tid, cx);
                })),
        )
        .into_any_element()
}
