//! Pure layout, hit-testing, export and card metadata for the workflow canvas.

use super::shapes;
use super::*;

// ---- Pure functions --------------------------------------------------------

/// Lays out nodes in stage columns using each node kind's real size, horizontally centered
/// inside its column and vertically centered across all stages.
pub fn auto_layout(nodes: &[FlowNode]) -> BTreeMap<String, [f32; 2]> {
    let mut layout = BTreeMap::new();
    let mut grouped = stages(nodes);
    // What leaves by the port below a card goes under the rest of its column.
    for stage in &mut grouped {
        stage.sort_by_key(|id| nodes.iter().any(|from| from_below(nodes, from, id)));
    }
    if grouped.is_empty() {
        return layout;
    }
    let by_id: HashMap<&str, &FlowNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let col_metrics: Vec<(f32, f32)> = grouped
        .iter()
        .map(|stage| {
            let max_w = stage
                .iter()
                .filter_map(|id| by_id.get(id))
                .map(|n| shapes::node_size(n.kind).x)
                .fold(0.0_f32, f32::max);
            let total_h: f32 = stage
                .iter()
                .filter_map(|id| by_id.get(id))
                .map(|n| shapes::node_size(n.kind).y)
                .sum::<f32>()
                + ROW_GAP * stage.len().saturating_sub(1) as f32;
            (max_w, total_h)
        })
        .collect();
    let max_col_h = col_metrics.iter().map(|(_, h)| *h).fold(0.0_f32, f32::max);

    let mut col_x = 0.0_f32;
    for (stage, (col_w, col_h)) in grouped.iter().zip(col_metrics.iter()) {
        let mut y = (max_col_h - *col_h) * 0.5;
        for id in stage {
            let Some(node) = by_id.get(id) else {
                continue;
            };
            let sz = shapes::node_size(node.kind);
            let x = col_x + (*col_w - sz.x) * 0.5;
            layout.insert((*id).to_owned(), [x, y]);
            y += sz.y + ROW_GAP;
        }
        col_x += *col_w + COLUMN_GAP;
    }
    layout
}

fn from_below(nodes: &[FlowNode], from: &FlowNode, to: &str) -> bool {
    leaves_below(from, to)
        && nodes
            .iter()
            .any(|n| n.id == to && n.depends_on.contains(&from.id))
}

/// Returns `true` when two axis-aligned rectangles overlap with positive area.
pub(super) fn rects_overlap(a: Rect2, b: Rect2) -> bool {
    a.min.x < b.max.x && a.max.x > b.min.x && a.min.y < b.max.y && a.max.y > b.min.y
}

/// Estimated screen-space pill size and typography for an edge badge at `zoom`.
pub(super) fn pill_metrics(text: &str, zoom: f32) -> (Pt, f32, f32, f32) {
    let font = (10.5 * zoom).clamp(8.5, 11.5);
    let px_h = (7.0 * zoom).clamp(4.0, 8.0);
    let py_v = (1.5 * zoom).clamp(1.0, 2.0);
    let char_w = font * 0.56;
    let width = (text.chars().count() as f32 * char_w + px_h * 2.0 + 4.0).clamp(28.0, 200.0);
    let height = font * 1.35 + py_v * 2.0 + 2.0;
    (Pt::new(width, height), font, px_h, py_v)
}

/// Places a rework arc label pill on the outer side of the Bezier apex so the dashed curve never
/// crosses through the badge text at any zoom level.
pub(super) fn place_rework_badge_screen(anchor_screen: Pt, pill_size: Pt, below: bool) -> Pt {
    let away = pill_size.y * 0.5 + 6.0;
    let side = if below { away } else { -away };
    Pt::new(anchor_screen.x, anchor_screen.y + side)
}

