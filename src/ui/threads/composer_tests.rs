use super::*;
use crate::project::{Registry, ThemePreference};
use crate::run::fake::{Scripted, one_agent, seeded};
use core::prelude::v1::test;
use std::sync::Arc;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn write_draft(app: &Entity<SaioApp>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let input = if app.projects[0].screens.threads.selected.is_some() {
                ensure_reply_input(app, 0, window, cx);
                app.projects[0]
                    .screens
                    .threads
                    .reply_input
                    .as_ref()
                    .unwrap()
                    .0
                    .clone()
            } else {
                ensure_prompt_input(app, 0, window, cx);
                app.projects[0]
                    .screens
                    .threads
                    .prompt_input
                    .as_ref()
                    .unwrap()
                    .0
                    .clone()
            };
            input.update(cx, |input, cx| {
                input.set_value(text.to_owned(), window, cx);
                input.focus(window, cx);
            });
            let state = &mut app.projects[0].screens.threads;
            if let Some(id) = state.selected.clone() {
                state.reply_drafts.insert(id, text.to_owned());
            } else {
                state.prompt = text.to_owned();
            }
            inputs::sync_inline_mention(app, 0, text, cx);
            cx.notify();
        });
    });
    draw(cx);
}

#[gpui_kit::test]
fn real_composer_keys_follow_both_presets_in_launcher_and_replies(cx: &mut TestAppContext) {
    init(cx);
    let seed = seeded("composer-shortcuts", one_agent);
    let root = seed.dir.0.clone();
    let thread = seed
        .ws
        .store
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Keyboard checks".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let modified = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };

    for reply in [false, true] {
        for send_with_enter in [true, false] {
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.registry.send_with_enter = send_with_enter;
                    let state = &mut app.projects[0].screens.threads;
                    state.open_new();
                    if reply {
                        state.set_thread_for_test(thread.clone(), vec![]);
                        state.reply_input = None;
                        state.reply_drafts.clear();
                    }
                    cx.notify();
                })
            });
            draw(visual_cx);

            write_draft(&app, visual_cx, "");
            visual_cx.simulate_keystrokes(if send_with_enter { "enter" } else { modified });
            draw(visual_cx);
            visual_cx.update(|_, cx| {
                let state = &app.read(cx).projects[0].screens.threads;
                assert!(
                    !state.pending_start,
                    "an empty composer must not start a conversation"
                );
                assert!(state.current_reply_draft().is_empty());
            });

            write_draft(&app, visual_cx, "First line");
            visual_cx.simulate_keystrokes(if send_with_enter { modified } else { "enter" });
            draw(visual_cx);
            visual_cx.simulate_keystrokes("shift-enter");
            draw(visual_cx);
            visual_cx.update(|_, cx| {
                let state = &app.read(cx).projects[0].screens.threads;
                let draft = if reply {
                    state.current_reply_draft()
                } else {
                    &state.prompt
                };
                assert_eq!(
                    draft.matches('\n').count(),
                    2,
                    "each newline key inserts exactly one line"
                );
                assert!(draft.contains("First line"));
                assert!(!state.pending_start);
            });

            if !reply && send_with_enter {
                visual_cx.update(|window, cx| window.focus_next(cx));
                visual_cx.update(|window, cx| {
                    let input = &app.read(cx).projects[0]
                        .screens
                        .threads
                        .prompt_input
                        .as_ref()
                        .unwrap()
                        .0;
                    assert!(!input.read(cx).focus_handle(cx).is_focused(window));
                });
                visual_cx.simulate_keystrokes("enter");
                draw(visual_cx);
                visual_cx.update(|_, cx| {
                    let state = &app.read(cx).projects[0].screens.threads;
                    assert!(
                        !state.pending_start,
                        "Enter on the toolbar must not send the draft"
                    );
                    assert!(state.prompt.contains("First line"));
                });
                visual_cx.simulate_keystrokes("escape");
                draw(visual_cx);
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| focus_active_composer(app, 0, window, cx));
                });
            }

            visual_cx.simulate_keystrokes(if send_with_enter { "enter" } else { modified });
            draw(visual_cx);
            visual_cx.update(|_, cx| {
                let state = &app.read(cx).projects[0].screens.threads;
                if reply {
                    assert!(
                        state.current_reply_draft().is_empty(),
                        "the reply is submitted"
                    );
                } else {
                    assert!(
                        state.pending_start,
                        "the launcher submits with its configured key"
                    );
                }
            });

            if reply {
                write_draft(&app, visual_cx, "/compact");
                visual_cx.simulate_keystrokes("escape");
                visual_cx.simulate_keystrokes(if send_with_enter { "enter" } else { modified });
                draw(visual_cx);
                visual_cx.update(|_, cx| {
                    let state = &app.read(cx).projects[0].screens.threads;
                    assert!(state.current_reply_draft().is_empty());
                });
                write_draft(&app, visual_cx, "/compact");
                assert!(
                    visual_cx.debug_bounds("composer-context-picker").is_some(),
                    "sending resets the slash menu for the next message"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn context_menu_supports_keyboard_mouse_additive_skills_and_instruction_toggles(
    cx: &mut TestAppContext,
) {
    init(cx);
    let seed = seeded("composer-context", one_agent);
    let root = seed.dir.0.clone();
    let store = crate::store::Store::open_app(&seed.app_db).unwrap();
    let names: Vec<String> = ["Alpha".to_owned(), "Beta".to_owned()]
        .into_iter()
        .chain((0..12).map(|index| format!("Extra {index:02}")))
        .collect();
    for name in names {
        store
            .create_skill(
                SkillInput {
                    name: name.clone(),
                    description: format!("{name} skill summary"),
                    category: String::new(),
                    tags: vec![],
                    content: format!("Follow {name} guidance."),
                    activation: SkillActivation::Assigned,
                    priority: 0,
                },
                SkillChange::Created,
            )
            .unwrap();
    }
    store
        .create_skill(
            SkillInput {
                name: "ZuluInherited".into(),
                description: "Inherited guidance".into(),
                category: String::new(),
                tags: vec![],
                content: "Follow project conventions.".into(),
                activation: SkillActivation::Global,
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    let instruction = store
        .create_instruction(AgentInstructionInput {
            name: "Instruction".into(),
            description: "Shared instruction summary".into(),
            content: "Keep explanations concise.".into(),
            activation: SkillActivation::Global,
            priority: 0,
        })
        .unwrap();
    let thread = seed
        .ws
        .store
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Context checks".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    draw(visual_cx);
    let second_skill = visual_cx.update(|_, cx| {
        app.read(cx).projects[0]
            .screens
            .threads
            .cached_skills
            .as_ref()
            .unwrap()[1]
            .id
            .clone()
    });

    draw(visual_cx);
    assert!(
        visual_cx.debug_bounds("composer-selected-skills").is_none(),
        "inherited skills and instructions stay out of the summary"
    );
    write_draft(&app, visual_cx, "Explain /");
    assert!(visual_cx.debug_bounds("composer-context-picker").is_some());
    visual_cx.simulate_keystrokes("down");
    draw(visual_cx);
    assert!(
        visual_cx
            .debug_bounds("context-description-tooltip")
            .is_some()
    );
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-context-picker").is_none());
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert_eq!(state.prompt, "Explain ");
        assert_eq!(
            state.draft_skill_overrides.include.as_slice(),
            std::slice::from_ref(&second_skill),
        );
        assert!(
            !state.pending_start,
            "menu confirmation never sends the conversation"
        );
    });

    assert!(
        visual_cx
            .debug_bounds("composer-context-item-Beta")
            .is_some()
    );
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-ZuluInherited")
            .is_none()
    );
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-Instruction")
            .is_none()
    );
    write_draft(&app, visual_cx, "/ZuluInherited");
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-ZuluInherited")
            .is_some(),
        "explicit selection also records an inherited skill"
    );

    write_draft(&app, visual_cx, "/");
    for _ in 0..12 {
        visual_cx.simulate_keystrokes("down");
        draw(visual_cx);
    }
    let viewport = visual_cx.debug_bounds("context-list").unwrap();
    let selected = visual_cx.debug_bounds("context-row-12").unwrap();
    assert!(
        selected.origin.y >= viewport.origin.y,
        "keyboard selection must remain below the top of the context list"
    );
    assert!(
        selected.bottom() <= viewport.bottom(),
        "keyboard selection must scroll into the visible context list"
    );
    assert!(
        visual_cx
            .debug_bounds("context-description-tooltip")
            .is_some()
    );

    write_draft(&app, visual_cx, "/Alpha");
    let row = visual_cx.debug_bounds("context-row-0").unwrap().center();
    visual_cx.simulate_mouse_move(row, None, Modifiers::default());
    draw(visual_cx);
    assert!(
        visual_cx
            .debug_bounds("context-description-tooltip")
            .is_some()
    );
    visual_cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(row, MouseButton::Left, Modifiers::default());
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-context-picker").is_none());
    let skill_count = visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert!(!state.pending_start);
        state.draft_skill_overrides.include.len()
    });
    write_draft(&app, visual_cx, "/Alpha");
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).projects[0]
                .screens
                .threads
                .draft_skill_overrides
                .include
                .len(),
            skill_count,
            "selecting an already-added skill never duplicates or disables it"
        );
    });

    for disabled in [true, false] {
        write_draft(&app, visual_cx, "/Instruction");
        visual_cx.simulate_keystrokes("enter");
        draw(visual_cx);
        visual_cx.update(|_, cx| {
            let state = &app.read(cx).projects[0].screens.threads;
            assert_eq!(
                state
                    .draft_instruction_overrides
                    .exclude
                    .contains(&instruction.id),
                disabled
            );
            assert!(state.draft_instruction_overrides.include.is_empty());
            assert!(!state.pending_start);
        });
    }

    write_draft(&app, visual_cx, "/missing");
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert_eq!(state.prompt, "/missing");
        assert!(
            !state.pending_start,
            "an empty menu must not send its query"
        );
    });
    let workflow = visual_cx
        .debug_bounds("threads-composer-mode-Workflow")
        .unwrap()
        .center();
    visual_cx.simulate_mouse_down(workflow, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(workflow, MouseButton::Left, Modifiers::default());
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert_eq!(state.composer_mode, ComposerMode::Workflow);
        assert!(
            state.context_picker.start.is_none(),
            "switching to Workflow must close the slash menu that is no longer rendered"
        );
    });
    let chat = visual_cx
        .debug_bounds("threads-composer-mode-Chat")
        .unwrap()
        .center();
    visual_cx.simulate_mouse_down(chat, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(chat, MouseButton::Left, Modifiers::default());
    draw(visual_cx);

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let mut active = thread.clone();
            active.status = ThreadStatus::Running;
            active.skill_overrides.include = vec![second_skill.clone()];
            app.projects[0]
                .screens
                .threads
                .select_thread(active.id.clone());
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(active, vec![]);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-Beta")
            .is_some()
    );
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-ZuluInherited")
            .is_none()
    );
    assert!(
        visual_cx
            .debug_bounds("composer-context-item-Instruction")
            .is_none()
    );
    assert!(
        visual_cx
            .debug_bounds("composer-context-remove-Beta")
            .is_none(),
        "an active conversation cannot change its skills"
    );
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let mut idle = thread.clone();
            idle.skill_overrides.include = vec![second_skill.clone()];
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(idle, vec![]);
            cx.notify();
        })
    });
    draw(visual_cx);
    let remove = visual_cx
        .debug_bounds("composer-context-remove-Beta")
        .unwrap()
        .center();
    visual_cx.simulate_mouse_down(remove, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(remove, MouseButton::Left, Modifiers::default());
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        let thread = &state.cached_thread.as_ref().unwrap().0;
        assert!(thread.skill_overrides.include.is_empty());
    });
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let mut active = thread.clone();
            active.status = ThreadStatus::Running;
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(active, vec![]);
            cx.notify();
        })
    });
    draw(visual_cx);

    write_draft(&app, visual_cx, "/Instruction");
    assert!(visual_cx.debug_bounds("composer-context-picker").is_some());
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert_eq!(state.current_reply_draft(), "/Instruction");
        assert!(
            state
                .cached_thread
                .as_ref()
                .unwrap()
                .0
                .instruction_overrides
                .is_empty(),
            "an active conversation cannot change its instruction context"
        );
    });

    write_draft(&app, visual_cx, "@missing");
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .on_files(Some(&thread.id), vec![], false);
            cx.notify();
        })
    });
    draw(visual_cx);
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).projects[0]
                .screens
                .threads
                .current_reply_draft(),
            "@missing",
            "a file menu without results must not queue or send a message"
        );
    });
}

