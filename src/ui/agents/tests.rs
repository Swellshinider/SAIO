use super::*;
use crate::app::BackendFactory;
use crate::model::{AgentChange, AgentInstructionInput, SkillActivation};
use crate::project::{Registry, ThemePreference, tests::Scratch};
use crate::run::fake::Scripted;
use crate::store::Store;
use crate::store::tests::agent_input;
use core::prelude::v1::test;
use gpui_kit::component::Root;
use std::sync::Arc;

fn sample() -> AgentInput {
    let mut input = agent_input("Reviewer", "reviewer");
    input.description = "Reads code".into();
    input.model_policy.fallbacks = vec!["opus".into(), "haiku".into()];
    input.instructions.custom = Some("Be terse.\nCite files.".into());
    input.permissions.filesystem.allowed_paths = vec!["src/**".into(), "docs/**".into()];
    input
}

#[test]
fn form_round_trips_the_input() {
    let mut input = sample();
    input.model_policy.effort = ReasoningEffort::High;
    input.permissions.writable_roots = vec!["C:/cache".into(), "/tmp/x".into()];
    input.permissions.git.pull_request = true;
    input.permissions.guarded_shell = true;
    input.permissions.load_user_config = true;
    input.limits.max_questions = Some(7);
    input.instruction_ids = vec!["instruction-assigned".into()];
    input.excluded_instruction_ids = vec!["instruction-global".into()];
    assert_eq!(Form::from_input(&input).to_input(), input);
}

#[test]
fn effort_adjusts_when_changing_provider_or_model() {
    let list = providers::catalog();
    // Default stays Default.
    assert_eq!(
        form::effort_after_model_change_in(&list, "claude-code", "opus", ReasoningEffort::Default),
        ReasoningEffort::Default
    );
    // Max on Claude maps to XHigh on Codex and Antigravity Neon.
    assert_eq!(
        form::effort_after_model_change_in(&list, "codex", "default", ReasoningEffort::Max),
        ReasoningEffort::XHigh
    );
    assert_eq!(
        form::effort_after_model_change_in(
            &list,
            "antigravity",
            "gemini-4-neon",
            ReasoningEffort::Max
        ),
        ReasoningEffort::XHigh
    );
    // Switching to Haiku or a local server resets effort to Default.
    assert_eq!(
        form::effort_after_model_change_in(&list, "claude-code", "haiku", ReasoningEffort::High),
        ReasoningEffort::Default
    );
    assert_eq!(
        form::effort_after_model_change_in(&list, "llama-cpp", "qwen3", ReasoningEffort::High),
        ReasoningEffort::Default
    );
}

#[test]
fn assigning_skill_clears_stale_exclusion_after_role_change() {
    let dir = Scratch::new("agent-skill-excl");
    let store = Store::open_app_empty(&dir.0.join("saio-app.db")).unwrap();
    let mut form = Form::from_input(&sample());
    // Exclude a role-matched skill, then switch role and explicitly assign it.
    form.set_inherited_skill("sk-review", false);
    assert_eq!(form.excluded_skill_ids, vec!["sk-review"]);

    form.role = "worker".into();
    form.set_assigned_skill("sk-review", true);
    assert_eq!(form.skill_ids, vec!["sk-review"]);
    assert!(form.excluded_skill_ids.is_empty());

    let saved = store.create_agent(form.to_input()).unwrap();
    assert_eq!(saved.skill_ids, vec!["sk-review"]);
    assert!(saved.excluded_skill_ids.is_empty());
}

#[test]
fn lists_and_blank_custom_instructions_are_cleaned() {
    let dir = Scratch::new("agents-clean");
    let store = Store::open_app_empty(&dir.0.join("saio-app.db")).unwrap();
    let mut form = Form::from_input(&sample());
    form.fallbacks = vec!["opus".into(), "sonnet".into()];
    form.paths = "x/**\n  ".into();
    form.instructions = "  \n ".into();
    let saved = store.create_agent(form.to_input()).unwrap();
    assert_eq!(saved.model_policy.fallbacks, vec!["opus"]);
    assert_eq!(saved.permissions.filesystem.allowed_paths, vec!["x/**"]);
    assert_eq!(saved.instructions.custom, None);
    assert_eq!(saved.instructions.preset, "reviewer");
}

