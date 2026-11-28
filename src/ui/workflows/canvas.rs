//! The workflow canvas: the steps as cards the operator can move, the dependencies as arrows.
//!
//! An arrow from A to B means `B.depends_on` contains A, so nothing new is stored but the
//! position of each card (`FlowForm::layout`). `flow::validate` stays the only authority on
//! whether the result is a valid flow: a cycle can be drawn, and the arrows on it turn red.
//! Everything that is not painting is a pure function with a test below.

use std::collections::{BTreeMap, HashSet};
use std::ops::RangeInclusive;

use eframe::egui::{
    self, Align2, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
    emath::TSTransform,
};

use super::{Editing, FlowForm, NodeForm, issue_text, stages};
use crate::flow::{FlowIssue, IssueCode, Severity};
use crate::i18n::Locale;
use crate::model::{AgentProfile, FlowNode, NodeKind, SpawnPolicy, clamp_position};
use crate::theme::{self, Palette, icon};

/// The size of a step's card.
const CARD: Vec2 = Vec2::new(200.0, 76.0);
/// Distance between the columns and the rows of the automatic layout.
const COLUMN: f32 = 260.0;
const ROW: f32 = 110.0;
const PORT_RADIUS: f32 = 5.0;
/// The side of the square that grabs a port.
const PORT_HIT: f32 = 16.0;
/// How near the pointer must be to an input port, in points at 100% zoom, to snap to it.
const SNAP: f32 = 24.0;
/// How near a click must be to an arrow, in points at 100% zoom, to select it.
const EDGE_REACH: f32 = 6.0;
const ZOOM: RangeInclusive<f32> = 0.25..=1.5;
const MARGIN: f32 = 48.0;
const MIN_VIEW: Vec2 = Vec2::new(900.0, 560.0);

/// What the canvas needs to remember between frames, apart from the steps and their positions.
pub struct State {
    /// The part of the canvas in view. Empty until the first frame fits it to the steps.
    pub view: Rect,
    /// The selected arrow, as (step it comes from, step that waits for it).
    pub edge: Option<(String, String)>,
    /// The step an arrow is being dragged from.
    pub connecting: Option<String>,
    /// Where the canvas was drawn last frame.
    pub area: Rect,
    menu: Menu,
}

impl Default for State {
    fn default() -> Self {
        Self {
            view: Rect::ZERO,
            edge: None,
            connecting: None,
            area: Rect::ZERO,
            menu: Menu::Background(Pos2::ZERO),
        }
    }
}

/// What the right click that opened the context menu was on.
enum Menu {
    Background(Pos2),
    Edge(String, String),
}

/// What the canvas asks of the editor around it.
#[derive(Default)]
pub struct CanvasAction {
    /// The Mermaid text was copied to the clipboard.
    pub copied: bool,
    /// An arrow was dropped on a step it cannot be connected to (it is already there).
    pub refused: bool,
}

// ---- Pure functions --------------------------------------------------------

/// A position for every step: a column per stage (see `stages`) and a row per step in it.
/// Rework edges are ignored.
pub fn auto_layout(nodes: &[FlowNode]) -> BTreeMap<String, [f32; 2]> {
    let mut layout = BTreeMap::new();
    for (column, stage) in stages(nodes).iter().enumerate() {
        for (row, id) in stage.iter().enumerate() {
            layout.insert((*id).to_owned(), [column as f32 * COLUMN, row as f32 * ROW]);
        }
    }
    layout
}

/// Gives every step without a position its automatic one, and forgets positions of steps that
/// are gone or are not numbers. Far positions are clamped to `LAYOUT_LIMIT`.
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

/// Where an arrow leaves (`output`, right side) or enters (left side) a card.
pub fn port_pos(card: Rect, output: bool) -> Pos2 {
    if output {
        card.right_center()
    } else {
        card.left_center()
    }
}

/// The step an arrow dragged from `from` and dropped at `pointer` connects to: the one whose
/// input port is nearest within `SNAP / zoom`, else the one whose card is under the pointer.
pub fn drop_target<'a>(
    cards: &'a [(String, Rect)],
    from: &str,
    pointer: Pos2,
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

