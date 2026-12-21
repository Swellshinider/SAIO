//! Collapsible bottom inspector & step debug drawer inside the workflow editor.
//!
//! Displays compatible `{{step.field}}` suggestions (strict upstream ancestors only), isolated
//! node test controls scoped strictly to the currently selected project (defaulting to
//! `simulate_external = true`), per-project persisted breakpoint toggles, and per-node test
//! output previews.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::*;
use crate::model::{NodeTestRequest, NodeTestResult, ValueType};
use crate::run::{debug, expr};
use crate::secrets::{InMemorySecrets, OsSecrets};
use crate::theme::px;

#[derive(Default)]
pub(super) struct DebugPanelState {
    pub(super) open: bool,
    pub(super) simulate_external: bool,
    pub(super) breakpoints: Vec<String>,
    /// Per-node test results so switching selected steps never displays stale output.
    pub(super) results: HashMap<String, NodeTestResult>,
    /// Node currently running a real external test on a background thread.
    pub(super) running_node: Option<String>,
    /// `(project_root, flow_id)` that `breakpoints` and `simulate_external` were loaded from.
    pub(super) hydrated_for: Option<(PathBuf, String)>,
}

impl DebugPanelState {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            simulate_external: true,
            breakpoints: Vec::new(),
            results: HashMap::new(),
            running_node: None,
            hydrated_for: None,
        }
    }
}

/// Resolves the active project index strictly from `selected` (never falling back to index `0`).
#[cfg(test)]
fn select_project_root<'a>(
    selected: Option<&std::path::Path>,
    roots: &'a [PathBuf],
) -> Option<&'a PathBuf> {
    let sel = selected?;
    roots.iter().find(|r| r.as_path() == sel)
}

/// Resolves the currently selected open project strictly from `app.selected` (never `.first()`).
fn active_project(app: &SaioApp) -> Option<(PathBuf, String, &Store)> {
    let root = app.selected.as_deref()?;
    let idx = app.entry_index(root)?;
    let entry = app.projects.get(idx)?;
    let Mode::Project(ws) = &entry.mode else {
        return None;
    };
    let label = entry
        .root
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| entry.root.display().to_string());
    Some((entry.root.clone(), label, &ws.store))
}

