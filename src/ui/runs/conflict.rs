//! A join stopped on a merge conflict: what conflicts, what the operator can do, and what an
//! agent changed. File names and patches come from Git and agents: they are drawn as plain,
//! bounded text.

use super::*;
use crate::run::git::{SHOWN_RESOLUTION_FILES, conflict_folder, resolution_diffs};
use crate::run::{Failure, FileDiff, ResolveHow};
use crate::theme::px;
use crate::ui::confirm::{self, Confirm};

/// The most lines of one file's patch drawn.
const SHOWN_PATCH_LINES: usize = 200;

#[derive(Default)]
pub(super) struct UiState {
    /// The retry (`false`) or skip (`true`) waiting to be confirmed, as (run, step).
    pub(super) confirm: Option<(String, String, bool)>,
    /// What an agent changed, by the approval that asks about it. `None` while it is read.
    changes: HashMap<String, Option<std::result::Result<Vec<FileDiff>, Failure>>>,
}

/// The step's failure in words: an open conflict can be resolved in the run, which the
/// general text of its code does not say.
pub(super) fn failure_text(locale: Locale, node: &NodeState, code: &str) -> String {
    let open = code == "merge_conflict" && node.conflict.is_some();
    let code = if open { "merge_conflict_open" } else { code };
    lookup(locale, "runs.code", code)
}

fn line(text: String, color: Hsla) -> Div {
    div().w_full().text_xs().text_color(color).child(text)
}