#[test]
fn form_preserves_a_distinct_preset_as_custom_instructions() {
    let mut input = sample();
    input.instructions.preset = "Review for regressions.\nInspect the tests.".into();
    let mut form = Form::from_input(&input);
    assert_eq!(
        form.instructions,
        "Review for regressions.\nInspect the tests.\n\nBe terse.\nCite files."
    );
    form.role = "worker".into();
    let saved = form.to_input();
    assert_eq!(saved.instructions.preset, "worker");
    assert_eq!(Form::from_input(&saved).instructions, form.instructions);

    input.instructions.custom = None;
    assert_eq!(
        Form::from_input(&input).instructions,
        input.instructions.preset
    );
    input.instructions.preset = " REVIEWER ".into();
    assert!(Form::from_input(&input).instructions.is_empty());
    input.instructions.preset = " ".into();
    assert!(Form::from_input(&input).instructions.is_empty());
}

#[test]
fn output_schema_choices_round_trip_including_an_unknown_stored_value() {
    let store = crate::store::tests::memory();
    let original = store.create_agent(sample()).unwrap();
    let mut form = Form::from_input(&AgentInput::from_profile(&original));
    let mut options = OUTPUT_SCHEMAS.to_vec();
    options.push(&original.output_schema);
    assert_eq!(form.output_schema_options(), options);
    assert_eq!(form.to_input().output_schema, original.output_schema);

    for schema in options {
        form.schema = schema.to_owned();
        assert!(form.output_schema_options().contains(&schema));
        let saved = store.update_agent(&original.id, form.to_input()).unwrap();
        let reopened = Form::from_input(&AgentInput::from_profile(&saved));
        assert_eq!(reopened.schema, schema);
        assert_eq!(reopened.to_input().output_schema, schema);
        if OUTPUT_SCHEMAS.contains(&schema) {
            assert_eq!(reopened.output_schema_options(), OUTPUT_SCHEMAS);
        }
    }
}

#[test]
fn blank_input_prefers_an_enabled_provider_and_first_role() {
    let mut list = providers::catalog();
    let roles = vec![crate::model::AgentRole {
        id: "r1".into(),
        name: "Architect".into(),
        description: String::new(),
        updated_at: String::new(),
    }];
    assert_eq!(
        blank_input(&list, &roles).model_policy.provider,
        "claude-code"
    );
    assert_eq!(blank_input(&list, &roles).role, "Architect");
    list[1].enabled = true;
    let blank = blank_input(&list, &roles);
    assert_eq!(blank.model_policy.provider, "codex");
    assert_eq!(blank.model_policy.model, "default");
    assert_eq!(blank_input(&[], &[]).model_policy.provider, "");
    assert_eq!(blank_input(&[], &[]).role, "");
}

#[test]
fn provider_change_picks_first_catalog_model_and_clears_invalid_fallbacks() {
    assert_eq!(
        form::model_after_provider_change("claude-code", "codex"),
        Some("default".into())
    );
    assert_eq!(
        form::model_after_provider_change("codex", "claude-code"),
        Some("opus".into())
    );
    assert_eq!(
        form::model_after_provider_change("claude-code", "antigravity"),
        Some("gemini-4-neon".into())
    );
    assert_eq!(form::model_after_provider_change("codex", "codex"), None);
}

#[test]
fn helpers_format_dates_and_permissions() {
    assert_eq!(short_date("2026-11-26T14:05:12Z"), "2026-11-26 14:05");
    assert_eq!(short_date("2026-11-26"), "2026-11-26");
    assert_eq!(
        granted(&[(true, "Read"), (false, "Write"), (true, "Delete")], "-"),
        "Read, Delete"
    );
    assert_eq!(granted(&[(false, "Read")], "-"), "-");
    let list = providers::catalog();
    assert_eq!(provider_name(&list, "codex"), "Codex");
    assert_eq!(provider_name(&list, "gone"), "gone");
}

#[test]
fn enum_labels_are_translated() {
    let keys = [
        AgentChange::Created,
        AgentChange::Edited,
        AgentChange::Enabled,
        AgentChange::Disabled,
    ]
    .map(|c| format!("agents.change.{}", c.key()))
    .into_iter()
    .chain(SecretsMode::ALL.map(|m| format!("agents.secrets.{}", m.key())))
    .chain(NetworkMode::ALL.map(|m| format!("network.{}", m.key())));
    for key in keys {
        for locale in Locale::ALL {
            assert_ne!(locale.text(&key), key, "missing {key}");
        }
    }
}

#[test]
fn duplicate_is_saved_as_a_new_profile() {
    let dir = Scratch::new("agents-dup");
    let store = Store::open_app_empty(&dir.0.join("saio-app.db")).unwrap();
    let original = store.create_agent(sample()).unwrap();
    let mut input = AgentInput::from_profile(&original);
    input.name = copy_name(Locale::English, &original.name);
    assert_eq!(input.name, "Copy of Reviewer");
    let copy = store
        .create_agent(Form::from_input(&input).to_input())
        .unwrap();
    assert_ne!(copy.id, original.id);
    assert_eq!(copy.version, 1);
    assert_eq!(store.agents().unwrap().len(), 2);
}

