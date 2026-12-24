use super::clipboard::Clipboard;
use super::selection::clamp_delta;
use super::*;
use crate::model::{ConditionBranch, LAYOUT_LIMIT};
use crate::project::{
    self,
    tests::{Scratch, plain},
};
use core::prelude::v1::test;
use std::collections::BTreeSet;

fn ids(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn step(id: &str, kind: NodeKind, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, kind);
    node.depends_on = deps.iter().map(|d| (*d).to_owned()).collect();
    node
}

/// `outside` → `plan` → `loop` (repeating `build`) and an `if` leading to `plan` and `outside`.
fn input() -> FlowInput {
    let mut each = step("loop", NodeKind::Loop, &["plan"]);
    each.config.loop_cfg.items_expr = "{{plan.items}}".into();
    each.config.loop_cfg.target_node = "build".into();
    let mut build = step("build", NodeKind::Command, &["loop"]);
    build.config.command.program = "{{loop.item}}".into();
    build.config.command.args = vec![
        "{{loop.index}}".into(),
        "{{plan.json}}".into(),
        "{{outside.json}}".into(),
        "{{loop.output}}".into(),
    ];
    let mut check = step("check", NodeKind::Condition, &["build"]);
    let branch = |target: &str| ConditionBranch {
        label: target.into(),
        when: target.into(),
        target: target.into(),
        max_loops: Some(2),
    };
    check.config.condition.expression = "build.exit == 0".into();
    check.config.condition.branches = vec![branch("plan"), branch("outside")];
    FlowInput {
        name: "Copy".into(),
        description: String::new(),
        nodes: vec![
            step("outside", NodeKind::Join, &[]),
            step("plan", NodeKind::Join, &["outside"]),
            each,
            build,
            check,
        ],
        rework_edges: vec![
            ReworkEdge {
                from: "build".into(),
                to: "plan".into(),
                max_loops: 1,
            },
            ReworkEdge {
                from: "build".into(),
                to: "outside".into(),
                max_loops: 1,
            },
        ],
        settings: FlowSettings::default(),
    }
}

fn editing() -> Editing {
    let mut ed = Editing::new(FlowForm::from_input(&input()), None, None);
    ed.record();
    ed
}

fn node<'a>(form: &'a FlowForm, id: &str) -> &'a FlowNode {
    &form.nodes.iter().find(|n| n.node.id == id).unwrap().node
}

#[test]
fn a_paste_keeps_what_the_copies_share_and_drops_the_rest() {
    let mut form = FlowForm::from_input(&input());
    for (i, n) in form.nodes.clone().iter().enumerate() {
        form.layout
            .insert(n.node.id.clone(), [i as f32 * 100.0, 0.0]);
    }
    let original = form.clone();
    let mut copied = Clipboard::copy(&form, &ids(&["plan", "loop", "build", "check"])).unwrap();
    let new = copied.paste(&mut form, None, None);
    assert_eq!(new, ["plan-2", "loop-2", "build-2", "check-2"]);
    assert_eq!(
        form.nodes[..5],
        original.nodes,
        "the originals are left alone"
    );

    assert!(node(&form, "plan-2").depends_on.is_empty());
    let each = node(&form, "loop-2");
    assert_eq!(each.depends_on, ["plan-2"]);
    assert_eq!(each.config.loop_cfg.target_node, "build-2");
    assert_eq!(each.config.loop_cfg.items_expr, "{{plan-2.items}}");
    let build = node(&form, "build-2");
    assert_eq!(build.depends_on, ["loop-2"]);
    assert_eq!(build.config.command.program, "{{loop.item}}");
    assert_eq!(
        build.config.command.args,
        [
            "{{loop.index}}",
            "{{plan-2.json}}",
            "{{outside.json}}",
            "{{loop-2.output}}"
        ]
    );
    let check = &node(&form, "check-2").config.condition;
    assert_eq!(check.expression, "build-2.exit == 0");
    let targets: Vec<_> = check
        .branches
        .iter()
        .map(|b| (b.target.as_str(), b.max_loops))
        .collect();
    assert_eq!(targets, [("plan-2", Some(2)), ("", None)]);
    assert_eq!(form.edges.len(), 3);
    assert_eq!(
        (&*form.edges[2].from, &*form.edges[2].to),
        ("build-2", "plan-2")
    );
    assert_eq!(form.layout["plan-2"], [132.0, 32.0]);

    assert_eq!(copied.paste(&mut form, None, None)[0], "plan-3");
    assert_eq!(form.layout["plan-3"], [164.0, 64.0]);
    copied.paste(&mut form, Some(canvas::geometry::Pt::new(-50.0, 7.0)), None);
    assert_eq!(form.layout["plan-4"], [-50.0, 7.0]);
    assert_eq!(form.layout["loop-4"], [50.0, 7.0]);
}

