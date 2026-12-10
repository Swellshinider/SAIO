//! Keeps the editor's GPUI inputs in sync with the form.

use super::*;

// ---- Input Sync Helpers ----------------------------------------------------

pub(super) fn ensure_flow_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    let needs = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .is_some_and(|ed| ed.flow_inputs.is_none());
    if !needs {
        return;
    }
    let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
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
    let budget_usd = cx.new(|cx| {
        InputState::new(window, cx).default_value(format!("{:.2}", f.settings.budget_usd))
    });

    let mut subs = Vec::new();
    {
        let r = root.to_path_buf();
        subs.push(
            cx.subscribe_in(&name, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.name = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &description,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.description = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_concurrency,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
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
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_concurrency,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next = widgets::step_u32(
                        ed.form.settings.max_concurrency,
                        action,
                        1,
                        1..=u32::MAX,
                    );
                    ed.form.settings.max_concurrency = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_loops,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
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
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_loops,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next = widgets::step_u32(
                        ed.form.settings.max_rework_loops,
                        action,
                        1,
                        1..=u32::MAX,
                    );
                    ed.form.settings.max_rework_loops = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &budget_usd,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<f64>()
                            && v.is_finite()
                        {
                            ed.form.settings.budget_usd = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<f64>()
                            && v.is_finite()
                        {
                            ed.form.settings.budget_usd = v;
                        } else {
                            let canonical = format!("{:.2}", ed.form.settings.budget_usd);
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root;
        subs.push(cx.subscribe_in(
            &budget_usd,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next = widgets::step_f64(
                        ed.form.settings.budget_usd,
                        action,
                        1.0,
                        0.01..=1_000_000.0,
                    );
                    ed.form.settings.budget_usd = next;
                    inp.update(cx, |s, cx| s.set_value(format!("{next:.2}"), window, cx));
                    cx.notify();
                }
            },
        ));
    }

    if let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() {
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
    index: usize,
    node_id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    let already = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .and_then(|ed| ed.step_inputs.as_ref())
        .is_some_and(|si| si.node_id == node_id);
    if already {
        return;
    }
    let nf = {
        let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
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
    let timeout =
        cx.new(|cx| InputState::new(window, cx).default_value(nf.node.timeout_seconds.to_string()));
    let max_retries = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.on_failure.max_retries.to_string())
    });
    let expiry = cx.new(|cx| InputState::new(window, cx).default_value(nf.expiry.to_string()));
    let commands = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.commands.clone()));
    let options = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.options.clone()));
    let brief_placeholder = app.locale.text("workflows.brief_placeholder").to_owned();
    let brief = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder(brief_placeholder)
            .default_value(nf.brief.clone())
    });

    let mut subs = Vec::new();
    // Step ID: validate live on Change, commit rename on Blur / PressEnter (guarded by entity identity).
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &id_input,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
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
    }

    macro_rules! bind_node_u32 {
        ($field:ident, $inp:expr, $step:expr, $range:expr, $get:expr, $set:expr) => {{
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    let Some(i) = app.entry_index(&r) else {
                        return;
                    };
                    let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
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
                            } else {
                                let canonical = ($get)(nf).to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                },
            ));
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(i) = app.entry_index(&r)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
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
    bind_node_u32!(
        timeout,
        timeout,
        30,
        1..=86_400,
        |n: &NodeForm| n.node.timeout_seconds,
        |n: &mut NodeForm, v| n.node.timeout_seconds = v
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

    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &commands,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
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
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(
            cx.subscribe_in(&options, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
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
    }
    {
        let r = root;
        subs.push(
            cx.subscribe_in(&brief, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.brief == *inp)
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    nf.brief = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }

    if let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() {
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
            commands,
            options,
            brief,
            _subs: subs,
        });
    }
}
