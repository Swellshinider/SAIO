//! The interactive workflow graph canvas in GPUI: procedural dot-grid, GPU cubic Bézier
//! dependency curves (`PathBuilder`), dashed rework arcs, red cycle highlighting, draggable
//! elevated node cards with semantic left accents, circular connection ports with snapping,
//! pan/zoom, floating toolbars, context menus, and Mermaid export.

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

/// Pure 2D point in logical scene coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }

    pub fn scale(self, k: f32) -> Self {
        Self::new(self.x * k, self.y * k)
    }

    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    pub fn distance(self, other: Self) -> f32 {
        self.sub(other).length_sq().sqrt()
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    pub fn normalized(self) -> Self {
        let len = self.length_sq().sqrt();
        if len == 0.0 {
            Self::new(1.0, 0.0)
        } else {
            Self::new(self.x / len, self.y / len)
        }
    }
}

/// Pure axis-aligned rectangle in logical scene coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect2 {
    pub min: Pt,
    pub max: Pt,
}

impl Rect2 {
    pub fn from_min_size(min: Pt, size: Pt) -> Self {
        Self {
            min,
            max: min.add(size),
        }
    }

    pub fn width(self) -> f32 {
        self.max.x - self.min.x
    }

    pub fn height(self) -> f32 {
        self.max.y - self.min.y
    }

    pub fn center(self) -> Pt {
        Pt::new(
            (self.min.x + self.max.x) * 0.5,
            (self.min.y + self.max.y) * 0.5,
        )
    }

    pub fn left_center(self) -> Pt {
        Pt::new(self.min.x, (self.min.y + self.max.y) * 0.5)
    }

    pub fn right_center(self) -> Pt {
        Pt::new(self.max.x, (self.min.y + self.max.y) * 0.5)
    }

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: Pt::new(self.min.x.min(other.min.x), self.min.y.min(other.min.y)),
            max: Pt::new(self.max.x.max(other.max.x), self.max.y.max(other.max.y)),
        }
    }

    pub fn expand(self, delta: f32) -> Self {
        Self {
            min: Pt::new(self.min.x - delta, self.min.y - delta),
            max: Pt::new(self.max.x + delta, self.max.y + delta),
        }
    }

    pub fn expand_xy(self, dx: f32, dy: f32) -> Self {
        Self {
            min: Pt::new(self.min.x - dx, self.min.y - dy),
            max: Pt::new(self.max.x + dx, self.max.y + dy),
        }
    }

    #[cfg(test)]
    pub fn is_finite(self) -> bool {
        self.min.x.is_finite()
            && self.min.y.is_finite()
            && self.max.x.is_finite()
            && self.max.y.is_finite()
    }
}

/// Logical size of a step card.
pub const CARD: Pt = Pt::new(212.0, 82.0);
/// Distance between columns and rows in automatic layout.
pub const COLUMN: f32 = 272.0;
pub const ROW: f32 = 118.0;
const PORT_RADIUS: f32 = 5.0;
/// Screen-space snap distance to an input port at 100% zoom.
const SNAP: f32 = 24.0;
/// Screen-space click distance to select an arrow at 100% zoom.
const EDGE_REACH: f32 = 6.0;
pub const ZOOM: RangeInclusive<f32> = 0.25..=1.5;
const MARGIN: f32 = 56.0;
const MIN_VIEW: Pt = Pt::new(900.0, 560.0);

#[derive(Clone, Debug)]
enum DragMode {
    Pan { last_screen: Pt },
    Node { id: String, offset: Pt },
    Connect { from: String },
}

