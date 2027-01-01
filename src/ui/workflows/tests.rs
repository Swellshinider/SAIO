use super::inspector_tabs::StepTab;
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

/// Opens a tab of the selected step and draws it.
fn show(cx: &mut gpui_kit::VisualTestContext, app: &Entity<SaioApp>, tab: StepTab) {
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.workflows_ui.editing.as_mut().unwrap().step_tab = tab;
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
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
    save_edits(&mut ed, &ws.store, Locale::English, &mut toasts);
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
        ..State::default()
    };
    assert!(!state.dismiss_overlay());
    state.editing.as_mut().unwrap().confirm_leave = true;
    state.editing.as_mut().unwrap().canvas.picker_open = true;
    assert!(state.dismiss_overlay());
    assert!(!state.editing.as_ref().unwrap().confirm_leave);
    assert!(state.editing.as_ref().unwrap().canvas.picker_open);
    assert!(state.picker_open());
    assert!(state.dismiss_overlay());
    assert!(!state.editing.as_ref().unwrap().canvas.picker_open);
    assert!(!state.picker_open());
    assert!(!state.dismiss_overlay());
    state.confirm_delete = Some(("wf".into(), "Flow".into(), false));
    assert!(state.dismiss_overlay());
    assert!(state.confirm_delete.is_none());
}

#[test]
fn revert_drops_the_edits_and_keeps_the_saved_version() {
    let dir = Scratch::new("wf-revert");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let agent = ws
        .store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let flow = ws
        .store
        .create_flow(flow_input("Build", &agent.id))
        .unwrap();

    let mut ed = Editing::from_definition(&flow);
    ed.form.description = "Changed".into();
    assert!(ed.dirty());

    revert_edits(&mut ed);
    assert!(!ed.dirty());
    assert_eq!(ed.id.as_deref(), Some(flow.id.as_str()));
    assert_eq!(ed.saved, Some((flow.version, flow.updated_at.clone())));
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

    // A source control step keeps the agent its instructions are for, and only then.
    let step = &mut form.nodes[0].node;
    step.kind = NodeKind::SourceControl;
    step.profile_id = Some("writer".into());
    assert_eq!(form.to_input().nodes[0].profile_id, None);
    form.nodes[0].node.config.prompt_template = "Summarise.".into();
    let saved = form.to_input().nodes[0].clone();
    assert_eq!(saved.profile_id.as_deref(), Some("writer"));
    assert_eq!(saved.config.prompt_template, "Summarise.");
}

#[test]
fn validation_is_redone_after_an_edit_and_not_after_a_card_move() {
    let mut ed = Editing::blank();
    let first = ed.checked(&[], None, None).issues.clone();
    assert!(
        Rc::ptr_eq(&first, &ed.checked(&[], None, None).issues),
        "cached"
    );

    ed.form.layout_mut().insert("ghost".into(), [5.0, 5.0]);
    assert!(
        Rc::ptr_eq(&first, &ed.checked(&[], None, None).issues),
        "a move is not an edit"
    );
    assert_eq!(ed.form.revision().1, 1);

    ed.form.add_node(NodeKind::Join, None, [0.0, 0.0]);
    let (after, dirty, nodes) = {
        let c = ed.checked(&[], None, None);
        (c.issues.clone(), c.input_dirty, c.input.nodes.len())
    };
    assert!(!Rc::ptr_eq(&first, &after), "an edit validates again");
    assert!(dirty);
    assert_eq!(nodes, 1);

    ed.agents_gen += 1;
    let again = ed.checked(&[], None, None).issues.clone();
    assert!(!Rc::ptr_eq(&after, &again), "new agents validate again");

    let policy = crate::model::ToolPolicy::default();
    let key = Some((std::path::PathBuf::from("p"), 1));
    let with_policy = ed.checked(&[], Some(&policy), key.clone()).issues.clone();
    assert!(
        !Rc::ptr_eq(&again, &with_policy),
        "a policy change validates again"
    );
    assert!(
        Rc::ptr_eq(&with_policy, &ed.checked(&[], Some(&policy), key).issues),
        "same policy key stays cached"
    );
}

