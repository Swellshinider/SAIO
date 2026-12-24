//! The controls that explain a step: drawn in every language inside the inspector, and the
//! changes they make.

use super::inspector_tabs::StepTab;
use super::*;
use crate::project::{
    self,
    tests::{Scratch, plain},
};
use crate::store::Store;
use core::prelude::v1::test;
use gpui_kit::{Modifiers, TestAppContext};

fn step(id: &str, kind: NodeKind, agent: Option<&str>, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, kind);
    node.profile_id = agent.map(str::to_owned);
    node.depends_on = deps.iter().map(|d| (*d).to_owned()).collect();
    node
}

fn flow(agent: &str) -> FlowInput {
    let mut merge = step("merge", NodeKind::Integration, None, &["one", "two"]);
    merge.config.on_conflict = ConflictPolicy::AgentReview;
    merge.start_when = StartWhen::First;
    let mut publish = step("publish", NodeKind::SourceControl, Some(agent), &["merge"]);
    publish.config.merge_pr = true;
    publish.config.prompt_template = "Commit what changed.".into();
    publish.config.on_conflict = ConflictPolicy::AgentAuto;
    FlowInput {
        name: "Clear".into(),
        description: String::new(),
        nodes: vec![
            step("one", NodeKind::Agent, Some(agent), &[]),
            step("two", NodeKind::Agent, Some(agent), &[]),
            merge,
            publish,
            step("split", NodeKind::DynamicFanout, None, &["one"]),
            step("worker", NodeKind::Agent, Some(agent), &[]),
        ],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    }
}

#[gpui_kit::test]
fn each_new_control_draws_in_every_language_and_its_change_can_be_undone(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::app::bind_keys(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-clarity");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let agents = {
        let store = Store::open_app(&app_db).unwrap();
        crate::defaults::seed(&store).unwrap();
        store.agents().unwrap()
    };
    let agent = agents[0].id.clone();
    let fake = crate::run::fake::Scripted::shared();
    let factory: crate::app::BackendFactory = std::sync::Arc::new(move |_| fake.clone());
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                crate::project::Registry::default(),
                factory,
                app_db,
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let input = flow(&agent);
    let saved = FlowForm::from_input(&input).to_input();
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Workflows;
            app.workflows_ui.open_template(saved.clone());
            cx.notify();
        });
    });

    use StepTab::{Configure, Data, Execution};
    let shown: [(&str, StepTab, &[&'static str]); 5] = [
        (
            "merge",
            Execution,
            &[
                "wf-start-all",
                "wf-start-first",
                "wf-conflict-ask",
                "wf-conflict-agent_review",
                "wf-conflict-agent_auto",
                "wf-conflict-agent",
            ],
        ),
        ("merge", Data, &["wf-step-handoff"]),
        (
            "publish",
            Configure,
            &[
                "wf-sc-commit-note",
                "wf-sc-push",
                "wf-sc-pr",
                "wf-sc-ci",
                "wf-sc-merge",
                "wf-sc-update_base",
                "wf-step-merge-method",
                "wf-sc-instructions",
                "wf-sc-example-commit",
                "wf-sc-example-pr",
                "wf-sc-writer",
            ],
        ),
        ("publish", Execution, &["wf-conflict-ask"]),
        ("publish", Data, &["wf-step-handoff"]),
    ];
    for locale in Locale::ALL {
        for (id, tab, controls) in shown {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.locale = locale;
                    let ed = app.workflows_ui.editing.as_mut().unwrap();
                    ed.selected.only(Some(id.into()));
                    ed.step_tab = tab;
                    ed.step_inputs = None;
                    cx.notify();
                });
                window.refresh();
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let panel = visual_cx.debug_bounds("wf-tab-body").unwrap();
            for control in controls {
                let at = visual_cx
                    .debug_bounds(control)
                    .unwrap_or_else(|| panic!("{control} {locale:?}"));
                assert!(
                    at.right() <= panel.right() + gpui_kit::px(1.0),
                    "{control} is wider than the inspector in {locale:?}"
                );
            }
        }
    }

    assert!(visual_cx.debug_bounds("wf-node-first-merge").is_some());

    // Controls that depend on something appear only with it, all in the Execution tab.
    let select = |cx: &mut gpui_kit::VisualTestContext, id: &str, on_conflict: bool| {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let ed = app.workflows_ui.editing.as_mut().unwrap();
                ed.selected.only(Some(id.into()));
                ed.step_inputs = None;
                ed.step_tab = StepTab::Execution;
                if on_conflict {
                    let node = ed.form.nodes.iter_mut().find(|n| n.node.id == id);
                    node.unwrap().node.config.on_conflict = ConflictPolicy::Ask;
                }
                cx.notify();
            });
            window.refresh();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    select(visual_cx, "publish", false);
    assert!(visual_cx.debug_bounds("wf-step-force-push").is_some());
    // Nothing touched: the flow saves as it was.
    app.read_with(visual_cx, |app, _| {
        let ed = app.workflows_ui.editing.as_ref().unwrap();
        assert_eq!(ed.form.to_input().nodes, saved.nodes);
    });
    select(visual_cx, "one", false);
    assert!(visual_cx.debug_bounds("wf-step-execution").is_some());
    assert!(visual_cx.debug_bounds("wf-start-all").is_none());
    select(visual_cx, "merge", true);
    assert!(visual_cx.debug_bounds("wf-conflict-ask").is_some());
    assert!(visual_cx.debug_bounds("wf-conflict-agent").is_none());

    // Connecting a split to an agent gives it one copy per item, and undo takes both back.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let loc = app.locale;
            let ed = app.workflows_ui.editing.as_mut().unwrap();
            ed.selected.only(None);
            assert!(ed.form.connect("split", "worker"));
            ed.form.connected("split", "worker", &agents, loc);
            cx.notify();
        });
    });
    let policy = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let ed = app.read(cx).workflows_ui.editing.as_ref().unwrap();
            let node = &ed.form.nodes.iter().find(|n| n.node.id == "worker");
            node.unwrap().node.spawn.policy
        })
    };
    assert_eq!(policy(visual_cx), SpawnPolicy::PerPlanItem);
    #[cfg(not(target_os = "macos"))]
    let undo = "ctrl-z";
    #[cfg(target_os = "macos")]
    let undo = "cmd-z";
    visual_cx.update(|window, cx| {
        let ed = app.read(cx).workflows_ui.editing.as_ref().unwrap();
        ed.canvas.focus_handle().unwrap().focus(window, cx);
    });
    visual_cx.simulate_keystrokes(undo);
    assert_eq!(policy(visual_cx), SpawnPolicy::Fixed);

    // An example fills the instructions.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.locale = Locale::English;
            let ed = app.workflows_ui.editing.as_mut().unwrap();
            ed.selected.only(Some("publish".into()));
            ed.step_tab = StepTab::Configure;
            ed.step_inputs = None;
            cx.notify();
        });
        window.refresh();
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    // Tall enough for the whole inspector, so the click lands on the chip.
    visual_cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(3000.0)));
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let chip = visual_cx.debug_bounds("wf-sc-example-pr").unwrap();
    visual_cx.simulate_click(chip.center(), Modifiers::none());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        let ed = app.workflows_ui.editing.as_ref().unwrap();
        let node = ed.form.nodes.iter().find(|n| n.node.id == "publish");
        assert_eq!(
            node.unwrap().node.config.prompt_template,
            Locale::English.text("workflows.sc.example_pr")
        );
    });
}

