//! The task automation: one sentence of what is saved, its state and its controls. The form
//! is in a modal.

use gpui_kit::component::Disableable;
use gpui_kit::component::spinner::Spinner;

use super::*;
use crate::model::{AutomationPhase, TaskPickerMode};
use crate::theme::px;
use crate::ui::runs::automation;

/// `seconds` in the largest unit that holds it whole.
pub(super) fn every(seconds: u64) -> String {
    match seconds {
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

pub(super) fn section(app: &SaioApp, index: usize, root: &Path, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let entry = &app.projects[index];
    let has_handle = entry.automation.is_some();
    let status = automation::current_status(entry);
    let ui = &entry.screens.runs.automation;
    let saved = ui.saved();
    let chosen = !saved.workflow_id.trim().is_empty();
    let found_workflow = chosen
        .then(|| {
            ui.workflows()
                .iter()
                .find(|(id, _)| *id == saved.workflow_id)
                .map(|(_, name)| name.as_str())
        })
        .flatten();
    let workflow_missing = chosen && ui.workflows_loaded() && found_workflow.is_none();

    let sentence = if chosen {
        let seconds = ui
            .card_seconds(&saved.workflow_id)
            .map_or(u64::from(saved.interval_minutes) * 60, u64::from);
        let workflow = found_workflow.unwrap_or_else(|| {
            if workflow_missing {
                locale.text("runs.page.deleted_workflow")
            } else {
                saved.workflow_id.as_str()
            }
        });
        let key = match saved.picker_mode {
            TaskPickerMode::Priority => "runs.page.tasks.priority",
            TaskPickerMode::Agent => "runs.page.tasks.agent",
        };
        locale.format(
            key,
            &[
                ("every", &every(seconds)),
                ("workflow", &crate::run::logs::plain(workflow)),
            ],
        )
    } else {
        locale.text("runs.page.triggers.flow_required").to_owned()
    };

    let active = matches!(
        status.phase,
        AutomationPhase::Waiting { .. }
            | AutomationPhase::Picking
            | AutomationPhase::Running { .. }
    );
    let busy = matches!(
        status.phase,
        AutomationPhase::Picking | AutomationPhase::Running { .. }
    );
    let paused = matches!(status.phase, AutomationPhase::Paused { .. });

    let main = if active {
        Button::new("runs-auto-pause")
            .debug_selector(|| "runs-auto-pause".into())
            .secondary()
            .small()
            .disabled(!has_handle)
            .label(locale.text("runs.automation.action.pause").to_owned())
            .on_click(click(root, cx, |app, root, _, cx| {
                if let Some(i) = app.entry_index(root)
                    && let Some(handle) = &app.projects[i].automation
                {
                    handle.pause_loop();
                    cx.notify();
                }
            }))
    } else {
        let label = if paused {
            "runs.automation.action.resume"
        } else {
            "runs.automation.action.start"
        };
        Button::new("runs-auto-start")
            .debug_selector(|| "runs-auto-start".into())
            .primary()
            .small()
            .icon(theme::icon::PLAY)
            .disabled(!has_handle || !chosen || workflow_missing)
            .label(locale.text(label).to_owned())
            .on_click(click(root, cx, |app, root, _, cx| {
                if let Some(i) = app.entry_index(root)
                    && let Some(handle) = &app.projects[i].automation
                {
                    handle.start_loop();
                    cx.notify();
                }
            }))
    };
    let controls = h_flex()
        .w_full()
        .flex_wrap()
        .justify_end()
        .gap(px(8.0))
        .child(main)
        .child(
            Button::new("runs-auto-check-now")
                .debug_selector(|| "runs-auto-check-now".into())
                .outline()
                .small()
                .icon(theme::icon::REFRESH)
                .disabled(!has_handle || !chosen || workflow_missing || busy)
                .label(locale.text("runs.automation.action.check_now").to_owned())
                .on_click(click(root, cx, |app, root, _, cx| {
                    if let Some(i) = app.entry_index(root)
                        && let Some(handle) = &app.projects[i].automation
                    {
                        handle.check_now();
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("runs-auto-configure")
                .debug_selector(|| "runs-auto-configure".into())
                .ghost()
                .small()
                .icon(theme::icon::SETTINGS)
                .label(locale.text("runs.page.tasks.configure").to_owned())
                .on_click(click(root, cx, |app, root, _, cx| {
                    if let Some(i) = app.entry_index(root) {
                        let ui = &mut app.projects[i].screens.runs.automation;
                        ui.close();
                        ui.open = true;
                        cx.notify();
                    }
                })),
        );

    let mut card = theme::card(cx).w_full().gap(px(10.0)).child(
        div()
            .debug_selector(|| "runs-auto-card".into())
            .w_full()
            .text_sm()
            .text_color(s.text)
            .child(sentence),
    );

    // With no workflow there is nothing to warn about yet.
    let badge = chosen.then(|| {
        let (tone, label) = automation::status_badge(locale, &status.phase);
        h_flex()
            .debug_selector(|| "runs-auto-status-badge".into())
            .items_center()
            .gap(px(6.0))
            .when(matches!(status.phase, AutomationPhase::Picking), |row| {
                row.child(Spinner::new().xsmall())
            })
            .child(theme::badge(tone, label, cx))
            .into_any_element()
    });
    if chosen {
        let reason = match &status.phase {
            AutomationPhase::Paused { reason } => Some(reason.as_str()),
            _ => None,
        };
        let paused_for_missing = workflow_missing
            && matches!(
                reason,
                Some("workflow_not_found" | "not_found" | "reopened" | "operator")
            );
        if let Some(reason) = reason {
            let notice_reason = if paused_for_missing {
                "workflow_not_found"
            } else {
                reason
            };
            card = card.child(
                div()
                    .debug_selector(|| "runs-auto-paused-notice".into())
                    .child(theme::notice(
                        Tone::Warning,
                        automation::paused_notice(locale, notice_reason),
                        cx,
                    )),
            );
        }
        if workflow_missing && !paused_for_missing {
            card = card.child(
                div()
                    .debug_selector(|| "runs-auto-missing-flow-notice".into())
                    .child(theme::notice(
                        Tone::Warning,
                        locale
                            .text("runs.automation.workflow_deleted_notice")
                            .to_owned(),
                        cx,
                    )),
            );
        }
        // The pause or missing-workflow notice already says an error that caused it.
        if let Some(error) = status.last_error.as_deref().filter(|error| {
            reason != Some(*error)
                && !(workflow_missing && matches!(*error, "workflow_not_found" | "not_found"))
        }) {
            let text = locale.format(
                "runs.automation.last_error",
                &[("error", &automation::reason_text(locale, error))],
            );
            card = card.child(
                div()
                    .debug_selector(|| "runs-auto-error-notice".into())
                    .child(theme::notice(Tone::Danger, text, cx)),
            );
        }
    }

    super::section(
        locale.text("runs.page.tasks.title"),
        badge,
        card.child(controls),
        cx,
    )
}

pub(super) fn modal(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if !app.projects[index].screens.runs.automation.open {
        return None;
    }
    let locale = app.locale;
    let body = automation::render_form(app, index, root, locale, cx);
    let footer = h_flex().w_full().justify_end().child(
        Button::new("runs-auto-close")
            .debug_selector(|| "runs-auto-close".into())
            .outline()
            .small()
            .label(locale.text("runs.page.close").to_owned())
            .on_click(click(root, cx, |app, root, _, cx| {
                if let Some(i) = app.entry_index(root) {
                    leave(app, i, Then::Close, cx);
                }
            })),
    );
    Some(super::modal(
        locale.text("runs.automation.title").to_owned(),
        body,
        footer,
        root,
        cx,
    ))
}