/// Places an edge label pill at `anchor_screen` if it clears all cards and previously placed
/// pills; otherwise moves it cleanly below the colliding cards (away from rework arcs above).
pub(super) fn place_badge_screen(
    anchor_screen: Pt,
    pill_size: Pt,
    card_screens: &[Rect2],
    placed: &[Rect2],
) -> Pt {
    let rect_at = |center: Pt| {
        let half = pill_size.scale(0.5);
        Rect2 {
            min: Pt::new(center.x - half.x, center.y - half.y),
            max: Pt::new(center.x + half.x, center.y + half.y),
        }
    };
    let collides = |cand: Rect2| {
        card_screens
            .iter()
            .any(|c| rects_overlap(cand, c.expand(4.0)))
            || placed.iter().any(|p| rects_overlap(cand, p.expand(3.0)))
    };

    if !collides(rect_at(anchor_screen)) {
        return anchor_screen;
    }

    let mut max_card_bottom = anchor_screen.y;
    for card in card_screens {
        if rects_overlap(rect_at(anchor_screen), card.expand(4.0)) {
            max_card_bottom = max_card_bottom.max(card.max.y);
        }
    }
    let start_y = max_card_bottom + pill_size.y * 0.5 + 6.0;
    let step_y = pill_size.y + 4.0;
    for row in 0..8 {
        let cand = Pt::new(anchor_screen.x, start_y + row as f32 * step_y);
        if !collides(rect_at(cand)) {
            return cand;
        }
    }
    Pt::new(anchor_screen.x, start_y)
}

/// Places a newly added node near `preferred_center` without overlapping existing cards.
pub(super) fn place_new_node(
    existing: &[(String, Rect2)],
    preferred_center: Pt,
    size: Pt,
) -> [f32; 2] {
    let clamped = |center: Pt| {
        let o = [center.x - size.x * 0.5, center.y - size.y * 0.5];
        let c = clamp_position(o).unwrap_or([0.0, 0.0]);
        Pt::new(c[0], c[1])
    };
    let overlaps = |origin: Pt| {
        let cand = Rect2::from_min_size(origin, size);
        existing
            .iter()
            .any(|(_, rect)| rects_overlap(cand, rect.expand(16.0)))
    };

    let initial = clamped(preferred_center);
    if !overlaps(initial) {
        return [initial.x, initial.y];
    }
    let step_y = size.y + ROW_GAP * 0.75;
    for row in 1..=6 {
        for dir in [1.0_f32, -1.0_f32] {
            let cand = clamped(Pt::new(
                preferred_center.x,
                preferred_center.y + dir * row as f32 * step_y,
            ));
            if !overlaps(cand) {
                return [cand.x, cand.y];
            }
        }
    }
    let mut last = initial;
    for k in 1..=8 {
        let cand = clamped(Pt::new(
            preferred_center.x + 40.0 * k as f32,
            preferred_center.y + 40.0 * k as f32,
        ));
        last = cand;
        if !overlaps(cand) {
            return [cand.x, cand.y];
        }
    }
    [last.x, last.y]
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

#[cfg(test)]
pub fn port_pos(card: Rect2, output: bool) -> Pt {
    if output {
        card.right_center()
    } else {
        card.left_center()
    }
}

#[cfg(test)]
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

pub(super) fn drop_target_typed<'a>(
    cards: &'a [(String, Rect2)],
    kinds: &HashMap<&str, NodeKind>,
    from: &str,
    pointer: Pt,
    zoom: f32,
) -> Option<&'a str> {
    // A task picker step has no way in.
    let others = || {
        cards
            .iter()
            .filter(|(id, _)| id != from && kinds.get(id.as_str()) != Some(&NodeKind::TaskPicker))
    };
    others()
        .map(|(id, card)| {
            let kind = kinds.get(id.as_str()).copied().unwrap_or(NodeKind::Agent);
            (id, shapes::input_port(kind, *card).distance(pointer))
        })
        .filter(|(_, distance)| *distance <= SNAP / zoom)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id.as_str())
        .or_else(|| {
            others()
                .find(|(id, card)| {
                    let kind = kinds.get(id.as_str()).copied().unwrap_or(NodeKind::Agent);
                    shapes::contains_point(kind, *card, pointer)
                })
                .map(|(id, _)| id.as_str())
        })
}