#[test]
fn condition_form_rename_remove_connect_and_target_wiring() {
    let mut form = sample();
    let cond = form.add_node(NodeKind::Condition, None, [200.0, 0.0]);
    assert!(form.connect("step", &cond));
    let cond_node = &form.nodes.iter().find(|n| n.node.id == cond).unwrap().node;
    assert_eq!(cond_node.config.condition.branches.len(), 2);
    assert_eq!(cond_node.config.condition.branches[0].when, "approved");

    // Forward connect auto-binds the first unassigned branch.
    let next_a = form.add_node(NodeKind::Join, None, [400.0, 0.0]);
    assert!(form.connect(&cond, &next_a));
    assert_eq!(
        form.nodes
            .iter()
            .find(|n| n.node.id == cond)
            .unwrap()
            .node
            .config
            .condition
            .branches[0]
            .target,
        next_a
    );
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == next_a)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );

    // Connecting from Condition to an ancestor binds a bounded rework loop without adding a forward cycle.
    assert!(form.connect(&cond, "step"));
    let cond_branches = &form
        .nodes
        .iter()
        .find(|n| n.node.id == cond)
        .unwrap()
        .node
        .config
        .condition
        .branches;
    assert_eq!(cond_branches[1].target, "step");
    assert_eq!(cond_branches[1].max_loops, Some(2));
    assert!(
        !form
            .nodes
            .iter()
            .find(|n| n.node.id == "step")
            .unwrap()
            .node
            .depends_on
            .contains(&cond),
        "ancestor rework branch must not introduce a forward cycle"
    );

    // Switching branch 0 target to a different forward step cleans up the old forward dependency.
    let next_b = form.add_node(NodeKind::Join, None, [400.0, 120.0]);
    assert!(form.set_condition_branch_target(&cond, 0, next_b.clone()));
    assert!(
        !form
            .nodes
            .iter()
            .find(|n| n.node.id == next_a)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == next_b)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );

    // Renaming a target updates ConditionBranch.target; removing clears it.
    let pos_b = form.nodes.iter().position(|n| n.node.id == next_b).unwrap();
    assert!(form.rename_node(pos_b, "finish_step"));
    assert_eq!(
        form.nodes
            .iter()
            .find(|n| n.node.id == cond)
            .unwrap()
            .node
            .config
            .condition
            .branches[0]
            .target,
        "finish_step"
    );
    let pos_fin = form
        .nodes
        .iter()
        .position(|n| n.node.id == "finish_step")
        .unwrap();
    form.remove_node(pos_fin);
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == cond)
            .unwrap()
            .node
            .config
            .condition
            .branches[0]
            .target
            .is_empty()
    );

    // AgentDecision preserves profile_id and criteria in to_input; Rule drops profile_id.
    let cond_pos = form.nodes.iter().position(|n| n.node.id == cond).unwrap();
    form.nodes[cond_pos].node.config.condition.mode = ConditionMode::AgentDecision;
    form.nodes[cond_pos].node.config.condition.criteria = "Pick A or B".into();
    form.nodes[cond_pos].node.profile_id = Some("router_1".into());
    let out_ai = form.to_input();
    assert_eq!(
        out_ai.nodes[cond_pos].profile_id.as_deref(),
        Some("router_1")
    );
    assert_eq!(
        out_ai.nodes[cond_pos].config.condition.criteria,
        "Pick A or B"
    );
    form.nodes[cond_pos].node.config.condition.mode = ConditionMode::Rule;
    let out_rule = form.to_input();
    assert_eq!(out_rule.nodes[cond_pos].profile_id, None);
}

