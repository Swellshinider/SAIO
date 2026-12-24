//! The side inspector of one step: a fixed header over the Configure, Data and Execution tabs.

use super::data_picker::{Fields, Takes, insert_into};
use super::inspector_tabs::{StepTab, Target};
use super::run_options::ExecMode;
use super::*;
use crate::theme::px;

/// What this step gets and what it hands on.
fn render_handoff(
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
        .gap(px(14.0))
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
    let node = &ed.form.nodes[pos].node;
    let Some(si) = ed.step_inputs.as_ref() else {
        return div().into_any_element();
    };
    let tab = ed.step_tab.shown(node.kind);
    let step_issues: Vec<&FlowIssue> = issues
        .iter()
        .filter(|i| i.node_id.as_deref() == Some(&node.id))
        .collect();
    let owner = |issue: &FlowIssue| inspector_tabs::issue_target(issue, Some(node));

    let header = render_header(app, ed, pos, si, issues, cx);

    let tabs = StepTab::of(node.kind);
    let marks: Vec<(&'static str, Option<Tone>)> = tabs
        .iter()
        .map(|t| {
            let here = step_issues
                .iter()
                .copied()
                .filter(|i| owner(i) == Target::Step(*t));
            (t.key(), inspector_tabs::marker(here))
        })
        .collect();
    let selected = tabs.iter().position(|t| *t == tab).unwrap_or_default();
    let tab_bar = inspector_tabs::tab_bar(
        loc,
        &marks,
        selected,
        move |ed, at| ed.step_tab = tabs[at],
        cx,
    );

    let content = match tab {
        StepTab::Configure => render_configure(app, ed, pos, si, issues, agents, cx),
        StepTab::Data => {
            let handoff_info = handoff::describe_step(&ed.form, node, agents, loc);
            let file_output = node.kind == NodeKind::File
                || (node.kind == NodeKind::Agent && files_apply(app, node));
            v_flex()
                .w_full()
                .gap(px(14.0))
                .child(render_handoff(node.kind, &handoff_info, loc, cx))
                .when(file_output, |col| {
                    col.child(node_inspector::render_file_output_policy(
                        loc,
                        node.config.file_output,
                        cx,
                    ))
                })
        }
        StepTab::Execution => execution_tab::render(app, ed, pos, si, agents, cx),
    };

    // This tab's issues sit above its fields.
    let mut body = v_flex().w_full().gap(px(12.0));
    for issue in step_issues.iter().filter(|i| owner(i) == Target::Step(tab)) {
        body = body.child(issue_notice(loc, issue, cx));
    }
    inspector_tabs::frame(
        header,
        tab_bar,
        format!("wf-step-body-{}-{}", node.id, tab.key()),
        body.child(content),
    )
}

fn issue_notice(loc: Locale, issue: &FlowIssue, cx: &App) -> Div {
    let tone = match issue.severity {
        Severity::Error => Tone::Danger,
        Severity::Warning => Tone::Warning,
    };
    let selector = format!("wf-issue-{}", issue.code.key());
    div()
        .w_full()
        .debug_selector(move || selector.clone())
        .child(theme::notice(tone, issue_text(loc, issue), cx))
}

/// Back to the workflow, the kind, the name and the step's menu, above every tab.
fn render_header(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    si: &StepInputs,
    issues: &[FlowIssue],
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = app.locale;
    let node = &ed.form.nodes[pos].node;
    let total = ed.form.nodes.len();
    let id = node.id.clone();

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
                                    if k == NodeKind::TaskPicker {
                                        ed.form.make_picker(&cur);
                                    }
                                    let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                    else {
                                        return;
                                    };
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

    let h = cx.entity().clone();
    let menu = Button::new("wf-step-menu")
        .debug_selector(|| "wf-step-menu".into())
        .ghost()
        .small()
        .icon(theme::icon::MORE)
        .tooltip(loc.text("workflows.step_menu").to_owned())
        .accessibility_label(loc.text("workflows.step_menu").to_owned())
        .dropdown_menu(move |menu, _, _| {
            let item =
                |icon: Icon, key: &str| PopupMenuItem::new(loc.text(key).to_owned()).icon(icon);
            let (up, down, copy, remove) = (h.clone(), h.clone(), h.clone(), h.clone());
            let id = id.clone();
            menu.item(
                item(Icon::new(theme::icon::ARROW_UP), "workflows.move_up")
                    .disabled(pos == 0)
                    .on_click(move |_, _, cx| {
                        up.update(cx, |app, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                ed.form.move_node(pos, -1);
                                cx.notify();
                            }
                        });
                    }),
            )
            .item(
                item(Icon::new(theme::icon::ARROW_DOWN), "workflows.move_down")
                    .disabled(pos + 1 >= total)
                    .on_click(move |_, _, cx| {
                        down.update(cx, |app, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                ed.form.move_node(pos, 1);
                                cx.notify();
                            }
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(loc.text("common.copy").to_owned())
                    .icon(Icon::new(theme::icon::COPY))
                    .on_click(move |_, window, cx| {
                        copy.update(cx, |app, cx| {
                            app.workflows_ui.copy_steps(None);
                            app.workflows_ui.focus_canvas(window, cx);
                            cx.notify();
                        });
                    }),
            )
            .separator()
            .item(
                item(Icon::new(theme::icon::TRASH), "workflows.remove_step").on_click(
                    move |_, _, cx| {
                        remove.update(cx, |app, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                canvas::remove_step_from_ed(ed, &id);
                                cx.notify();
                            }
                        });
                    },
                ),
            )
        });

    let mut header = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            h_flex().child(
                Button::new("wf-back-to-flow")
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::ARROW_LEFT)
                    .label(loc.text("workflows.canvas.flow_panel").to_owned())
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                            ed.selected.only(None);
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    })),
            ),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(4.0))
                .child(div().min_w_0().overflow_hidden().child(kind_select))
                .child(inspector_tabs::info_tip(
                    "wf-kind",
                    loc.text(&catalog::about_key(cur_kind)).to_owned(),
                ))
                .child(div().flex_1())
                .child(menu),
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
        });

    let flow_level: Vec<&FlowIssue> = issues.iter().filter(|i| i.node_id.is_none()).collect();
    if let Some(first) = flow_level.first() {
        let tone = if flow_level.iter().any(|i| i.severity == Severity::Error) {
            Tone::Danger
        } else {
            Tone::Warning
        };
        let count = flow_level.len().to_string();
        let text = loc.format("workflows.canvas.flow_issues", &[("count", &count)]);
        header = header.child(issue_link(
            "wf-flow-issues",
            tone,
            text,
            (*first).clone(),
            cx,
        ));
    }
    // Issues of this step whose field is in the workflow's own tabs.
    let elsewhere = issues.iter().filter(|i| {
        i.node_id.as_deref() == Some(&node.id)
            && matches!(inspector_tabs::issue_target(i, Some(node)), Target::Flow(_))
    });
    for (at, issue) in elsewhere.enumerate() {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        let text = issue_text(loc, issue);
        header = header.child(issue_link(
            ("wf-step-elsewhere", at),
            tone,
            text,
            issue.clone(),
            cx,
        ));
    }
    header
}

