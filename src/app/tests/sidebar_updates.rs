use super::*;

#[gpui_kit::test]
fn sidebar_width_and_collapse_respect_bounds_and_squeeze(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, ..) = app_on("sidebar-save", &fake, cx);
    let config = Scratch::new("sidebar-config");
    let file = config.0.join("recent.json");

    app.update(cx, |app, _| {
        app.registry = Registry::default().saving_to(file.clone());
        assert!(!file.exists());
        app.remember_sidebar_width(340.0, 1200.0);
        assert_eq!(app.registry.sidebar_width, Some(340.0));
        assert_eq!(Registry::load_from(&file).sidebar_width, Some(340.0));

        // Below range ignored.
        app.remember_sidebar_width(150.0, 1200.0);
        assert_eq!(app.registry.sidebar_width, Some(340.0));

        // Squeezed by narrow window ignored.
        app.remember_sidebar_width(300.0, 300.0);
        assert_eq!(app.registry.sidebar_width, Some(340.0));

        // Same width with room is accepted.
        app.remember_sidebar_width(300.0, 1200.0);
        assert_eq!(app.registry.sidebar_width, Some(300.0));

        // Folding is persisted.
        app.set_sidebar_open(false);
        assert!(Registry::load_from(&file).sidebar_collapsed);
    });
}

