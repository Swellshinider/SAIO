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
            })
            .collect(),
        edges,
        settings: FlowSettings::default(),
        layout: BTreeMap::new(),
    }
}

#[test]
fn auto_layout_puts_a_stage_in_a_centered_column() {
    let chain = [node("a", &[]), node("b", &["a"]), node("c", &["b"])];
    let join_sz = shapes::node_size(NodeKind::Join);
    let layout = auto_layout(&chain);
    assert_eq!(layout["a"], [0.0, 0.0]);
    assert_eq!(layout["b"], [join_sz.x + COLUMN_GAP, 0.0]);
    assert_eq!(layout["c"], [(join_sz.x + COLUMN_GAP) * 2.0, 0.0]);

    let diamond = [
        node("plan", &[]),
        node("build", &["plan"]),
        node("review", &["plan"]),
        node("gate", &["build", "review"]),
    ];
    let layout = auto_layout(&diamond);
    let col2_h = join_sz.y * 2.0 + ROW_GAP;
    let center_y = (col2_h - join_sz.y) * 0.5;
    assert_eq!(layout["plan"], [0.0, center_y]);
    assert_eq!(layout["build"], [join_sz.x + COLUMN_GAP, 0.0]);
    assert_eq!(
        layout["review"],
        [join_sz.x + COLUMN_GAP, join_sz.y + ROW_GAP]
    );
    assert_eq!(layout["gate"], [(join_sz.x + COLUMN_GAP) * 2.0, center_y]);

    let cycle = [node("a", &["b"]), node("b", &["a"])];
    assert_eq!(auto_layout(&cycle).len(), 2);
    assert!(auto_layout(&[]).is_empty());
}

#[test]
fn fill_missing_keeps_saved_positions_and_forgets_gone_steps() {
    let nodes = [node("a", &[]), node("b", &["a"])];
    let join_sz = shapes::node_size(NodeKind::Join);
    let mut layout = BTreeMap::from([
        ("a".to_owned(), [7.0, 9.0]),
        ("gone".to_owned(), [1.0, 1.0]),
    ]);
    fill_missing(&mut layout, &nodes);
    assert_eq!(layout["a"], [7.0, 9.0]);
    assert_eq!(layout["b"], [join_sz.x + COLUMN_GAP, 0.0]);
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
    for below in [false, true] {
        let edge = DepEdge {
            from_id: "a".into(),
            to_id: "b".into(),
            from: Pt::new(0.0, 0.0),
            to: Pt::new(200.0, 100.0),
            below,
        };
        let middle = sample(&curve(edge.from, edge.to, below), 2)[1];
        let hit = |dy: f32, zoom| edge_hit(&edge, middle.add(Pt::new(0.0, dy)), zoom);
        assert!(hit(0.0, 1.0));
        assert!(hit(5.0, 1.0));
        assert!(!hit(-60.0, 1.0));
        assert!(hit(10.0, 0.5));
        assert!(!hit(-90.0, 0.5));
        assert!(!edge_hit(&edge, Pt::new(500.0, 500.0), 1.0));
    }
}

