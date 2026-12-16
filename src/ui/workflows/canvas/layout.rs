//! Pure layout, hit-testing, export and card data of the canvas.

use super::*;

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

pub(super) fn curve(from: Pt, to: Pt) -> [Pt; 4] {
    let reach = Pt::new(((to.x - from.x).abs() * 0.5).max(40.0), 0.0);
    [from, from.add(reach), to.sub(reach), to]
}

pub(super) fn arc(from: Pt, to: Pt) -> [Pt; 4] {
    let out = Pt::new(60.0, 0.0);
    let lift = Pt::new(0.0, -120.0);
    [from, from.add(out).add(lift), to.sub(out).add(lift), to]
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

fn card_index(cards: &[(String, Rect2)]) -> HashMap<&str, Rect2> {
    cards
        .iter()
        .map(|(id, rect)| (id.as_str(), *rect))
        .collect()
}

pub(super) fn dependency_edges(
    form: &FlowForm,
    cards: &[(String, Rect2)],
) -> Vec<(String, String, Pt, Pt)> {
    let index = card_index(cards);
    let mut out = Vec::new();
    for node in &form.nodes {
        for dep in &node.node.depends_on {
            if let (Some(from), Some(to)) =
                (index.get(dep.as_str()), index.get(node.node.id.as_str()))
            {
                out.push((
                    dep.clone(),
                    node.node.id.clone(),
                    port_pos(*from, true),
                    port_pos(*to, false),
                ));
            }
        }
    }
    out
}

/// Rework arcs `(from port, to port, max loops)`.
fn rework_arcs(form: &FlowForm, cards: &[(String, Rect2)]) -> Vec<(Pt, Pt, u32)> {
    let index = card_index(cards);
    form.edges
        .iter()
        .filter_map(|e| {
            let from = index.get(e.from.as_str())?;
            let to = index.get(e.to.as_str())?;
            Some((port_pos(*from, true), port_pos(*to, false), e.max_loops))
        })
        .collect()
}

/// What the canvas derives from the form and the issues: rebuilt after an edit or a card
/// move, not on a pan or zoom.
pub(super) struct Geometry {
    pub(super) key: GeometryKey,
    pub(super) cards: Rc<Vec<(String, Rect2)>>,
    pub(super) edges: Rc<Vec<(String, String, Pt, Pt)>>,
    pub(super) rework: Rc<Vec<(Pt, Pt, u32)>>,
    pub(super) cycles: Rc<HashSet<(String, String)>>,
    pub(super) metas: Rc<Vec<CardMeta>>,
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
        Self {
            key,
            edges: Rc::new(dependency_edges(form, &cards)),
            rework: Rc::new(rework_arcs(form, &cards)),
            cycles: Rc::new(cycle_edges(issues)),
            metas: Rc::new(
                form.nodes
                    .iter()
                    .map(|n| card_meta(n, issues, agents, key.2))
                    .collect(),
            ),
            cards: Rc::new(cards),
        }
    }
}

#[derive(Clone)]
pub(super) struct AddItem {
    pub(super) label: String,
    pub(super) kind: NodeKind,
    pub(super) profile: Option<String>,
}

pub(super) fn add_items(agents: &[AgentProfile], loc: Locale) -> Vec<AddItem> {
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

pub(super) fn kind_accent(kind: NodeKind, cx: &App) -> Hsla {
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

#[derive(Clone)]
pub(super) struct CardMeta {
    pub(super) id: String,
    pub(super) kind: NodeKind,
    pub(super) kind_label: String,
    pub(super) spawn: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) worst: Option<Severity>,
    pub(super) issues: usize,
    pub(super) tip: String,
}

pub(super) fn card_meta(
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