/// Shows the folder of the conflict of `node`, looked up when asked.
fn open_folder_button(
    run: &Run,
    node: &str,
    tree: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Div {
    let (root, run_id, tree) = (root.to_path_buf(), run.id.clone(), tree.to_owned());
    let id = format!("runs-conflict-folder-{node}");
    let button = Button::new(ElementId::Name(id.clone().into()))
        .secondary()
        .small()
        .label(locale.text("runs.conflict.open_folder").to_owned())
        .on_click(cx.listener(move |app, _, _, cx| {
            match conflict_folder(&root, &run_id, &tree) {
                Some(dir) => cx.reveal_path(&dir),
                None => app
                    .toasts
                    .push(locale.text("runs.conflict.folder_gone"), Tone::Danger),
            }
            cx.notify();
        }));
    div().debug_selector(move || id.clone()).child(button)
}

/// One card for each step stopped on a conflict, or having an agent resolve it.
pub(super) fn render_conflicts(
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    if !is_live(run) {
        return Vec::new();
    }
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let mut cards = Vec::new();
    for node in &run.nodes {
        let Some(conflict) = &node.conflict else {
            continue;
        };
        let resolving = conflict.state == ConflictState::Resolving;
        let open = conflict.state == ConflictState::Open && node.status == NodeStatus::Blocked;
        if !open && !resolving {
            continue;
        }
        let Some(sides) = crate::run::conflict_sides(run, &node.node_id) else {
            continue;
        };
        let id = node.node_id.clone();
        let test_id = format!("runs-conflict-{id}");
        let mut card = v_flex()
            .debug_selector(move || test_id.clone())
            .w_full()
            .p(px(16.0))
            .gap(px(8.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(warn.fg)
                    .child(locale.format("runs.conflict.title", &[("node", &logs::plain(&id))])),
            );
        if let Some(step) = &sides.incoming {
            let text = locale.format("runs.conflict.incoming", &[("step", &logs::plain(step))]);
            card = card.child(line(text, s.text));
        }
        if !sides.merged.is_empty() {
            let names = logs::plain(&sides.merged.join(", "));
            let text = locale.format("runs.conflict.merged", &[("steps", &names)]);
            card = card.child(line(text, s.secondary));
        }
        card = card.child(line(
            locale.text("runs.conflict.files").to_owned(),
            s.secondary,
        ));
        for file in conflict.files.iter().take(SHOWN_RESOLUTION_FILES) {
            let path = logs::plain(&file.path);
            let text = if file.markers {
                path
            } else {
                locale.format("runs.conflict.no_markers", &[("file", &path)])
            };
            card = card.child(
                line(text, s.text)
                    .pl(px(10.0))
                    .font_family(cx.theme().mono_font_family.clone()),
            );
        }
        if let Some(more) = conflict.files.len().checked_sub(SHOWN_RESOLUTION_FILES)
            && more > 0
        {
            let text = locale.format("runs.conflict.more", &[("count", &more.to_string())]);
            card = card.child(line(text, s.muted));
        }
        if resolving {
            card = card.child(line(
                locale.text("runs.conflict.resolving").to_owned(),
                s.secondary,
            ));
            cards.push(card.into_any_element());
            continue;
        }
        if conflict.by_agent {
            card = card.child(line(
                locale.text("runs.conflict.edits_kept").to_owned(),
                warn.fg,
            ));
        }
        card = card.child(line(locale.text("runs.conflict.how").to_owned(), s.muted));
        if sides.resolvers.is_empty() {
            card = card.child(line(
                locale.text("runs.conflict.no_agent").to_owned(),
                s.muted,
            ));
        }

        let mut actions = h_flex().w_full().flex_wrap().gap(px(8.0)).pt(px(4.0));
        if !sides.resolvers.is_empty() {
            let view = cx.entity().clone();
            let (root_pick, run_id, node_id) = (root.to_path_buf(), run.id.clone(), id.clone());
            let resolvers = sides.resolvers;
            let test_id = format!("runs-conflict-agent-{id}");
            let button = Button::new(ElementId::Name(test_id.clone().into()))
                .primary()
                .small()
                .dropdown_caret(true)
                .label(locale.text("runs.conflict.resolve").to_owned())
                .dropdown_menu(move |mut menu, _, _| {
                    for (profile, name) in &resolvers {
                        let view = view.clone();
                        let (root, run_id, node_id, profile) = (
                            root_pick.clone(),
                            run_id.clone(),
                            node_id.clone(),
                            profile.clone(),
                        );
                        menu = menu.item(PopupMenuItem::new(logs::plain(name)).on_click(
                            move |_, _, cx| {
                                let command = Command::ResolveConflict {
                                    run: run_id.clone(),
                                    node: node_id.clone(),
                                    how: ResolveHow::Agent {
                                        profile: Some(profile.clone()),
                                    },
                                };
                                view.update(cx, |app, cx| {
                                    dispatch_act(app, &root, Act::Send(command), cx);
                                });
                            },
                        ));
                    }
                    menu
                });
            actions = actions.child(div().debug_selector(move || test_id.clone()).child(button));
        }
        actions = actions.child(open_folder_button(
            run,
            &id,
            &conflict.tree,
            root,
            locale,
            cx,
        ));
        let (root_go, run_id, node_id) = (root.to_path_buf(), run.id.clone(), id.clone());
        let test_id = format!("runs-conflict-continue-{id}");
        actions = actions.child(
            div().debug_selector(move || test_id.clone()).child(
                Button::new(ElementId::Name(format!("conflict-continue-{id}").into()))
                    .secondary()
                    .small()
                    .label(locale.text("runs.conflict.continue").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let command = Command::ResolveConflict {
                            run: run_id.clone(),
                            node: node_id.clone(),
                            how: ResolveHow::Continue,
                        };
                        dispatch_act(app, &root_go, Act::Send(command), cx);
                    })),
            ),
        );
        let (root_retry, run_id, node_id) = (root.to_path_buf(), run.id.clone(), id.clone());
        let test_id = format!("runs-conflict-retry-{id}");
        actions = actions.child(
            div().debug_selector(move || test_id.clone()).child(
                Button::new(ElementId::Name(format!("conflict-retry-{id}").into()))
                    .ghost()
                    .small()
                    .label(locale.text("runs.action.retry").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let act = Act::AskDrop(run_id.clone(), node_id.clone(), false);
                        dispatch_act(app, &root_retry, act, cx);
                    })),
            ),
        );
        let (root_cancel, run_id) = (root.to_path_buf(), run.id.clone());
        actions = actions.child(
            Button::new(ElementId::Name(format!("conflict-cancel-{id}").into()))
                .debug_selector({
                    let id = format!("runs-conflict-cancel-{id}");
                    move || id
                })
                .ghost()
                .small()
                .label(locale.text("runs.action.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    ask_cancel(app, &root_cancel, &run_id, cx);
                })),
        );
        cards.push(card.child(actions).into_any_element());
    }
    cards
}

/// The question is the card's own, keyed by run.
fn ask_cancel(app: &mut SaioApp, root: &Path, run_id: &str, cx: &mut Context<SaioApp>) {
    if let Some(i) = app.entry_index(root) {
        app.projects[i].screens.threads.confirm_cancel_run = Some(run_id.to_owned());
        cx.notify();
    }
}

