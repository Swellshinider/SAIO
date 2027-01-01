use super::*;

#[gpui_kit::test]
fn every_screen_renders_headless_in_all_locales_and_both_themes(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("render-all", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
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

    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            for (tab, stab) in [
                (Tab::Threads, SettingsTab::Policies),
                (Tab::Tasks, SettingsTab::Policies),
                (Tab::Runs, SettingsTab::Policies),
                (Tab::Settings, SettingsTab::Policies),
                (Tab::Settings, SettingsTab::Memory),
            ] {
                for open in [true, false] {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.global_view = GlobalView::Project;
                            app.set_theme(pref, Some(window), cx);
                            app.locale = locale;
                            app.sidebar_open = open;
                            app.inspector_open = open;
                            app.projects[0].tab = tab;
                            app.projects[0].settings_tab = stab;
                            cx.notify();
                        });
                    });
                    visual_cx.run_until_parked();
                }
            }
            // Render the global Agents hub (all 4 tabs) and global Workflows view.
            for hub_tab in [
                AgentsHubTab::Agents,
                AgentsHubTab::Roles,
                AgentsHubTab::Skills,
                AgentsHubTab::Instructions,
            ] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.locale = locale;
                        app.global_view = GlobalView::AgentsHub;
                        app.agents_hub_tab = hub_tab;
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
            }
            for width in [800.0, 1280.0] {
                visual_cx.simulate_resize(size(gpui_kit::px(width), gpui_kit::px(800.0)));
                visual_cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        let providers = app.providers().unwrap();
                        let roles = app.roles().unwrap();
                        app.open_agents_hub(AgentsHubTab::Agents, cx);
                        app.agents_ui.open_new(&providers, &roles);
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                assert!(visual_cx.debug_bounds("agent-role-select").is_some());
            }
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_theme(pref, Some(window), cx);
                    app.locale = locale;
                    app.global_view = GlobalView::Workflows;
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
            // Render Providers Subscription, Local and API Key tabs.
            for ptab in [
                ui::providers::ProviderTab::Subscription,
                ui::providers::ProviderTab::Local,
                ui::providers::ProviderTab::ApiKey,
            ] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.locale = locale;
                        app.global_view = GlobalView::Settings;
                        app.app_settings_section = ui::app_settings::Section::Providers;
                        app.providers_ui.tab = ptab;
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
            }
            // Also render the global Inbox view across all locales, themes, and filter tabs.
            for filter in ui::inbox::Filter::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.locale = locale;
                        app.global_view = GlobalView::Inbox;
                        app.inbox.filter = filter;
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
            }
        }
    }
    app.read_with(visual_cx, |app, _| {
        assert!(app.toasts.is_empty());
    });

    // Also render the welcome state (zero open projects) with sidebar open and collapsed.
    let (_empty_window, empty_visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::launch(
                None,
                Locale::English,
                Registry::default(),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                seed.app_db.clone(),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let empty_app = _empty_window.read_with(empty_visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for open in [true, false] {
            empty_visual_cx.update(|window, cx| {
                empty_app.update(cx, |app, cx| {
                    app.set_theme(pref, Some(window), cx);
                    app.sidebar_open = open;
                    cx.notify();
                });
            });
            empty_visual_cx.run_until_parked();
        }
    }
}

#[gpui_kit::test]
fn command_palette_opens_with_shortcut_navigates_and_reopens_cleanly(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("palette-shortcut", flow_nodes);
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
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    #[cfg(target_os = "macos")]
    let palette_shortcut = "cmd-k";
    #[cfg(not(target_os = "macos"))]
    let palette_shortcut = "ctrl-k";

    // Opening via Ctrl+K / Cmd+K must not re-entrantly borrow `SaioApp`.
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        assert!(app.palette.open);
        assert_eq!(app.palette.selected, 0);
    });

    // Arrow keys must navigate results even while the palette Input holds focus.
    visual_cx.simulate_keystrokes("down");
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.palette.selected, 1);
    });
    visual_cx.simulate_keystrokes("up");
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.palette.selected, 0);
    });

    // Type a non-empty query, then click a non-interactive spot on the card: focus must stay
    // usable for Escape and not become orphaned.
    visual_cx.simulate_keystrokes("t o g g l e");
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.palette.query, "toggle");
    });
    let card = visual_cx
        .debug_bounds("command-palette-card")
        .expect("palette card is rendered");
    let card_header_edge = point(card.right() - px(12.0), card.top() + px(12.0));
    visual_cx.simulate_mouse_down(card_header_edge, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(card_header_edge, MouseButton::Left, Modifiers::default());
    visual_cx.run_until_parked();
    assert!(app.read_with(visual_cx, |app, _| app.palette.open));

    // Escape dismisses the palette and restores root focus so shortcuts keep working.
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        assert!(!app.palette.open);
    });

    // Reopening clears the cached `InputState` query (`set_value` + `focus`), and pressing
    // Enter runs the matching action exactly once (no double-Enter).
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        assert!(app.palette.open);
        assert!(app.palette.query.is_empty());
    });
    let before_sidebar = app.read_with(visual_cx, |app, _| app.sidebar_open);
    visual_cx.simulate_keystrokes("t o g g l e");
    visual_cx.run_until_parked();
    visual_cx.simulate_keystrokes("enter");
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        assert!(!app.palette.open);
        assert_eq!(app.sidebar_open, !before_sidebar);
    });

    // Clicking the backdrop closes the palette and restores root focus so Ctrl+K reopens.
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(app.read_with(visual_cx, |app, _| app.palette.open));
    let backdrop = visual_cx
        .debug_bounds("command-palette-backdrop")
        .expect("palette backdrop is rendered");
    let outside = point(backdrop.left() + px(8.0), backdrop.top() + px(8.0));
    visual_cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
    visual_cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

    // Ctrl+K toggles open and closed again.
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(app.read_with(visual_cx, |app, _| app.palette.open));
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

    // While the close guard is active, Ctrl+K must never open the palette behind it, and
    // Escape must dismiss the close guard.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.quit = Quit::Asking;
            app.open_palette(window, cx);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    assert_eq!(app.read_with(visual_cx, |app, _| app.quit), Quit::Idle);
}