#[test]
fn a_copy_is_a_snapshot_and_pastes_into_another_workflow() {
    let mut form = FlowForm::from_input(&input());
    let mut copied = Clipboard::copy(&form, &ids(&["plan", "build"])).unwrap();
    form.nodes[3].node.config.command.program = "edited".into();
    form.remove_node(1);

    let mut other = FlowForm::from_input(&FlowInput {
        nodes: vec![],
        rework_edges: vec![],
        ..input()
    });
    // No copy takes the name of a step of the source, which the copied text may mention.
    assert_eq!(copied.paste(&mut other, None, None), ["plan-2", "build-2"]);
    assert_eq!(
        node(&other, "build-2").config.command.program,
        "{{loop.item}}"
    );
    assert!(Clipboard::copy(&form, &ids(&["gone"])).is_none());
}

#[test]
fn a_copy_never_takes_a_name_its_text_reads() {
    let mut reader = step("a-2", NodeKind::Command, &[]);
    reader.config.command.program = "{{a.json}}".into();
    let mut source = FlowForm::from_input(&FlowInput {
        nodes: vec![reader],
        rework_edges: vec![],
        ..input()
    });
    let mut copied = Clipboard::copy(&source, &ids(&["a-2"])).unwrap();
    assert_eq!(copied.paste(&mut source, None, None), ["a-3"]);
}

#[test]
fn a_group_moves_or_leaves_as_one_step_and_no_selection_goes_stale() {
    use canvas::geometry::Pt;
    let mut ed = editing();
    let before = ed.form.layout.clone();
    ed.selected.set_many(ids(&["build", "plan"]));
    let start = Pt::new(before["plan"][0], before["plan"][1]);
    ed.press_step("plan", start, false);
    assert_eq!(ed.selected.len(), 2, "a press keeps the group");
    assert!(ed.drag_to(start.add(Pt::new(2.0 * LAYOUT_LIMIT, 40.0))));
    ed.record();
    let drag = ed.canvas.drag.take();
    ed.release_drag(&drag);
    ed.record();
    let moved = ed.form.layout.clone();
    for axis in 0..2 {
        assert_eq!(
            moved["build"][axis] - moved["plan"][axis],
            before["build"][axis] - before["plan"][axis]
        );
    }
    assert_eq!(ed.selected.len(), 2, "a drag keeps the group");
    assert!(ed.time_travel(true));
    assert_eq!(ed.form.layout, before);

    let position = ed
        .form
        .nodes
        .iter()
        .position(|n| n.node.id == "plan")
        .unwrap();
    assert!(ed.form.rename_node(position, "first"));
    ed.renamed("plan", "first");
    assert_eq!(ed.selected.members(), &ids(&["build", "first"]));
    ed.record();

    assert!(ed.delete_selected());
    assert_eq!((ed.form.nodes.len(), ed.selected.len()), (3, 0));
    assert!(ed.time_travel(true));
    assert_eq!(ed.form.nodes.len(), 5);

    ed.selected.set_many(ids(&["build", "first"]));
    assert!(ed.time_travel(true), "the rename is undone");
    assert_eq!(ed.selected.members(), &ids(&["build"]));
    assert_eq!(ed.selected.as_deref(), Some("build"));
}

