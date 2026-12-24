//! The Execution tab of a step: how long it may run, what happens when it fails or has to wait,
//! and what it follows.

use super::*;
use crate::theme::px;

pub(super) fn render(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    si: &StepInputs,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let node = &ed.form.nodes[pos].node;
    let node_id = node.id.clone();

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
    // Command and GitHub steps are stopped at their timeout too, but never retried. A decision
    // step is resolved in place, so no timeout reaches it.
    let show_timeout = matches!(node.kind, NodeKind::Command | NodeKind::GitHub)
        || (show_runtime_controls && node.kind != NodeKind::OrchestratorDecision);
    let show_pre_approval = !matches!(
        node.kind,
        NodeKind::HumanApproval | NodeKind::SourceControl | NodeKind::TaskPicker
    );

    let mut col = v_flex()
        .debug_selector(|| "wf-step-execution".into())
        .w_full()
        .gap(px(12.0));
    if show_timeout {
        col = col.child(
            inspector_tabs::field(
                "wf-timeout",
                loc.text("workflows.timeout"),
                Some(loc.text("workflows.timeout_hint").to_owned()),
                NumberInput::new(&si.timeout).small(),
                cx,
            )
            .debug_selector(|| "wf-step-timeout".into()),
        );
    }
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
                loc.text("workflows.on_failure").to_owned(),
                None,
                fail_select,
                cx,
            ))
            .when(cur_fail == FailureAction::Retry, |col| {
                col.child(inspector_tabs::field(
                    "wf-retries",
                    loc.text("workflows.max_retries"),
                    Some(loc.text("workflows.max_retries_hint").to_owned()),
                    NumberInput::new(&si.max_retries).small(),
                    cx,
                ))
            });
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

    col = col
        .children(run_options::render_conflicts(
            loc, &ed.form, node, agents, cx,
        ))
        .children(run_options::render_start_when(loc, &ed.form, node, cx));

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
}
