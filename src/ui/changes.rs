//! Read-only change snapshots and operator Git actions. All effects go through the supervisor.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::SaioApp;
use crate::model::*;
use crate::run::thread::ThreadCommand;
use crate::run::{Changes, FileDiff};
use crate::theme::{self, Tone};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Refresh,
    File(String),
    Commit,
    Merge,
    Discard,
    ConfirmDiscard,
    CancelDiscard,
    Request(GitJobAction),
    Decide { request_id: String, approve: bool },
}

impl Act {
    fn success_key(&self) -> Option<&'static str> {
        match self {
            Self::Commit => Some("threads.git.committed"),
            Self::Merge => Some("threads.git.merged"),
            Self::ConfirmDiscard => Some("threads.git.discarded"),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Snapshot {
    changes: Option<Changes>,
    diffs: HashMap<String, FileDiff>,
    expanded: HashSet<String>,
    loading: bool,
    pending: Option<Act>,
    feedback: Option<(String, Tone)>,
    message: String,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) open: bool,
    snapshots: HashMap<String, Snapshot>,
    confirm_discard: bool,
    input: Option<(Entity<TextareaState>, Subscription)>,
    #[cfg(test)]
    pub(crate) sent: Vec<ThreadCommand>,
}

impl State {
    pub(crate) fn clear_view(&mut self) {
        self.open = false;
        self.confirm_discard = false;
        self.input = None;
        for snapshot in self.snapshots.values_mut() {
            snapshot.changes = None;
            snapshot.diffs.clear();
            snapshot.expanded.clear();
            snapshot.loading = false;
        }
    }

    pub(crate) fn archive(&mut self, id: &str) {
        self.snapshots.remove(id);
    }

    pub(crate) fn invalidate_input(&mut self) {
        self.input = None;
    }

    pub(crate) fn dismiss_overlay(&mut self) -> bool {
        std::mem::take(&mut self.confirm_discard)
    }

    pub(crate) fn changed(&mut self, id: &str) {
        // A confirmation was for what the operator saw: a new turn or any other change asks again.
        self.confirm_discard = false;
        if let Some(snapshot) = self.snapshots.get_mut(id)
            && snapshot
                .pending
                .as_ref()
                .is_some_and(|a| a.success_key().is_none())
        {
            snapshot.pending = None;
        }
    }

    pub(crate) fn on_changes(&mut self, id: &str, changes: Changes) {
        let snapshot = self.snapshots.entry(id.to_owned()).or_default();
        snapshot.changes = Some(changes);
        snapshot.loading = false;
        snapshot.diffs.clear();
        snapshot.expanded.clear();
        if let Some(key) = snapshot.pending.as_ref().and_then(Act::success_key) {
            snapshot.feedback = Some((key.to_owned(), Tone::Success));
            if snapshot.pending == Some(Act::Commit) {
                snapshot.message.clear();
                self.input = None;
            }
            snapshot.pending = None;
        }
    }

    pub(crate) fn on_diff(&mut self, id: &str, diff: FileDiff) {
        self.snapshots
            .entry(id.to_owned())
            .or_default()
            .diffs
            .insert(diff.path.clone(), diff);
    }

    pub(crate) fn failed(&mut self, id: &str, code: &str) {
        let snapshot = self.snapshots.entry(id.to_owned()).or_default();
        snapshot.pending = None;
        snapshot.loading = false;
        snapshot.expanded.clear();
        snapshot.feedback = Some((format!("error.{code}"), Tone::Danger));
    }