/// The curve of a dependency arrow, as the four points of a cubic Bézier.
fn curve(from: Pos2, to: Pos2) -> [Pos2; 4] {
    let reach = Vec2::new(((to.x - from.x).abs() / 2.0).max(40.0), 0.0);
    [from, from + reach, to - reach, to]
}

/// The curve of a rework arrow: an arc above the cards, back to an earlier step.
fn arc(from: Pos2, to: Pos2) -> [Pos2; 4] {
    let (out, lift) = (Vec2::new(60.0, 0.0), Vec2::new(0.0, -120.0));
    [from, from + out + lift, to - out + lift, to]
}

fn sample(c: &[Pos2; 4], steps: usize) -> Vec<Pos2> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            (c[0].to_vec2() * (u * u * u)
                + c[1].to_vec2() * (3.0 * u * u * t)
                + c[2].to_vec2() * (3.0 * u * t * t)
                + c[3].to_vec2() * (t * t * t))
                .to_pos2()
        })
        .collect()
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let length_sq = ab.length_sq();
    let t = if length_sq == 0.0 {
        0.0
    } else {
        ((p - a).dot(ab) / length_sq).clamp(0.0, 1.0)
    };
    p.distance(a + ab * t)
}

/// Whether a click at `pointer` is on the arrow from `from` to `to`.
pub fn edge_hit(from: Pos2, to: Pos2, pointer: Pos2, zoom: f32) -> bool {
    sample(&curve(from, to), 16)
        .windows(2)
        .any(|w| distance_to_segment(pointer, w[0], w[1]) <= EDGE_REACH / zoom)
}

/// The arrows on a cycle, as (from, to) like `State::edge`. Read from the cycle issues, whose
/// path `a > b > a` says that `a` waits for `b` and `b` waits for `a`.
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

/// The flow as a Mermaid flowchart, to paste into a document or an issue.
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

// ---- Painting and input ----------------------------------------------------

/// One thing the operator asked for with the toolbar or a menu. It is applied after the frame.
enum Act {
    Add(NodeKind, Option<String>, Option<Pos2>),
    AutoLayout,
    Fit,
    Remove(String),
    Disconnect(String, String),
    Mermaid,
}

/// One entry of the "Add step" menus: a kind, and the agent for an agent step.
struct AddItem {
    label: String,
    kind: NodeKind,
    profile: Option<String>,
}

/// One entry per enabled agent and one per other kind, so a click picks both.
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

fn card_rects(form: &FlowForm) -> Vec<(String, Rect)> {
    form.nodes
        .iter()
        .filter_map(|n| {
            let at = form.layout.get(&n.node.id)?;
            Some((
                n.node.id.clone(),
                Rect::from_min_size(Pos2::new(at[0], at[1]), CARD),
            ))
        })
        .collect()
}

/// The part of the canvas that shows every card, and at least `MIN_VIEW` so that a few cards
/// are not blown up.
fn bounds(cards: &[(String, Rect)]) -> Rect {
    let all = cards
        .iter()
        .map(|(_, r)| *r)
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::from_min_size(Pos2::ZERO, CARD))
        .expand(MARGIN);
    all.expand2(((MIN_VIEW - all.size()) / 2.0).max(Vec2::ZERO))
}