#[gpui_kit::test]
fn titlebar_controls_handle_clicks_and_restore_shortcut_focus(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("titlebar-clicks", flow_nodes);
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
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    let click_with_drift = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
        let drift = point(at.x + px(1.0), at.y);
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
        vcx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    // The logo stays in the title bar; the sidebar control sits above Settings in both layouts.
    let logo = visual_cx
        .debug_bounds("titlebar-logo")
        .expect("SAIO logo is rendered in the title bar");
    assert!(visual_cx.debug_bounds("titlebar-sidebar-toggle").is_none());
    let toggle = visual_cx
        .debug_bounds("sidebar-toggle")
        .expect("sidebar footer toggle is rendered");
    let settings = visual_cx
        .debug_bounds("sidebar-settings")
        .expect("Settings is pinned below the sidebar toggle");
    assert!(logo.bottom() < toggle.top());
    assert!(toggle.bottom() <= settings.top());
    assert!(app.read_with(visual_cx, |app, _| app.sidebar_open));
    click_with_drift(visual_cx, toggle.center());
    assert!(!app.read_with(visual_cx, |app, _| app.sidebar_open));

    assert!(visual_cx.debug_bounds("titlebar-logo").is_some());
    let toggle = visual_cx
        .debug_bounds("sidebar-toggle")
        .expect("expand toggle stays available in the folded rail");
    let settings = visual_cx
        .debug_bounds("rail-settings")
        .expect("Settings is pinned below the rail toggle");
    assert!(toggle.bottom() <= settings.top());
    click_with_drift(visual_cx, toggle.center());
    assert!(app.read_with(visual_cx, |app, _| app.sidebar_open));

    // TitleBar Command Palette search trigger must open the palette cleanly.
    let search_at = visual_cx
        .debug_bounds("titlebar-command-trigger")
        .expect("command trigger is rendered")
        .center();
    click_with_drift(visual_cx, search_at);
    assert!(app.read_with(visual_cx, |app, _| app.palette.open));

    // Dismiss the palette. Theme and language live in App Settings, not in the title bar.
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
    assert!(visual_cx.debug_bounds("titlebar-theme").is_none());
    assert!(visual_cx.debug_bounds("titlebar-locale").is_none());

    visual_cx.update(|_, cx| app.update(cx, |app, cx| app.open_app_settings(cx)));
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        app.read_with(visual_cx, |app, _| app.registry.theme),
        ThemePreference::System
    );
    let dark_at = visual_cx
        .debug_bounds("app-theme-dark")
        .expect("theme control is rendered in App Settings")
        .center();
    click_with_drift(visual_cx, dark_at);
    assert_eq!(
        app.read_with(visual_cx, |app, _| app.registry.theme),
        ThemePreference::Dark
    );

    // No manual refocus: Ctrl+B / Cmd+B must work immediately after using a settings control.
    #[cfg(target_os = "macos")]
    let (palette_shortcut, sidebar_shortcut) = ("cmd-k", "cmd-b");
    #[cfg(not(target_os = "macos"))]
    let (palette_shortcut, sidebar_shortcut) = ("ctrl-k", "ctrl-b");
    let before = app.read_with(visual_cx, |app, _| app.sidebar_open);
    visual_cx.simulate_keystrokes(sidebar_shortcut);
    visual_cx.run_until_parked();
    assert_eq!(app.read_with(visual_cx, |app, _| app.sidebar_open), !before);

    // The language control switches locale and invalidates the palette input.
    let locale_at = visual_cx
        .debug_bounds("app-locale-pt-BR")
        .expect("language control is rendered in App Settings")
        .center();
    click_with_drift(visual_cx, locale_at);
    assert_eq!(
        app.read_with(visual_cx, |app, _| app.locale),
        Locale::PortugueseBrazil
    );
    visual_cx.simulate_keystrokes(palette_shortcut);
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(app.read_with(visual_cx, |app, _| app.palette.open));
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

    // TitleBar fleet status pill must jump directly to the run when attention is pending.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].tab = Tab::Tasks;
            app.projects[0].live = true;
            app.projects[0].attention_count = 1;
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let fleet_at = visual_cx
        .debug_bounds("titlebar-fleet-pill")
        .expect("fleet pill is rendered when attention > 0")
        .center();
    click_with_drift(visual_cx, fleet_at);
    assert_eq!(
        app.read_with(visual_cx, |app, _| app.projects[0].tab),
        Tab::Runs
    );
}