    #[cfg(test)]
    pub(crate) fn cached_for_test(&self, id: &str) -> Option<&Changes> {
        self.snapshots.get(id)?.changes.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn diff_for_test(&self, id: &str, path: &str) -> Option<&FileDiff> {
        self.snapshots.get(id)?.diffs.get(path)
    }

    #[cfg(test)]
    pub(crate) fn feedback_for_test(&self, id: &str) -> Option<&str> {
        self.snapshots
            .get(id)?
            .feedback
            .as_ref()
            .map(|(key, _)| key.as_str())
    }
}

/// A push of this thread's branch is done. Whether the remote still has the branch's current tip
/// is checked by the supervisor when the pull request is approved.
fn pr_ready(thread: &Thread, items: &[ThreadItem]) -> bool {
    items.iter().any(|item| matches!(&item.kind,
        ThreadItemKind::GitJob { action: GitJobAction::Push, branch, status: GitJobStatus::Done, .. }
            if Some(branch.as_str()) == thread.worktree_branch.as_deref()))
}

fn block_reason(
    thread: &Thread,
    items: &[ThreadItem],
    snapshot: &Snapshot,
    action: &Act,
) -> Option<&'static str> {
    if thread.location == ExecutionLocation::Local {
        return Some("error.git_action_local_unsupported");
    }
    if thread.archived {
        return Some("error.thread_archived");
    }
    if thread.status.is_active() {
        return Some("threads.git.active");
    }
    if snapshot.pending.is_some() {
        return Some("threads.git.pending");
    }
    let deciding = match action {
        Act::Decide { request_id, .. } => Some(request_id.as_str()),
        _ => None,
    };
    if items.iter().any(|item| matches!(&item.kind,
        ThreadItemKind::GitJob { request_id, status: GitJobStatus::Pending | GitJobStatus::Approved, .. }
            if Some(request_id.as_str()) != deciding))
    {
        return Some("threads.git.pending");
    }
    match action {
        Act::Commit if snapshot.message.trim().is_empty() => Some("threads.git.empty_message"),
        Act::Merge if thread.base_branch.is_none() => Some("error.base_branch_unknown"),
        Act::Request(GitJobAction::PullRequest) if !pr_ready(thread, items) => {
            Some("threads.git.push_first")
        }
        Act::Decide { request_id, .. }
            if !items.iter().any(|item| matches!(&item.kind,
                ThreadItemKind::GitJob { request_id: id, status: GitJobStatus::Pending, .. } if id == request_id)) =>
        {
            Some("error.git_approval_stale")
        }
        _ => None,
    }
}

pub(crate) fn select_tab(app: &mut SaioApp, index: usize, open: bool, cx: &mut Context<SaioApp>) {
    let state = &mut app.projects[index].screens.threads.changes;
    let was_open = std::mem::replace(&mut state.open, open);
    if open && !was_open {
        act(app, index, Act::Refresh, cx);
    }
    cx.notify();
}

pub(crate) fn act(app: &mut SaioApp, index: usize, action: Act, cx: &mut Context<SaioApp>) {
    let Some((thread, items)) = app.projects[index].screens.threads.changes_data() else {
        return;
    };
    // An archived thread has no worktree any more, and looking must not make one again.
    if thread.archived && matches!(action, Act::Refresh | Act::File(_)) {
        return;
    }
    let thread = thread.clone();
    let items = items.to_vec();
    let state = &mut app.projects[index].screens.threads.changes;
    let snapshot = state.snapshots.entry(thread.id.clone()).or_default();
    let command = match &action {
        Act::Refresh => {
            if snapshot.loading || snapshot.pending.is_some() {
                return;
            }
            snapshot.loading = true;
            ThreadCommand::RefreshChanges {
                thread_id: thread.id.clone(),
            }
        }
        Act::File(path) => {
            if snapshot.expanded.remove(path) {
                cx.notify();
                return;
            }
            snapshot.expanded.insert(path.clone());
            if snapshot.diffs.contains_key(path) {
                cx.notify();
                return;
            }
            ThreadCommand::LoadDiff {
                thread_id: thread.id.clone(),
                path: path.clone(),
            }
        }
        Act::CancelDiscard => {
            state.confirm_discard = false;
            cx.notify();
            return;
        }
        _ => {
            if block_reason(&thread, &items, snapshot, &action).is_some() {
                return;
            }
            let command = match &action {
                Act::Discard => {
                    state.confirm_discard = true;
                    cx.notify();
                    return;
                }
                Act::ConfirmDiscard => {
                    if !state.confirm_discard {
                        return;
                    }
                    state.confirm_discard = false;
                    ThreadCommand::Discard {
                        thread_id: thread.id.clone(),
                    }
                }
                Act::Commit => ThreadCommand::Commit {
                    thread_id: thread.id.clone(),
                    message: snapshot.message.trim().to_owned(),
                },
                Act::Merge => ThreadCommand::Merge {
                    thread_id: thread.id.clone(),
                },
                Act::Request(action) => ThreadCommand::RequestGit {
                    thread_id: thread.id.clone(),
                    action: *action,
                },
                Act::Decide {
                    request_id,
                    approve: true,
                } => ThreadCommand::ApproveGit {
                    thread_id: thread.id.clone(),
                    request_id: request_id.clone(),
                },
                Act::Decide {
                    request_id,
                    approve: false,
                } => ThreadCommand::DenyGit {
                    thread_id: thread.id.clone(),
                    request_id: request_id.clone(),
                },
                _ => unreachable!(),
            };
            snapshot.pending = Some(action);
            snapshot.feedback = None;
            command
        }
    };
    #[cfg(test)]
    if app.projects[index].threads.is_some() {
        app.projects[index]
            .screens
            .threads
            .changes
            .sent
            .push(command.clone());
    }
    if let Some(supervisor) = &app.projects[index].threads {
        supervisor.send(command);
        app.schedule_poll_if_needed(cx);
    } else {
        let snapshot = app.projects[index]
            .screens
            .threads
            .changes
            .snapshots
            .entry(thread.id)
            .or_default();
        snapshot.pending = None;
        snapshot.loading = false;
        snapshot.feedback = Some(("threads.unavailable".into(), Tone::Danger));
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
    }
    cx.notify();
}

fn action_button(
    app: &SaioApp,
    index: usize,
    id: String,
    label: String,
    reason: Option<&str>,
    action: Act,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let root = app.projects[index].root.clone();
    let s = theme::surfaces(cx);
    v_flex()
        .gap(px(4.0))
        .child(
            Button::new(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .secondary()
                .when(matches!(&action, Act::ConfirmDiscard), |button| {
                    button.danger()
                })
                .xsmall()
                .label(label)
                .disabled(reason.is_some())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(index) = app.entry_index(&root) {
                        act(app, index, action.clone(), cx);
                    }
                })),
        )
        .when_some(reason, |col, key| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(app.locale.text(key).to_owned()),
            )
        })
        .into_any_element()
}

