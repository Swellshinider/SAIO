use super::*;
use crate::model::AgentChange;
use crate::project::{
    self,
    tests::{Scratch, plain},
};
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
    input.permissions.tools = vec!["tests-1".into(), "lint-2".into()];
    input.permissions.writable_roots = vec!["C:/cache".into(), "/tmp/x".into()];
    input.permissions.git.pull_request = true;
    input.permissions.guarded_shell = true;
    input.permissions.load_user_config = true;
    input.limits.max_questions = 7;
    input.instruction_ids = vec!["instruction-assigned".into()];
    input.excluded_instruction_ids = vec!["instruction-global".into()];
    assert_eq!(Form::from_input(&input).to_input(), input);
}

#[test]
fn assigning_skill_clears_stale_exclusion_after_role_change() {
    let dir = Scratch::new("agent-skill-excl");
    let ws = project::create(&dir.0, plain("Proj")).unwrap();
    let mut form = Form::from_input(&sample());
    // Exclude a role-matched skill, then switch role and explicitly assign it.
    form.set_inherited_skill("sk-review", false);
    assert_eq!(form.excluded_skill_ids, vec!["sk-review"]);

    form.role = 0; // switch role away from reviewer
    form.set_assigned_skill("sk-review", true);
    assert_eq!(form.skill_ids, vec!["sk-review"]);
    assert!(form.excluded_skill_ids.is_empty());

    let saved = ws.store.create_agent(form.to_input()).unwrap();
    assert_eq!(saved.skill_ids, vec!["sk-review"]);
    assert!(saved.excluded_skill_ids.is_empty());
}

#[test]
fn tool_names_mark_a_disabled_tool_and_say_none_for_no_tool() {
    let tool = |id: &str, enabled| Tool {
        id: id.into(),
        name: id.to_uppercase(),
        description: String::new(),
        command: "git status".into(),
        enabled,
    };
    let tools = [tool("a", true), tool("b", false), tool("c", true)];
    let mut permissions = AgentPermissions::read_only();
    assert_eq!(tool_names(Locale::English, &permissions, &tools), "None");
    permissions.tools = vec!["a".into(), "b".into(), "zz".into()];
    assert_eq!(
        tool_names(Locale::English, &permissions, &tools),
        "A, B (disabled)"
    );
}

#[test]
fn custom_roles_use_the_text_field() {
    let mut input = sample();
    input.role = "security_auditor".into();
    let mut form = Form::from_input(&input);
    assert_eq!(form.role, STANDARD_ROLES.len());
    assert_eq!(form.custom_role, "security_auditor");
    form.custom_role = "  auditor ".into();
    assert_eq!(form.to_input().role, "auditor");
    form.role = 0;
    assert_eq!(form.to_input().role, STANDARD_ROLES[0]);
}

#[test]
fn lists_blanks_and_presets_are_cleaned() {
    let mut form = Form::from_input(&sample());
    form.fallbacks = " a \n\n b ".into();
    form.paths = "x/**\n  ".into();
    form.instructions = "  \n ".into();
    form.preset = "  ".into();
    let input = form.to_input();
    assert_eq!(input.model_policy.fallbacks, vec!["a", "b"]);
    assert_eq!(input.permissions.filesystem.allowed_paths, vec!["x/**"]);
    assert_eq!(input.instructions.custom, None);
    assert_eq!(input.instructions.preset, "reviewer");
}

#[test]
fn blank_input_prefers_an_enabled_provider() {
    let mut list = providers::catalog();
    assert_eq!(blank_input(&list).model_policy.provider, "claude-code");
    list[1].enabled = true;
    let blank = blank_input(&list);
    assert_eq!(blank.model_policy.provider, "codex");
    assert_eq!(blank.model_policy.model, "default");
    assert_eq!(blank_input(&[]).model_policy.provider, "");
}

#[test]
fn provider_change_updates_only_empty_or_suggested_models() {
    assert_eq!(
        form::model_after_provider_change("claude-code", "codex", "sonnet"),
        Some("default".into())
    );
    assert_eq!(
        form::model_after_provider_change("codex", "claude-code", ""),
        Some("opus".into())
    );
    assert_eq!(
        form::model_after_provider_change("claude-code", "antigravity", "  opus  "),
        Some("default".into())
    );
    // Custom operator model strings stay untouched.
    assert_eq!(
        form::model_after_provider_change("claude-code", "codex", "custom-model-v2"),
        None
    );
    assert_eq!(
        form::model_after_provider_change("codex", "codex", "default"),
        None
    );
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
    let keys = STANDARD_ROLES
        .iter()
        .map(|r| format!("agents.role.{r}"))
        .chain(
            [
                AgentChange::Created,
                AgentChange::Edited,
                AgentChange::Enabled,
                AgentChange::Disabled,
            ]
            .map(|c| format!("agents.change.{}", c.key())),
        )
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
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let original = ws.store.create_agent(sample()).unwrap();
    let mut input = AgentInput::from_profile(&original);
    input.name = copy_name(Locale::English, &original.name);
    assert_eq!(input.name, "Copy of Reviewer");
    let copy = ws
        .store
        .create_agent(Form::from_input(&input).to_input())
        .unwrap();
    assert_ne!(copy.id, original.id);
    assert_eq!(copy.version, 1);
    assert_eq!(ws.store.agents().unwrap().len(), 2);
}
