//! Live inline workflow run card embedded in a thread stream (`ThreadItemKind::RunCard`).
//!
//! Draws the persisted `Run` and `Approval` records, borrowing approvals, actions and activity
//! from `ui::runs`, and dispatches commands to the `Runner`.
//! All untrusted agent/report/question text is rendered strictly as sanitized plain text.

use crate::theme::px;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::runs;
use crate::app::SaioApp;
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::*;
use crate::run::logs;
use crate::run::report;
use crate::run::{Command, QuestionTarget};
use crate::theme::{self, Tone};
use crate::ui::confirm::{self, Confirm};
use crate::ui::threads::activity_fold;

mod steps;
#[cfg(test)]
mod tests;

const QUESTION_PREVIEW_MAX_H: f32 = 180.0;
const RESULT_MAX_H: f32 = 360.0;

pub(crate) type AnswerKey = (String, String, QuestionTarget);

fn fold_open(folds: &HashMap<String, bool>, key: &str, default_open: bool) -> bool {
    folds.get(key).copied().unwrap_or(default_open)
}

fn toggle_fold(folds: &mut HashMap<String, bool>, key: String, default_open: bool) {
    let open = fold_open(folds, &key, default_open);
    folds.insert(key, !open);
}

/// Asks before cancelling the run of a card.
pub(crate) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let threads = &app.projects[index].screens.threads;
    let run_id = threads.confirm_cancel_run.clone()?;
    let (run, _) = threads.cached_runs.get(&run_id)?;
    if !runs::can_cancel(run) {
        return None;
    }
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let close = move |app: &mut SaioApp| {
        if let Some(i) = app.entry_index(&root) {
            app.projects[i].screens.threads.confirm_cancel_run = None;
        }
    };
    let title = run.display_title();
    let root = app.projects[index].root.clone();
    let accept = move |app: &mut SaioApp, cx: &mut Context<SaioApp>| {
        let command = Command::Cancel(run_id.clone());
        dispatch_command(app, &root, &run_id, command, cx);
    };
    Some(cancel_dialog(locale, title, close, accept, cx))
}

/// The one question asked before a run is cancelled, from a card or from Automations.
pub(crate) fn cancel_dialog(
    locale: Locale,
    title: String,
    close: impl Fn(&mut SaioApp) + 'static,
    accept: impl Fn(&mut SaioApp, &mut Context<SaioApp>) + 'static,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let ask = Confirm {
        id: "rc-cancel",
        title: locale.text("runs.action.cancel").to_owned(),
        prompt: locale.text("runs.cancel.confirm").to_owned(),
        subject: Some(title),
        extra: None,
        back: locale.text("runs.action.keep").to_owned(),
        accept: locale.text("runs.action.cancel_confirm").to_owned(),
        blocked: false,
    };
    confirm::dialog(ask, close, accept, cx)
}

fn dispatch_command(
    app: &mut SaioApp,
    root: &Path,
    run_id: &str,
    command: Command,
    cx: &mut Context<SaioApp>,
) {
    let Some(idx) = app.entry_index(root) else {
        return;
    };
    app.projects[idx].screens.threads.confirm_cancel_run = None;
    if let Some(runner) = &app.projects[idx].runner {
        runner.send(command);
        app.projects[idx].screens.runs.entered();
        app.projects[idx].screens.threads.on_run_changed(run_id);
        app.schedule_poll_if_needed(cx);
    } else {
        let msg = super::error_text(app.locale, &Error::Validation("invalid_state"));
        app.toasts.push(msg, Tone::Danger);
    }
    cx.notify();
}

/// Prunes answered/resolved question drafts only for runs inspected in the current thread,
/// preserving drafts belonging to runs in other threads across navigation.
pub(crate) fn prune_run_answers(
    answers: &mut HashMap<AnswerKey, String>,
    inspected_runs: &HashSet<String>,
    active_questions: &[AnswerKey],
) {
    answers.retain(|k, _| !inspected_runs.contains(&k.0) || active_questions.contains(k));
}

