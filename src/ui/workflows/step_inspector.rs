//! The side inspector of one step.

use super::data_picker::{Fields, Takes, insert_into};
use super::run_options::ExecMode;
use super::*;
use crate::theme::px;

/// What a step of this kind does, what this one gets and what it hands on.
fn render_handoff_card(
    kind: NodeKind,
    handoff: &handoff::StepHandoff,
    loc: Locale,
    cx: &App,
) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let title = |key: &str| {
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(s.secondary)
            .child(loc.text(key).to_owned())
    };
    let line = |text: &str| div().text_xs().text_color(s.text).child(text.to_owned());
    v_flex()
        .id("wf-step-handoff")
        .debug_selector(|| "wf-step-handoff".into())
        .w_full()
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .gap(px(8.0))
        .child(
            div()
                .text_sm()
                .text_color(s.text)
                .child(loc.text(&catalog::about_key(kind)).to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(3.0))
                .child(title("workflows.handoff.receives"))
                .children(
                    handoff
                        .receives
                        .iter()
                        .map(|text| line(&format!("\u{2022} {text}"))),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(3.0))
                .child(title("workflows.handoff.produces"))
                .child(line(&handoff.produces))
                .when(!handoff.data.is_empty(), |col| {
                    col.child(
                        h_flex().w_full().flex_wrap().gap(px(4.0)).children(
                            handoff
                                .data
                                .iter()
                                .map(|name| theme::tone_chip(Tone::Info, name.clone(), cx)),
                        ),
                    )
                }),
        )
        .when(kind == NodeKind::HumanApproval, |card| {
            let answers = [
                ("approve", "runs.action.approve"),
                ("changes", "runs.revision.request"),
                ("reject", "runs.action.reject"),
            ];
            card.child(
                v_flex()
                    .debug_selector(|| "wf-step-answers".into())
                    .w_full()
                    .gap(px(3.0))
                    .child(title("workflows.answers.title"))
                    .children(answers.map(|(answer, action)| {
                        let text = loc.format(
                            &format!("workflows.answers.{answer}"),
                            &[("action", loc.text(action))],
                        );
                        line(&format!("\u{2022} {text}"))
                    })),
            )
        })
}

/// An agent's "files it creates" setting takes effect only in a project that is not a Git
/// repository. A value already set stays visible.
fn files_apply(app: &SaioApp, node: &FlowNode) -> bool {
    node.config.file_output != Default::default()
        || !app
            .selected
            .as_deref()
            .is_some_and(|root| root.join(".git").exists())
}

