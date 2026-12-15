//! Approval helpers and the budget-exceeded banner.

use super::*;
use crate::theme::px;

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
