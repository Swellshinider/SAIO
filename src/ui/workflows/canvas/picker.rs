//! Floating searchable "+ Add step" catalog popover anchored below the canvas toolbar.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;

use super::shapes::{self, with_alpha};
use super::*;
use crate::theme::px;
use crate::ui::workflows::catalog;

pub(super) fn set_picker_open(
    ed: &mut crate::ui::workflows::Editing,
    open: bool,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    ed.canvas.picker_open = open;
    if !open && let Some(q) = &ed.canvas.picker_query {
        q.update(cx, |inp, cx| inp.set_value("", window, cx));
    }
}

pub(super) fn ensure_picker_input(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Option<Entity<InputState>> {
    let loc = app.locale;
    let needs = app.workflows_ui.editing.as_ref().is_some_and(|ed| {
        ed.canvas.picker_open
            && (ed.canvas.picker_query.is_none() || ed.canvas.picker_locale != Some(loc))
    });
    if needs {
        let placeholder = loc.text("workflows.catalog.search_placeholder").to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        if let Some(ed) = app.workflows_ui.editing.as_mut() {
            ed.canvas.picker_query = Some(input.clone());
            ed.canvas.picker_locale = Some(loc);
            ed.canvas.picker_sub = Some(sub);
        }
        return Some(input);
    }
    app.workflows_ui
        .editing
        .as_ref()
        .and_then(|ed| ed.canvas.picker_query.clone())
}

pub(super) fn render_picker(
    app: &SaioApp,
    agents: &[AgentProfile],
    query_input: &Entity<InputState>,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let dark = cx.theme().is_dark();
    let query = query_input.read(cx).value().to_string();
    let needle = query.trim().to_ascii_lowercase();

    let matching_agents: Vec<&AgentProfile> = agents
        .iter()
        .filter(|a| a.enabled)
        .filter(|a| {
            needle.is_empty()
                || a.name.to_ascii_lowercase().contains(&needle)
                || a.role.to_ascii_lowercase().contains(&needle)
        })
        .collect();
    let show_no_profile = needle.is_empty()
        || loc
            .text("workflows.canvas.no_profile")
            .to_ascii_lowercase()
            .contains(&needle)
        || loc
            .text("workflows.kind.agent")
            .to_ascii_lowercase()
            .contains(&needle);

    let groups = catalog::filter_catalog(&query, loc);
    let mut item_idx: usize = 0;

    let mut list = v_flex().w_full().gap(px(4.0));
    let mut any_match = false;

    if !matching_agents.is_empty() || show_no_profile {
        any_match = true;
        list = list.child(
            div()
                .px(px(8.0))
                .pt(px(4.0))
                .pb(px(2.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.muted)
                .child(loc.text("workflows.add_group.agents").to_owned()),
        );
        for agent in matching_agents {
            let accent = shapes::agent_role_accent(Some(agent), dark);
            let icon = shapes::node_icon(NodeKind::Agent, Some(agent));
            let label = loc.format("workflows.canvas.add_agent", &[("name", &agent.name)]);
            let role_chip = agent.role.clone();
            let pid = Some(agent.id.clone());
            let id_key = item_idx;
            item_idx += 1;
            list = list.child(picker_row(
                id_key,
                icon,
                accent,
                label,
                Some(role_chip),
                NodeKind::Agent,
                pid,
                dark,
                s,
                cx,
            ));
        }
        if show_no_profile {
            let accent = shapes::kind_accent(NodeKind::Agent, dark);
            let icon = shapes::node_icon(NodeKind::Agent, None);
            let label = loc.text("workflows.canvas.no_profile").to_owned();
            let id_key = item_idx;
            item_idx += 1;
            list = list.child(picker_row(
                id_key,
                icon,
                accent,
                label,
                None,
                NodeKind::Agent,
                None,
                dark,
                s,
                cx,
            ));
        }
    }

    for group in groups {
        let kinds: Vec<NodeKind> = group
            .kinds
            .into_iter()
            .filter(|k| !matches!(k, NodeKind::Agent | NodeKind::OrchestratorDecision))
            .collect();
        if kinds.is_empty() {
            continue;
        }
        any_match = true;
        list = list.child(
            div()
                .px(px(8.0))
                .pt(px(8.0))
                .pb(px(2.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.muted)
                .child(loc.text(group.title_key).to_owned()),
        );
        for kind in kinds {
            let accent = shapes::kind_accent(kind, dark);
            let icon = shapes::node_icon(kind, None);
            let label = loc.text(&catalog::display_label_key(kind)).to_owned();
            let id_key = item_idx;
            item_idx += 1;
            list = list.child(picker_row(
                id_key, icon, accent, label, None, kind, None, dark, s, cx,
            ));
        }
    }

    if !any_match {
        list = list.child(
            div()
                .px(px(8.0))
                .py(px(16.0))
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.catalog.empty").to_owned()),
        );
    }

    v_flex()
        .id("wf-catalog-picker")
        .debug_selector(|| "wf-catalog-picker".into())
        .absolute()
        .top(px(54.0))
        .left(px(12.0))
        .w(px(292.0))
        .max_h(px(420.0))
        .p(px(8.0))
        .gap(px(8.0))
        .rounded(px(10.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border_strong)
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Input::new(query_input).small())
        .child(
            div()
                .flex_1()
                .min_h_0()
                .max_h(px(340.0))
                .overflow_y_scrollbar()
                .child(list),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn picker_row(
    idx: usize,
    icon: gpui_kit::assets::IconName,
    accent: Hsla,
    label: String,
    subtitle: Option<String>,
    kind: NodeKind,
    profile: Option<String>,
    dark: bool,
    s: theme::SurfacePalette,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let accent_fg = shapes::accent_text_color(accent, s.text, dark);
    let well_bg = with_alpha(accent, if dark { 0.22 } else { 0.14 });
    let well_border = with_alpha(accent, if dark { 0.42 } else { 0.30 });
    h_flex()
        .id(("wf-picker-item", idx))
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .gap(px(8.0))
        .items_center()
        .cursor_pointer()
        .hover(|st| st.bg(s.hover))
        .on_click(cx.listener(move |app, _, window, cx| {
            let loc = app.locale;
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                let center = ed.canvas.viewport_center_scene();
                let sz = shapes::node_size(kind);
                let existing = card_rects(&ed.form);
                let at = place_new_node(&existing, center, sz);
                let id = ed.form.add_node_localized(kind, profile.clone(), at, loc);
                ed.selected = Some(id);
                ed.canvas.edge = None;
                set_picker_open(ed, false, window, cx);
                ed.step_inputs = None;
                cx.notify();
            }
        }))
        .child(
            div()
                .size(px(24.0))
                .rounded(px(6.0))
                .bg(well_bg)
                .border_1()
                .border_color(well_border)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(Icon::new(icon).xsmall().text_color(accent_fg)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.text)
                .truncate()
                .child(label),
        )
        .when_some(subtitle, |row, sub| {
            row.child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(well_bg)
                    .text_size(px(10.0))
                    .text_color(accent_fg)
                    .flex_shrink_0()
                    .child(sub),
            )
        })
        .into_any_element()
}
