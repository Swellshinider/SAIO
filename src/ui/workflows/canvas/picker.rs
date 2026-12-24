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
    query_input: &Entity<InputState>,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let dark = cx.theme().is_dark();
    let query = query_input.read(cx).value().to_string();
    let groups = catalog::filter_catalog(&query, loc);
    let mut item_idx: usize = 0;

    let mut list = v_flex().w_full().gap(px(4.0));
    let mut any_match = false;

    for group in groups {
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
        for kind in group.kinds {
            let accent = shapes::kind_accent(kind, dark);
            let icon = shapes::node_icon(kind, None);
            let label = loc
                .text(&format!("workflows.kind.{}", kind.key()))
                .to_owned();
            let id_key = item_idx;
            item_idx += 1;
            list = list.child(picker_row(
                id_key,
                icon,
                accent,
                label,
                loc.text(&catalog::about_key(kind)).to_owned(),
                kind,
                dark,
                s,
                cx,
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
        .top(px(44.0))
        .left(px(12.0))
        .w(px(320.0))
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
    about: String,
    kind: NodeKind,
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
                let id = ed.form.add_node_localized(kind, None, at, loc);
                ed.selected.only(Some(id));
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
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.text)
                        .child(label),
                )
                .child(div().text_xs().text_color(s.muted).child(about)),
        )
        .into_any_element()
}
