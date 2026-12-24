//! The inspector of the task picker step: its interval, which is part of the workflow, and the
//! project's task automation, which is not.

use std::path::{Path, PathBuf};

use super::*;
use crate::theme::px;
use crate::ui::runs::automation;

/// Before a frame: the project's automation settings are read, and step inputs made for another
/// project are dropped.
pub(super) fn sync(app: &mut SaioApp) {
    let index = app.current_index();
    let Some(ed) = app.workflows_ui.editing.as_mut() else {
        return;
    };
    let selected = ed.selected.clone();
    let is_picker = selected.is_some_and(|id| {
        ed.form
            .nodes
            .iter()
            .any(|n| n.node.id == id && n.node.kind == NodeKind::TaskPicker)
    });
    if !is_picker {
        return;
    }
    let root = index.map(|i| app.projects[i].root.clone());
    if ed
        .step_inputs
        .as_ref()
        .is_some_and(|si| si.picker_root != root)
    {
        ed.step_inputs = None;
    }
    if let Some(entry) = index.map(|i| &mut app.projects[i])
        && let Mode::Project(ws) = &entry.mode
    {
        entry
            .screens
            .runs
            .automation
            .refresh(&ws.store, app.app_store.as_ref());
        // Instructions saved elsewhere replace the textarea, or typing would save its old text.
        let stored = &entry.screens.runs.automation.saved().picker_prompt;
        if ed
            .step_inputs
            .as_ref()
            .is_some_and(|si| si.picker_stored != *stored)
        {
            ed.step_inputs = None;
        }
    }
}

/// The criteria of an AI pick, saved to the current project as they are typed.
pub(super) fn criteria_input(
    app: &SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> (Option<PathBuf>, String, Entity<TextareaState>, Subscription) {
    let entry = app.current();
    let root = entry.map(|e| e.root.clone());
    let stored = entry
        .map(|e| e.screens.runs.automation.saved().picker_prompt.clone())
        .unwrap_or_default();
    let input = cx.new(|cx| TextareaState::new(window, cx).default_value(stored.clone()));
    let target = root.clone();
    let sub = cx.subscribe(&input, move |app, input, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change)
            && let Some(root) = &target
        {
            let text = input.read(cx).value().to_string();
            automation::update_config(app, root, |c| c.picker_prompt.clone_from(&text), cx);
            // What the store kept of the text, so this save does not replace the textarea.
            let stored = app
                .entry(root)
                .map(|e| e.screens.runs.automation.saved().picker_prompt.clone());
            if let Some(stored) = stored
                && let Some(ed) = app.workflows_ui.editing.as_mut()
                && let Some(si) = ed
                    .step_inputs
                    .as_mut()
                    .filter(|si| si.picker_prompt == input)
            {
                si.picker_stored = stored;
            }
        }
    });
    (root, stored, input, sub)
}

/// Turns the automation on for `workflow_id`, asking first when it runs another workflow.
pub(super) fn switch(app: &mut SaioApp, root: &Path, on: bool, cx: &mut Context<SaioApp>) {
    let Some(id) = app
        .workflows_ui
        .editing
        .as_ref()
        .and_then(|ed| ed.id.clone())
    else {
        return;
    };
    if !on {
        automation::deactivate(app, root, cx);
        return;
    }
    let Some(entry) = app.entry(root) else {
        return;
    };
    let saved = entry.screens.runs.automation.saved();
    if saved.enabled && !saved.workflow_id.is_empty() && saved.workflow_id != id {
        app.workflows_ui.confirm_picker = Some(id);
        cx.notify();
    } else {
        automation::activate(app, root, &id, cx);
    }
}

