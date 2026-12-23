//! Rendering, selection, refresh and the start form.

use super::*;

#[gpui_kit::test]
fn every_status_renders_in_every_language_and_both_themes(cx: &mut TestAppContext) {
    init_gpui(cx);
    let s = seed("runs-render");
    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            for i in 0..RUN_STATUSES.len() {
                for tab in Tab::ALL {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.set_theme(pref, Some(window), cx);
                            app.locale = locale;
                            app.projects[0].tab = AppTab::Runs;
                            let r = &mut app.projects[0].screens.runs;
                            r.selected = Some(format!("run-seed{i}"));
                            r.stale = true;
                            r.node = None;
                            r.confirm_cancel = i % 2 == 0;
                            r.problem = Some("error.run_active".into());
                            r.start_open = i % 3 == 0;
                            r.tab = tab;
                            cx.notify();
                        });
                    });
                    visual_cx.run_until_parked();
                }
            }
        }
    }
    app.read_with(visual_cx, |app, _| {
        assert!(app.toasts.is_empty(), "nothing failed while drawing");
    });
}

#[gpui_kit::test]
fn an_empty_project_shows_the_empty_state(cx: &mut TestAppContext) {
    init_gpui(cx);
    let dir = crate::project::tests::Scratch::new("runs-empty");
    let ws = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let fake = Scripted::shared();
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    for locale in Locale::ALL {
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.locale = locale;
                app.projects[0].tab = AppTab::Runs;
                app.projects[0].screens.runs.stale = true;
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
    }
    app.read_with(visual_cx, |app, _| {
        let data = app.projects[0].screens.runs.data.as_ref().unwrap();
        assert!(data.runs.is_empty() && data.shown.is_none());
        assert!(app.toasts.is_empty());
    });
}

#[test]
fn the_newest_run_opens_first_and_a_pick_is_remembered() {
    let s = seed("runs-pick");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), RUN_STATUSES.len());
    assert_eq!(data.runs[0].id, "run-seed6");
    assert_eq!(data.shown_id(), Some("run-seed6"));
    assert_eq!(data.events.len(), EVENT_KINDS.len());

    apply(&mut state, &mut cx, Act::Select("run-seed2".into()));
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.shown_id(), Some("run-seed2"));
    assert_eq!(data.approvals.len(), APPROVAL_ACTIONS.len());
    apply(&mut state, &mut cx, Act::Select("run-gone".into()));
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed6"));
}

#[test]
fn a_change_is_read_at_once_and_the_run_it_started_opens() {
    let s = seed("runs-changed");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    for id in ["run-seed0", "run-seed1", "run-seed2"] {
        let mut run = cx.ws.store.run(id).unwrap();
        run.status = RunStatus::Succeeded;
        cx.ws.store.save_run(&run).unwrap();
    }
    step(&mut state, &mut cx);
    let before = state.data.as_ref().unwrap().runs.len();

    let mut run = cx.ws.store.run("run-seed0").unwrap();
    run.id = "run-new".into();
    cx.ws.store.save_run(&run).unwrap();
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().runs.len(), before);

    state.follow_next();
    state.changed("run-new");
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), before + 1);
    assert_eq!(data.shown_id(), Some("run-new"));
    state.changed("run-seed1");
    assert_eq!(state.selected.as_deref(), Some("run-new"));
}

#[test]
fn the_screen_without_a_runner_reports_instead_of_acting() {
    let s = seed("runs-no-runner");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    {
        let mut cx = ctx_of(&s, &mut toasts);
        step(&mut state, &mut cx);
        apply(
            &mut state,
            &mut cx,
            Act::Send(Command::Cancel("run-seed1".into())),
        );
        apply(&mut state, &mut cx, Act::Start);
        assert!(state.has_problem("invalid_state"));
        apply(&mut state, &mut cx, Act::Dismiss);
        assert_eq!(state.problem, None);
        apply(&mut state, &mut cx, Act::AskCancel);
        assert!(state.confirm_cancel);
        assert!(state.dismiss_overlay());
        assert!(!state.confirm_cancel);
    }
    assert!(!toasts.is_empty());
}

