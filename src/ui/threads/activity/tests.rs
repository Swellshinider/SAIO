use super::*;
use core::prelude::v1::test;
use gpui_kit::px;

fn item(seq: u64, turn: u32, kind: ThreadItemKind) -> ThreadItem {
    ThreadItem {
        id: format!("activity-{seq}"),
        thread_id: "thread".into(),
        turn,
        seq,
        created_at: "2026-12-10T12:00:00Z".into(),
        kind,
    }
}

fn tool(state: ToolItemState) -> ThreadItemKind {
    ThreadItemKind::ToolCall {
        call_id: "call".into(),
        name: "Read".into(),
        summary: "src/main.rs".into(),
        input: "src/main.rs".into(),
        output: Some("needle in output".into()),
        state,
    }
}

#[test]
fn grouping_preserves_message_notice_diff_and_turn_boundaries() {
    let items = vec![
        item(
            0,
            1,
            ThreadItemKind::Reasoning {
                summary: "plan".into(),
                streaming: false,
            },
        ),
        item(1, 1, tool(ToolItemState::Done)),
        item(
            2,
            1,
            ThreadItemKind::AgentMessage {
                text: "progress".into(),
                streaming: false,
            },
        ),
        item(3, 1, tool(ToolItemState::Done)),
        item(
            4,
            1,
            ThreadItemKind::FileChange {
                path: "a".into(),
                kind: FileChangeKind::Modified,
                diff: None,
            },
        ),
        item(5, 1, tool(ToolItemState::Done)),
        item(
            6,
            1,
            ThreadItemKind::Error {
                code: "interrupted".into(),
                detail: None,
            },
        ),
        item(7, 1, tool(ToolItemState::Done)),
        item(8, 2, tool(ToolItemState::Done)),
    ];
    assert_eq!(
        rows(&items),
        [0..2, 2..3, 3..4, 4..5, 5..6, 6..7, 7..8, 8..9]
    );
    assert!(rows(&[]).is_empty());
}

#[test]
fn tool_updates_change_status_without_adding_to_the_count() {
    let mut items = vec![
        item(0, 1, tool(ToolItemState::Running)),
        item(1, 1, tool(ToolItemState::Done)),
    ];
    let summary = summarize(&items);
    assert!(summary.live(true, false));
    assert_eq!(summary.label(Locale::English, false), "2 reads");
    items[0].kind = tool(ToolItemState::Failed);
    let summary = summarize(&items);
    assert!(!summary.live(true, false));
    assert_eq!(summary.label(Locale::English, false), "2 reads · 1 failure");
}