pub(super) fn render(
    app: &SaioApp,
    ed: &Editing,
    issues: &[FlowIssue],
    si: &StepInputs,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let text = |key: &str| loc.text(key).to_owned();
    let muted = |content: String| div().text_xs().text_color(s.muted).child(content);

    let mut project = v_flex()
        .debug_selector(|| "wf-picker-project".into())
        .w_full()
        .pt(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .gap(px(10.0))
        .child(inspector_tabs::label_row(
            "wf-picker-project",
            text("workflows.picker.project"),
            Some(text("workflows.picker.project_hint").into()),
            cx,
        ));

    let open = app.current().filter(|e| matches!(e.mode, Mode::Project(_)));
    let Some(entry) = open else {
        project = project.child(muted(text("workflows.picker.no_project")));
        return panel(si, project, loc, cx);
    };
    let root = entry.root.clone();
    let state = &entry.screens.runs.automation;
    let config = state.saved();
    let on = config.enabled && ed.id.as_deref() == Some(config.workflow_id.as_str());

    // Turning it off is always possible.
    let blocked = if on {
        None
    } else if ed.id.is_none() || ed.dirty() {
        Some("workflows.picker.save_first")
    } else if flow::has_errors(issues) {
        Some("workflows.picker.fix_errors")
    } else if entry.automation.is_none() {
        Some("workflows.picker.unavailable")
    } else if ed
        .id
        .as_deref()
        .and_then(|id| state.card_seconds(id))
        .is_none()
    {
        Some("workflows.picker.pinned")
    } else {
        None
    };
    let (h, r) = (cx.entity().clone(), root.clone());
    project = project.child(div().debug_selector(|| "wf-picker-active".into()).child(
        widgets::toggle_switch(
            "wf-picker-active",
            text("workflows.picker.active"),
            on,
            blocked.is_some(),
            move |next: &bool, _, cx| {
                let next = *next;
                h.update(cx, |app, cx| switch(app, &r, next, cx));
            },
        ),
    ));
    if let Some(reason) = blocked {
        project = project.child(muted(text(reason)).debug_selector(|| "wf-picker-blocked".into()));
    }

    if on {
        let status = automation::current_status(entry);
        let (tone, label) = automation::status_badge(loc, &status.phase);
        project = project.child(
            h_flex()
                .debug_selector(|| "wf-picker-status".into())
                .child(theme::badge(tone, label, cx)),
        );
        if let AutomationPhase::Paused { reason } = &status.phase {
            let r = root.clone();
            project = project
                .child(theme::notice(
                    Tone::Warning,
                    automation::paused_notice(loc, reason),
                    cx,
                ))
                .child(
                    h_flex().child(
                        Button::new("wf-picker-resume")
                            .debug_selector(|| "wf-picker-resume".into())
                            .primary()
                            .xsmall()
                            .icon(theme::icon::PLAY)
                            .label(text("runs.automation.action.resume"))
                            .on_click(cx.listener(move |app, _, _, _| automation::resume(app, &r))),
                    ),
                );
        }
        if let Some(err) = &status.last_error {
            let error = automation::reason_text(loc, err);
            project = project.child(theme::notice(
                Tone::Danger,
                loc.format("runs.automation.last_error", &[("error", &error)]),
                cx,
            ));
        }
    }

    let r = root.clone();
    let mode = config.picker_mode;
    let mode_select = automation::mode_menu(
        "wf-picker-mode",
        mode,
        loc,
        move |app, mode, cx| {
            automation::update_config(app, &r, |c| c.picker_mode = mode, cx);
        },
        cx,
    );
    project = project.child(widgets::field(
        text("runs.automation.picker_mode"),
        None,
        mode_select,
        cx,
    ));
    if mode == TaskPickerMode::Agent {
        let r = root.clone();
        let agent = automation::agent_menu(
            "wf-picker-agent",
            config.picker_profile_id.clone().unwrap_or_default(),
            state.agents(),
            loc,
            move |app, id, cx| {
                automation::update_config(app, &r, |c| c.picker_profile_id = Some(id.clone()), cx);
            },
            cx,
        );
        project = project
            .child(widgets::field(
                text("runs.automation.picker_agent"),
                None,
                agent,
                cx,
            ))
            .child(widgets::field(
                text("runs.automation.picker_prompt"),
                None,
                Textarea::new(&si.picker_prompt).h(px(64.0)),
                cx,
            ));
    }
    let (r_done, r_pause) = (root.clone(), root);
    project = project
        .child(widgets::checkbox(
            "wf-picker-done",
            text("runs.automation.mark_task_done_on_success"),
            config.mark_task_done_on_success,
            cx.listener(move |app, next: &bool, _, cx| {
                let next = *next;
                automation::update_config(app, &r_done, |c| c.mark_task_done_on_success = next, cx);
            }),
        ))
        .child(widgets::checkbox(
            "wf-picker-pause-fail",
            text("runs.automation.pause_on_failure"),
            config.pause_on_failure,
            cx.listener(move |app, next: &bool, _, cx| {
                let next = *next;
                automation::update_config(app, &r_pause, |c| c.pause_on_failure = next, cx);
            }),
        ));
    panel(si, project, loc, cx)
}

fn panel(si: &StepInputs, project: Div, loc: Locale, cx: &mut Context<SaioApp>) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(inspector_tabs::field(
            "wf-picker-interval",
            loc.text("workflows.picker.interval"),
            Some(loc.text("workflows.picker.interval_hint").to_owned()),
            NumberInput::new(&si.picker_interval).small(),
            cx,
        ))
        .child(project)
        .into_any_element()
}
