//! The interactive workflow graph canvas in GPUI: procedural dot-grid, GPU cubic Bézier
//! dependency curves (`PathBuilder`), dashed rework arcs, red cycle highlighting, draggable
//! elevated node cards with semantic left accents, circular connection ports with snapping,
//! pan/zoom, floating toolbars, context menus, and Mermaid export.

mod geometry;
mod layout;
mod paint;

use crate::theme::px;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;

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
use paint::Scene;

pub use geometry::State;
pub use layout::fill_missing;

// ---- Render ----------------------------------------------------------------

pub fn render(
    app: &mut SaioApp,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let groups = add_groups(agents, loc);

    // Rebuild the derived geometry only after an edit, a card move, new agents or a language
    // change, then apply one-shot focus/fit.
    let (
        (cards, dep_edges, edge_badges, rework_arcs, cycles, metas),
        zoom,
        pan,
        selected_id,
        selected_edge,
        connecting,
        snap_target,
        pointer_scene,
        focus_handle,
    ) = {
        let Some(ed) = app.workflows_ui.editing.as_mut() else {
            return div().into_any_element();
        };
        let key_now = |ed: &super::Editing| (ed.form.revision(), ed.agents_gen, loc);
        if ed
            .canvas
            .geometry
            .as_ref()
            .is_none_or(|g| g.key != key_now(ed))
        {
            let nodes = ed.form.flow_nodes();
            fill_missing(ed.form.layout_mut(), &nodes);
            ed.canvas.geometry = Some(Geometry::build(key_now(ed), &ed.form, issues, agents));
        }
        let geometry = ed.canvas.geometry.as_ref().expect("built above");
        let (cards, edges, badges, rework, cycles, metas) = (
            geometry.cards.clone(),
            geometry.edges.clone(),
            geometry.edge_badges.clone(),
            geometry.rework.clone(),
            geometry.cycles.clone(),
            geometry.metas.clone(),
        );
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
        let snap = ed.canvas.connecting.as_deref().and_then(|from| {
            let ptr = ed.canvas.pointer_scene?;
            drop_target(&cards, from, ptr, ed.canvas.zoom).map(str::to_owned)
        });
        (
            (cards, edges, badges, rework, cycles, metas),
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
    let danger_color = theme::tone_colors(Tone::Danger, cx).fg;
    let warn_color = theme::tone_colors(Tone::Warning, cx).fg;
    let dot_color = if cx.theme().is_dark() {
        hsla(0.0, 0.0, 1.0, 0.11)
    } else {
        hsla(0.0, 0.0, 0.0, 0.13)
    };

    let ui = theme::scale(cx);

    // Snapshot data for the GPU canvas paint closure.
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
    let scene = Scene {
        zoom,
        ui,
        pan,
        dot_color,
        muted: s.muted,
        secondary: s.secondary,
        accent: s.accent,
        danger: danger_color,
        warning: warn_color,
        rework: rework_arcs.clone(),
        edges: dep_edges,
        cycles,
        selected_edge,
        connecting: paint_connecting,
    };
    let app_bounds_handle = cx.entity().clone();

    let vector_layer = canvas(
        move |bounds, _, cx| {
            app_bounds_handle.update(cx, |app, cx| {
                if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
        move |bounds, _, window, _cx| paint::paint(&scene, bounds, window),
    )
    .size_full();

    // Convert card rects to screen space once for true pill-vs-card collision avoidance.
    let card_screens: Vec<Rect2> = cards
        .iter()
        .map(|(_, rect)| Rect2 {
            min: Pt::new((rect.min.x - pan.x) * zoom, (rect.min.y - pan.y) * zoom),
            max: Pt::new((rect.max.x - pan.x) * zoom, (rect.max.y - pan.y) * zoom),
        })
        .collect();
    let mut placed_pills: Vec<Rect2> = Vec::new();

    let mut pill_badge = |at: Pt, text: String, tone: Tone, above_apex: bool| -> AnyElement {
        let anchor = Pt::new((at.x - pan.x) * zoom, (at.y - pan.y) * zoom);
        let (pill_size, pill_font, pill_px, pill_py) = pill_metrics(&text, zoom);
        let center = if above_apex {
            place_rework_badge_screen(anchor, pill_size)
        } else {
            place_badge_screen(anchor, pill_size, &card_screens, &placed_pills)
        };
        let half = pill_size.scale(0.5);
        placed_pills.push(Rect2 {
            min: Pt::new(center.x - half.x, center.y - half.y),
            max: Pt::new(center.x + half.x, center.y + half.y),
        });
        let (bg, border, fg) = if tone == Tone::Neutral {
            (s.elevated, s.border, s.muted)
        } else {
            let tc = theme::tone_colors(tone, cx);
            (tc.bg, tc.border, tc.fg)
        };
        div()
            .absolute()
            .left(px(center.x - half.x))
            .top(px(center.y - half.y))
            .rounded_full()
            .bg(s.surface)
            .child(
                div()
                    .px(px(pill_px))
                    .py(px(pill_py))
                    .rounded_full()
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .text_size(px(pill_font))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .whitespace_nowrap()
                    .child(text),
            )
            .into_any_element()
    };

    // Build rework apex labels (strictly above the dashed curve apex) and forward edge badges.
    let rework_badges: Vec<AnyElement> = rework_arcs
        .iter()
        .map(|rw| {
            let mid = sample(&arc(rw.from, rw.to), 2)[1];
            pill_badge(mid, rw.label.clone(), rw.tone, true)
        })
        .collect();
    let forward_badges: Vec<AnyElement> = edge_badges
        .iter()
        .map(|(mid, badge)| pill_badge(*mid, badge.text.clone(), badge.tone, false))
        .collect();

    // Proportional zoom metrics + 3-tier LOD so cards, ports, and typography stay crisp at <100%.
    let card_radius = (10.0 * zoom).clamp(4.0, 12.0);
    let pad_l = (12.0 * zoom).clamp(5.0, 14.0);
    let pad_r = (10.0 * zoom).clamp(4.0, 12.0);
    let pad_y = (8.0 * zoom).clamp(3.0, 10.0);
    let body_gap = (4.0 * zoom).clamp(1.5, 5.0);
    let stripe_inset = (8.0 * zoom).clamp(3.0, 10.0);
    let stripe_w = (3.0 * zoom).clamp(1.5, 4.0);
    let port_r = (PORT_RADIUS * zoom).clamp(2.5, 6.0);
    let port_hit = (16.0 * zoom).clamp(10.0, 18.0);
    let title_size = (13.5 * zoom).clamp(9.0, 16.0);
    let chip_text = (10.5 * zoom).clamp(8.0, 12.0);
    let chip_px = (6.0 * zoom).clamp(3.0, 7.0);
    let chip_py = (1.0 * zoom).clamp(0.5, 1.5);
    let hint_size = (11.5 * zoom).clamp(8.5, 13.0);
    let show_kind_chip = zoom >= 0.62;
    let show_full = zoom >= 0.85;

    // Build positioned step cards.
    let rects: HashMap<&str, Rect2> = cards.iter().map(|(id, r)| (id.as_str(), *r)).collect();
    let mut card_elements: Vec<AnyElement> = Vec::new();
    for (idx, meta) in metas.iter().cloned().enumerate() {
        let Some(rect) = rects.get(meta.id.as_str()) else {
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
            .rounded(px(card_radius))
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
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                let id = id_ctx.clone();
                menu.item(
                    PopupMenuItem::new(remove_label.clone())
                        .icon(theme::icon::TRASH)
                        .danger()
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                    .top(px(stripe_inset))
                    .bottom(px(stripe_inset))
                    .w(px(stripe_w))
                    .rounded_r_full()
                    .bg(stripe),
            )
            .child(
                v_flex()
                    .size_full()
                    .pl(px(pad_l))
                    .pr(px(pad_r))
                    .py(px(pad_y))
                    .gap(px(body_gap))
                    .when(!show_full, |col| col.justify_center())
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(body_gap))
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
                                        .gap(px((3.0 * zoom).clamp(1.5, 4.0)))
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
                                        .when(show_kind_chip, |b| {
                                            b.child(
                                                div()
                                                    .text_size(px(chip_text))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(col)
                                                    .child(meta.issues.to_string()),
                                            )
                                        }),
                                )
                            }),
                    )
                    .when(show_kind_chip, |col| {
                        col.child(
                            h_flex()
                                .items_center()
                                .gap(px(body_gap))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .px(px(chip_px))
                                        .py(px(chip_py))
                                        .rounded_full()
                                        .bg(s.elevated)
                                        .text_size(px(chip_text))
                                        .text_color(s.secondary)
                                        .truncate()
                                        .child(meta.kind_label),
                                )
                                .when(show_full, |row| {
                                    row.when_some(meta.spawn, |row, sp| {
                                        row.child(
                                            div()
                                                .px(px(chip_px))
                                                .py(px(chip_py))
                                                .rounded_full()
                                                .bg(s.elevated)
                                                .text_size(px(chip_text))
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(sp),
                                        )
                                    })
                                }),
                        )
                    })
                    .when(show_full, |col| {
                        col.when_some(meta.hint, |col, hint| {
                            col.child(
                                div()
                                    .text_size(px(hint_size))
                                    .text_color(s.muted)
                                    .truncate()
                                    .child(hint),
                            )
                        })
                    }),
            )
            // Left input port indicator
            .child(
                div()
                    .absolute()
                    .left(px(-port_r))
                    .top(px(h * 0.5 - port_r))
                    .size(px(port_r * 2.0))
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
                    .right(px(-port_hit * 0.5))
                    .top(px(h * 0.5 - port_hit * 0.5))
                    .size(px(port_hit))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_crosshair()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                            .size(px(port_r * 2.0))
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
    let groups_toolbar = groups.clone();
    let app_add = cx.entity().clone();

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
                    for (gi, group) in groups_toolbar.iter().enumerate() {
                        if gi > 0 {
                            menu = menu.separator();
                        }
                        menu = menu.label(group.title.clone());
                        for item in &group.items {
                            let h = app_add.clone();
                            let kind = item.kind;
                            let prof = item.profile.clone();
                            menu = menu.item(PopupMenuItem::new(item.label.clone()).on_click(
                                move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        let loc = app.locale;
                                        if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                            let center = ed.canvas.viewport_center_scene();
                                            let at =
                                                [center.x - CARD.x * 0.5, center.y - CARD.y * 0.5];
                                            let id = ed.form.add_node_localized(
                                                kind,
                                                prof.clone(),
                                                at,
                                                loc,
                                            );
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
                }),
        )
        .child(
            Button::new("wf-canvas-layout")
                .secondary()
                .xsmall()
                .label(loc.text("workflows.canvas.auto_layout").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_ref() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
                if let Some(ed) = app.workflows_ui.editing.as_mut() {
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
        .on_mouse_move(cx.listener(|app, ev: &MouseMoveEvent, _, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            let scene = ed.canvas.screen_to_scene(ev.position);
            let connect_drag = matches!(ed.canvas.drag, Some(DragMode::Connect { .. }));
            if !connect_drag {
                ed.canvas.pointer_scene = Some(scene);
            }
            if ev.pressed_button != Some(MouseButton::Left) {
                if ed.canvas.drag.take().is_some() || ed.canvas.connecting.take().is_some() {
                    cx.notify();
                }
                return;
            }
            let Some(drag) = ed.canvas.drag.clone() else {
                return;
            };
            // Sub-pixel moves repaint nothing visible, so they do not redraw the window.
            let factor = ed.canvas.factor();
            let moved = |dx: f32, dy: f32| dx.abs().max(dy.abs()) * factor >= MIN_MOVE;
            match drag {
                DragMode::Pan { last_screen } => {
                    let cur = Pt::new(ev.position.x.into(), ev.position.y.into());
                    if !moved(
                        (cur.x - last_screen.x) / factor,
                        (cur.y - last_screen.y) / factor,
                    ) {
                        return;
                    }
                    let dx = (cur.x - last_screen.x) / factor;
                    let dy = (cur.y - last_screen.y) / factor;
                    ed.canvas.pan = Pt::new(ed.canvas.pan.x - dx, ed.canvas.pan.y - dy);
                    ed.canvas.drag = Some(DragMode::Pan { last_screen: cur });
                    cx.notify();
                }
                DragMode::Node { id, offset } => {
                    let next = clamp_position([scene.x - offset.x, scene.y - offset.y])
                        .unwrap_or([0.0, 0.0]);
                    let at = ed.form.layout.get(&id).copied().unwrap_or([f32::MAX; 2]);
                    if !moved(next[0] - at[0], next[1] - at[1]) {
                        return;
                    }
                    ed.form.layout_mut().insert(id, next);
                    cx.notify();
                }
                DragMode::Connect { .. } => {
                    // The pointer is stored only when it redraws, so slow moves add up.
                    let last = ed.canvas.pointer_scene;
                    if last.is_some_and(|p| !moved(scene.x - p.x, scene.y - p.y)) {
                        return;
                    }
                    ed.canvas.pointer_scene = Some(scene);
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, ev: &MouseUpEvent, _, cx| {
                let refused = {
                    let Some(ed) = app.workflows_ui.editing.as_mut() else {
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
                            let connected = ed.form.connect(&from, &target);
                            if connected && ed.selected.as_deref() == Some(from.as_str()) {
                                ed.step_inputs = None;
                            }
                            !connected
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
            cx.listener(|app, _, _, cx| {
                if let Some(ed) = app.workflows_ui.editing.as_mut()
                    && (ed.canvas.drag.take().is_some() || ed.canvas.connecting.take().is_some())
                {
                    cx.notify();
                }
            }),
        )
        .on_scroll(cx.listener(|app, ev: &ScrollEvent, _, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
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
        .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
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
                "tab" if cycle_selection(ed, ev.keystroke.modifiers.shift) => {
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {}
            }
        }))
        .context_menu(move |mut menu, window, cx| {
            // Compute live target at the current right-click position (never a stale frame snapshot).
            let (live_edge, live_scene) = {
                let app = app_ctx_bg.read(cx);
                app.workflows_ui
                    .editing
                    .as_ref()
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
                menu = menu.item(
                    PopupMenuItem::new(remove_edge_label.clone())
                        .icon(theme::icon::TRASH)
                        .danger()
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                    ed.form.disconnect(&from, &to);
                                    ed.canvas.edge = None;
                                    cx.notify();
                                }
                            });
                        }),
                );
            } else {
                for (gi, group) in groups.iter().enumerate() {
                    if gi > 0 {
                        menu = menu.separator();
                    }
                    menu = menu.label(group.title.clone());
                    for item in &group.items {
                        let h = app_ctx_bg.clone();
                        let kind = item.kind;
                        let prof = item.profile.clone();
                        let at = [live_scene.x - CARD.x * 0.5, live_scene.y - CARD.y * 0.5];
                        menu = menu.item(PopupMenuItem::new(item.label.clone()).on_click(
                            move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    let loc = app.locale;
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                        let id =
                                            ed.form.add_node_localized(kind, prof.clone(), at, loc);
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
            }
            menu
        })
        .child(vector_layer)
        .children(card_elements)
        .children(rework_badges)
        .children(forward_badges)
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

pub(super) fn cycle_selection(ed: &mut super::Editing, backwards: bool) -> bool {
    let len = ed.form.nodes.len();
    if len == 0 {
        return false;
    }
    let next_idx = match ed
        .selected
        .as_deref()
        .and_then(|sel| ed.form.nodes.iter().position(|n| n.node.id == sel))
    {
        Some(idx) if backwards => (idx + len - 1) % len,
        Some(idx) => (idx + 1) % len,
        None if backwards => len - 1,
        None => 0,
    };
    let next_id = ed.form.nodes[next_idx].node.id.clone();
    ed.selected = Some(next_id.clone());
    ed.focus = Some(next_id);
    ed.canvas.edge = None;
    ed.step_inputs = None;
    true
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