#[test]
fn legacy_unknown_fallbacks_are_dropped_when_opening_form() {
    let dir = Scratch::new("agents-legacy-fb");
    let store = Store::open_app_empty(&dir.0.join("saio-app.db")).unwrap();
    let mut input = sample();
    input.model_policy.fallbacks = vec![
        "opus".into(),
        "legacy-removed-model".into(),
        "sonnet".into(), // same as primary model
    ];
    let form = Form::from_input(&input);
    assert_eq!(form.fallbacks, vec!["opus"]);
    let saved = store.create_agent(form.to_input()).unwrap();
    assert_eq!(saved.model_policy.fallbacks, vec!["opus"]);
}

#[gpui_kit::test]
fn editor_accepts_a_typed_zero_question_limit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("agent-zero-questions");
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let fake = Scripted::shared();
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
    let (_, visual) = cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));
    visual.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_agents_hub(AgentsHubTab::Agents, cx);
            let mut input = sample();
            input.limits.max_questions = None;
            app.agents_ui.form = Form::from_input(&input);
            app.agents_ui.view = View::Form(None);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let inputs = app.read(cx).agents_ui.inputs.as_ref().unwrap();
        let field = inputs.max_questions.clone();
        assert_eq!(field.read(cx).presentation().placeholder(), "No limit");
        field.update(cx, |state, cx| state.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    visual.simulate_input("0");
    app.read_with(visual, |app, _| {
        assert_eq!(app.agents_ui.form.to_input().limits.max_questions, Some(0));
    });
    visual.update(|window, cx| {
        window.remove_window();
        app.update(cx, |app, _| app.app_store = None);
    });
}

#[gpui_kit::test]
fn detail_renders_profile_sections_in_order(cx: &mut TestAppContext) {
    assert_profile_layout(cx, false);
}

#[gpui_kit::test]
fn editor_renders_profile_sections_in_order(cx: &mut TestAppContext) {
    assert_profile_layout(cx, true);
}