pub(crate) fn render_job(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    item: &ThreadItem,
    surface: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let ThreadItemKind::GitJob {
        request_id,
        action,
        branch,
        status,
        detail,
        ..
    } = &item.kind
    else {
        return div().into_any_element();
    };
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let label = locale.text(match action {
        GitJobAction::Push => "threads.git.push",
        GitJobAction::PullRequest => "threads.git.pull_request",
    });
    let (status_key, tone) = match status {
        GitJobStatus::Pending => ("threads.git.status.pending", Tone::Warning),
        GitJobStatus::Approved => ("threads.git.status.approved", Tone::Info),
        GitJobStatus::Denied => ("threads.git.status.denied", Tone::Neutral),
        GitJobStatus::Done => ("threads.git.status.done", Tone::Success),
        GitJobStatus::Failed => ("threads.git.status.failed", Tone::Danger),
        GitJobStatus::Withdrawn => ("threads.git.status.withdrawn", Tone::Neutral),
    };
    let fallback = Snapshot::default();
    let snapshot = app.projects[index]
        .screens
        .threads
        .changes
        .snapshots
        .get(&thread.id)
        .unwrap_or(&fallback);
    let items = app.projects[index]
        .screens
        .threads
        .changes_data()
        .map(|(_, items)| items)
        .unwrap_or(&[]);
    let mut card = v_flex()
        .w_full()
        .min_w_0()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(label.to_owned())
                .child(theme::tone_chip(
                    tone,
                    locale.text(status_key).to_owned(),
                    cx,
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(branch.clone()),
        );
    if let Some(detail) = detail {
        let text = if matches!(*status, GitJobStatus::Failed | GitJobStatus::Withdrawn) {
            locale.text(&format!("error.{detail}")).to_owned()
        } else {
            detail.clone()
        };
        card = card.child(div().text_xs().text_color(s.secondary).child(text));
    }
    if *status == GitJobStatus::Pending {
        let key = match action {
            GitJobAction::Push => "threads.git.confirm_push",
            GitJobAction::PullRequest => "threads.git.confirm_pull_request",
        };
        card = card.child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.format(key, &[("branch", branch)])),
        );
        for approve in [true, false] {
            let action = Act::Decide {
                request_id: request_id.clone(),
                approve,
            };
            card = card.child(action_button(
                app,
                index,
                format!("git-{surface}-{}-{approve}", item.id),
                locale
                    .text(if approve {
                        "threads.git.approve"
                    } else {
                        "threads.git.deny"
                    })
                    .to_owned(),
                block_reason(thread, items, snapshot, &action),
                action,
                cx,
            ));
        }
    }
    card.into_any_element()
}

