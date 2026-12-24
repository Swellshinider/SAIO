//! Interactive transparent content overlays, semantic icons, role badges,
//! and shape-aligned connection ports rendered over the GPU-painted workflow node silhouettes.

use super::shapes::{self, NodeShape, with_alpha};
use super::*;
use crate::theme::px;

pub(super) struct NodeRenderCtx<'a> {
    pub(super) cards: &'a [(String, Rect2)],
    pub(super) metas: &'a [CardMeta],
    pub(super) zoom: f32,
    pub(super) pan: Pt,
    pub(super) dark: bool,
    pub(super) selected: &'a std::collections::BTreeSet<String>,
    pub(super) hovered_id: Option<&'a str>,
    pub(super) connecting: Option<&'a str>,
    pub(super) connecting_port: Port,
    pub(super) snap_target: Option<&'a str>,
    pub(super) danger_color: Hsla,
    pub(super) warn_color: Hsla,
    pub(super) focus_handle: &'a FocusHandle,
}

pub(super) fn render_nodes(
    ctx: &NodeRenderCtx<'_>,
    loc: Locale,
    s: &theme::SurfacePalette,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let zoom = ctx.zoom;
    let pan = ctx.pan;
    let port_r = (PORT_RADIUS * zoom).clamp(2.5, 6.5);
    let port_hit = (16.0 * zoom).clamp(10.0, 20.0);
    let title_size = (13.0 * zoom).clamp(9.0, 15.5);
    let chip_text = (10.0 * zoom).clamp(8.0, 11.5);
    let chip_px = (6.0 * zoom).clamp(3.0, 7.0);
    let chip_py = (1.5 * zoom).clamp(0.5, 2.0);
    let hint_size = (11.0 * zoom).clamp(8.5, 12.5);
    let icon_well = (22.0 * zoom).clamp(14.0, 26.0);
    let body_gap = (3.5 * zoom).clamp(1.5, 4.5);
    let show_kind_chip = zoom >= 0.56;
    let show_pill_subtitle = zoom >= 0.68;
    let show_full = zoom >= 0.78;
    let instr_badge = loc.text("workflows.canvas.step_instructions_badge");

    let rects: HashMap<&str, Rect2> = ctx.cards.iter().map(|(id, r)| (id.as_str(), *r)).collect();
    let mut elements = Vec::with_capacity(ctx.metas.len());

    for (idx, meta) in ctx.metas.iter().cloned().enumerate() {
        let Some(&rect) = rects.get(meta.id.as_str()) else {
            continue;
        };
        let shape = shapes::shape_of(meta.kind);
        let accent = if meta.kind == NodeKind::Agent {
            shapes::agent_role_accent(meta.profile.as_ref(), ctx.dark)
        } else {
            shapes::kind_accent(meta.kind, ctx.dark)
        };
        let local = Pt::new((rect.min.x - pan.x) * zoom, (rect.min.y - pan.y) * zoom);
        let w = rect.width() * zoom;
        let h = rect.height() * zoom;
        let (in_l, in_r, in_t, in_b) = shapes::content_insets(meta.kind);
        let is_selected = ctx.selected.contains(&meta.id);
        let is_hovered = ctx.hovered_id == Some(meta.id.as_str());
        let is_snap = ctx.snap_target == Some(meta.id.as_str());
        let is_connecting_from = ctx.connecting == Some(meta.id.as_str());

        let icon_name = shapes::node_icon(meta.kind, meta.profile.as_ref());
        let accent_fg = shapes::accent_text_color(accent, s.text, ctx.dark);
        let pill_bg = with_alpha(accent, if ctx.dark { 0.22 } else { 0.14 });
        let pill_border = with_alpha(accent, if ctx.dark { 0.45 } else { 0.34 });
        let well_bg = with_alpha(accent, if ctx.dark { 0.24 } else { 0.16 });
        let mono_hint = matches!(meta.kind, NodeKind::Command | NodeKind::TestPipeline);

        // Compute exact port offsets relative to the node overlay's top-left corner.
        let in_pt = shapes::input_port(meta.kind, rect);
        let in_x = (in_pt.x - rect.min.x) * zoom;
        let in_y = (in_pt.y - rect.min.y) * zoom;

        let issue_badge = meta.worst.map(|sev| {
            let col = if sev == Severity::Error {
                ctx.danger_color
            } else {
                ctx.warn_color
            };
            let tip = meta.tip.clone();
            h_flex()
                .id(("wf-card-issues", idx))
                .flex_shrink_0()
                .items_center()
                .gap(px((2.5 * zoom).clamp(1.5, 3.5)))
                .when(!tip.is_empty(), |badge| {
                    badge.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .child(Icon::new(theme::icon::WARNING).xsmall().text_color(col))
                .when(show_kind_chip, |b| {
                    b.child(
                        div()
                            .text_size(px(chip_text))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(col)
                            .child(meta.issues.to_string()),
                    )
                })
        });

        let kind_pill = |text: String| {
            div()
                .min_w_0()
                .max_w_full()
                .px(px(chip_px))
                .py(px(chip_py))
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(pill_border)
                .text_size(px(chip_text))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent_fg)
                .truncate()
                .child(text)
        };

        let icon_badge = div()
            .size(px(icon_well))
            .rounded(px((6.0 * zoom).clamp(4.0, 8.0)))
            .bg(well_bg)
            .border_1()
            .border_color(pill_border)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .child(Icon::new(icon_name).xsmall().text_color(accent_fg));

        let inner: AnyElement = match shape {
            NodeShape::Diamond => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .pl(px(in_l * zoom))
                .pr(px(in_r * zoom))
                .pt(px(in_t * zoom))
                .pb(px(in_b * zoom))
                .gap(px(body_gap))
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap(px((4.0 * zoom).clamp(2.0, 5.0)))
                        .overflow_hidden()
                        .child(
                            Icon::new(icon_name)
                                .xsmall()
                                .text_color(accent_fg)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(meta.id.clone()),
                        ),
                )
                .when(show_kind_chip, |col| {
                    let short = if meta.kind == NodeKind::Condition {
                        "IF".to_owned()
                    } else {
                        meta.kind_label.clone()
                    };
                    col.child(kind_pill(short))
                })
                .when_some(issue_badge, |col, b| col.child(b))
                .into_any_element(),

            NodeShape::StadiumPill => h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .pl(px(in_l * zoom))
                .pr(px(in_r * zoom))
                .pt(px(in_t * zoom))
                .pb(px(in_b * zoom))
                .gap(px((6.0 * zoom).clamp(3.0, 8.0)))
                .overflow_hidden()
                .child(icon_badge)
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px((1.0 * zoom).clamp(0.5, 1.5)))
                        .child(
                            div()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(meta.id.clone()),
                        )
                        .when(show_pill_subtitle, |col| {
                            col.child(
                                div()
                                    .text_size(px(chip_text))
                                    .text_color(accent_fg)
                                    .truncate()
                                    .child(meta.kind_label.clone()),
                            )
                        }),
                )
                .when_some(issue_badge, |row, b| row.child(b))
                .into_any_element(),

            NodeShape::AgentCard => v_flex()
                .size_full()
                .pl(px(in_l * zoom))
                .pr(px(in_r * zoom))
                .pt(px(in_t * zoom))
                .pb(px(in_b * zoom))
                .gap(px(body_gap))
                .justify_center()
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px((6.0 * zoom).clamp(3.0, 8.0)))
                        .child(icon_badge)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(meta.id.clone()),
                        )
                        .when_some(issue_badge, |row, b| row.child(b)),
                )
                .when(show_kind_chip, |col| {
                    let role_or_kind = meta
                        .profile
                        .as_ref()
                        .map(|p| p.role.as_str())
                        .filter(|r| !r.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| meta.kind_label.clone());
                    col.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(body_gap))
                            .overflow_hidden()
                            .child(kind_pill(role_or_kind))
                            .when(show_full, |row| {
                                row.when_some(meta.spawn.clone(), |row, sp| {
                                    row.child(
                                        div()
                                            .min_w_0()
                                            .px(px(chip_px))
                                            .py(px(chip_py))
                                            .rounded_full()
                                            .bg(s.elevated)
                                            .border_1()
                                            .border_color(s.border_strong)
                                            .text_size(px(chip_text))
                                            .text_color(s.secondary)
                                            .truncate()
                                            .child(sp),
                                    )
                                })
                                .when(
                                    meta.has_step_instructions,
                                    |row| {
                                        row.child(
                                            div()
                                                .min_w_0()
                                                .px(px(chip_px))
                                                .py(px(chip_py))
                                                .rounded_full()
                                                .bg(s.elevated)
                                                .border_1()
                                                .border_color(pill_border)
                                                .text_size(px(chip_text))
                                                .text_color(accent_fg)
                                                .truncate()
                                                .child(instr_badge.to_owned()),
                                        )
                                    },
                                )
                            }),
                    )
                })
                .when(show_full, |col| {
                    col.when_some(meta.hint.clone(), |col, hint| {
                        col.child(
                            div()
                                .text_size(px(hint_size))
                                .text_color(s.secondary)
                                .truncate()
                                .child(hint),
                        )
                    })
                })
                .into_any_element(),

            _ => v_flex()
                .size_full()
                .pl(px(in_l * zoom))
                .pr(px(in_r * zoom))
                .pt(px(in_t * zoom))
                .pb(px(in_b * zoom))
                .gap(px(body_gap))
                .justify_center()
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px((6.0 * zoom).clamp(3.0, 8.0)))
                        .child(icon_badge)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(meta.id.clone()),
                        )
                        .when_some(issue_badge, |row, b| row.child(b)),
                )
                .when(show_kind_chip, |col| {
                    col.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .overflow_hidden()
                            .child(kind_pill(meta.kind_label.clone())),
                    )
                })
                .when(show_full, |col| {
                    col.when_some(meta.hint.clone(), |col, hint| {
                        let d = div()
                            .text_size(px(hint_size))
                            .text_color(s.secondary)
                            .truncate()
                            .child(hint);
                        col.child(if mono_hint {
                            d.font_family(cx.theme().mono_font_family.clone())
                        } else {
                            d
                        })
                    })
                })
                .into_any_element(),
        };

        let id_card = meta.id.clone();
        let id_ctx = meta.id.clone();
        let hit_kind = meta.kind;
        let hit_rect = rect;
        let app_ctx = cx.entity().clone();
        let remove_label = loc.text("workflows.remove_step").to_owned();
        let copy_label = loc.text("common.copy").to_owned();
        let delete_label = loc.text("common.delete").to_owned();
        let fh_card = ctx.focus_handle.clone();

        let card_el = div()
            .id(("wf-node", idx))
            .debug_selector({
                let id = meta.id.clone();
                move || format!("wf-node-{id}")
            })
            .absolute()
            .left(px(local.x))
            .top(px(local.y))
            .w(px(w))
            .h(px(h))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, ev: &MouseDownEvent, window, cx| {
                    let Some(ed) = app.workflows_ui.editing.as_mut() else {
                        return;
                    };
                    let scene_pt = ed.canvas.screen_to_scene(ev.position);
                    // Pass clicks outside non-rectangular silhouettes (e.g. diamond corners) to the canvas.
                    if !shapes::contains_point(hit_kind, hit_rect, scene_pt) {
                        return;
                    }
                    cx.stop_propagation();
                    window.focus(&fh_card, cx);
                    super::picker::set_picker_open(ed, false, window, cx);
                    let toggle =
                        ev.modifiers.shift || ev.modifiers.control || ev.modifiers.platform;
                    ed.press_step(&id_card, scene_pt, toggle);
                    cx.notify();
                }),
            )
            .context_menu(move |menu, _, cx| {
                let (h, copy) = (app_ctx.clone(), app_ctx.clone());
                let (id, copy_id) = (id_ctx.clone(), id_ctx.clone());
                let selection = app_ctx.read(cx).workflows_ui.editing.as_ref();
                let group =
                    selection.is_some_and(|ed| ed.selected.len() > 1 && ed.selected.contains(&id));
                menu.item(
                    PopupMenuItem::new(copy_label.clone())
                        .icon(theme::icon::COPY)
                        .on_click(move |_, window, cx| {
                            copy.update(cx, |app, cx| {
                                app.workflows_ui.copy_steps(Some(&copy_id));
                                app.workflows_ui.focus_canvas(window, cx);
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(if group {
                        delete_label.clone()
                    } else {
                        remove_label.clone()
                    })
                    .icon(theme::icon::TRASH)
                    .danger()
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                ed.remove_from_menu(&id);
                                cx.notify();
                            }
                        });
                    }),
                )
            })
            .child(inner)
            .when(meta.starts_first, |card| {
                let id = meta.id.clone();
                card.child(
                    div()
                        .debug_selector(move || format!("wf-node-first-{id}"))
                        .absolute()
                        .left(px(in_x - port_r))
                        .top(px(in_y + port_r))
                        .px(px(chip_px))
                        .rounded_full()
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border_strong)
                        .text_size(px(chip_text))
                        .text_color(s.secondary)
                        .child(loc.text("workflows.canvas.first_badge").to_owned()),
                )
            })
            // Left input port aligned to the shape's actual edge.
            .when(meta.kind != NodeKind::TaskPicker, |card| {
                card.child(
                    div()
                        .absolute()
                        .left(px(in_x - port_r))
                        .top(px(in_y - port_r))
                        .size(px(port_r * 2.0))
                        .rounded_full()
                        .bg(if is_snap { accent } else { s.surface })
                        .border_2()
                        .border_color(if is_snap {
                            s.accent_text
                        } else if is_hovered || is_selected {
                            accent
                        } else {
                            s.secondary
                        }),
                )
            })
            .children(meta.ports.iter().enumerate().map(|(n, out)| {
                let from_here = is_connecting_from && ctx.connecting_port == out.port;
                let at = exit_point(meta.kind, rect, out.below);
                let at = Pt::new((at.x - rect.min.x) * zoom, (at.y - rect.min.y) * zoom);
                output_port(
                    (idx * 2 + n, &meta.id, out),
                    (at, port_hit, port_r, chip_text),
                    show_kind_chip,
                    (accent, from_here),
                    s,
                    cx,
                )
            }))
            .into_any_element();

        elements.push(card_el);
    }

    elements
}