#[test]
fn non_agent_steps_normalize_spawn_to_default_in_to_input() {
    let mut form = sample();
    form.nodes[0].node.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 4,
        concurrency_cap: 4,
    };
    assert_eq!(
        form.to_input().nodes[0].spawn.policy,
        SpawnPolicy::PerPlanItem
    );

    for kind in [NodeKind::Condition, NodeKind::Join, NodeKind::DynamicFanout] {
        form.nodes[0].node.kind = kind;
        let out = form.to_input();
        assert_eq!(out.nodes[0].spawn, Spawn::default(), "{kind:?}");
    }
}

#[test]
fn rule_condition_refuses_unbound_third_target_and_cleans_dropped_branch_deps() {
    let mut form = sample();
    let cond = form.add_node(NodeKind::Condition, None, [200.0, 0.0]);
    assert!(form.connect("step", &cond));
    let t1 = form.add_node(NodeKind::Join, None, [400.0, 0.0]);
    let t2 = form.add_node(NodeKind::Join, None, [400.0, 100.0]);
    let t3 = form.add_node(NodeKind::Join, None, [400.0, 200.0]);

    // Both branches of ReviewApproved bind cleanly; a 3rd forward target is refused cleanly.
    assert!(form.connect(&cond, &t1));
    assert!(form.connect(&cond, &t2));
    assert!(
        !form.connect(&cond, &t3),
        "full 2-branch Rule Condition must refuse an unbound 3rd forward target"
    );
    assert!(
        !form
            .nodes
            .iter()
            .find(|n| n.node.id == t3)
            .unwrap()
            .node
            .depends_on
            .contains(&cond),
        "refused 3rd target must not receive an unbound depends_on entry"
    );

    // Switch to AgentDecision, append a 3rd branch to t3, then switch back to Rule (ChecksPassed):
    // branch 2 (t3) is dropped and its orphaned depends_on entry is removed.
    form.set_condition_mode(&cond, ConditionMode::AgentDecision, Locale::English);
    assert!(form.connect(&cond, &t3));
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == t3)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );
    assert_eq!(
        form.nodes
            .iter()
            .find(|n| n.node.id == cond)
            .unwrap()
            .node
            .config
            .condition
            .branches
            .len(),
        3
    );

    form.set_condition_mode(&cond, ConditionMode::Rule, Locale::English);
    form.set_condition_rule(&cond, ConditionRule::ChecksPassed, Locale::English);
    assert_eq!(
        form.nodes
            .iter()
            .find(|n| n.node.id == cond)
            .unwrap()
            .node
            .config
            .condition
            .branches
            .len(),
        2
    );
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == t1)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );
    assert!(
        form.nodes
            .iter()
            .find(|n| n.node.id == t2)
            .unwrap()
            .node
            .depends_on
            .contains(&cond)
    );
    assert!(
        !form
            .nodes
            .iter()
            .find(|n| n.node.id == t3)
            .unwrap()
            .node
            .depends_on
            .contains(&cond),
        "dropped 3rd branch target must have its orphaned depends_on entry removed"
    );
}

