//! Pure shape geometry, role-aware color palette, geometric hit-testing, and GPU vector
//! painting for every `NodeKind` on the workflow canvas.

use super::*;
use crate::model::{AgentProfile, NodeKind};
use crate::run::report;

/// Visual geometry class assigned to each `NodeKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NodeShape {
    Diamond,
    AgentCard,
    OctagonGate,
    Hexagon,
    StadiumPill,
    Document,
    Parallelogram,
    TechCard,
}

/// Horizontal slant offset of a `Parallelogram` in scene units.
pub(super) const PARALLELOGRAM_SKEW: f32 = 16.0;
/// Corner chamfer of an `OctagonGate` in scene units.
const OCTAGON_CHAMFER: f32 = 14.0;
/// Side tip inset of a `Hexagon` in scene units.
const HEXAGON_TIP: f32 = 18.0;
/// Dog-ear fold size of a `Document` in scene units.
const DOC_FOLD: f32 = 18.0;

pub(super) fn shape_of(kind: NodeKind) -> NodeShape {
    match kind {
        NodeKind::Condition | NodeKind::OrchestratorDecision => NodeShape::Diamond,
        NodeKind::Agent => NodeShape::AgentCard,
        NodeKind::HumanApproval => NodeShape::OctagonGate,
        NodeKind::DynamicFanout | NodeKind::Loop => NodeShape::Hexagon,
        NodeKind::Join | NodeKind::Integration => NodeShape::StadiumPill,
        NodeKind::File => NodeShape::Document,
        NodeKind::Transform => NodeShape::Parallelogram,
        NodeKind::TestPipeline
        | NodeKind::Command
        | NodeKind::SourceControl
        | NodeKind::GitHub
        | NodeKind::HttpRequest
        | NodeKind::DiscordWebhook => NodeShape::TechCard,
    }
}

/// Logical size `(width, height)` in scene units for a node of `kind`.
pub(super) fn node_size(kind: NodeKind) -> Pt {
    match kind {
        NodeKind::Condition | NodeKind::OrchestratorDecision => Pt::new(196.0, 140.0),
        NodeKind::Agent => Pt::new(232.0, 92.0),
        NodeKind::HumanApproval => Pt::new(208.0, 90.0),
        NodeKind::DynamicFanout | NodeKind::Loop => Pt::new(208.0, 90.0),
        NodeKind::Join => Pt::new(156.0, 58.0),
        NodeKind::Integration => Pt::new(196.0, 66.0),
        NodeKind::File => Pt::new(212.0, 90.0),
        NodeKind::Transform => Pt::new(220.0, 90.0),
        NodeKind::TestPipeline
        | NodeKind::Command
        | NodeKind::SourceControl
        | NodeKind::GitHub
        | NodeKind::HttpRequest
        | NodeKind::DiscordWebhook => Pt::new(216.0, 90.0),
    }
}

/// Left input port position in scene coordinates, flush with the shape's actual left edge.
pub(super) fn input_port(kind: NodeKind, rect: Rect2) -> Pt {
    let mid_y = (rect.min.y + rect.max.y) * 0.5;
    match shape_of(kind) {
        NodeShape::Parallelogram => {
            let skew = PARALLELOGRAM_SKEW.min(rect.width() * 0.2);
            Pt::new(rect.min.x + skew * 0.5, mid_y)
        }
        _ => Pt::new(rect.min.x, mid_y),
    }
}

/// Right output port position in scene coordinates, flush with the shape's actual right edge.
pub(super) fn output_port(kind: NodeKind, rect: Rect2) -> Pt {
    let mid_y = (rect.min.y + rect.max.y) * 0.5;
    match shape_of(kind) {
        NodeShape::Parallelogram => {
            let skew = PARALLELOGRAM_SKEW.min(rect.width() * 0.2);
            Pt::new(rect.max.x - skew * 0.5, mid_y)
        }
        _ => Pt::new(rect.max.x, mid_y),
    }
}

/// Top anchor in scene coordinates (diamond apex or top center), used by rework arcs.
pub(super) fn top_port(rect: Rect2) -> Pt {
    Pt::new(rect.center().x, rect.min.y)
}