#[test]
fn a_loop_and_an_if_leave_by_the_right_and_by_the_bottom() {
    let mut owner = node("loop", &[]);
    owner.kind = NodeKind::Loop;
    owner.config.loop_cfg.target_node = "build".into();
    let nodes = [
        owner,
        node("after", &["loop"]),
        node("build", &["loop"]),
        node("test", &["build"]),
    ];
    let mut f = form(&nodes, vec![]);
    f.layout = auto_layout(&nodes);
    assert!(
        f.layout["after"][1] > f.layout["build"][1],
        "what runs after goes below"
    );
    let cards = card_rects(&f);
    let rect = |id: &str| cards.iter().find(|(c, _)| c == id).unwrap().1;
    let edges = dependency_edges(&f, &cards);
    let edge = |to: &str| edges.iter().find(|e| e.to_id == to).unwrap();
    assert!(!edge("build").below);
    assert!(edge("after").below);
    assert_eq!(edge("after").from, shapes::bottom_port(rect("loop")));
    let arcs = rework_arcs(&f, &cards, Locale::English);
    assert_eq!(arcs.len(), 1, "one way back, from the last repeated step");
    assert_eq!(arcs[0].from, shapes::top_port(rect("test")));
    assert_eq!(arcs[0].to, shapes::top_port(rect("loop")));

    // An else that goes back runs under the cards.
    let mut cond = node("if", &["a"]);
    cond.kind = NodeKind::Condition;
    cond.config.condition = crate::ui::workflows::form::default_condition_config(None);
    cond.config.condition.branches[1].target = "a".into();
    let nodes = [node("a", &[]), cond];
    let mut f = form(&nodes, vec![]);
    f.layout = auto_layout(&nodes);
    let cards = card_rects(&f);
    let arcs = rework_arcs(&f, &cards, Locale::English);
    assert!(arcs[0].below);
    let lowest = cards.iter().map(|(_, r)| r.max.y).fold(0.0, f32::max);
    assert!(sample(&arc_curve(&arcs[0]), 2)[1].y > lowest);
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
        \x20   n0([\"plan \u{b7} join\"])\n\
        \x20   n1[\"say #quot;hi#quot; \u{b7} agent\"]\n\
        \x20   n2([\"gate \u{b7} join\"])\n\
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
    let join_sz = shapes::node_size(NodeKind::Join);
    let limit = crate::model::LAYOUT_LIMIT;
    assert_eq!(layout["a"], [limit, -limit]);
    assert_eq!(layout["b"], [join_sz.x + COLUMN_GAP, 0.0]);
    assert_eq!(layout["c"], [(join_sz.x + COLUMN_GAP) * 2.0, 0.0]);
    let cards = card_rects(&FlowForm {
        layout,
        ..form(&nodes, vec![])
    });
    let all = bounds(&cards);
    assert!(all.is_finite() && all.width() > 0.0);
    assert!(bounds(&[]).is_finite());
}

#[test]
fn the_camera_maps_window_pixels_at_any_interface_zoom() {
    let mut camera = State {
        ui: 2.0,
        ..State::default()
    };
    let at = gpui_kit::point(gpui_kit::px(200.0), gpui_kit::px(100.0));
    assert_eq!(camera.screen_to_scene(at), Pt::new(100.0, 50.0));
    // Zooming keeps the point under the pointer in place.
    camera.zoom_at(1.25, at);
    assert_eq!(camera.screen_to_scene(at), Pt::new(100.0, 50.0));
}

#[test]
fn the_dot_grid_stays_within_its_budget_at_any_zoom_and_size() {
    for (zoom, w, h) in [
        (1.0, 1200.0, 800.0),
        (0.25, 1200.0, 800.0),
        (0.25, 8000.0 / 0.25, 4000.0 / 0.25),
    ] {
        let step = paint::dot_step(zoom, Pt::new(w, h));
        let dots = (w / step + 2.0) * (h / step + 2.0);
        assert!(dots <= 1200.0, "{dots} dots at zoom {zoom}");
        assert!(
            step >= 24.0 && (step / 24.0).fract() == 0.0,
            "aligned to the grid"
        );
    }
}

#[test]
fn dependency_edges_follow_the_cards_of_a_large_flow() {
    let nodes: Vec<FlowNode> = (0..200)
        .map(|i| {
            let dep = if i == 0 {
                vec![]
            } else {
                vec![format!("n{}", i - 1)]
            };
            let mut n = node(&format!("n{i}"), &[]);
            n.depends_on = dep;
            n
        })
        .collect();
    let mut f = form(&nodes, vec![]);
    fill_missing(&mut f.layout, &nodes);
    let edges = dependency_edges(&f, &card_rects(&f));
    assert_eq!(edges.len(), 199);
    assert_eq!(
        (edges[0].from_id.as_str(), edges[0].to_id.as_str()),
        ("n0", "n1")
    );
}

#[test]
fn tab_cycling_walks_nodes_forward_and_backward() {
    let mut ed =
        crate::ui::workflows::Editing::from_definition(&crate::model::WorkflowDefinition {
            id: "f1".into(),
            name: "Flow".into(),
            description: String::new(),
            version: 1,
            nodes: vec![node("a", &[]), node("b", &["a"]), node("c", &["b"])],
            rework_edges: vec![],
            data_edges: vec![],
            settings: FlowSettings::default(),
            updated_at: String::new(),
            versions: vec![],
            layout: BTreeMap::new(),
        });
    assert!(cycle_selection(&mut ed, false));
    assert_eq!(ed.selected.as_deref(), Some("a"));
    assert!(cycle_selection(&mut ed, false));
    assert_eq!(ed.selected.as_deref(), Some("b"));
    assert!(cycle_selection(&mut ed, false));
    assert_eq!(ed.selected.as_deref(), Some("c"));
    assert!(cycle_selection(&mut ed, false));
    assert_eq!(ed.selected.as_deref(), Some("a"));
    assert!(cycle_selection(&mut ed, true));
    assert_eq!(ed.selected.as_deref(), Some("c"));
}

#[test]
fn mermaid_draws_condition_as_diamond_with_branch_and_rework_labels() {
    let mut build = node("build", &[]);
    build.kind = NodeKind::Agent;
    let mut check = node("check", &["build"]);
    check.kind = NodeKind::Condition;
    check.config.condition = crate::model::ConditionConfig {
        mode: crate::model::ConditionMode::Rule,
        rule: crate::model::ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            crate::model::ConditionBranch {
                label: "Approved".into(),
                when: "approved".into(),
                target: "ship".into(),
                max_loops: None,
            },
            crate::model::ConditionBranch {
                label: "Needs fixes".into(),
                when: "changes_requested".into(),
                target: "build".into(),
                max_loops: Some(2),
            },
        ],
    };
    let ship = node("ship", &["check"]);
    let text = mermaid(&form(&[build, check, ship], vec![]));
    assert!(text.contains("n1{\"check \u{b7} condition\"}"), "{text}");
    assert!(text.contains("n1 -->|Approved| n2"), "{text}");
    assert!(text.contains("n1 -.->|Needs fixes \u{d7}2| n0"), "{text}");
}

#[test]
fn edge_badges_never_overlap_cards_or_each_other_at_any_zoom() {
    let ids = [
        "plan",
        "approve_plan",
        "fanout",
        "build",
        "integrate",
        "review",
    ];
    let labels = ["Plano", "", "1 por item", "", "Ramo"];
    for zoom in [0.53_f32, 0.55, 0.75, 1.0] {
        let cards: Vec<Rect2> = ids
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let min = Pt::new(i as f32 * COLUMN * zoom, 0.0);
                Rect2::from_min_size(min, CARD.scale(zoom))
            })
            .collect();
        let mut placed: Vec<Rect2> = Vec::new();
        for (i, label) in labels.iter().enumerate() {
            if label.is_empty() {
                continue;
            }
            let from = cards[i].right_center();
            let to = cards[i + 1].left_center();
            let anchor = Pt::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
            let (pill_size, _, _, _) = pill_metrics(label, zoom);
            let center = place_badge_screen(anchor, pill_size, &cards, &placed);
            let half = pill_size.scale(0.5);
            let pill = Rect2 {
                min: Pt::new(center.x - half.x, center.y - half.y),
                max: Pt::new(center.x + half.x, center.y + half.y),
            };
            for card in &cards {
                assert!(
                    !rects_overlap(pill, *card),
                    "pill '{label}' overlapped card at zoom {zoom}: pill={pill:?} card={card:?}"
                );
            }
            for other in &placed {
                assert!(
                    !rects_overlap(pill, *other),
                    "pill '{label}' overlapped another pill at zoom {zoom}"
                );
            }
            placed.push(pill);
        }
    }
}

