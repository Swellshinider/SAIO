//! Keeps the editor's GPUI inputs in sync with the form.

use super::*;
use crate::model::INTERVAL_SECONDS;

// ---- Input Sync Helpers ----------------------------------------------------

/// Where the steppers start from an empty field.
const BUDGET_START_USD: f64 = 10.0;
const CI_TIMEOUT_START_MINUTES: u32 = 30;

fn budget_text(usd: Option<f64>) -> String {
    usd.map(|usd| format!("{usd:.2}")).unwrap_or_default()
}

/// Says on each optional limit of the editor that empty means no limit.
pub(super) fn sync_placeholders(app: &SaioApp, window: &mut Window, cx: &mut App) {
    let text = app.locale.text("common.no_limit");
    let Some(ed) = app.workflows_ui.editing.as_ref() else {
        return;
    };
    let budget = ed.flow_inputs.iter().map(|fi| &fi.budget_usd);
    let step = ed
        .step_inputs
        .iter()
        .flat_map(|si| [&si.timeout, &si.ci_timeout_minutes]);
    for input in budget.chain(step) {
        widgets::placeholder(input, text, window, cx);
    }
}

pub(super) fn ensure_flow_inputs(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let needs = app
        .workflows_ui
        .editing
        .as_ref()
        .is_some_and(|ed| ed.flow_inputs.is_none());
    if !needs {
        return;
    }
    let Some(ed) = app.workflows_ui.editing.as_ref() else {
        return;
    };
    let f = &ed.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let max_concurrency = cx.new(|cx| {
        InputState::new(window, cx).default_value(f.settings.max_concurrency.to_string())
    });
    let max_loops = cx.new(|cx| {
        InputState::new(window, cx).default_value(f.settings.max_rework_loops.to_string())
    });
    let budget_usd =
        cx.new(|cx| InputState::new(window, cx).default_value(budget_text(f.settings.budget_usd)));

    let mut subs = Vec::new();
    subs.push(
        cx.subscribe_in(&name, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(ed) = app.workflows_ui.editing.as_mut()
            {
                ed.form.name = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe_in(&description, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(ed) = app.workflows_ui.editing.as_mut()
            {
                ed.form.description = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    subs.push(cx.subscribe_in(
        &max_concurrency,
        window,
        |app, inp, ev: &InputEvent, window, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            match ev {
                InputEvent::Change => {
                    if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                        ed.form.settings.max_concurrency = v;
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    let raw = inp.read(cx).value().to_string();
                    if let Ok(v) = raw.trim().parse::<u32>() {
                        ed.form.settings.max_concurrency = v;
                    } else {
                        let canonical = ed.form.settings.max_concurrency.to_string();
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            }
        },
    ));
    subs.push(cx.subscribe_in(
        &max_concurrency,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                let next =
                    widgets::step_u32(ed.form.settings.max_concurrency, action, 1, 1..=u32::MAX);
                ed.form.settings.max_concurrency = next;
                inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                cx.notify();
            }
        },
    ));
    subs.push(cx.subscribe_in(
        &max_loops,
        window,
        |app, inp, ev: &InputEvent, window, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            match ev {
                InputEvent::Change => {
                    if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                        ed.form.settings.max_rework_loops = v;
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    let raw = inp.read(cx).value().to_string();
                    if let Ok(v) = raw.trim().parse::<u32>() {
                        ed.form.settings.max_rework_loops = v;
                    } else {
                        let canonical = ed.form.settings.max_rework_loops.to_string();
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            }
        },
    ));
    subs.push(cx.subscribe_in(
        &max_loops,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                let next =
                    widgets::step_u32(ed.form.settings.max_rework_loops, action, 1, 1..=u32::MAX);
                ed.form.settings.max_rework_loops = next;
                inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                cx.notify();
            }
        },
    ));
    subs.push(cx.subscribe_in(
        &budget_usd,
        window,
        |app, inp, ev: &InputEvent, window, cx| {
            if !matches!(ev, InputEvent::Change | InputEvent::Blur) {
                return;
            }
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            let raw = inp.read(cx).value();
            let raw = raw.trim();
            if raw.is_empty() {
                ed.form.settings.budget_usd = None;
            } else if let Ok(v) = raw.parse::<f64>()
                && v.is_finite()
            {
                ed.form.settings.budget_usd = Some(v);
            } else if matches!(ev, InputEvent::Blur) {
                let canonical = budget_text(ed.form.settings.budget_usd);
                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
            }
            cx.notify();
        },
    ));
    subs.push(cx.subscribe_in(
        &budget_usd,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                let next = ed.form.settings.budget_usd.map_or(BUDGET_START_USD, |usd| {
                    widgets::step_f64(usd, action, 1.0, 0.01..=1_000_000.0)
                });
                ed.form.settings.budget_usd = Some(next);
                inp.update(cx, |s, cx| s.set_value(budget_text(Some(next)), window, cx));
                cx.notify();
            }
        },
    ));

    if let Some(ed) = app.workflows_ui.editing.as_mut() {
        ed.flow_inputs = Some(FlowInputs {
            name,
            description,
            max_concurrency,
            max_loops,
            budget_usd,
            _subs: subs,
        });
    }
}

pub(super) fn ensure_step_inputs(
    app: &mut SaioApp,
    node_id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let branch_count = app
        .workflows_ui
        .editing
        .as_ref()
        .and_then(|ed| ed.form.nodes.iter().find(|n| n.node.id == node_id))
        .map_or(0, |nf| nf.node.config.condition.branches.len());
    let already = app
        .workflows_ui
        .editing
        .as_ref()
        .and_then(|ed| ed.step_inputs.as_ref())
        .is_some_and(|si| si.node_id == node_id && si.branch_inputs.len() == branch_count);
    if already {
        return;
    }
    let nf = {
        let Some(ed) = app.workflows_ui.editing.as_ref() else {
            return;
        };
        let Some(nf) = ed.form.nodes.iter().find(|n| n.node.id == node_id) else {
            return;
        };
        nf.clone()
    };

    let id_input = cx.new(|cx| InputState::new(window, cx).default_value(nf.node.id.clone()));
    let min_instances = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.min_instances.to_string())
    });
    let max_instances = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.max_instances.to_string())
    });
    let concurrency_cap = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.concurrency_cap.to_string())
    });
    let timeout_text =
        |value: Option<u32>| value.map(|seconds| seconds.to_string()).unwrap_or_default();
    let timeout = cx
        .new(|cx| InputState::new(window, cx).default_value(timeout_text(nf.node.timeout_seconds)));
    let max_retries = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.on_failure.max_retries.to_string())
    });
    let expiry = cx.new(|cx| InputState::new(window, cx).default_value(nf.expiry.to_string()));
    let ci_poll_seconds = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.config.ci_poll_seconds.to_string())
    });
    let ci_timeout_minutes = cx.new(|cx| {
        InputState::new(window, cx).default_value(timeout_text(nf.node.config.ci_timeout_minutes))
    });
    let picker_interval = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.config.interval_seconds.to_string())
    });
    let commands = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.commands.clone()));
    let options = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.options.clone()));
    let criteria = cx.new(|cx| {
        TextareaState::new(window, cx).default_value(nf.node.config.condition.criteria.clone())
    });
    let mut branch_inputs = Vec::with_capacity(nf.node.config.condition.branches.len());
    for branch in &nf.node.config.condition.branches {
        let label = cx.new(|cx| InputState::new(window, cx).default_value(branch.label.clone()));
        let when = cx.new(|cx| InputState::new(window, cx).default_value(branch.when.clone()));
        branch_inputs.push(BranchInputs { label, when });
    }

    let mut subs = Vec::new();
    // Step ID: validate live on Change, commit rename on Blur / PressEnter (guarded by entity identity).
    subs.push(cx.subscribe_in(
        &id_input,
        window,
        |app, inp, ev: &InputEvent, window, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            let Some(cur_id) = ed
                .step_inputs
                .as_ref()
                .filter(|si| si.id == *inp)
                .map(|si| si.node_id.clone())
            else {
                return;
            };
            let Some(pos) = ed.form.nodes.iter().position(|n| n.node.id == cur_id) else {
                return;
            };
            let typed = inp.read(cx).value().to_string();
            let trimmed = typed.trim();
            let invalid = trimmed.is_empty() || ed.form.id_taken(trimmed, pos);
            match ev {
                InputEvent::Change => {
                    if let Some(si) = ed.step_inputs.as_mut() {
                        si.id_invalid = invalid;
                    }
                    cx.notify();
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    if !invalid && trimmed != cur_id && ed.form.rename_node(pos, trimmed) {
                        let new_id = trimmed.to_owned();
                        ed.renamed(&cur_id, &new_id);
                        if let Some(si) = ed.step_inputs.as_mut() {
                            si.node_id = new_id;
                            si.id_invalid = false;
                        }
                    } else if invalid {
                        inp.update(cx, |s, cx| s.set_value(cur_id.clone(), window, cx));
                        if let Some(si) = ed.step_inputs.as_mut() {
                            si.id_invalid = false;
                        }
                    }
                    cx.notify();
                }
                _ => {}
            }
        },
    ));

    macro_rules! bind_node_u32 {
        ($field:ident, $inp:expr, $step:expr, $range:expr, $get:expr, $set:expr) => {{
            subs.push(
                cx.subscribe_in(&$inp, window, |app, inp, ev: &InputEvent, window, cx| {
                    let Some(ed) = app.workflows_ui.editing.as_mut() else {
                        return;
                    };
                    let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.$field == *inp)
                        .map(|si| si.node_id.clone())
                    else {
                        return;
                    };
                    let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur) else {
                        return;
                    };
                    match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                ($set)(nf, v);
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                ($set)(nf, v);
                            }
                            // The setter may clamp, so the field shows what is kept.
                            let canonical = ($get)(nf).to_string();
                            if raw != canonical {
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                }),
            );
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed
                            .step_inputs
                            .as_ref()
                            .filter(|si| si.$field == *inp)
                            .map(|si| si.node_id.clone())
                        && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        let next = widgets::step_u32(($get)(nf), action, $step, $range);
                        ($set)(nf, next);
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }

    bind_node_u32!(
        min_instances,
        min_instances,
        1,
        1..=32,
        |n: &NodeForm| n.node.spawn.min_instances,
        |n: &mut NodeForm, v| n.node.spawn.min_instances = v
    );
    bind_node_u32!(
        max_instances,
        max_instances,
        1,
        1..=32,
        |n: &NodeForm| n.node.spawn.max_instances,
        |n: &mut NodeForm, v| n.node.spawn.max_instances = v
    );
    bind_node_u32!(
        concurrency_cap,
        concurrency_cap,
        1,
        1..=u32::MAX,
        |n: &NodeForm| n.node.spawn.concurrency_cap,
        |n: &mut NodeForm, v| n.node.spawn.concurrency_cap = v
    );
    // A limit that an empty field turns off.
    macro_rules! bind_node_limit {
        ($inp:ident, $($field:ident).+, $start:expr, $step:expr, $range:expr $(,)?) => {{
            fn limit<'a>(
                app: &'a mut SaioApp,
                input: &Entity<InputState>,
            ) -> Option<&'a mut Option<u32>> {
                let editor = app.workflows_ui.editing.as_mut()?;
                let step = editor.step_inputs.as_ref().filter(|si| si.$inp == *input)?;
                editor
                    .form
                    .nodes
                    .iter_mut()
                    .find(|n| n.node.id == step.node_id)
                    .map(|n| &mut n.node.$($field).+)
            }
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    if !matches!(
                        ev,
                        InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. }
                    ) {
                        return;
                    }
                    let Some(current) = limit(app, inp) else {
                        return;
                    };
                    let raw = inp.read(cx).value();
                    let raw = raw.trim();
                    if raw.is_empty() {
                        *current = None;
                    } else if let Ok(value) = raw.parse::<u32>()
                        && $range.contains(&value)
                    {
                        *current = Some(value);
                    } else if !matches!(ev, InputEvent::Change) {
                        let canonical = timeout_text(*current);
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                    }
                    cx.notify();
                },
            ));
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(current) = limit(app, inp) {
                        let next = current.map_or($start, |value| {
                            widgets::step_u32(value, action, $step, $range)
                        });
                        *current = Some(next);
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }
    bind_node_limit!(
        timeout,
        timeout_seconds,
        FlowNode::DEFAULT_TIMEOUT_SECONDS,
        30,
        1..=86_400
    );
    bind_node_limit!(
        ci_timeout_minutes,
        config.ci_timeout_minutes,
        CI_TIMEOUT_START_MINUTES,
        5,
        1..=1440
    );
    bind_node_u32!(
        max_retries,
        max_retries,
        1,
        0..=10,
        |n: &NodeForm| n.node.on_failure.max_retries,
        |n: &mut NodeForm, v| n.node.on_failure.max_retries = v
    );
    bind_node_u32!(
        expiry,
        expiry,
        1,
        0..=720,
        |n: &NodeForm| n.expiry,
        |n: &mut NodeForm, v| n.expiry = v
    );
    bind_node_u32!(
        ci_poll_seconds,
        ci_poll_seconds,
        5,
        5..=3600,
        |n: &NodeForm| n.node.config.ci_poll_seconds,
        |n: &mut NodeForm, v: u32| n.node.config.ci_poll_seconds = v.clamp(1, 3600)
    );

    bind_node_u32!(
        picker_interval,
        picker_interval,
        10,
        INTERVAL_SECONDS,
        |n: &NodeForm| n.node.config.interval_seconds,
        |n: &mut NodeForm, v: u32| n.node.config.interval_seconds =
            v.clamp(*INTERVAL_SECONDS.start(), *INTERVAL_SECONDS.end())
    );
    let (picker_root, picker_stored, picker_prompt, picker_sub) =
        task_picker_inspector::criteria_input(app, window, cx);
    subs.push(picker_sub);

    subs.push(
        cx.subscribe_in(&commands, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(ed) = app.workflows_ui.editing.as_mut()
                && let Some(cur) = ed
                    .step_inputs
                    .as_ref()
                    .filter(|si| si.commands == *inp)
                    .map(|si| si.node_id.clone())
                && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
            {
                nf.commands = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe_in(&options, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(ed) = app.workflows_ui.editing.as_mut()
                && let Some(cur) = ed
                    .step_inputs
                    .as_ref()
                    .filter(|si| si.options == *inp)
                    .map(|si| si.node_id.clone())
                && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
            {
                nf.options = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe_in(&criteria, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(ed) = app.workflows_ui.editing.as_mut()
                && let Some(cur) = ed
                    .step_inputs
                    .as_ref()
                    .filter(|si| si.criteria == *inp)
                    .map(|si| si.node_id.clone())
                && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
            {
                nf.node.config.condition.criteria = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    for (bi, bi_inputs) in branch_inputs.iter().enumerate() {
        subs.push(cx.subscribe_in(
            &bi_inputs.label,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(ed) = app.workflows_ui.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.branch_inputs.get(bi).is_some_and(|b| b.label == *inp))
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    && let Some(branch) = nf.node.config.condition.branches.get_mut(bi)
                {
                    branch.label = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &bi_inputs.when,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(ed) = app.workflows_ui.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.branch_inputs.get(bi).is_some_and(|b| b.when == *inp))
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    && let Some(branch) = nf.node.config.condition.branches.get_mut(bi)
                {
                    branch.when = inp.read(cx).value().trim().to_owned();
                    cx.notify();
                }
            },
        ));
    }
    let node_cfg = node_inspector::create_node_config_inputs(&nf, window, &mut subs, cx);
    if let Some(ed) = app.workflows_ui.editing.as_mut() {
        ed.step_inputs = Some(StepInputs {
            node_id: nf.node.id,
            id: id_input,
            id_invalid: false,
            min_instances,
            max_instances,
            concurrency_cap,
            timeout,
            max_retries,
            expiry,
            ci_poll_seconds,
            ci_timeout_minutes,
            picker_interval,
            picker_root,
            picker_prompt,
            picker_stored,
            commands,
            options,
            criteria,
            branch_inputs,
            raw_expr: false,
            node_cfg,
            _subs: subs,
        });
    }
}
