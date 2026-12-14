//! The side inspector and its workflow settings.

use super::*;
use crate::theme::px;

// ---- Side Inspector --------------------------------------------------------

pub(super) fn render_inspector(
    app: &SaioApp,
    index: usize,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
        return div().into_any_element();
    };
    let selected_pos = ed
        .selected
        .as_ref()
        .and_then(|id| ed.form.nodes.iter().position(|n| n.node.id == *id));

    let content: AnyElement = match selected_pos {
        Some(pos) => render_step_inspector(app, ed, pos, root, issues, agents, cx),
        None => render_flow_inspector(app, ed, root, issues, agents, cx),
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
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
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
            render_issue_list(issues, root, loc, cx),
            cx,
        )
        .into_any_element()
    } else {
        let count = issues.len().to_string();
        let title = loc.format("workflows.validation_warnings", &[("count", &count)]);
        let r_warn = root.to_path_buf();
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
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_warn)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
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
            .when(open, |card| {
                card.child(render_issue_list(issues, root, loc, cx))
            })
            .into_any_element()
    };

    // 1b. Guided conversations eligibility & stage preview.
    let live_input = ed.form.to_input();
    let guided_el: AnyElement =
        match guide::check_guided_input(&live_input.nodes, &live_input.rework_edges, agents) {
            Ok(stages) => {
                let mut body = v_flex().w_full().gap(px(6.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(theme::badge(
                            Tone::Info,
                            loc.text("workflows.guided.ready").to_owned(),
                            cx,
                        )),
                );
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(loc.text("workflows.guided.stages_hint").to_owned()),
                );
                for (si, stage) in stages.iter().enumerate() {
                    let has_brief = ed
                        .form
                        .nodes
                        .iter()
                        .find(|n| n.node.id == stage.node_id)
                        .is_some_and(|n| !n.brief.trim().is_empty());
                    let meta_key = if stage.gate {
                        "workflows.guided.stage_gate"
                    } else if has_brief {
                        "workflows.guided.stage_custom"
                    } else {
                        "workflows.guided.stage_profile"
                    };
                    let nid = stage.node_id.clone();
                    let r_go = root.to_path_buf();
                    body = body.child(
                        h_flex()
                            .id(("wf-guided-stage", si))
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|st| st.bg(s.hover))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_go)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    ed.selected = Some(nid.clone());
                                    ed.focus = Some(nid.clone());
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
                                    .child(format!("{}. {}", si + 1, stage.title)),
                            )
                            .child(theme::chip(loc.text(meta_key).to_owned(), cx)),
                    );
                }
                theme::section(
                    loc.text("workflows.guided.title").to_owned(),
                    None,
                    body,
                    cx,
                )
                .into_any_element()
            }
            Err(reason) => theme::section(
                loc.text("workflows.guided.title").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .child(theme::badge(
                        Tone::Neutral,
                        loc.text("workflows.guided.orchestrated_only").to_owned(),
                        cx,
                    ))
                    .child(
                        div().text_xs().text_color(s.muted).child(
                            loc.text(&format!("workflows.guided.reason.{}", reason.key()))
                                .to_owned(),
                        ),
                    ),
                cx,
            )
            .into_any_element(),
        };

    // 2. Keyboard-accessible steps list.
    let steps_list = (!ed.form.nodes.is_empty()).then(|| {
        let mut col = v_flex().w_full().gap(px(4.0));
        for (idx, nf) in ed.form.nodes.iter().enumerate() {
            let id = nf.node.id.clone();
            let kind = loc
                .text(&format!("workflows.kind.{}", nf.node.kind.key()))
                .to_owned();
            let r_go = root.to_path_buf();
            col = col.child(
                Button::new(("wf-step-jump", idx))
                    .ghost()
                    .xsmall()
                    .label(format!("{id} \u{b7} {kind}"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_go)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
                            ed.selected = Some(id.clone());
                            ed.focus = Some(id.clone());
                            ed.canvas.edge = None;
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    })),
            );
        }
        theme::section(loc.text("workflows.steps").to_owned(), None, col, cx)
    });

    // 3. General (name & description) + Settings.
    let general_and_settings = ed.flow_inputs.as_ref().map(|fi| {
        let mode = ed.form.settings.mode;
        let def_fail = ed.form.settings.default_on_failure;
        // The project's own limit, which a run applies on top of the flow's.
        let cap = app
            .entry_index(root)
            .and_then(|i| match &app.projects[i].mode {
                Mode::Project(ws) => ws.store.budget().ok(),
                _ => None,
            })
            .unwrap_or_default()
            .max_concurrency
            .to_string();

        let h1 = cx.entity().clone();
        let r1 = root.to_path_buf();
        let mode_select = Button::new("wf-mode-select")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.mode.{}", mode.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for m in FlowMode::ALL {
                    let h = h1.clone();
                    let r = r1.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.mode.{}", m.key())).to_owned(),
                        )
                        .checked(mode == m)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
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
        let r2 = root.to_path_buf();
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
                    let r = r2.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.failure.{}", fa.key()))
                                .to_owned(),
                        )
                        .checked(def_fail == fa)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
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
                        None,
                        NumberInput::new(&fi.max_loops).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.budget").to_owned(),
                        None,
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
                        None,
                        fail_select,
                        cx,
                    )),
                cx,
            ))
    });

    // 4. Rework edges.
    let ids = ed.form.ids();
    let mut rework_body = v_flex().w_full().gap(px(8.0));
    if ed.form.edges.is_empty() {
        rework_body = rework_body.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.rework_empty").to_owned()),
        );
    } else {
        for (ei, edge) in ed.form.edges.iter().enumerate() {
            let h_from = cx.entity().clone();
            let r_from = root.to_path_buf();
            let ids_from = ids.clone();
            let cur_from = edge.from.clone();

            let h_to = cx.entity().clone();
            let r_to = root.to_path_buf();
            let ids_to = ids.clone();
            let cur_to = edge.to.clone();

            let r_dec = root.to_path_buf();
            let r_inc = root.to_path_buf();
            let r_rm = root.to_path_buf();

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
                                            let r = r_from.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_from)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(i) = app.entry_index(&r)
                                                                && let Some(ed) = app.projects[i]
                                                                    .screens
                                                                    .workflows
                                                                    .editing
                                                                    .as_mut()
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
                                            let r = r_to.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_to)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(i) = app.entry_index(&r)
                                                                && let Some(ed) = app.projects[i]
                                                                    .screens
                                                                    .workflows
                                                                    .editing
                                                                    .as_mut()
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
                                                if let Some(i) = app.entry_index(&r_dec)
                                                    && let Some(ed) = app.projects[i]
                                                        .screens
                                                        .workflows
                                                        .editing
                                                        .as_mut()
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
                                                if let Some(i) = app.entry_index(&r_inc)
                                                    && let Some(ed) = app.projects[i]
                                                        .screens
                                                        .workflows
                                                        .editing
                                                        .as_mut()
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
                                        if let Some(i) = app.entry_index(&r_rm)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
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

    let r_add_edge = root.to_path_buf();
    rework_body = rework_body.child(
        Button::new("wf-rw-add")
            .secondary()
            .xsmall()
            .icon(theme::icon::PLUS)
            .label(loc.text("workflows.rework_add").to_owned())
            .disabled(ed.form.nodes.len() < 2)
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_add_edge)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.add_edge();
                    cx.notify();
                }
            })),
    );

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(validation_el)
        .child(guided_el)
        .when_some(steps_list, |col, el| col.child(el))
        .when_some(general_and_settings, |col, el| col.child(el))
        .child(theme::section(
            loc.text("workflows.rework").to_owned(),
            None,
            rework_body,
            cx,
        ))
        .into_any_element()
}

fn render_issue_list(
    issues: &[FlowIssue],
    root: &Path,
    loc: Locale,
    cx: &mut Context<SaioApp>,
) -> Div {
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
            let r = root.to_path_buf();
            col = col.child(
                div()
                    .id(("wf-issue-go", idx))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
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