#[test]
fn a_press_without_a_drag_selects_one_card_and_a_modifier_toggles() {
    use canvas::geometry::Pt;
    let mut ed = editing();
    ed.press_step("plan", Pt::ZERO, false);
    ed.canvas.drag = None;
    ed.press_step("build", Pt::ZERO, true);
    assert_eq!(ed.selected.members(), &ids(&["build", "plan"]));
    assert!(ed.canvas.drag.is_none());
    ed.press_step("build", Pt::ZERO, false);
    let drag = ed.canvas.drag.take();
    ed.release_drag(&drag);
    assert_eq!(ed.selected.members(), &ids(&["build"]));
    ed.press_step("build", Pt::ZERO, true);
    assert_eq!((ed.selected.len(), ed.selected.as_deref()), (0, None));
}

#[test]
fn a_rename_during_a_box_leaves_no_old_name() {
    use canvas::geometry::Pt;
    let mut ed = editing();
    ed.selected.only(Some("plan".into()));
    ed.press_marquee(Pt::new(-9000.0, -9000.0));
    let position = ed.form.nodes.iter().position(|n| n.node.id == "plan");
    assert!(ed.form.rename_node(position.unwrap(), "first"));
    ed.renamed("plan", "first");
    assert!(ed.drag_to(Pt::new(-8000.0, -8000.0)));
    assert_eq!(ed.selected.members(), &ids(&["first"]));
}

#[test]
fn a_card_menu_acts_on_the_group_only_from_inside_it() {
    let mut state = State {
        editing: Some(editing()),
        ..State::default()
    };
    let group = |state: &mut State| {
        let ed = state.editing.as_mut().unwrap();
        ed.selected.set_many(ids(&["build", "plan"]));
    };
    let copies = |state: &mut State| {
        assert!(state.paste_steps(None));
        let ed = state.editing.as_mut().unwrap();
        let pasted = ed.selected.len();
        assert!(ed.time_travel(true));
        pasted
    };
    group(&mut state);
    state.copy_steps(Some("plan"));
    assert_eq!(copies(&mut state), 2);
    group(&mut state);
    state.copy_steps(Some("check"));
    assert_eq!(copies(&mut state), 1);

    group(&mut state);
    let ed = state.editing.as_mut().unwrap();
    ed.remove_from_menu("check");
    ed.record();
    assert_eq!((ed.form.nodes.len(), ed.selected.len()), (4, 2));
    ed.remove_from_menu("plan");
    assert_eq!((ed.form.nodes.len(), ed.selected.len()), (2, 0));
    assert!(ed.time_travel(true));
    assert_eq!(ed.form.nodes.len(), 4);
}

#[test]
fn pastes_are_each_one_step() {
    let dir_state = &mut State {
        editing: Some(editing()),
        ..State::default()
    };
    dir_state.copy_steps(Some("plan"));
    assert!(dir_state.paste_steps(None) && dir_state.paste_steps(None));
    let ed = dir_state.editing.as_mut().unwrap();
    assert_eq!(ed.form.nodes.len(), 7);
    assert_eq!(ed.selected.as_deref(), Some("plan-3"));
    assert!(ed.time_travel(true));
    assert_eq!((ed.form.nodes.len(), ed.selected.len()), (6, 0));
    assert!(ed.time_travel(true));
    assert_eq!(ed.form.nodes.len(), 5);
}

#[test]
fn a_group_is_held_at_the_edge_of_the_canvas() {
    let at = [[LAYOUT_LIMIT - 10.0, 0.0], [0.0, -LAYOUT_LIMIT + 5.0]];
    assert_eq!(clamp_delta(at.into_iter(), [50.0, -50.0]), [10.0, -5.0]);
    assert_eq!(clamp_delta(at.into_iter(), [f32::NAN, 1.0]), [0.0, 1.0]);
}

