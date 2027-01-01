//! The workflow editor: canvas and side inspector.

use super::*;
use crate::theme::px;

// ---- Editor ----------------------------------------------------------------

pub(super) fn render_editor(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);

    let loaded = app
        .workflows_ui
        .editing
        .as_ref()
        .is_some_and(|ed| ed.agents.is_none())
        .then(|| app.agents());
    let mut agents_error = None;
    if let Some(result) = loaded {
        let ed = app.workflows_ui.editing.as_mut();
        match (result, ed) {
            (Ok(agents), Some(ed)) => ed.agents = Some(Rc::new(agents)),
            (Err(e), _) => agents_error = Some(error_text(loc, &e)),
            _ => {}
        }
        if let Some(ed) = app.workflows_ui.editing.as_mut() {
            ed.agents_gen += 1;
        }
    }

    ensure_flow_inputs(app, window, cx);
    let selected_step_id = app
        .workflows_ui
        .editing
        .as_ref()
        .filter(|ed| ed.selected.len() == 1)
        .and_then(|ed| ed.selected.clone());
    task_picker_inspector::sync(app);
    if let Some(sid) = &selected_step_id {
        ensure_step_inputs(app, sid, window, cx);
    }
    sync_placeholders(app, window, cx);

    let (active_policy, policy_key) = app
        .current()
        .and_then(|entry| {
            entry
                .cached_tool_policy
                .as_ref()
                .map(|p| (p.clone(), (entry.root.clone(), entry.policy_gen)))
        })
        .map_or((None, None), |(p, k)| (Some(p), Some(k)));
    let (
        input,
        issues,
        agents,
        dirty,
        is_new,
        ids_valid,
        id_input_invalid,
        saved_info,
        split_state,
    ) = {
        let Some(ed) = app.workflows_ui.editing.as_mut() else {
            return div().into_any_element();
        };
        let split = ed
            .split_state
            .get_or_insert_with(|| cx.new(|_| ResizableState::default()))
            .clone();
        let pending_id_dirty = ed.step_inputs.as_ref().is_some_and(|si| {
            let typed = si.id.read(cx).value();
            typed.trim() != si.node_id
        });
        let id_invalid = ed.step_inputs.as_ref().is_some_and(|si| si.id_invalid);
        let agents = ed.agents.clone().unwrap_or_default();
        let layout_moved = ed.form.layout != ed.layout_saved;
        let is_new = ed.id.is_none();
        let saved_info = ed.saved.clone();
        let checked = ed.checked(&agents, active_policy.as_ref(), policy_key);
        (
            checked.input.clone(),
            checked.issues.clone(),
            agents,
            checked.input_dirty || layout_moved || pending_id_dirty,
            is_new,
            checked.ids_valid,
            id_invalid,
            saved_info,
            split,
        )
    };

    let has_errors = flow::has_errors(&issues);
    let can_save = !has_errors
        && ids_valid
        && !id_input_invalid
        && !input.name.is_empty()
        && (dirty || is_new);
    let reason = if has_errors {
        Some("workflows.blocked")
    } else if input.name.is_empty() {
        Some("workflows.canvas.name_needed")
    } else if !ids_valid || id_input_invalid {
        Some("workflows.id_invalid")
    } else {
        None
    };

    let title = if input.name.is_empty() {
        loc.text("workflows.new_title").to_owned()
    } else {
        input.name.clone()
    };

    let header = h_flex()
        .w_full()
        .px(px(20.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(s.border)
        .bg(s.surface)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("wf-editor-back")
                        .debug_selector(|| "wf-editor-back".into())
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(loc.text("common.back").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                if ed.dirty() {
                                    ed.confirm_leave = true;
                                } else {
                                    app.workflows_ui.editing = None;
                                }
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .truncate()
                        .child(title),
                )
                .when_some(saved_info, |row, (ver, updated)| {
                    let v = ver.to_string();
                    let u = date(&updated);
                    row.child(div().text_xs().text_color(s.muted).child(loc.format(
                        "workflows.version_info",
                        &[("version", &v), ("updated", &u)],
                    )))
                }),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .when_some(reason, |row, key| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(loc.text(key).to_owned()),
                    )
                })
                .when(dirty, |row| {
                    row.child(theme::badge(
                        Tone::Warning,
                        loc.text("workflows.unsaved").to_owned(),
                        cx,
                    ))
                })
                .child(
                    Button::new("wf-editor-revert")
                        .secondary()
                        .small()
                        .label(loc.text("workflows.revert").to_owned())
                        .disabled(!dirty)
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                revert_edits(ed);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new("wf-editor-save")
                        .primary()
                        .small()
                        .label(loc.text("common.save").to_owned())
                        .disabled(!can_save)
                        .on_click(cx.listener(|app, _, _, cx| {
                            let pending_rename = app
                                .workflows_ui
                                .editing
                                .as_ref()
                                .and_then(|ed| ed.step_inputs.as_ref())
                                .map(|si| (si.node_id.clone(), si.id.read(cx).value().to_string()));
                            let Some(store) = app.app_store.as_ref() else {
                                app.toasts.push(
                                    error_text(
                                        app.locale,
                                        &Error::Validation("app_db_unavailable"),
                                    ),
                                    Tone::Danger,
                                );
                                cx.notify();
                                return;
                            };
                            let mut saved = false;
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                // Commit any pending step ID edit before saving; block if invalid.
                                if let Some((cur_id, typed)) = pending_rename {
                                    let trimmed = typed.trim();
                                    if trimmed != cur_id
                                        && let Some(pos) =
                                            ed.form.nodes.iter().position(|n| n.node.id == cur_id)
                                    {
                                        if ed.form.rename_node(pos, trimmed) {
                                            let new_id = trimmed.to_owned();
                                            ed.renamed(&cur_id, &new_id);
                                            if let Some(si) = ed.step_inputs.as_mut() {
                                                si.node_id = new_id;
                                                si.id_invalid = false;
                                            }
                                        } else {
                                            if let Some(si) = ed.step_inputs.as_mut() {
                                                si.id_invalid = true;
                                            }
                                            cx.notify();
                                            return;
                                        }
                                    }
                                }
                                saved = save_edits(ed, store, app.locale, &mut app.toasts);
                            }
                            if saved {
                                app.global_config_changed();
                            }
                            cx.notify();
                        })),
                ),
        );

    if let Some(ed) = app.workflows_ui.editing.as_mut() {
        ed.record();
    }
    let canvas_el = canvas::render(app, &issues, &agents, window, cx);
    let inspector_el = render_inspector(app, &issues, &agents, cx);

    let room = theme::viewport_width(window, cx);
    let max_panel = (room * 0.55).min(room - MIN_CANVAS).max(MIN_PANEL);
    let default_panel = PANEL_WIDTH.min(max_panel);

    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .size_full()
                .child(header)
                .when_some(agents_error, |col, err| {
                    col.child(div().px(px(16.0)).pt(px(10.0)).child(theme::notice(
                        Tone::Danger,
                        err,
                        cx,
                    )))
                })
                .child(
                    div().flex_1().min_h_0().w_full().p(px(12.0)).child(
                        h_resizable("wf-editor-split")
                            .with_state(&split_state)
                            .child(
                                resizable_panel()
                                    .size_range(
                                        theme::pixels(MIN_CANVAS, cx)..theme::pixels(4000.0, cx),
                                    )
                                    .child(canvas_el),
                            )
                            .child(
                                resizable_panel()
                                    .size(theme::pixels(default_panel, cx))
                                    .size_range(
                                        theme::pixels(MIN_PANEL, cx)..theme::pixels(max_panel, cx),
                                    )
                                    .child(div().size_full().pl(px(10.0)).child(inspector_el)),
                            ),
                    ),
                ),
        )
        .into_any_element()
}