/// Anchor on each shape's actual top edge where the breakpoint indicator sits.
pub(super) fn breakpoint_anchor(kind: NodeKind, rect: Rect2) -> Pt {
    match shape_of(kind) {
        NodeShape::Diamond => Pt::new(rect.center().x, rect.min.y),
        NodeShape::Hexagon => {
            let t = HEXAGON_TIP.min(rect.width() * 0.22);
            Pt::new(rect.min.x + t + 10.0, rect.min.y)
        }
        NodeShape::OctagonGate => {
            let c = OCTAGON_CHAMFER.min(rect.width().min(rect.height()) * 0.28);
            Pt::new(rect.min.x + c + 8.0, rect.min.y)
        }
        NodeShape::Parallelogram => {
            let s = PARALLELOGRAM_SKEW.min(rect.width() * 0.2);
            Pt::new(rect.min.x + s + 10.0, rect.min.y)
        }
        NodeShape::StadiumPill => Pt::new(rect.min.x + rect.height() * 0.5, rect.min.y),
        NodeShape::AgentCard | NodeShape::TechCard | NodeShape::Document => {
            Pt::new(rect.min.x + 14.0, rect.min.y)
        }
    }
}

/// Safe inner padding `(left, right, top, bottom)` in scene units keeping all 4 inner corners
/// inside the shape silhouette.
pub(super) fn content_insets(kind: NodeKind) -> (f32, f32, f32, f32) {
    match shape_of(kind) {
        NodeShape::Diamond => (50.0, 50.0, 36.0, 36.0),
        NodeShape::Hexagon => (26.0, 26.0, 10.0, 10.0),
        NodeShape::Parallelogram => (24.0, 24.0, 10.0, 10.0),
        NodeShape::StadiumPill => (20.0, 20.0, 8.0, 8.0),
        NodeShape::OctagonGate => (16.0, 16.0, 10.0, 10.0),
        NodeShape::Document => (14.0, 24.0, 10.0, 10.0),
        NodeShape::AgentCard => (14.0, 12.0, 10.0, 10.0),
        NodeShape::TechCard => (12.0, 12.0, 12.0, 8.0),
    }
}

/// Exact polygon vertices in scene coordinates for polygonal shapes.
pub(super) fn polygon_points(kind: NodeKind, rect: Rect2) -> Vec<Pt> {
    let (x0, y0, x1, y1) = (rect.min.x, rect.min.y, rect.max.x, rect.max.y);
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    match shape_of(kind) {
        NodeShape::Diamond => vec![
            Pt::new(cx, y0),
            Pt::new(x1, cy),
            Pt::new(cx, y1),
            Pt::new(x0, cy),
        ],
        NodeShape::Hexagon => {
            let t = HEXAGON_TIP.min(rect.width() * 0.22);
            vec![
                Pt::new(x0 + t, y0),
                Pt::new(x1 - t, y0),
                Pt::new(x1, cy),
                Pt::new(x1 - t, y1),
                Pt::new(x0 + t, y1),
                Pt::new(x0, cy),
            ]
        }
        NodeShape::OctagonGate => {
            let c = OCTAGON_CHAMFER.min(rect.width().min(rect.height()) * 0.28);
            vec![
                Pt::new(x0 + c, y0),
                Pt::new(x1 - c, y0),
                Pt::new(x1, y0 + c),
                Pt::new(x1, y1 - c),
                Pt::new(x1 - c, y1),
                Pt::new(x0 + c, y1),
                Pt::new(x0, y1 - c),
                Pt::new(x0, y0 + c),
            ]
        }
        NodeShape::Parallelogram => {
            let s = PARALLELOGRAM_SKEW.min(rect.width() * 0.2);
            vec![
                Pt::new(x0 + s, y0),
                Pt::new(x1, y0),
                Pt::new(x1 - s, y1),
                Pt::new(x0, y1),
            ]
        }
        NodeShape::Document => {
            let f = DOC_FOLD.min(rect.width().min(rect.height()) * 0.3);
            vec![
                Pt::new(x0, y0),
                Pt::new(x1 - f, y0),
                Pt::new(x1, y0 + f),
                Pt::new(x1, y1),
                Pt::new(x0, y1),
            ]
        }
        NodeShape::AgentCard | NodeShape::TechCard | NodeShape::StadiumPill => {
            vec![
                Pt::new(x0, y0),
                Pt::new(x1, y0),
                Pt::new(x1, y1),
                Pt::new(x0, y1),
            ]
        }
    }
}

