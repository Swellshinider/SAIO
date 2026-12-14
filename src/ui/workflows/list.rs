//! The grid of workflow cards.

use super::*;
use crate::theme::px;

// ---- List ------------------------------------------------------------------

pub(super) fn render_list(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let (flows_res, agents_res) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return div().into_any_element();
        };
        (
            ws.store.flows(),
            ws.store.agents().map_err(|e| error_text(loc, &e)),
        )
    };

    let r_guided = root.to_path_buf();
    let r_new = root.to_path_buf();
    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("workflows-new-guided")
                .secondary()
                .small()
                .icon(theme::icon::WORKFLOW)
                .label(loc.text("workflows.new_guided").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_guided) {
                        let loc = app.locale;
                        let agents = match &app.projects[i].mode {
                            Mode::Project(ws) => ws.store.agents().unwrap_or_default(),
                            _ => Vec::new(),
                        };
                        app.projects[i].screens.workflows.editing =
                            Some(Editing::guided_template(&agents, loc));
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("workflows-new")
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.new").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_new) {
                        app.projects[i].screens.workflows.open_new();
                        cx.notify();
                    }
                })),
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
            let agents_ok = agents_res.as_deref().ok();
            let avail = theme::viewport_width(window, cx);
            let cols = theme::grid_columns((avail - 320.0).max(340.0), 340.0, 14.0);
            for chunk in flows.chunks(cols) {
                let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                for flow in chunk {
                    let is_guided =
                        agents_ok.is_some_and(|agents| guide::guided_stages(flow, agents).is_ok());
                    let badge = agents_ok.map(|agents| {
                        let issues = flow::validate(&FlowInput::from_definition(flow), agents);
                        let (tone, key) = status_of(&issues);
                        theme::badge(tone, loc.text(key).to_owned(), cx)
                    });
                    let mut summary =
                        format!("{} {}", loc.text("workflows.steps"), flow.nodes.len());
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
                                        Some(a) => loc.format(
                                            "workflows.profile_disabled",
                                            &[("name", &a.name)],
                                        ),
                                        None => loc.text("workflows.agent_missing").to_owned(),
                                    };
                                    theme::chip(name, cx)
                                }))
                                .into_any_element()
                        }
                    });
                    let updated =
                        loc.format("workflows.updated", &[("date", &date(&flow.updated_at))]);
                    let flow_edit = flow.clone();
                    let flow_dup = flow.clone();
                    let r_edit = root.to_path_buf();
                    let r_dup = root.to_path_buf();

                    row = row.child(
                        theme::card(cx)
                            .flex_1()
                            .min_w_0()
                            .gap(px(10.0))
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
                                            .child(theme::mono_chip(
                                                format!("v{}", flow.version),
                                                cx,
                                            ))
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
                                            .when(is_guided, |r| {
                                                r.child(theme::tone_chip(
                                                    Tone::Info,
                                                    loc.text("workflows.guided.badge").to_owned(),
                                                    cx,
                                                ))
                                            })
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
                                    .pt(px(4.0))
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_xs().text_color(s.muted).child(updated))
                                    .child(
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
                                                    if let Some(i) = app.entry_index(&r_dup) {
                                                        let loc = app.locale;
                                                        app.projects[i].screens.workflows.editing =
                                                            Some(duplicate(&flow_dup, loc));
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "wf-edit-{}",
                                                    flow.id
                                                )))
                                                .secondary()
                                                .xsmall()
                                                .label(loc.text("common.edit").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    if let Some(i) = app.entry_index(&r_edit) {
                                                        app.projects[i].screens.workflows.editing =
                                                            Some(Editing::from_definition(
                                                                &flow_edit,
                                                            ));
                                                        cx.notify();
                                                    }
                                                })),
                                            ),
                                    ),
                            ),
                    );
                }
                for _ in chunk.len()..cols {
                    row = row.child(div().flex_1());
                }
                wrap = wrap.child(row);
            }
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