#[gpui_kit::test]
fn workflow_editor_renders_condition_split_plan_templates_and_no_side_steps_list(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-editor-cond-ui");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let agents = {
        let store = Store::open_app(&app_db).unwrap();
        crate::defaults::seed(&store).unwrap();
        store.agents().unwrap()
    };

    let fake = crate::run::fake::Scripted::shared();
    let f: crate::app::BackendFactory = std::sync::Arc::new({
        let fake = fake.clone();
        move |_| fake.clone()
    });
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                crate::project::Registry::default(),
                f,
                app_db,
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // 1. Open Plan, build & review template and verify flow inspector has NO wf-step-jump side list.
    let pbr = crate::defaults::template_plan_build_review(&agents);
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Workflows;
            app.workflows_ui.open_template(pbr);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visual_cx.debug_bounds("wf-step-jump").is_none(),
        "side Steps list must not be rendered in flow inspector"
    );

    // 2. Select Condition (IF) step -> handoff card and Condition mode control render.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.selected.only(Some("review_check".into()));
                ed.step_inputs = None;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visual_cx.debug_bounds("wf-cond-mode").is_some(),
        "Condition mode control renders"
    );
    show(visual_cx, &app, StepTab::Data);
    assert!(
        visual_cx.debug_bounds("wf-step-handoff").is_some(),
        "step communication card renders for Condition"
    );

    // 3. Select Split plan (DynamicFanout) step -> explanation renders cleanly.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.selected.only(Some("split_plan".into()));
                ed.step_inputs = None;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visual_cx.debug_bounds("wf-step-handoff").is_some(),
        "Split plan explanation renders"
    );

    show(visual_cx, &app, StepTab::Configure);

    // 4. Open Conditional routing (Agent A / Agent B) template and select its AI router Condition.
    let routing = crate::defaults::template_conditional_routing(&agents);
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.workflows_ui.open_template(routing);
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.selected.only(Some("route".into()));
                ed.step_inputs = None;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visual_cx.debug_bounds("wf-cond-mode").is_some(),
        "AI routing Condition renders cleanly"
    );

    // 5. Every step kind opens with its own explanation, in every language.
    let mut form = FlowForm::from_input(&flow_input("Kinds", &agents[0].id));
    for kind in NodeKind::ALL {
        form.add_node(kind, None, [0.0, 0.0]);
    }
    for op in crate::model::GitHubOp::ALL {
        let id = form.add_node(NodeKind::GitHub, None, [0.0, 0.0]);
        let step = form.nodes.iter_mut().find(|n| n.node.id == id).unwrap();
        step.node.config.github.op = op;
    }
    let ids = form.ids();
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.workflows_ui.open_template(form.to_input());
            app.workflows_ui.editing.as_mut().unwrap().step_tab = StepTab::Data;
        });
    });
    for locale in Locale::ALL {
        for id in &ids {
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.locale = locale;
                    let ed = app.workflows_ui.editing.as_mut().unwrap();
                    ed.selected.only(Some(id.clone()));
                    ed.step_inputs = None;
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(
                visual_cx.debug_bounds("wf-step-handoff").is_some(),
                "{id} explains itself"
            );
            assert_eq!(
                visual_cx.debug_bounds("wf-step-answers").is_some(),
                id == "human-approval" || id == "human_approval",
                "{id}"
            );
        }
    }
}