/// A notice that goes to what its issue is about.
pub(super) fn issue_link(
    id: impl Into<ElementId>,
    tone: Tone,
    text: String,
    issue: FlowIssue,
    cx: &mut Context<SaioApp>,
) -> Stateful<Div> {
    let selector = format!("wf-issue-{}", issue.code.key());
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .w_full()
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                inspector_tabs::open_issue(ed, &issue);
                cx.notify();
            }
        }))
        .child(theme::notice(tone, text, cx))
}

/// The fields of the step's kind.
fn render_configure(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    si: &StepInputs,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = app.locale;
    let node = &ed.form.nodes[pos].node;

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

        let count = |id: &str, name: &str, input: &Entity<InputState>, cx: &App| {
            inspector_tabs::field(
                id,
                loc.text(&format!("workflows.{name}")),
                Some(loc.text(&format!("workflows.{name}_hint")).to_owned()),
                NumberInput::new(input).small(),
                cx,
            )
        };
        let counts = (cur_exec != ExecMode::Single).then(|| {
            v_flex()
                .w_full()
                .gap(px(12.0))
                .child(widgets::field_row(
                    count("wf-min", "min_instances", &si.min_instances, cx),
                    count("wf-max", "max_instances", &si.max_instances, cx),
                ))
                .child(count("wf-cap", "concurrency_cap", &si.concurrency_cap, cx))
        });
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(profile_field)
            .child(widgets::field(
                loc.text("workflows.exec_mode").to_owned(),
                None,
                exec_select,
                cx,
            ))
            .children(counts)
    });

    // Kind-specific primary section for non-Agent kinds.
    let kind_primary: Option<AnyElement> = match node.kind {
        NodeKind::TaskPicker => Some(task_picker_inspector::render(app, ed, issues, si, cx)),
        NodeKind::Agent | NodeKind::DynamicFanout | NodeKind::Integration | NodeKind::Join => None,
        NodeKind::Condition => Some(
            condition_inspector::render_condition_section(app, ed, pos, si, agents, cx)
                .into_any_element(),
        ),
        NodeKind::HumanApproval => Some(
            inspector_tabs::field(
                "wf-expiry",
                loc.text("workflows.expiry"),
                Some(loc.text("workflows.answers.expiry").to_owned()),
                NumberInput::new(&si.expiry).small(),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::TestPipeline => Some(
            inspector_tabs::field(
                "wf-commands",
                loc.text("workflows.commands"),
                Some(loc.text("workflows.hint.commands").to_owned()),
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

    let fields = Fields {
        loc,
        form: &ed.form,
        agents,
        step: &node.id,
    };
    // Kinds with nothing to set say what they do instead.
    let about = (agent_section.is_none() && kind_primary.is_none()).then(|| {
        div()
            .debug_selector(|| "wf-step-about".into())
            .text_xs()
            .text_color(theme::surfaces(cx).secondary)
            .child(loc.text(&catalog::about_key(node.kind)).to_owned())
    });
    v_flex()
        .debug_selector(|| "wf-step-configure".into())
        .w_full()
        .gap(px(12.0))
        .children(about)
        .when_some(agent_section, |col, el| {
            col.child(el).child(fields.with_data(
                "prompt_template",
                Takes::Anything,
                insert_into!(si.node_cfg.prompt_template),
                Textarea::new(&si.node_cfg.prompt_template).h(px(68.0)),
                cx,
            ))
        })
        .when_some(kind_primary, |col, el| col.child(el))
}
