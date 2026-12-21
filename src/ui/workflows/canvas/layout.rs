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
    let esc_node = |text: &str| text.replace('"', "#quot;");
    let esc_edge = |text: &str| text.replace('|', "/").replace('"', "#quot;");
    let mut out = String::from("flowchart LR\n");
    for (i, nf) in form.nodes.iter().enumerate() {
        let label = format!("{} \u{b7} {}", nf.node.id, nf.node.kind.key());
        if nf.node.kind == NodeKind::Condition {
            out += &format!("    n{i}{{\"{}\"}}\n", esc_node(&label));
        } else {
            out += &format!("    n{i}[\"{}\"]\n", esc_node(&label));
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

/// Rework arc painted as a dashed curve with an apex badge.
#[derive(Clone, Debug)]
pub(super) struct ReworkArc {
    pub(super) from: Pt,
    pub(super) to: Pt,
    pub(super) label: String,
    pub(super) tone: Tone,
}

/// Rework arcs from both flow-level `ReworkEdge`s and ancestor-targeting `Condition` branches.
pub(super) fn rework_arcs(form: &FlowForm, cards: &[(String, Rect2)]) -> Vec<ReworkArc> {
    let index = card_index(cards);
    let mut out: Vec<ReworkArc> = form
        .edges
        .iter()
        .filter_map(|e| {
            let from = index.get(e.from.as_str())?;
            let to = index.get(e.to.as_str())?;
            Some(ReworkArc {
                from: port_pos(*from, true),
                to: port_pos(*to, false),
                label: format!("\u{d7}{}", e.max_loops),
                tone: Tone::Neutral,
            })
        })
        .collect();
    for rw in super::super::handoff::condition_rework_loops(form) {
        if let (Some(from), Some(to)) = (index.get(rw.from.as_str()), index.get(rw.to.as_str())) {
            out.push(ReworkArc {
                from: port_pos(*from, true),
                to: port_pos(*to, false),
                label: format!("\u{21ba} {} \u{d7}{}", rw.label, rw.max_loops),
                tone: Tone::Warning,
            });
        }
    }
    out
}

/// Midpoint pill badges on forward Condition branch edges and key data handoff edges.
pub(super) fn edge_badges(
    form: &FlowForm,
    edges: &[(String, String, Pt, Pt)],
    agents: &[AgentProfile],
    loc: Locale,
) -> Vec<(Pt, super::super::handoff::EdgeBadge)> {
    edges
        .iter()
        .filter_map(|(from_id, to_id, from_pt, to_pt)| {
            let badge = super::super::handoff::edge_label(form, from_id, to_id, agents, loc)?;
            let mid = sample(&curve(*from_pt, *to_pt), 2)[1];
            Some((mid, badge))
        })
        .collect()
}

/// What the canvas derives from the form and the issues: rebuilt after an edit or a card
/// move, not on a pan or zoom.
pub(super) struct Geometry {
    pub(super) key: GeometryKey,
    pub(super) cards: Rc<Vec<(String, Rect2)>>,
    pub(super) edges: Rc<Vec<(String, String, Pt, Pt)>>,
    pub(super) edge_badges: Rc<Vec<(Pt, super::super::handoff::EdgeBadge)>>,
    pub(super) rework: Rc<Vec<ReworkArc>>,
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
        let edges = dependency_edges(form, &cards);
        let badges = edge_badges(form, &edges, agents, key.2);
        Self {
            key,
            edges: Rc::new(edges),
            edge_badges: Rc::new(badges),
            rework: Rc::new(rework_arcs(form, &cards)),
            cycles: Rc::new(cycle_edges(issues)),
            metas: Rc::new(
                form.nodes
                    .iter()
                    .map(|n| card_meta(form, n, issues, agents, key.2))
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
        })
        .collect();
    agent_items.push(AddItem {
        label: loc.text("workflows.canvas.no_profile").to_owned(),
        kind: NodeKind::Agent,
        profile: None,
    });

    let flow_items = vec![
        AddItem {
            label: loc.text("workflows.kind.condition").to_owned(),
            kind: NodeKind::Condition,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.loop").to_owned(),
            kind: NodeKind::Loop,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.human_approval").to_owned(),
            kind: NodeKind::HumanApproval,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.dynamic_fanout").to_owned(),
            kind: NodeKind::DynamicFanout,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.join").to_owned(),
            kind: NodeKind::Join,
            profile: None,
        },
    ];

    let data_items = vec![
        AddItem {
            label: loc.text("workflows.kind.file").to_owned(),
            kind: NodeKind::File,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.transform").to_owned(),
            kind: NodeKind::Transform,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.command").to_owned(),
            kind: NodeKind::Command,
            profile: None,
        },
    ];

    let git_test_items = vec![
        AddItem {
            label: loc.text("workflows.kind.test_pipeline").to_owned(),
            kind: NodeKind::TestPipeline,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.http_request").to_owned(),
            kind: NodeKind::HttpRequest,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.github").to_owned(),
            kind: NodeKind::GitHub,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.kind.discord_webhook").to_owned(),
            kind: NodeKind::DiscordWebhook,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.add.integration").to_owned(),
            kind: NodeKind::Integration,
            profile: None,
        },
        AddItem {
            label: loc.text("workflows.add.source_control").to_owned(),
            kind: NodeKind::SourceControl,
            profile: None,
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

pub(super) fn kind_accent(kind: NodeKind, cx: &App) -> Hsla {
    let s = theme::surfaces(cx);
    match kind {
        NodeKind::Agent => s.accent,
        NodeKind::Condition => {
            if cx.theme().is_dark() {
                rgb(0xA78BFA).into()
            } else {
                rgb(0x7C3AED).into()
            }
        }
        NodeKind::HumanApproval => theme::tone_colors(Tone::Warning, cx).fg,
        NodeKind::TestPipeline => theme::tone_colors(Tone::Success, cx).fg,
        NodeKind::OrchestratorDecision => s.running,
        NodeKind::Integration | NodeKind::SourceControl | NodeKind::GitHub => {
            theme::tone_colors(Tone::Info, cx).fg
        }
        NodeKind::Loop => rgb(0xA78BFA).into(),
        NodeKind::File | NodeKind::Transform => theme::tone_colors(Tone::Success, cx).fg,
        NodeKind::Command => theme::tone_colors(Tone::Warning, cx).fg,
        NodeKind::HttpRequest | NodeKind::DiscordWebhook => s.accent,
        NodeKind::DynamicFanout | NodeKind::Join => theme::tone_colors(Tone::Neutral, cx).fg,
    }
}

#[derive(Clone)]
pub(super) struct CardMeta {
    pub(super) id: String,
    pub(super) kind: NodeKind,
    pub(super) kind_label: String,
    pub(super) spawn: Option<String>,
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
    let kind_label = loc
        .text(&format!("workflows.kind.{}", node.kind.key()))
        .to_owned();
    let spawn = (node.kind == NodeKind::Agent
        && (node.spawn.policy != SpawnPolicy::Fixed || node.spawn.max_instances > 1))
        .then(|| {
            let key = format!("workflows.spawn.{}", node.spawn.policy.key());
            format!("{} \u{d7}{}", loc.text(&key), node.spawn.max_instances)
        });
    let card_hint = super::super::handoff::describe_step(form, node, agents, loc).card_hint;
    let hint = (!card_hint.trim().is_empty()).then_some(card_hint);
    CardMeta {
        id: node.id.clone(),
        kind: node.kind,
        kind_label,
        spawn,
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
