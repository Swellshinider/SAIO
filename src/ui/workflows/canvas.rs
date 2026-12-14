//! The interactive workflow graph canvas in GPUI: procedural dot-grid, GPU cubic Bézier
//! dependency curves (`PathBuilder`), dashed rework arcs, red cycle highlighting, draggable
//! elevated node cards with semantic left accents, circular connection ports with snapping,
//! pan/zoom, floating toolbars, context menus, and Mermaid export.

mod geometry;
mod layout;

use crate::theme::px;
use std::collections::{BTreeMap, HashSet};
use std::ops::RangeInclusive;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{FlowForm, NodeForm, issue_text, stages};
use crate::app::SaioApp;
use crate::flow::{FlowIssue, IssueCode, Severity};
use crate::i18n::Locale;
use crate::model::{AgentProfile, FlowNode, NodeKind, SpawnPolicy, clamp_position};
use crate::theme::{self, Tone};

use geometry::*;
use layout::bounds;
use layout::*;

pub use geometry::State;
pub use layout::fill_missing;

// ---- GPU Painting Helpers --------------------------------------------------

fn paint_arrow(
    window: &mut Window,
    pts: [Point<Pixels>; 4],
    stroke_width: f32,
    color: Hsla,
    dashed: bool,
    ui: f32,
) {
    let px = gpui_kit::px;
    let mut pb = PathBuilder::stroke(px(stroke_width * ui));
    if dashed {
        pb = pb.dash_array(&[px(6.0 * ui), px(5.0 * ui)]);
    }
    pb.move_to(pts[0]);
    pb.cubic_bezier_to(pts[3], pts[1], pts[2]);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }

    let tip = Pt::new(pts[3].x.into(), pts[3].y.into());
    let ctrl = Pt::new(pts[2].x.into(), pts[2].y.into());
    let along = tip.sub(ctrl).normalized();
    let across = Pt::new(-along.y, along.x).scale(5.0 * ui);
    let base = tip.sub(along.scale(10.0 * ui));
    let mut head = PathBuilder::fill();
    head.add_polygon(
        &[
            point(px(tip.x), px(tip.y)),
            point(px(base.x + across.x), px(base.y + across.y)),
            point(px(base.x - across.x), px(base.y - across.y)),
        ],
        true,
    );
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

// ---- Render ----------------------------------------------------------------