pub(super) fn render_debug_panel(
    app: &mut SaioApp,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);

    // Hydrate breakpoints and simulation mode from the active project's binding once per
    // `(project_root, flow_id)` pair so they persist across editor and app sessions.
    let active_info = active_project(app).map(|(root, label, store)| {
        let flow_id = app.workflows_ui.editing.as_ref().and_then(|e| e.id.clone());
        let needs_hydrate = flow_id.as_ref().is_some_and(|fid| {
            app.workflows_ui.editing.as_ref().is_some_and(|e| {
                e.debug.hydrated_for.as_ref() != Some(&(root.clone(), fid.clone()))
            })
        });
        let binding = if needs_hydrate {
            flow_id
                .as_deref()
                .and_then(|fid| store.workflow_binding(fid).ok().flatten())
        } else {
            None
        };
        (root, label, flow_id, needs_hydrate, binding)
    });

    if let Some((root, _, Some(fid), true, binding)) = &active_info
        && let Some(ed) = app.workflows_ui.editing.as_mut()
    {
        if let Some(b) = binding {
            ed.debug.breakpoints = b.breakpoints.clone();
            ed.debug.simulate_external = b.debug_simulate_external;
        } else {
            ed.debug.breakpoints.clear();
            ed.debug.simulate_external = true;
        }
        ed.debug.hydrated_for = Some((root.clone(), fid.clone()));
    }

    let project_label = active_info
        .as_ref()
        .map(|(_, label, _, _, _)| label.clone());

    let (open, simulate, selected, suggestions, is_bp, last_result, is_running) = {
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
        let res = selected
            .as_deref()
            .and_then(|sid| ed.debug.results.get(sid).cloned());
        let running = selected
            .as_deref()
            .is_some_and(|sid| ed.debug.running_node.as_deref() == Some(sid));
        (
            ed.debug.open,
            ed.debug.simulate_external,
            selected,
            suggestions,
            is_bp,
            res,
            running,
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
                .when_some(selected.clone(), |row, sid| row.child(theme::chip(sid, cx)))
                .when_some(project_label, |row, pname| {
                    row.child(theme::chip(pname, cx))
                }),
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
                            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                                return;
                            };
                            ed.debug.simulate_external = !ed.debug.simulate_external;
                            let persist = ed.id.clone().map(|fid| {
                                (
                                    fid,
                                    ed.debug.breakpoints.clone(),
                                    ed.debug.simulate_external,
                                )
                            });
                            if let Some((fid, bps, sim)) = persist
                                && let Some((_, _, store)) = active_project(app)
                            {
                                let _ = store.save_workflow_debug(&fid, bps, sim);
                            }
                            cx.notify();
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
                                let Some(ed) = app.workflows_ui.editing.as_mut() else {
                                    return;
                                };
                                if let Some(pos) =
                                    ed.debug.breakpoints.iter().position(|b| b == &bp_id)
                                {
                                    ed.debug.breakpoints.remove(pos);
                                } else {
                                    ed.debug.breakpoints.push(bp_id.clone());
                                }
                                let persist = ed.id.clone().map(|fid| {
                                    (
                                        fid,
                                        ed.debug.breakpoints.clone(),
                                        ed.debug.simulate_external,
                                    )
                                });
                                if let Some((fid, bps, sim)) = persist
                                    && let Some((_, _, store)) = active_project(app)
                                {
                                    let _ = store.save_workflow_debug(&fid, bps, sim);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("wf-debug-test-step")
                            .primary()
                            .xsmall()
                            .disabled(is_running)
                            .label(loc.text("workflows.debug.test_step").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let Some((root, _, store)) = active_project(app) else {
                                    app.toasts.push(
                                        error_text(
                                            app.locale,
                                            &Error::Validation("not_initialized"),
                                        ),
                                        Tone::Danger,
                                    );
                                    cx.notify();
                                    return;
                                };
                                let policy = store.tool_policy().unwrap_or_default();
                                let destinations = store.destinations().unwrap_or_default();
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
                                let simulate = ed.debug.simulate_external;
                                ed.debug.open = true;
                                if simulate {
                                    let res = debug::run_isolated_node_test(
                                        &node,
                                        &NodeTestRequest {
                                            node_id: sid.clone(),
                                            inputs: BTreeMap::new(),
                                            run_inputs: BTreeMap::new(),
                                            simulate_external: true,
                                        },
                                        &root,
                                        &policy,
                                        &destinations,
                                        &InMemorySecrets::default(),
                                    );
                                    ed.debug.results.insert(sid.clone(), res);
                                    cx.notify();
                                } else {
                                    // Run real external actions off the UI thread so HTTP/command
                                    // calls never freeze the window.
                                    let node_id = sid.clone();
                                    ed.debug.running_node = Some(node_id.clone());
                                    let task = cx.background_executor().spawn(async move {
                                        debug::run_isolated_node_test(
                                            &node,
                                            &NodeTestRequest {
                                                node_id: node_id.clone(),
                                                inputs: BTreeMap::new(),
                                                run_inputs: BTreeMap::new(),
                                                simulate_external: false,
                                            },
                                            &root,
                                            &policy,
                                            &destinations,
                                            &OsSecrets,
                                        )
                                    });
                                    let finished_id = sid.clone();
                                    cx.spawn(async move |this, cx| {
                                        let res = task.await;
                                        let _ = this.update(cx, |app, cx| {
                                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                                if ed.debug.running_node.as_deref()
                                                    == Some(finished_id.as_str())
                                                {
                                                    ed.debug.running_node = None;
                                                }
                                                ed.debug.results.insert(finished_id, res);
                                                cx.notify();
                                            }
                                        });
                                    })
                                    .detach();
                                    cx.notify();
                                }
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
                .children(suggestions.into_iter().take(12).map(|(_, token, vt)| {
                    let vt_key = format!("workflows.value_type.{}", vt.key());
                    theme::chip(format!("{token} · {}", loc.text(&vt_key)), cx)
                }))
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
            Some(res) => {
                let badge_text = if res.ok {
                    if res.simulated {
                        format!(
                            "{} ({})",
                            res.node_id,
                            loc.text("workflows.debug.badge_simulated")
                        )
                    } else {
                        format!("{} ({})", res.node_id, loc.text("workflows.debug.badge_ok"))
                    }
                } else {
                    let err_msg = res
                        .error_code
                        .as_deref()
                        .map(|c| {
                            let key = format!("error.{c}");
                            let t = loc.text(&key);
                            if t == key { c.to_owned() } else { t.to_owned() }
                        })
                        .unwrap_or_default();
                    format!("{} ({err_msg})", res.node_id)
                };
                let preview_text = match res.preview.as_str() {
                    "file_step_completed" => loc.text("workflows.debug.file_completed").to_owned(),
                    "condition_preview" => loc.text("workflows.debug.condition_preview").to_owned(),
                    other => {
                        if !res.ok {
                            let key = format!("error.{other}");
                            let t = loc.text(&key);
                            if t == key {
                                other.to_owned()
                            } else {
                                t.to_owned()
                            }
                        } else {
                            other.to_owned()
                        }
                    }
                };
                v_flex()
                    .gap(px(4.0))
                    .child(theme::chip(badge_text, cx))
                    .child(div().text_xs().text_color(s.muted).child(preview_text))
                    .into_any_element()
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileFormat, FileNodeConfig, FileOp, FileOutputPolicy, ToolPolicy};
    use crate::project::tests::Scratch;
    use core::prelude::v1::test;

    #[test]
    fn test_step_targets_selected_project_b_and_leaves_a_untouched() {
        let dir_a = Scratch::new("dbg-proj-a");
        let dir_b = Scratch::new("dbg-proj-b");
        std::fs::write(dir_a.0.join("note.txt"), "ORIGINAL_A").unwrap();
        std::fs::write(dir_b.0.join("note.txt"), "ORIGINAL_B").unwrap();

        let roots = vec![dir_a.0.clone(), dir_b.0.clone()];
        assert_eq!(select_project_root(None, &roots), None);
        let picked = select_project_root(Some(&dir_b.0), &roots).unwrap();
        assert_eq!(picked, &dir_b.0);

        let mut node = FlowNode::new("write_note", NodeKind::File);
        node.config.file = FileNodeConfig {
            op: FileOp::Write,
            path: "note.txt".into(),
            format: FileFormat::Text,
            content_template: "UPDATED_B".into(),
        };
        node.config.file_output = FileOutputPolicy::AutoWrite;

        let res = debug::run_isolated_node_test(
            &node,
            &NodeTestRequest {
                node_id: "write_note".into(),
                inputs: BTreeMap::new(),
                run_inputs: BTreeMap::new(),
                simulate_external: false,
            },
            picked,
            &ToolPolicy::default(),
            &[],
            &InMemorySecrets::default(),
        );
        assert!(res.ok);
        assert_eq!(
            std::fs::read_to_string(dir_a.0.join("note.txt")).unwrap(),
            "ORIGINAL_A"
        );
        assert_eq!(
            std::fs::read_to_string(dir_b.0.join("note.txt")).unwrap(),
            "UPDATED_B"
        );
    }
}