#[test]
fn the_log_of_a_step_is_read_from_the_run_folder() {
    let s = seed("runs-log");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a-0-0.jsonl"), "{\"n\":1}\n{\"n\":2}\n{\"n\":").unwrap();
    std::fs::write(dir.join("a-1-0.jsonl"), "second\n").unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        node: Some("a".into()),
        ..State::default()
    };
    let data = load(&s.ws.store, Some(&s.app_store), &s.dir.0, &state).unwrap();
    assert_eq!(data.node.as_deref(), Some("a"));
    assert_eq!(data.log.files.len(), 2);
    assert_eq!(data.log.tail.as_ref().unwrap().lines, ["second"]);
    state.log_file = Some(LogFile {
        round: 0,
        instance: 0,
    });
    let data = load(&s.ws.store, Some(&s.app_store), &s.dir.0, &state).unwrap();
    assert_eq!(data.log.tail.unwrap().lines, ["{\"n\":1}", "{\"n\":2}"]);

    state.node = Some("join".into());
    let data = load(&s.ws.store, Some(&s.app_store), &s.dir.0, &state).unwrap();
    assert!(data.log.files.is_empty() && data.log.tail.is_none());
    state.node = Some("elsewhere".into());
    let data = load(&s.ws.store, Some(&s.app_store), &s.dir.0, &state).unwrap();
    assert_ne!(data.node.as_deref(), Some("elsewhere"));
}

#[test]
fn the_start_form_picks_the_first_task_and_workflow() {
    let fake = Scripted::shared();
    let s = seeded("runs-form", one_agent);
    let runner =
        crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), &s.app_db, fake).unwrap();
    let mut toasts = Toasts::default();
    let mut state = State::default();
    let mut cx = Ctx {
        ws: &s.ws,
        app_store: Some(&s.app_store),
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);
    assert_eq!(state.task.as_deref(), Some(s.task.as_str()));
    assert_eq!(state.flow.as_deref(), Some(s.flow.as_str()));
    assert_eq!(pick(&Some("b".into()), &[("a".into(), "A".into())]), 0);
}

#[gpui_kit::test]
fn runs_automation_panel_renders_collapsed_expanded_states_and_logs(cx: &mut TestAppContext) {
    init_gpui(cx);
    let s = seed("runs-auto-panel");
    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // 1. Collapsed Stopped state.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].tab = AppTab::Runs;
            let auto = &mut app.projects[0].screens.runs.automation;
            auto.set_open_for_test(false);
            auto.set_status_override_for_test(Some(AutomationStatus {
                phase: AutomationPhase::Stopped,
                last_error: None,
                last_check_at: None,
            }));
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("runs-auto-card").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-start").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-body").is_none());
    assert!(visual_cx.debug_bounds("runs-auto-paused-notice").is_none());

    // 2. Paused(reopened) + last_error renders warning and error notices even while collapsed.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let auto = &mut app.projects[0].screens.runs.automation;
            auto.set_status_override_for_test(Some(AutomationStatus {
                phase: AutomationPhase::Paused {
                    reason: "reopened".into(),
                },
                last_error: Some("workflow_required".into()),
                last_check_at: None,
            }));
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("runs-auto-paused-notice").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-error-notice").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-body").is_none());

    // 3. Expanded Waiting state in Priority mode.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let auto = &mut app.projects[0].screens.runs.automation;
            auto.set_open_for_test(true);
            auto.set_status_override_for_test(Some(AutomationStatus {
                phase: AutomationPhase::Waiting {
                    next_check_in_secs: 300,
                },
                last_error: None,
                last_check_at: None,
            }));
            auto.set_draft_for_test(AutomationConfig {
                picker_mode: TaskPickerMode::Priority,
                ..AutomationConfig::default()
            });
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("runs-auto-body").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-pause").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-workflow").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-picker-mode").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-save").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-picker-agent").is_none());

    // 4. Expanded Agent picker mode with recent activity logs.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let auto = &mut app.projects[0].screens.runs.automation;
            auto.set_draft_for_test(AutomationConfig {
                picker_mode: TaskPickerMode::Agent,
                picker_prompt: "Prefer bug fixes first.".into(),
                ..AutomationConfig::default()
            });
            auto.set_logs_for_test(vec![
                AutomationLogEntry {
                    at: "2026-05-01T12:30:00Z".into(),
                    mode: TaskPickerMode::Agent,
                    task_id: Some("t-1".into()),
                    task_title: Some("Fix login bug".into()),
                    reason: "Highest impact open bug".into(),
                    outcome: "started".into(),
                },
                AutomationLogEntry {
                    at: "2026-05-01T12:15:00Z".into(),
                    mode: TaskPickerMode::Priority,
                    task_id: None,
                    task_title: None,
                    reason: "no_open_tasks".into(),
                    outcome: "none_ready".into(),
                },
            ]);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("runs-auto-picker-agent").is_some());
    assert!(visual_cx.debug_bounds("runs-auto-picker-prompt").is_some());
    app.read_with(visual_cx, |app, _| {
        assert!(app.toasts.is_empty());
    });
}