/// One way out of a card, dragged onto another step to connect them. A port that is not connected
/// yet shows what it is for.
fn output_port(
    (index, id, out): (usize, &str, &CardPort),
    (at, hit, radius, text): (Pt, f32, f32, f32),
    show_label: bool,
    (accent, active): (Hsla, bool),
    s: &theme::SurfacePalette,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let (from, port) = (id.to_owned(), out.port);
    let selector = format!("wf-port-{id}-{}", if out.below { "below" } else { "right" });
    let label = out
        .label
        .clone()
        .filter(|_| show_label && !out.connected)
        .map(|label| {
            let gap = radius + 3.0;
            let place = div().absolute().whitespace_nowrap();
            let place = if out.below {
                place.left(px(at.x + gap)).top(px(at.y + 1.0))
            } else {
                place.left(px(at.x + gap)).top(px(at.y - text * 0.75))
            };
            place
                .text_size(px(text))
                .text_color(s.secondary)
                .child(label)
        });
    let tip = out.label.clone();
    div()
        .absolute()
        .inset_0()
        .children(label)
        .child(
            div()
                .id(("wf-port-out", index))
                .debug_selector(move || selector.clone())
                .absolute()
                .left(px(at.x - hit * 0.5))
                .top(px(at.y - hit * 0.5))
                .size(px(hit))
                .flex()
                .items_center()
                .justify_center()
                .cursor_crosshair()
                .when_some(tip, |port, tip| {
                    port.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                            super::picker::set_picker_open(ed, false, window, cx);
                            ed.canvas.connecting = Some(from.clone());
                            ed.canvas.port = port;
                            ed.canvas.pointer_scene = Some(ed.canvas.screen_to_scene(ev.position));
                            ed.canvas.drag = Some(DragMode::Connect { from: from.clone() });
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .size(px(radius * 2.0))
                        .rounded_full()
                        .bg(if active { accent } else { s.surface })
                        .border_2()
                        .border_color(if active { s.accent_text } else { accent }),
                ),
        )
        .into_any_element()
}
