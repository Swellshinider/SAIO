//! Collapsible bottom inspector & step debug drawer inside the workflow editor.
//!
//! Displays compatible `{{step.field}}` suggestions, isolated node test controls (defaulting
//! to `simulate_external = true`), breakpoint toggles, and the latest test output preview.

use std::collections::BTreeMap;

use super::*;
use crate::model::{NodeTestRequest, NodeTestResult, ToolPolicy, ValueType};
use crate::run::{debug, expr};
use crate::secrets::InMemorySecrets;
use crate::theme::px;

#[derive(Default)]
pub(super) struct DebugPanelState {
    pub(super) open: bool,
    pub(super) simulate_external: bool,
    pub(super) breakpoints: Vec<String>,
    pub(super) last_result: Option<NodeTestResult>,
}

impl DebugPanelState {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            simulate_external: true,
            breakpoints: Vec::new(),
            last_result: None,
        }
    }
}

pub(super) fn render_debug_panel(
    app: &mut SaioApp,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let (open, simulate, selected, suggestions, is_bp, last_result) = {
        let Some(ed) = app.workflows_ui.editing.as_ref() else {
            return div().into_any_element();
        };
        let nodes = ed.form.flow_nodes();
        let selected = ed.selected.clone();
        let suggestions = selected
            .as_deref()
            .map(|sid| expr::compatible_suggestions(&nodes, agents, ValueType::Any, sid))
            .unwrap_or_default();
        let is_bp = selected
            .as_deref()
            .is_some_and(|sid| ed.debug.breakpoints.iter().any(|b| b == sid));
        (
            ed.debug.open,
            ed.debug.simulate_external,
            selected,
            suggestions,
            is_bp,
            ed.debug.last_result.clone(),
        )
    };

    let bar = h_flex()
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .items_center()
        .justify_between()
        .bg(s.surface)
        .border_t_1()
        .border_color(s.border)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("wf-debug-toggle")
                        .ghost()
                        .xsmall()
                        .label(if open {
                            format!("▾ {}", loc.text("workflows.debug.title"))
                        } else {
                            format!("▸ {}", loc.text("workflows.debug.title"))
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                ed.debug.open = !ed.debug.open;
                                cx.notify();
                            }
                        })),
                )
                .when_some(selected.clone(), |row, sid| row.child(theme::chip(sid, cx))),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Button::new("wf-debug-sim-toggle")
                        .ghost()
                        .xsmall()
                        .label(if simulate {
                            loc.text("workflows.debug.simulate_on").to_owned()
                        } else {
                            loc.text("workflows.debug.simulate_off").to_owned()
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                ed.debug.simulate_external = !ed.debug.simulate_external;
                                cx.notify();
                            }
                        })),
                )
                .when_some(selected.clone(), |row, sid| {
                    let bp_id = sid.clone();
                    row.child(
                        Button::new("wf-debug-bp-toggle")
                            .ghost()
                            .xsmall()
                            .label(if is_bp {
                                loc.text("workflows.debug.breakpoint_on").to_owned()
                            } else {
                                loc.text("workflows.debug.breakpoint_off").to_owned()
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                    if let Some(pos) =
                                        ed.debug.breakpoints.iter().position(|b| b == &bp_id)
                                    {
                                        ed.debug.breakpoints.remove(pos);
                                    } else {
                                        ed.debug.breakpoints.push(bp_id.clone());
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("wf-debug-test-step")
                            .primary()
                            .xsmall()
                            .label(loc.text("workflows.debug.test_step").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let Some(ed) = app.workflows_ui.editing.as_mut() else {
                                    return;
                                };
                                let Some(node) = ed
                                    .form
                                    .nodes
                                    .iter()
                                    .find(|n| n.node.id == sid)
                                    .map(|n| n.node.clone())
                                else {
                                    return;
                                };
                                let root = app
                                    .projects
                                    .first()
                                    .map(|p| p.root.clone())
                                    .unwrap_or_default();
                                let res = debug::run_isolated_node_test(
                                    &node,
                                    &NodeTestRequest {
                                        node_id: sid.clone(),
                                        inputs: BTreeMap::new(),
                                        run_inputs: BTreeMap::new(),
                                        simulate_external: ed.debug.simulate_external,
                                    },
                                    &root,
                                    &ToolPolicy::default(),
                                    &[],
                                    &InMemorySecrets::default(),
                                );
                                ed.debug.open = true;
                                ed.debug.last_result = Some(res);
                                cx.notify();
                            })),
                    )
                }),
        );

    if !open {
        return bar.into_any_element();
    }

    let suggestions_el = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(loc.text("workflows.debug.variables").to_owned()),
        )
        .child(if suggestions.is_empty() {
            div()
                .text_xs()
                .text_color(s.muted)
                .child("—")
                .into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap(px(4.0))
                .children(
                    suggestions
                        .into_iter()
                        .take(12)
                        .map(|(_, token, vt)| theme::chip(format!("{token} · {}", vt.key()), cx)),
                )
                .into_any_element()
        });

    let result_el = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(loc.text("workflows.debug.output").to_owned()),
        )
        .child(match last_result {
            None => div()
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.debug.no_result").to_owned())
                .into_any_element(),
            Some(res) => v_flex()
                .gap(px(4.0))
                .child(theme::chip(
                    if res.ok {
                        if res.simulated {
                            format!("{} (simulated)", res.node_id)
                        } else {
                            format!("{} (ok)", res.node_id)
                        }
                    } else {
                        format!("{} ({})", res.node_id, res.error_code.unwrap_or_default())
                    },
                    cx,
                ))
                .child(div().text_xs().text_color(s.muted).child(res.preview))
                .into_any_element(),
        });

    v_flex()
        .w_full()
        .child(bar)
        .child(
            h_flex()
                .w_full()
                .h(px(140.0))
                .px(px(14.0))
                .py(px(10.0))
                .gap(px(16.0))
                .bg(s.canvas)
                .border_t_1()
                .border_color(s.border)
                .child(suggestions_el)
                .child(result_el),
        )
        .into_any_element()
}