#[gpui_kit::test]
fn the_canvas_selects_drags_copies_and_pastes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::app::bind_keys(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-selection");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let fake = crate::run::fake::Scripted::shared();
    let f: crate::app::BackendFactory = std::sync::Arc::new(move |_| fake.clone());
    let root = dir.0.clone();
    let (window, cx) = cx.add_window_view(|window, cx| {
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
    let app = window.read_with(cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(1000.0)));
    let join = |id: &str| step(id, NodeKind::Join, &[]);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Workflows;
            app.workflows_ui.open_template(FlowInput {
                nodes: vec![join("a"), join("b"), join("c")],
                rework_edges: vec![],
                ..input()
            });
            let ed = app.workflows_ui.editing.as_mut().unwrap();
            for (i, id) in ["a", "b", "c"].into_iter().enumerate() {
                let at = [100.0 + 300.0 * i as f32, 200.0];
                ed.form.layout.insert(id.into(), at);
            }
            cx.notify();
        });
    });
    let draw = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    draw(cx);
    // A camera that is neither at the origin nor at 100%.
    app.update(cx, |app, cx| {
        let ed = app.workflows_ui.editing.as_mut().unwrap();
        ed.canvas.fit_pending = false;
        ed.canvas.zoom = 0.8;
        ed.canvas.pan = canvas::geometry::Pt::new(20.0, 60.0);
        cx.notify();
    });
    draw(cx);
    let center = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        cx.debug_bounds(id).unwrap().center()
    };
    let selected = |cx: &mut gpui_kit::VisualTestContext| {
        app.read_with(cx, |app, _| {
            let ed = app.workflows_ui.editing.as_ref().unwrap();
            ed.selected.members().clone()
        })
    };
    let layout = |cx: &mut gpui_kit::VisualTestContext| {
        app.read_with(cx, |app, _| {
            app.workflows_ui
                .editing
                .as_ref()
                .unwrap()
                .form
                .layout
                .clone()
        })
    };
    let count = |cx: &mut gpui_kit::VisualTestContext| layout(cx).len();
    let none = Modifiers::none();
    let shift = Modifiers::shift();

    let a = center(cx, "wf-node-a");
    let b = center(cx, "wf-node-b");
    cx.simulate_click(a, none);
    draw(cx);
    cx.simulate_click(b, shift);
    draw(cx);
    assert_eq!(selected(cx), ids(&["a", "b"]));
    assert!(cx.debug_bounds("wf-selection").is_some());

    let before = layout(cx);
    let to = a + point(gpui_kit::px(40.0), gpui_kit::px(80.0));
    cx.simulate_mouse_down(a, MouseButton::Left, none);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    draw(cx);
    let after = layout(cx);
    assert_eq!(selected(cx), ids(&["a", "b"]));
    assert!(after["a"] != before["a"]);
    assert_eq!(
        after["b"][0] - after["a"][0],
        before["b"][0] - before["a"][0]
    );
    assert_eq!(after["c"], before["c"]);

    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(selected(cx).is_empty(), "Escape clears");

    // A box from the bottom right to the top left, over `b` and `c`.
    let (b, c) = (center(cx, "wf-node-b"), center(cx, "wf-node-c"));
    let from = c + point(gpui_kit::px(20.0), gpui_kit::px(120.0));
    let to = b - point(gpui_kit::px(5.0), gpui_kit::px(60.0));
    cx.simulate_mouse_down(from, MouseButton::Left, shift);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), shift);
    draw(cx);
    assert!(cx.debug_bounds("wf-marquee").is_some());
    cx.simulate_mouse_up(to, MouseButton::Left, shift);
    draw(cx);
    assert!(cx.debug_bounds("wf-marquee").is_none());
    assert_eq!(selected(cx), ids(&["b", "c"]));

    #[cfg(not(target_os = "macos"))]
    let (copy, paste) = ("ctrl-c", "ctrl-v");
    #[cfg(target_os = "macos")]
    let (copy, paste) = ("cmd-c", "cmd-v");
    cx.simulate_keystrokes(copy);
    cx.simulate_keystrokes(paste);
    draw(cx);
    assert_eq!(count(cx), 5);
    assert_eq!(selected(cx), ids(&["b-2", "c-2"]));

    // A text field pastes its own text, not steps.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let ed = app.workflows_ui.editing.as_mut().unwrap();
            ed.selected.only(None);
            let name = ed.flow_inputs.as_ref().unwrap().name.clone();
            name.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        });
    });
    draw(cx);
    cx.simulate_keystrokes(paste);
    draw(cx);
    assert_eq!(count(cx), 5);
    app.update(cx, |app, cx| {
        cx.notify();
        assert!(app.workflows_ui.editing.is_some());
    });
    cx.update(|window, cx| app.update(cx, |app, cx| app.workflows_ui.focus_canvas(window, cx)));
    cx.simulate_keystrokes(paste);
    draw(cx);
    assert_eq!(count(cx), 7);

    // The panel copies and deletes the group, and leaves the keyboard on the canvas.
    let delete = center(cx, "wf-selection-delete");
    cx.simulate_click(delete, none);
    draw(cx);
    assert_eq!(count(cx), 5);
    cx.simulate_keystrokes(paste);
    draw(cx);
    assert_eq!(count(cx), 7);
}