#[gpui_kit::test]
fn groups_reveal_search_results_and_preserve_folds_in_all_languages_and_themes(
    cx: &mut TestAppContext,
) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};
    use std::sync::Arc;

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let seed = seeded("thread-activity", one_agent);
    let thread = seed
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Activity".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let mut items = vec![
        item(0, 1, tool(ToolItemState::Done)),
        item(1, 1, tool(ToolItemState::Done)),
    ];
    for item in &mut items {
        item.thread_id = thread.id.clone();
    }
    let fold_key = format!("thread:{}:activity:activity-0", thread.id);
    let root = seed.dir.0.clone();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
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
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        let at = vcx.debug_bounds(selector).unwrap().center();
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            for (open, search, failed) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (true, false, true),
            ] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.locale = locale;
                        theme::apply(pref, Some(window), cx);
                        let state = &mut app.projects[0].screens.threads;
                        state.set_thread_for_test(thread.clone(), items.clone());
                        state.folds.clear();
                        if !failed {
                            state.folds.insert(fold_key.clone(), open);
                        }
                        if failed {
                            state.cached_thread.as_mut().unwrap().1[1].kind =
                                tool(ToolItemState::Failed);
                        }
                        state.search_open = search;
                        state.search_query = if search {
                            "needle".into()
                        } else {
                            String::new()
                        };
                        state.search_active_match = 1;
                        state.search_scroll_pending = search;
                        cx.notify();
                    })
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                assert!(
                    visual_cx
                        .debug_bounds("thread-activity-activity-0")
                        .is_some()
                );
                assert_eq!(
                    visual_cx.debug_bounds("thread-tool-activity-1").is_some(),
                    open || search
                );
                assert_eq!(
                    visual_cx
                        .debug_bounds("thread-tool-details-activity-1")
                        .is_some(),
                    search || failed
                );
                if !open && !search && !failed {
                    click(visual_cx, "thread-activity-activity-0");
                    assert!(visual_cx.debug_bounds("thread-tool-activity-1").is_some());
                    click(visual_cx, "thread-tool-activity-1");
                    assert!(
                        visual_cx
                            .debug_bounds("thread-tool-details-activity-1")
                            .is_some()
                    );
                    click(visual_cx, "thread-activity-activity-0");
                    assert!(visual_cx.debug_bounds("thread-tool-activity-1").is_none());
                    click(visual_cx, "thread-activity-activity-0");
                    assert!(
                        visual_cx
                            .debug_bounds("thread-tool-details-activity-1")
                            .is_some()
                    );
                }
                if search {
                    click(visual_cx, "thread-activity-activity-0");
                    click(visual_cx, "thread-tool-activity-1");
                    app.read_with(visual_cx, |app, _| {
                        let state = &app.projects[0].screens.threads;
                        assert_eq!(state.folds.get(&fold_key), Some(&false));
                        assert!(!state.folds.contains_key("activity-1"));
                    });
                }
            }
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let state = &mut app.projects[0].screens.threads;
                    state.search_open = false;
                    state.search_query.clear();
                    state.folds.insert(fold_key.clone(), true);
                    state.folds.insert("activity-1".into(), true);
                    let messages = (2..40).map(|seq| {
                        item(
                            seq,
                            1,
                            ThreadItemKind::AgentMessage {
                                text: "filler".into(),
                                streaming: false,
                            },
                        )
                    });
                    state.cached_thread.as_mut().unwrap().1.extend(messages);
                    if let ThreadItemKind::ToolCall { output, .. } =
                        &mut state.cached_thread.as_mut().unwrap().1[1].kind
                    {
                        *output = Some(
                            (0..120)
                                .map(|line| format!("output row {line:03}\n"))
                                .collect(),
                        );
                    }
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let viewport = visual_cx
                .debug_bounds("thread-tool-output-activity-1")
                .unwrap();
            let content = visual_cx
                .debug_bounds("thread-tool-output-line-activity-1-0")
                .unwrap();
            assert!(viewport.size.height <= px(crate::ui::activity::OUTPUT_MAX_HEIGHT));
            let last = visual_cx
                .debug_bounds("thread-tool-output-line-activity-1-119")
                .unwrap();
            assert!(last.bottom() > viewport.bottom());
            let header_before = visual_cx
                .debug_bounds("thread-activity-activity-0")
                .unwrap();
            visual_cx.simulate_event(ScrollEvent {
                position: viewport.center(),
                delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let scrolled = visual_cx
                .debug_bounds("thread-tool-output-line-activity-1-0")
                .unwrap();
            assert!(
                scrolled.origin.y < content.origin.y,
                "long output scrolls within its container"
            );
            assert_eq!(
                visual_cx.debug_bounds("thread-activity-activity-0"),
                Some(header_before),
                "the wheel over the output leaves the conversation in place"
            );
            // The scrollbar stays over the output after scrolling: its track still takes a click.
            let track = point(viewport.right() - px(6.0), viewport.bottom() - px(12.0));
            visual_cx.simulate_mouse_down(track, MouseButton::Left, Modifiers::default());
            visual_cx.simulate_mouse_up(track, MouseButton::Left, Modifiers::default());
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let jumped = visual_cx
                .debug_bounds("thread-tool-output-line-activity-1-0")
                .unwrap();
            assert!(
                jumped.origin.y < scrolled.origin.y,
                "a click low on the scrollbar track moves the output further down"
            );
            visual_cx.simulate_event(ScrollEvent {
                position: header_before.center(),
                delta: ScrollDelta::Pixels(point(px(0.0), px(-10.0))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(
                visual_cx
                    .debug_bounds("thread-activity-activity-0")
                    .unwrap()
                    .origin
                    .y
                    < header_before.origin.y,
                "the conversation itself scrolls"
            );
            visual_cx.simulate_event(ScrollEvent {
                position: header_before.center() - point(px(0.0), px(10.0)),
                delta: ScrollDelta::Pixels(point(px(0.0), px(10.0))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let state = &mut app.projects[0].screens.threads;
                    state.search_open = true;
                    state.search_query = "output 100".into();
                    state.search_active_match = 0;
                    state.search_scroll_pending = true;
                    cx.notify();
                })
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            let viewport = visual_cx
                .debug_bounds("thread-tool-output-activity-1")
                .unwrap();
            let found = visual_cx
                .debug_bounds("thread-tool-output-line-activity-1-100")
                .unwrap();
            assert!(
                found.origin.y >= viewport.origin.y && found.bottom() <= viewport.bottom(),
                "search reveals a match deep in the output: found {found:?}, viewport {viewport:?}"
            );
        }
    }
}