/// Returns `true` when `p` lies inside the visual shape of `kind` within `rect`.
pub(super) fn contains_point(kind: NodeKind, rect: Rect2, p: Pt) -> bool {
    if !rect.contains(p) {
        return false;
    }
    match shape_of(kind) {
        NodeShape::Diamond => {
            let c = rect.center();
            let rx = (rect.width() * 0.5).max(1.0);
            let ry = (rect.height() * 0.5).max(1.0);
            ((p.x - c.x).abs() / rx + (p.y - c.y).abs() / ry) <= 1.0
        }
        NodeShape::StadiumPill => {
            let r = rect.height() * 0.5;
            let left_cx = rect.min.x + r;
            let right_cx = rect.max.x - r;
            if p.x >= left_cx && p.x <= right_cx {
                true
            } else {
                let cx = if p.x < left_cx { left_cx } else { right_cx };
                let cy = rect.center().y;
                let dx = p.x - cx;
                let dy = p.y - cy;
                dx * dx + dy * dy <= r * r
            }
        }
        NodeShape::Hexagon
        | NodeShape::OctagonGate
        | NodeShape::Parallelogram
        | NodeShape::Document => {
            let poly = polygon_points(kind, rect);
            point_in_convex_polygon(&poly, p)
        }
        NodeShape::AgentCard | NodeShape::TechCard => true,
    }
}

fn point_in_convex_polygon(poly: &[Pt], p: Pt) -> bool {
    let mut pos = false;
    let mut neg = false;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross > 0.0 {
            pos = true;
        } else if cross < 0.0 {
            neg = true;
        }
        if pos && neg {
            return false;
        }
    }
    true
}

// ---- Colors & Icons --------------------------------------------------------

/// Linearly blends `base` toward `tint` by `t` in RGB space and returns an opaque color.
pub(super) fn mix_color(base: Hsla, tint: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let b = Rgba::from(base);
    let c = Rgba::from(tint);
    Rgba {
        r: b.r + (c.r - b.r) * t,
        g: b.g + (c.g - b.g) * t,
        b: b.b + (c.b - b.b) * t,
        a: 1.0,
    }
    .into()
}

pub(super) fn with_alpha(mut c: Hsla, alpha: f32) -> Hsla {
    c.a = alpha.clamp(0.0, 1.0);
    c
}

/// High-contrast foreground color for small pill/subtitle text over tinted surfaces.
pub(super) fn accent_text_color(accent: Hsla, text: Hsla, dark: bool) -> Hsla {
    if dark {
        accent
    } else {
        mix_color(accent, text, 0.38)
    }
}

/// Role-aware accent color for an agent profile in Dark or Light mode.
pub(super) fn agent_role_accent(profile: Option<&AgentProfile>, dark: bool) -> Hsla {
    let Some(p) = profile else {
        return rgb(if dark { 0x6D9BFF } else { 0x2563EB }).into();
    };
    let schema = p.output_schema.trim();
    let role = p.role.trim().to_ascii_lowercase();
    if schema == report::PLAN || role == "planner" {
        rgb(if dark { 0x38BDF8 } else { 0x0284C7 }).into()
    } else if schema == report::REVIEW || role == "reviewer" {
        rgb(if dark { 0x34D399 } else { 0x059669 }).into()
    } else if schema == report::DECISION || role == "orchestrator" {
        rgb(if dark { 0xA78BFA } else { 0x7C3AED }).into()
    } else if role == "explorer" {
        rgb(if dark { 0x22D3EE } else { 0x0891B2 }).into()
    } else if role == "test agent" {
        rgb(if dark { 0x4ADE80 } else { 0x16A34A }).into()
    } else {
        rgb(if dark { 0x6D9BFF } else { 0x2563EB }).into()
    }
}

