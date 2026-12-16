use super::*;
use crate::app::{AgentsHubTab, BackendFactory, GlobalView, SaioApp};
use crate::project::{Registry, ThemePreference, tests::Scratch};
use crate::run::fake::{Scripted, ready_app_db_at};
use core::prelude::v1::test;
use gpui_kit::TestAppContext;
use gpui_kit::component::Root;
use std::sync::Arc;

#[gpui_kit::test]
fn skills_screen_renders_all_views_across_locales_and_themes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let dir = Scratch::new("ui-skills");
    let app_db = ready_app_db_at(&dir.0);
    let store = crate::store::Store::open_app(&app_db).unwrap();
    let created = store
        .create_skill(
            SkillInput {
                name: "Clean Code".into(),
                description: "Keep diffs small.".into(),
                category: "Engineering".into(),
                tags: vec!["clean".into()],
                content: "## Rules\n- Keep patches minimal.".into(),
                activation: SkillActivation::Global,
                priority: 10,
            },
            SkillChange::Created,
        )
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
            app_db.clone(),
            cx,
        )
    });
    let (_window, visual_cx) = cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));

    for loc in Locale::ALL {
        for pref in [ThemePreference::Dark, ThemePreference::Light] {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_locale(loc);
                    app.set_theme(pref, Some(window), cx);
                    app.open_skills(cx);
                    app.skills_ui.open_list();
                });
            });
            visual_cx.run_until_parked();
            assert_eq!(
                visual_cx.update(|_, cx| app.read(cx).global_view),
                GlobalView::AgentsHub
            );
            assert_eq!(
                visual_cx.update(|_, cx| app.read(cx).agents_hub_tab),
                AgentsHubTab::Skills
            );

            // Exercise Detail, Form, Templates, and Import views.
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.skills_ui.open_detail(created.id.clone());
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();

            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let roles = app.roles().unwrap_or_default();
                    app.skills_ui.open_edit(&created, &roles);
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();

            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.skills_ui.open_templates();
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();

            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.skills_ui.open_import();
                    app.skills_ui.set_imported_file(
                        Some("demo".into()),
                        "# Demo Skill\n\nFollow the demo instructions.".into(),
                    );
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
        }
    }
}

#[test]
fn skill_form_splits_unknown_or_deleted_roles_into_custom_roles() {
    let known = vec![crate::model::AgentRole {
        id: "r-worker".into(),
        name: "Worker".into(),
        description: String::new(),
        updated_at: String::new(),
    }];
    let skill = Skill {
        id: "sk-1".into(),
        name: "Focused".into(),
        description: String::new(),
        category: String::new(),
        tags: vec![],
        content: "Stay focused.".into(),
        activation: SkillActivation::ByRole {
            roles: vec!["worker".into(), "LegacyAuditor".into()],
        },
        enabled: true,
        priority: 0,
        version: 1,
        created_at: String::new(),
        updated_at: String::new(),
        versions: vec![],
    };
    let mut form = Form::from_skill(&skill, &known);
    assert_eq!(form.selected_roles, vec!["Worker"]);
    assert_eq!(form.custom_roles, "LegacyAuditor");

    // Removing the custom role from the editable field removes it from the saved activation.
    form.custom_roles.clear();
    assert_eq!(
        form.to_input().activation,
        SkillActivation::ByRole {
            roles: vec!["Worker".into()]
        }
    );
}