#[test]
fn rework_badge_sits_strictly_above_curve_apex_at_51_percent() {
    let zoom = 0.51_f32;
    let from = Pt::new(1000.0, 40.0);
    let to = Pt::new(400.0, 40.0);
    let apex_scene = sample(&arc_top(from, to), 2)[1];
    let anchor_screen = Pt::new(apex_scene.x * zoom, apex_scene.y * zoom);
    let (pill_size, _, _, _) = pill_metrics("\u{d7}2", zoom);
    let center = place_rework_badge_screen(anchor_screen, pill_size, false);
    let pill_bottom = center.y + pill_size.y * 0.5;
    assert!(
        pill_bottom < anchor_screen.y - 5.0,
        "rework badge bottom ({pill_bottom}) must sit strictly above curve apex ({})",
        anchor_screen.y
    );
}

#[test]
fn diamond_and_hexagon_hit_testing_matches_silhouette() {
    let cond_rect = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::Condition));
    assert!(shapes::contains_point(
        NodeKind::Condition,
        cond_rect,
        cond_rect.center()
    ));
    assert!(
        !shapes::contains_point(NodeKind::Condition, cond_rect, Pt::new(6.0, 6.0)),
        "outside top-left corner of diamond must miss"
    );
    assert!(
        !shapes::contains_point(
            NodeKind::Condition,
            cond_rect,
            Pt::new(cond_rect.max.x - 6.0, cond_rect.max.y - 6.0)
        ),
        "outside bottom-right corner of diamond must miss"
    );

    let hex_rect = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::DynamicFanout));
    assert!(shapes::contains_point(
        NodeKind::DynamicFanout,
        hex_rect,
        hex_rect.center()
    ));
    assert!(
        !shapes::contains_point(NodeKind::DynamicFanout, hex_rect, Pt::new(2.0, 2.0)),
        "outside top-left corner of hexagon must miss"
    );
}