#[gpui_kit::test]
fn app_settings_render_and_project_menu_opens_tasks_runs_and_settings(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("app-settings", flow_nodes);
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

    // The global Settings view renders in every locale and theme without a project screen.
    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_theme(pref, Some(window), cx);
                    app.locale = locale;
                    app.open_app_settings(cx);
                });
            });
            draw(visual_cx);
            assert_eq!(
                app.read_with(visual_cx, |app, _| app.global_view),
                GlobalView::Settings
            );
            assert!(visual_cx.debug_bounds("app-theme-dark").is_some());
            assert!(visual_cx.debug_bounds("app-locale-es").is_some());
        }
    }
    // The sub sidebar shows one section at a time.
    for (item, shows_updates) in [
        ("app-settings-conversations", false),
        ("app-settings-providers", false),
        ("app-settings-updates", true),
        ("app-settings-appearance", false),
    ] {
        click(visual_cx, item);
        draw(visual_cx);
        assert_eq!(
            visual_cx.debug_bounds("app-updates-check-now").is_some(),
            shows_updates
        );
        assert_eq!(
            visual_cx.debug_bounds("app-theme-dark").is_some(),
            item == "app-settings-appearance"
        );
    }
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.locale = Locale::English;
            cx.notify();
        })
    });
    draw(visual_cx);

    #[cfg(target_os = "macos")]
    let palette_shortcut = "cmd-k";
    #[cfg(not(target_os = "macos"))]
    let palette_shortcut = "ctrl-k";
    use crate::ui::app_settings::Section;
    for (query, section) in [
        ("c o n v e r s a t i o n s", Section::Conversations),
        ("s e t t i n g s space u p d a t e s", Section::Updates),
    ] {
        visual_cx.simulate_keystrokes(palette_shortcut);
        draw(visual_cx);
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));
        visual_cx.simulate_keystrokes(query);
        draw(visual_cx);
        visual_cx.simulate_keystrokes("enter");
        draw(visual_cx);
        assert_eq!(
            app.read_with(visual_cx, |app, _| app.app_settings_section),
            section
        );
    }

    // The `⋯` menu on the project row selects the project and opens its screens.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].expanded = true;
            app.open_inbox(cx);
        })
    });
    draw(visual_cx);
    for (presses, tab) in [(2, Tab::Runs), (1, Tab::Tasks), (3, Tab::Settings)] {
        click(visual_cx, "project-menu-0");
        for _ in 0..presses {
            visual_cx.simulate_keystrokes("down");
        }
        visual_cx.simulate_keystrokes("enter");
        draw(visual_cx);
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.global_view, GlobalView::Project);
            assert_eq!(app.projects[0].tab, tab);
        });
        visual_cx.update(|_, cx| app.update(cx, |app, cx| app.open_app_settings(cx)));
        draw(visual_cx);
    }
}