#[test]
fn source_control_action_switching_and_to_input_preserve_ci_and_sync_settings() {
    let mut form = sample();
    let sc_id = form.add_node(NodeKind::SourceControl, None, [200.0, 0.0]);
    let check = |form: &mut FlowForm, choice, on| {
        let n = form.nodes.iter_mut().find(|n| n.node.id == sc_id).unwrap();
        let boxes = publish_panel::Boxes::read(&n.node.config);
        boxes.toggled(choice, on, true).write(&mut n.node.config);
    };
    use publish_panel::Choice;
    // With an earlier pull request: clear the push, then wait, merge and update the base.
    check(&mut form, Choice::Push, false);
    check(&mut form, Choice::Ci, true);
    check(&mut form, Choice::UpdateBase, true);
    let node = &form.nodes.iter().find(|n| n.node.id == sc_id).unwrap().node;
    assert_eq!(node.config.sc_action, SourceControlAction::WaitCiAndMerge);
    assert!(node.config.wait_for_ci);
    assert!(node.config.merge_pr);
    assert!(node.config.update_base_branch);

    {
        let n = form.nodes.iter_mut().find(|n| n.node.id == sc_id).unwrap();
        n.node.config.ci_poll_seconds = 45;
        n.node.config.ci_timeout_minutes = Some(60);
    }
    let out = form.to_input();
    let saved = out.nodes.iter().find(|n| n.id == sc_id).unwrap();
    assert_eq!(saved.config.sc_action, SourceControlAction::WaitCiAndMerge);
    assert!(saved.config.wait_for_ci);
    assert_eq!(saved.config.ci_poll_seconds, 45);
    assert_eq!(saved.config.ci_timeout_minutes, Some(60));
    assert!(saved.config.update_base_branch);

    check(&mut form, Choice::Pr, true);
    check(&mut form, Choice::Merge, false);
    check(&mut form, Choice::Ci, false);
    let node = &form.nodes.iter().find(|n| n.node.id == sc_id).unwrap().node;
    assert_eq!(node.config.sc_action, SourceControlAction::PublishPr);
    assert!(!node.config.merge_pr);
    assert!(!node.config.wait_for_ci);
    assert!(!node.config.update_base_branch);

    // Switching kind away from SourceControl clears CI and base sync fields in to_input.
    {
        let n = form.nodes.iter_mut().find(|n| n.node.id == sc_id).unwrap();
        n.node.config.wait_for_ci = true;
        n.node.config.update_base_branch = true;
        n.node.kind = NodeKind::Join;
    }
    let out_join = form.to_input();
    let saved_join = out_join.nodes.iter().find(|n| n.id == sc_id).unwrap();
    assert_eq!(saved_join.config.sc_action, SourceControlAction::Full);
    assert!(!saved_join.config.wait_for_ci);
    assert!(!saved_join.config.update_base_branch);
    assert_eq!(
        saved_join.config.ci_poll_seconds,
        NodeConfig::default().ci_poll_seconds
    );
    // Kept as stored: only the CI wait reads it.
    assert_eq!(saved_join.config.ci_timeout_minutes, Some(60));
}

#[gpui_kit::test]
fn workflow_editor_renders_autonomous_pr_ci_template_and_split_source_control_inspector(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-editor-sc-split");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let agents = {
        let store = Store::open_app(&app_db).unwrap();
        crate::defaults::seed(&store).unwrap();
        store.agents().unwrap()
    };

    let fake = crate::run::fake::Scripted::shared();
    let f: crate::app::BackendFactory = std::sync::Arc::new({
        let fake = fake.clone();
        move |_| fake.clone()
    });
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                crate::project::Registry::default(),
                f,
                app_db,
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    let tpl = crate::defaults::template_autonomous_pr_ci(&agents);
    let form = FlowForm::from_input(&tpl);
    let by_id = |id: &str| {
        form.nodes
            .iter()
            .find(|n| n.node.id == id)
            .unwrap()
            .node
            .clone()
    };
    let open_pr_h = handoff::describe_step(&form, &by_id("open_pr"), &agents, Locale::English);
    let ci_merge_h = handoff::describe_step(&form, &by_id("ci_merge"), &agents, Locale::English);
    let ci_check_h = handoff::describe_step(&form, &by_id("ci_check"), &agents, Locale::English);
    assert_ne!(open_pr_h.produces, ci_merge_h.produces);
    assert!(
        ci_check_h
            .receives
            .iter()
            .any(|line| line.contains("ci_merge") && line.contains("CI")),
        "ci_check handoff should mention CI status from ci_merge: {:?}",
        ci_check_h.receives
    );

    // Load template via open_template and inspect `open_pr` (`PublishPr`).
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Workflows;
            app.workflows_ui.open_template(tpl);
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.selected.only(Some("open_pr".into()));
                ed.step_inputs = None;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("wf-sc-push").is_some());
    assert!(visual_cx.debug_bounds("wf-sc-pr").is_some());
    assert!(visual_cx.debug_bounds("wf-step-ci-poll").is_none());
    assert!(visual_cx.debug_bounds("wf-step-merge-method").is_none());
    // Force push is in the Execution tab.
    assert!(visual_cx.debug_bounds("wf-step-force-push").is_none());
    show(visual_cx, &app, StepTab::Execution);
    assert!(visual_cx.debug_bounds("wf-step-force-push").is_some());
    show(visual_cx, &app, StepTab::Configure);

    // Switch selection to `ci_merge` (`WaitCiAndMerge` with `wait_for_ci = true`).
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.selected.only(Some("ci_merge".into()));
                ed.step_inputs = None;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("wf-step-ci-poll").is_some());
    assert!(visual_cx.debug_bounds("wf-step-ci-timeout").is_some());
    assert!(visual_cx.debug_bounds("wf-step-merge-method").is_some());
    assert!(visual_cx.debug_bounds("wf-sc-update_base").is_some());
    // It commits nothing, so it asks neither for text nor about conflicts.
    assert!(visual_cx.debug_bounds("wf-sc-instructions").is_none());
    show(visual_cx, &app, StepTab::Execution);
    assert!(visual_cx.debug_bounds("wf-step-execution").is_some());
    assert!(visual_cx.debug_bounds("wf-conflict-ask").is_none());
}