#[test]
fn mermaid_exports_distinct_shapes_for_special_nodes() {
    let mut fanout = node("split", &[]);
    fanout.kind = NodeKind::DynamicFanout;
    let mut tr = node("parse", &["split"]);
    tr.kind = NodeKind::Transform;
    let mut join = node("merge", &["parse"]);
    join.kind = NodeKind::Join;
    let text = mermaid(&form(&[fanout, tr, join], vec![]));
    assert!(
        text.contains("n0{{\"split \u{b7} dynamic_fanout\"}}"),
        "{text}"
    );
    assert!(text.contains("n1[/\"parse \u{b7} transform\"/]"), "{text}");
    assert!(text.contains("n2([\"merge \u{b7} join\"])"), "{text}");
}

#[test]
fn conditional_routing_auto_layout_centers_diamond_vertically() {
    let agents = vec![];
    let tpl = crate::defaults::template_conditional_routing(&agents);
    let layout = auto_layout(&tpl.nodes);
    let rect = |id: &str| {
        let n = tpl.nodes.iter().find(|n| n.id == id).unwrap();
        let at = layout[id];
        Rect2::from_min_size(Pt::new(at[0], at[1]), shapes::node_size(n.kind))
    };
    let (route, a, b) = (rect("route"), rect("agent_a"), rect("agent_b"));
    let expected_mid = (a.center().y + b.center().y) * 0.5;
    assert!((route.center().y - expected_mid).abs() < 0.01);
    assert!(route.max.x < a.min.x);
    assert!(a.max.y < b.min.y);
}

#[test]
fn all_node_kinds_have_positive_sizes_and_insets_inside_bounds() {
    for kind in NodeKind::ALL {
        let sz = shapes::node_size(kind);
        let rect = Rect2::from_min_size(Pt::ZERO, sz);
        let (l, r, t, b) = shapes::content_insets(kind);
        assert!(sz.x > l + r && sz.y > t + b, "{kind:?}: insets exceed size");
        let corners = [
            Pt::new(l, t),
            Pt::new(sz.x - r, t),
            Pt::new(sz.x - r, sz.y - b),
            Pt::new(l, sz.y - b),
        ];
        for corner in corners {
            assert!(
                shapes::contains_point(kind, rect, corner),
                "{kind:?}: inner corner {corner:?} falls outside silhouette {sz:?}"
            );
        }
    }
}

#[test]
fn silhouette_hit_test_and_ports_match_non_rectangular_shapes() {
    let pill = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::Join));
    assert!(shapes::contains_point(NodeKind::Join, pill, pill.center()));
    assert!(!shapes::contains_point(
        NodeKind::Join,
        pill,
        Pt::new(1.0, 1.0)
    ));

    let gate = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::HumanApproval));
    assert!(shapes::contains_point(
        NodeKind::HumanApproval,
        gate,
        gate.center()
    ));
    assert!(!shapes::contains_point(
        NodeKind::HumanApproval,
        gate,
        Pt::new(1.0, 1.0)
    ));

    let para = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::Transform));
    assert!(shapes::contains_point(
        NodeKind::Transform,
        para,
        para.center()
    ));
    assert!(!shapes::contains_point(
        NodeKind::Transform,
        para,
        Pt::new(1.0, 1.0)
    ));
    assert_eq!(
        shapes::input_port(NodeKind::Transform, para).x,
        shapes::PARALLELOGRAM_SKEW * 0.5
    );
    assert_eq!(
        shapes::output_port(NodeKind::Transform, para).x,
        para.max.x - shapes::PARALLELOGRAM_SKEW * 0.5
    );

    let doc = Rect2::from_min_size(Pt::ZERO, shapes::node_size(NodeKind::File));
    assert!(shapes::contains_point(NodeKind::File, doc, doc.center()));
    assert!(
        !shapes::contains_point(NodeKind::File, doc, Pt::new(doc.max.x - 1.0, 1.0)),
        "cut-off dog-ear corner must miss Document hit-test"
    );
}

