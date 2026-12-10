//! The workflow editor: canvas and side inspector.

use super::*;

// ---- Editor ----------------------------------------------------------------

pub(super) fn render_editor(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();

    let (agents, agents_error) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return div().into_any_element();
        };
        match ws.store.agents() {
            Ok(a) => (a, None),
            Err(e) => (Vec::new(), Some(error_text(loc, &e))),
        }
    };

    ensure_flow_inputs(app, index, window, cx);
    let selected_step_id = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .and_then(|ed| ed.selected.clone());
    if let Some(sid) = &selected_step_id {
        ensure_step_inputs(app, index, sid, window, cx);
    }

    let (input, dirty, is_new, ids_valid, id_input_invalid, saved_info, confirm_leave, split_state) = {
        let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() else {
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
        (
            ed.form.to_input(),
            ed.dirty() || pending_id_dirty,
            ed.id.is_none(),
            ed.form.ids_valid(),
            id_invalid,
            ed.saved.clone(),
            ed.confirm_leave,
            split,
        )
    };

    let issues = flow::validate(&input, &agents);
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

    let r_back = root.to_path_buf();
    let r_rev = root.to_path_buf();
    let r_save = root.to_path_buf();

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
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(loc.text("common.back").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_back)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            {
                                if ed.dirty() {
                                    ed.confirm_leave = true;
                                } else {
                                    app.projects[i].screens.workflows.editing = None;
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
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_rev)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            {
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
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let Some(i) = app.entry_index(&r_save) else {
                                return;
                            };
                            let pending_rename = app.projects[i]
                                .screens
                                .workflows
                                .editing
                                .as_ref()
                                .and_then(|ed| ed.step_inputs.as_ref())
                                .map(|si| (si.node_id.clone(), si.id.read(cx).value().to_string()));
                            let ProjectEntry {
                                root: entry_root,
                                runner,
                                mode: Mode::Project(ws),
                                screens,
                                ..
                            } = &mut app.projects[i]
                            else {
                                return;
                            };
                            if let Some(ed) = screens.workflows.editing.as_mut() {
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
                                let mut ctx = Ctx {
                                    ws,
                                    locale: app.locale,
                                    toasts: &mut app.toasts,
                                    root: entry_root,
                                    runner: runner.as_ref(),
                                };
                                save_edits(ed, &mut ctx);
                            }
                            cx.notify();
                        })),
                ),
        );

    let canvas_el = canvas::render(app, index, &root, &issues, &agents, cx);
    let inspector_el = render_inspector(app, index, &root, &issues, &agents, cx);

    let room: f32 = window.viewport_size().width.into();
    let max_panel = (room * 0.55).min(room - MIN_CANVAS).max(MIN_PANEL);
    let default_panel = PANEL_WIDTH.min(max_panel);

    let leave_overlay = confirm_leave.then(|| {
        let overlay_bg = cx.theme().overlay;
        let r_keep = root.to_path_buf();
        let r_keep_bg = root.to_path_buf();
        let r_leave = root.to_path_buf();
        div()
            .id("wf-leave-backdrop")
            .absolute()
            .inset_0()
            .bg(overlay_bg)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_keep_bg)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        ed.confirm_leave = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                theme::card(cx)
                    .w(px(400.0))
                    .gap(px(14.0))
                    .shadow_xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(loc.text("workflows.leave_title").to_owned()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.secondary)
                            .child(loc.text("workflows.leave_body").to_owned()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .pt(px(8.0))
                            .border_t_1()
                            .border_color(s.border)
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new("wf-leave-keep")
                                    .secondary()
                                    .small()
                                    .label(loc.text("workflows.keep_editing").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_keep)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
                                        {
                                            ed.confirm_leave = false;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("wf-leave-discard")
                                    .danger()
                                    .small()
                                    .label(loc.text("workflows.leave").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_leave) {
                                            app.projects[i].screens.workflows.editing = None;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    });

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
                                    .size_range(px(MIN_CANVAS)..px(4000.0))
                                    .child(canvas_el),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(default_panel))
                                    .size_range(px(MIN_PANEL)..px(max_panel))
                                    .child(div().size_full().pl(px(10.0)).child(inspector_el)),
                            ),
                    ),
                ),
        )
        .when_some(leave_overlay, |wrap, ov| wrap.child(ov))
        .into_any_element()
}
