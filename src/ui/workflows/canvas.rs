//! The interactive workflow graph canvas in GPUI: procedural dot-grid, GPU cubic Bézier
//! dependency curves (`PathBuilder`) tinted by semantic branch/source color, top-anchored
//! dashed rework arcs, red cycle highlighting, distinct GPU vector node silhouettes per
//! `NodeKind`, role-aware agent colors, searchable catalog popover,
//! pan/zoom, floating toolbars, context menus, and Mermaid export.

pub(super) mod geometry;
mod layout;
mod nodes;
mod paint;
mod picker;
mod shapes;

use crate::theme::px;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{FlowForm, NodeForm, Port, catalog, issue_text, leaves_below, ports, stages};
use crate::app::SaioApp;
use crate::flow::{FlowIssue, IssueCode, Severity};
use crate::i18n::Locale;
use crate::model::{AgentProfile, FlowNode, NodeKind, SpawnPolicy, StartWhen, clamp_position};
use crate::run::dynamic::loops;
use crate::theme::{self, Tone};

use geometry::*;
use gpui_kit::component::Disableable as _;
use layout::bounds;
use layout::*;
use paint::{PaintEdge, Scene};
use shapes::{PaintNode, with_alpha};

pub use geometry::State;
pub(super) use layout::card_rects as geometry_cards;
pub use layout::fill_missing;

// ---- Render ----------------------------------------------------------------

/// Gives the canvas the keyboard when it appears, on opening the editor or coming back to it, so
/// its shortcuts work without a click. A focused text field keeps the keyboard, and an open dialog
/// or palette only postpones it.
fn focus_when_shown(handle: &FocusHandle, dialog: bool, window: &mut Window, cx: &mut App) {
    // Element state lives only while it is drawn every frame: it is new on each appearance.
    let pending = window.use_keyed_state(ElementId::from(handle), cx, |_, _| true);
    if dialog || !*pending.read(cx) {
        return;
    }
    let handle = handle.clone();
    // After the frame, when focus has left whatever is no longer drawn.
    window.defer(cx, move |window, cx| {
        if !window.has_focused_input(cx) {
            window.focus(&handle, cx);
        }
        pending.update(cx, |pending, _| *pending = false);
    });
}