/// Camera and interaction state kept by the canvas between renders.
pub struct State {
    /// Scene coordinate mapped to the top-left of the canvas viewport.
    pub pan: Pt,
    /// Current camera zoom factor within `ZOOM`.
    pub zoom: f32,
    /// When `true`, the next render fits the camera to all cards.
    pub fit_pending: bool,
    /// Selected dependency arrow `(from, to)`.
    pub edge: Option<(String, String)>,
    /// Step ID an arrow is currently being dragged from.
    pub connecting: Option<String>,
    /// Last known pointer position in scene coordinates.
    pub pointer_scene: Option<Pt>,
    /// Last measured canvas viewport bounds in window pixels.
    pub viewport_bounds: Bounds<Pixels>,
    drag: Option<DragMode>,
    focus_handle: Option<FocusHandle>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            pan: Pt::ZERO,
            zoom: 1.0,
            fit_pending: true,
            edge: None,
            connecting: None,
            pointer_scene: None,
            viewport_bounds: Bounds::default(),
            drag: None,
            focus_handle: None,
        }
    }
}

impl State {
    pub fn copy_camera_from(&mut self, other: &Self) {
        self.pan = other.pan;
        self.zoom = other.zoom;
        self.fit_pending = other.fit_pending;
    }

    pub fn screen_to_scene(&self, screen: Point<Pixels>) -> Pt {
        let ox: f32 = self.viewport_bounds.origin.x.into();
        let oy: f32 = self.viewport_bounds.origin.y.into();
        let sx: f32 = screen.x.into();
        let sy: f32 = screen.y.into();
        Pt::new(
            self.pan.x + (sx - ox) / self.zoom,
            self.pan.y + (sy - oy) / self.zoom,
        )
    }

    pub fn viewport_center_scene(&self) -> Pt {
        let w: f32 = self.viewport_bounds.size.width.into();
        let h: f32 = self.viewport_bounds.size.height.into();
        if w <= 1.0 || h <= 1.0 {
            return Pt::new(120.0, 120.0);
        }
        Pt::new(
            self.pan.x + (w * 0.5) / self.zoom,
            self.pan.y + (h * 0.5) / self.zoom,
        )
    }

    pub fn fit_to(&mut self, cards: &[(String, Rect2)]) {
        let w: f32 = self.viewport_bounds.size.width.into();
        let h: f32 = self.viewport_bounds.size.height.into();
        let vw = if w > 40.0 { w } else { 900.0 };
        let vh = if h > 40.0 { h } else { 560.0 };
        let target = bounds(cards);
        let z = (vw / target.width())
            .min(vh / target.height())
            .clamp(*ZOOM.start(), *ZOOM.end());
        self.zoom = z;
        let center = target.center();
        self.pan = Pt::new(center.x - (vw * 0.5) / z, center.y - (vh * 0.5) / z);
        self.fit_pending = false;
    }

    pub fn center_on(&mut self, scene_center: Pt) {
        let w: f32 = self.viewport_bounds.size.width.into();
        let h: f32 = self.viewport_bounds.size.height.into();
        let vw = if w > 40.0 { w } else { 900.0 };
        let vh = if h > 40.0 { h } else { 560.0 };
        self.pan = Pt::new(
            scene_center.x - (vw * 0.5) / self.zoom,
            scene_center.y - (vh * 0.5) / self.zoom,
        );
    }

    pub fn zoom_at(&mut self, factor: f32, anchor_screen: Point<Pixels>) {
        let before = self.screen_to_scene(anchor_screen);
        let next = (self.zoom * factor).clamp(*ZOOM.start(), *ZOOM.end());
        self.zoom = next;
        let ox: f32 = self.viewport_bounds.origin.x.into();
        let oy: f32 = self.viewport_bounds.origin.y.into();
        let sx: f32 = anchor_screen.x.into();
        let sy: f32 = anchor_screen.y.into();
        self.pan = Pt::new(before.x - (sx - ox) / next, before.y - (sy - oy) / next);
    }
}

// ---- Pure functions --------------------------------------------------------

pub fn auto_layout(nodes: &[FlowNode]) -> BTreeMap<String, [f32; 2]> {
    let mut layout = BTreeMap::new();
    for (column, stage) in stages(nodes).iter().enumerate() {
        for (row, id) in stage.iter().enumerate() {
            layout.insert((*id).to_owned(), [column as f32 * COLUMN, row as f32 * ROW]);
        }
    }
    layout
}

