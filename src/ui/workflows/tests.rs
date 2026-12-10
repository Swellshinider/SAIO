use super::*;
use crate::project::{
    self,
    tests::{Scratch, plain},
};
use crate::store::tests::agent_input;
use crate::ui::Toasts;
use core::prelude::v1::test;

fn flow_input(name: &str, agent_id: &str) -> FlowInput {
    let mut step = FlowNode::new("step", NodeKind::Agent);
    step.profile_id = Some(agent_id.into());
    FlowInput {
        name: name.into(),
        description: String::new(),
        nodes: vec![step],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    }
}

fn sample() -> FlowForm {
    FlowForm::from_input(&flow_input("Build", "a1"))
}

#[test]
fn rename_rewrites_dependencies_and_rework_edges() {
    let mut form = sample();
    form.edges.push(ReworkEdge {
        from: "step".into(),
        to: "step".into(),
        max_loops: 1,
    });
    let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
    assert!(form.connect("step", &second));
    assert!(form.rename_node(0, "  plan "));
    assert_eq!(form.nodes[0].node.id, "plan");
    assert_eq!(form.nodes[1].node.depends_on, ["plan"]);
    assert_eq!(form.edges[0].from, "plan");
    assert_eq!(form.edges[0].to, "plan");
}

#[test]
fn rename_refuses_empty_and_taken_ids() {
    let mut form = sample();
    form.add_node(NodeKind::Join, None, [100.0, 0.0]);
    assert!(!form.rename_node(0, "   "));
    assert!(!form.rename_node(0, "join"));
    assert!(form.rename_node(0, "step"));
}

#[test]
fn remove_cleans_dependencies_and_rework_edges() {
    let mut form = sample();
    let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
    form.connect("step", &second);
    form.add_edge();
    form.remove_node(0);
    assert!(form.nodes[0].node.depends_on.is_empty());
    assert!(form.edges.is_empty());
    assert!(!form.layout.contains_key("step"));
}

#[test]
fn connecting_adds_a_dependency_and_refuses_links_that_make_no_sense() {
    let mut form = sample();
    let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
    assert!(!form.connect("step", "step"));
    assert!(!form.connect("ghost", &second));
    assert!(form.connect("step", &second));
    assert!(!form.connect("step", &second));
    assert!(form.disconnect("step", &second));
    assert!(!form.disconnect("step", &second));
}

#[test]
fn stages_group_steps_by_depth_and_stop_on_a_cycle() {
    let node = |id: &str, deps: &[&str]| {
        let mut n = FlowNode::new(id, NodeKind::Join);
        n.depends_on = deps.iter().map(|s| s.to_string()).collect();
        n
    };
    let nodes = [
        node("plan", &[]),
        node("build", &["plan"]),
        node("review", &["plan"]),
        node("gate", &["build", "review"]),
    ];
    assert_eq!(
        stages(&nodes),
        vec![vec!["plan"], vec!["build", "review"], vec!["gate"]]
    );
    assert_eq!(chain(&nodes), "plan \u{2192} build, review \u{2192} gate");

    let cycle = [node("a", &["b"]), node("b", &["a"])];
    assert_eq!(stages(&cycle).iter().map(Vec::len).sum::<usize>(), 2);
}

#[test]
fn move_swaps_neighbours_and_stops_at_the_ends() {
    let mut form = sample();
    form.add_node(NodeKind::Join, None, [100.0, 0.0]);
    assert!(!form.move_node(0, -1));
    assert!(form.move_node(0, 1));
    assert_eq!(form.ids(), ["join", "step"]);
    assert!(!form.move_node(1, 1));
}

#[test]
fn saving_stores_the_positions_and_a_move_alone_is_no_new_version() {
    let dir = Scratch::new("wf-layout");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let agent = ws
        .store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let flow = ws
        .store
        .create_flow(flow_input("Build", &agent.id))
        .unwrap();
    assert_eq!(flow.version, 1);

    let mut ed = Editing::from_definition(&flow);
    assert!(!ed.dirty());
    ed.form.layout.insert("step".into(), [42.0, 88.0]);
    assert!(ed.dirty());

    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &dir.0,
        runner: None,
    };
    save_edits(&mut ed, &mut cx);
    let saved = ws.store.flow(&flow.id).unwrap();
    assert_eq!(saved.version, 1, "moving a node creates no new version");
    assert_eq!(saved.layout.get("step"), Some(&[42.0, 88.0]));
}