pub fn render(
    app: &mut SaioApp,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let dark = cx.theme().is_dark();
    let picker_input = picker::ensure_picker_input(app, window, cx);

    // Rebuild derived geometry only after an edit, a card move, new agents or a language change.
    let (
        (cards, dep_edges, edge_badges, edge_tones, rework_arcs, cycles, metas),
        zoom,
        pan,
        selected,
        marquee,
        hovered_id,
        selected_edge,
        connecting,
        connecting_port,
        snap_target,
        pointer_scene,
        picker_open,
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
        let (cards, edges, badges, tones, rework, cycles, metas) = (
            geometry.cards.clone(),
            geometry.edges.clone(),
            geometry.edge_badges.clone(),
            geometry.edge_tones.clone(),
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
        let kinds: HashMap<&str, NodeKind> =
            metas.iter().map(|m| (m.id.as_str(), m.kind)).collect();
        let snap = ed.canvas.connecting.as_deref().and_then(|from| {
            let ptr = ed.canvas.pointer_scene?;
            drop_target_typed(&cards, &kinds, from, ptr, ed.canvas.zoom).map(str::to_owned)
        });
        (
            (cards, edges, badges, tones, rework, cycles, metas),
            ed.canvas.zoom,
            ed.canvas.pan,
            ed.selected.members().clone(),
            match ed.canvas.drag {
                Some(DragMode::Marquee { start, end, .. }) => Some(Rect2::spanning(start, end)),
                _ => None,
            },
            ed.canvas.hovered_node.clone(),
            ed.canvas.edge.clone(),
            ed.canvas.connecting.clone(),
            ed.canvas.port,
            snap,
            ed.canvas.pointer_scene,
            ed.canvas.picker_open,
            fh,
        )
    };

    let dialog = app.modal_active() || app.palette.open;
    focus_when_shown(&focus_handle, dialog, window, cx);

    let danger_color = theme::tone_colors(Tone::Danger, cx).fg;
    let warn_color = theme::tone_colors(Tone::Warning, cx).fg;
    let success_color = theme::tone_colors(Tone::Success, cx).fg;
    let info_color = theme::tone_colors(Tone::Info, cx).fg;
    let dot_color = if dark {
        hsla(0.0, 0.0, 1.0, 0.11)
    } else {
        hsla(0.0, 0.0, 0.0, 0.13)
    };
    let ui = theme::scale(cx);

    // Build GPU paint node descriptors and source-accent map.
    let rects_map: HashMap<&str, Rect2> = cards.iter().map(|(id, r)| (id.as_str(), *r)).collect();
    let mut accent_map: HashMap<String, Hsla> = HashMap::with_capacity(metas.len());
    let paint_nodes: Vec<PaintNode> = metas
        .iter()
        .filter_map(|meta| {
            let &rect = rects_map.get(meta.id.as_str())?;
            let accent = if meta.kind == NodeKind::Agent {
                shapes::agent_role_accent(meta.profile.as_ref(), dark)
            } else {
                shapes::kind_accent(meta.kind, dark)
            };
            accent_map.insert(meta.id.clone(), accent);
            let is_selected = selected.contains(&meta.id);
            let is_hovered = hovered_id.as_deref() == Some(meta.id.as_str());
            let border = if is_selected {
                accent
            } else if meta.worst == Some(Severity::Error) {
                danger_color
            } else if meta.worst == Some(Severity::Warning) {
                warn_color
            } else if is_hovered {
                accent
            } else {
                with_alpha(accent, if dark { 0.58 } else { 0.48 })
            };
            Some(PaintNode {
                rect,
                kind: meta.kind,
                accent,
                border,
                selected: is_selected,
                hovered: is_hovered,
                has_severity: meta.worst.is_some(),
            })
        })
        .collect();

    let paint_edges: Vec<PaintEdge> = dep_edges
        .iter()
        .map(|edge| {
            let (from_id, to_id) = (&edge.from_id, &edge.to_id);
            let tone = edge_tones
                .get(&(from_id.clone(), to_id.clone()))
                .copied()
                .unwrap_or(Tone::Neutral);
            let source_accent = accent_map.get(from_id).copied().unwrap_or(s.secondary);
            PaintEdge {
                from_id: from_id.clone(),
                to_id: to_id.clone(),
                from: edge.from,
                to: edge.to,
                below: edge.below,
                tone,
                source_accent,
            }
        })
        .collect();

    let paint_connecting = connecting.as_ref().and_then(|from| {
        let from_meta = metas.iter().find(|m| m.id == *from)?;
        let from_rect = *rects_map.get(from.as_str())?;
        let below = from_meta
            .ports
            .iter()
            .any(|p| p.below && p.port == connecting_port);
        let start = exit_point(from_meta.kind, from_rect, below);
        let end = snap_target
            .as_ref()
            .and_then(|tid| {
                let tm = metas.iter().find(|m| m.id == *tid)?;
                let tr = *rects_map.get(tid.as_str())?;
                Some(shapes::input_port(tm.kind, tr))
            })
            .or(pointer_scene)
            .unwrap_or(start);
        Some((start, end, below))
    });

    let scene = Scene {
        zoom,
        ui,
        pan,
        dark,
        dot_color,
        surface: s.surface,
        muted: s.muted,
        secondary: s.secondary,
        accent: s.accent,
        success: success_color,
        info: info_color,
        danger: danger_color,
        warning: warn_color,
        rework: rework_arcs.clone(),
        edges: Rc::new(paint_edges),
        nodes: Rc::new(paint_nodes),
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

    // Screen-space collision boxes for edge pills.
    let card_screens: Vec<Rect2> = cards
        .iter()
        .map(|(_, rect)| Rect2 {
            min: Pt::new((rect.min.x - pan.x) * zoom, (rect.min.y - pan.y) * zoom),
            max: Pt::new((rect.max.x - pan.x) * zoom, (rect.max.y - pan.y) * zoom),
        })
        .collect();
    let mut placed_pills: Vec<Rect2> = Vec::new();

    let mut pill_badge =
        |at: Pt, text: String, tone: Tone, arc_below: Option<bool>| -> AnyElement {
            let anchor = Pt::new((at.x - pan.x) * zoom, (at.y - pan.y) * zoom);
            let (pill_size, pill_font, pill_px, pill_py) = pill_metrics(&text, zoom);
            let center = if let Some(below) = arc_below {
                place_rework_badge_screen(anchor, pill_size, below)
            } else {
                place_badge_screen(anchor, pill_size, &card_screens, &placed_pills)
            };
            let half = pill_size.scale(0.5);
            placed_pills.push(Rect2 {
                min: Pt::new(center.x - half.x, center.y - half.y),
                max: Pt::new(center.x + half.x, center.y + half.y),
            });
            let (bg, border, fg) = if tone == Tone::Neutral {
                (s.elevated, s.border_strong, s.secondary)
            } else {
                let tc = theme::tone_colors(tone, cx);
                (tc.bg, tc.border, tc.fg)
            };
            div()
                .absolute()
                .left(px(center.x - half.x))
                .top(px(center.y - half.y))
                .rounded_full()
                .bg(s.canvas)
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

    let rework_badges: Vec<AnyElement> = rework_arcs
        .iter()
        .map(|rw| {
            let mid = sample(&arc_curve(rw), 2)[1];
            pill_badge(mid, rw.label.clone(), rw.tone, Some(rw.below))
        })
        .collect();
    let forward_badges: Vec<AnyElement> = edge_badges
        .iter()
        .map(|(mid, badge)| pill_badge(*mid, badge.text.clone(), badge.tone, None))
        .collect();

    let node_elements = nodes::render_nodes(
        &nodes::NodeRenderCtx {
            cards: &cards,
            metas: &metas,
            zoom,
            pan,
            dark,
            selected: &selected,
            hovered_id: hovered_id.as_deref(),
            connecting: connecting.as_deref(),
            connecting_port,
            snap_target: snap_target.as_deref(),
            danger_color,
            warn_color,
            focus_handle: &focus_handle,
        },
        loc,
        &s,
        cx,
    );

    let picker_el = if picker_open {
        picker_input
            .as_ref()
            .map(|inp| picker::render_picker(app, inp, cx))
    } else {
        None
    };

    let (can_undo, can_redo) = app
        .workflows_ui
        .editing
        .as_ref()
        .map_or((false, false), |ed| {
            (ed.history.can_undo(), ed.history.can_redo())
        });
    let time_button = |undo: bool, enabled: bool, cx: &mut Context<SaioApp>| {
        let (id, icon, tip) = if undo {
            ("wf-canvas-undo", theme::icon::UNDO, "workflows.canvas.undo")
        } else {
            ("wf-canvas-redo", theme::icon::REDO, "workflows.canvas.redo")
        };
        Button::new(id)
            .debug_selector(move || id.into())
            .secondary()
            .xsmall()
            .icon(icon)
            .tooltip(loc.text(tip).to_owned())
            .disabled(!enabled)
            .on_click(cx.listener(move |app, _, _, cx| {
                if app.workflows_ui.time_travel(undo) {
                    cx.notify();
                }
            }))
    };

    // Floating top-left toolbar.
    let floating_toolbar = h_flex()
        .absolute()
        .top(px(12.0))
        .left(px(12.0))
        .items_center()
        .gap(px(6.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(cx.listener(|app, _, _, cx| {
            cx.stop_propagation();
            if let Some(ed) = app.workflows_ui.editing.as_mut()
                && ed.canvas.hovered_node.take().is_some()
            {
                cx.notify();
            }
        }))
        .child(
            Button::new("wf-canvas-add")
                .primary()
                .xsmall()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.add_step").to_owned())
                .dropdown_caret(true)
                .on_click(cx.listener(|app, _, window, cx| {
                    let opening = app
                        .workflows_ui
                        .editing
                        .as_ref()
                        .is_some_and(|ed| !ed.canvas.picker_open);
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                        if opening {
                            ed.canvas.hovered_node = None;
                        }
                        picker::set_picker_open(ed, opening, window, cx);
                    }
                    if opening && let Some(inp) = picker::ensure_picker_input(app, window, cx) {
                        inp.update(cx, |s, cx| s.focus(window, cx));
                    }
                    cx.notify();
                })),
        )
        .child(time_button(true, can_undo, cx))
        .child(time_button(false, can_redo, cx))
        .child(
            Button::new("wf-canvas-layout")
                .secondary()
                .xsmall()
                .icon(theme::icon::LAYOUT_GRID)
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
        .on_mouse_move(cx.listener(|app, _, _, cx| {
            cx.stop_propagation();
            if let Some(ed) = app.workflows_ui.editing.as_mut()
                && ed.canvas.hovered_node.take().is_some()
            {
                cx.notify();
            }
        }))
        .child(
            div()
                .px(px(4.0))
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.canvas.hint").to_owned()),
        )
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

    let app_ctx_bg = cx.entity().clone();
    let remove_edge_label = loc.text("workflows.canvas.remove_edge").to_owned();
    let paste_label = loc.text("workflows.selection.paste").to_owned();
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
        .on_hover(cx.listener(|app, over: &bool, _, cx| {
            if !*over
                && let Some(ed) = app.workflows_ui.editing.as_mut()
                && ed.canvas.hovered_node.take().is_some()
            {
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, ev: &MouseDownEvent, window, cx| {
                window.focus(&fh_bg, cx);
                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                    picker::set_picker_open(ed, false, window, cx);
                    let scene = ed.canvas.screen_to_scene(ev.position);
                    if ev.modifiers.shift {
                        ed.press_marquee(scene);
                    } else {
                        ed.canvas.edge = edge_at(&ed.form, scene, ed.canvas.zoom);
                        ed.selected.only(None);
                        ed.canvas.drag = Some(DragMode::Pan {
                            last_screen: Pt::new(ev.position.x.into(), ev.position.y.into()),
                        });
                    }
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
                let mut changed =
                    ed.canvas.drag.take().is_some() || ed.canvas.connecting.take().is_some();
                let next_hover = if ed.canvas.picker_open {
                    None
                } else {
                    ed.canvas.geometry.as_ref().and_then(|g| {
                        g.cards.iter().rev().find_map(|(id, rect)| {
                            let &kind = g.kinds.get(id)?;
                            shapes::contains_point(kind, *rect, scene).then(|| id.clone())
                        })
                    })
                };
                if next_hover != ed.canvas.hovered_node {
                    ed.canvas.hovered_node = next_hover;
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
                return;
            }
            let Some(drag) = ed.canvas.drag.clone() else {
                return;
            };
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
                DragMode::Node { .. } | DragMode::Marquee { .. } => {
                    if ed.drag_to(scene) {
                        cx.notify();
                    }
                }
                DragMode::Connect { .. } => {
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
            cx.listener(move |app, ev: &MouseUpEvent, _, cx| {
                let refused = {
                    let Some(ed) = app.workflows_ui.editing.as_mut() else {
                        return;
                    };
                    let drag = ed.canvas.drag.take();
                    ed.release_drag(&drag);
                    let connecting = ed.canvas.connecting.take();
                    if let (Some(DragMode::Connect { from }), Some(_)) | (_, Some(from)) =
                        (drag, connecting)
                    {
                        let scene = ed.canvas.screen_to_scene(ev.position);
                        let cards = card_rects(&ed.form);
                        let kinds = node_kinds_index(&ed.form);
                        if let Some(target) =
                            drop_target_typed(&cards, &kinds, &from, scene, ed.canvas.zoom)
                                .map(str::to_owned)
                        {
                            let connected = ed.form.connect_port(&from, ed.canvas.port, &target);
                            if connected {
                                let agents = ed.agents.clone().unwrap_or_default();
                                ed.form.connected(&from, &target, &agents, loc);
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
        .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _window, cx| {
            // Bound here, not globally, so a focused text field copies and pastes its own text.
            let held = ev.keystroke.modifiers;
            let blocked = |ed: &super::Editing| ed.confirm_leave || ed.canvas.picker_open;
            if (held.control || held.platform)
                && !held.shift
                && !held.alt
                && matches!(ev.keystroke.key.as_str(), "c" | "v")
                && !app.workflows_ui.editing.as_ref().is_some_and(blocked)
            {
                if ev.keystroke.key == "c" {
                    app.workflows_ui.copy_steps(None);
                } else {
                    app.workflows_ui.paste_steps(None);
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            if ed.confirm_leave || ed.canvas.picker_open {
                return;
            }
            match ev.keystroke.key.as_str() {
                "delete" | "backspace" => {
                    if let Some((from, to)) = ed.canvas.edge.take() {
                        ed.form.disconnect(&from, &to);
                        cx.notify();
                    } else if ed.delete_selected() {
                        cx.notify();
                    }
                }
                "escape" => {
                    cx.stop_propagation();
                    let connecting = ed.canvas.connecting.take().is_some();
                    // A drag under way would otherwise select again on the next move.
                    ed.canvas.drag = None;
                    if !connecting {
                        ed.selected.only(None);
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
            let (live_edge, live_scene) = {
                let app = app_ctx_bg.read(cx);
                app.workflows_ui
                    .editing
                    .as_ref()
                    .map(|ed| {
                        let scene = ed.canvas.screen_to_scene(window.mouse_position());
                        (edge_at(&ed.form, scene, ed.canvas.zoom), scene)
                    })
                    .unwrap_or((None, Pt::ZERO))
            };
            if live_edge.is_none() && app_ctx_bg.read(cx).workflows_ui.clipboard.is_some() {
                let h = app_ctx_bg.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(paste_label.clone()).on_click(move |_, window, cx| {
                            h.update(cx, |app, cx| {
                                app.workflows_ui.paste_steps(Some(live_scene));
                                app.workflows_ui.focus_canvas(window, cx);
                                cx.notify();
                            });
                        }),
                    )
                    .separator();
            }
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
                for (gi, group) in catalog::grouped_catalog().into_iter().enumerate() {
                    if gi > 0 {
                        menu = menu.separator();
                    }
                    menu = menu.label(loc.text(group.title_key).to_owned());
                    for kind in group.kinds {
                        let h = app_ctx_bg.clone();
                        let icon = shapes::node_icon(kind, None);
                        let label = loc
                            .text(&format!("workflows.kind.{}", kind.key()))
                            .to_owned();
                        let sz = shapes::node_size(kind);
                        let at = [live_scene.x - sz.x * 0.5, live_scene.y - sz.y * 0.5];
                        menu = menu.item(PopupMenuItem::new(label).icon(icon).on_click(
                            move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    let loc = app.locale;
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                        let id = ed.form.add_node_localized(kind, None, at, loc);
                                        ed.selected.only(Some(id));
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
        .children(node_elements)
        .children(marquee.map(|area| {
            div()
                .debug_selector(|| "wf-marquee".into())
                .absolute()
                .left(px((area.min.x - pan.x) * zoom))
                .top(px((area.min.y - pan.y) * zoom))
                .w(px(area.width() * zoom))
                .h(px(area.height() * zoom))
                .bg(with_alpha(info_color, 0.12))
                .border_1()
                .border_color(info_color)
        }))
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
        .when_some(picker_el, |canvas_div, el| canvas_div.child(el))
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
    ed.selected.only(Some(next_id.clone()));
    ed.focus = Some(next_id);
    ed.canvas.edge = None;
    ed.step_inputs = None;
    true
}

pub(super) fn remove_step_from_ed(ed: &mut super::Editing, id: &str) {
    if let Some(pos) = ed.form.nodes.iter().position(|n| n.node.id == id) {
        ed.form.remove_node(pos);
        ed.selected.retain(|selected| selected != id);
        if ed.canvas.hovered_node.as_deref() == Some(id) {
            ed.canvas.hovered_node = None;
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
