//! The conversation stream's own scrolling: search reveals, following the end and the scrollbar.

use std::sync::Arc;

use super::*;
use core::prelude::v1::test;

fn visible(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    let viewport = vcx.debug_bounds("thread-stream").unwrap();
    vcx.debug_bounds(selector)
        .is_some_and(|b| b.top() >= viewport.top() && b.bottom() <= viewport.bottom())
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn wheel(vcx: &mut VisualTestContext, y: f32) {
    let position = vcx.debug_bounds("thread-stream").unwrap().center();
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(y))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    draw(vcx);
}

#[gpui_kit::test]
fn the_stream_reveals_matches_and_follows_the_end_only_from_the_end(cx: &mut TestAppContext) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let seed = seeded("thread-scroll", one_agent);
    let mut thread = seed
        .ws
        .store
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Scroll".into()),
            model_override: None,
            permission_mode: Some(PermissionMode::Ask),
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    // One turn each, so every call is a row of its own.
    let call = |thread_id: &str, seq: u64| ThreadItem {
        id: format!("s{seq}"),
        thread_id: thread_id.into(),
        turn: seq as u32 + 1,
        seq,
        created_at: "2026-12-10T12:00:00Z".into(),
        kind: ThreadItemKind::ToolCall {
            call_id: format!("c{seq}"),
            name: "Read".into(),
            summary: "src/main.rs".into(),
            input: "src/main.rs".into(),
            output: Some(format!("needle{seq:02}")),
            state: ToolItemState::Done,
        },
    };
    for seq in 0..80 {
        seed.ws
            .store
            .save_thread_item(&call(&thread.id, seq))
            .unwrap();
    }
    let root = seed.dir.0.clone();
    let fake = Scripted::shared();
    let (window, vcx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(vcx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let update = |vcx: &mut VisualTestContext, change: &dyn Fn(&mut State)| {
        vcx.update(|_, cx| {
            app.update(cx, |app, cx| {
                change(&mut app.projects[0].screens.threads);
                cx.notify();
            })
        });
        draw(vcx);
    };

    let id = thread.id.clone();
    update(vcx, &|state| state.select_thread(id.clone()));
    assert!(
        visible(vcx, "thread-activity-s0"),
        "an idle thread opens at the top"
    );

    update(vcx, &|state| {
        state.search_open = true;
        state.search_query = "needle60".into();
        state.search_scroll_pending = true;
    });
    assert!(
        visible(vcx, "thread-tool-s60"),
        "search reveals a distant match"
    );
    update(vcx, &|state| {
        state.search_open = false;
        state.search_query.clear();
    });

    // The scrollbar covers the stream and its track takes a click.
    let viewport = vcx.debug_bounds("thread-stream").unwrap();
    let before = vcx.debug_bounds("thread-activity-s60").unwrap();
    let track = point(viewport.right() - px(6.0), viewport.top() + px(12.0));
    vcx.simulate_mouse_down(track, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(track, MouseButton::Left, Modifiers::default());
    draw(vcx);
    assert!(vcx.debug_bounds("thread-activity-s60").unwrap().top() > before.top());

    let app_store = |vcx: &mut VisualTestContext, thread: &Thread, items: &[ThreadItem]| {
        app.read_with(vcx, |app, _| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!("a project is open");
            };
            ws.store.save_thread(thread).unwrap();
            for item in items {
                ws.store.save_thread_item(item).unwrap();
            }
        });
    };

    // Reading above the end: new output leaves the position alone.
    wheel(vcx, 100_000.0);
    thread.status = ThreadStatus::Running;
    thread.active_turn = 81;
    app_store(vcx, &thread, &[call(&thread.id, 80)]);
    let first = vcx.debug_bounds("thread-activity-s0").unwrap();
    update(vcx, &|state| state.stale = true);
    assert_eq!(vcx.debug_bounds("thread-activity-s0"), Some(first));

    // At the end: new output is followed.
    wheel(vcx, -100_000.0);
    assert!(visible(vcx, "thread-activity-s80"));
    let more: Vec<_> = (81..86).map(|seq| call(&thread.id, seq)).collect();
    app_store(vcx, &thread, &more);
    update(vcx, &|state| state.stale = true);
    assert!(visible(vcx, "thread-activity-s85"), "the end is followed");
}