/// The curve of an arrow into the left side of a card, leaving the right side of another one or,
/// when `below`, its bottom.
pub(super) fn curve(from: Pt, to: Pt, below: bool) -> [Pt; 4] {
    let reach = Pt::new(((to.x - from.x).abs() * 0.5).max(40.0), 0.0);
    let start = if below {
        Pt::new(0.0, ((to.y - from.y).abs() * 0.5).max(40.0))
    } else {
        reach
    };
    [from, from.add(start), to.sub(reach), to]
}

/// Top-anchored cubic Bézier arc for rework loops, rising cleanly above both nodes and any
/// intermediate obstruction whose top sits at or above `clearance_y`.
pub(super) fn arc_top_with_clearance(from: Pt, to: Pt, clearance_y: f32) -> [Pt; 4] {
    let dx = (from.x - to.x).abs();
    let lift = 72.0 + (dx * 0.14).min(96.0);
    let top_y = from.y.min(to.y).min(clearance_y) - lift;
    [from, Pt::new(from.x, top_y), Pt::new(to.x, top_y), to]
}

/// The curve of a rework arc, above the cards or, when it leaves by the port below, under them.
pub(super) fn arc_curve(arc: &ReworkArc) -> [Pt; 4] {
    if !arc.below {
        return arc_top_with_clearance(arc.from, arc.to, arc.clearance_y);
    }
    let flip = |p: Pt| Pt::new(p.x, -p.y);
    arc_top_with_clearance(flip(arc.from), flip(arc.to), -arc.clearance_y).map(flip)
}

#[cfg(test)]
pub(super) fn arc_top(from: Pt, to: Pt) -> [Pt; 4] {
    arc_top_with_clearance(from, to, from.y.min(to.y))
}