/// Keeps GPUI `TextareaState` entities synced with pending agent questions across all
/// embedded `RunCard`s in the currently open thread.
pub(crate) fn sync_question_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let screens = &mut app.projects[index].screens;
    for (run, _) in screens.threads.cached_runs.values() {
        screens.runs.revisions.reconcile_run(run);
    }
    let root = app.projects[index].root.clone();
    let inspected_runs: HashSet<String> = app.projects[index]
        .screens
        .threads
        .cached_runs
        .keys()
        .cloned()
        .collect();
    let active_questions: Vec<AnswerKey> = app.projects[index]
        .screens
        .threads
        .cached_runs
        .values()
        .flat_map(|(run, _)| {
            let run_id = run.id.clone();
            run.nodes
                .iter()
                .filter(|node| node.status == NodeStatus::AwaitingAnswer)
                .flat_map(move |node| {
                    let run_id = run_id.clone();
                    let node_id = node.node_id.clone();
                    let round = node.round;
                    node.agent_instances
                        .iter()
                        .enumerate()
                        .filter_map(move |(i, inst)| {
                            inst.question.as_ref()?;
                            Some((
                                run_id.clone(),
                                node_id.clone(),
                                QuestionTarget {
                                    instance: i as u32,
                                    round,
                                    question: inst.question_id,
                                },
                            ))
                        })
                })
                .collect::<Vec<_>>()
        })
        .collect();

    {
        let threads = &mut app.projects[index].screens.threads;
        prune_run_answers(&mut threads.run_answers, &inspected_runs, &active_questions);
        threads
            .run_answer_inputs
            .retain(|k, _| active_questions.contains(k));
    }

    for key in active_questions {
        if app.projects[index]
            .screens
            .threads
            .run_answer_inputs
            .contains_key(&key)
        {
            continue;
        }
        let initial = app.projects[index]
            .screens
            .threads
            .run_answers
            .entry(key.clone())
            .or_default()
            .clone();
        let placeholder = app.locale.text("runs.questions.answer").to_owned();
        let entity = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let root_sub = root.clone();
        let key_sub = key.clone();
        let sub = cx.subscribe(&entity, move |app, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let text = input.read(cx).value().to_string();
                if let Some(idx) = app.entry_index(&root_sub) {
                    app.projects[idx]
                        .screens
                        .threads
                        .run_answers
                        .insert(key_sub.clone(), text);
                    cx.notify();
                }
            }
        });
        app.projects[index]
            .screens
            .threads
            .run_answer_inputs
            .insert(key, (entity, sub));
    }
}