/// Reads, off the UI thread, what an agent changed for each resolution waiting for review.
pub(super) fn load_changes(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    approvals: &[Approval],
    root: &Path,
    cx: &mut Context<SaioApp>,
) {
    let runs = &mut app.projects[index].screens.runs;
    let wanted: Vec<_> = approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .filter(|a| a.action == ApprovalAction::ReviewConflict)
        .filter(|a| !runs.conflicts.changes.contains_key(&a.id))
        .filter_map(|a| {
            let conflict = run.node(a.node_id.as_deref()?)?.conflict.clone()?;
            Some((a.id.clone(), conflict))
        })
        .collect();
    for (approval, conflict) in wanted {
        runs.conflicts.changes.insert(approval.clone(), None);
        let (dir, run_id, branch) = (root.to_path_buf(), run.id.clone(), run.branch.clone());
        let read =
            cx.background_spawn(async move { resolution_diffs(&dir, &run_id, &branch, &conflict) });
        let root = root.to_path_buf();
        cx.spawn(async move |app, cx| {
            let done = read.await;
            // The window may be gone by now.
            let _ = app.update(cx, |app, cx| {
                if let Some(index) = app.entry_index(&root) {
                    let changes = &mut app.projects[index].screens.runs.conflicts.changes;
                    changes.insert(approval, Some(done));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Under an approval of a resolution: what the agent changed, file by file.
pub(super) fn render_changes(
    app: &SaioApp,
    index: usize,
    run: &Run,
    approval: &Approval,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let changes = &app.projects[index].screens.runs.conflicts.changes;
    let id = approval.id.clone();
    let test_id = format!("runs-conflict-changes-{id}");
    let mut col = v_flex()
        .debug_selector(move || test_id.clone())
        .w_full()
        .gap(px(6.0))
        .child(line(
            locale.text("runs.conflict.changes").to_owned(),
            s.secondary,
        ));
    match changes.get(&id) {
        None | Some(None) => {
            col = col.child(line(
                locale.text("runs.conflict.loading").to_owned(),
                s.muted,
            ));
        }
        Some(Some(Err(_))) => {
            col = col.child(line(
                locale.text("runs.conflict.changes_failed").to_owned(),
                theme::tone_colors(Tone::Danger, cx).fg,
            ));
        }
        Some(Some(Ok(diffs))) => {
            let mut body = v_flex().w_full().gap(px(8.0)).p(px(10.0));
            for diff in diffs {
                let lines: Vec<&str> = diff.text.lines().take(SHOWN_PATCH_LINES + 1).collect();
                let cut = diff.truncated || lines.len() > SHOWN_PATCH_LINES;
                let text: Vec<String> = lines
                    .into_iter()
                    .take(SHOWN_PATCH_LINES)
                    .map(logs::plain)
                    .collect();
                body = body
                    .child(line(logs::plain(&diff.path), s.text).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        div()
                            .w_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .child(crate::ui::changes::colored(&text.join("\n"), cx)),
                    );
                if cut {
                    body = body.child(line(locale.text("runs.conflict.cut").to_owned(), s.muted));
                }
            }
            let total = run
                .node(approval.node_id.as_deref().unwrap_or_default())
                .and_then(|n| n.conflict.as_ref())
                .map_or(0, |c| c.files.len());
            if let Some(more) = total.checked_sub(diffs.len()).filter(|more| *more > 0) {
                let text = locale.format("runs.conflict.more", &[("count", &more.to_string())]);
                body = body.child(line(text, s.muted));
            }
            col = col.child(
                div()
                    .w_full()
                    .max_h(px(APPROVAL_HEIGHT))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .overflow_y_scrollbar()
                    .child(body),
            );
        }
    }
    let node = approval.node_id.as_deref().unwrap_or_default();
    let mut actions = h_flex().w_full().flex_wrap().gap(px(8.0));
    if let Some(conflict) = run.node(node).and_then(|n| n.conflict.as_ref()) {
        actions = actions.child(open_folder_button(
            run,
            node,
            &conflict.tree,
            root,
            locale,
            cx,
        ));
    }
    let root = root.to_path_buf();
    actions = actions.child(
        Button::new(ElementId::Name(format!("conflict-reread-{id}").into()))
            .ghost()
            .small()
            .label(locale.text("runs.conflict.reread").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(index) = app.entry_index(&root) {
                    let changes = &mut app.projects[index].screens.runs.conflicts.changes;
                    changes.remove(&id);
                    cx.notify();
                }
            })),
    );
    col.child(actions).into_any_element()
}

/// Retrying or skipping a step stopped on a conflict deletes its folder, edits included.
pub(super) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let (run, node, skip) = app.projects[index].screens.runs.conflicts.confirm.clone()?;
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let which = if skip { "skip" } else { "drop" };
    let ask = Confirm {
        id: "runs-conflict-drop",
        title: locale
            .text(&format!("runs.conflict.{which}_title"))
            .to_owned(),
        prompt: locale
            .text(&format!("runs.conflict.{which}_body"))
            .to_owned(),
        subject: Some(logs::plain(&node)),
        extra: None,
        back: locale.text("runs.action.keep").to_owned(),
        accept: locale
            .text(&format!("runs.conflict.{which}_accept"))
            .to_owned(),
        blocked: false,
    };
    let r_close = root.clone();
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&r_close) {
                app.projects[i].screens.runs.conflicts.confirm = None;
            }
        },
        move |app, cx| {
            let (run, node) = (run.clone(), node.clone());
            let command = if skip {
                Command::Skip { run, node }
            } else {
                Command::Retry { run, node }
            };
            dispatch_act(app, &root, Act::Send(command), cx);
        },
        cx,
    ))
}