#[gpui_kit::test]
fn clicking_the_title_edits_it_and_only_enter_saves(cx: &mut TestAppContext) {
    init(cx);
    let seed = seeded("title-edit", one_agent);
    let root = seed.dir.0.clone();
    let thread = seed
        .ws
        .store
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Old title".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(thread.clone(), vec![]);
            cx.notify();
        })
    });
    draw(visual_cx);

    let click = |vcx: &mut VisualTestContext, name: &'static str| {
        let at = vcx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is rendered"))
            .center();
        vcx.simulate_click(at, Default::default());
        draw(vcx);
    };
    let editing = |vcx: &mut VisualTestContext| {
        app.read_with(vcx, |app, _| app.projects[0].screens.threads.editing_title)
    };

    // Blur is only reported for an active window.
    visual_cx.update(|window, _| window.activate_window());
    draw(visual_cx);

    // Escape and clicking elsewhere both leave the field without saving.
    click(visual_cx, "thread-title");
    assert!(editing(visual_cx));
    visual_cx.simulate_keystrokes("escape");
    draw(visual_cx);
    assert!(!editing(visual_cx));

    click(visual_cx, "thread-title");
    visual_cx.update(|window, cx| {
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
    });
    draw(visual_cx);
    draw(visual_cx);
    assert!(!editing(visual_cx));

    // The field takes focus on its own, so typing and Enter rename the conversation.
    for (typed, save_with_button) in [("1", false), ("2", true)] {
        click(visual_cx, "thread-title");
        visual_cx.simulate_input(typed);
        draw(visual_cx);
        app.read_with(visual_cx, |app, _| {
            assert!(app.projects[0].screens.threads.title_draft.contains(typed));
        });
        if save_with_button {
            click(visual_cx, "thread-title-save");
        } else {
            visual_cx.simulate_keystrokes("enter");
            draw(visual_cx);
        }
        assert!(!editing(visual_cx), "saving closes the field");
        // The rename is applied on the supervisor's thread.
        let saved = (0..500).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            app.read_with(visual_cx, |app, _| {
                let crate::app::Mode::Project(ws) = &app.projects[0].mode else {
                    return false;
                };
                ws.store
                    .thread(&thread.id)
                    .is_ok_and(|saved| saved.title.contains(typed))
            })
        });
        assert!(saved, "the new title is stored");
    }
}
