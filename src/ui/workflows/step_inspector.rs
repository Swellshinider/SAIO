//! The side inspector of one step.

use super::*;
use crate::theme::px;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExecMode {
    Single,
    PerPlanItem,
    MultipleFixed,
    Orchestrator,
    Conditional,
}

impl ExecMode {
    const ALL: [Self; 5] = [
        Self::Single,
        Self::PerPlanItem,
        Self::MultipleFixed,
        Self::Orchestrator,
        Self::Conditional,
    ];

    fn from_node(node: &FlowNode) -> Self {
        match node.spawn.policy {
            SpawnPolicy::Fixed
                if node.spawn.min_instances <= 1 && node.spawn.max_instances <= 1 =>
            {
                Self::Single
            }
            SpawnPolicy::Fixed => Self::MultipleFixed,
            SpawnPolicy::PerPlanItem => Self::PerPlanItem,
            SpawnPolicy::Orchestrator => Self::Orchestrator,
            SpawnPolicy::Conditional => Self::Conditional,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::PerPlanItem => "per_plan_item",
            Self::MultipleFixed => "multiple_fixed",
            Self::Orchestrator => "orchestrator",
            Self::Conditional => "conditional",
        }
    }

    fn apply(self, node: &mut FlowNode, profile_limit: Option<u32>) {
        let cap_hint = profile_limit.map_or(4, |l| l.clamp(2, 4));
        match self {
            Self::Single => {
                node.spawn.policy = SpawnPolicy::Fixed;
                node.spawn.min_instances = 1;
                node.spawn.max_instances = 1;
                node.spawn.concurrency_cap = 1;
            }
            Self::PerPlanItem => {
                node.spawn.policy = SpawnPolicy::PerPlanItem;
                if node.spawn.max_instances <= 1 {
                    node.spawn.min_instances = 1;
                    node.spawn.max_instances = cap_hint;
                    node.spawn.concurrency_cap = cap_hint;
                }
            }
            Self::MultipleFixed => {
                node.spawn.policy = SpawnPolicy::Fixed;
                if node.spawn.max_instances <= 1 {
                    let target = profile_limit.map_or(2, |l| l.clamp(2, 2));
                    node.spawn.min_instances = 1;
                    node.spawn.max_instances = target;
                    node.spawn.concurrency_cap = target;
                }
            }
            Self::Orchestrator => {
                node.spawn.policy = SpawnPolicy::Orchestrator;
            }
            Self::Conditional => {
                node.spawn.policy = SpawnPolicy::Conditional;
            }
        }
    }
}

fn kind_note_box(text: String, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .text_xs()
        .text_color(s.secondary)
        .child(text)
}