#[gpui_kit::test]
fn command_palette_builds_items_and_dispatches_actions(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("palette", flow_nodes);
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

    let before_toasts = visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let items = command_palette::build_items(app);
            assert!(items.iter().any(|i| i.action == PaletteAction::NewTask));
            assert!(items.iter().any(|i| i.action == PaletteAction::StartRun));
            assert!(
                items
                    .iter()
                    .any(|i| i.action == PaletteAction::OpenAppSettings(Default::default()))
            );
            assert!(
                items
                    .iter()
                    .any(|i| i.action == PaletteAction::SetTheme(ThemePreference::Light))
            );
            assert!(
                items
                    .iter()
                    .any(|i| i.action == PaletteAction::SetLocale(Locale::Spanish))
            );

            app.execute_palette_action(
                PaletteAction::OpenAppSettings(Default::default()),
                window,
                cx,
            );
            assert_eq!(app.global_view, GlobalView::Settings);

            let was_open = app.sidebar_open;
            app.execute_palette_action(PaletteAction::ToggleSidebar, window, cx);
            assert_eq!(app.sidebar_open, !was_open);

            app.execute_palette_action(PaletteAction::SetTheme(ThemePreference::Light), window, cx);
            assert_eq!(app.registry.theme, ThemePreference::Light);
            assert!(!cx.theme().is_dark());

            app.execute_palette_action(PaletteAction::SetLocale(Locale::Spanish), window, cx);
            assert_eq!(app.locale, Locale::Spanish);

            app.execute_palette_action(PaletteAction::StartRun, window, cx);
            assert_eq!(app.projects[0].tab, Tab::Runs);
            assert!(app.projects[0].screens.runs.dismiss_overlay());

            // Confirming while palette is already closed is a strict no-op (prevents double Enter).
            app.projects[0].tab = Tab::Tasks;
            assert!(!app.palette.open);
            app.palette_confirm(window, cx);
            assert_eq!(app.projects[0].tab, Tab::Tasks);

            // Opening a missing recent project runs asynchronously and surfaces an error toast.
            let before_toasts = app.toasts.len();
            app.execute_palette_action(
                PaletteAction::OpenRecent(PathBuf::from("/nonexistent-saio-path-42")),
                window,
                cx,
            );
            assert_eq!(app.projects.len(), 2);
            assert!(matches!(app.projects[1].mode, Mode::Opening(_)));
            before_toasts
        })
    });
    wait("missing recent project async open to settle", || {
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.tick(cx);
                app.projects.len() == 1 && app.toasts.len() > before_toasts
            })
        })
    });
}

#[gpui_kit::test]
fn shortcuts_keep_working_after_the_focused_control_disappears(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("lost-focus", flow_nodes);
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
        vcx.run_until_parked();
    };
    draw(visual_cx);

    // A handle no frame renders stands for an input or button closed while it had focus.
    visual_cx.update(|window, cx| {
        let gone = cx.focus_handle();
        window.focus(&gone, cx);
    });
    draw(visual_cx);

    #[cfg(target_os = "macos")]
    let shortcut = "cmd-b";
    #[cfg(not(target_os = "macos"))]
    let shortcut = "ctrl-b";
    let before = app.read_with(visual_cx, |app, _| app.sidebar_open);
    visual_cx.simulate_keystrokes(shortcut);
    visual_cx.run_until_parked();
    assert_eq!(app.read_with(visual_cx, |app, _| app.sidebar_open), !before);
}

