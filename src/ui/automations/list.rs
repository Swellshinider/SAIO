//! The cached lists of the screen, and its queue and recent runs.

use std::collections::HashSet;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;

use super::*;
use crate::error::Result;
use crate::i18n::Locale;
use crate::model::{ProjectTrigger, Run, RunQueueEntry, RunTriggerKind};
use crate::run::logs::plain;
use crate::store::Store;
use crate::theme::px;

/// How many of the newest runs are listed.
const SHOWN_RUNS: usize = 50;

pub(super) struct List {
    pub(super) runs: Vec<Run>,
    /// Run records that could not be read.
    pub(super) skipped: usize,
    pub(super) queue: Vec<RunQueueEntry>,
    pub(super) queue_paused: bool,
    pub(super) triggers: Vec<ProjectTrigger>,
    pub(super) triggers_paused: bool,
    /// Every workflow, as (id, name).
    pub(super) flows: Vec<(String, String)>,
    /// Whether `flows` was loaded from the app database.
    pub(super) flows_loaded: bool,
    /// Listed runs that have no conversation and cannot get one: no agent is enabled.
    pub(super) hostless: HashSet<String>,
}

fn read(store: &Store, app_store: Option<&Store>) -> Result<List> {
    let flows_loaded = app_store.is_some();
    let flows = match app_store {
        Some(app_store) => app_store
            .flows()?
            .into_iter()
            .map(|f| (f.id, f.name))
            .collect(),
        None => Vec::new(),
    };
    let can_host = match app_store {
        Some(app_store) => app_store.agents()?.iter().any(|a| a.enabled),
        None => false,
    };
    store.snapshot(|store| {
        let recent = store.recent_runs(SHOWN_RUNS)?;
        let mut hostless = HashSet::new();
        if !can_host {
            let hosted = store.hosted_run_ids()?;
            hostless.extend(
                recent
                    .runs
                    .iter()
                    .filter(|run| !hosted.contains(&run.id))
                    .map(|run| run.id.clone()),
            );
        }
        Ok(List {
            runs: recent.runs,
            skipped: recent.skipped,
            queue: store.run_queue()?,
            queue_paused: store.queue_state()?.paused,
            triggers: store.triggers()?,
            triggers_paused: store.trigger_state()?.paused,
            flows,
            flows_loaded,
            hostless,
        })
    })
}

/// Reads the lists when there are none yet or something changed.
pub(super) fn refresh(app: &mut SaioApp, index: usize) {
    let entry = &mut app.projects[index];
    let Mode::Project(ws) = &entry.mode else {
        return;
    };
    let page = &mut entry.screens.runs.page;
    if !page.stale && (page.list.is_some() || page.failed) {
        return;
    }
    page.stale = false;
    match read(&ws.store, app.app_store.as_ref()) {
        Ok(list) => {
            page.failed = false;
            page.list = Some(list);
        }
        Err(error) => {
            if !page.failed {
                app.toasts
                    .push(error_text(app.locale, &error), Tone::Danger);
                entry.screens.runs.problem(error.code());
            }
            entry.screens.runs.page.failed = true;
        }
    }
}

/// The task's title, else the trigger that started it, else the workflow.
pub(super) fn title(run: &Run) -> String {
    let from_trigger = !matches!(
        run.trigger.kind,
        RunTriggerKind::Manual | RunTriggerKind::Automation
    );
    plain(match &run.task {
        Some(task) => &task.title,
        None if from_trigger && !run.trigger.label.is_empty() => &run.trigger.label,
        None => &run.flow.name,
    })
}

pub(super) fn origin(locale: Locale, kind: RunTriggerKind) -> String {
    let key = match kind {
        RunTriggerKind::Manual => "runs.page.origin.manual",
        RunTriggerKind::Automation => "runs.page.origin.automation",
        RunTriggerKind::Schedule
        | RunTriggerKind::FileWatch
        | RunTriggerKind::TaskEvent
        | RunTriggerKind::GitEvent
        | RunTriggerKind::FlowCompleted => "runs.page.origin.trigger",
    };
    locale.text(key).to_owned()
}

fn row() -> Div {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(10.0))
}

/// The name on its own line, so nothing beside it can squeeze it out, and the rest under it.
fn two_lines(name: String, badge: impl IntoElement, about: String, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.0))
        .child(div().truncate().text_sm().text_color(s.text).child(name))
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(badge)
                .child(div().text_xs().text_color(s.muted).child(about)),
        )
}