#[test]
fn arc_top_clears_taller_intermediate_node() {
    let cards = vec![
        (
            "a".to_owned(),
            Rect2::from_min_size(Pt::new(0.0, 100.0), Pt::new(120.0, 60.0)),
        ),
        (
            "mid".to_owned(),
            Rect2::from_min_size(Pt::new(200.0, 0.0), Pt::new(120.0, 220.0)),
        ),
        (
            "b".to_owned(),
            Rect2::from_min_size(Pt::new(400.0, 100.0), Pt::new(120.0, 60.0)),
        ),
    ];
    let f = form(
        &[node("a", &[]), node("b", &["a"])],
        vec![ReworkEdge {
            from: "b".into(),
            to: "a".into(),
            max_loops: 2,
        }],
    );
    let arcs = rework_arcs(&f, &cards, Locale::English);
    assert_eq!(arcs.len(), 1);
    let curve = arc_curve(&arcs[0]);
    let apex = sample(&curve, 2)[1];
    assert!(
        apex.y < 0.0,
        "rework arc apex ({}) must clear tall intermediate node at y=0",
        apex.y
    );
}

#[test]
fn auto_layout_handles_disconnected_and_mixed_height_stages() {
    let mut cond = node("c", &[]);
    cond.kind = NodeKind::Condition;
    let join = node("j", &[]);
    let layout = auto_layout(&[cond, join]);
    assert_eq!(layout.len(), 2);
    let c_h = shapes::node_size(NodeKind::Condition).y;
    let j_h = shapes::node_size(NodeKind::Join).y;
    assert_eq!(layout["c"][1], 0.0);
    assert_eq!(layout["j"][1], c_h + ROW_GAP);
    assert!(layout["j"][1] + j_h > layout["c"][1] + c_h);
}

#[test]
fn place_new_node_prefers_center_and_avoids_overlapping_existing_cards() {
    let sz = shapes::node_size(NodeKind::Loop);
    let center = Pt::new(300.0, 200.0);
    assert_eq!(
        place_new_node(&[], center, sz),
        [center.x - sz.x * 0.5, center.y - sz.y * 0.5]
    );

    let occupied = vec![(
        "build".to_owned(),
        Rect2::from_min_size(
            Pt::new(center.x - sz.x * 0.5, center.y - sz.y * 0.5),
            shapes::node_size(NodeKind::Agent),
        ),
    )];
    let placed = place_new_node(&occupied, center, sz);
    let cand = Rect2::from_min_size(Pt::new(placed[0], placed[1]), sz);
    assert!(
        !rects_overlap(cand, occupied[0].1),
        "new node {cand:?} overlapped occupied {:?}",
        occupied[0].1
    );
    assert!(placed[1] > occupied[0].1.max.y, "expected placement below");

    // Stack another card directly in the first downward slot and ensure the third avoids both.
    let mut stacked = occupied;
    stacked.push(("loop1".to_owned(), cand));
    let placed2 = place_new_node(&stacked, center, sz);
    let cand2 = Rect2::from_min_size(Pt::new(placed2[0], placed2[1]), sz);
    for (_, existing) in &stacked {
        assert!(
            !rects_overlap(cand2, *existing),
            "second new node {cand2:?} overlapped {existing:?}"
        );
    }

    // Negative coordinates are preserved when unoccupied.
    let neg_center = Pt::new(-300.0, -200.0);
    assert_eq!(
        place_new_node(&[], neg_center, sz),
        [neg_center.x - sz.x * 0.5, neg_center.y - sz.y * 0.5]
    );

    // Near +LAYOUT_LIMIT, clamping happens before overlap checks so the new node stays in bounds
    // without overlapping a card sitting on the boundary.
    let limit = crate::model::LAYOUT_LIMIT;
    let boundary = vec![(
        "edge".to_owned(),
        Rect2::from_min_size(Pt::new(limit, limit), sz),
    )];
    let placed_edge = place_new_node(&boundary, Pt::new(limit, limit), sz);
    assert!(
        placed_edge[0].abs() <= limit && placed_edge[1].abs() <= limit,
        "placed_edge {placed_edge:?} exceeded LAYOUT_LIMIT {limit}"
    );
    let edge_cand = Rect2::from_min_size(Pt::new(placed_edge[0], placed_edge[1]), sz);
    assert!(
        !rects_overlap(edge_cand, boundary[0].1),
        "clamped node {edge_cand:?} overlapped boundary card {:?}",
        boundary[0].1
    );
}