#[test]
fn a_number_typed_against_untyped_data_stays_a_number() {
    let mut check = step("check", NodeKind::Condition, None, &[]);
    check.config.condition.rule = ConditionRule::Expression;
    let mut form = FlowForm::from_input(&FlowInput {
        nodes: vec![check],
        ..flow("none")
    });
    let typed = |form: &mut FlowForm, value: &str| {
        form.compare("check", &[], |c| c.value = value.into());
        form.nodes[0].node.config.condition.expression.clone()
    };
    for (saved, value, written) in [
        ("loop.item == \"\"", "5", "loop.item == 5"),
        ("loop.item == 5", "6", "loop.item == 6"),
        ("loop.item == \"5\"", "6", "loop.item == \"6\""),
        ("loop.item == \"\"", "007", "loop.item == \"007\""),
        ("loop.item == \"\"", "1.10", "loop.item == \"1.10\""),
        (
            "loop.item == \"\"",
            "9007199254740993",
            "loop.item == \"9007199254740993\"",
        ),
    ] {
        form.nodes[0].node.config.condition.expression = saved.into();
        assert_eq!(typed(&mut form, value), written, "{saved}");
    }
    // Typing goes through half-written numbers without sticking to text.
    for (value, written) in [("0", "0"), ("0.", "\"0.\""), ("0.5", "0.5")] {
        assert_eq!(typed(&mut form, value), format!("loop.item == {written}"));
    }
    let text = crate::run::expr::Comparison::parse("a.b == \"5\"").unwrap();
    assert_eq!(text.to_expr(crate::model::ValueType::Text), "a.b == \"5\"");
}

#[test]
fn a_step_never_asks_for_more_copies_than_its_agent_takes() {
    let store = crate::store::tests::memory();
    let agent = |name: &str, max: u32| {
        let mut input = crate::store::tests::agent_input(name, "worker");
        input.limits.max_instances = max;
        store.create_agent(input).unwrap()
    };
    let agents = [agent("Solo", 1), agent("Many", 4)];
    let mut form = FlowForm::from_input(&FlowInput {
        nodes: vec![
            step("split", NodeKind::DynamicFanout, None, &[]),
            step("worker", NodeKind::Agent, Some(&agents[0].id), &["split"]),
        ],
        ..flow("none")
    });
    form.connected("split", "worker", &agents, Locale::English);
    assert_eq!(form.nodes[1].node.spawn.max_instances, 1);

    form.set_profile("worker", &agents[1].id, &agents, Locale::English);
    form.nodes[1].node.spawn.max_instances = 4;
    form.nodes[1].node.spawn.concurrency_cap = 4;
    form.set_profile("worker", &agents[0].id, &agents, Locale::English);
    let spawn = &form.nodes[1].node.spawn;
    assert_eq!((spawn.max_instances, spawn.concurrency_cap), (1, 1));
}