fn assert_profile_layout(cx: &mut TestAppContext, editing: bool) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("agent-profile-layout");
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let store = Store::open_app(&app_db).unwrap();
    let mut input = sample();
    input.name = "Layout reviewer".into();
    input.output_schema = report::PLAN.into();
    let agent = store.create_agent(input).unwrap();
    store
        .create_instruction(AgentInstructionInput {
            name: "Layout instruction".into(),
            description: String::new(),
            content: "Cite the lines that support each finding.".into(),
            activation: SkillActivation::Global,
            priority: 0,
        })
        .unwrap();
    let fake = Scripted::shared();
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
    let (_, visual) = cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));
    visual.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_agents_hub(AgentsHubTab::Agents, cx);
            app.agents_ui.view = if editing {
                app.agents_ui.form = Form::from_input(&AgentInput::from_profile(&agent));
                View::Form(Some(agent.id.clone()))
            } else {
                View::Detail(agent.id.clone())
            };
            cx.notify();
        });
    });

    for (width, wide) in [(1_500.0, true), (800.0, false)] {
        visual.simulate_resize(size(gpui_kit::px(width), gpui_kit::px(2_500.0)));
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = |visual: &mut VisualTestContext, selector| {
            visual.debug_bounds(selector).expect(selector)
        };
        let identity = bounds(visual, "agent-identity");
        let model = bounds(visual, "agent-model-policy");
        if wide {
            assert_eq!(identity.top(), model.top());
            assert_eq!(identity.bottom(), model.bottom());
            assert!(identity.right() < model.left());
        } else {
            assert!(identity.bottom() < model.top());
        }

        let permissions = bounds(visual, "agent-permissions");
        let custom = bounds(visual, "agent-custom-instructions");
        let instructions = bounds(visual, "agent-instructions");
        let skills = bounds(visual, "agent-global-skills");
        let schema = bounds(visual, "agent-output-schema");
        for pair in [model, permissions, custom, instructions, skills, schema].windows(2) {
            assert!(pair[0].bottom() < pair[1].top(), "{pair:?}");
        }
        for section in [custom, instructions, skills, schema] {
            assert_eq!(section.left(), permissions.left());
            assert_eq!(section.right(), permissions.right());
        }

        let skills_heading = bounds(visual, "agent-global-skills-heading");
        let manage_skills = bounds(visual, "agent-manage-skills");
        assert!(skills_heading.right() < manage_skills.left());
        assert!((skills_heading.center().y - manage_skills.center().y).abs() <= gpui_kit::px(1.0));

        let schema_value = bounds(visual, "agent-schema-value");
        let schema_content = bounds(visual, "agent-schema-content");
        assert!(schema_value.bottom() < schema_content.top());
        assert!(schema_content.size.height > schema_value.size.height);

        for (section, child) in [
            (permissions, "agent-limits"),
            (instructions, "agent-prompt-counter"),
            (schema, "agent-schema-help"),
        ] {
            let child = bounds(visual, child);
            assert!(section.top() < child.top() && child.bottom() < section.bottom());
        }

        // The narrow layout puts the schema card below the window, so only the wide one is clickable.
        if wide {
            assert!(visual.debug_bounds("agent-schema-help-text").is_none());
            let help = bounds(visual, "agent-schema-help");
            visual.simulate_click(help.center(), gpui_kit::Modifiers::none());
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            assert!(visual.debug_bounds("agent-schema-help-text").is_some());
            visual.simulate_click(
                gpui_kit::point(gpui_kit::px(2.0), gpui_kit::px(2.0)),
                gpui_kit::Modifiers::none(),
            );
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            assert!(visual.debug_bounds("agent-schema-help-text").is_none());
        }

        let bar = bounds(visual, "agent-prompt-counter-bar");
        visual.update(|window, _| {
            // Rounded tracks paint several quads at the same bounds. A second track has a different position.
            let bar = bar.scale(window.scale_factor());
            let quads = window.painted_quads();
            let track = quads.iter().find(|quad| quad.bounds == bar).unwrap();
            assert!(
                quads
                    .iter()
                    .filter(|quad| {
                        quad.bounds.size == track.bounds.size
                            && quad.bounds.left() == track.bounds.left()
                            && quad.background == track.background
                    })
                    .all(|quad| quad.bounds == bar),
                "the total token counter appears more than once"
            );
        });
    }

    for name in ["", "UnknownReport.v1"] {
        let mut input = AgentInput::from_profile(&agent);
        input.output_schema = name.into();
        if !editing {
            store.update_agent(&agent.id, input.clone()).unwrap();
        }
        visual.update(|_, cx| {
            app.update(cx, |app, cx| {
                if editing {
                    app.agents_ui.form = Form::from_input(&input);
                }
                cx.notify();
            });
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds("agent-schema-value").is_some());
        assert!(
            visual.debug_bounds("agent-schema-content").is_none(),
            "{name:?}"
        );
    }

    visual.update(|window, cx| {
        window.remove_window();
        app.update(cx, |app, _| app.app_store = None);
    });
}

#[gpui_kit::test]
fn detail_delete_requires_confirmation_and_removes_agent(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let dir = Scratch::new("agent-delete-modal");
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let store = Store::open_app(&app_db).unwrap();
    let mut input = sample();
    input.name = "Disposable Agent".into();
    input.model_policy.effort = ReasoningEffort::High;
    let agent = store.create_agent(input).unwrap();
    let fake = Scripted::shared();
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
    let (_, visual) = cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));
    visual.simulate_resize(size(gpui_kit::px(1_400.0), gpui_kit::px(900.0)));
    visual.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_agents_hub(AgentsHubTab::Agents, cx);
            app.agents_ui.view = View::Detail(agent.id.clone());
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    // Clicking the delete button opens the confirmation modal.
    let del_btn = visual.debug_bounds("agent-delete").expect("agent-delete");
    visual.simulate_click(del_btn.center(), gpui_kit::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("agent-delete-confirm").is_some());

    // Cancelling leaves the agent intact.
    let cancel_btn = visual
        .debug_bounds("agent-delete-cancel")
        .expect("agent-delete-cancel");
    visual.simulate_click(cancel_btn.center(), gpui_kit::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("agent-delete-confirm").is_none());
    assert!(store.agent(&agent.id).is_ok());

    // Re-open modal and confirm deletion.
    let del_btn = visual.debug_bounds("agent-delete").expect("agent-delete");
    visual.simulate_click(del_btn.center(), gpui_kit::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let confirm_btn = visual
        .debug_bounds("agent-delete-confirm")
        .expect("agent-delete-confirm");
    visual.simulate_click(confirm_btn.center(), gpui_kit::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));

    assert_eq!(store.agent(&agent.id), Err(Error::NotFound));
    app.read_with(visual, |app, _| {
        assert!(matches!(app.agents_ui.view, View::List));
        assert!(app.agents_ui.confirm_delete.is_none());
    });

    visual.update(|window, cx| {
        window.remove_window();
        app.update(cx, |app, _| app.app_store = None);
    });
}
