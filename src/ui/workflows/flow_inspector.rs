//! The side inspector and its workflow settings.

use super::*;
use crate::theme::px;

// ---- Side Inspector --------------------------------------------------------

pub(super) fn render_inspector(
    app: &SaioApp,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let Some(ed) = app.workflows_ui.editing.as_ref() else {
        return div().into_any_element();
    };
    let selected_pos = ed
        .selected
        .as_ref()
        .and_then(|id| ed.form.nodes.iter().position(|n| n.node.id == *id));

    let content: AnyElement = match selected_pos {
        Some(pos) => render_step_inspector(app, ed, pos, issues, agents, cx),
        None => render_flow_inspector(app, ed, issues, cx),
    };

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(4.0))
        .gap(px(12.0))
        .child(content)
        .into_any_element()
}

fn render_flow_inspector(
    app: &SaioApp,
    ed: &Editing,
    issues: &[FlowIssue],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);

    // 1. Validation block.
    let validation_el: AnyElement = if issues.is_empty() {
        theme::badge(
            Tone::Success,
            loc.text("workflows.no_issues").to_owned(),
            cx,
        )
        .into_any_element()
    } else if flow::has_errors(issues) {
        theme::section(
            loc.text("workflows.validation").to_owned(),
            None,
            render_issue_list(issues, loc, cx),
            cx,
        )
        .into_any_element()
    } else {
        let count = issues.len().to_string();
        let title = loc.format("workflows.validation_warnings", &[("count", &count)]);
        let open = ed.warnings_open;
        theme::card(cx)
            .w_full()
            .gap(px(8.0))
            .child(
                h_flex()
                    .id("wf-warnings-toggle")
                    .cursor_pointer()
                    .items_center()
                    .gap(px(6.0))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                            ed.warnings_open = !ed.warnings_open;
                            cx.notify();
                        }
                    }))
                    .child(
                        Icon::new(if open {
                            theme::icon::CHEVRON_DOWN
                        } else {
                            theme::icon::CHEVRON_RIGHT
                        })
                        .xsmall()
                        .text_color(s.muted),
                    )
                    .child(theme::subheading(title, cx)),
            )
            .when(open, |card| card.child(render_issue_list(issues, loc, cx)))
            .into_any_element()
    };

    // 2. General (name & description) + Settings.
    let general_and_settings = ed.flow_inputs.as_ref().map(|fi| {
        let mode = ed.form.settings.mode;
        let def_fail = ed.form.settings.default_on_failure;
        // The selected project's limit (or default), which a run applies on top of the flow's.
        let cap = app
            .current()
            .and_then(|e| match &e.mode {
                Mode::Project(ws) => ws.store.budget().ok(),
                _ => None,
            })
            .unwrap_or_default()
            .max_concurrency
            .to_string();

        let h1 = cx.entity().clone();
        let mode_select = Button::new("wf-mode-select")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.mode.{}", mode.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                // `recommended` and `automatic` run the same way, so they are one choice.
                for m in [FlowMode::Manual, FlowMode::Recommended] {
                    let h = h1.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.mode.{}", m.key())).to_owned(),
                        )
                        .checked((mode == FlowMode::Manual) == (m == FlowMode::Manual))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                    && (ed.form.settings.mode == FlowMode::Manual)
                                        != (m == FlowMode::Manual)
                                {
                                    ed.form.settings.mode = m;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        let h2 = cx.entity().clone();
        let fail_select = Button::new("wf-def-fail-select")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.failure.{}", def_fail.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for fa in FailureAction::ALL {
                    let h = h2.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.failure.{}", fa.key()))
                                .to_owned(),
                        )
                        .checked(def_fail == fa)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                    ed.form.settings.default_on_failure = fa;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(theme::section(
                "",
                None,
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(widgets::field(
                        loc.text("workflows.name").to_owned(),
                        None,
                        Input::new(&fi.name).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.description").to_owned(),
                        None,
                        Textarea::new(&fi.description).h(px(64.0)),
                        cx,
                    )),
                cx,
            ))
            .child(theme::section(
                loc.text("workflows.settings").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(widgets::field(
                        loc.text("workflows.max_concurrency").to_owned(),
                        Some(loc.format("workflows.cap_hint", &[("cap", &cap)]).into()),
                        NumberInput::new(&fi.max_concurrency).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.max_loops").to_owned(),
                        Some(loc.text("workflows.max_loops_hint").to_owned().into()),
                        NumberInput::new(&fi.max_loops).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.budget").to_owned(),
                        Some(loc.text("workflows.budget_hint").to_owned().into()),
                        NumberInput::new(&fi.budget_usd).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.mode").to_owned(),
                        None,
                        mode_select,
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.default_failure").to_owned(),
                        Some(loc.text("workflows.default_failure_hint").to_owned().into()),
                        fail_select,
                        cx,
                    )),
                cx,
            ))
    });

    // 3. Rework loops (flow-level rework edges + Condition branch rework loops).
    let ids = ed.form.ids();
    let cond_loops = handoff::condition_rework_loops(&ed.form);
    let mut rework_body = v_flex().w_full().gap(px(8.0));
    if ed.form.edges.is_empty() && cond_loops.is_empty() {
        rework_body = rework_body.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.rework_empty").to_owned()),
        );
    } else {
        for (ci, rw) in cond_loops.iter().enumerate() {
            let cond_id = rw.from.clone();
            let summary = loc.format(
                "workflows.cond.rework_summary",
                &[
                    ("from", &rw.from),
                    ("branch", &rw.label),
                    ("to", &rw.to),
                    ("max", &rw.max_loops.to_string()),
                ],
            );
            rework_body = rework_body.child(
                h_flex()
                    .id(("wf-cond-rw-go", ci))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .hover(|st| st.border_color(s.border_strong))
                    .cursor_pointer()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                            ed.selected = Some(cond_id.clone());
                            ed.focus = Some(cond_id.clone());
                            ed.canvas.edge = None;
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(s.text)
                            .truncate()
                            .child(summary),
                    )
                    .child(theme::tone_chip(
                        Tone::Warning,
                        loc.text("workflows.kind.condition").to_owned(),
                        cx,
                    )),
            );
        }
        for (ei, edge) in ed.form.edges.iter().enumerate() {
            let h_from = cx.entity().clone();
            let ids_from = ids.clone();
            let cur_from = edge.from.clone();

            let h_to = cx.entity().clone();
            let ids_to = ids.clone();
            let cur_to = edge.to.clone();

            rework_body = rework_body.child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                Button::new(("wf-rw-from", ei))
                                    .secondary()
                                    .xsmall()
                                    .label(format!(
                                        "{}: {}",
                                        loc.text("workflows.rework_from"),
                                        cur_from
                                    ))
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for opt in &ids_from {
                                            let h = h_from.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_from)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(ed) =
                                                                app.workflows_ui.editing.as_mut()
                                                                && let Some(e) =
                                                                    ed.form.edges.get_mut(ei)
                                                            {
                                                                e.from = val.clone();
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            )
                            .child(
                                Button::new(("wf-rw-to", ei))
                                    .secondary()
                                    .xsmall()
                                    .label(format!(
                                        "{}: {}",
                                        loc.text("workflows.rework_to"),
                                        cur_to
                                    ))
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for opt in &ids_to {
                                            let h = h_to.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_to)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(ed) =
                                                                app.workflows_ui.editing.as_mut()
                                                                && let Some(e) =
                                                                    ed.form.edges.get_mut(ei)
                                                            {
                                                                e.to = val.clone();
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(loc.text("workflows.rework_loops").to_owned()),
                                    )
                                    .child(
                                        Button::new(("wf-rw-dec", ei))
                                            .secondary()
                                            .xsmall()
                                            .icon(theme::icon::MINUS)
                                            .disabled(edge.max_loops <= 1)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                                    && let Some(e) = ed.form.edges.get_mut(ei)
                                                {
                                                    e.max_loops =
                                                        e.max_loops.saturating_sub(1).max(1);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(theme::mono_chip(edge.max_loops.to_string(), cx))
                                    .child(
                                        Button::new(("wf-rw-inc", ei))
                                            .secondary()
                                            .xsmall()
                                            .icon(theme::icon::PLUS)
                                            .disabled(edge.max_loops >= 10)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                                    && let Some(e) = ed.form.edges.get_mut(ei)
                                                {
                                                    e.max_loops = (e.max_loops + 1).min(10);
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            )
                            .child(
                                Button::new(("wf-rw-rm", ei))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .tooltip(loc.text("common.remove").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && ei < ed.form.edges.len()
                                        {
                                            ed.form.edges.remove(ei);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            );
        }
    }

    rework_body = rework_body.child(
        Button::new("wf-rw-add")
            .secondary()
            .xsmall()
            .icon(theme::icon::PLUS)
            .label(loc.text("workflows.rework_add").to_owned())
            .disabled(ed.form.nodes.len() < 2)
            .on_click(cx.listener(|app, _, _, cx| {
                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                    ed.form.add_edge();
                    cx.notify();
                }
            })),
    );

    let versions_section = render_versions_section(app, ed, loc, cx);

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(validation_el)
        .when_some(general_and_settings, |col, el| col.child(el))
        .when_some(versions_section, |col, el| col.child(el))
        .child(theme::section(
            loc.text("workflows.rework").to_owned(),
            None,
            rework_body,
            cx,
        ))
        .into_any_element()
}

fn render_versions_section(
    app: &SaioApp,
    ed: &Editing,
    loc: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<Div> {
    let flow_id = ed.id.clone()?;
    let app_store = app.app_store.as_ref()?;
    let statuses = app_store.flow_version_statuses(&flow_id).ok()?;
    let binding = app.current().and_then(|e| match &e.mode {
        Mode::Project(ws) => ws.store.workflow_binding(&flow_id).ok().flatten(),
        _ => None,
    });
    let active_version = binding.as_ref().and_then(|b| b.active_version);
    let flow_limit = binding.as_ref().and_then(|b| b.max_concurrency);
    let has_project = app
        .current()
        .is_some_and(|e| matches!(e.mode, Mode::Project(_)));
    let s = theme::surfaces(cx);

    let mut body = v_flex().w_full().gap(px(6.0));
    if has_project {
        let active_text = match active_version {
            Some(v) => loc.format("workflows.versions.active", &[("version", &v.to_string())]),
            None => loc.text("workflows.versions.follows_latest").to_owned(),
        };
        let fid_lim = flow_id.clone();
        let h_lim = cx.entity().clone();
        let limit_label = match flow_limit {
            Some(n) => loc.format(
                "workflows.versions.limit_value",
                &[("count", &n.to_string())],
            ),
            None => loc.text("workflows.versions.limit_inherit").to_owned(),
        };
        body = body.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().text_xs().text_color(s.secondary).child(active_text))
                .child(
                    Button::new("wf-binding-limit")
                        .secondary()
                        .xsmall()
                        .label(limit_label)
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            let h0 = h_lim.clone();
                            let f0 = fid_lim.clone();
                            menu = menu.item(
                                PopupMenuItem::new(
                                    loc.text("workflows.versions.limit_inherit").to_owned(),
                                )
                                .checked(flow_limit.is_none())
                                .on_click(move |_, _, cx| {
                                    h0.update(cx, |app, cx| {
                                        save_project_binding_limit(app, &f0, None);
                                        cx.notify();
                                    });
                                }),
                            );
                            for n in [1u32, 2, 3, 4, 6, 8] {
                                let h = h_lim.clone();
                                let f = fid_lim.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(n.to_string())
                                        .checked(flow_limit == Some(n))
                                        .on_click(move |_, _, cx| {
                                            h.update(cx, |app, cx| {
                                                save_project_binding_limit(app, &f, Some(n));
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                ),
        );
    }

    for st in statuses.iter().rev() {
        let ver = st.version.version;
        let is_active = active_version == Some(ver);
        let fid_act = flow_id.clone();
        let row_label = loc.format(
            "workflows.version_info",
            &[
                ("version", &ver.to_string()),
                ("updated", &date(&st.version.created_at)),
            ],
        );
        body = body.child(
            h_flex()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(s.elevated)
                .border_1()
                .border_color(if is_active { s.accent } else { s.border })
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.text)
                        .truncate()
                        .child(row_label),
                )
                .when(!st.has_content, |row| {
                    row.child(theme::tone_chip(
                        Tone::Warning,
                        loc.text("workflows.versions.unavailable").to_owned(),
                        cx,
                    ))
                })
                .when(is_active, |row| {
                    row.child(theme::tone_chip(
                        Tone::Success,
                        loc.text("workflows.versions.active_badge").to_owned(),
                        cx,
                    ))
                })
                .when(has_project && st.has_content && !is_active, |row| {
                    row.child(
                        Button::new(("wf-ver-activate", ver as usize))
                            .secondary()
                            .xsmall()
                            .label(loc.text("workflows.versions.activate").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                activate_project_version(app, &fid_act, ver);
                                cx.notify();
                            })),
                    )
                }),
        );
    }

    Some(theme::section(
        loc.text("workflows.versions.title").to_owned(),
        None,
        body,
        cx,
    ))
}

fn activate_project_version(app: &mut SaioApp, flow_id: &str, version: u32) {
    let Some(app_store) = app.app_store.as_ref() else {
        app.toasts.push(
            error_text(app.locale, &Error::Validation("app_db_unavailable")),
            Tone::Danger,
        );
        return;
    };
    let Some(entry) = app.current() else {
        return;
    };
    let Mode::Project(ws) = &entry.mode else {
        return;
    };
    match ws
        .store
        .activate_workflow_version(app_store, flow_id, version)
    {
        Ok(_) => app.toasts.push(
            app.locale.format(
                "workflows.versions.activated",
                &[("version", &version.to_string())],
            ),
            Tone::Success,
        ),
        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
    }
}

fn save_project_binding_limit(app: &mut SaioApp, flow_id: &str, limit: Option<u32>) {
    let Some(entry) = app.current() else {
        return;
    };
    let Mode::Project(ws) = &entry.mode else {
        return;
    };
    let mut binding = ws
        .store
        .workflow_binding(flow_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| crate::model::ProjectWorkflowBinding {
            flow_id: flow_id.to_owned(),
            active_version: None,
            max_concurrency: limit,
            ..Default::default()
        });
    binding.max_concurrency = limit;
    if let Err(err) = ws.store.save_workflow_binding(&binding) {
        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
    } else {
        app.toasts
            .push(app.locale.text("common.saved"), Tone::Success);
    }
}

fn render_issue_list(issues: &[FlowIssue], loc: Locale, cx: &mut Context<SaioApp>) -> Div {
    let mut col = v_flex().w_full().gap(px(6.0));
    for (idx, issue) in issues.iter().enumerate() {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        let text = issue_text(loc, issue);
        let shown = match &issue.node_id {
            Some(id) => format!("{id}: {text}"),
            None => text,
        };
        if let Some(node_id) = &issue.node_id {
            let nid = node_id.clone();
            col = col.child(
                div()
                    .id(("wf-issue-go", idx))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                            ed.selected = Some(nid.clone());
                            ed.focus = Some(nid.clone());
                            ed.canvas.edge = None;
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    }))
                    .child(theme::notice(tone, shown, cx)),
            );
        } else {
            col = col.child(theme::notice(tone, shown, cx));
        }
    }
    col
}