#[gpui_kit::test]
fn sidebar_recents_search_filter_palette_inbox_and_thread_search_work_end_to_end(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed_a = seeded("alpha-proj", flow_nodes);
    let seed_b = seeded("beta-proj", flow_nodes);
    let root_a = seed_a.dir.0.clone();
    let root_b = seed_b.dir.0.clone();
    let reg_file = seed_a.dir.0.join("registry.json");

    let agent_a = seed_a.profile.clone();
    let agent_b = seed_b.profile.clone();
    let task_a = seed_a
        .ws
        .store
        .create_task(crate::model::TaskInput {
            title: "Refactor checkout pipeline".into(),
            description: "Handle coupon validation safely".into(),
            acceptance_criteria: vec!["Zero regressions".into()],
            priority: crate::model::Priority::High,
            labels: vec!["checkout".into()],
        })
        .unwrap();
    let th_a_active = seed_a
        .create_thread(crate::model::ThreadCreate {
            profile_id: agent_a.clone(),
            title: Some("Alpha active chat".into()),
            model_override: None,
            location: crate::model::ExecutionLocation::Local,
            task_id: Some(task_a.id.clone()),
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    seed_a
        .ws
        .store
        .save_thread_item(&crate::model::ThreadItem {
            id: "ti-alpha-1".into(),
            thread_id: th_a_active.id.clone(),
            turn: 1,
            seq: 1,
            created_at: seed_a.ws.store.now().unwrap(),
            kind: ThreadItemKind::AgentMessage {
                text: "Verified nebula_marker in payment service".into(),
                streaming: false,
            },
        })
        .unwrap();
    let th_a_archived = seed_a
        .create_thread(crate::model::ThreadCreate {
            profile_id: agent_a,
            title: Some("Alpha old archive".into()),
            model_override: None,
            location: crate::model::ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    seed_a.ws.store.archive_thread(&th_a_archived.id).unwrap();

    let th_b = seed_b
        .create_thread(crate::model::ThreadCreate {
            profile_id: agent_b,
            title: Some("Beta cross-project chat".into()),
            model_override: None,
            location: crate::model::ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();

    let f = factory(&fake);
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = SaioApp::new_for_test(
                root_a.clone(),
                Some(seed_a.ws),
                Locale::English,
                Registry::default().saving_to(reg_file.clone()),
                f,
                seed_a.dir.app_db(),
                cx,
            );
            app.projects.push(ProjectEntry::new(root_b.clone()));
            app.open(1, seed_b.ws);
            app.select(root_a.clone());
            app
        });
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let click = |vcx: &mut VisualTestContext, name: &'static str| {
        let at = vcx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is rendered"))
            .center();
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        draw(vcx);
    };
    draw(visual_cx);

    // 1. Sidebar Recents defaults to AllProjects (excluding archived).
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            let (all_rows, _, _) = app.collect_sidebar_recents();
            assert_eq!(all_rows.len(), 2);

            // Narrowing scope to SelectedProject shows only the selected project's live conversations.
            app.sidebar_scope = SidebarScope::SelectedProject;
            let (rows, _, _) = app.collect_sidebar_recents();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, th_a_active.id);

            // Filtering by Archived shows the archived thread.
            app.sidebar_scope = SidebarScope::SelectedProject;
            app.sidebar_filter = SidebarThreadFilter::Archived;
            let (arch_rows, _, _) = app.collect_sidebar_recents();
            assert_eq!(arch_rows.len(), 1);
            assert_eq!(arch_rows[0].id, th_a_archived.id);

            // Inline sidebar search finds message body content with a snippet.
            app.sidebar_filter = SidebarThreadFilter::All;
            app.sidebar_search_query = "nebula_marker".into();
            app.sidebar_search_cache = None;
            let (hits, _, _) = app.collect_sidebar_recents();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, th_a_active.id);
            assert!(
                hits[0]
                    .snippet
                    .as_deref()
                    .unwrap()
                    .contains("nebula_marker")
            );
            app.sidebar_search_query.clear();
            app.sidebar_search_cache = None;
        });
    });

    // 2. Project expand/collapse toggles independently (keeping other projects collapsed)
    // and collapsing Recents persists to Registry.
    app.read_with(visual_cx, |app, _| {
        assert!(app.projects[0].expanded);
        assert!(!app.projects[1].expanded);
    });
    assert!(visual_cx.debug_bounds("project-expand-1").is_some());
    click(visual_cx, "project-expand-1");
    app.read_with(visual_cx, |app, _| {
        assert!(app.projects[0].expanded);
        assert!(app.projects[1].expanded);
    });
    click(visual_cx, "project-expand-1");
    app.read_with(visual_cx, |app, _| {
        assert!(!app.projects[1].expanded);
    });

    assert!(visual_cx.debug_bounds("sidebar-recents-toggle").is_some());
    click(visual_cx, "sidebar-recents-toggle");
    draw(visual_cx);
    app.read_with(visual_cx, |app, _| {
        assert!(app.recents_collapsed);
    });
    assert!(Registry::load_from(&reg_file).recents_collapsed);

    // 2b. Older-page pagination remains visible when filtered page is empty and more rows exist.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_recents_collapsed(false);
            app.sidebar_filter = SidebarThreadFilter::Active;
            app.projects[0].sidebar_total_threads = 25;
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("sidebar-recents-older").is_some());
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.sidebar_filter = SidebarThreadFilter::All;
            app.projects[0].refresh_summary(app.locale);
            cx.notify();
        });
    });
    draw(visual_cx);

    // 3. Global Command Palette finds conversations (including archived + cross-project) and tasks.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_palette(window, cx);
            app.palette.query = "coupon".into();
            let task_items = command_palette::resolve_items(app);
            assert!(task_items.iter().any(|i| {
                i.action == PaletteAction::OpenTask(root_a.clone(), task_a.id.clone())
            }));
            app.execute_palette_action(
                PaletteAction::OpenTask(root_a.clone(), task_a.id.clone()),
                window,
                cx,
            );
            assert_eq!(app.projects[0].tab, Tab::Tasks);

            app.open_palette(window, cx);
            app.palette.query = "cross-project".into();
            let th_items = command_palette::resolve_items(app);
            assert!(th_items.iter().any(|i| {
                i.action == PaletteAction::OpenThread(root_b.clone(), th_b.id.clone())
            }));
            app.execute_palette_action(
                PaletteAction::OpenThread(root_b.clone(), th_b.id.clone()),
                window,
                cx,
            );
            assert_eq!(app.selected.as_ref(), Some(&root_b));
            assert_eq!(
                app.projects[1].screens.threads.shown_thread_id(),
                Some(th_b.id.as_str())
            );
        });
    });

    // 4. Inbox Archived filter renders cleanly and lists archived threads.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inbox.filter = ui::inbox::Filter::Archived;
            app.open_inbox(cx);
            let archived = ui::inbox::collect_threads(app, ui::inbox::Filter::Archived);
            assert_eq!(archived.len(), 1);
            assert_eq!(archived[0].thread_id, th_a_archived.id);
        });
    });
    draw(visual_cx);

    // 5. Open thread -> toggle in-conversation search, match count, dismiss on Escape,
    // and open archived thread -> restore via ThreadCommand::Unarchive.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_thread(root_a.clone(), th_a_active.id.clone(), cx);
        });
    });
    draw(visual_cx);
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            ui::threads::toggle_thread_search(app, 0, window, cx);
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-search-bar").is_some());
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                unreachable!();
            };
            let (items, _) = ws.store.thread_items_lenient(&th_a_active.id).unwrap();
            assert_eq!(
                ui::threads::matching_item_indices(&items, "nebula_marker"),
                vec![0]
            );
            assert!(app.projects[0].screens.threads.dismiss_overlay());
        });
    });

    // Prime an Archived sidebar search cache before restoring, then verify restore invalidates it.
    let before_revision = visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.sidebar_filter = SidebarThreadFilter::Archived;
            app.sidebar_search_query = "archive".into();
            let (before_rows, _, _) = app.collect_sidebar_recents();
            assert_eq!(before_rows.len(), 1);
            app.search_revision
        })
    });
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_thread(root_a.clone(), th_a_archived.id.clone(), cx);
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-restore-archived").is_some());
    click(visual_cx, "thread-restore-archived");
    pump_until(&app, visual_cx, "archived thread restored", |app| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            return false;
        };
        app.search_revision > before_revision
            && ws
                .store
                .thread(&th_a_archived.id)
                .is_ok_and(|th| !th.archived && th.status == ThreadStatus::Idle)
    });
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            let (after_rows, _, _) = app.collect_sidebar_recents();
            assert!(
                after_rows.is_empty(),
                "restoring must invalidate archived search cache"
            );
        });
    });

    // 6. Delete on the selected sidebar row asks in a dialog, and confirming removes the
    // conversation.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.sidebar_filter = SidebarThreadFilter::All;
            app.sidebar_search_query.clear();
            app.sidebar_search_cache = None;
            app.set_recents_collapsed(false);
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-menu").is_some());
    // Archive on the sidebar row asks in a modal.
    click(visual_cx, "recent-thread-archive");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-archive-confirm").is_some());
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(app.projects[0].screens.threads.dismiss_overlay());
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-archive-confirm").is_none());

    assert!(visual_cx.debug_bounds("thread-delete-backdrop").is_none());
    click(visual_cx, "recent-thread-delete");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-delete-backdrop").is_some());
    // Escape closes the dialog even with the in-conversation search open underneath it.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            ui::threads::toggle_thread_search(app, 0, window, cx);
            assert!(app.projects[0].screens.threads.dismiss_overlay());
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-delete-backdrop").is_none());
    click(visual_cx, "recent-thread-delete");
    draw(visual_cx);
    click(visual_cx, "thread-delete-confirm");
    pump_until(&app, visual_cx, "thread deleted", |app| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            return false;
        };
        ws.store.thread(&th_a_archived.id).is_err()
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-delete-backdrop").is_none());
}

