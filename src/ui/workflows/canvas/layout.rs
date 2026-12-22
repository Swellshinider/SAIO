//! Pure layout, hit-testing, export and card metadata for the workflow canvas.

use super::shapes;
use super::*;

// ---- Pure functions --------------------------------------------------------

/// Lays out nodes in stage columns using each node kind's real size, horizontally centered
/// inside its column and vertically centered across all stages.
pub fn auto_layout(nodes: &[FlowNode]) -> BTreeMap<String, [f32; 2]> {
    let mut layout = BTreeMap::new();
    let grouped = stages(nodes);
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

/// Places a rework arc label pill strictly above the Bezier apex so the dashed curve never
/// crosses through the badge text at any zoom level.
pub(super) fn place_rework_badge_screen(anchor_screen: Pt, pill_size: Pt) -> Pt {
    Pt::new(anchor_screen.x, anchor_screen.y - pill_size.y * 0.5 - 6.0)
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

pub(super) fn port_pos_kind(kind: NodeKind, card: Rect2, output: bool) -> Pt {
    if output {
        shapes::output_port(kind, card)
    } else {
        shapes::input_port(kind, card)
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
    let others = || cards.iter().filter(|(id, _)| id != from);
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

pub(super) fn curve(from: Pt, to: Pt) -> [Pt; 4] {
    let reach = Pt::new(((to.x - from.x).abs() * 0.5).max(40.0), 0.0);
    [from, from.add(reach), to.sub(reach), to]
}

/// Top-anchored cubic Bézier arc for rework loops, rising cleanly above both nodes and any
/// intermediate obstruction whose top sits at or above `clearance_y`.
pub(super) fn arc_top_with_clearance(from: Pt, to: Pt, clearance_y: f32) -> [Pt; 4] {
    let dx = (from.x - to.x).abs();
    let lift = 72.0 + (dx * 0.14).min(96.0);
    let top_y = from.y.min(to.y).min(clearance_y) - lift;
    [from, Pt::new(from.x, top_y), Pt::new(to.x, top_y), to]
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

pub(super) fn dependency_edges(
    form: &FlowForm,
    cards: &[(String, Rect2)],
) -> Vec<(String, String, Pt, Pt)> {
    let index = card_index(cards);
    let kinds = node_kinds_index(form);
    let mut out = Vec::new();
    for node in &form.nodes {
        for dep in &node.node.depends_on {
            if let (Some(from), Some(to)) =
                (index.get(dep.as_str()), index.get(node.node.id.as_str()))
            {
                let from_kind = kinds.get(dep.as_str()).copied().unwrap_or(NodeKind::Agent);
                out.push((
                    dep.clone(),
                    node.node.id.clone(),
                    port_pos_kind(from_kind, *from, true),
                    port_pos_kind(node.node.kind, *to, false),
                ));
            }
        }
    }
    out
}

/// Rework arc painted as a dashed top-anchored curve with an apex badge.
#[derive(Clone, Debug)]
pub(super) struct ReworkArc {
    pub(super) from: Pt,
    pub(super) to: Pt,
    pub(super) clearance_y: f32,
    pub(super) label: String,
    pub(super) tone: Tone,
}

fn clearance_between(from: Pt, to: Pt, cards: &[(String, Rect2)]) -> f32 {
    let (min_x, max_x) = (from.x.min(to.x), from.x.max(to.x));
    cards
        .iter()
        .filter(|(_, r)| r.max.x >= min_x && r.min.x <= max_x)
        .map(|(_, r)| r.min.y)
        .fold(from.y.min(to.y), f32::min)
}

/// Rework arcs from both flow-level `ReworkEdge`s and ancestor-targeting `Condition` branches.
pub(super) fn rework_arcs(form: &FlowForm, cards: &[(String, Rect2)]) -> Vec<ReworkArc> {
    let index = card_index(cards);
    let mut out: Vec<ReworkArc> = form
        .edges
        .iter()
        .filter_map(|e| {
            let from = shapes::top_port(*index.get(e.from.as_str())?);
            let to = shapes::top_port(*index.get(e.to.as_str())?);
            Some(ReworkArc {
                clearance_y: clearance_between(from, to, cards),
                from,
                to,
                label: format!("\u{d7}{}", e.max_loops),
                tone: Tone::Neutral,
            })
        })
        .collect();
    for rw in super::super::handoff::condition_rework_loops(form) {
        if let (Some(from_r), Some(to_r)) = (index.get(rw.from.as_str()), index.get(rw.to.as_str()))
        {
            let from = shapes::top_port(*from_r);
            let to = shapes::top_port(*to_r);
            out.push(ReworkArc {
                clearance_y: clearance_between(from, to, cards),
                from,
                to,
                label: format!("\u{21ba} {} \u{d7}{}", rw.label, rw.max_loops),
                tone: Tone::Warning,
            });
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
    edges: &[(String, String, Pt, Pt)],
    agents: &[AgentProfile],
    loc: Locale,
) -> EdgeDecorations {
    let mut badges = Vec::new();
    let mut tones = HashMap::new();
    for (from_id, to_id, from_pt, to_pt) in edges {
        if let Some(badge) = super::super::handoff::edge_label(form, from_id, to_id, agents, loc) {
            let mid = sample(&curve(*from_pt, *to_pt), 2)[1];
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
    pub(super) edges: Rc<Vec<(String, String, Pt, Pt)>>,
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
            rework: Rc::new(rework_arcs(form, &cards)),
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
pub(super) struct AddItem {
    pub(super) label: String,
    pub(super) kind: NodeKind,
    pub(super) profile: Option<String>,
    pub(super) agent: Option<AgentProfile>,
}

#[derive(Clone)]
pub(super) struct AddGroup {
    pub(super) title: String,
    pub(super) items: Vec<AddItem>,
}

pub(super) fn add_groups(agents: &[AgentProfile], loc: Locale) -> Vec<AddGroup> {
    let mut agent_items: Vec<AddItem> = agents
        .iter()
        .filter(|a| a.enabled)
        .map(|a| AddItem {
            label: loc.format("workflows.canvas.add_agent", &[("name", &a.name)]),
            kind: NodeKind::Agent,
            profile: Some(a.id.clone()),
            agent: Some(a.clone()),
        })
        .collect();
    agent_items.push(AddItem {
        label: loc.text("workflows.canvas.no_profile").to_owned(),
        kind: NodeKind::Agent,
        profile: None,
        agent: None,
    });

    let flow_items = vec![
        AddItem {
            label: loc.text("workflows.kind.condition").to_owned(),
            kind: NodeKind::Condition,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.loop").to_owned(),
            kind: NodeKind::Loop,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.human_approval").to_owned(),
            kind: NodeKind::HumanApproval,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.dynamic_fanout").to_owned(),
            kind: NodeKind::DynamicFanout,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.join").to_owned(),
            kind: NodeKind::Join,
            profile: None,
            agent: None,
        },
    ];

    let data_items = vec![
        AddItem {
            label: loc.text("workflows.kind.file").to_owned(),
            kind: NodeKind::File,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.transform").to_owned(),
            kind: NodeKind::Transform,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.command").to_owned(),
            kind: NodeKind::Command,
            profile: None,
            agent: None,
        },
    ];

    let git_test_items = vec![
        AddItem {
            label: loc.text("workflows.kind.test_pipeline").to_owned(),
            kind: NodeKind::TestPipeline,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.http_request").to_owned(),
            kind: NodeKind::HttpRequest,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.github").to_owned(),
            kind: NodeKind::GitHub,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.kind.discord_webhook").to_owned(),
            kind: NodeKind::DiscordWebhook,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.add.integration").to_owned(),
            kind: NodeKind::Integration,
            profile: None,
            agent: None,
        },
        AddItem {
            label: loc.text("workflows.add.source_control").to_owned(),
            kind: NodeKind::SourceControl,
            profile: None,
            agent: None,
        },
    ];

    vec![
        AddGroup {
            title: loc.text("workflows.add_group.agents").to_owned(),
            items: agent_items,
        },
        AddGroup {
            title: loc.text("workflows.add_group.flow").to_owned(),
            items: flow_items,
        },
        AddGroup {
            title: loc.text("workflows.catalog.data").to_owned(),
            items: data_items,
        },
        AddGroup {
            title: loc.text("workflows.add_group.git_tests").to_owned(),
            items: git_test_items,
        },
    ]
}

#[derive(Clone)]
pub(super) struct CardMeta {
    pub(super) id: String,
    pub(super) kind: NodeKind,
    pub(super) profile: Option<AgentProfile>,
    pub(super) kind_label: String,
    pub(super) spawn: Option<String>,
    pub(super) has_step_instructions: bool,
    pub(super) hint: Option<String>,
    pub(super) worst: Option<Severity>,
    pub(super) issues: usize,
    pub(super) tip: String,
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
        hint,
        worst,
        issues: mine.len(),
        tip: mine
            .iter()
            .map(|i| issue_text(loc, i))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}
