use super::*;
use crate::app::{GlobalView, Tab};
use crate::model::{ExecutionLocation, ThreadCreate};
use crate::project::{Registry, ThemePreference};
use crate::run::fake::{Scripted, one_agent, seeded};
use core::prelude::v1::test;
use gpui_kit::px;
use std::sync::Arc;

#[gpui_kit::test]
fn inbox_open_tasks_filter_and_open_a_linked_conversation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let seed = seeded("inbox-open-tasks", one_agent);
    seed.ws
        .store
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Existing conversation".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let root = seed.dir.0.clone();
    let task_id = seed.task.clone();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            );
            app.open_inbox(cx);
            app
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("inbox-open-task-0").is_some());

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inbox.filter = Filter::Recent;
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("inbox-open-task-0").is_none());

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inbox.filter = Filter::All;
            app.inbox.query = "no-task-matches-this-query".into();
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("inbox-open-task-0").is_none());

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inbox.query.clear();
            app.inbox.project_filter = Some(root.join("another-project"));
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("inbox-open-task-0").is_none());

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inbox.project_filter = Some(root.clone());
            cx.notify();
        });
    });
    draw(visual_cx);
    let task_row = visual_cx
        .debug_bounds("inbox-open-task-0")
        .expect("the selected project's open task is visible");
    visual_cx.simulate_mouse_down(task_row.center(), MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(task_row.center(), MouseButton::Left, Modifiers::default());
    draw(visual_cx);
    app.read_with(visual_cx, |app, _| {
        assert!(matches!(app.global_view, GlobalView::Project));
        assert_eq!(app.projects[0].tab, Tab::Threads);
        assert_eq!(
            app.projects[0].screens.threads.selected_task_for_test(),
            Some(task_id.as_str())
        );
        assert!(!app.projects[0].screens.threads.prompt_for_test().is_empty());
    });
    assert!(visual_cx.debug_bounds("inbox-open-task-0").is_none());
    let screen = visual_cx
        .debug_bounds("new-conversation-screen")
        .expect("the new conversation screen is rendered");
    let container = visual_cx
        .debug_bounds("new-conversation-container")
        .expect("the conversation container is rendered");
    assert!(container.size.width <= px(760.0));
    let horizontal_offset = container.center().x - screen.center().x;
    assert!(horizontal_offset >= -px(2.0) && horizontal_offset <= px(2.0));
    if container.size.height <= screen.size.height - px(88.0) {
        let vertical_offset = container.center().y - screen.center().y;
        assert!(vertical_offset >= -px(2.0) && vertical_offset <= px(2.0));
    }
    for removed in [
        "launcher-recent-thread",
        "launcher-recent-thread-0",
        "launcher-task",
        "launcher-task-0",
    ] {
        assert!(visual_cx.debug_bounds(removed).is_none());
    }
}