#[gpui_kit::test]
fn auto_update_startup_check_hover_card_release_notes_and_apply(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let config = Scratch::new("auto-update-flow");
    let reg_file = config.0.join("recent.json");
    let release = update::ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            commit_sha: Some("b26542a".into()),
            published_at: "2026-12-09T12:00:00Z".into(),
            notes_markdown: "## Release highlights\n- Faster builds\n- Safe Markdown".into(),
            release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
            assets: vec![
                update::ReleaseAsset {
                    name: "saio-9.9.9-x86_64-setup.exe".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio-9.9.9-x86_64-setup.exe".into(),
                    size: 16,
                },
                update::ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
        };
    let updater = Arc::new(update::FakeUpdateBackend::with_available_release(
        release,
        b"verified-setup-exe".to_vec(),
    ));
    let updater_ref = updater.clone();

    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::launch(
                None,
                Locale::English,
                Registry::default().saving_to(reg_file.clone()),
                factory(&fake),
                updater,
                config.app_db(),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        let bounds = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("expected debug selector `{selector}`"));
        let at = bounds.center();
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        draw(vcx);
    };

    pump_until(&app, visual_cx, "update available", |app| {
        matches!(app.update_state, UpdateState::Available(_))
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("titlebar-update-btn").is_some());
    assert!(visual_cx.debug_bounds("update-popover-card").is_none());

    // Hover over Update button -> VS Code-style hover card appears with Release Notes button.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.update_button_hovered = true;
            cx.notify();
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("update-popover-card").is_some());
    assert!(
        visual_cx
            .debug_bounds("update-popover-release-notes")
            .is_some()
    );

    // Click Release Notes -> opens GlobalView::ReleaseNotes and dismisses popover.
    click(visual_cx, "update-popover-release-notes");
    draw(visual_cx);
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.global_view, GlobalView::ReleaseNotes);
        assert!(!app.update_button_hovered);
    });
    assert!(visual_cx.debug_bounds("release-notes-download").is_some());

    // Download & verify staged update.
    click(visual_cx, "release-notes-download");
    pump_until(&app, visual_cx, "update ready to restart", |app| {
        matches!(app.update_state, UpdateState::ReadyToRestart(_))
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("release-notes-restart").is_some());

    // Render App Settings -> Updates across all locales & both themes.
    for locale in Locale::ALL {
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_locale(locale);
                    app.set_theme(pref, Some(window), cx);
                    app.global_view = GlobalView::Settings;
                    app.app_settings_section = crate::ui::app_settings::Section::Updates;
                    cx.notify();
                });
            });
            draw(visual_cx);
            assert!(visual_cx.debug_bounds("app-updates-check-now").is_some());
            assert!(visual_cx.debug_bounds("app-updates-restart").is_some());
        }
    }

    // Toggle preferences and verify persistence.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.set_check_updates_on_startup(false);
            app.set_show_release_notes_after_update(false);
        });
    });
    let saved = Registry::load_from(&reg_file);
    assert!(!saved.check_updates_on_startup);
    assert!(!saved.show_release_notes_after_update);

    // Restart to update applies the staged update once locks are clear.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.request_restart_to_update(cx);
        });
    });
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.quit, Quit::Leaving);
    });
    assert_eq!(updater_ref.applied.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn release_notes_back_returns_to_updates_after_reopening_notes(cx: &mut TestAppContext) {
    init_test_app(cx);
    let config = Scratch::new("release-notes-back");
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = SaioApp::empty(
                Locale::English,
                Registry::default(),
                factory(&Scripted::shared()),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                config.app_db(),
                cx,
            );
            app.global_view = GlobalView::Settings;
            app.app_settings_section = ui::app_settings::Section::Updates;
            app
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let at = vcx.debug_bounds(selector).expect(selector).center();
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    };

    click(visual_cx, "app-updates-release-notes");
    app.update(visual_cx, |app, cx| {
        assert_eq!(app.global_view, GlobalView::ReleaseNotes);
        app.open_release_notes(cx);
    });
    click(visual_cx, "release-notes-back");
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.global_view, GlobalView::Settings);
        assert_eq!(app.app_settings_section, ui::app_settings::Section::Updates);
    });
}