/// Whether any open project references `flow_id` in its task automation or triggers.
pub(crate) fn workflow_in_use(app: &SaioApp, flow_id: &str) -> bool {
    app.projects.iter().any(|entry| {
        let Mode::Project(ws) = &entry.mode else {
            return false;
        };
        let in_automation = ws
            .store
            .automation_config()
            .is_ok_and(|cfg| cfg.workflow_id.trim() == flow_id);
        let in_triggers = ws.store.triggers().is_ok_and(|list| {
            list.iter().any(|t| {
                t.flow_id.trim() == flow_id
                    || matches!(
                        &t.spec,
                        crate::model::TriggerSpec::FlowCompleted { source_flow_id, .. }
                            if source_flow_id.trim() == flow_id
                    )
            })
        });
        in_automation || in_triggers
    })
}

/// Asks before deleting a workflow or leaving the editor with unsaved changes.
pub(crate) fn render_confirm(app: &SaioApp, cx: &mut Context<SaioApp>) -> Option<AnyElement> {
    let locale = app.locale;
    if let Some((id, name, in_use)) = app.workflows_ui.confirm_delete.clone() {
        let extra = in_use.then(|| {
            div()
                .debug_selector(|| "wf-delete-in-use".into())
                .child(theme::notice(
                    Tone::Warning,
                    locale.text("workflows.delete_in_use").to_owned(),
                    cx,
                ))
                .into_any_element()
        });
        let ask = Confirm {
            id: "wf-delete",
            title: locale.text("workflows.delete_title").to_owned(),
            prompt: locale.text("workflows.delete_body").to_owned(),
            subject: Some(name),
            extra,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("common.delete").to_owned(),
            blocked: false,
        };
        return Some(confirm::dialog(
            ask,
            |app| app.workflows_ui.confirm_delete = None,
            move |app, _| {
                app.workflows_ui.confirm_delete = None;
                let res = match &app.app_store {
                    Some(store) => store.delete_flow(&id),
                    None => Err(Error::Validation("app_db_unavailable")),
                };
                match res {
                    Ok(()) => {
                        if app
                            .workflows_ui
                            .editing
                            .as_ref()
                            .and_then(|ed| ed.id.as_deref())
                            == Some(id.as_str())
                        {
                            app.workflows_ui.editing = None;
                        }
                        app.toasts
                            .push(app.locale.text("workflows.deleted"), Tone::Success);
                        app.global_config_changed();
                    }
                    Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                }
            },
            cx,
        ));
    }
    if let Some(id) = app.workflows_ui.confirm_picker.clone() {
        let ask = Confirm {
            id: "wf-picker-replace",
            title: locale.text("workflows.picker.replace_title").to_owned(),
            prompt: locale.text("workflows.picker.replace_body").to_owned(),
            subject: None,
            extra: None,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("workflows.picker.replace").to_owned(),
            blocked: false,
        };
        return Some(confirm::dialog(
            ask,
            |app| app.workflows_ui.confirm_picker = None,
            move |app, cx| {
                app.workflows_ui.confirm_picker = None;
                if let Some(root) = app.current().map(|e| e.root.clone()) {
                    crate::ui::runs::automation::activate(app, &root, &id, cx);
                }
            },
            cx,
        ));
    }
    let editing = app.workflows_ui.editing.as_ref()?;
    if !editing.confirm_leave {
        return None;
    }
    let ask = Confirm {
        id: "wf-leave",
        title: locale.text("workflows.leave_title").to_owned(),
        prompt: locale.text("workflows.leave_body").to_owned(),
        subject: None,
        extra: None,
        back: locale.text("workflows.keep_editing").to_owned(),
        accept: locale.text("workflows.leave").to_owned(),
        blocked: false,
    };
    Some(confirm::dialog(
        ask,
        |app| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.confirm_leave = false;
            }
        },
        |app, _| {
            app.workflows_ui.editing = None;
        },
        cx,
    ))
}
