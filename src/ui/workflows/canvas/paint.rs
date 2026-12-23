//! Paints the canvas background, rework arcs, colored dependency curves, GPU vector node shapes,
//! and the active connection drag preview.

use super::shapes::{self, PaintNode, mix_color};
use super::*;

/// Most dots the grid paints, so a zoomed out canvas stays cheap.
const DOT_BUDGET: f32 = 1200.0;

/// One painted forward dependency edge carrying its semantic tone and source node accent.
#[derive(Clone, Debug)]
pub(super) struct PaintEdge {
    pub(super) from_id: String,
    pub(super) to_id: String,
    pub(super) from: Pt,
    pub(super) to: Pt,
    pub(super) below: bool,
    pub(super) tone: Tone,
    pub(super) source_accent: Hsla,
}

/// Everything `paint` draws, owned so the paint closure can outlive the render.
pub(super) struct Scene {
    pub(super) zoom: f32,
    pub(super) ui: f32,
    pub(super) pan: Pt,
    pub(super) dark: bool,
    pub(super) dot_color: Hsla,
    pub(super) surface: Hsla,
    pub(super) muted: Hsla,
    pub(super) secondary: Hsla,
    pub(super) accent: Hsla,
    pub(super) success: Hsla,
    pub(super) info: Hsla,
    pub(super) danger: Hsla,
    pub(super) warning: Hsla,
    pub(super) rework: Rc<Vec<ReworkArc>>,
    pub(super) edges: Rc<Vec<PaintEdge>>,
    pub(super) nodes: Rc<Vec<PaintNode>>,
    pub(super) cycles: Rc<HashSet<(String, String)>>,
    pub(super) selected_edge: Option<(String, String)>,
    pub(super) connecting: Option<(Pt, Pt, bool)>,
}

fn paint_arrow(
    window: &mut Window,
    pts: [Point<Pixels>; 4],
    stroke_width: f32,
    color: Hsla,
    dashed: bool,
    ui: f32,
) {
    let dpx = gpui_kit::px;
    let mut pb = PathBuilder::stroke(dpx(stroke_width * ui));
    if dashed {
        pb = pb.dash_array(&[dpx(6.0 * ui), dpx(5.0 * ui)]);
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
            point(dpx(tip.x), dpx(tip.y)),
            point(dpx(base.x + across.x), dpx(base.y + across.y)),
            point(dpx(base.x - across.x), dpx(base.y - across.y)),
        ],
        true,
    );
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

/// Scene distance between grid dots: 24, doubled while the visible area would need more than
/// `DOT_BUDGET` dots. `view` is the visible area in scene units.
pub(super) fn dot_step(zoom: f32, view: Pt) -> f32 {
    let mut step = if zoom < 0.45 { 48.0 } else { 24.0 };
    while (view.x / step + 2.0) * (view.y / step + 2.0) > DOT_BUDGET {
        step *= 2.0;
    }
    step
}

pub(super) fn paint(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window) {
    let origin = bounds.origin;
    let vw: f32 = bounds.size.width.into();
    let vh: f32 = bounds.size.height.into();
    let dpx = gpui_kit::px;
    let (zoom, ui, pan) = (scene.zoom, scene.ui, scene.pan);
    let factor = zoom * ui;
    let to_win = |p: Pt| -> Point<Pixels> {
        let ox: f32 = origin.x.into();
        let oy: f32 = origin.y.into();
        point(
            dpx(ox + (p.x - pan.x) * factor),
            dpx(oy + (p.y - pan.y) * factor),
        )
    };

    // 1. Procedural dot-grid background in scene space.
    let step = dot_step(zoom, Pt::new(vw / factor, vh / factor));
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
                    point(wp.x - dpx(ui), wp.y - dpx(ui)),
                    size(dpx(2.0 * ui), dpx(2.0 * ui)),
                ),
                scene.dot_color,
            ));
            x += step;
        }
        y += step;
    }

    // 2. Dashed ways back, clearing intermediate nodes.
    for rw in scene.rework.iter() {
        let c = arc_curve(rw);
        let pts = [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])];
        let color = match rw.tone {
            Tone::Warning => scene.warning,
            Tone::Info => scene.info,
            _ => scene.muted,
        };
        paint_arrow(window, pts, 1.75, color, true, ui);
    }

    // 3. Dependency curves (red cycles > selected accent > semantic branch tone > source-tinted).
    for edge in scene.edges.iter() {
        let c = curve(edge.from, edge.to, edge.below);
        let in_cycle = scene
            .cycles
            .contains(&(edge.from_id.clone(), edge.to_id.clone()));
        let is_sel = scene
            .selected_edge
            .as_ref()
            .is_some_and(|(f, t)| f == &edge.from_id && t == &edge.to_id);
        let (width, color) = if in_cycle {
            (2.5, scene.danger)
        } else if is_sel {
            (3.0, scene.accent)
        } else {
            match edge.tone {
                Tone::Success => (2.15, scene.success),
                Tone::Warning => (2.15, scene.warning),
                Tone::Info => (2.15, scene.info),
                Tone::Danger => (2.15, scene.danger),
                Tone::Neutral => (1.85, mix_color(scene.secondary, edge.source_accent, 0.35)),
            }
        };
        let pts = [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])];
        paint_arrow(window, pts, width, color, false, ui);
    }

    // 4. GPU vector node shapes (drawn above edges so opaque tinted bodies mask curve endpoints).
    let pctx = shapes::PaintCtx {
        surface: scene.surface,
        zoom,
        ui,
        pan,
        origin,
        dark: scene.dark,
    };
    for node in scene.nodes.iter() {
        shapes::paint_node_shape(window, node, &pctx);
    }

    // 5. Live connection drag preview.
    if let Some((start, end, below)) = scene.connecting {
        let c = curve(start, end, below);
        let pts = [to_win(c[0]), to_win(c[1]), to_win(c[2]), to_win(c[3])];
        paint_arrow(window, pts, 2.25, scene.accent, false, ui);
    }
}