pub(super) fn sample(c: &[Pt; 4], steps: usize) -> Vec<Pt> {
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

pub(super) fn edge_hit(edge: &DepEdge, pointer: Pt, zoom: f32) -> bool {
    sample(&curve(edge.from, edge.to, edge.below), 16)
        .windows(2)
        .any(|w| distance_to_segment(pointer, w[0], w[1]) <= EDGE_REACH / zoom)
}

/// The arrow under `pointer`, as the steps it joins.
pub(super) fn edge_at(form: &FlowForm, pointer: Pt, zoom: f32) -> Option<(String, String)> {
    dependency_edges(form, &card_rects(form))
        .into_iter()
        .find(|edge| edge_hit(edge, pointer, zoom))
        .map(|edge| (edge.from_id, edge.to_id))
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
    let esc_node = |text: &str| text.replace('"', "#quot;");
    let esc_edge = |text: &str| text.replace('|', "/").replace('"', "#quot;");
    let mut out = String::from("flowchart LR\n");
    for (i, nf) in form.nodes.iter().enumerate() {
        let label = esc_node(&format!("{} \u{b7} {}", nf.node.id, nf.node.kind.key()));
        match nf.node.kind {
            NodeKind::Condition | NodeKind::OrchestratorDecision => {
                out += &format!("    n{i}{{\"{label}\"}}\n");
            }
            NodeKind::Join | NodeKind::Integration => {
                out += &format!("    n{i}([\"{label}\"])\n");
            }
            NodeKind::DynamicFanout | NodeKind::Loop => {
                out += &format!("    n{i}{{{{\"{label}\"}}}}\n");
            }
            NodeKind::Transform => {
                out += &format!("    n{i}[/\"{label}\"/]\n");
            }
            _ => {
                out += &format!("    n{i}[\"{label}\"]\n");
            }
        }
    }
    for (to, nf) in form.nodes.iter().enumerate() {
        for dep_id in &nf.node.depends_on {
            let Some(from) = index(dep_id) else {
                continue;
            };
            let src = &form.nodes[from].node;
            if src.kind == NodeKind::Loop {
                let side = if leaves_below(src, &nf.node.id) {
                    "after"
                } else {
                    "each item"
                };
                out += &format!("    n{from} -->|{side}| n{to}\n");
                continue;
            }
            let branch_label = (src.kind == NodeKind::Condition)
                .then(|| {
                    let labels: Vec<&str> = src
                        .config
                        .condition
                        .branches
                        .iter()
                        .filter(|b| b.target == nf.node.id)
                        .map(|b| {
                            if b.label.trim().is_empty() {
                                b.when.as_str()
                            } else {
                                b.label.as_str()
                            }
                        })
                        .collect();
                    (!labels.is_empty()).then(|| labels.join(" / "))
                })
                .flatten();
            match branch_label {
                Some(lbl) => out += &format!("    n{from} -->|{}| n{to}\n", esc_edge(&lbl)),
                None => out += &format!("    n{from} --> n{to}\n"),
            }
        }
    }
    for rw in super::super::handoff::condition_rework_loops(form) {
        if let (Some(from), Some(to)) = (index(&rw.from), index(&rw.to)) {
            out += &format!(
                "    n{from} -.->|{} \u{d7}{}| n{to}\n",
                esc_edge(&rw.label),
                rw.max_loops
            );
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
            let sz = shapes::node_size(n.node.kind);
            Some((
                n.node.id.clone(),
                Rect2::from_min_size(Pt::new(at[0], at[1]), sz),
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

fn card_index(cards: &[(String, Rect2)]) -> HashMap<&str, Rect2> {
    cards
        .iter()
        .map(|(id, rect)| (id.as_str(), *rect))
        .collect()
}

pub(super) fn node_kinds_index(form: &FlowForm) -> HashMap<&str, NodeKind> {
    form.nodes
        .iter()
        .map(|n| (n.node.id.as_str(), n.node.kind))
        .collect()
}

/// The arrow of one dependency, from the card it leaves to the card it enters.
#[derive(Clone, Debug)]
pub(super) struct DepEdge {
    pub(super) from_id: String,
    pub(super) to_id: String,
    pub(super) from: Pt,
    pub(super) to: Pt,
    pub(super) below: bool,
}

pub(super) fn dependency_edges(form: &FlowForm, cards: &[(String, Rect2)]) -> Vec<DepEdge> {
    let index = card_index(cards);
    let by_id: HashMap<&str, &FlowNode> = form
        .nodes
        .iter()
        .map(|n| (n.node.id.as_str(), &n.node))
        .collect();
    let mut out = Vec::new();
    for NodeForm { node, .. } in &form.nodes {
        for dep in &node.depends_on {
            if let (Some(source), Some(from), Some(to)) = (
                by_id.get(dep.as_str()),
                index.get(dep.as_str()),
                index.get(node.id.as_str()),
            ) {
                let below = leaves_below(source, &node.id);
                out.push(DepEdge {
                    from_id: dep.clone(),
                    to_id: node.id.clone(),
                    from: exit_point(source.kind, *from, below),
                    to: shapes::input_port(node.kind, *to),
                    below,
                });
            }
        }
    }
    out
}

/// Where on the card an arrow starts: its right side or its bottom.
pub(super) fn exit_point(kind: NodeKind, card: Rect2, below: bool) -> Pt {
    if below {
        shapes::bottom_port(card)
    } else {
        shapes::output_port(kind, card)
    }
}

/// A way back painted as a dashed curve with an apex badge: a rework loop, or a loop step
/// going on to its next item.
#[derive(Clone, Debug)]
pub(super) struct ReworkArc {
    pub(super) from: Pt,
    pub(super) to: Pt,
    pub(super) clearance_y: f32,
    /// Whether the arc runs under the cards instead of over them.
    pub(super) below: bool,
    pub(super) label: String,
    pub(super) tone: Tone,
}

impl ReworkArc {
    /// The arc from card `a` to card `b`, clear of the cards between them.
    fn between(
        (a, b): (Rect2, Rect2),
        cards: &[(String, Rect2)],
        below: bool,
        label: String,
        tone: Tone,
    ) -> Self {
        let anchor = if below {
            shapes::bottom_port
        } else {
            shapes::top_port
        };
        let (from, to) = (anchor(a), anchor(b));
        let (min_x, max_x) = (from.x.min(to.x), from.x.max(to.x));
        let between = cards
            .iter()
            .filter(|(_, r)| r.max.x >= min_x && r.min.x <= max_x);
        let clearance_y = if below {
            between
                .map(|(_, r)| r.max.y)
                .fold(from.y.max(to.y), f32::max)
        } else {
            between
                .map(|(_, r)| r.min.y)
                .fold(from.y.min(to.y), f32::min)
        };
        Self {
            from,
            to,
            clearance_y,
            below,
            label,
            tone,
        }
    }
}

/// The ways back of a workflow: its `ReworkEdge`s, the `Condition` branches that go to an earlier
/// step, and each loop going on to its next item.
pub(super) fn rework_arcs(
    form: &FlowForm,
    cards: &[(String, Rect2)],
    loc: Locale,
) -> Vec<ReworkArc> {
    let index = card_index(cards);
    let pair = |from: &str, to: &str| Some((*index.get(from)?, *index.get(to)?));
    let mut out: Vec<ReworkArc> = form
        .edges
        .iter()
        .filter_map(|e| {
            let label = format!("\u{d7}{}", e.max_loops);
            let ends = pair(&e.from, &e.to)?;
            Some(ReworkArc::between(ends, cards, false, label, Tone::Neutral))
        })
        .collect();
    for rw in super::super::handoff::condition_rework_loops(form) {
        if let Some(ends) = pair(&rw.from, &rw.to) {
            let label = format!("\u{21ba} {} \u{d7}{}", rw.label, rw.max_loops);
            let tone = Tone::Warning;
            out.push(ReworkArc::between(ends, cards, rw.below, label, tone));
        }
    }
    let nodes = form.flow_nodes();
    for owner in &nodes {
        let body = loops::body(&nodes, owner);
        let goes_on = |id: &String| {
            nodes
                .iter()
                .any(|n| body.contains(&n.id) && n.depends_on.contains(id))
        };
        for last in body.iter().filter(|id| !goes_on(id)) {
            if let Some(ends) = pair(last, &owner.id) {
                let label = loc.text("workflows.canvas.next_item").to_owned();
                out.push(ReworkArc::between(ends, cards, false, label, Tone::Info));
            }
        }
    }
    out
}

type EdgeDecorations = (
    Vec<(Pt, super::super::handoff::EdgeBadge)>,
    HashMap<(String, String), Tone>,
);

/// Computes midpoint pill badges and edge tones in a single pass over `handoff::edge_label`.
pub(super) fn edge_decorations(
    form: &FlowForm,
    edges: &[DepEdge],
    agents: &[AgentProfile],
    loc: Locale,
) -> EdgeDecorations {
    let mut badges = Vec::new();
    let mut tones = HashMap::new();
    for edge in edges {
        let (from_id, to_id) = (&edge.from_id, &edge.to_id);
        if let Some(badge) = super::super::handoff::edge_label(form, from_id, to_id, agents, loc) {
            let mid = sample(&curve(edge.from, edge.to, edge.below), 2)[1];
            tones.insert((from_id.clone(), to_id.clone()), badge.tone);
            badges.push((mid, badge));
        }
    }
    (badges, tones)
}

/// What the canvas derives from the form and the issues: rebuilt after an edit or a card
/// move, not on a pan or zoom.
pub(super) struct Geometry {
    pub(super) key: GeometryKey,
    pub(super) cards: Rc<Vec<(String, Rect2)>>,
    pub(super) edges: Rc<Vec<DepEdge>>,
    pub(super) edge_badges: Rc<Vec<(Pt, super::super::handoff::EdgeBadge)>>,
    pub(super) edge_tones: Rc<HashMap<(String, String), Tone>>,
    pub(super) rework: Rc<Vec<ReworkArc>>,
    pub(super) cycles: Rc<HashSet<(String, String)>>,
    pub(super) metas: Rc<Vec<CardMeta>>,
    pub(super) kinds: Rc<HashMap<String, NodeKind>>,
}

/// Form edits and card moves, the agents' generation and the language.
pub(super) type GeometryKey = ((u64, u64), u64, Locale);

impl Geometry {
    pub(super) fn build(
        key: GeometryKey,
        form: &FlowForm,
        issues: &[FlowIssue],
        agents: &[AgentProfile],
    ) -> Self {
        let cards = card_rects(form);
        let edges = dependency_edges(form, &cards);
        let (badges, tones) = edge_decorations(form, &edges, agents, key.2);
        let kinds = form
            .nodes
            .iter()
            .map(|n| (n.node.id.clone(), n.node.kind))
            .collect();
        Self {
            key,
            edges: Rc::new(edges),
            edge_badges: Rc::new(badges),
            edge_tones: Rc::new(tones),
            rework: Rc::new(rework_arcs(form, &cards, key.2)),
            cycles: Rc::new(cycle_edges(issues)),
            metas: Rc::new(
                form.nodes
                    .iter()
                    .map(|n| card_meta(form, n, issues, agents, key.2))
                    .collect(),
            ),
            kinds: Rc::new(kinds),
            cards: Rc::new(cards),
        }
    }
}

#[derive(Clone)]
pub(super) struct CardMeta {
    pub(super) id: String,
    pub(super) kind: NodeKind,
    pub(super) profile: Option<AgentProfile>,
    pub(super) kind_label: String,
    pub(super) spawn: Option<String>,
    pub(super) has_step_instructions: bool,
    /// It starts on the first of its connections to finish.
    pub(super) starts_first: bool,
    pub(super) hint: Option<String>,
    pub(super) worst: Option<Severity>,
    pub(super) issues: usize,
    pub(super) tip: String,
    pub(super) ports: Vec<CardPort>,
}

/// One way out of a card.
#[derive(Clone)]
pub(super) struct CardPort {
    pub(super) port: Port,
    pub(super) below: bool,
    /// What it is for, on a card with two of them.
    pub(super) label: Option<String>,
    pub(super) connected: bool,
}

fn card_ports(form: &FlowForm, node: &FlowNode, loc: Locale) -> Vec<CardPort> {
    let describe = |port: Port| match port {
        Port::Out => (None, true),
        Port::Branch(index) => {
            let branch = &node.config.condition.branches[index];
            let label = if branch.label.trim().is_empty() {
                &branch.when
            } else {
                &branch.label
            };
            (Some(label.clone()), !branch.target.is_empty())
        }
        Port::Each => (
            Some(loc.text("workflows.port.each").to_owned()),
            !node.config.loop_cfg.target_node.is_empty(),
        ),
        Port::After => (
            Some(loc.text("workflows.port.after").to_owned()),
            form.nodes
                .iter()
                .any(|n| n.node.depends_on.contains(&node.id) && leaves_below(node, &n.node.id)),
        ),
    };
    let (right, bottom) = ports(node);
    [Some((right, false)), bottom.map(|port| (port, true))]
        .into_iter()
        .flatten()
        .map(|(port, below)| {
            let (label, connected) = describe(port);
            CardPort {
                port,
                below,
                label,
                connected,
            }
        })
        .collect()
}

pub(super) fn card_meta(
    form: &FlowForm,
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
    let profile = (node.kind == NodeKind::Agent)
        .then(|| {
            node.profile_id
                .as_deref()
                .and_then(|pid| agents.iter().find(|a| a.id == pid))
                .cloned()
        })
        .flatten();
    let kind_label = loc
        .text(&format!("workflows.kind.{}", node.kind.key()))
        .to_owned();
    let spawn = (node.kind == NodeKind::Agent
        && (node.spawn.policy != SpawnPolicy::Fixed || node.spawn.max_instances > 1))
        .then(|| {
            let key = format!("workflows.spawn.{}", node.spawn.policy.key());
            format!("{} \u{d7}{}", loc.text(&key), node.spawn.max_instances)
        });
    let has_step_instructions =
        node.kind == NodeKind::Agent && !node.config.prompt_template.trim().is_empty();
    let card_hint = super::super::handoff::describe_step(form, node, agents, loc).card_hint;
    let hint =
        (!card_hint.trim().is_empty() && card_hint.trim() != kind_label).then_some(card_hint);
    CardMeta {
        id: node.id.clone(),
        kind: node.kind,
        profile,
        kind_label,
        spawn,
        has_step_instructions,
        starts_first: node.start_when == StartWhen::First
            && super::super::run_options::competing(form, node) >= 2,
        hint,
        worst,
        issues: mine.len(),
        tip: mine
            .iter()
            .map(|i| issue_text(loc, i))
            .collect::<Vec<_>>()
            .join("\n"),
        ports: card_ports(form, node, loc),
    }
}