#[gpui_kit::test]
fn escape_dismisses_step_picker_clears_query_and_restores_canvas_focus(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::app::bind_keys(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-picker-escape");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let agents = {
        let store = Store::open_app(&app_db).unwrap();
        crate::defaults::seed(&store).unwrap();
        store.agents().unwrap()
    };
    let fake = crate::run::fake::Scripted::shared();
    let f: crate::app::BackendFactory = std::sync::Arc::new({
        let fake = fake.clone();
        move |_| fake.clone()
    });
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                crate::project::Registry::default(),
                f,
                app_db,
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    let tpl = crate::defaults::template_plan_build_review(&agents);
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Workflows;
            app.workflows_ui.open_template(tpl);
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                ed.canvas.picker_open = true;
            }
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    // Populate and focus the search input, then press Escape.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let ed = app.workflows_ui.editing.as_ref().expect("editing");
            let q = ed.canvas.picker_query.clone().expect("picker_query");
            q.update(cx, |inp, cx| {
                inp.set_value("git", window, cx);
                inp.focus(window, cx);
            });
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    visual_cx.update(|window, cx| {
        let app_read = app.read(cx);
        let ed = app_read.workflows_ui.editing.as_ref().expect("editing");
        assert!(
            !ed.canvas.picker_open,
            "Escape must dismiss the step catalog picker"
        );
        let q = ed.canvas.picker_query.as_ref().expect("picker_query");
        assert_eq!(q.read(cx).value(), "", "Escape must clear the search query");
        let fh = ed.canvas.focus_handle().expect("canvas focus handle");
        assert!(
            fh.is_focused(window),
            "Escape dismissing the picker must restore focus to the canvas"
        );
    });

    // The shortcuts undo and redo a change made on the canvas.
    let steps = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let ed = app.read(cx).workflows_ui.editing.as_ref().unwrap();
            ed.form.nodes.len()
        })
    };
    let before = steps(visual_cx);
    app.update(visual_cx, |app, _| {
        let ed = app.workflows_ui.editing.as_mut().unwrap();
        ed.selected.only(Some(ed.form.nodes[0].node.id.clone()));
    });
    visual_cx.simulate_keystrokes("delete");
    assert_eq!(steps(visual_cx), before - 1);
    #[cfg(not(target_os = "macos"))]
    let (undo, redo) = ("ctrl-z", "ctrl-y");
    #[cfg(target_os = "macos")]
    let (undo, redo) = ("cmd-z", "cmd-y");
    visual_cx.simulate_keystrokes(undo);
    assert_eq!(steps(visual_cx), before);
    visual_cx.simulate_keystrokes(redo);
    assert_eq!(steps(visual_cx), before - 1);
}

#[test]
fn saving_keeps_when_a_step_starts() {
    let mut input = flow_input("Race", "a1");
    input.nodes[0].start_when = crate::model::StartWhen::First;
    let saved = FlowForm::from_input(&input).to_input();
    assert_eq!(saved.nodes[0].start_when, crate::model::StartWhen::First);
}