/// Rich semantic accent color for a workflow node kind (ignoring agent profile).
pub(super) fn kind_accent(kind: NodeKind, dark: bool) -> Hsla {
    let hex = match kind {
        NodeKind::Agent => {
            if dark {
                0x6D9BFF
            } else {
                0x2563EB
            }
        }
        NodeKind::Condition => {
            if dark {
                0xA78BFA
            } else {
                0x7C3AED
            }
        }
        NodeKind::OrchestratorDecision => {
            if dark {
                0x818CF8
            } else {
                0x4F46E5
            }
        }
        NodeKind::HumanApproval => {
            if dark {
                0xF5B041
            } else {
                0xD97706
            }
        }
        NodeKind::DynamicFanout => {
            if dark {
                0x2DD4BF
            } else {
                0x0D9488
            }
        }
        NodeKind::Loop => {
            if dark {
                0xE879F9
            } else {
                0xC026D3
            }
        }
        NodeKind::Join => {
            if dark {
                0x94A3B8
            } else {
                0x64748B
            }
        }
        NodeKind::Integration => {
            if dark {
                0x38BDF8
            } else {
                0x0284C7
            }
        }
        NodeKind::File => {
            if dark {
                0x34D399
            } else {
                0x059669
            }
        }
        NodeKind::Transform => {
            if dark {
                0x2DD4BF
            } else {
                0x0F766E
            }
        }
        NodeKind::TestPipeline => {
            if dark {
                0x4ADE80
            } else {
                0x16A34A
            }
        }
        NodeKind::Command => {
            if dark {
                0xFB923C
            } else {
                0xEA580C
            }
        }
        NodeKind::SourceControl | NodeKind::GitHub => {
            if dark {
                0x38BDF8
            } else {
                0x0284C7
            }
        }
        NodeKind::HttpRequest => {
            if dark {
                0x60A5FA
            } else {
                0x2563EB
            }
        }
        NodeKind::DiscordWebhook => {
            if dark {
                0x818CF8
            } else {
                0x5865F2
            }
        }
    };
    rgb(hex).into()
}