#[gpui_kit::test]
fn an_open_conflict_is_explained_and_dropping_its_folder_is_asked_first(cx: &mut TestAppContext) {
    use crate::model::{ConflictFile, ConflictState, MergeConflict};
    init_gpui(cx);
    let s = seed("runs-conflict");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    run.status = RunStatus::AwaitingApproval;
    let node = run.nodes[0].node_id.clone();
    run.nodes[0].status = NodeStatus::Blocked;
    run.nodes[0].failure = Some("merge_conflict".into());
    run.nodes[0].conflict = Some(MergeConflict {
        tree: "0".repeat(40),
        branch: "saio/other".into(),
        remaining: Vec::new(),
        files: vec![ConflictFile {
            path: "src/a very long folder name/shared\u{202e}.txt".into(),
            markers: false,
            initial: None,
        }],
        state: ConflictState::Open,
        ours: String::new(),
        theirs: String::new(),
        expected: String::new(),
        checkpoint: String::new(),
        profile: None,
        by_agent: true,
    });
    s.ws.store.save_run(&run).unwrap();
    let mut ask = s.ws.store.approvals(&run.id).unwrap().remove(0);
    ask.id = "ap-review".into();
    ask.action = ApprovalAction::ReviewConflict;
    ask.node_id = Some(node.clone());
    ask.status = ApprovalStatus::Pending;
    ask.expires_at = None;
    s.ws.store.save_approval(&ask).unwrap();
    let step = run.flow.nodes.iter_mut().find(|n| n.id == node).unwrap();
    step.kind = crate::model::NodeKind::SourceControl;
    step.config.sc_action = crate::model::SourceControlAction::PublishPr;
    s.ws.store.save_run(&run).unwrap();
    ask.id = "ap-push".into();
    ask.action = ApprovalAction::Push;
    s.ws.store.save_approval(&ask).unwrap();

    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    for locale in Locale::ALL {
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.locale = locale;
                app.projects[0].tab = AppTab::Runs;
                let r = &mut app.projects[0].screens.runs;
                r.selected = Some("run-seed2".into());
                r.tab = Tab::Agent;
                r.stale = true;
                cx.notify();
            });
            window.refresh();
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        for part in [
            format!("runs-conflict-{node}"),
            format!("runs-conflict-folder-{node}"),
            format!("runs-conflict-continue-{node}"),
            format!("runs-conflict-retry-{node}"),
            "runs-conflict-changes-ap-review".to_owned(),
            "runs-publication-ap-push".to_owned(),
        ] {
            let id: &'static str = Box::leak(part.into_boxed_str());
            assert!(visual_cx.debug_bounds(id).is_some(), "{id} {locale:?}");
        }
    }

    // The conversation's card shows no changes, so it opens the run and offers no Approve there.
    let thread = {
        let store = Store::open(&crate::project::db_path(&root)).unwrap();
        let thread = store
            .create_thread(crate::model::ThreadCreate {
                profile_id: store
                    .create_agent(crate::store::tests::agent_input("Talker", "worker"))
                    .unwrap()
                    .id,
                title: Some("T".into()),
                model_override: None,
                location: crate::model::ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
            })
            .unwrap();
        let item = crate::model::ThreadItem {
            id: "ti-card".into(),
            thread_id: thread.id.clone(),
            turn: 0,
            seq: store.next_thread_seq(&thread.id).unwrap(),
            created_at: store.now().unwrap(),
            kind: crate::model::ThreadItemKind::RunCard {
                run_id: "run-seed2".into(),
            },
        };
        store.save_thread_item(&item).unwrap();
        (thread, item)
    };
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].tab = AppTab::Threads;
            let threads = &mut app.projects[0].screens.threads;
            threads.set_thread_for_test(thread.0.clone(), vec![thread.1.clone()]);
            cx.notify();
        });
        window.refresh();
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("rc-open-ap-review").is_some());
    assert!(visual_cx.debug_bounds("rc-approve-ap-review").is_none());
    assert!(visual_cx.debug_bounds("rc-approve-ap-push").is_some());
    app.update(visual_cx, |app, cx| {
        app.projects[0].tab = AppTab::Runs;
        cx.notify();
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    // Retry only asks: the folder and its edits stay until the operator confirms.
    let id: &'static str = Box::leak(format!("runs-conflict-retry-{node}").into_boxed_str());
    let button = visual_cx.debug_bounds(id).unwrap();
    visual_cx.simulate_click(button.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        let asked = &app.projects[0].screens.runs.conflicts.confirm;
        assert_eq!(asked, &Some(("run-seed2".into(), node.clone(), false)));
    });
    app.update(visual_cx, |app, _| {
        assert!(app.projects[0].screens.runs.dismiss_overlay());
        assert!(app.projects[0].screens.runs.conflicts.confirm.is_none());
    });

    // Accepting closes the question.
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = visual_cx.debug_bounds(id).unwrap();
    visual_cx.simulate_click(button.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let accept = visual_cx
        .debug_bounds("runs-conflict-drop-confirm")
        .unwrap();
    visual_cx.simulate_click(accept.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.projects[0].screens.runs.conflicts.confirm.is_none());
    });
}