/// Renders one `ThreadItemKind::RunCard` inside the thread stream.
pub(crate) fn render(
    app: &mut SaioApp,
    index: usize,
    item_id: &str,
    run_id: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let threads = &app.projects[index].screens.threads;

    let Some((run, approvals)) = threads.cached_runs.get(run_id).cloned() else {
        return h_flex()
            .id(SharedString::from(format!("thread-run-card-{item_id}")))
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .items_center()
            .gap(px(8.0))
            .child(
                Icon::new(theme::icon::WORKFLOW)
                    .xsmall()
                    .text_color(s.muted),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.format("threads.run_card.missing", &[("id", run_id)])),
            )
            .into_any_element();
    };

    let run = &run;
    let (tone, status_text) = runs::run_badge(locale, run.status, run.is_blocked());
    let finished_steps = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Succeeded | NodeStatus::Skipped))
        .count();
    let total_steps = run.nodes.len();
    let compact_stats = format!(
        "{} · {finished_steps}/{total_steps}",
        runs::run_cost(locale, run.totals.cost_usd, run.cost_unreported())
    );
    let room = threads.cached_resumable.contains(&run.id);

    let pending_approvals: Vec<&Approval> = approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .collect();
    let has_questions = run.nodes.iter().any(|n| {
        n.status == NodeStatus::AwaitingAnswer
            && n.agent_instances.iter().any(|a| a.question.is_some())
    });
    let border_color = if !pending_approvals.is_empty() || has_questions {
        theme::tone_colors(Tone::Warning, cx).border
    } else if run.status == RunStatus::Failed {
        theme::tone_colors(Tone::Danger, cx).border
    } else {
        s.border_strong
    };

    let status_indicator: AnyElement = if run.status == RunStatus::Running {
        Spinner::new().xsmall().into_any_element()
    } else {
        theme::status_dot(tone, cx).into_any_element()
    };

    let mut header_actions = h_flex()
        .max_w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(s.muted)
                .child(compact_stats),
        );

    if runs::can_cancel(run) {
        if run.status == RunStatus::Interrupted {
            let r_resume = root.clone();
            let rid_resume = run.id.clone();
            let allowed = runs::can_resume(run, room);
            let mut resume_btn = Button::new(SharedString::from(format!("rc-resume-{item_id}")))
                .primary()
                .small()
                .disabled(!allowed)
                .label(locale.text("runs.action.resume").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_command(
                        app,
                        &r_resume,
                        &rid_resume,
                        Command::Resume(rid_resume.clone()),
                        cx,
                    );
                }));
            if !room {
                resume_btn = resume_btn.tooltip(locale.text("threads.run_card.no_room").to_owned());
            }
            header_actions = header_actions.child(resume_btn);
        }
        let r_ask = root.clone();
        let rid_ask = run.id.clone();
        header_actions = header_actions.child(
            Button::new(SharedString::from(format!("rc-cancel-{item_id}")))
                .ghost()
                .xsmall()
                .label(locale.text("runs.action.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(idx) = app.entry_index(&r_ask) {
                        app.projects[idx].screens.threads.confirm_cancel_run =
                            Some(rid_ask.clone());
                        cx.notify();
                    }
                })),
        );
    }

    let copied = run.clone();
    header_actions = header_actions.child(
        Button::new(SharedString::from(format!("rc-copy-{item_id}")))
            .debug_selector(|| "rc-copy".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::COPY)
            .tooltip(locale.text("runs.export.copy").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                runs::copy_run_summary(app, &copied, cx);
            })),
    );

    // The names have lines of their own, and the actions drop below them when the card is narrow.
    let header = h_flex()
        .debug_selector(|| "rc-header".into())
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            v_flex()
                .flex_basis(px(260.0))
                .flex_grow(1.0)
                .min_w_0()
                .gap(px(2.0))
                .child(
                    // The name takes a line of its own rather than shrinking to a few letters.
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(status_indicator)
                        .child(theme::badge(tone, status_text, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(120.0))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(logs::plain(&run.flow.name)),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "rc-title".into())
                        .w_full()
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(logs::plain(&run.display_title())),
                ),
        )
        .child(header_actions);

    let step_strip = steps::render_strip(app, index, item_id, run, cx);

    let (failures, more_failures) = runs::header_failure_notices(locale, run);
    let cause_line = run.cause.as_deref().map(|code| {
        let cause = runs::lookup(locale, "runs.code", code);
        locale.format("runs.meta.cause", &[("cause", &cause)])
    });

    // The failures listed here are not said again by the activity below.
    let said: Vec<String> = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Blocked | NodeStatus::Failed))
        .filter(|n| n.failure.is_some())
        .take(failures.len())
        .map(|n| n.node_id.clone())
        .collect();
    let actions = steps::render_actions(app, index, run, &root, cx);
    let conflicts = runs::conflicts(run, &root, locale, cx);
    let approval_blocks = runs::approvals(app, index, run, &approvals, &root, cx);
    let question_blocks = render_inline_questions(app, index, item_id, run, &root, cx);

    let (r_focus, rid_focus) = (root.clone(), run.id.clone());
    let activity = steps::render_activity(app, index, item_id, run, &said, cx);
    let mut card = v_flex()
        .id(SharedString::from(format!("thread-run-card-{item_id}")))
        .debug_selector(|| "rc-card".into())
        .on_click(cx.listener(move |app, _, _, cx| {
            steps::focus(app, &r_focus, &rid_focus, cx);
        }))
        .w_full()
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(border_color)
        .child(header)
        .child(step_strip);

    if let Some(cause) = cause_line {
        card = card.child(theme::notice(Tone::Danger, cause, cx));
    }
    for notice in failures {
        card = card.child(theme::notice(Tone::Danger, notice, cx));
    }
    if let Some(more) = more_failures {
        card = card.child(div().text_xs().text_color(s.muted).child(more));
    }
    // Above what waits on the operator, so output that grows never pushes it out of view.
    if let Some(activity) = activity {
        card = card.child(activity);
    }
    for block in actions.into_iter().chain(conflicts).chain(approval_blocks) {
        card = card.child(block);
    }
    if let Some(result) = render_result(locale, run, cx) {
        card = card.child(result);
    }
    card = card.child(super::plan_revision::render_history(app, run, cx));
    // A pending gate has its form inside its approval block.
    for node in run.nodes.iter().filter(|n| {
        n.failure.as_deref() == Some("approval_rejected")
            && crate::run::revision::can_request(run, &n.node_id)
    }) {
        card = card.child(
            v_flex()
                .debug_selector(|| "run-card-rejected-gate".into())
                .w_full()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(logs::plain(&node.node_id)),
                )
                .child(super::plan_revision::render_run(
                    app,
                    index,
                    run,
                    &node.node_id,
                    cx,
                )),
        );
    }
    for block in question_blocks {
        card = card.child(block);
    }

    card.into_any_element()
}