#[test]
fn a_paste_out_of_sight_lands_in_the_middle_of_the_view() {
    use canvas::geometry::{Pt, Rect2};
    let mut source = FlowForm::from_input(&FlowInput {
        nodes: vec![step("a", NodeKind::Join, &[])],
        rework_edges: vec![],
        ..input()
    });
    source.layout.insert("a".into(), [3000.0, 2000.0]);
    let mut copied = Clipboard::copy(&source, &ids(&["a"])).unwrap();

    let mut camera = canvas::State::default();
    camera.viewport_bounds.size = gpui_kit::size(gpui_kit::px(1360.0), gpui_kit::px(680.0));
    (camera.zoom, camera.ui, camera.pan) = (1.36, 1.25, Pt::new(-100.0, 50.0));
    let view = camera.visible_scene().unwrap();
    assert_eq!(view.min, camera.pan);
    assert!(view.max.distance(Pt::new(700.0, 450.0)) < 0.01, "{view:?}");

    let mut other = source.clone();
    other.remove_node(0);
    let first = copied.paste(&mut other, None, Some(view));
    let second = copied.paste(&mut other, None, Some(view));
    let card = |id: &str| {
        canvas::geometry_cards(&other)
            .into_iter()
            .find(|(of, _)| of == id)
            .unwrap()
            .1
    };
    let middle = card(&first[0]).center();
    assert!(middle.distance(view.center()) < 1.0, "{middle:?}");
    assert_eq!(
        card(&second[0]).center().distance(middle),
        Pt::new(32.0, 32.0).distance(Pt::ZERO),
        "pastes cascade"
    );

    // A card whose middle is in view but that sticks far out of it is centred too.
    let width = canvas::geometry_cards(&source)[0].1.width();
    let right = 3032.0 + width * 0.6;
    assert!(width * 0.4 > 32.0, "more than the margin is cut off");
    let edge = Rect2::from_min_size(Pt::new(right - 800.0, 1900.0), Pt::new(800.0, 400.0));
    let mut alone = source.clone();
    let moved = copied.paste(&mut alone, None, Some(edge));
    assert_ne!(alone.layout[&moved[0]], [3032.0, 2032.0]);
    let mut copied = Clipboard::copy(&source, &ids(&["a"])).unwrap();

    // With the originals in sight the paste stays beside them.
    let near = Rect2::from_min_size(Pt::new(2900.0, 1900.0), Pt::new(800.0, 400.0));
    let beside = copied.paste(&mut source, None, Some(near));
    assert_eq!(source.layout[&beside[0]], [3032.0, 2032.0]);
}
