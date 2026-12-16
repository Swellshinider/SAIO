use super::*;
use crate::model::AgentChange;
use crate::project::tests::Scratch;
use crate::store::Store;
use crate::store::tests::agent_input;
use core::prelude::v1::test;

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
        Some("default".into())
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