/// What the run answered, so the conversation shows it below the steps.
fn render_result(locale: Locale, run: &Run, cx: &App) -> Option<AnyElement> {
    let steps = runs::build_run_result(locale, run);
    if steps.is_empty() {
        return None;
    }
    let s = theme::surfaces(cx);
    let mut body = v_flex().w_full().gap(px(10.0)).p(px(10.0));
    for step in steps {
        let mut block = v_flex().w_full().gap(px(2.0)).child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.muted)
                .child(step.node),
        );
        for line in step.lines {
            block = block.child(div().text_sm().text_color(s.text).child(line));
        }
        if step.cut {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("runs.approvals.report_cut").to_owned()),
            );
        }
        body = body.child(block);
    }
    Some(
        v_flex()
            .debug_selector(|| "run-card-result".into())
            .w_full()
            .gap(px(6.0))
            .child(
                div()
                    .text_xs()
                    .text_color(s.secondary)
                    .child(locale.text("threads.run_card.result").to_owned()),
            )
            .child(
                div()
                    .w_full()
                    .max_h(px(RESULT_MAX_H))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .into_any_element(),
    )
}

fn render_inline_questions(
    app: &SaioApp,
    index: usize,
    item_id: &str,
    run: &Run,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let threads = &app.projects[index].screens.threads;
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let warn = theme::tone_colors(Tone::Warning, cx);
    let danger = theme::tone_colors(Tone::Danger, cx);
    let mut cards = Vec::new();

    for node in run
        .nodes
        .iter()
        .filter(|n| n.status == NodeStatus::AwaitingAnswer)
    {
        for (i, instance) in node.agent_instances.iter().enumerate() {
            let Some(question) = instance.question.as_deref() else {
                continue;
            };
            let target = QuestionTarget {
                instance: i as u32,
                round: node.round,
                question: instance.question_id,
            };
            let key = (run.id.clone(), node.node_id.clone(), target);
            let draft = threads.run_answers.get(&key).cloned().unwrap_or_default();
            let too_long = draft.trim().chars().count() > report::MAX_ANSWER;
            let ready = runs::is_live(run) && !draft.trim().is_empty() && !too_long;

            let inst_num = (target.instance + 1).to_string();
            let for_instance = locale.format(
                "runs.questions.for_instance",
                &[
                    ("node", &logs::plain(&node.node_id)),
                    ("instance", &inst_num),
                ],
            );

            let mut q_lines = v_flex().w_full().gap(px(4.0)).p(px(10.0));
            for line in question.lines() {
                q_lines =
                    q_lines.child(div().text_sm().text_color(s.text).child(logs::plain(line)));
            }

            let mut card = v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(8.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.elevated)
                .border_1()
                .border_color(warn.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(theme::status_dot(Tone::Warning, cx))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(warn.fg)
                                        .child(locale.text("runs.questions.title").to_owned()),
                                ),
                        )
                        .child(div().text_xs().text_color(s.muted).child(for_instance)),
                )
                .child(
                    div()
                        .w_full()
                        .max_h(px(QUESTION_PREVIEW_MAX_H))
                        .rounded(px(6.0))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .overflow_y_scrollbar()
                        .child(q_lines),
                );

            if let Some((input_entity, _)) = threads.run_answer_inputs.get(&key) {
                card = card.child(Textarea::new(input_entity));
            }
            if too_long {
                let max = report::MAX_ANSWER.to_string();
                let text = locale.format("runs.questions.too_long", &[("max", &max)]);
                card = card.child(div().text_xs().text_color(danger.fg).child(text));
            }

            let r_ans = root.to_path_buf();
            let r_dec = root.to_path_buf();
            let run_ans = run.id.clone();
            let run_dec = run.id.clone();
            let node_ans = node.node_id.clone();
            let node_dec = node.node_id.clone();
            let key_ans = key.clone();

            card = card.child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new(SharedString::from(format!(
                            "rc-{item_id}-decline-{}-{}-{}",
                            node.node_id, target.instance, target.question
                        )))
                        .outline()
                        .small()
                        .disabled(!runs::is_live(run))
                        .label(locale.text("runs.action.decline").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            dispatch_command(
                                app,
                                &r_dec,
                                &run_dec,
                                Command::Decline {
                                    run: run_dec.clone(),
                                    node: node_dec.clone(),
                                    target,
                                },
                                cx,
                            );
                        })),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "rc-{item_id}-answer-{}-{}-{}",
                            node.node_id, target.instance, target.question
                        )))
                        .primary()
                        .small()
                        .disabled(!ready)
                        .label(locale.text("runs.action.answer").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let text = app
                                .entry_index(&r_ans)
                                .and_then(|idx| {
                                    app.projects[idx].screens.threads.run_answers.get(&key_ans)
                                })
                                .map(|s| s.trim().to_owned())
                                .unwrap_or_default();
                            if text.is_empty() || text.chars().count() > report::MAX_ANSWER {
                                return;
                            }
                            dispatch_command(
                                app,
                                &r_ans,
                                &run_ans,
                                Command::Answer {
                                    run: run_ans.clone(),
                                    node: node_ans.clone(),
                                    target,
                                    text,
                                },
                                cx,
                            );
                        })),
                    ),
            );

            cards.push(card.into_any_element());
        }
    }

    cards
}

/// Dispatches an approval decision from a thread's embedded `RunCard` (used by tests & UI).
#[cfg(test)]
pub(crate) fn decide_approval_for_test(
    app: &mut SaioApp,
    root: &Path,
    run_id: &str,
    approval_id: &str,
    approve: bool,
    cx: &mut Context<SaioApp>,
) {
    let cmd = if approve {
        Command::Approve(approval_id.to_owned())
    } else {
        Command::Reject(approval_id.to_owned())
    };
    dispatch_command(app, root, run_id, cmd, cx);
}

/// Dispatches an agent question answer from a thread's embedded `RunCard` (used by tests & UI).
#[cfg(test)]
pub(crate) fn answer_question_for_test(
    app: &mut SaioApp,
    root: &Path,
    run_id: &str,
    node_id: &str,
    target: QuestionTarget,
    text: String,
    cx: &mut Context<SaioApp>,
) {
    dispatch_command(
        app,
        root,
        run_id,
        Command::Answer {
            run: run_id.to_owned(),
            node: node_id.to_owned(),
            target,
            text,
        },
        cx,
    );
}