fn ensure_input(
    app: &mut SaioApp,
    index: usize,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let state = &mut app.projects[index].screens.threads.changes;
    if state.input.is_some() {
        return;
    }
    let initial = state
        .snapshots
        .entry(id.to_owned())
        .or_default()
        .message
        .clone();
    let placeholder = app.locale.text("threads.git.commit_placeholder").to_owned();
    let entity = cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(3)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let root = app.projects[index].root.clone();
    let tid = id.to_owned();
    let sub = cx.subscribe(&entity, move |app, input, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change)
            && let Some(index) = app.entry_index(&root)
        {
            app.projects[index]
                .screens
                .threads
                .changes
                .snapshots
                .entry(tid.clone())
                .or_default()
                .message = input.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.projects[index].screens.threads.changes.input = Some((entity, sub));
}

pub(crate) fn render(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    if thread.location == ExecutionLocation::Worktree {
        ensure_input(app, index, &thread.id, window, cx);
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let state = &app.projects[index].screens.threads.changes;
    let fallback = Snapshot::default();
    let snapshot = state.snapshots.get(&thread.id).unwrap_or(&fallback);
    let mut body = v_flex()
        .size_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .p(px(16.0))
        .gap(px(12.0))
        .child(action_button(
            app,
            index,
            "changes-refresh".into(),
            locale.text("threads.changes.refresh").to_owned(),
            (snapshot.loading || snapshot.pending.is_some()).then_some("threads.git.pending"),
            Act::Refresh,
            cx,
        ));
    if let Some((key, tone)) = &snapshot.feedback {
        body = body.child(
            div()
                .text_xs()
                .text_color(theme::tone_colors(*tone, cx).fg)
                .child(locale.text(key).to_owned()),
        );
    }
    if let Some(changes) = &snapshot.changes {
        if changes.files.is_empty() {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(s.muted)
                    .child(locale.text("threads.changes.empty").to_owned()),
            );
        }
        for (position, file) in changes.files.iter().enumerate() {
            let root = app.projects[index].root.clone();
            let path = file.path.clone();
            let tone = match file.kind {
                FileChangeKind::Created => Tone::Success,
                FileChangeKind::Modified => Tone::Info,
                FileChangeKind::Deleted => Tone::Danger,
            };
            let mut row = v_flex().w_full().min_w_0().gap(px(6.0)).child(
                h_flex()
                    .id(("changes-file", position))
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    .items_center()
                    .cursor_pointer()
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(index) = app.entry_index(&root) {
                            act(app, index, Act::File(path.clone()), cx);
                        }
                    }))
                    .child(theme::tone_chip(
                        tone,
                        locale
                            .text(&format!("threads.file.{}", file.kind.key()))
                            .to_owned(),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(s.secondary)
                            .child(format!("+{} −{}", file.additions, file.deletions)),
                    ),
            );
            if snapshot.expanded.contains(&file.path) {
                if let Some(diff) = snapshot.diffs.get(&file.path) {
                    row = row.child(
                        div()
                            .w_full()
                            .p(px(8.0))
                            .bg(s.elevated)
                            .text_xs()
                            .text_color(s.secondary)
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(diff.text.clone()),
                    );
                    if diff.truncated {
                        row = row.child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .child(locale.text("threads.changes.diff_cut").to_owned()),
                        );
                    }
                } else {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("threads.changes.diff_loading").to_owned()),
                    );
                }
            }
            body = body.child(row);
        }
        if changes.truncated {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.changes.list_cut").to_owned()),
            );
        }
    } else if snapshot.loading || snapshot.feedback.is_none() {
        body = body.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("threads.changes.loading").to_owned()),
        );
    }
    if thread.location == ExecutionLocation::Local {
        return body
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.changes.local_note").to_owned()),
            )
            .into_any_element();
    }
    if let Some((input, _)) = &state.input {
        body = body.child(super::widgets::field(
            locale.text("threads.git.commit_message").to_owned(),
            None,
            Textarea::new(input).disabled(snapshot.pending.is_some() || thread.archived),
            cx,
        ));
    }
    for (id, label, action) in [
        (
            "git-commit",
            locale.text("threads.git.commit").to_owned(),
            Act::Commit,
        ),
        (
            "git-merge",
            thread.base_branch.as_ref().map_or_else(
                || locale.text("threads.git.merge_unknown").to_owned(),
                |branch| locale.format("threads.git.merge", &[("branch", branch)]),
            ),
            Act::Merge,
        ),
        (
            "git-push",
            locale.text("threads.git.push").to_owned(),
            Act::Request(GitJobAction::Push),
        ),
        (
            "git-pr",
            locale.text("threads.git.pull_request").to_owned(),
            Act::Request(GitJobAction::PullRequest),
        ),
        (
            "git-discard",
            locale.text("threads.git.discard").to_owned(),
            Act::Discard,
        ),
    ] {
        body = body.child(action_button(
            app,
            index,
            id.into(),
            label,
            block_reason(thread, items, snapshot, &action),
            action,
            cx,
        ));
    }
    if state.confirm_discard {
        body = body
            .child(
                div()
                    .text_xs()
                    .text_color(s.secondary)
                    .child(locale.text("threads.git.discard_confirm").to_owned()),
            )
            .child(action_button(
                app,
                index,
                "git-discard-cancel".into(),
                locale.text("common.cancel").to_owned(),
                None,
                Act::CancelDiscard,
                cx,
            ))
            .child(action_button(
                app,
                index,
                "git-discard-confirm".into(),
                locale.text("threads.git.discard_yes").to_owned(),
                block_reason(thread, items, snapshot, &Act::ConfirmDiscard),
                Act::ConfirmDiscard,
                cx,
            ));
    }
    for item in items
        .iter()
        .filter(|item| matches!(item.kind, ThreadItemKind::GitJob { .. }))
    {
        body = body.child(render_job(app, index, thread, item, "changes", cx));
    }
    body.into_any_element()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::{Registry, ThemePreference};
    use crate::run::ChangedFile;
    use crate::run::fake::{Scripted, one_agent, seeded};
    use core::prelude::v1::test;
    use std::sync::Arc;

    fn thread_in(store: &crate::store::Store, profile: &str) -> Thread {
        let mut thread = store
            .create_thread(ThreadCreate {
                profile_id: profile.into(),
                title: Some("Changes fixture".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
            })
            .unwrap();
        thread.worktree_branch = Some("saio/test/test".into());
        thread.base_branch = Some("main".into());
        thread.base_commit = Some("base".into());
        store.save_thread(&thread).unwrap();
        thread
    }

    fn job(thread: &Thread, action: GitJobAction, status: GitJobStatus) -> ThreadItem {
        ThreadItem {
            id: format!("{action:?}-{status:?}"),
            thread_id: thread.id.clone(),
            turn: 0,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::GitJob {
                request_id: "request-1".into(),
                action,
                branch: thread.worktree_branch.clone().unwrap(),
                head: "head-1".into(),
                status,
                decided_at: None,
                detail: (status == GitJobStatus::Failed).then(|| "push_failed".into()),
            },
        }
    }

    #[test]
    fn enablement_requires_idle_worktree_message_base_and_matching_push_head() {
        let seed = seeded("changes-rules", one_agent);
        let mut thread = thread_in(&seed.ws.store, &seed.profile);
        let mut snapshot = Snapshot::default();
        assert_eq!(
            block_reason(&thread, &[], &snapshot, &Act::Commit),
            Some("threads.git.empty_message")
        );
        snapshot.message = "  \n ".into();
        assert_eq!(
            block_reason(&thread, &[], &snapshot, &Act::Commit),
            Some("threads.git.empty_message")
        );
        snapshot.message = "Subject\n\nBody".into();
        assert_eq!(block_reason(&thread, &[], &snapshot, &Act::Commit), None);
        for action in [
            Act::Commit,
            Act::Merge,
            Act::Discard,
            Act::Request(GitJobAction::Push),
        ] {
            thread.status = ThreadStatus::Running;
            assert_eq!(
                block_reason(&thread, &[], &snapshot, &action),
                Some("threads.git.active")
            );
            thread.status = ThreadStatus::AwaitingApproval;
            assert!(block_reason(&thread, &[], &snapshot, &action).is_some());
            thread.status = ThreadStatus::Idle;
            thread.location = ExecutionLocation::Local;
            assert_eq!(
                block_reason(&thread, &[], &snapshot, &action),
                Some("error.git_action_local_unsupported")
            );
            thread.location = ExecutionLocation::Worktree;
            thread.archived = true;
            assert_eq!(
                block_reason(&thread, &[], &snapshot, &action),
                Some("error.thread_archived")
            );
            thread.archived = false;
            snapshot.pending = Some(Act::Merge);
            assert_eq!(
                block_reason(&thread, &[], &snapshot, &action),
                Some("threads.git.pending")
            );
            snapshot.pending = None;
        }
        thread.base_branch = None;
        assert_eq!(
            block_reason(&thread, &[], &snapshot, &Act::Merge),
            Some("error.base_branch_unknown")
        );
        let pushed = vec![job(&thread, GitJobAction::Push, GitJobStatus::Done)];
        let pr = Act::Request(GitJobAction::PullRequest);
        assert_eq!(
            block_reason(&thread, &[], &snapshot, &pr),
            Some("threads.git.push_first")
        );
        assert_eq!(block_reason(&thread, &pushed, &snapshot, &pr), None);
        thread.worktree_branch = Some("different-branch".into());
        assert!(block_reason(&thread, &pushed, &snapshot, &pr).is_some());
        for status in [GitJobStatus::Pending, GitJobStatus::Approved] {
            let items = vec![job(&thread, GitJobAction::Push, status)];
            assert_eq!(
                block_reason(&thread, &items, &snapshot, &Act::Merge),
                Some("threads.git.pending")
            );
            let decide = Act::Decide {
                request_id: "request-1".into(),
                approve: true,
            };
            assert_eq!(
                block_reason(&thread, &items, &snapshot, &decide).is_none(),
                status == GitJobStatus::Pending
            );
        }
    }

    #[test]
    fn a_thread_change_withdraws_the_discard_confirmation() {
        let mut state = State {
            confirm_discard: true,
            ..State::default()
        };
        state.changed("a");
        assert!(!state.confirm_discard);
    }

    #[test]
    fn feedback_is_scoped_and_resolves_only_on_changes_or_failure() {
        let mut state = State::default();
        for action in [Act::Commit, Act::Merge, Act::ConfirmDiscard] {
            state.snapshots.entry("a".into()).or_default().pending = Some(action.clone());
            state.changed("a");
            assert!(state.snapshots["a"].pending.is_some());
            state.on_changes("b", Changes::default());
            assert!(state.snapshots["a"].pending.is_some());
            state.on_changes("a", Changes::default());
            assert_eq!(state.feedback_for_test("a"), action.success_key());
            assert!(state.snapshots["a"].pending.is_none());
            state.snapshots.get_mut("a").unwrap().pending = Some(action);
            state.failed("a", "commit_failed");
            state.on_changes("a", Changes::default());
            assert_eq!(state.feedback_for_test("a"), Some("error.commit_failed"));
        }
        state.on_diff(
            "a",
            FileDiff {
                path: "x".into(),
                text: "plain diff".into(),
                truncated: true,
            },
        );
        state.clear_view();
        assert!(state.cached_for_test("a").is_none());
        assert!(state.diff_for_test("a", "x").is_none());
        state.archive("a");
        assert!(!state.snapshots.contains_key("a"));
    }

    #[gpui_kit::test]
    fn changes_states_render_in_every_locale_and_theme_and_dispatch_commands(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            crate::app::bind_keys(cx);
        });
        let seed = seeded("changes-render", one_agent);
        let thread = thread_in(&seed.ws.store, &seed.profile);
        let root = seed.dir.0.clone();
        let fake = Scripted::shared();
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    Arc::new(move |_| fake.clone()),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            window.focus(&app.read(cx).focus_handle(), cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        for preference in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                for variant in 0..16 {
                    visual_cx.update(|window, cx| app.update(cx, |app, cx| {
                        app.set_theme(preference, Some(window), cx);
                        app.locale = locale;
                        app.inspector_open = true;
                        let mut thread = thread.clone();
                        if variant == 6 { thread.location = ExecutionLocation::Local; }
                        if variant == 7 { thread.status = ThreadStatus::Running; }
                        if variant == 8 { thread.archived = true; }
                        if variant == 9 { thread.base_branch = None; }
                        let items: Vec<_> = if variant == 15 {
                            [GitJobAction::Push, GitJobAction::PullRequest].into_iter().flat_map(|action| {
                                [GitJobStatus::Pending, GitJobStatus::Approved, GitJobStatus::Denied, GitJobStatus::Done, GitJobStatus::Failed, GitJobStatus::Withdrawn].into_iter().map(move |status| (action, status))
                            }).enumerate().map(|(n, (action, status))| {
                                let mut item = job(&thread, action, status);
                                item.seq = n as u64;
                                item
                            }).collect()
                        } else if variant == 14 { vec![job(&thread, GitJobAction::Push, GitJobStatus::Done)] } else { vec![] };
                        let state = &mut app.projects[0].screens.threads;
                        state.set_thread_for_test(thread.clone(), items);
                        state.changes.open = true;
                        state.changes.confirm_discard = variant == 10;
                        let snapshot = state.changes.snapshots.entry(thread.id.clone()).or_default();
                        *snapshot = Snapshot::default();
                        if variant > 0 {
                            snapshot.changes = Some(Changes { files: if variant == 1 { vec![] } else { [FileChangeKind::Created, FileChangeKind::Modified, FileChangeKind::Deleted].into_iter().map(|kind| ChangedFile { path: format!("src/a-very-long-plain-text-<{kind:?}>-filename.rs"), kind, additions: 12, deletions: 3 }).collect() }, truncated: variant == 3 });
                        }
                        if variant == 4 || variant == 5 {
                            let path = snapshot.changes.as_ref().unwrap().files[0].path.clone();
                            snapshot.expanded.insert(path.clone());
                            if variant == 5 { snapshot.diffs.insert(path.clone(), FileDiff { path, text: "--- a/src/x\n+++ b/src/x\n@@ -1 +1 @@\n-<old>\n+**plain text**".into(), truncated: true }); }
                        }
                        if variant == 11 { snapshot.pending = Some(Act::Commit); }
                        if variant == 12 { snapshot.feedback = Some(("error.merge_conflict".into(), Tone::Danger)); }
                        if variant == 13 { snapshot.feedback = Some(("threads.git.merged".into(), Tone::Success)); }
                        if variant == 14 { snapshot.message = "Subject\n\nBody".into(); }
                        state.changes.input = None;
                        cx.notify();
                    }));
                    visual_cx.run_until_parked();
                    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                }
            }
        }
        // Exercise the same action handlers used by buttons, against the fake supervisor.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .screens
                    .threads
                    .set_thread_for_test(thread.clone(), vec![]);
                app.projects[0].screens.threads.changes = State::default();
                select_tab(app, 0, true, cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::RefreshChanges {
                        thread_id: thread.id.clone()
                    })
                );
                app.projects[0]
                    .screens
                    .threads
                    .changes
                    .on_changes(&thread.id, Changes::default());
                act(app, 0, Act::File("src/x".into()), cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::LoadDiff {
                        thread_id: thread.id.clone(),
                        path: "src/x".into()
                    })
                );
                act(app, 0, Act::Discard, cx);
                assert!(app.projects[0].screens.threads.changes.confirm_discard);
                assert!(app.projects[0].screens.threads.dismiss_overlay());
                let before = app.projects[0].screens.threads.changes.sent.len();
                act(app, 0, Act::ConfirmDiscard, cx);
                assert_eq!(app.projects[0].screens.threads.changes.sent.len(), before);
                act(app, 0, Act::Discard, cx);
                act(app, 0, Act::ConfirmDiscard, cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::Discard {
                        thread_id: thread.id.clone()
                    })
                );
                let before = app.projects[0].screens.threads.changes.sent.len();
                act(app, 0, Act::Merge, cx);
                assert_eq!(app.projects[0].screens.threads.changes.sent.len(), before);
                app.projects[0]
                    .screens
                    .threads
                    .changes
                    .on_changes(&thread.id, Changes::default());
                app.projects[0]
                    .screens
                    .threads
                    .changes
                    .snapshots
                    .get_mut(&thread.id)
                    .unwrap()
                    .message = "Subject\n\nBody".into();
                act(app, 0, Act::Commit, cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::Commit {
                        thread_id: thread.id.clone(),
                        message: "Subject\n\nBody".into()
                    })
                );
                app.projects[0]
                    .screens
                    .threads
                    .changes
                    .on_changes(&thread.id, Changes::default());
                act(app, 0, Act::Merge, cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::Merge {
                        thread_id: thread.id.clone()
                    })
                );
                app.projects[0]
                    .screens
                    .threads
                    .changes
                    .on_changes(&thread.id, Changes::default());
                act(app, 0, Act::Request(GitJobAction::Push), cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::RequestGit {
                        thread_id: thread.id.clone(),
                        action: GitJobAction::Push
                    })
                );
                app.projects[0].screens.threads.changes.changed(&thread.id);
                app.projects[0].screens.threads.set_thread_for_test(
                    thread.clone(),
                    vec![job(&thread, GitJobAction::Push, GitJobStatus::Done)],
                );
                act(app, 0, Act::Request(GitJobAction::PullRequest), cx);
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&ThreadCommand::RequestGit {
                        thread_id: thread.id.clone(),
                        action: GitJobAction::PullRequest
                    })
                );
                for approve in [true, false] {
                    app.projects[0].screens.threads.changes.changed(&thread.id);
                    app.projects[0].screens.threads.set_thread_for_test(
                        thread.clone(),
                        vec![job(&thread, GitJobAction::Push, GitJobStatus::Pending)],
                    );
                    act(
                        app,
                        0,
                        Act::Decide {
                            request_id: "request-1".into(),
                            approve,
                        },
                        cx,
                    );
                    let command = if approve {
                        ThreadCommand::ApproveGit {
                            thread_id: thread.id.clone(),
                            request_id: "request-1".into(),
                        }
                    } else {
                        ThreadCommand::DenyGit {
                            thread_id: thread.id.clone(),
                            request_id: "request-1".into(),
                        }
                    };
                    assert_eq!(
                        app.projects[0].screens.threads.changes.sent.last(),
                        Some(&command)
                    );
                }
            })
        });

        for approve in [true, false] {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.projects[0].screens.threads.set_thread_for_test(
                        thread.clone(),
                        vec![job(&thread, GitJobAction::Push, GitJobStatus::Pending)],
                    );
                    app.projects[0].screens.threads.changes = State::default();
                    window.focus(&app.focus_handle(), cx);
                    cx.notify();
                })
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let id = if approve {
                "git-stream-Push-Pending-true"
            } else {
                "git-stream-Push-Pending-false"
            };
            let bounds = visual_cx
                .debug_bounds(id)
                .expect("pending GitJob decision button");
            visual_cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
            visual_cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
            app.read_with(visual_cx, |app, _| {
                let expected = if approve {
                    ThreadCommand::ApproveGit {
                        thread_id: thread.id.clone(),
                        request_id: "request-1".into(),
                    }
                } else {
                    ThreadCommand::DenyGit {
                        thread_id: thread.id.clone(),
                        request_id: "request-1".into(),
                    }
                };
                assert_eq!(
                    app.projects[0].screens.threads.changes.sent.last(),
                    Some(&expected)
                );
            });
        }
    }
}
