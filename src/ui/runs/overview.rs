//! The overview tab of a run.

use super::*;
use crate::theme::px;

// ---- Tab 1: Overview -------------------------------------------------------

fn pct(used: f64, limit: f64) -> f32 {
    if limit <= 0.0 {
        return 0.0;
    }
    ((used / limit) * 100.0).clamp(0.0, 100.0) as f32
}

fn bar_color(percent: f32, cx: &App) -> Hsla {
    if percent >= 100.0 {
        theme::tone_colors(Tone::Danger, cx).fg
    } else if percent >= 80.0 {
        theme::tone_colors(Tone::Warning, cx).fg
    } else {
        theme::surfaces(cx).accent
    }
}

/// Extend, retry and skip for a stopped step. `retry` is off where another control offers it.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_step_actions(
    app: &SaioApp,
    index: usize,
    run: &Run,
    node: &NodeState,
    root: &Path,
    locale: Locale,
    retry: bool,
    cx: &mut Context<SaioApp>,
) -> Option<Div> {
    let shown = can_extend(run, &node.node_id)
        || (retry && can_retry(run, &node.node_id))
        || can_skip(run, &node.node_id);
    if !shown {
        return None;
    }
    let mut actions_row = h_flex().w_full().flex_wrap().items_center().gap(px(6.0));

    if can_extend(run, &node.node_id) {
        let ext_key = (run.id.clone(), node.node_id.clone());
        let by = app.projects[index]
            .screens
            .runs
            .extend
            .get(&ext_key)
            .copied()
            .unwrap_or(EXTEND_BY);
        if let Some((input_entity, _)) =
            app.projects[index].screens.runs.extend_inputs.get(&ext_key)
        {
            actions_row = actions_row.child(
                div()
                    .w(px(72.0))
                    .child(NumberInput::new(input_entity).xsmall()),
            );
        }
        let hint = locale.format("runs.action.extend_hint", &[("n", &by.to_string())]);
        let root_ext = root.to_path_buf();
        let run_id_ext = run.id.clone();
        let node_id_ext = node.node_id.clone();
        actions_row = actions_row.child(
            Button::new(ElementId::Name(format!("extend-{}", node.node_id).into()))
                .debug_selector({
                    let id = format!("step-extend-{}", node.node_id);
                    move || id
                })
                .secondary()
                .xsmall()
                .tooltip(hint)
                .label(locale.text("runs.action.extend").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let amount = app
                        .entry_index(&root_ext)
                        .and_then(|idx| {
                            app.projects[idx]
                                .screens
                                .runs
                                .extend
                                .get(&(run_id_ext.clone(), node_id_ext.clone()))
                                .copied()
                        })
                        .unwrap_or(EXTEND_BY)
                        .clamp(1, MAX_LIMIT_EXTENSION);
                    dispatch_act(
                        app,
                        &root_ext,
                        Act::Send(Command::ExtendLimit {
                            run: run_id_ext.clone(),
                            node: node_id_ext.clone(),
                            by: amount,
                        }),
                        cx,
                    );
                })),
        );
    }

    if retry && can_retry(run, &node.node_id) {
        let root_retry = root.to_path_buf();
        let run_id_retry = run.id.clone();
        let node_id_retry = node.node_id.clone();
        let conflicted = node.conflict.is_some();
        actions_row = actions_row.child(
            Button::new(ElementId::Name(format!("retry-{}", node.node_id).into()))
                .debug_selector({
                    let id = format!("step-retry-{}", node.node_id);
                    move || id
                })
                .secondary()
                .xsmall()
                .icon(theme::icon::REFRESH)
                .label(locale.text("runs.action.retry").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let (run, node) = (run_id_retry.clone(), node_id_retry.clone());
                    let act = if conflicted {
                        Act::AskDrop(run, node, false)
                    } else {
                        Act::Send(Command::Retry { run, node })
                    };
                    dispatch_act(app, &root_retry, act, cx);
                })),
        );
    }

    if can_skip(run, &node.node_id) {
        let root_skip = root.to_path_buf();
        let run_id_skip = run.id.clone();
        let node_id_skip = node.node_id.clone();
        let conflicted = node.conflict.is_some();
        actions_row = actions_row.child(
            Button::new(ElementId::Name(format!("skip-{}", node.node_id).into()))
                .debug_selector({
                    let id = format!("step-skip-{}", node.node_id);
                    move || id
                })
                .ghost()
                .xsmall()
                .label(locale.text("runs.action.skip").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let (run, node) = (run_id_skip.clone(), node_id_skip.clone());
                    let act = if conflicted {
                        Act::AskDrop(run, node, true)
                    } else {
                        Act::Send(Command::Skip { run, node })
                    };
                    dispatch_act(app, &root_skip, act, cx);
                })),
        );
    }

    Some(actions_row)
}