/// The dependency arrows as (from, to, where they leave, where they enter).
fn edges(form: &FlowForm, cards: &[(String, Rect)]) -> Vec<(String, String, Pos2, Pos2)> {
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

fn arrow(ui: &egui::Ui, c: &[Pos2; 4], stroke: Stroke, dashed: bool) {
    let points = sample(c, 24);
    let painter = ui.painter();
    if dashed {
        painter.extend(Shape::dashed_line(&points, stroke, 6.0, 5.0));
    } else {
        painter.add(Shape::line(points, stroke));
    }
    let tip = c[3];
    let along = (c[3] - c[2]).normalized();
    let across = Vec2::new(-along.y, along.x) * 5.0;
    let base = tip - along * 10.0;
    painter.add(Shape::convex_polygon(
        vec![tip, base + across, base - across],
        stroke.color,
        Stroke::NONE,
    ));
}

/// What a card shows.
struct CardView {
    id: String,
    kind: String,
    spawn: Option<String>,
    agent: Option<String>,
    worst: Option<Severity>,
    issues: usize,
    /// The issues of the step, one per line, for the hover text of the marker.
    tip: String,
    /// What assistive technology reads for the card.
    label: String,
    selected: bool,
    focused: bool,
}

fn card_view(
    node: &NodeForm,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    loc: Locale,
) -> CardView {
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
    let kind = loc
        .text(&format!("workflows.kind.{}", node.kind.key()))
        .to_owned();
    let spawn =
        (node.spawn.policy != SpawnPolicy::Fixed || node.spawn.max_instances > 1).then(|| {
            let key = format!("workflows.spawn.{}", node.spawn.policy.key());
            format!("{} \u{d7}{}", loc.text(&key), node.spawn.max_instances)
        });
    let mut label = vec![node.id.clone(), kind.clone()];
    label.extend(agent.clone());
    if !mine.is_empty() {
        let count = mine.len().to_string();
        label.push(loc.format("workflows.canvas.issues", &[("count", &count)]));
    }
    CardView {
        id: node.id.clone(),
        kind,
        spawn,
        agent,
        worst,
        issues: mine.len(),
        tip: mine
            .iter()
            .map(|i| issue_text(loc, i))
            .collect::<Vec<_>>()
            .join("\n"),
        label: label.join(", "),
        selected: false,
        focused: false,
    }
}

/// Paints a card, and returns the rect of its issue marker.
fn draw_card(ui: &egui::Ui, p: &Palette, rect: Rect, v: &CardView) -> Rect {
    let painter = ui.painter();
    let border = match (v.selected, v.worst) {
        (true, _) => Stroke::new(2.5, p.primary),
        (_, Some(Severity::Error)) => Stroke::new(2.0, p.danger),
        (_, Some(Severity::Warning)) => Stroke::new(2.0, p.warning),
        _ => Stroke::new(1.0, p.border_strong),
    };
    painter.rect(rect, 10.0, p.surface, border, StrokeKind::Inside);
    if v.focused {
        painter.rect_stroke(
            rect.expand(3.0),
            12.0,
            Stroke::new(2.0, p.primary),
            StrokeKind::Outside,
        );
    }
    let clip = painter.with_clip_rect(rect.shrink(2.0).intersect(painter.clip_rect()));
    let (left, top) = (rect.left() + 12.0, rect.top() + 8.0);
    let marker = Rect::from_min_size(
        Pos2::new(rect.right() - 46.0, top - 2.0),
        Vec2::new(40.0, 20.0),
    );
    if let Some(severity) = v.worst {
        let color = if severity == Severity::Error {
            p.danger
        } else {
            p.warning
        };
        clip.text(
            marker.right_center(),
            Align2::RIGHT_CENTER,
            format!("{} {}", icon::WARNING, v.issues),
            FontId::proportional(13.0),
            color,
        );
    }
    clip.text(
        Pos2::new(left, top),
        Align2::LEFT_TOP,
        &v.id,
        FontId::new(15.0, theme::semibold_family()),
        p.text,
    );
    let mut x = left;
    let chips = std::iter::once(v.kind.as_str()).chain(v.spawn.as_deref());
    for text in chips {
        let galley = clip.layout_no_wrap(text.to_owned(), FontId::proportional(11.0), p.secondary);
        let chip = Rect::from_min_size(
            Pos2::new(x, rect.top() + 30.0),
            galley.size() + Vec2::new(14.0, 6.0),
        );
        clip.rect_filled(chip, 255.0, p.raised);
        clip.galley(chip.min + Vec2::new(7.0, 3.0), galley, p.secondary);
        x = chip.right() + 4.0;
    }
    if let Some(agent) = &v.agent {
        clip.text(
            Pos2::new(left, rect.top() + 54.0),
            Align2::LEFT_TOP,
            agent,
            FontId::proportional(12.0),
            p.muted,
        );
    }
    marker
}

fn port(ui: &egui::Ui, p: &Palette, at: Pos2, lit: bool) {
    let (fill, stroke) = if lit {
        (p.primary, Stroke::new(2.0, p.primary_text))
    } else {
        (p.surface, Stroke::new(1.5, p.secondary))
    };
    ui.painter().circle(at, PORT_RADIUS, fill, stroke);
}

/// The toolbar above the canvas. Fills `act` with what was asked.
fn toolbar(ui: &mut egui::Ui, loc: Locale, items: &[AddItem], act: &mut Option<Act>) {
    ui.horizontal(|ui| {
        let label = theme::labeled(icon::PLUS, loc.text("workflows.add_step"));
        ui.menu_button(label, |ui| {
            for item in items {
                if ui.button(&item.label).clicked() {
                    *act = Some(Act::Add(item.kind, item.profile.clone(), None));
                    ui.close();
                }
            }
        });
        for (key, wanted) in [
            ("workflows.canvas.auto_layout", Act::AutoLayout),
            ("workflows.canvas.fit", Act::Fit),
            ("workflows.canvas.mermaid", Act::Mermaid),
        ] {
            if ui.add(theme::secondary_button(loc.text(key))).clicked() {
                *act = Some(wanted);
            }
        }
        let hint = theme::muted(ui, loc.text("workflows.canvas.hint")).small();
        ui.add(egui::Label::new(hint).truncate());
    });
}

fn apply(ed: &mut Editing, act: Act, out: &mut CanvasAction, ctx: &egui::Context) {
    match act {
        Act::Add(kind, profile, at) => {
            let at = at.unwrap_or_else(|| ed.canvas.view.center()) - CARD / 2.0;
            ed.selected = Some(ed.form.add_node(kind, profile, [at.x, at.y]));
            ed.canvas.edge = None;
        }
        Act::AutoLayout => {
            ed.form.layout = auto_layout(&ed.form.flow_nodes());
            ed.canvas.view = Rect::ZERO;
        }
        Act::Fit => ed.canvas.view = Rect::ZERO,
        Act::Remove(id) => {
            if let Some(index) = ed.form.nodes.iter().position(|n| n.node.id == id) {
                ed.form.remove_node(index);
            }
            for slot in [&mut ed.selected, &mut ed.canvas.connecting] {
                if slot.as_deref() == Some(id.as_str()) {
                    *slot = None;
                }
            }
            if matches!(&ed.canvas.edge, Some((f, t)) if *f == id || *t == id) {
                ed.canvas.edge = None;
            }
        }
        Act::Disconnect(from, to) => {
            ed.form.disconnect(&from, &to);
            if ed.canvas.edge == Some((from, to)) {
                ed.canvas.edge = None;
            }
        }
        Act::Mermaid => {
            ctx.copy_text(mermaid(&ed.form));
            out.copied = true;
        }
    }
}

/// Whether Delete, Backspace and Escape are for the canvas right now: the pointer is over it or
/// one of its cards has the focus, and nothing else (a text field, a menu, a dialog) is using
/// the keys.
fn keys_are_the_canvases(
    ctx: &egui::Context,
    area: Rect,
    card_focused: bool,
    dialog: bool,
) -> bool {
    let over = ctx
        .input(|i| i.pointer.latest_pos())
        .is_some_and(|p| area.contains(p));
    !dialog && !ctx.text_edit_focused() && !ctx.any_popup_open() && (over || card_focused)
}

/// Draws the toolbar and the canvas in the space that is left, and applies what the operator
/// does there to `ed`.
pub fn show_canvas(
    ui: &mut egui::Ui,
    ed: &mut Editing,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    loc: Locale,
) -> CanvasAction {
    let mut out = CanvasAction::default();
    let mut act = None;
    let nodes = ed.form.flow_nodes();
    fill_missing(&mut ed.form.layout, &nodes);
    let items = add_items(agents, loc);
    toolbar(ui, loc, &items, &mut act);
    if let Some(act) = act.take() {
        apply(ed, act, &mut out, ui.ctx());
    }

    let pal = theme::palette(ui);
    let area = ui.available_rect_before_wrap();
    ed.canvas.area = area;
    ui.painter().rect(
        area,
        theme::CARD_RADIUS as f32,
        pal.bg,
        Stroke::new(1.0, pal.border),
        StrokeKind::Inside,
    );
    let cards = card_rects(&ed.form);
    if ed.canvas.view.size() == Vec2::ZERO {
        ed.canvas.view = bounds(&cards);
    }
    let focus = ed.focus.take();
    if let Some((_, card)) = cards.iter().find(|(id, _)| Some(id) == focus.as_ref()) {
        ed.canvas.view = Rect::from_center_size(card.center(), ed.canvas.view.size());
    }

    let mut view = ed.canvas.view;
    let centre = view.center();
    let mut to_scene = TSTransform::IDENTITY;
    let mut card_focused = false;
    let mut refused = false;
    let cycles = cycle_edges(issues);
    let Editing {
        form,
        selected,
        canvas,
        ..
    } = &mut *ed;
    let mut views: Vec<CardView> = form
        .nodes
        .iter()
        .map(|node| card_view(node, issues, agents, loc))
        .collect();
    let scene = egui::Scene::new()
        .zoom_range(ZOOM)
        .drag_pan_buttons(egui::DragPanButtons::PRIMARY | egui::DragPanButtons::MIDDLE)
        .show(ui, &mut view, |ui| {
            to_scene = ui
                .ctx()
                .layer_transform_from_global(ui.layer_id())
                .unwrap_or(TSTransform::IDENTITY);
            let zoom = 1.0 / to_scene.scaling;
            let pointer = ui.input(|i| i.pointer.latest_pos()).map(|at| to_scene * at);

            // Moving and selecting. Done first so the arrows follow a card that is dragged.
            for (node, shown) in form.nodes.iter().zip(&mut views) {
                let id = &node.node.id;
                let Some(at) = form.layout.get_mut(id) else {
                    continue;
                };
                let rect = Rect::from_min_size(Pos2::new(at[0], at[1]), CARD);
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("card", id)),
                    Sense::click_and_drag(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, &shown.label)
                });
                if response.drag_started() || response.clicked() {
                    *selected = Some(id.clone());
                    canvas.edge = None;
                }
                if response.dragged_by(egui::PointerButton::Primary) {
                    let delta = response.drag_delta();
                    *at = clamp_position([at[0] + delta.x, at[1] + delta.y]).unwrap_or(*at);
                }
                shown.focused = response.has_focus();
                card_focused |= shown.focused;
                response.context_menu(|ui| {
                    if ui.button(loc.text("workflows.remove_step")).clicked() {
                        act = Some(Act::Remove(id.clone()));
                        ui.close();
                    }
                });
            }

            let cards = card_rects(form);
            let card = |id: &str| cards.iter().find(|(c, _)| c == id).map(|(_, r)| *r);
            let pal = theme::palette(ui);
            for (from, to, a, b) in edges(form, &cards) {
                let key = (from, to);
                let stroke = if cycles.contains(&key) {
                    Stroke::new(2.5, pal.danger)
                } else if canvas.edge.as_ref() == Some(&key) {
                    Stroke::new(3.0, pal.primary)
                } else {
                    Stroke::new(1.75, pal.secondary)
                };
                arrow(ui, &curve(a, b), stroke, false);
            }
            for edge in &form.edges {
                if let (Some(from), Some(to)) = (card(&edge.from), card(&edge.to)) {
                    let c = arc(port_pos(from, true), port_pos(to, false));
                    arrow(ui, &c, Stroke::new(1.5, pal.muted), true);
                    ui.painter().text(
                        sample(&c, 2)[1] + Vec2::new(0.0, -4.0),
                        Align2::CENTER_BOTTOM,
                        format!("\u{d7}{}", edge.max_loops),
                        FontId::proportional(11.0),
                        pal.muted,
                    );
                }
            }

            let snap = match (&canvas.connecting, pointer) {
                (Some(from), Some(at)) => drop_target(&cards, from, at, zoom).map(str::to_owned),
                _ => None,
            };
            for shown in &mut views {
                let id = shown.id.clone();
                let id = id.as_str();
                let Some(rect) = card(id) else { continue };
                shown.selected = selected.as_deref() == Some(id);
                let marker = draw_card(ui, &pal, rect, shown);
                if shown.issues > 0 {
                    ui.interact(marker, ui.scope_id().with(("issues", id)), Sense::hover())
                        .on_hover_text(&shown.tip);
                }
                let (out_at, in_at) = (port_pos(rect, true), port_pos(rect, false));
                let grab = ui
                    .interact(
                        Rect::from_center_size(out_at, Vec2::splat(PORT_HIT)),
                        ui.scope_id().with(("out", id)),
                        Sense::drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::Crosshair);
                grab.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        true,
                        loc.format("workflows.canvas.port_out", &[("id", id)]),
                    )
                });
                if grab.drag_started() {
                    canvas.connecting = Some(id.to_owned());
                }
                let from_here = canvas.connecting.as_deref() == Some(id);
                port(ui, &pal, out_at, grab.hovered() || from_here);
                port(ui, &pal, in_at, snap.as_deref() == Some(id));
            }

            if form.nodes.is_empty() {
                ui.painter().text(
                    centre,
                    Align2::CENTER_CENTER,
                    loc.text("workflows.steps_empty"),
                    FontId::proportional(14.0),
                    pal.muted,
                );
            }

            // An arrow being dragged out of a port ends as soon as the button is up, wherever
            // the pointer is.
            if let Some(from) = canvas.connecting.clone() {
                if let (Some(at), Some(source)) = (pointer, card(&from)) {
                    let end = snap
                        .as_deref()
                        .and_then(card)
                        .map_or(at, |r| port_pos(r, false));
                    arrow(
                        ui,
                        &curve(port_pos(source, true), end),
                        Stroke::new(2.0, pal.primary),
                        false,
                    );
                }
                if !ui.input(|i| i.pointer.primary_down()) {
                    canvas.connecting = None;
                    if let Some(to) = snap {
                        refused = !form.connect(&from, &to);
                    }
                }
            }
        });
    ed.canvas.view = view;
    out.refused = refused;

    // The background: a click selects an arrow or clears the selection, a right click opens a
    // menu for what is under it.
    let zoom = 1.0 / to_scene.scaling;
    let background = scene.response;
    let at = ui.input(|i| i.pointer.latest_pos()).map(|p| to_scene * p);
    let under = || {
        let p = at?;
        edges(&ed.form, &cards)
            .into_iter()
            .find(|(_, _, a, b)| edge_hit(*a, *b, p, zoom))
            .map(|(f, t, _, _)| (f, t))
    };
    if background.clicked() {
        ed.canvas.edge = under();
        ed.selected = None;
    }
    if background.secondary_clicked() {
        ed.canvas.menu = match under() {
            Some((f, t)) => Menu::Edge(f, t),
            None => Menu::Background(at.unwrap_or(ed.canvas.view.center())),
        };
    }
    background.context_menu(|ui| match &ed.canvas.menu {
        Menu::Edge(from, to) => {
            if ui
                .button(loc.text("workflows.canvas.remove_edge"))
                .clicked()
            {
                act = Some(Act::Disconnect(from.clone(), to.clone()));
                ui.close();
            }
        }
        Menu::Background(at) => {
            for item in &items {
                if ui.button(&item.label).clicked() {
                    act = Some(Act::Add(item.kind, item.profile.clone(), Some(*at)));
                    ui.close();
                }
            }
        }
    });
    if keys_are_the_canvases(ui.ctx(), area, card_focused, ed.confirm_leave) {
        if ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
            act = match (&ed.canvas.edge, &ed.selected) {
                (Some((from, to)), _) => Some(Act::Disconnect(from.clone(), to.clone())),
                (None, Some(id)) => Some(Act::Remove(id.clone())),
                _ => None,
            };
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) && ed.canvas.connecting.take().is_none() {
            ed.selected = None;
            ed.canvas.edge = None;
        }
    }
    if let Some(act) = act.take() {
        apply(ed, act, &mut out, ui.ctx());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{IssueCode, Severity};
    use crate::model::{FlowSettings, ReworkEdge};
    use crate::ui::workflows::NodeForm;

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

        // A cycle still gets a place for every step, and nothing is drawn for no steps.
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
        let card = |x: f32| Rect::from_min_size(Pos2::new(x, 0.0), CARD);
        let cards = vec![
            ("a".to_owned(), card(0.0)),
            ("b".to_owned(), card(300.0)),
            ("c".to_owned(), card(600.0)),
        ];
        let port_b = port_pos(cards[1].1, false);
        // Next to the input port of b, outside every card.
        let near = port_b + Vec2::new(-20.0, 0.0);
        assert_eq!(drop_target(&cards, "a", near, 1.0), Some("b"));
        // The same distance is too far when zoomed in (24 / 1.5 = 16), and nothing is there.
        assert_eq!(drop_target(&cards, "a", near, 1.5), None);
        // Zoomed out the reach grows.
        assert_eq!(
            drop_target(&cards, "a", port_b + Vec2::new(-40.0, 0.0), 0.5),
            Some("b")
        );
        // Inside the card, away from the port.
        assert_eq!(
            drop_target(&cards, "a", cards[2].1.center(), 1.0),
            Some("c")
        );
        // Never the step itself, and a miss is None.
        assert_eq!(drop_target(&cards, "b", cards[1].1.center(), 1.0), None);
        assert_eq!(drop_target(&cards, "a", Pos2::new(250.0, 500.0), 1.0), None);
    }

    #[test]
    fn a_click_hits_an_arrow_within_reach_at_any_zoom() {
        let (from, to) = (Pos2::new(0.0, 0.0), Pos2::new(200.0, 100.0));
        let middle = sample(&curve(from, to), 2)[1];
        assert!(edge_hit(from, to, middle, 1.0));
        assert!(edge_hit(from, to, middle + Vec2::new(0.0, 5.0), 1.0));
        assert!(!edge_hit(from, to, middle + Vec2::new(0.0, 12.0), 1.0));
        // Zoomed out, the same screen distance is a longer distance on the canvas.
        assert!(edge_hit(from, to, middle + Vec2::new(0.0, 10.0), 0.5));
        assert!(!edge_hit(from, to, middle + Vec2::new(0.0, 40.0), 0.5));
        assert!(!edge_hit(from, to, Pos2::new(500.0, 500.0), 1.0));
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
        // `a > b` says a waits for b, so the arrow runs from b to a.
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
        let card = |x: f32| Rect::from_min_size(Pos2::new(x, 0.0), CARD);
        let cards = vec![("a".to_owned(), card(0.0)), ("b".to_owned(), card(1000.0))];
        let port_b = port_pos(cards[1].1, false);
        // Zoomed far out, 90 points on the canvas are a few on the screen: still a snap.
        assert_eq!(
            drop_target(&cards, "a", port_b + Vec2::new(-90.0, 0.0), *ZOOM.start()),
            Some("b")
        );
        assert_eq!(
            drop_target(&cards, "a", port_b + Vec2::new(-100.0, 0.0), *ZOOM.start()),
            None
        );
        // Zoomed all the way in, the reach is 16 points.
        assert_eq!(
            drop_target(&cards, "a", port_b + Vec2::new(-15.0, 0.0), *ZOOM.end()),
            Some("b")
        );
        assert_eq!(
            drop_target(&cards, "a", port_b + Vec2::new(-20.0, 0.0), *ZOOM.end()),
            None
        );

        let (from, to) = (Pos2::new(0.0, 0.0), Pos2::new(200.0, 0.0));
        let middle = sample(&curve(from, to), 2)[1];
        assert!(edge_hit(
            from,
            to,
            middle + Vec2::new(0.0, 20.0),
            *ZOOM.start()
        ));
        assert!(!edge_hit(
            from,
            to,
            middle + Vec2::new(0.0, 30.0),
            *ZOOM.start()
        ));
        assert!(edge_hit(
            from,
            to,
            middle + Vec2::new(0.0, 3.0),
            *ZOOM.end()
        ));
        assert!(!edge_hit(
            from,
            to,
            middle + Vec2::new(0.0, 6.0),
            *ZOOM.end()
        ));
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
        assert_eq!(layout["b"], [COLUMN, 0.0], "a broken one is laid out again");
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