fn render_handoff_card(handoff: &handoff::StepHandoff, loc: Locale, cx: &App) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let mut receives_col = v_flex().w_full().gap(px(3.0));
    for line in &handoff.receives {
        receives_col = receives_col.child(
            div()
                .text_xs()
                .text_color(s.text)
                .child(format!("\u{2022} {line}")),
        );
    }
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
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.secondary)
                .child(loc.text("workflows.handoff.title").to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(3.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.muted)
                        .child(loc.text("workflows.handoff.receives").to_owned()),
                )
                .child(receives_col),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.muted)
                        .child(loc.text("workflows.handoff.produces").to_owned()),
                )
                .child(theme::tone_chip(Tone::Info, handoff.produces.clone(), cx)),
        )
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
            for k in NodeKind::ALL {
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
        );

        let cur_exec = ExecMode::from_node(node);
        let h_exec = cx.entity().clone();
        let exec_select = Button::new("wf-step-spawn")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.exec_mode.{}", cur_exec.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for mode in ExecMode::ALL {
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
                .child(widgets::field(
                    loc.text("workflows.concurrency_cap").to_owned(),
                    None,
                    NumberInput::new(&si.concurrency_cap).small(),
                    cx,
                ))
            })
    });

    // Kind-specific primary section for non-Agent kinds.
    let kind_primary: Option<AnyElement> = match node.kind {
        NodeKind::Agent => None,
        NodeKind::Condition => Some(
            condition_inspector::render_condition_section(app, ed, pos, si, agents, cx)
                .into_any_element(),
        ),
        NodeKind::DynamicFanout => Some(
            kind_note_box(loc.text("workflows.split_plan.note").to_owned(), cx)
                .debug_selector(|| "wf-split-plan-note".into())
                .into_any_element(),
        ),
        NodeKind::HumanApproval => Some(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(kind_note_box(
                    loc.text("workflows.approval_gate.note").to_owned(),
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.expiry").to_owned(),
                    None,
                    NumberInput::new(&si.expiry).small(),
                    cx,
                ))
                .into_any_element(),
        ),
        NodeKind::Integration => Some(
            kind_note_box(loc.text("workflows.integration.note").to_owned(), cx).into_any_element(),
        ),
        NodeKind::Join => {
            Some(kind_note_box(loc.text("workflows.join.note").to_owned(), cx).into_any_element())
        }
        NodeKind::TestPipeline => Some(
            widgets::field(
                loc.text("workflows.commands").to_owned(),
                None,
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
            let cur_action = node.config.sc_action;
            let h_action = cx.entity().clone();
            let action_select = Button::new("wf-step-sc-action")
                .debug_selector(|| "wf-step-sc-action".into())
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.sc_action.{}", cur_action.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for action in SourceControlAction::ALL {
                        let h = h_action.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.sc_action.{}", action.key()))
                                    .to_owned(),
                            )
                            .checked(cur_action == action)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(cur) = ed.selected.clone()
                                    {
                                        ed.form.set_source_control_action(&cur, action);
                                        ed.step_inputs = None;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                });

            let h_method = cx.entity().clone();
            let cur_method = node.config.merge_method;
            let method_select = Button::new("wf-step-merge-method")
                .debug_selector(|| "wf-step-merge-method".into())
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
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.merge_method.{}", method.key()))
                                    .to_owned(),
                            )
                            .checked(cur_method == method)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(cur) = ed.selected.clone()
                                        && let Some(n) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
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

            let ask_label = match cur_action {
                SourceControlAction::PublishPr => loc.text("workflows.ask_publish_pr"),
                SourceControlAction::WaitCiAndMerge => loc.text("workflows.ask_merge"),
                SourceControlAction::Full => loc.text("workflows.ask_publish"),
            }
            .to_owned();
            let ask_checkbox = widgets::checkbox(
                "wf-step-ask-publish",
                ask_label,
                !node.config.skip_approval,
                cx.listener(|app, next: &bool, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.skip_approval = !*next;
                        cx.notify();
                    }
                }),
            );
            let force_push_checkbox = widgets::checkbox(
                "wf-step-force-push",
                loc.text("workflows.force_push").to_owned(),
                node.config.force_push,
                cx.listener(|app, next: &bool, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.force_push = *next;
                        cx.notify();
                    }
                }),
            )
            .debug_selector(|| "wf-step-force-push".into());
            let wait_ci_checkbox = widgets::checkbox(
                "wf-step-wait-ci",
                loc.text("workflows.wait_for_ci").to_owned(),
                node.config.wait_for_ci,
                cx.listener(|app, next: &bool, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.wait_for_ci = *next;
                        cx.notify();
                    }
                }),
            )
            .debug_selector(|| "wf-step-wait-ci".into());
            let ci_timing_row = h_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(|| "wf-step-ci-poll".into())
                        .child(widgets::field(
                            loc.text("workflows.ci_poll_seconds").to_owned(),
                            None,
                            NumberInput::new(&si.ci_poll_seconds).small(),
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(|| "wf-step-ci-timeout".into())
                        .child(widgets::field(
                            loc.text("workflows.ci_timeout_minutes").to_owned(),
                            None,
                            NumberInput::new(&si.ci_timeout_minutes).small(),
                            cx,
                        )),
                );
            let update_base_checkbox = widgets::checkbox(
                "wf-step-update-base",
                loc.text("workflows.update_base_branch").to_owned(),
                node.config.update_base_branch,
                cx.listener(|app, next: &bool, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.config.update_base_branch = *next;
                        cx.notify();
                    }
                }),
            )
            .debug_selector(|| "wf-step-update-base".into());

            let mut col = v_flex().w_full().gap(px(10.0)).child(widgets::field(
                loc.text("workflows.sc_action").to_owned(),
                None,
                action_select,
                cx,
            ));

            match cur_action {
                SourceControlAction::PublishPr => {
                    col = col.child(ask_checkbox).child(force_push_checkbox);
                }
                SourceControlAction::WaitCiAndMerge => {
                    col = col
                        .child(wait_ci_checkbox)
                        .when(node.config.wait_for_ci, |c| c.child(ci_timing_row))
                        .child(widgets::field(
                            loc.text("workflows.merge_method").to_owned(),
                            None,
                            method_select,
                            cx,
                        ))
                        .child(update_base_checkbox)
                        .child(ask_checkbox);
                }
                SourceControlAction::Full => {
                    col = col
                        .child(ask_checkbox)
                        .child(force_push_checkbox)
                        .child(widgets::checkbox(
                            "wf-step-merge",
                            loc.text("workflows.merge_pr").to_owned(),
                            node.config.merge_pr,
                            cx.listener(|app, next: &bool, _, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                    && let Some(cur) = ed.selected.clone()
                                    && let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                {
                                    n.node.config.merge_pr = *next;
                                    cx.notify();
                                }
                            }),
                        ))
                        .when(node.config.merge_pr, |c| {
                            c.child(widgets::field(
                                loc.text("workflows.merge_method").to_owned(),
                                None,
                                method_select,
                                cx,
                            ))
                            .child(wait_ci_checkbox)
                            .when(node.config.wait_for_ci, |c| c.child(ci_timing_row))
                            .child(update_base_checkbox)
                        });
                }
            }

            Some(
                col.child(widgets::field(
                    loc.text("workflows.expiry").to_owned(),
                    None,
                    NumberInput::new(&si.expiry).small(),
                    cx,
                ))
                .into_any_element(),
            )
        }
        NodeKind::Loop => Some(
            kind_note_box(
                format!(
                    "loop: {} (max {})",
                    node.config.loop_cfg.items_expr, node.config.loop_cfg.max_iterations
                ),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::File => Some(
            kind_note_box(
                format!(
                    "file ({}): {} [{:?}]",
                    node.config.file.op.key(),
                    node.config.file.path,
                    node.config.file_output
                ),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::Transform => Some(
            kind_note_box(
                format!(
                    "transform ({}): {}",
                    node.config.transform.op.key(),
                    node.config.transform.input_expr
                ),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::Command => Some(
            kind_note_box(
                format!(
                    "command: {} {}",
                    node.config.command.program,
                    node.config.command.args.join(" ")
                ),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::HttpRequest => Some(
            kind_note_box(
                format!(
                    "http: {} {}",
                    node.config.http.method.as_str(),
                    node.config.http.path
                ),
                cx,
            )
            .into_any_element(),
        ),
        NodeKind::GitHub => Some(
            kind_note_box(format!("github: {}", node.config.github.op.key()), cx)
                .into_any_element(),
        ),
        NodeKind::DiscordWebhook => Some(
            kind_note_box(
                format!("discord: {}", node.config.discord.message_template),
                cx,
            )
            .into_any_element(),
        ),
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
                        .child(widgets::field(
                            loc.text("workflows.max_retries").to_owned(),
                            None,
                            NumberInput::new(&si.max_retries).small(),
                            cx,
                        )),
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
        .child(render_handoff_card(&handoff_info, loc, cx))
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
        .when_some(agent_section, |col, el| col.child(el))
        .when_some(kind_primary, |col, el| col.child(el))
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