pub(super) fn render_overview(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    let s = theme::surfaces(cx);

    // 1. Steps list (compact vertical rows built to fit the inspector).
    let mut steps_list = v_flex()
        .w_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .overflow_hidden();

    for (row_idx, node) in run.nodes.iter().enumerate() {
        let flow_node = run.flow_node(&node.node_id);
        let picked = data.node.as_deref() == Some(node.node_id.as_str());
        let kind = lookup(
            locale,
            "workflows.kind",
            flow_node.map_or("", |n| n.kind.key()),
        );
        let status_label = lookup(locale, "runs.node_status", node_status_key(node.status));
        let retries = flow_node
            .filter(|n| n.on_failure.action == FailureAction::Retry)
            .map(|n| n.on_failure.max_retries);
        let attempts = match retries {
            Some(max) => locale.format(
                "runs.nodes.attempts_of",
                &[
                    ("used", &node.attempts.to_string()),
                    ("max", &max.to_string()),
                ],
            ),
            None => node.attempts.to_string(),
        };
        let mut meta_parts = vec![kind];
        if node.attempts > 0 || retries.is_some() {
            meta_parts.push(format!(
                "{}: {attempts}",
                locale.text("runs.nodes.attempts")
            ));
        }
        if node.instances > 0 {
            meta_parts.push(format!(
                "{}: {}/{}",
                locale.text("runs.nodes.instances"),
                node.finished,
                node.instances
            ));
        }
        let failure_text = node
            .failure
            .as_deref()
            .map(|code| super::conflict::failure_text(locale, node, code));

        let root_pick = root.to_path_buf();
        let node_id_pick = node.node_id.clone();

        let indicator: AnyElement = if node.status == NodeStatus::Running {
            Spinner::new().xsmall().into_any_element()
        } else {
            theme::status_dot(node_tone(node.status), cx).into_any_element()
        };

        steps_list = steps_list.child(
            v_flex()
                .id(ElementId::Name(
                    format!("pick-node-{}", node.node_id).into(),
                ))
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .gap(px(4.0))
                .when(row_idx > 0, |el| el.border_t_1().border_color(s.border))
                .bg(if picked { s.active_row } else { s.surface })
                .hover(|st| st.bg(if picked { s.active_row } else { s.hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_pick, Act::Node(node_id_pick.clone()), cx);
                }))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(indicator)
                                .child(
                                    div()
                                        .min_w_0()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(node.node_id.clone()),
                                ),
                        )
                        .child(theme::tone_chip(node_tone(node.status), status_label, cx)),
                )
                .child(
                    div()
                        .pl(px(16.0))
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(meta_parts.join(" · ")),
                )
                .when_some(failure_text, |col, fail| {
                    col.child(
                        div()
                            .pl(px(16.0))
                            .text_xs()
                            .text_color(theme::tone_colors(Tone::Danger, cx).fg)
                            .child(fail),
                    )
                }),
        );
    }

    let steps_section = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("runs.nodes.title").to_owned()),
        )
        .child(steps_list);

    // 2. Dynamic steps summary.
    let dyn_steps = build_dynamic_steps(locale, run);
    let dyn_section = (!dyn_steps.is_empty()).then(|| {
        let mut body = v_flex().w_full().gap(px(8.0));
        for step in dyn_steps {
            let mut block = v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(4.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(step.node_id),
                );
            if let Some(dec) = step.decision {
                block = block.child(div().text_xs().text_color(s.secondary).child(dec));
            }
            if let Some(header) = step.items_header {
                block = block.child(div().text_xs().text_color(s.secondary).child(header));
                for item in step.items {
                    block =
                        block.child(div().pl(px(10.0)).text_xs().text_color(s.text).child(item));
                }
                if let Some(more) = step.more_items {
                    block =
                        block.child(div().pl(px(10.0)).text_xs().text_color(s.muted).child(more));
                }
            }
            if let Some(skipped) = step.skipped {
                block = block.child(div().text_xs().text_color(s.muted).child(skipped));
            }
            body = body.child(block);
        }
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(s.muted)
                    .child(locale.text("runs.dynamic.title").to_owned()),
            )
            .child(body)
    });

    // 3. Totals & budget progress bars (compact 2-column grid for the inspector).
    let (totals, budget) = (&run.totals, &run.budget);
    // Without a limit a metric shows its usage alone, with no share of anything.
    let of = |used: String, limit: Option<String>| match limit {
        Some(limit) => locale.format("runs.totals.of", &[("used", &used), ("limit", &limit)]),
        None => used,
    };
    let share = |used: f64, limit: Option<f64>| limit.map(|limit| pct(used, limit));
    let limit_usd = run.cost_limit();
    let runtime_limit = budget.max_runtime_minutes.map(|m| u64::from(m) * 60);
    let metrics = [
        (
            "cost",
            locale.text("runs.totals.cost"),
            if totals.cost_usd == 0.0 && run.cost_unreported() {
                run_cost(locale, 0.0, true)
            } else {
                of(money(totals.cost_usd), limit_usd.map(money))
            },
            share(totals.cost_usd, limit_usd),
        ),
        (
            "tokens",
            locale.text("runs.totals.tokens"),
            of(
                totals.tokens.to_string(),
                budget.max_total_tokens.map(|max| max.to_string()),
            ),
            share(
                totals.tokens as f64,
                budget.max_total_tokens.map(|max| max as f64),
            ),
        ),
        (
            "agent-runs",
            locale.text("runs.totals.agent_runs"),
            of(
                totals.agent_runs.to_string(),
                budget.max_agent_runs.map(|max| max.to_string()),
            ),
            share(
                f64::from(totals.agent_runs),
                budget.max_agent_runs.map(f64::from),
            ),
        ),
        (
            "runtime",
            locale.text("runs.totals.runtime"),
            of(
                duration(totals.runtime_seconds),
                runtime_limit.map(duration),
            ),
            share(
                totals.runtime_seconds as f64,
                runtime_limit.map(|max| max as f64),
            ),
        ),
    ];

    let metric_card = |id: &str, label: &str, value: String, percent: Option<f32>| {
        v_flex()
            .flex_1()
            .min_w(px(120.0))
            .p(px(10.0))
            .gap(px(6.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .truncate()
                    .child(value),
            )
            .when_some(percent, |card, percent| {
                card.child(
                    Progress::new(ElementId::Name(format!("metric-{id}").into()))
                        .value(percent)
                        .color(bar_color(percent, cx)),
                )
            })
    };

    let totals_section = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("runs.totals.title").to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(8.0))
                        .child(metric_card(
                            metrics[0].0,
                            metrics[0].1,
                            metrics[0].2.clone(),
                            metrics[0].3,
                        ))
                        .child(metric_card(
                            metrics[1].0,
                            metrics[1].1,
                            metrics[1].2.clone(),
                            metrics[1].3,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(8.0))
                        .child(metric_card(
                            metrics[2].0,
                            metrics[2].1,
                            metrics[2].2.clone(),
                            metrics[2].3,
                        ))
                        .child(metric_card(
                            metrics[3].0,
                            metrics[3].1,
                            metrics[3].2.clone(),
                            metrics[3].3,
                        )),
                ),
        )
        .when(run.cost_unreported(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("runs.totals.unreported").to_owned()),
            )
        });

    v_flex()
        .w_full()
        .gap(px(18.0))
        .pb(px(16.0))
        .child(steps_section)
        .when_some(dyn_section, |this, sec| this.child(sec))
        .child(totals_section)
        .into_any_element()
}