pub(super) fn render_step_inspector(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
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

    let handoff_info = handoff::describe_step(&ed.form, node, agents, loc);
    let id_rm = node_id.clone();
    let total_nodes = ed.form.nodes.len();

    // Kind dropdown.
    let h_kind = cx.entity().clone();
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
            let offered = |k: &NodeKind| {
                !matches!(k, NodeKind::Join | NodeKind::OrchestratorDecision) || *k == cur_kind
            };
            for k in NodeKind::ALL.into_iter().filter(offered) {
                let h = h_kind.clone();
                menu = menu.item(
                    PopupMenuItem::new(loc.text(&format!("workflows.kind.{}", k.key())).to_owned())
                        .checked(cur_kind == k)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                let loc = app.locale;
                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                    && let Some(cur) = ed.selected.clone()
                                    && let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                {
                                    // Instructions left over from another kind would ask
                                    // for an agent the user never meant.
                                    let becomes_source_control = k == NodeKind::SourceControl
                                        && n.node.kind != NodeKind::SourceControl;
                                    if becomes_source_control {
                                        n.node.config.prompt_template.clear();
                                        n.node.profile_id = None;
                                    }
                                    n.node.kind = k;
                                    if k != NodeKind::Agent {
                                        n.node.spawn = Spawn::default();
                                    }
                                    if k == NodeKind::Condition
                                        && n.node.config.condition.branches.is_empty()
                                    {
                                        n.node.config.condition =
                                            default_condition_config(Some(loc));
                                    }
                                    if k != NodeKind::Agent
                                        && k != NodeKind::SourceControl
                                        && !(k == NodeKind::Condition
                                            && n.node.config.condition.mode
                                                == ConditionMode::AgentDecision)
                                    {
                                        n.node.profile_id = None;
                                    }
                                    ed.step_inputs = None;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Agent-only fields: profile + execution mode (+ instance counts when not Single).
    let agent_section = (node.kind == NodeKind::Agent).then(|| {
        let cur_prof = node.profile_id.clone().unwrap_or_default();
        let profile_limit = agents
            .iter()
            .find(|a| a.id == cur_prof)
            .map(|a| a.limits.max_instances);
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
        let agents_menu = agents.to_vec();
        let profile_field = widgets::field(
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
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && let Some(cur) = ed.selected.clone()
                                        {
                                            let agents = ed.agents.clone().unwrap_or_default();
                                            ed.form.set_profile(&cur, &aid, &agents, loc);
                                            // The counts may have been lowered to its limit.
                                            ed.step_inputs = None;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
            cx,
        );

        let cur_exec = ExecMode::from_node(node);
        let h_exec = cx.entity().clone();
        let exec_modes = ExecMode::offered(&ed.form, node);
        let exec_select = Button::new("wf-step-spawn")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.exec_mode.{}", cur_exec.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for &mode in &exec_modes {
                    let h = h_exec.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.exec_mode.{}", mode.key()))
                                .to_owned(),
                        )
                        .checked(cur_exec == mode)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                    && let Some(cur) = ed.selected.clone()
                                    && let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                {
                                    mode.apply(&mut n.node, profile_limit);
                                    ed.step_inputs = None;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        let show_counts = cur_exec != ExecMode::Single;
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(profile_field)
            .child(widgets::field(
                loc.text("workflows.exec_mode").to_owned(),
                None,
                exec_select,
                cx,
            ))
            .when(show_counts, |col| {
                col.child(
                    h_flex()
                        .w_full()
                        .gap(px(8.0))
                        .child(widgets::field(
                            loc.text("workflows.min_instances").to_owned(),
                            Some(loc.text("workflows.min_instances_hint").to_owned().into()),
                            NumberInput::new(&si.min_instances).small(),
                            cx,
                        ))
                        .child(widgets::field(
                            loc.text("workflows.max_instances").to_owned(),
                            Some(loc.text("workflows.max_instances_hint").to_owned().into()),
                            NumberInput::new(&si.max_instances).small(),
                            cx,
                        )),
                )
                .child(widgets::field(
                    loc.text("workflows.concurrency_cap").to_owned(),
                    Some(loc.text("workflows.concurrency_cap_hint").to_owned().into()),
                    NumberInput::new(&si.concurrency_cap).small(),
                    cx,
                ))
            })
    });

    // Kind-specific primary section for non-Agent kinds.
    let kind_primary: Option<AnyElement> = match node.kind {
        NodeKind::Agent | NodeKind::DynamicFanout | NodeKind::Integration | NodeKind::Join => None,
        NodeKind::Condition => Some(
            condition_inspector::render_condition_section(app, ed, pos, si, agents, cx)
                .into_any_element(),
        ),
        NodeKind::HumanApproval => Some(
            widgets::field(
                loc.text("workflows.expiry").to_owned(),
                Some(loc.text("workflows.answers.expiry").to_owned().into()),
                NumberInput::new(&si.expiry).small(),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::TestPipeline => Some(
            widgets::field(
                loc.text("workflows.commands").to_owned(),
                Some(loc.text("workflows.hint.commands").to_owned().into()),
                Textarea::new(&si.commands).h(px(80.0)),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::OrchestratorDecision => Some(
            widgets::field(
                loc.text("workflows.options").to_owned(),
                None,
                Textarea::new(&si.options).h(px(80.0)),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::SourceControl => {
            Some(publish_panel::render_publish(app, ed, node, si, agents, cx))
        }
        NodeKind::Loop
        | NodeKind::File
        | NodeKind::Transform
        | NodeKind::Command
        | NodeKind::HttpRequest
        | NodeKind::GitHub
        | NodeKind::DiscordWebhook => {
            node_inspector::render_node_kind_config(app, ed, pos, si, agents, cx)
        }
    };

    // Collapsible Advanced section (timeout, failure policy, retries, pre-step approval, depends_on).
    let show_runtime_controls = matches!(
        node.kind,
        NodeKind::Agent
            | NodeKind::TestPipeline
            | NodeKind::Integration
            | NodeKind::SourceControl
            | NodeKind::OrchestratorDecision
    ) || (node.kind == NodeKind::Condition
        && node.config.condition.mode == ConditionMode::AgentDecision
        && node.profile_id.is_some());
    let show_pre_approval = !matches!(node.kind, NodeKind::HumanApproval | NodeKind::SourceControl);

    let adv_open = ed.advanced_open;
    let advanced_body = adv_open.then(|| {
        let mut col = v_flex().w_full().gap(px(10.0));
        if show_runtime_controls {
            let h_fail = cx.entity().clone();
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
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.failure.{}", fa.key()))
                                    .to_owned(),
                            )
                            .checked(cur_fail == fa)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(cur) = ed.selected.clone()
                                        && let Some(n) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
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
            col = col
                .child(widgets::field(
                    loc.text("workflows.timeout").to_owned(),
                    Some(loc.text("workflows.timeout_hint").to_owned().into()),
                    NumberInput::new(&si.timeout).small(),
                    cx,
                ))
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
                        .when(cur_fail == FailureAction::Retry, |row| {
                            row.child(widgets::field(
                                loc.text("workflows.max_retries").to_owned(),
                                Some(loc.text("workflows.max_retries_hint").to_owned().into()),
                                NumberInput::new(&si.max_retries).small(),
                                cx,
                            ))
                        }),
                );
        }
        if node.kind == NodeKind::SourceControl && node.config.pushes() {
            col = col.child(
                v_flex()
                    .debug_selector(|| "wf-step-force-push".into())
                    .w_full()
                    .gap(px(2.0))
                    .child(widgets::checkbox(
                        "wf-step-force-push",
                        loc.text("workflows.force_push").to_owned(),
                        node.config.force_push,
                        cx.listener(|app, next: &bool, _, cx| {
                            data_picker::edit_step(app, |n| n.config.force_push = *next);
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(loc.text("workflows.force_push_hint").to_owned()),
                    ),
            );
        }
        if show_pre_approval {
            col = col
                .child(widgets::checkbox(
                    "wf-step-approval",
                    loc.text("workflows.approval").to_owned(),
                    node.approval_required,
                    cx.listener(|app, next: &bool, _, cx| {
                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                            && let Some(cur) = ed.selected.clone()
                            && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                        {
                            n.node.approval_required = *next;
                            cx.notify();
                        }
                    }),
                ))
                .when(node.approval_required, |c| {
                    c.child(widgets::field(
                        loc.text("workflows.expiry").to_owned(),
                        None,
                        NumberInput::new(&si.expiry).small(),
                        cx,
                    ))
                });
        }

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
            .when(others.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(loc.text("workflows.depends_none").to_owned()),
                )
            })
            .child(h_flex().w_full().flex_wrap().gap(px(10.0)).children(
                others.into_iter().enumerate().map(|(di, dep_id)| {
                    let on = node.depends_on.contains(&dep_id);
                    let dep_clone = dep_id.clone();
                    widgets::checkbox(
                        ("wf-dep", di),
                        dep_id,
                        on,
                        cx.listener(move |app, next: &bool, _, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                            {
                                if *next {
                                    let agents = ed.agents.clone().unwrap_or_default();
                                    if ed.form.connect(&dep_clone, &cur) {
                                        ed.form.connected(&dep_clone, &cur, &agents, loc);
                                        ed.step_inputs = None;
                                    }
                                } else {
                                    ed.form.disconnect(&dep_clone, &cur);
                                }
                                cx.notify();
                            }
                        }),
                    )
                }),
            ));
        col.child(deps_block)
    });

    let advanced_section = v_flex()
        .w_full()
        .pt(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .gap(px(10.0))
        .child(
            h_flex()
                .id("wf-step-advanced-toggle")
                .cursor_pointer()
                .items_center()
                .gap(px(6.0))
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                        ed.advanced_open = !ed.advanced_open;
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(if adv_open {
                        theme::icon::CHEVRON_DOWN
                    } else {
                        theme::icon::CHEVRON_RIGHT
                    })
                    .xsmall()
                    .text_color(s.muted),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.secondary)
                        .child(loc.text("workflows.advanced").to_owned()),
                ),
        )
        .when_some(advanced_body, |col, body| col.child(body));

    let fields = Fields {
        loc,
        form: &ed.form,
        agents,
        step: &node_id,
    };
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
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                        canvas::remove_step_from_ed(ed, &id_rm);
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .child(render_handoff_card(cur_kind, &handoff_info, loc, cx))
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
        .when_some(agent_section, |col, el| {
            col.child(el)
                .child(fields.with_data(
                    "prompt_template",
                    Takes::Anything,
                    insert_into!(si.node_cfg.prompt_template),
                    Textarea::new(&si.node_cfg.prompt_template).h(px(68.0)),
                    cx,
                ))
                .when(files_apply(app, node), |col| {
                    col.child(node_inspector::render_file_output_policy(
                        loc,
                        node.config.file_output,
                        cx,
                    ))
                })
        })
        .when_some(kind_primary, |col, el| col.child(el))
        .children(run_options::render_conflicts(
            loc, &ed.form, node, agents, cx,
        ))
        .children(run_options::render_start_when(loc, &ed.form, node, cx))
        .child(advanced_section);

    let mut panel = v_flex().w_full().gap(px(10.0)).child(
        Button::new("wf-back-to-flow")
            .ghost()
            .xsmall()
            .icon(theme::icon::ARROW_LEFT)
            .label(loc.text("workflows.canvas.flow_panel").to_owned())
            .on_click(cx.listener(|app, _, _, cx| {
                if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