pub fn fill_missing(layout: &mut BTreeMap<String, [f32; 2]>, nodes: &[FlowNode]) {
    layout.retain(|id, at| match clamp_position(*at) {
        Some(clamped) => {
            *at = clamped;
            nodes.iter().any(|n| n.id == *id)
        }
        None => false,
    });
    if nodes.iter().any(|n| !layout.contains_key(&n.id)) {
        for (id, at) in auto_layout(nodes) {
            layout.entry(id).or_insert(at);
        }
    }
}

pub fn port_pos(card: Rect2, output: bool) -> Pt {
    if output {
        card.right_center()
    } else {
        card.left_center()
    }
}

pub fn drop_target<'a>(
    cards: &'a [(String, Rect2)],
    from: &str,
    pointer: Pt,
    zoom: f32,
) -> Option<&'a str> {
    let others = || cards.iter().filter(|(id, _)| id != from);
    others()
        .map(|(id, card)| (id, port_pos(*card, false).distance(pointer)))
        .filter(|(_, distance)| *distance <= SNAP / zoom)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id.as_str())
        .or_else(|| {
            others()
                .find(|(_, card)| card.contains(pointer))
                .map(|(id, _)| id.as_str())
        })
}

fn curve(from: Pt, to: Pt) -> [Pt; 4] {
    let reach = Pt::new(((to.x - from.x).abs() * 0.5).max(40.0), 0.0);
    [from, from.add(reach), to.sub(reach), to]
}

fn arc(from: Pt, to: Pt) -> [Pt; 4] {
    let out = Pt::new(60.0, 0.0);
    let lift = Pt::new(0.0, -120.0);
    [from, from.add(out).add(lift), to.sub(out).add(lift), to]
}

fn sample(c: &[Pt; 4], steps: usize) -> Vec<Pt> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            c[0].scale(u * u * u)
                .add(c[1].scale(3.0 * u * u * t))
                .add(c[2].scale(3.0 * u * t * t))
                .add(c[3].scale(t * t * t))
        })
        .collect()
}

fn distance_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let ab = b.sub(a);
    let length_sq = ab.length_sq();
    let t = if length_sq == 0.0 {
        0.0
    } else {
        (p.sub(a).dot(ab) / length_sq).clamp(0.0, 1.0)
    };
    p.distance(a.add(ab.scale(t)))
}

pub fn edge_hit(from: Pt, to: Pt, pointer: Pt, zoom: f32) -> bool {
    sample(&curve(from, to), 16)
        .windows(2)
        .any(|w| distance_to_segment(pointer, w[0], w[1]) <= EDGE_REACH / zoom)
}

pub fn cycle_edges(issues: &[FlowIssue]) -> HashSet<(String, String)> {
    let mut edges = HashSet::new();
    for issue in issues.iter().filter(|i| i.code == IssueCode::Cycle) {
        for (name, path) in &issue.params {
            if *name == "path" {
                let ids: Vec<&str> = path.split(" > ").collect();
                edges.extend(ids.windows(2).map(|w| (w[1].to_owned(), w[0].to_owned())));
            }
        }
    }
    edges
}

pub fn mermaid(form: &FlowForm) -> String {
    let index = |id: &str| form.nodes.iter().position(|n| n.node.id == id);
    let mut out = String::from("flowchart LR\n");
    for (i, form) in form.nodes.iter().enumerate() {
        let label = format!("{} \u{b7} {}", form.node.id, form.node.kind.key());
        out += &format!("    n{i}[\"{}\"]\n", label.replace('"', "#quot;"));
    }
    for (to, form) in form.nodes.iter().enumerate() {
        for from in form.node.depends_on.iter().filter_map(|d| index(d)) {
            out += &format!("    n{from} --> n{to}\n");
        }
    }
    for edge in &form.edges {
        if let (Some(from), Some(to)) = (index(&edge.from), index(&edge.to)) {
            out += &format!("    n{from} -.->|rework \u{d7}{}| n{to}\n", edge.max_loops);
        }
    }
    out
}

