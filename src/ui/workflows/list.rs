//! The grid of workflow cards.

use super::*;
use crate::theme::px;

// ---- List ------------------------------------------------------------------

pub(super) fn render_list(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let danger = theme::tone_colors(Tone::Danger, cx).fg;
    let flows_res = app.flows();
    let agents_res = app.agents().map_err(|e| error_text(loc, &e));

    let h_new = cx.entity().clone();
    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("workflows-new")
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.new").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    let h_blank = h_new.clone();
                    let h_pbr = h_new.clone();
                    let h_route = h_new.clone();
                    let h_auto = h_new.clone();
                    menu.item(
                        PopupMenuItem::new(loc.text("workflows.template.blank").to_owned())
                            .on_click(move |_, _, cx| {
                                h_blank.update(cx, |app, cx| {
                                    app.workflows_ui.open_new();
                                    cx.notify();
                                });
                            }),
                    )
                    .separator()
                    .label(loc.text("workflows.template.header").to_owned())
                    .item(
                        PopupMenuItem::new(
                            loc.text("workflows.template.plan_build_review").to_owned(),
                        )
                        .on_click(move |_, _, cx| {
                            h_pbr.update(cx, |app, cx| {
                                let agents = app.agents().unwrap_or_default();
                                let tpl = crate::defaults::template_plan_build_review(&agents);
                                app.workflows_ui.open_template(tpl);
                                cx.notify();
                            });
                        }),
                    )
                    .item(
                        PopupMenuItem::new(
                            loc.text("workflows.template.conditional_routing")
                                .to_owned(),
                        )
                        .on_click(move |_, _, cx| {
                            h_route.update(cx, |app, cx| {
                                let agents = app.agents().unwrap_or_default();
                                let tpl = crate::defaults::template_conditional_routing(&agents);
                                app.workflows_ui.open_template(tpl);
                                cx.notify();
                            });
                        }),
                    )
                    .item(
                        PopupMenuItem::new(
                            loc.text("workflows.template.autonomous_pr_ci").to_owned(),
                        )
                        .on_click(move |_, _, cx| {
                            h_auto.update(cx, |app, cx| {
                                let agents = app.agents().unwrap_or_default();
                                let tpl = crate::defaults::template_autonomous_pr_ci(&agents);
                                app.workflows_ui.open_template(tpl);
                                cx.notify();
                            });
                        }),
                    )
                }),
        )
        .into_any_element();

    let body: AnyElement = match flows_res {
        Err(err) => theme::notice(Tone::Danger, error_text(loc, &err), cx).into_any_element(),
        Ok(flows) if flows.is_empty() => theme::empty_state(
            theme::icon::WORKFLOW,
            loc.text("workflows.title").to_owned(),
            loc.text("workflows.empty").to_owned(),
            None,
            cx,
        )
        .into_any_element(),
        Ok(flows) => {
            let mut wrap = v_flex().w_full().gap(px(theme::SECTION_GAP));
            if let Err(err_text) = &agents_res {
                wrap = wrap.child(theme::notice(Tone::Danger, err_text.clone(), cx));
            }
            let active_policy = app
                .current()
                .and_then(|entry| entry.cached_tool_policy.as_ref());
            let agents_ok = agents_res.as_deref().ok();
            let avail = theme::viewport_width(window, cx);
            let cols = theme::grid_columns((avail - 320.0).max(340.0), 340.0, 14.0);
            let mut grid = div().w_full().grid().grid_cols(cols as u16).gap(px(14.0));
            for flow in &flows {
                let badge = agents_ok.map(|agents| {
                    let issues = flow::validate_with_policy(
                        &FlowInput::from_definition(flow),
                        agents,
                        active_policy,
                    );
                    let (tone, key) = status_of(&issues);
                    theme::badge(tone, loc.text(key).to_owned(), cx)
                });
                let mut summary = format!("{} {}", loc.text("workflows.steps"), flow.nodes.len());
                let ch = chain(&flow.nodes);
                if !ch.is_empty() {
                    summary = format!("{summary} \u{b7} {ch}");
                }
                let agent_chips = agents_ok.map(|agents| {
                    let mut used: Vec<&str> = Vec::new();
                    for id in flow.nodes.iter().filter_map(|n| n.profile_id.as_deref()) {
                        if !used.contains(&id) {
                            used.push(id);
                        }
                    }
                    if used.is_empty() {
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(loc.text("workflows.no_agents").to_owned())
                            .into_any_element()
                    } else {
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(used.into_iter().map(|id| {
                                let name = match agents.iter().find(|a| a.id == id) {
                                    Some(a) if a.enabled => a.name.clone(),
                                    Some(a) => loc
                                        .format("workflows.profile_disabled", &[("name", &a.name)]),
                                    None => loc.text("workflows.agent_missing").to_owned(),
                                };
                                theme::chip(name, cx)
                            }))
                            .into_any_element()
                    }
                });
                let updated = loc.format("workflows.updated", &[("date", &date(&flow.updated_at))]);
                let flow_edit = flow.clone();
                let flow_dup = flow.clone();
                let (hover_id, delete_id, delete_name) =
                    (flow.id.clone(), flow.id.clone(), flow.name.clone());
                let hovered = app.workflows_ui.hovered_flow.as_deref() == Some(flow.id.as_str());
                let selector = format!("wf-card-{}", flow.name.to_lowercase());

                grid = grid.child(
                    theme::card(cx)
                        .id(SharedString::from(format!("wf-card-{}", flow.id)))
                        .debug_selector(move || selector.clone())
                        .w_full()
                        .min_w_0()
                        .gap(px(10.0))
                        .hover(|st| st.bg(s.elevated).border_color(s.border_strong))
                        .cursor_pointer()
                        .on_hover(cx.listener(move |app, over: &bool, _, cx| {
                            let current = app.workflows_ui.hovered_flow.as_ref();
                            if *over && current != Some(&hover_id) {
                                app.workflows_ui.hovered_flow = Some(hover_id.clone());
                                cx.notify();
                            } else if !*over && current == Some(&hover_id) {
                                app.workflows_ui.hovered_flow = None;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.workflows_ui.editing = Some(Editing::from_definition(&flow_edit));
                            cx.notify();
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
                                        .child(theme::mono_chip(format!("v{}", flow.version), cx))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(15.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .truncate()
                                                .child(flow.name.clone()),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_shrink_0()
                                        .when_some(badge, |r, b| r.child(b)),
                                ),
                        )
                        .when(!flow.description.is_empty(), |card| {
                            card.child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .truncate()
                                    .child(flow.description.clone()),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .truncate()
                                .child(summary),
                        )
                        .when_some(agent_chips, |card, chips| card.child(chips))
                        .child(
                            h_flex()
                                .w_full()
                                .h(px(24.0))
                                .items_center()
                                .justify_between()
                                .child(div().text_xs().text_color(s.muted).child(updated))
                                .when(hovered, |row| {
                                    row.child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "wf-dup-{}",
                                                    flow.id
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label(loc.text("workflows.duplicate").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let loc = app.locale;
                                                    app.workflows_ui.editing =
                                                        Some(duplicate(&flow_dup, loc));
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "wf-delete-{}",
                                                    flow.id
                                                )))
                                                .debug_selector(|| "wf-card-delete".into())
                                                .ghost()
                                                .xsmall()
                                                .icon(
                                                    Icon::new(theme::icon::TRASH)
                                                        .text_color(danger),
                                                )
                                                .tooltip(loc.text("common.delete").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let in_use =
                                                        editor::workflow_in_use(app, &delete_id);
                                                    app.workflows_ui.confirm_delete = Some((
                                                        delete_id.clone(),
                                                        delete_name.clone(),
                                                        in_use,
                                                    ));
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                }),
                        ),
                );
            }
            wrap = wrap.child(grid);
            wrap.into_any_element()
        }
    };

    theme::page(
        loc.text("workflows.title").to_owned(),
        None,
        Some(header_actions),
        body,
        cx,
    )
    .into_any_element()
}