#[gpui_kit::test]
fn global_agents_hub_roles_workflows_and_provider_tabs_work_headless(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let dir = Scratch::new("global-hub-ui");
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let root = dir.0.clone();
    let f = factory(&fake);

    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                Registry::default(),
                f,
                app_db,
                cx,
            )
        });
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // 1. Agents hub -> Roles: seeded starter roles appear, form renders, delete uses confirm modal.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(
                app.roles().unwrap().len(),
                crate::defaults::DEFAULT_ROLES.len()
            );
            assert_eq!(app.agents().unwrap().len(), 3);
            assert_eq!(app.flows().unwrap().len(), 1);
            app.open_agents_hub(AgentsHubTab::Roles, cx);
            app.roles_ui.open_new();
            cx.notify();
        });
    });
    visual_cx.run_until_parked();

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let role = app.roles().unwrap()[0].clone();
            app.roles_ui.open_list();
            app.roles_ui.confirm_delete = Some((role.id, role.name));
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.roles_ui.confirm_delete.is_some());
    });
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.roles_ui.confirm_delete.is_none());
    });

    // 2. Agents hub -> Agents: card grid aligns every column evenly, and new-agent form renders.
    visual_cx.simulate_resize(size(gpui_kit::px(1100.0), gpui_kit::px(760.0)));
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_agents_hub(AgentsHubTab::Agents, cx);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let planner = visual_cx
        .debug_bounds("agent-card-planner")
        .expect("planner card bounds");
    let builder = visual_cx
        .debug_bounds("agent-card-builder")
        .expect("builder card bounds");
    let reviewer = visual_cx
        .debug_bounds("agent-card-reviewer")
        .expect("reviewer card bounds");
    assert!(
        (f32::from(planner.size.width) - f32::from(builder.size.width)).abs() <= 1.0,
        "row 1 cards should share equal width: planner={planner:?}, builder={builder:?}"
    );
    assert!(
        (f32::from(planner.size.width) - f32::from(reviewer.size.width)).abs() <= 1.0,
        "row 2 card should match row 1 column width: planner={planner:?}, reviewer={reviewer:?}"
    );
    assert!(
        (f32::from(planner.origin.x) - f32::from(reviewer.origin.x)).abs() <= 1.0,
        "column 1 cards should align vertically: planner={planner:?}, reviewer={reviewer:?}"
    );

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let providers = app.providers().unwrap();
            let roles = app.roles().unwrap();
            app.agents_ui.open_new(&providers, &roles);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();

    // 3. Global Workflows view opens and renders the seeded global workflow.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_workflows(cx);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.global_view, GlobalView::Workflows);
    });

    // The whole card opens the editor, and its delete button asks before removing the workflow.
    visual_cx.simulate_resize(size(gpui_kit::px(1100.0), gpui_kit::px(760.0)));
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("wf-card-delete").is_none());
    let card = visual_cx
        .debug_bounds("wf-card-plan, build, review")
        .expect("workflow card bounds");
    visual_cx.simulate_mouse_move(card.center(), None, Modifiers::default());
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let trash = visual_cx
        .debug_bounds("wf-card-delete")
        .expect("delete button shows while the card is hovered");
    visual_cx.simulate_click(trash.center(), Modifiers::default());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.workflows_ui.confirm_delete.is_some());
        assert!(
            !app.workflows_ui.is_editing(),
            "the button does not open the card"
        );
    });
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.workflows_ui.confirm_delete.is_none());
    });
    visual_cx.simulate_click(
        card.origin + point(gpui_kit::px(40.0), gpui_kit::px(8.0)),
        Modifiers::default(),
    );
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.workflows_ui.is_editing(), "the card opens the editor");
    });
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let back = visual_cx
        .debug_bounds("wf-editor-back")
        .expect("back button");
    visual_cx.simulate_click(back.center(), Modifiers::default());
    visual_cx.run_until_parked();
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let flow = app.flows().unwrap().remove(0);
            app.workflows_ui.confirm_delete = Some((flow.id, flow.name, false));
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let confirm = visual_cx
        .debug_bounds("wf-delete-confirm")
        .expect("delete confirmation is a modal");
    visual_cx.simulate_click(confirm.center(), Modifiers::default());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.flows().unwrap().is_empty());
        assert_eq!(app.toasts.len(), 1, "the delete toast");
        assert!(app.workflows_ui.confirm_delete.is_none());
    });
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    // Rendering and panning the editor never edits the form, so its validation stays cached.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.workflows_ui.open_new();
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let edits = app.read_with(visual_cx, |app, _| app.workflows_ui.form_edits());
    assert!(edits.is_some());
    for _ in 0..3 {
        visual_cx.update(|window, cx| {
            app.update(cx, |_, cx| cx.notify());
            window.draw(cx).clear(cx);
        });
    }
    assert_eq!(
        app.read_with(visual_cx, |app, _| app.workflows_ui.form_edits()),
        edits
    );
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.workflows_ui.dismiss_overlay();
            app.open_workflows(cx);
        });
    });

    // 4. App Settings -> Providers splits Subscription and API Key tabs cleanly.
    for tab in [
        ui::providers::ProviderTab::Subscription,
        ui::providers::ProviderTab::ApiKey,
    ] {
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.global_view = GlobalView::Settings;
                app.app_settings_section = ui::app_settings::Section::Providers;
                app.providers_ui.tab = tab;
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
    }
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.toasts.len(), 1, "only the delete toast");
    });
}