pub fn card_rects(form: &FlowForm) -> Vec<(String, Rect2)> {
    form.nodes
        .iter()
        .filter_map(|n| {
            let at = form.layout.get(&n.node.id)?;
            Some((
                n.node.id.clone(),
                Rect2::from_min_size(Pt::new(at[0], at[1]), CARD),
            ))
        })
        .collect()
}

pub fn bounds(cards: &[(String, Rect2)]) -> Rect2 {
    let all = cards
        .iter()
        .map(|(_, r)| *r)
        .reduce(Rect2::union)
        .unwrap_or_else(|| Rect2::from_min_size(Pt::ZERO, CARD))
        .expand(MARGIN);
    let dx = ((MIN_VIEW.x - all.width()) * 0.5).max(0.0);
    let dy = ((MIN_VIEW.y - all.height()) * 0.5).max(0.0);
    all.expand_xy(dx, dy)
}

fn dependency_edges(form: &FlowForm, cards: &[(String, Rect2)]) -> Vec<(String, String, Pt, Pt)> {
    let card = |id: &str| cards.iter().find(|(c, _)| c == id).map(|(_, r)| *r);
    let mut out = Vec::new();
    for node in &form.nodes {
        for dep in &node.node.depends_on {
            if let (Some(from), Some(to)) = (card(dep), card(&node.node.id)) {
                out.push((
                    dep.clone(),
                    node.node.id.clone(),
                    port_pos(from, true),
                    port_pos(to, false),
                ));
            }
        }
    }
    out
}

#[derive(Clone)]
struct AddItem {
    label: String,
    kind: NodeKind,
    profile: Option<String>,
}

fn add_items(agents: &[AgentProfile], loc: Locale) -> Vec<AddItem> {
    let mut items: Vec<AddItem> = agents
        .iter()
        .filter(|a| a.enabled)
        .map(|a| AddItem {
            label: loc.format("workflows.canvas.add_agent", &[("name", &a.name)]),
            kind: NodeKind::Agent,
            profile: Some(a.id.clone()),
        })
        .collect();
    if items.is_empty() {
        items.push(AddItem {
            label: loc.text("workflows.canvas.no_profile").to_owned(),
            kind: NodeKind::Agent,
            profile: None,
        });
    }
    items.extend(
        NodeKind::ALL
            .iter()
            .filter(|kind| **kind != NodeKind::Agent)
            .map(|kind| AddItem {
                label: loc
                    .text(&format!("workflows.kind.{}", kind.key()))
                    .to_owned(),
                kind: *kind,
                profile: None,
            }),
    );
    items
}

fn kind_accent(kind: NodeKind, cx: &App) -> Hsla {
    let s = theme::surfaces(cx);
    match kind {
        NodeKind::Agent => s.accent,
        NodeKind::HumanApproval => theme::tone_colors(Tone::Warning, cx).fg,
        NodeKind::TestPipeline => theme::tone_colors(Tone::Success, cx).fg,
        NodeKind::OrchestratorDecision => s.running,
        NodeKind::Integration | NodeKind::SourceControl => theme::tone_colors(Tone::Info, cx).fg,
        NodeKind::DynamicFanout | NodeKind::Join => theme::tone_colors(Tone::Neutral, cx).fg,
    }
}

struct CardMeta {
    id: String,
    kind: NodeKind,
    kind_label: String,
    spawn: Option<String>,
    agent: Option<String>,
    worst: Option<Severity>,
    issues: usize,
    tip: String,
}