#[gpui_kit::test]
fn quit_saves_window_bounds_only_when_visible_and_enabled(cx: &mut TestAppContext) {
    init_test_app(cx);
    let config = Scratch::new("window-bounds-on-quit");
    for (i, (enabled, visibility, native_close)) in [
        (true, WindowVisibility::Visible, true),
        (true, WindowVisibility::Visible, false),
        (true, WindowVisibility::Hidden, false),
        (false, WindowVisibility::Visible, true),
    ]
    .into_iter()
    .enumerate()
    {
        let file = config.0.join(format!("recent-{i}.json"));
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = SaioApp::empty(
                    Locale::English,
                    Registry::default().saving_to(file.clone()),
                    factory(&Scripted::shared()),
                    Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                    config.app_db(),
                    cx,
                );
                app.set_remember_window(enabled);
                app
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let bounds = visual_cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.window_bounds()
        });
        visual_cx.simulate_visibility_change(visibility);
        visual_cx.update(|window, cx| {
            assert_eq!(window.visibility(), visibility);
            app.update(cx, |app, cx| {
                if native_close {
                    assert!(app.handle_window_close_request(window, cx));
                } else {
                    app.request_window_close(cx);
                }
            });
        });
        visual_cx.run_until_parked();

        let saved = Registry::load_from(&file);
        assert_eq!(saved.remember_window, enabled);
        assert_eq!(
            saved.window_bounds,
            (enabled && visibility.is_visible()).then(|| bounds.into()),
        );
    }
}