fn cancel_button(
    id: &str,
    ask: impl Fn() -> Ask + 'static,
    locale: Locale,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Button {
    let selector = id.to_owned();
    Button::new(SharedString::from(id.to_owned()))
        .debug_selector(move || selector.clone())
        .ghost()
        .xsmall()
        .label(locale.text("common.cancel").to_owned())
        .on_click(click(root, cx, move |app, root, _, cx| {
            let ask = ask();
            update(app, root, cx, |page| page.confirm = Some(ask));
        }))
}

pub(super) fn section(app: &SaioApp, index: usize, root: &Path, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let Some(list) = &app.projects[index].screens.runs.page.list else {
        return div();
    };
    let resume = list.queue_paused.then(|| {
        h_flex()
            .items_center()
            .gap(px(8.0))
            .child(theme::badge(
                Tone::Warning,
                locale.text("runs.page.queue_paused").to_owned(),
                cx,
            ))
            .child(
                Button::new("runs-queue-resume")
                    .debug_selector(|| "runs-queue-resume".into())
                    .primary()
                    .small()
                    .label(locale.text("runs.queue.resume").to_owned())
                    .on_click(click(root, cx, |app, root, _, cx| {
                        runs::send(app, root, Command::ResumeQueue, cx);
                    })),
            )
            .into_any_element()
    });

    let mut found = Vec::new();
    for (position, entry) in list.queue.iter().enumerate() {
        let flow = list
            .flows
            .iter()
            .find(|(id, _)| *id == entry.flow_id)
            .map_or_else(
                || {
                    if list.flows_loaded {
                        locale.text("runs.page.deleted_workflow")
                    } else {
                        entry.flow_id.as_str()
                    }
                },
                |(_, name)| name.as_str(),
            );
        let label = format!("#{} {}", position + 1, plain(flow));
        let (id, subject) = (entry.id.clone(), label.clone());
        let cancel = cancel_button(
            &format!("queue-cancel-{}", entry.id),
            move || Ask::CancelQueued(id.clone(), subject.clone()),
            locale,
            root,
            cx,
        );
        found.push(
            row()
                .child(two_lines(
                    label,
                    theme::badge(
                        Tone::Neutral,
                        locale.text("runs.status.queued").to_owned(),
                        cx,
                    ),
                    origin(locale, entry.trigger.kind),
                    cx,
                ))
                .child(cancel)
                .into_any_element(),
        );
    }

    for run in &list.runs {
        let (tone, status) = runs::run_badge(locale, run.status, run.is_blocked());
        let hostless = list.hostless.contains(&run.id);
        let cancel = (hostless && runs::can_cancel(run)).then(|| {
            let (id, subject) = (run.id.clone(), title(run));
            cancel_button(
                &format!("run-cancel-{}", run.id),
                move || Ask::CancelRun(id.clone(), subject.clone()),
                locale,
                root,
                cx,
            )
        });
        let about = format!(
            "{} · {}",
            origin(locale, run.trigger.kind),
            runs::format_minute(&run.created_at)
        );
        let id_title = format!("automations-run-title-{}", run.id);
        let name = two_lines(title(run), theme::badge(tone, status, cx), about, cx)
            .debug_selector(move || id_title.clone())
            .when(hostless, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme::tone_colors(Tone::Warning, cx).fg)
                        .child(locale.text("runs.open.no_agent").to_owned()),
                )
            });
        let id = run.id.clone();
        let selector = format!("automations-run-{}", run.id);
        // The last row keeps its highlight inside the card's rounded corners.
        let last = list.runs.last().is_some_and(|other| other.id == run.id);
        found.push(
            row()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .cursor_pointer()
                .when(last, |row| row.rounded_b(cx.theme().radius_lg))
                .hover(|row| row.bg(s.hover))
                .tab_index(0)
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|row| row.bg(s.hover).border_color(s.accent))
                .on_click(click(root, cx, move |app, root, _, cx| {
                    app.open_run(root.clone(), id.clone(), cx);
                }))
                .child(name)
                .children(cancel)
                .child(
                    Icon::new(theme::icon::CHEVRON_RIGHT)
                        .xsmall()
                        .text_color(s.muted),
                )
                .into_any_element(),
        );
    }

    let body = rows(found, locale.text("runs.page.runs_empty"), cx);
    super::section(locale.text("runs.page.runs_title"), resume, body, cx)
}
