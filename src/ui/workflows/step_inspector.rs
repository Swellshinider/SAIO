//! The side inspector of one step.

use super::*;
use crate::theme::px;

pub(super) fn render_step_inspector(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let nf = &ed.form.nodes[pos];
    let node = &nf.node;
    let node_id = node.id.clone();
    let Some(si) = ed.step_inputs.as_ref() else {
        return div().into_any_element();
    };

    let flow_level: Vec<&FlowIssue> = issues.iter().filter(|i| i.node_id.is_none()).collect();
    let step_issues: Vec<&FlowIssue> = issues
        .iter()
        .filter(|i| i.node_id.as_deref() == Some(&node_id))
        .collect();

    let r_back = root.to_path_buf();
    let r_up = root.to_path_buf();
    let r_down = root.to_path_buf();
    let r_rm = root.to_path_buf();
    let id_rm = node_id.clone();
    let total_nodes = ed.form.nodes.len();

    // Kind dropdown.
    let h_kind = cx.entity().clone();
    let r_kind = root.to_path_buf();
    let cur_kind = node.kind;
    let kind_select = Button::new("wf-step-kind")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.kind.{}", cur_kind.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for k in NodeKind::ALL {
                let h = h_kind.clone();
                let r = r_kind.clone();
                menu = menu.item(
                    PopupMenuItem::new(loc.text(&format!("workflows.kind.{}", k.key())).to_owned())
                        .checked(cur_kind == k)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                    && let Some(cur) = ed.selected.clone()
                                    && let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                {
                                    n.node.kind = k;
                                    if k != NodeKind::Agent {
                                        n.node.profile_id = None;
                                    }
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Agent profile dropdown (when Agent).
    let profile_field = (node.kind == NodeKind::Agent).then(|| {
        let cur_prof = node.profile_id.clone().unwrap_or_default();
        let prof_label = if cur_prof.is_empty() {
            loc.text("workflows.profile_choose").to_owned()
        } else {
            agents
                .iter()
                .find(|a| a.id == cur_prof)
                .map(|a| {
                    if a.enabled {
                        a.name.clone()
                    } else {
                        loc.format("workflows.profile_disabled", &[("name", &a.name)])
                    }
                })
                .unwrap_or_else(|| cur_prof.clone())
        };
        let h_prof = cx.entity().clone();
        let r_prof = root.to_path_buf();
        let agents_menu = agents.to_vec();
        widgets::field(
            loc.text("workflows.profile").to_owned(),
            None,
            Button::new("wf-step-profile")
                .secondary()
                .small()
                .label(prof_label)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for a in &agents_menu {
                        let h = h_prof.clone();
                        let r = r_prof.clone();
                        let aid = a.id.clone();
                        let label = if a.enabled {
                            a.name.clone()
                        } else {
                            loc.format("workflows.profile_disabled", &[("name", &a.name)])
                        };
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(cur_prof == a.id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
                                            && let Some(cur) = ed.selected.clone()
                                            && let Some(n) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                        {
                                            n.node.profile_id = Some(aid.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
            cx,
        )
    });

    // Spawn policy dropdown.
    let h_spawn = cx.entity().clone();
    let r_spawn = root.to_path_buf();
    let cur_spawn = node.spawn.policy;
    let spawn_select = Button::new("wf-step-spawn")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.spawn.{}", cur_spawn.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for sp in SpawnPolicy::ALL {
                let h = h_spawn.clone();
                let r = r_spawn.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.spawn.{}", sp.key()))
                            .to_owned(),
                    )
                    .checked(cur_spawn == sp)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                                && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                            {
                                n.node.spawn.policy = sp;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    // On failure dropdown.
    let h_fail = cx.entity().clone();
    let r_fail = root.to_path_buf();
    let cur_fail = node.on_failure.action;
    let fail_select = Button::new("wf-step-fail")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.failure.{}", cur_fail.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for fa in FailureAction::ALL {
                let h = h_fail.clone();
                let r = r_fail.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.failure.{}", fa.key()))
                            .to_owned(),
                    )
                    .checked(cur_fail == fa)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                                && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                            {
                                n.node.on_failure.action = fa;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    // Dependencies checkboxes.
    let others: Vec<String> = ed
        .form
        .ids()
        .into_iter()
        .filter(|id| id != &node_id)
        .collect();
    let deps_block = v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(loc.text("workflows.depends_on").to_owned()),
        )
        .when(others.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(loc.text("workflows.depends_none").to_owned()),
            )
        })
        .child(h_flex().w_full().flex_wrap().gap(px(10.0)).children(
            others.into_iter().enumerate().map(|(di, dep_id)| {
                let on = node.depends_on.contains(&dep_id);
                let r_dep = root.to_path_buf();
                let dep_clone = dep_id.clone();
                widgets::checkbox(
                    ("wf-dep", di),
                    dep_id,
                    on,
                    cx.listener(move |app, next: &bool, _, cx| {
                        if let Some(i) = app.entry_index(&r_dep)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            && let Some(cur) = ed.selected.clone()
                            && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                        {
                            if *next {
                                if !n.node.depends_on.contains(&dep_clone) {
                                    n.node.depends_on.push(dep_clone.clone());
                                }
                            } else {
                                n.node.depends_on.retain(|d| d != &dep_clone);
                            }
                            cx.notify();
                        }
                    }),
                )
            }),
        ));

    // How a source control step merges its pull request.
    let h_method = cx.entity().clone();
    let r_method = root.to_path_buf();
    let cur_method = node.config.merge_method;
    let method_select = Button::new("wf-step-merge-method")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.merge_method.{}", cur_method.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for method in MergeMethod::ALL {
                let h = h_method.clone();
                let r = r_method.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.merge_method.{}", method.key()))
                            .to_owned(),
                    )
                    .checked(cur_method == method)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                                && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                            {
                                n.node.config.merge_method = method;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    let r_appr = root.to_path_buf();
    let r_ask = root.to_path_buf();
    let r_force = root.to_path_buf();
    let r_merge = root.to_path_buf();

    let card = theme::card(cx)
        .w_full()
        .gap(px(12.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(theme::chip(
                    loc.text(&format!("workflows.kind.{}", node.kind.key()))
                        .to_owned(),
                    cx,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new("wf-step-up")
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::ARROW_UP)
                                .tooltip(loc.text("workflows.move_up").to_owned())
                                .disabled(pos == 0)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_up)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        ed.form.move_node(pos, -1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("wf-step-down")
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::ARROW_DOWN)
                                .tooltip(loc.text("workflows.move_down").to_owned())
                                .disabled(pos + 1 >= total_nodes)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_down)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        ed.form.move_node(pos, 1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("wf-step-remove")
                                .danger()
                                .xsmall()
                                .icon(theme::icon::TRASH)
                                .tooltip(loc.text("workflows.remove_step").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_rm)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        canvas::remove_step_from_ed(ed, &id_rm);
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .child(widgets::field(
            loc.text("workflows.step_id").to_owned(),
            None,
            Input::new(&si.id).small(),
            cx,
        ))
        .when(si.id_invalid, |col| {
            col.child(theme::notice(
                Tone::Danger,
                loc.text("workflows.id_invalid").to_owned(),
                cx,
            ))
        })
        .child(widgets::field(
            loc.text("workflows.kind").to_owned(),
            None,
            kind_select,
            cx,
        ))
        .when_some(profile_field, |col, pf| col.child(pf))
        .child(widgets::field(
            loc.text("workflows.spawn_policy").to_owned(),
            None,
            spawn_select,
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.min_instances").to_owned(),
                    None,
                    NumberInput::new(&si.min_instances).small(),
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.max_instances").to_owned(),
                    None,
                    NumberInput::new(&si.max_instances).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.concurrency_cap").to_owned(),
                    None,
                    NumberInput::new(&si.concurrency_cap).small(),
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.timeout").to_owned(),
                    None,
                    NumberInput::new(&si.timeout).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.on_failure").to_owned(),
                    None,
                    fail_select,
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.max_retries").to_owned(),
                    None,
                    NumberInput::new(&si.max_retries).small(),
                    cx,
                )),
        )
        .when(expires(node), |col| {
            col.child(widgets::field(
                loc.text("workflows.expiry").to_owned(),
                None,
                NumberInput::new(&si.expiry).small(),
                cx,
            ))
        })
        .when(node.kind == NodeKind::SourceControl, |col| {
            col.child(widgets::checkbox(
                "wf-step-ask-publish",
                loc.text("workflows.ask_publish").to_owned(),
                !node.config.skip_approval,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r_ask)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.skip_approval = !*next;
                        cx.notify();
                    }
                }),
            ))
            .child(widgets::checkbox(
                "wf-step-force-push",
                loc.text("workflows.force_push").to_owned(),
                node.config.force_push,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r_force)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.force_push = *next;
                        cx.notify();
                    }
                }),
            ))
            .child(widgets::checkbox(
                "wf-step-merge",
                loc.text("workflows.merge_pr").to_owned(),
                node.config.merge_pr,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r_merge)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.merge_pr = *next;
                        cx.notify();
                    }
                }),
            ))
            .when(node.config.merge_pr, |col| {
                col.child(widgets::field(
                    loc.text("workflows.merge_method").to_owned(),
                    None,
                    method_select,
                    cx,
                ))
            })
        })
        .child(deps_block)
        .child(widgets::checkbox(
            "wf-step-approval",
            loc.text("workflows.approval").to_owned(),
            node.approval_required,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(i) = app.entry_index(&r_appr)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed.selected.clone()
                    && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    n.node.approval_required = *next;
                    cx.notify();
                }
            }),
        ))
        .when(
            matches!(node.kind, NodeKind::Agent | NodeKind::HumanApproval),
            |col| {
                let hint_key = if node.kind == NodeKind::HumanApproval {
                    "workflows.brief_gate_hint"
                } else {
                    "workflows.brief_agent_hint"
                };
                col.child(widgets::field(
                    loc.text("workflows.brief").to_owned(),
                    Some(loc.text(hint_key).to_owned().into()),
                    Textarea::new(&si.brief).h(px(96.0)),
                    cx,
                ))
            },
        )
        .when(node.kind == NodeKind::TestPipeline, |col| {
            col.child(widgets::field(
                loc.text("workflows.commands").to_owned(),
                None,
                Textarea::new(&si.commands).h(px(80.0)),
                cx,
            ))
        })
        .when(node.kind == NodeKind::OrchestratorDecision, |col| {
            col.child(widgets::field(
                loc.text("workflows.options").to_owned(),
                None,
                Textarea::new(&si.options).h(px(80.0)),
                cx,
            ))
        });

    let mut panel = v_flex().w_full().gap(px(10.0)).child(
        Button::new("wf-back-to-flow")
            .ghost()
            .xsmall()
            .icon(theme::icon::ARROW_LEFT)
            .label(loc.text("workflows.canvas.flow_panel").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_back)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.selected = None;
                    ed.step_inputs = None;
                    cx.notify();
                }
            })),
    );
    if !flow_level.is_empty() {
        let tone = if flow_level.iter().any(|i| i.severity == Severity::Error) {
            Tone::Danger
        } else {
            Tone::Warning
        };
        let count = flow_level.len().to_string();
        panel = panel.child(theme::notice(
            tone,
            loc.format("workflows.canvas.flow_issues", &[("count", &count)]),
            cx,
        ));
    }
    for issue in step_issues {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        panel = panel.child(theme::notice(tone, issue_text(loc, issue), cx));
    }
    panel.child(card).into_any_element()
}