#[gpui_kit::test]
fn auto_update_skips_startup_check_when_disabled_and_opens_notes_after_upgrade(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let config = Scratch::new("auto-update-post-upgrade");
    let reg_file = config.0.join("recent.json");
    let mut reg = Registry::default().saving_to(reg_file.clone());
    reg.check_updates_on_startup = false;
    reg.show_release_notes_after_update = true;
    reg.last_seen_version = Some("0.0.1".into());

    let updater = Arc::new(update::FakeUpdateBackend::idle_up_to_date());
    let updater_ref = updater.clone();

    let app = cx.new(|cx| {
        SaioApp::launch(
            None,
            Locale::English,
            reg,
            factory(&fake),
            updater,
            config.app_db(),
            cx,
        )
    });

    app.read_with(cx, |app, _| {
        assert_eq!(app.global_view, GlobalView::ReleaseNotes);
        assert_eq!(app.release_notes_return_view, GlobalView::Project);
        assert_eq!(app.update_state, UpdateState::Idle);
        assert_eq!(
            app.registry.last_seen_version.as_deref(),
            Some(update::CURRENT_VERSION)
        );
    });
    assert_eq!(
        updater_ref.checks.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    let persisted = Registry::load_from(&reg_file);
    assert_eq!(
        persisted.last_seen_version.as_deref(),
        Some(update::CURRENT_VERSION)
    );
}

#[gpui_kit::test]
fn auto_update_restart_respects_close_guard_when_run_active(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    fake.hold_agent.store(true, Ordering::SeqCst);
    let seed = seeded("update-close-guard", flow_nodes);
    let root = project::canonical(&seed.dir.0).unwrap();
    let updater = Arc::new(update::FakeUpdateBackend::idle_up_to_date());
    let updater_ref = updater.clone();

    let app = cx.new(|cx| {
        SaioApp::new_for_test_with_updater(
            root,
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            updater,
            seed.app_db.clone(),
            cx,
        )
    });

    app.update(cx, |app, cx| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            unreachable!();
        };
        let task = ws.store.tasks().unwrap()[0].id.clone();
        let flow = app.flows().unwrap()[0].id.clone();
        app.projects[0]
            .runner
            .as_ref()
            .unwrap()
            .start(&task, &flow)
            .unwrap();
        app.tick(cx);
    });
    pump_until(&app, cx, "run active", |app| app.work_in_progress());

    app.update(cx, |app, cx| {
        app.update_state = UpdateState::ReadyToRestart(StagedUpdate {
            release: update::ReleaseInfo {
                version: "9.9.9".into(),
                tag: "v9.9.9".into(),
                commit_sha: None,
                published_at: "2026-12-09T00:00:00Z".into(),
                notes_markdown: String::new(),
                release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
                assets: Vec::new(),
            },
            artifact_path: seed.dir.0.join("fake-setup.exe"),
            sha256: "0".repeat(64),
            apply_mode: ApplyMode::LaunchInstaller,
        });
        app.request_restart_to_update(cx);
        assert_eq!(app.quit, Quit::Asking);
    });
    assert!(updater_ref.applied.lock().unwrap().is_empty());

    app.update(cx, |app, cx| {
        app.answer(Answer::Stay, cx);
        assert_eq!(app.quit, Quit::Idle);
        assert!(app.pending_update_apply.is_none());
    });
    assert!(updater_ref.applied.lock().unwrap().is_empty());

    fake.hold_agent.store(false, Ordering::SeqCst);
    app.update(cx, |app, _| app.leave());
    pump_until(&app, cx, "shutdown finishes", |app| {
        app.quit == Quit::Leaving
    });
    // Stay cancelled the pending update apply, so normal quit must not launch it.
    assert!(updater_ref.applied.lock().unwrap().is_empty());
}