#[test]
fn duplicating_keeps_positions_and_starts_unsaved() {
    let dir = Scratch::new("wf-dup");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let agent = ws
        .store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let flow = ws
        .store
        .create_flow(flow_input("Build", &agent.id))
        .unwrap();
    let flow = ws
        .store
        .save_flow_layout(&flow.id, &BTreeMap::from([("step".into(), [12.0, 34.0])]))
        .unwrap();
    let copy = duplicate(&flow, Locale::English);
    assert!(copy.id.is_none());
    assert_eq!(copy.form.name, "Copy of Build");
    assert_eq!(copy.form.layout.get("step"), Some(&[12.0, 34.0]));
}

#[test]
fn dismiss_overlay_closes_confirm_leave_modal() {
    let mut state = State {
        editing: Some(Editing::blank()),
    };
    assert!(!state.dismiss_overlay());
    state.editing.as_mut().unwrap().confirm_leave = true;
    assert!(state.dismiss_overlay());
    assert!(!state.editing.as_ref().unwrap().confirm_leave);
    assert!(!state.dismiss_overlay());
}

#[test]
fn editing_stage_brief_persists_bumps_version_and_reverts() {
    let dir = Scratch::new("wf-brief");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let agent = ws
        .store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let flow = ws
        .store
        .create_flow(flow_input("Guided", &agent.id))
        .unwrap();
    assert_eq!(flow.version, 1);

    let mut ed = Editing::from_definition(&flow);
    assert!(!ed.dirty());
    ed.form.nodes[0].brief = "  Focus on tests only.  ".into();
    assert!(ed.dirty());

    // Revert restores the original blank brief.
    revert_edits(&mut ed);
    assert!(!ed.dirty());
    assert!(ed.form.nodes[0].brief.is_empty());

    // Editing and saving trims the brief and creates version 2.
    ed.form.nodes[0].brief = "  Focus on tests only.  ".into();
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &dir.0,
        runner: None,
    };
    save_edits(&mut ed, &mut cx);
    let saved = ws.store.flow(&flow.id).unwrap();
    assert_eq!(saved.version, 2);
    assert_eq!(saved.nodes[0].config.brief, "Focus on tests only.");
    assert!(!ed.dirty());
}

#[test]
fn guided_template_is_valid_and_guided_ready() {
    let dir = Scratch::new("wf-guided-tpl");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let planner = ws
        .store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let mut worker_in = agent_input("Builder", "worker");
    worker_in.permissions.filesystem.write = true;
    let worker = ws.store.create_agent(worker_in).unwrap();
    let reviewer = ws
        .store
        .create_agent(agent_input("Reviewer", "reviewer"))
        .unwrap();
    let agents = vec![planner, worker, reviewer];

    let ed = Editing::guided_template(&agents, Locale::English);
    let input = ed.form.to_input();
    assert!(ed.id.is_none());
    let issues = flow::validate(&input, &agents);
    assert!(!flow::has_errors(&issues), "{issues:?}");
    let stages = guide::check_guided_input(&input.nodes, &input.rework_edges, &agents).unwrap();
    let ids: Vec<&str> = stages.iter().map(|s| s.node_id.as_str()).collect();
    assert_eq!(ids, ["plan", "approve_plan", "build", "review"]);
}

#[test]
fn only_a_source_control_step_keeps_its_publishing_settings() {
    // A flow saved without the settings asks for approval and does not merge.
    let old = r#"{"expiry_hours":null,"commands":[],"options":[]}"#;
    let config: NodeConfig = serde_json::from_str(old).unwrap();
    assert!(!config.skip_approval && !config.merge_pr);

    assert!(!config.force_push);
    assert_eq!(config.merge_method, MergeMethod::Merge);

    let mut form = sample();
    for kind in [NodeKind::SourceControl, NodeKind::Join] {
        form.nodes[0].expiry = 6;
        let step = &mut form.nodes[0].node;
        step.kind = kind;
        step.approval_required = false;
        step.config.skip_approval = true;
        step.config.merge_pr = true;
        step.config.force_push = true;
        step.config.merge_method = MergeMethod::Squash;
        let saved = form.to_input().nodes[0].config.clone();
        let publishes = kind == NodeKind::SourceControl;
        assert_eq!(
            (saved.skip_approval, saved.merge_pr, saved.force_push),
            (publishes, publishes, publishes)
        );
        let method = if publishes {
            MergeMethod::Squash
        } else {
            MergeMethod::Merge
        };
        assert_eq!(saved.merge_method, method);
        // Its publishing approvals can expire. A join asks for nothing, so its expiry goes.
        assert_eq!(saved.expiry_hours, publishes.then_some(6));
    }
    // Any step that asks before it starts keeps its expiry.
    form.nodes[0].node.approval_required = true;
    assert_eq!(form.to_input().nodes[0].config.expiry_hours, Some(6));
}
