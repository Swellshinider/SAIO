//! Actions on a conversation: the header's "…" menu and the buttons on its selected sidebar row.

use gpui_kit::component::Icon;

use super::conversation::{copy_thread_transcript, toggle_thread_search};
use super::*;

/// Shows the archive confirmation strip in the header of the open conversation.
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
    let untitled = app.locale.text("threads.untitled").to_owned();
    let state = &mut app.projects[i].screens.threads;
    let Some((thread, ..)) = &state.cached_thread else {
        return;
    };
    if thread.id != thread_id {
        return;
    }
    state.confirm_delete = Some(DeleteTarget {
        thread_id: thread.id.clone(),
        title: if thread.title.is_empty() {
            untitled
        } else {
            thread.title.clone()
        },
        branch: thread.worktree_branch.clone(),
    });
    state.confirm_archive = false;
    state.delete_branch = false;
    cx.notify();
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