pub fn render(
    app: &mut SaioApp,
    index: usize,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let items = add_items(agents, loc);

    // Sync missing positions and apply one-shot focus/fit.
    let (
        cards,
        dep_edges,
        rework_arcs,
        zoom,
        pan,
        selected_id,
        selected_edge,
        connecting,
        snap_target,
        pointer_scene,
        focus_handle,
    ) = {
        let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() else {
            return div().into_any_element();
        };
        let nodes = ed.form.flow_nodes();
        fill_missing(&mut ed.form.layout, &nodes);
        let cards = card_rects(&ed.form);
        ed.canvas.ui = theme::scale(cx);
        if ed.canvas.fit_pending {
            ed.canvas.fit_to(&cards);
        }
        if let Some(target_id) = ed.focus.take()
            && let Some((_, rect)) = cards.iter().find(|(id, _)| id == &target_id)
        {
            ed.canvas.center_on(rect.center());
        }
        let fh = ed
            .canvas
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let dep_edges = dependency_edges(&ed.form, &cards);
        let card_lookup = |id: &str| cards.iter().find(|(c, _)| c == id).map(|(_, r)| *r);
        let rework_arcs: Vec<(Pt, Pt, u32)> = ed
            .form
            .edges
            .iter()
            .filter_map(|e| {
                let from = card_lookup(&e.from)?;
                let to = card_lookup(&e.to)?;
                Some((port_pos(from, true), port_pos(to, false), e.max_loops))
            })
            .collect();
        let snap = ed.canvas.connecting.as_deref().and_then(|from| {
            let ptr = ed.canvas.pointer_scene?;
            drop_target(&cards, from, ptr, ed.canvas.zoom).map(str::to_owned)
        });
        (
            cards,
            dep_edges,
            rework_arcs,
            ed.canvas.zoom,
            ed.canvas.pan,
            ed.selected.clone(),
            ed.canvas.edge.clone(),
            ed.canvas.connecting.clone(),
            snap,
            ed.canvas.pointer_scene,
            fh,
        )
    };

    let cycles = cycle_edges(issues);
    let danger_color = theme::tone_colors(Tone::Danger, cx).fg;
    let warn_color = theme::tone_colors(Tone::Warning, cx).fg;
    let dot_color = if cx.theme().is_dark() {
        hsla(0.0, 0.0, 1.0, 0.11)
    } else {
        hsla(0.0, 0.0, 0.0, 0.13)
    };

    let ui = theme::scale(cx);

    // Snapshot data for the GPU canvas paint closure.
    let paint_edges = dep_edges.clone();
    let paint_rework = rework_arcs.clone();
    let paint_cycles = cycles.clone();
    let paint_selected_edge = selected_edge.clone();
    let paint_connecting = connecting.as_ref().and_then(|from| {
        let from_rect = cards.iter().find(|(id, _)| id == from)?.1;
        let start = port_pos(from_rect, true);
        let end = snap_target
            .as_ref()
            .and_then(|tid| cards.iter().find(|(id, _)| id == tid))
            .map(|(_, r)| port_pos(*r, false))
            .or(pointer_scene)
            .unwrap_or(start);
        Some((start, end))
    });
    let app_bounds_handle = cx.entity().clone();
    let r_bounds = root.to_path_buf();

    let vector_layer = canvas(
        move |bounds, _, cx| {
            app_bounds_handle.update(cx, |app, cx| {
                if let Some(i) = app.entry_index(&r_bounds)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let was_empty = ed.canvas.viewport_bounds.size.width <= gpui_kit::px(1.0);
                    ed.canvas.viewport_bounds = bounds;
                    if was_empty && bounds.size.width > gpui_kit::px(40.0) {
                        let cards = card_rects(&ed.form);
                        ed.canvas.fit_to(&cards);
                        cx.notify();
                    }
                }
            });
            bounds
        },
        move |bounds, _, window, _cx| {
            let origin = bounds.origin;
            let vw: f32 = bounds.size.width.into();
            let vh: f32 = bounds.size.height.into();
            let px = gpui_kit::px;
            let factor = zoom * ui;
            let to_win = |p: Pt| -> Point<Pixels> {
                let ox: f32 = origin.x.into();
                let oy: f32 = origin.y.into();
                point(
                    px(ox + (p.x - pan.x) * factor),
                    px(oy + (p.y - pan.y) * factor),
                )
            };

            // 1. Procedural dot-grid background in scene space.
            let step = if zoom < 0.45 { 48.0 } else { 24.0 };
            let start_x = (pan.x / step).floor() * step;
            let end_x = pan.x + vw / factor + step;
            let start_y = (pan.y / step).floor() * step;
            let end_y = pan.y + vh / factor + step;
            let mut y = start_y;
            while y <= end_y {
                let mut x = start_x;
                while x <= end_x {
                    let wp = to_win(Pt::new(x, y));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(wp.x - px(ui), wp.y - px(ui)),
                            size(px(2.0 * ui), px(2.0 * ui)),
                        ),
                        dot_color,
                    ));
                    x += step;
                }
                y += step;
            }

            // 2. Dashed rework arcs.
            for (from, to, _) in &paint_rework {
                let c = arc(*from, *to);
                paint_arrow(
                    window,
                    [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])],
                    1.5,
                    s.muted,
                    true,
                    ui,
                );
            }

            // 3. Dependency curves (red cycles > selected accent > default).
            for (from_id, to_id, from, to) in &paint_edges {
                let c = curve(*from, *to);
                let in_cycle = paint_cycles.contains(&(from_id.clone(), to_id.clone()));
                let is_sel = paint_selected_edge
                    .as_ref()
                    .is_some_and(|(f, t)| f == from_id && t == to_id);
                let (width, color) = if in_cycle {
                    (2.5, danger_color)
                } else if is_sel {
                    (3.0, s.accent)
                } else {
                    (1.75, s.secondary)
                };
                paint_arrow(
                    window,
                    [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])],
                    width,
                    color,
                    false,
                    ui,
                );
            }

            // 4. Live connection drag preview.
            if let Some((start, end)) = paint_connecting {
                let c = curve(start, end);
                paint_arrow(
                    window,
                    [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])],
                    2.0,
                    s.accent,
                    false,
                    ui,
                );
            }
        },
    )
    .size_full();

    // Build rework ×N apex labels.
    let rework_badges: Vec<AnyElement> = rework_arcs
        .iter()
        .map(|(from, to, max_loops)| {
            let mid = sample(&arc(*from, *to), 2)[1];
            let local = Pt::new((mid.x - pan.x) * zoom, (mid.y - pan.y) * zoom);
            div()
                .absolute()
                .left(px(local.x - 16.0))
                .top(px(local.y - 12.0))
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(s.elevated)
                .border_1()
                .border_color(s.border)
                .text_size(px(10.5))
                .text_color(s.muted)
                .child(format!("\u{d7}{max_loops}"))
                .into_any_element()
        })
        .collect();

    // Build positioned step cards.
    let nodes_snapshot: Vec<CardMeta> = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .map(|ed| {
            ed.form
                .nodes
                .iter()
                .map(|n| card_meta(n, issues, agents, loc))
                .collect()
        })
        .unwrap_or_default();

    let mut card_elements: Vec<AnyElement> = Vec::new();
    for (idx, meta) in nodes_snapshot.into_iter().enumerate() {
        let Some((_, rect)) = cards.iter().find(|(id, _)| id == &meta.id) else {
            continue;
        };
        let local = Pt::new((rect.min.x - pan.x) * zoom, (rect.min.y - pan.y) * zoom);
        let w = CARD.x * zoom;
        let h = CARD.y * zoom;
        let is_selected = selected_id.as_deref() == Some(&meta.id);
        let is_snap = snap_target.as_deref() == Some(&meta.id);
        let is_connecting_from = connecting.as_deref() == Some(&meta.id);
        let border_color = if is_selected {
            s.accent
        } else if meta.worst == Some(Severity::Error) {
            danger_color
        } else if meta.worst == Some(Severity::Warning) {
            warn_color
        } else {
            s.border_strong
        };
        let stripe = kind_accent(meta.kind, cx);

        let id_card = meta.id.clone();
        let id_port = meta.id.clone();
        let id_ctx = meta.id.clone();
        let r_card = root.to_path_buf();
        let r_port = root.to_path_buf();
        let r_ctx = root.to_path_buf();
        let app_ctx = cx.entity().clone();
        let remove_label = loc.text("workflows.remove_step").to_owned();
        let fh_card = focus_handle.clone();

        let card_el = div()
            .id(("wf-node", idx))
            .absolute()
            .left(px(local.x))
            .top(px(local.y))
            .w(px(w))
            .h(px(h))
            .rounded(px(10.0))
            .bg(s.surface)
            .border_color(border_color)
            .when(is_selected || meta.worst.is_some(), |d| d.border_2())
            .when(!is_selected && meta.worst.is_none(), |d| d.border_1())
            .shadow_md()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&fh_card, cx);
                    if let Some(i) = app.entry_index(&r_card)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        let scene_pt = ed.canvas.screen_to_scene(ev.position);
                        let pos = ed.form.layout.get(&id_card).copied().unwrap_or([0.0, 0.0]);
                        ed.selected = Some(id_card.clone());
                        ed.canvas.edge = None;
                        ed.canvas.drag = Some(DragMode::Node {
                            id: id_card.clone(),
                            offset: Pt::new(scene_pt.x - pos[0], scene_pt.y - pos[1]),
                        });
                        cx.notify();
                    }
                }),
            )
            .context_menu(move |menu, _, _| {
                let h = app_ctx.clone();
                let r = r_ctx.clone();
                let id = id_ctx.clone();
                menu.item(
                    PopupMenuItem::new(remove_label.clone())
                        .icon(theme::icon::TRASH)
                        .danger()
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    remove_step_from_ed(ed, &id);
                                    cx.notify();
                                }
                            });
                        }),
                )
            })
            .child(
                // Left colored kind accent stripe
                div()
                    .absolute()
                    .left_0()
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .w(px(3.0))
                    .rounded_r_full()
                    .bg(stripe),
            )
            .child(
                v_flex()
                    .size_full()
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .py(px(8.0))
                    .gap(px(4.0))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .truncate()
                                    .child(meta.id.clone()),
                            )
                            .when_some(meta.worst, |row, sev| {
                                let col = if sev == Severity::Error {
                                    danger_color
                                } else {
                                    warn_color
                                };
                                let tip = meta.tip.clone();
                                row.child(
                                    h_flex()
                                        .id(("wf-card-issues", idx))
                                        .items_center()
                                        .gap(px(3.0))
                                        .when(!tip.is_empty(), |badge| {
                                            badge.tooltip(move |window, cx| {
                                                Tooltip::new(tip.clone()).build(window, cx)
                                            })
                                        })
                                        .child(
                                            Icon::new(theme::icon::WARNING)
                                                .xsmall()
                                                .text_color(col),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(col)
                                                .child(meta.issues.to_string()),
                                        ),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(s.elevated)
                                    .text_size(px(10.5))
                                    .text_color(s.secondary)
                                    .truncate()
                                    .child(meta.kind_label),
                            )
                            .when_some(meta.spawn, |row, sp| {
                                row.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(s.elevated)
                                        .text_size(px(10.5))
                                        .text_color(s.secondary)
                                        .truncate()
                                        .child(sp),
                                )
                            }),
                    )
                    .when_some(meta.agent, |col, agent_name| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .truncate()
                                .child(agent_name),
                        )
                    }),
            )
            // Left input port indicator
            .child(
                div()
                    .absolute()
                    .left(px(-PORT_RADIUS))
                    .top(px(h * 0.5 - PORT_RADIUS))
                    .size(px(PORT_RADIUS * 2.0))
                    .rounded_full()
                    .bg(if is_snap { s.accent } else { s.surface })
                    .border_2()
                    .border_color(if is_snap { s.accent_text } else { s.secondary }),
            )
            // Right interactive output port (drag to connect)
            .child(
                div()
                    .id(("wf-port-out", idx))
                    .absolute()
                    .right(px(-8.0))
                    .top(px(h * 0.5 - 8.0))
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_crosshair()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(i) = app.entry_index(&r_port)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            {
                                ed.canvas.connecting = Some(id_port.clone());
                                ed.canvas.pointer_scene =
                                    Some(ed.canvas.screen_to_scene(ev.position));
                                ed.canvas.drag = Some(DragMode::Connect {
                                    from: id_port.clone(),
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .size(px(PORT_RADIUS * 2.0))
                            .rounded_full()
                            .bg(if is_connecting_from {
                                s.accent
                            } else {
                                s.surface
                            })
                            .border_2()
                            .border_color(if is_connecting_from {
                                s.accent_text
                            } else {
                                s.accent
                            }),
                    ),
            )
            .into_any_element();

        card_elements.push(card_el);
    }

    // Floating top-left toolbar.
    let items_toolbar = items.clone();
    let app_add = cx.entity().clone();
    let r_add = root.to_path_buf();
    let r_layout = root.to_path_buf();
    let r_fit = root.to_path_buf();
    let r_mermaid = root.to_path_buf();

    let floating_toolbar = h_flex()
        .absolute()
        .top(px(12.0))
        .left(px(12.0))
        .p(px(5.0))
        .rounded(px(9.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border_strong)
        .shadow_md()
        .items_center()
        .gap(px(6.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Button::new("wf-canvas-add")
                .primary()
                .xsmall()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.add_step").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for item in &items_toolbar {
                        let h = app_add.clone();
                        let r = r_add.clone();
                        let kind = item.kind;
                        let prof = item.profile.clone();
                        menu = menu.item(PopupMenuItem::new(item.label.clone()).on_click(
                            move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        let center = ed.canvas.viewport_center_scene();
                                        let at = [center.x - CARD.x * 0.5, center.y - CARD.y * 0.5];
                                        let id = ed.form.add_node(kind, prof.clone(), at);
                                        ed.selected = Some(id);
                                        ed.canvas.edge = None;
                                        ed.step_inputs = None;
                                        cx.notify();
                                    }
                                });
                            },
                        ));
                    }
                    menu
                }),
        )
        .child(
            Button::new("wf-canvas-layout")
                .secondary()
                .xsmall()
                .label(loc.text("workflows.canvas.auto_layout").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_layout)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        let nodes = ed.form.flow_nodes();
                        ed.form.layout = auto_layout(&nodes);
                        ed.canvas.fit_pending = true;
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("wf-canvas-fit")
                .secondary()
                .xsmall()
                .icon(theme::icon::FIT)
                .label(loc.text("workflows.canvas.fit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_fit)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        ed.canvas.fit_pending = true;
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("wf-canvas-mermaid")
                .secondary()
                .xsmall()
                .icon(theme::icon::COPY)
                .label(loc.text("workflows.canvas.mermaid").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_mermaid)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_ref()
                    {
                        let text = mermaid(&ed.form);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        app.toasts.push(
                            app.locale.text("workflows.canvas.mermaid_copied"),
                            Tone::Success,
                        );
                        cx.notify();
                    }
                })),
        );

    // Floating bottom-right zoom bar.
    let r_zout = root.to_path_buf();
    let r_zrst = root.to_path_buf();
    let r_zin = root.to_path_buf();
    let zoom_bar = h_flex()
        .absolute()
        .bottom(px(12.0))
        .right(px(12.0))
        .p(px(4.0))
        .rounded(px(8.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border_strong)
        .shadow_md()
        .items_center()
        .gap(px(4.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Button::new("wf-zoom-out")
                .ghost()
                .xsmall()
                .icon(theme::icon::MINUS)
                .tooltip(loc.text("workflows.canvas.zoom_out").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_zout)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        let b = ed.canvas.viewport_bounds;
                        let center = point(
                            b.origin.x + b.size.width * 0.5,
                            b.origin.y + b.size.height * 0.5,
                        );
                        ed.canvas.zoom_at(1.0 / 1.15, center);
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("wf-zoom-reset")
                .ghost()
                .xsmall()
                .label(format!("{}%", (zoom * 100.0).round() as i32))
                .tooltip(loc.text("workflows.canvas.reset_zoom").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_zrst)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        let center = ed.canvas.viewport_center_scene();
                        ed.canvas.zoom = 1.0;
                        ed.canvas.center_on(center);
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("wf-zoom-in")
                .ghost()
                .xsmall()
                .icon(theme::icon::PLUS)
                .tooltip(loc.text("workflows.canvas.zoom_in").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_zin)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        let b = ed.canvas.viewport_bounds;
                        let center = point(
                            b.origin.x + b.size.width * 0.5,
                            b.origin.y + b.size.height * 0.5,
                        );
                        ed.canvas.zoom_at(1.15, center);
                        cx.notify();
                    }
                })),
        );

    // Floating bottom-left subtle usage hint.
    let hint_bar = div()
        .absolute()
        .bottom(px(14.0))
        .left(px(14.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .text_xs()
        .text_color(s.muted)
        .child(loc.text("workflows.canvas.hint").to_owned());

    let r_down = root.to_path_buf();
    let r_move = root.to_path_buf();
    let r_up = root.to_path_buf();
    let r_up_out = root.to_path_buf();
    let r_wheel = root.to_path_buf();
    let r_key = root.to_path_buf();
    let r_ctx_bg = root.to_path_buf();
    let app_ctx_bg = cx.entity().clone();
    let remove_edge_label = loc.text("workflows.canvas.remove_edge").to_owned();
    let fh_bg = focus_handle.clone();
    let is_empty = cards.is_empty();

    div()
        .id("wf-canvas-surface")
        .track_focus(&focus_handle)
        .relative()
        .size_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.canvas)
        .border_1()
        .border_color(s.border)
        .overflow_hidden()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, ev: &MouseDownEvent, window, cx| {
                window.focus(&fh_bg, cx);
                if let Some(i) = app.entry_index(&r_down)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let scene = ed.canvas.screen_to_scene(ev.position);
                    let cards = card_rects(&ed.form);
                    let hit_edge = dependency_edges(&ed.form, &cards)
                        .into_iter()
                        .find(|(_, _, f, t)| edge_hit(*f, *t, scene, ed.canvas.zoom))
                        .map(|(f, t, _, _)| (f, t));
                    ed.canvas.edge = hit_edge;
                    ed.selected = None;
                    ed.canvas.drag = Some(DragMode::Pan {
                        last_screen: Pt::new(ev.position.x.into(), ev.position.y.into()),
                    });
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(move |app, ev: &MouseMoveEvent, _, cx| {
            let Some(i) = app.entry_index(&r_move) else {
                return;
            };
            let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                return;
            };
            let scene = ed.canvas.screen_to_scene(ev.position);
            ed.canvas.pointer_scene = Some(scene);
            if ev.pressed_button != Some(MouseButton::Left) {
                if ed.canvas.drag.take().is_some() || ed.canvas.connecting.take().is_some() {
                    cx.notify();
                }
                return;
            }
            let Some(drag) = ed.canvas.drag.clone() else {
                return;
            };
            match drag {
                DragMode::Pan { last_screen } => {
                    let cur = Pt::new(ev.position.x.into(), ev.position.y.into());
                    let dx = (cur.x - last_screen.x) / ed.canvas.factor();
                    let dy = (cur.y - last_screen.y) / ed.canvas.factor();
                    ed.canvas.pan = Pt::new(ed.canvas.pan.x - dx, ed.canvas.pan.y - dy);
                    ed.canvas.drag = Some(DragMode::Pan { last_screen: cur });
                    cx.notify();
                }
                DragMode::Node { id, offset } => {
                    let next = clamp_position([scene.x - offset.x, scene.y - offset.y])
                        .unwrap_or([0.0, 0.0]);
                    ed.form.layout.insert(id, next);
                    cx.notify();
                }
                DragMode::Connect { .. } => {
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |app, ev: &MouseUpEvent, _, cx| {
                let Some(i) = app.entry_index(&r_up) else {
                    return;
                };
                let refused = {
                    let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                        return;
                    };
                    let drag = ed.canvas.drag.take();
                    let connecting = ed.canvas.connecting.take();
                    if let (Some(DragMode::Connect { from }), Some(_)) | (_, Some(from)) =
                        (drag, connecting)
                    {
                        let scene = ed.canvas.screen_to_scene(ev.position);
                        let cards = card_rects(&ed.form);
                        if let Some(target) =
                            drop_target(&cards, &from, scene, ed.canvas.zoom).map(str::to_owned)
                        {
                            !ed.form.connect(&from, &target)
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if refused {
                    app.toasts
                        .push(app.locale.text("workflows.canvas.refused"), Tone::Warning);
                }
                cx.notify();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_up_out)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && (ed.canvas.drag.take().is_some() || ed.canvas.connecting.take().is_some())
                {
                    cx.notify();
                }
            }),
        )
        .on_scroll(cx.listener(move |app, ev: &ScrollEvent, _, cx| {
            let Some(i) = app.entry_index(&r_wheel) else {
                return;
            };
            let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                return;
            };
            let delta = ev.delta.pixel_delta(gpui_kit::px(24.0));
            let dx: f32 = delta.x.into();
            let dy: f32 = delta.y.into();
            if ev.modifiers.control || ev.modifiers.platform {
                let factor = (1.0 + dy * 0.0025).clamp(0.75, 1.33);
                ed.canvas.zoom_at(factor, ev.position);
            } else {
                ed.canvas.pan = Pt::new(
                    ed.canvas.pan.x - dx / ed.canvas.factor(),
                    ed.canvas.pan.y - dy / ed.canvas.factor(),
                );
            }
            cx.notify();
        }))
        .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, _, cx| {
            let Some(i) = app.entry_index(&r_key) else {
                return;
            };
            let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                return;
            };
            if ed.confirm_leave {
                return;
            }
            match ev.keystroke.key.as_str() {
                "delete" | "backspace" => {
                    if let Some((from, to)) = ed.canvas.edge.take() {
                        ed.form.disconnect(&from, &to);
                        cx.notify();
                    } else if let Some(id) = ed.selected.clone() {
                        remove_step_from_ed(ed, &id);
                        cx.notify();
                    }
                }
                "escape" => {
                    if ed.canvas.connecting.take().is_some() {
                        ed.canvas.drag = None;
                    } else {
                        ed.selected = None;
                        ed.canvas.edge = None;
                    }
                    cx.notify();
                }
                _ => {}
            }
        }))
        .context_menu(move |mut menu, window, cx| {
            // Compute live target at the current right-click position (never a stale frame snapshot).
            let (live_edge, live_scene) = {
                let app = app_ctx_bg.read(cx);
                app.entry_index(&r_ctx_bg)
                    .and_then(|i| app.projects[i].screens.workflows.editing.as_ref())
                    .map(|ed| {
                        let scene = ed.canvas.screen_to_scene(window.mouse_position());
                        let cards = card_rects(&ed.form);
                        let edge = dependency_edges(&ed.form, &cards)
                            .into_iter()
                            .find(|(_, _, f, t)| edge_hit(*f, *t, scene, ed.canvas.zoom))
                            .map(|(f, t, _, _)| (f, t));
                        (edge, scene)
                    })
                    .unwrap_or((None, Pt::ZERO))
            };
            if let Some((from, to)) = live_edge {
                let h = app_ctx_bg.clone();
                let r = r_ctx_bg.clone();
                menu = menu.item(
                    PopupMenuItem::new(remove_edge_label.clone())
                        .icon(theme::icon::TRASH)
                        .danger()
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    ed.form.disconnect(&from, &to);
                                    ed.canvas.edge = None;
                                    cx.notify();
                                }
                            });
                        }),
                );
            } else {
                for item in &items {
                    let h = app_ctx_bg.clone();
                    let r = r_ctx_bg.clone();
                    let kind = item.kind;
                    let prof = item.profile.clone();
                    let at = [live_scene.x - CARD.x * 0.5, live_scene.y - CARD.y * 0.5];
                    menu = menu.item(PopupMenuItem::new(item.label.clone()).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    let id = ed.form.add_node(kind, prof.clone(), at);
                                    ed.selected = Some(id);
                                    ed.canvas.edge = None;
                                    ed.step_inputs = None;
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
            }
            menu
        })
        .child(vector_layer)
        .children(rework_badges)
        .children(card_elements)
        .when(is_empty, |canvas_div| {
            canvas_div.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.muted)
                            .child(loc.text("workflows.steps_empty").to_owned()),
                    ),
            )
        })
        .child(floating_toolbar)
        .child(hint_bar)
        .child(zoom_bar)
        .into_any_element()
}

pub(super) fn remove_step_from_ed(ed: &mut super::Editing, id: &str) {
    if let Some(pos) = ed.form.nodes.iter().position(|n| n.node.id == id) {
        ed.form.remove_node(pos);
        if ed.selected.as_deref() == Some(id) {
            ed.selected = None;
        }
        if ed.canvas.connecting.as_deref() == Some(id) {
            ed.canvas.connecting = None;
        }
        if ed
            .canvas
            .edge
            .as_ref()
            .is_some_and(|(f, t)| f == id || t == id)
        {
            ed.canvas.edge = None;
        }
        ed.step_inputs = None;
    }
}

#[cfg(test)]
mod tests;