fn card_meta(
    node: &NodeForm,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    loc: Locale,
) -> CardMeta {
    let node = &node.node;
    let mine: Vec<&FlowIssue> = issues
        .iter()
        .filter(|i| i.node_id.as_deref() == Some(&node.id))
        .collect();
    let worst = if mine.iter().any(|i| i.severity == Severity::Error) {
        Some(Severity::Error)
    } else {
        mine.first().map(|i| i.severity)
    };
    let agent = (node.kind == NodeKind::Agent).then(|| {
        match node
            .profile_id
            .as_ref()
            .and_then(|p| agents.iter().find(|a| a.id == *p))
        {
            Some(a) if a.enabled => a.name.clone(),
            Some(a) => loc.format("workflows.profile_disabled", &[("name", &a.name)]),
            None if node.profile_id.is_some() => loc.text("workflows.agent_missing").to_owned(),
            None => loc.text("common.none").to_owned(),
        }
    });
    let kind_label = loc
        .text(&format!("workflows.kind.{}", node.kind.key()))
        .to_owned();
    let spawn =
        (node.spawn.policy != SpawnPolicy::Fixed || node.spawn.max_instances > 1).then(|| {
            let key = format!("workflows.spawn.{}", node.spawn.policy.key());
            format!("{} \u{d7}{}", loc.text(&key), node.spawn.max_instances)
        });
    CardMeta {
        id: node.id.clone(),
        kind: node.kind,
        kind_label,
        spawn,
        agent,
        worst,
        issues: mine.len(),
        tip: mine
            .iter()
            .map(|i| issue_text(loc, i))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

// ---- GPU Painting Helpers --------------------------------------------------

fn paint_arrow(
    window: &mut Window,
    pts: [Point<Pixels>; 4],
    stroke_width: f32,
    color: Hsla,
    dashed: bool,
) {
    let mut pb = PathBuilder::stroke(px(stroke_width));
    if dashed {
        pb = pb.dash_array(&[px(6.0), px(5.0)]);
    }
    pb.move_to(pts[0]);
    pb.cubic_bezier_to(pts[3], pts[1], pts[2]);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }

    let tip = Pt::new(pts[3].x.into(), pts[3].y.into());
    let ctrl = Pt::new(pts[2].x.into(), pts[2].y.into());
    let along = tip.sub(ctrl).normalized();
    let across = Pt::new(-along.y, along.x).scale(5.0);
    let base = tip.sub(along.scale(10.0));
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
                    let was_empty = ed.canvas.viewport_bounds.size.width <= px(1.0);
                    ed.canvas.viewport_bounds = bounds;
                    if was_empty && bounds.size.width > px(40.0) {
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
            let to_win = |p: Pt| -> Point<Pixels> {
                let ox: f32 = origin.x.into();
                let oy: f32 = origin.y.into();
                point(px(ox + (p.x - pan.x) * zoom), px(oy + (p.y - pan.y) * zoom))
            };

            // 1. Procedural dot-grid background in scene space.
            let step = if zoom < 0.45 { 48.0 } else { 24.0 };
            let start_x = (pan.x / step).floor() * step;
            let end_x = pan.x + vw / zoom + step;
            let start_y = (pan.y / step).floor() * step;
            let end_y = pan.y + vh / zoom + step;
            let mut y = start_y;
            while y <= end_y {
                let mut x = start_x;
                while x <= end_x {
                    let wp = to_win(Pt::new(x, y));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(wp.x - px(1.0), wp.y - px(1.0)),
                            size(px(2.0), px(2.0)),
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
                    let dx = (cur.x - last_screen.x) / ed.canvas.zoom;
                    let dy = (cur.y - last_screen.y) / ed.canvas.zoom;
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
            let delta = ev.delta.pixel_delta(px(24.0));
            let dx: f32 = delta.x.into();
            let dy: f32 = delta.y.into();
            if ev.modifiers.control || ev.modifiers.platform {
                let factor = (1.0 + dy * 0.0025).clamp(0.75, 1.33);
                ed.canvas.zoom_at(factor, ev.position);
            } else {
                ed.canvas.pan = Pt::new(
                    ed.canvas.pan.x - dx / ed.canvas.zoom,
                    ed.canvas.pan.y - dy / ed.canvas.zoom,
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
mod tests {
    use super::*;
    use crate::flow::{IssueCode, Severity};
    use crate::model::{FlowSettings, ReworkEdge};
    use crate::ui::workflows::NodeForm;
    use core::prelude::v1::test;

    fn node(id: &str, deps: &[&str]) -> FlowNode {
        let mut node = FlowNode::new(id, NodeKind::Join);
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        node
    }

    fn form(nodes: &[FlowNode], edges: Vec<ReworkEdge>) -> FlowForm {
        FlowForm {
            name: "f".into(),
            description: String::new(),
            nodes: nodes
                .iter()
                .map(|node| NodeForm {
                    node: node.clone(),
                    expiry: 0,
                    commands: String::new(),
                    options: String::new(),
                    brief: String::new(),
                })
                .collect(),
            edges,
            settings: FlowSettings::default(),
            layout: BTreeMap::new(),
        }
    }

    #[test]
    fn auto_layout_puts_a_stage_in_a_column() {
        let chain = [node("a", &[]), node("b", &["a"]), node("c", &["b"])];
        let layout = auto_layout(&chain);
        assert_eq!(layout["a"], [0.0, 0.0]);
        assert_eq!(layout["b"], [COLUMN, 0.0]);
        assert_eq!(layout["c"], [2.0 * COLUMN, 0.0]);

        let diamond = [
            node("plan", &[]),
            node("build", &["plan"]),
            node("review", &["plan"]),
            node("gate", &["build", "review"]),
        ];
        let layout = auto_layout(&diamond);
        assert_eq!(layout["build"], [COLUMN, 0.0]);
        assert_eq!(layout["review"], [COLUMN, ROW]);
        assert_eq!(layout["gate"], [2.0 * COLUMN, 0.0]);

        let cycle = [node("a", &["b"]), node("b", &["a"])];
        assert_eq!(auto_layout(&cycle).len(), 2);
        assert!(auto_layout(&[]).is_empty());
    }

    #[test]
    fn fill_missing_keeps_saved_positions_and_forgets_gone_steps() {
        let nodes = [node("a", &[]), node("b", &["a"])];
        let mut layout = BTreeMap::from([
            ("a".to_owned(), [7.0, 9.0]),
            ("gone".to_owned(), [1.0, 1.0]),
        ]);
        fill_missing(&mut layout, &nodes);
        assert_eq!(layout["a"], [7.0, 9.0]);
        assert_eq!(layout["b"], [COLUMN, 0.0]);
        assert!(!layout.contains_key("gone"));
        let before = layout.clone();
        fill_missing(&mut layout, &nodes);
        assert_eq!(layout, before);
    }

    #[test]
    fn dropping_snaps_to_a_nearby_input_port_or_a_card_under_the_pointer() {
        let card = |x: f32| Rect2::from_min_size(Pt::new(x, 0.0), CARD);
        let cards = vec![
            ("a".to_owned(), card(0.0)),
            ("b".to_owned(), card(300.0)),
            ("c".to_owned(), card(600.0)),
        ];
        let port_b = port_pos(cards[1].1, false);
        let near = port_b.add(Pt::new(-20.0, 0.0));
        assert_eq!(drop_target(&cards, "a", near, 1.0), Some("b"));
        assert_eq!(drop_target(&cards, "a", near, 1.5), None);
        assert_eq!(
            drop_target(&cards, "a", port_b.add(Pt::new(-40.0, 0.0)), 0.5),
            Some("b")
        );
        assert_eq!(
            drop_target(&cards, "a", cards[2].1.center(), 1.0),
            Some("c")
        );
        assert_eq!(drop_target(&cards, "b", cards[1].1.center(), 1.0), None);
        assert_eq!(drop_target(&cards, "a", Pt::new(250.0, 500.0), 1.0), None);
    }

    #[test]
    fn a_click_hits_an_arrow_within_reach_at_any_zoom() {
        let (from, to) = (Pt::new(0.0, 0.0), Pt::new(200.0, 100.0));
        let middle = sample(&curve(from, to), 2)[1];
        assert!(edge_hit(from, to, middle, 1.0));
        assert!(edge_hit(from, to, middle.add(Pt::new(0.0, 5.0)), 1.0));
        assert!(!edge_hit(from, to, middle.add(Pt::new(0.0, 12.0)), 1.0));
        assert!(edge_hit(from, to, middle.add(Pt::new(0.0, 10.0)), 0.5));
        assert!(!edge_hit(from, to, middle.add(Pt::new(0.0, 40.0)), 0.5));
        assert!(!edge_hit(from, to, Pt::new(500.0, 500.0), 1.0));
    }

    #[test]
    fn cycle_edges_read_the_path_of_the_cycle_issues() {
        let issue = |code, path: &str| FlowIssue {
            code,
            severity: Severity::Error,
            node_id: None,
            params: vec![("path", path.to_owned())],
        };
        let issues = [
            issue(IssueCode::Cycle, "a > b > c > a"),
            issue(IssueCode::NoTerminal, "x > y"),
        ];
        let edges = cycle_edges(&issues);
        let expect: HashSet<(String, String)> = [("b", "a"), ("c", "b"), ("a", "c")]
            .iter()
            .map(|(f, t)| (f.to_string(), t.to_string()))
            .collect();
        assert_eq!(edges, expect);
        assert!(cycle_edges(&[]).is_empty());
    }

    #[test]
    fn mermaid_lists_steps_dependencies_and_rework_edges() {
        let mut quoted = node("say \"hi\"", &["plan"]);
        quoted.kind = NodeKind::Agent;
        let nodes = [
            node("plan", &[]),
            quoted,
            node("gate", &["plan", "say \"hi\"", "ghost"]),
        ];
        let rework = vec![ReworkEdge {
            from: "gate".into(),
            to: "plan".into(),
            max_loops: 3,
        }];
        let text = mermaid(&form(&nodes, rework));
        let expected = "flowchart LR\n\
            \x20   n0[\"plan \u{b7} join\"]\n\
            \x20   n1[\"say #quot;hi#quot; \u{b7} agent\"]\n\
            \x20   n2[\"gate \u{b7} join\"]\n\
            \x20   n0 --> n1\n\
            \x20   n0 --> n2\n\
            \x20   n1 --> n2\n\
            \x20   n2 -.->|rework \u{d7}3| n0\n";
        assert_eq!(text, expected);
    }

    #[test]
    fn reach_scales_with_the_zoom_at_both_extremes() {
        let card = |x: f32| Rect2::from_min_size(Pt::new(x, 0.0), CARD);
        let cards = vec![("a".to_owned(), card(0.0)), ("b".to_owned(), card(1000.0))];
        let port_b = port_pos(cards[1].1, false);
        assert_eq!(
            drop_target(&cards, "a", port_b.add(Pt::new(-90.0, 0.0)), *ZOOM.start()),
            Some("b")
        );
        assert_eq!(
            drop_target(&cards, "a", port_b.add(Pt::new(-100.0, 0.0)), *ZOOM.start()),
            None
        );
        assert_eq!(
            drop_target(&cards, "a", port_b.add(Pt::new(-15.0, 0.0)), *ZOOM.end()),
            Some("b")
        );
        assert_eq!(
            drop_target(&cards, "a", port_b.add(Pt::new(-20.0, 0.0)), *ZOOM.end()),
            None
        );
    }

    #[test]
    fn positions_that_are_far_or_not_numbers_are_made_safe() {
        let nodes = [node("a", &[]), node("b", &["a"]), node("c", &["b"])];
        let mut layout = BTreeMap::from([
            ("a".to_owned(), [1e38, -1e38]),
            ("b".to_owned(), [f32::NAN, 0.0]),
            ("c".to_owned(), [f32::NEG_INFINITY, 5.0]),
        ]);
        fill_missing(&mut layout, &nodes);
        let limit = crate::model::LAYOUT_LIMIT;
        assert_eq!(layout["a"], [limit, -limit]);
        assert_eq!(layout["b"], [COLUMN, 0.0]);
        assert_eq!(layout["c"], [2.0 * COLUMN, 0.0]);
        let cards = card_rects(&FlowForm {
            layout,
            ..form(&nodes, vec![])
        });
        let all = bounds(&cards);
        assert!(all.is_finite() && all.width() > 0.0);
        assert!(bounds(&[]).is_finite());
    }
}
