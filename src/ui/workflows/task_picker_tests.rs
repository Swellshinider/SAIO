use super::*;
use crate::project::{
    self,
    tests::{Scratch, plain},
};
use crate::ui::runs::automation;
use core::prelude::v1::test;
use gpui_kit::{Modifiers, TestAppContext};

fn picker_flow(name: &str) -> FlowInput {
    let pick = FlowNode::new("pick", NodeKind::TaskPicker);
    let mut done = FlowNode::new("done", NodeKind::Join);
    done.depends_on = vec!["pick".into()];
    FlowInput {
        name: name.into(),
        description: String::new(),
        nodes: vec![pick, done],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    }
}

#[test]
fn nothing_leads_into_a_picker() {
    let mut form = FlowForm::from_input(&picker_flow("w"));
    assert!(!form.connect("done", "pick"));
    assert!(!form.targets().contains(&"pick".to_owned()));

    // A step turned into a picker loses the ways into it.
    let at = form.nodes.iter().position(|n| n.node.id == "done").unwrap();
    form.nodes[at].node.kind = NodeKind::TaskPicker;
    form.make_picker("done");
    assert!(form.nodes[at].node.depends_on.is_empty());
}

#[gpui_kit::test]
fn the_card_turns_the_project_picker_on_and_asks_before_replacing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::app::bind_keys(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("wf-task-picker");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let (first, second) = {
        let store = Store::open_app(&app_db).unwrap();
        (
            store.create_flow(picker_flow("First")).unwrap(),
            store.create_flow(picker_flow("Second")).unwrap(),
        )
    };
    let fake = crate::run::fake::Scripted::shared();
    let factory: crate::app::BackendFactory = std::sync::Arc::new(move |_| fake.clone());
    let root = dir.0.clone();
    let (window, cx) = cx.add_window_view(|window, cx| {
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
    let app = window.read_with(cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(1200.0)));
    let config = || {
        Store::open(&project::db_path(&dir.0))
            .unwrap()
            .automation_config()
            .unwrap()
    };
    let draw = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    };
    let open = |cx: &mut gpui_kit::VisualTestContext, def: &WorkflowDefinition| {
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.global_view = crate::app::GlobalView::Workflows;
                let mut ed = Editing::from_definition(def);
                ed.selected.only(Some("pick".into()));
                app.workflows_ui.editing = Some(ed);
                cx.notify();
            });
        });
        draw(cx);
        draw(cx);
    };
    let click = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        let at = cx.debug_bounds(id).expect(id).center();
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
    };
    let switch = |cx: &mut gpui_kit::VisualTestContext, on: bool| {
        let root = dir.0.clone();
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let root = app.current().map_or(root, |e| e.root.clone());
                task_picker_inspector::switch(app, &root, on, cx);
            });
        });
        draw(cx);
    };

    // The switch itself sits at the left of its row.
    let toggle = |cx: &mut gpui_kit::VisualTestContext| {
        let row = cx.debug_bounds("wf-picker-active").unwrap();
        let at = gpui_kit::point(row.origin.x + gpui_kit::px(10.0), row.center().y);
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
    };

    open(cx, &first);
    assert!(cx.debug_bounds("wf-picker-blocked").is_none());
    toggle(cx);
    assert!(config().enabled);
    assert_eq!(config().workflow_id, first.id);
    assert!(cx.debug_bounds("wf-picker-status").is_some());

    // Another workflow asks before taking the picker over.
    open(cx, &second);
    switch(cx, true);
    assert_eq!(config().workflow_id, first.id);
    click(cx, "wf-picker-replace-cancel");
    assert_eq!(config().workflow_id, first.id);
    switch(cx, true);
    click(cx, "wf-picker-replace-confirm");
    assert_eq!(config().workflow_id, second.id);

    switch(cx, false);
    assert!(!config().enabled);

    // Unsaved edits block turning it on.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let ed = app.workflows_ui.editing.as_mut().unwrap();
            ed.form.name.push('!');
            cx.notify();
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("wf-picker-blocked").is_some());
    toggle(cx);
    assert!(!config().enabled);
}

#[gpui_kit::test]
fn saving_one_setting_leaves_the_runs_drafts_edits_unsaved(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let dir = Scratch::new("wf-picker-draft");
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let fake = crate::run::fake::Scripted::shared();
    let factory: crate::app::BackendFactory = std::sync::Arc::new(move |_| fake.clone());
    let root = dir.0.clone();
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
    app.update(cx, |app, cx| {
        let root = app.projects[0].root.clone();
        let draft = |app: &SaioApp| app.projects[0].screens.runs.automation.draft.clone();
        let stored = |app: &SaioApp| match &app.projects[0].mode {
            Mode::Project(ws) => ws.store.automation_config().unwrap(),
            _ => unreachable!(),
        };
        // A clean draft takes what the store made of the text.
        automation::update_config(app, &root, |c| c.picker_prompt = "bugs ".into(), cx);
        assert_eq!(draft(app), stored(app));
        assert_eq!(draft(app).picker_prompt, "bugs");

        app.projects[0].screens.runs.automation.draft.workflow_id = "other".into();
        automation::update_config(app, &root, |c| c.pause_on_failure = false, cx);
        assert_eq!(stored(app).workflow_id, "");
        assert!(!stored(app).pause_on_failure);
        assert_eq!(draft(app).workflow_id, "other");
        assert!(!draft(app).pause_on_failure);
    });
}