/// Lucide icon matched to each `NodeKind` (checking both `output_schema` and `role` for agents).
pub(super) fn node_icon(
    kind: NodeKind,
    profile: Option<&AgentProfile>,
) -> gpui_kit::assets::IconName {
    match kind {
        NodeKind::Agent => {
            let schema = profile.map(|p| p.output_schema.trim()).unwrap_or("");
            let role = profile
                .map(|p| p.role.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if schema == report::PLAN || role == "planner" {
                theme::icon::LIST_TREE
            } else if schema == report::REVIEW || role == "reviewer" {
                theme::icon::EYE
            } else if schema == report::DECISION || role == "orchestrator" {
                theme::icon::SPARKLES
            } else if role == "explorer" {
                theme::icon::COMPASS
            } else if role == "test agent" {
                theme::icon::FLASK
            } else {
                theme::icon::WRENCH
            }
        }
        NodeKind::Condition => theme::icon::ROUTE,
        NodeKind::OrchestratorDecision => theme::icon::SPARKLES,
        NodeKind::HumanApproval => theme::icon::SHIELD_CHECK,
        NodeKind::DynamicFanout => theme::icon::SPLIT,
        NodeKind::Loop => theme::icon::REPEAT,
        NodeKind::Join => theme::icon::MERGE,
        NodeKind::Integration => theme::icon::GIT_MERGE,
        NodeKind::File => theme::icon::FILE_TEXT,
        NodeKind::Transform => theme::icon::SHUFFLE,
        NodeKind::TestPipeline => theme::icon::FLASK,
        NodeKind::Command => theme::icon::TERMINAL,
        NodeKind::SourceControl => theme::icon::GIT_PR,
        NodeKind::GitHub => theme::icon::GIT_BRANCH,
        NodeKind::HttpRequest => gpui_kit::assets::IconName::Globe,
        NodeKind::DiscordWebhook => theme::icon::WEBHOOK,
    }
}

// ---- GPU Path Painting -----------------------------------------------------

/// Data for GPU painting of one workflow node.
#[derive(Clone, Debug)]
pub(super) struct PaintNode {
    pub(super) rect: Rect2,
    pub(super) kind: NodeKind,
    pub(super) accent: Hsla,
    pub(super) border: Hsla,
    pub(super) selected: bool,
    pub(super) hovered: bool,
    pub(super) has_severity: bool,
}

fn build_rounded_poly(
    pb: &mut PathBuilder,
    pts: &[Point<Pixels>],
    corner_r: f32,
    max_ratio: f32,
    bezier_k: f32,
) {
    let n = pts.len();
    if n < 3 {
        return;
    }
    let to_xy = |p: Point<Pixels>| (f32::from(p.x), f32::from(p.y));
    let dpx = gpui_kit::px;
    for i in 0..n {
        let prev = to_xy(pts[(i + n - 1) % n]);
        let curr = to_xy(pts[i]);
        let next = to_xy(pts[(i + 1) % n]);

        let v1 = (prev.0 - curr.0, prev.1 - curr.1);
        let v2 = (next.0 - curr.0, next.1 - curr.1);
        let l1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt().max(1e-3);
        let l2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt().max(1e-3);
        let r = corner_r.min(l1 * max_ratio).min(l2 * max_ratio);

        let a = (curr.0 + v1.0 / l1 * r, curr.1 + v1.1 / l1 * r);
        let b = (curr.0 + v2.0 / l2 * r, curr.1 + v2.1 / l2 * r);
        let c1 = (
            a.0 + (curr.0 - a.0) * bezier_k,
            a.1 + (curr.1 - a.1) * bezier_k,
        );
        let c2 = (
            b.0 + (curr.0 - b.0) * bezier_k,
            b.1 + (curr.1 - b.1) * bezier_k,
        );

        if i == 0 {
            pb.move_to(point(dpx(a.0), dpx(a.1)));
        } else {
            pb.line_to(point(dpx(a.0), dpx(a.1)));
        }
        pb.cubic_bezier_to(
            point(dpx(b.0), dpx(b.1)),
            point(dpx(c1.0), dpx(c1.1)),
            point(dpx(c2.0), dpx(c2.1)),
        );
    }
    pb.close();
}

fn shape_path(
    pb: &mut PathBuilder,
    kind: NodeKind,
    rect: Rect2,
    corner_r: f32,
    to_win: &impl Fn(Pt) -> Point<Pixels>,
    factor: f32,
) {
    match shape_of(kind) {
        NodeShape::StadiumPill => {
            let r = rect.height() * 0.5;
            let pts = [
                to_win(Pt::new(rect.min.x, rect.min.y)),
                to_win(Pt::new(rect.max.x, rect.min.y)),
                to_win(Pt::new(rect.max.x, rect.max.y)),
                to_win(Pt::new(rect.min.x, rect.max.y)),
            ];
            // True circular arc caps matching `contains_point` (kappa ≈ 0.5523).
            build_rounded_poly(pb, &pts, r * factor, 0.5, 0.5523);
        }
        NodeShape::AgentCard | NodeShape::TechCard => {
            let pts = [
                to_win(Pt::new(rect.min.x, rect.min.y)),
                to_win(Pt::new(rect.max.x, rect.min.y)),
                to_win(Pt::new(rect.max.x, rect.max.y)),
                to_win(Pt::new(rect.min.x, rect.max.y)),
            ];
            build_rounded_poly(pb, &pts, corner_r * factor, 0.42, 0.666);
        }
        NodeShape::Document => {
            let pts: Vec<Point<Pixels>> =
                polygon_points(kind, rect).into_iter().map(to_win).collect();
            // Sharp top-right fold matches the dog-ear fill and hit-test polygon cleanly.
            pb.add_polygon(&pts, true);
        }
        NodeShape::Diamond
        | NodeShape::Hexagon
        | NodeShape::OctagonGate
        | NodeShape::Parallelogram => {
            let pts: Vec<Point<Pixels>> =
                polygon_points(kind, rect).into_iter().map(to_win).collect();
            build_rounded_poly(pb, &pts, corner_r * factor, 0.42, 0.666);
        }
    }
}

fn corner_radius_for(kind: NodeKind) -> f32 {
    match shape_of(kind) {
        NodeShape::Diamond => 10.0,
        NodeShape::AgentCard => 12.0,
        NodeShape::OctagonGate => 4.0,
        NodeShape::Hexagon => 6.0,
        NodeShape::StadiumPill => 999.0,
        NodeShape::Document => 6.0,
        NodeShape::Parallelogram => 6.0,
        NodeShape::TechCard => 8.0,
    }
}

/// Camera and theme context passed to GPU node shape painting.
pub(super) struct PaintCtx {
    pub(super) surface: Hsla,
    pub(super) zoom: f32,
    pub(super) ui: f32,
    pub(super) pan: Pt,
    pub(super) origin: Point<Pixels>,
    pub(super) dark: bool,
}

/// Paints a single node's drop shadow, optional glow, opaque tinted fill, shape accent, and border.
pub(super) fn paint_node_shape(window: &mut Window, node: &PaintNode, ctx: &PaintCtx) {
    let (surface, zoom, ui, pan, origin, dark) =
        (ctx.surface, ctx.zoom, ctx.ui, ctx.pan, ctx.origin, ctx.dark);
    let dpx = gpui_kit::px;
    let factor = zoom * ui;
    let ox: f32 = origin.x.into();
    let oy: f32 = origin.y.into();
    let to_win = |p: Pt| {
        point(
            dpx(ox + (p.x - pan.x) * factor),
            dpx(oy + (p.y - pan.y) * factor),
        )
    };
    let shape = shape_of(node.kind);
    let corner_r = corner_radius_for(node.kind);

    // 1. Soft drop shadow shifted slightly down.
    let shadow_rect = Rect2 {
        min: node.rect.min.add(Pt::new(0.0, 4.0)),
        max: node.rect.max.add(Pt::new(0.0, 4.0)),
    };
    let mut shadow_pb = PathBuilder::fill();
    shape_path(
        &mut shadow_pb,
        node.kind,
        shadow_rect,
        corner_r,
        &to_win,
        factor,
    );
    if let Ok(path) = shadow_pb.build() {
        window.paint_path(path, hsla(0.0, 0.0, 0.0, if dark { 0.36 } else { 0.11 }));
    }

    // 2. Selection or hover glow halo.
    if node.selected || node.hovered {
        let halo_alpha = if node.selected {
            if dark { 0.30 } else { 0.22 }
        } else if dark {
            0.16
        } else {
            0.12
        };
        let mut halo_pb = PathBuilder::stroke(dpx((if node.selected { 7.0 } else { 5.0 }) * ui));
        shape_path(
            &mut halo_pb,
            node.kind,
            node.rect,
            corner_r,
            &to_win,
            factor,
        );
        if let Ok(path) = halo_pb.build() {
            window.paint_path(path, with_alpha(node.accent, halo_alpha));
        }
    }

    // 3. Opaque tinted main body fill so lines never bleed through the shape.
    let tint_strength = match (dark, node.selected || node.hovered) {
        (true, true) => 0.21,
        (true, false) => 0.13,
        (false, true) => 0.14,
        (false, false) => 0.08,
    };
    let fill_color = mix_color(surface, node.accent, tint_strength);
    let mut fill_pb = PathBuilder::fill();
    shape_path(
        &mut fill_pb,
        node.kind,
        node.rect,
        corner_r,
        &to_win,
        factor,
    );
    if let Ok(path) = fill_pb.build() {
        window.paint_path(path, fill_color);
    }

    // 4. Shape-specific decorative accent inside the silhouette.
    match shape {
        NodeShape::AgentCard => {
            // Bold vertical left accent bar inside the rounded card.
            let bar = Rect2::from_min_size(
                node.rect.min.add(Pt::new(0.0, 10.0)),
                Pt::new(4.5, (node.rect.height() - 20.0).max(8.0)),
            );
            let mut pb = PathBuilder::fill();
            let pts = [
                to_win(Pt::new(bar.min.x, bar.min.y)),
                to_win(Pt::new(bar.max.x, bar.min.y)),
                to_win(Pt::new(bar.max.x, bar.max.y)),
                to_win(Pt::new(bar.min.x, bar.max.y)),
            ];
            build_rounded_poly(&mut pb, &pts, 2.5 * factor, 0.42, 0.666);
            if let Ok(path) = pb.build() {
                window.paint_path(path, node.accent);
            }
        }
        NodeShape::TechCard => {
            // Colored header accent strip across the top of technical/integration cards.
            let strip = Rect2::from_min_size(
                node.rect.min.add(Pt::new(8.0, 0.0)),
                Pt::new((node.rect.width() - 16.0).max(8.0), 4.0),
            );
            let mut pb = PathBuilder::fill();
            let pts = [
                to_win(Pt::new(strip.min.x, strip.min.y)),
                to_win(Pt::new(strip.max.x, strip.min.y)),
                to_win(Pt::new(strip.max.x, strip.max.y)),
                to_win(Pt::new(strip.min.x, strip.max.y)),
            ];
            build_rounded_poly(&mut pb, &pts, 2.0 * factor, 0.42, 0.666);
            if let Ok(path) = pb.build() {
                window.paint_path(path, node.accent);
            }
        }
        NodeShape::Document => {
            // Folded top-right dog-ear corner.
            let f = DOC_FOLD.min(node.rect.width().min(node.rect.height()) * 0.3);
            let x1 = node.rect.max.x;
            let y0 = node.rect.min.y;
            let fold_pts = [
                to_win(Pt::new(x1 - f, y0)),
                to_win(Pt::new(x1 - f, y0 + f)),
                to_win(Pt::new(x1, y0 + f)),
            ];
            let mut ear = PathBuilder::fill();
            ear.add_polygon(&fold_pts, true);
            if let Ok(path) = ear.build() {
                window.paint_path(
                    path,
                    mix_color(surface, node.accent, if dark { 0.34 } else { 0.22 }),
                );
            }
            let mut crease = PathBuilder::stroke(dpx(1.25 * ui));
            crease.move_to(fold_pts[0]);
            crease.line_to(fold_pts[1]);
            crease.line_to(fold_pts[2]);
            if let Ok(path) = crease.build() {
                window.paint_path(path, with_alpha(node.accent, 0.55));
            }
        }
        NodeShape::OctagonGate
        | NodeShape::Diamond
        | NodeShape::Hexagon
        | NodeShape::Parallelogram => {
            // Subtle inner geometric frame accentuating the silhouette.
            let inset = if shape == NodeShape::OctagonGate {
                5.0
            } else {
                6.0
            };
            let inner = Rect2 {
                min: node.rect.min.add(Pt::new(inset, inset)),
                max: node.rect.max.sub(Pt::new(inset, inset)),
            };
            if inner.width() > 24.0 && inner.height() > 24.0 {
                let mut inner_pb = PathBuilder::stroke(dpx(1.0 * ui));
                if shape == NodeShape::OctagonGate {
                    inner_pb = inner_pb.dash_array(&[dpx(4.0 * ui), dpx(3.0 * ui)]);
                }
                shape_path(
                    &mut inner_pb,
                    node.kind,
                    inner,
                    (corner_r - 2.0).max(2.0),
                    &to_win,
                    factor,
                );
                if let Ok(path) = inner_pb.build() {
                    let a = if shape == NodeShape::OctagonGate {
                        if dark { 0.42 } else { 0.35 }
                    } else if dark {
                        0.26
                    } else {
                        0.20
                    };
                    window.paint_path(path, with_alpha(node.accent, a));
                }
            }
        }
        NodeShape::StadiumPill => {
            // Subtle inner pill band for visual polish.
            let inner = node.rect.expand(-4.0);
            if inner.width() > 16.0 && inner.height() > 16.0 {
                let mut inner_pb = PathBuilder::stroke(dpx(1.0 * ui));
                shape_path(&mut inner_pb, node.kind, inner, 999.0, &to_win, factor);
                if let Ok(path) = inner_pb.build() {
                    window.paint_path(
                        path,
                        with_alpha(node.accent, if dark { 0.25 } else { 0.18 }),
                    );
                }
            }
        }
    }

    // 5. Crisp primary outline stroke.
    let stroke_w = if node.selected || node.has_severity {
        2.25
    } else if node.hovered {
        2.0
    } else {
        1.5
    };
    let mut border_pb = PathBuilder::stroke(dpx(stroke_w * ui));
    shape_path(
        &mut border_pb,
        node.kind,
        node.rect,
        corner_r,
        &to_win,
        factor,
    );
    if let Ok(path) = border_pb.build() {
        window.paint_path(path, node.border);
    }
}