/// What flags the window: more waiting on the operator, or less work executing. A blocked or
/// paused run stops being counted as working, so it flags too.
#[gpui_kit::test]
fn the_operator_is_called_when_more_waits_or_less_works(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("call-operator", flow_nodes);
    let root = seed.dir.0.clone();
    let f = factory(&fake);
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                f,
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.update(visual_cx, |app, cx| {
        let mut called = |waiting, working| {
            app.projects[0].attention_count = waiting;
            app.projects[0].working = working;
            let before = app.attention_requests;
            app.call_operator(cx);
            app.attention_requests > before
        };
        called(0, 0);
        assert!(!called(0, 1), "starting work");
        assert!(called(1, 1), "something new waits");
        assert!(!called(1, 1), "nothing changed");
        assert!(called(1, 0), "work stopped");
    });
}

#[gpui_kit::test]
fn update_popover_stays_open_while_moving_to_card_and_closes_after_delay(cx: &mut TestAppContext) {
    init_test_app(cx);
    let config = Scratch::new("update-popover-hover");
    let release = update::ReleaseInfo {
        tag: "v9.9.9".into(),
        version: "9.9.9".into(),
        commit_sha: Some("b26542a".into()),
        published_at: "2026-12-09T12:00:00Z".into(),
        notes_markdown: "## Release highlights\n- Fix hover card".into(),
        release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
        assets: vec![update::ReleaseAsset {
            name: "saio-9.9.9-x86_64-setup.exe".into(),
            download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio-9.9.9-x86_64-setup.exe".into(),
            size: 16,
        }],
    };
    let updater = Arc::new(update::FakeUpdateBackend::with_available_release(
        release,
        b"verified-setup-exe".to_vec(),
    ));
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = SaioApp::empty(
                Locale::English,
                Registry::default(),
                factory(&Scripted::shared()),
                updater.clone(),
                config.app_db(),
                cx,
            );
            app.check_for_updates(cx);
            app
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    pump_until(&app, visual_cx, "update available", |app| {
        matches!(app.update_state, UpdateState::Available(_))
    });
    draw(visual_cx);

    // Leave button -> popover stays open during the grace period.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_update_button_hovered(true, cx);
            app.set_update_button_hovered(false, cx);
        });
    });
    draw(visual_cx);
    assert!(
        visual_cx.debug_bounds("update-popover-card").is_some(),
        "popover should stay mounted briefly after leaving the Update button"
    );

    // Enter the card before the timer expires -> timer is cancelled and card stays open.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_update_card_hovered(true, cx);
        });
    });
    visual_cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(400));
    draw(visual_cx);
    assert!(
        visual_cx.debug_bounds("update-popover-card").is_some(),
        "popover should remain open while the card is hovered"
    );

    // Leave the card -> after the grace delay the popover closes.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_update_card_hovered(false, cx);
        });
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("update-popover-card").is_some());
    visual_cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(300));
    draw(visual_cx);
    assert!(
        visual_cx.debug_bounds("update-popover-card").is_none(),
        "popover should close after leaving both button and card"
    );
}
