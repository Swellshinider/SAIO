//! Guided-workflow stage cards, approval helpers, and the budget-exceeded banner.

use super::*;
use crate::theme::px;

pub(crate) fn guide_is_active(status: GuideStatus) -> bool {
    matches!(
        status,
        GuideStatus::Running | GuideStatus::Waiting | GuideStatus::Paused
    )
}

/// A stage card. Approve (Waiting) and Continue (Paused) show only on the guide's current card,
/// each with Cancel.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn render_guide_stage(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    item: &ThreadItem,
    stage: usize,
    total: usize,
    title: &str,
    gate: bool,
    status: GuideStatus,
    brief: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let tone = match status {
        GuideStatus::Running => Tone::Info,
        GuideStatus::Waiting | GuideStatus::Paused => Tone::Warning,
        GuideStatus::Done => Tone::Success,
        GuideStatus::Cancelled => Tone::Neutral,
    };
    let tc = theme::tone_colors(tone, cx);
    let key = match status {
        GuideStatus::Running => "running",
        GuideStatus::Waiting => "waiting",
        GuideStatus::Paused => "paused",
        GuideStatus::Done => "done",
        GuideStatus::Cancelled => "cancelled",
    };
    let heading = locale.format(
        "threads.guide.stage",
        &[
            ("index", (stage + 1).to_string().as_str()),
            ("total", total.to_string().as_str()),
            ("title", title),
        ],
    );
    let current = thread
        .guide
        .as_ref()
        .is_some_and(|g| g.item_id.as_deref() == Some(item.id.as_str()));
    let gate_brief = if !gate {
        None
    } else if !brief.trim().is_empty() {
        Some(brief.trim().to_owned())
    } else if current {
        // Fallback only for an active card persisted before `GuideStage.brief` existed.
        thread
            .guide
            .as_ref()
            .and_then(|g| g.stages.get(stage))
            .filter(|st| st.gate && !st.prompt.trim().is_empty())
            .map(|st| st.prompt.trim().to_owned())
    } else {
        None
    };
    let hint = match status {
        GuideStatus::Waiting if current => Some("threads.guide.waiting_hint"),
        GuideStatus::Paused if current => Some("threads.guide.paused_hint"),
        _ => None,
    };
    let actions = current && matches!(status, GuideStatus::Waiting | GuideStatus::Paused);
    let busy = thread.status.is_active();
    let send = |action: GuideAction| {
        let root = app.projects[index].root.clone();
        let thread_id = thread.id.clone();
        cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::Guide {
                    thread_id: thread_id.clone(),
                    action: action.clone(),
                });
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        })
    };
    let mut cancel = Button::new(SharedString::from(format!("guide-cancel-{}", item.id)))
        .debug_selector(|| "guide-cancel".into())
        .secondary()
        .small()
        .label(locale.text("threads.guide.cancel").to_owned())
        .disabled(busy)
        .on_click(send(GuideAction::Cancel));
    let (go_id, go_label, go_action) = if status == GuideStatus::Waiting {
        (
            "guide-approve",
            "threads.guide.approve",
            GuideAction::Approve {
                item_id: item.id.clone(),
            },
        )
    } else {
        (
            "guide-continue",
            "threads.guide.continue",
            GuideAction::Continue,
        )
    };
    let mut go = Button::new(SharedString::from(format!("{go_id}-{}", item.id)))
        .debug_selector(move || go_id.into())
        .primary()
        .small()
        .label(locale.text(go_label).to_owned())
        .disabled(busy)
        .on_click(send(go_action));
    if busy {
        let tip = locale.text("threads.guide.busy").to_owned();
        go = go.tooltip(tip.clone());
        cancel = cancel.tooltip(tip);
    }

    v_flex()
        .w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(tc.border)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(theme::status_dot(tone, cx))
                        .child(
                            div()
                                .min_w_0()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        ),
                )
                .child(theme::tone_chip(
                    tone,
                    locale
                        .text(&format!("threads.guide.status.{key}"))
                        .to_owned(),
                    cx,
                )),
        )
        .when_some(gate_brief, |col, note| {
            let sel = format!("guide-gate-brief-{}", item.id);
            col.child(
                div()
                    .debug_selector(move || sel.clone())
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .text_xs()
                    .text_color(s.text)
                    .child(note),
            )
        })
        .when_some(hint, |col, key| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.secondary)
                    .child(locale.text(key).to_owned()),
            )
        })
        .when(actions, |col| {
            col.child(
                h_flex()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(s.border)
                    .justify_end()
                    .gap(px(8.0))
                    .child(cancel)
                    .child(go),
            )
        })
        .when(current && status == GuideStatus::Waiting, |col| {
            col.child(crate::ui::plan_revision::render_guide(
                app, index, thread, cx,
            ))
        })
        .into_any_element()
}

pub(super) fn approval_reason_text(locale: Locale, code: &str) -> String {
    let key = format!("threads.approval.reason.{code}");
    let text = locale.text(&key);
    if text == key {
        code.to_owned()
    } else {
        text.to_owned()
    }
}

pub(super) fn approval_target(action: &ThreadApprovalAction) -> String {
    match action {
        ThreadApprovalAction::WriteFile { path } | ThreadApprovalAction::DeleteFile { path } => {
            path.clone()
        }
        ThreadApprovalAction::ExecCommand { command } => command.clone(),
        ThreadApprovalAction::NetworkAccess { host } => host.clone(),
        ThreadApprovalAction::ToolCall { tool, summary } => {
            if summary.is_empty() {
                tool.clone()
            } else {
                format!("{tool}: {summary}")
            }
        }
    }
}

pub(super) fn default_extend_delta(dim: BudgetDimension) -> u64 {
    match dim {
        BudgetDimension::Cost => 5,
        BudgetDimension::Turns => 10,
        BudgetDimension::Tokens => 250_000,
        BudgetDimension::Runtime => 30,
    }
}

pub(super) fn render_budget_exceeded_banner(
    thread: &Thread,
    dim: BudgetDimension,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let danger = theme::tone_colors(Tone::Danger, cx);
    let dim_label = locale
        .text(&format!("threads.budget.dim.{}", dim.key()))
        .to_owned();
    let msg = locale.format("threads.budget.exceeded", &[("dimension", &dim_label)]);
    let r_ext = root.to_path_buf();
    let tid = thread.id.clone();
    let delta = default_extend_delta(dim);

    h_flex()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(danger.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(danger.fg)
                .child(msg),
        )
        .child(
            Button::new("thread-extend-budget")
                .primary()
                .xsmall()
                .label(locale.text("threads.budget.extend").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_ext)
                        && let Some(sup) = &app.projects[i].threads
                    {
                        sup.send(ThreadCommand::ExtendBudget {
                            thread_id: tid.clone(),
                            dimension: dim,
                            delta,
                        });
                        app.schedule_poll_if_needed(cx);
                        cx.notify();
                    }
                })),
        )
        .into_any_element()
}
