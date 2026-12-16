use super::*;
use crate::app::{AgentsHubTab, BackendFactory, GlobalView};
use crate::i18n::Locale;
use crate::project::{Registry, ThemePreference, tests::Scratch};
use crate::run::fake::{Scripted, ready_app_db_at};
use core::prelude::v1::test;
use gpui_kit::TestAppContext;
use gpui_kit::component::Root;
use std::sync::Arc;

#[gpui_kit::test]
fn instruction_views_render_across_locales_and_themes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let dir = Scratch::new("ui-instructions");
    let app_db = ready_app_db_at(&dir.0);
    let store = crate::store::Store::open_app(&app_db).unwrap();
    let item = store
        .create_instruction(AgentInstructionInput {
            name: "Focused changes".into(),
            description: "Keep changes small.".into(),
            content: "## Rules\nPreserve unrelated work.".into(),
            activation: SkillActivation::Global,
            priority: 0,
        })
        .unwrap();
    let fake = Arc::new(Scripted::default());
    let factory: BackendFactory = Arc::new(move |_| fake.clone());
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            dir.0.clone(),
            None,
            Locale::English,
            Registry::default(),
            factory,
            app_db,
            cx,
        )
    });
    let (_window, visual) = cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));
    for locale in Locale::ALL {
        for preference in [ThemePreference::Dark, ThemePreference::Light] {
            visual.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_locale(locale);
                    app.set_theme(preference, Some(window), cx);
                    app.open_instructions(cx);
                    app.instructions_ui.open_list();
                })
            });
            visual.run_until_parked();
            assert_eq!(
                visual.update(|_, cx| app.read(cx).global_view),
                GlobalView::AgentsHub
            );
            assert_eq!(
                visual.update(|_, cx| app.read(cx).agents_hub_tab),
                AgentsHubTab::Instructions
            );
            for view in 0..4 {
                visual.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        match view {
                            0 => app.instructions_ui.open_detail(item.id.clone()),
                            1 => app.instructions_ui.open_edit(&item),
                            2 => app.instructions_ui.form.preview = true,
                            _ => {
                                app.instructions_ui.open_detail(item.id.clone());
                                app.instructions_ui.confirm_delete = true;
                            }
                        }
                        cx.notify();
                    })
                });
                visual.run_until_parked();
            }
        }
    }

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let previous_focus = visual.update(|window, cx| {
        app.update(cx, |app, cx| {
            let focus = app.focus_handle();
            window.focus(&focus, cx);
            app.instructions_ui.open_detail(item.id.clone());
            app.instructions_ui.confirm_delete = true;
            cx.notify();
            focus
        })
    });
    visual.run_until_parked();
    let current_focus =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.focused(cx));
    let modal_focus = current_focus(visual);
    assert_ne!(modal_focus, Some(previous_focus.clone()));
    visual.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k cmd-shift-f"
    } else {
        "ctrl-k ctrl-shift-f"
    });
    visual.run_until_parked();
    visual.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.instructions_ui.confirm_delete);
        assert!(!app.palette.open);
        assert!(!app.sidebar_search_open);
    });

    visual.simulate_keystrokes("tab");
    let back_focus = current_focus(visual);
    assert_ne!(back_focus, modal_focus);
    visual.simulate_keystrokes("tab");
    let delete_focus = current_focus(visual);
    assert_ne!(delete_focus, back_focus);
    visual.simulate_keystrokes("tab");
    assert_eq!(
        current_focus(visual),
        back_focus,
        "Tab wraps within the modal"
    );
    visual.simulate_keystrokes("shift-tab");
    assert_eq!(current_focus(visual), delete_focus, "Shift+Tab also wraps");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("instruction-delete-backdrop").is_none());
    assert_eq!(current_focus(visual), Some(previous_focus));
    assert!(store.instruction(&item.id).is_ok());

    // The back button keeps the instruction, and accepting deletes it.
    for (button, deleted) in [
        ("instruction-delete-cancel", false),
        ("instruction-delete-confirm", true),
    ] {
        visual.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.instructions_ui.open_detail(item.id.clone());
                app.instructions_ui.confirm_delete = true;
                cx.notify();
            })
        });
        visual.run_until_parked();
        let bounds = visual.debug_bounds(button).expect(button);
        visual.simulate_click(bounds.center(), gpui_kit::Modifiers::none());
        visual.run_until_parked();
        assert!(visual.debug_bounds("instruction-delete-backdrop").is_none());
        assert_eq!(store.instruction(&item.id).is_err(), deleted);
    }
}
