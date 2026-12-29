use super::*;
use crate::i18n::Locale;
use crate::model::BudgetAction;
use crate::project::{self, CreateRequest, Workspace, tests::Scratch};
use crate::ui::Toasts;
use core::prelude::v1::test;

#[test]
fn labels_exist_for_every_variant() {
    for locale in Locale::ALL {
        let keys = BudgetAction::ALL
            .map(|a| format!("policies.budget_action.{}", a.key()))
            .into_iter()
            .chain(Escalation::ALL.map(|e| format!("policies.escalation.{}", e.key())))
            .chain(NetworkMode::ALL.map(|m| format!("network.{}", m.key())));
        for key in keys {
            assert_ne!(locale.text(&key), key);
        }
    }
}

#[test]
fn form_and_policy_convert_both_ways() {
    let policy = ToolPolicy {
        network_mode: NetworkMode::Allowlist,
        allowlist: vec!["api.example.com".into(), "*.example.com:443".into()],
        denied_paths: vec!["**/.env".into()],
        denied_commands: vec![],
        escalation_default: Escalation::AutoDeny,
        tools: vec![Tool {
            id: "t-1".into(),
            name: "Tests".into(),
            description: String::new(),
            command: "cargo test".into(),
            enabled: false,
            agent_ids: Vec::new(),
        }],
        codex_features: vec!["hooks".into()],
        inherit_env: vec!["JAVA_HOME".into()],
        git_hooks: true,
        git_signing: true,
        remote: "upstream".into(),
    };
    let mut form = PolicyForm::from_policy(&policy);
    assert_eq!(form.allowlist, "api.example.com\n*.example.com:443");
    assert_eq!(form.to_policy(), policy);

    form.denied_paths = "  a \n\n b  \n".into();
    form.denied_commands = "sudo *".into();
    let edited = form.to_policy();
    assert_eq!(edited.denied_paths, ["a", "b"]);
    assert_eq!(edited.denied_commands, ["sudo *"]);
    form.denied_paths = "\n**/.env  \n".into();
    form.denied_commands = String::new();
    assert_eq!(form.to_policy(), policy);
}

fn workspace(label: &str) -> (Scratch, Workspace) {
    let dir = Scratch::new(label);
    let ws = project::create(
        &dir.0,
        CreateRequest {
            name: "Demo".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    (dir, ws)
}

#[test]
fn save_writes_valid_drafts_and_keeps_invalid_ones_inline() {
    let (_dir, ws) = workspace("policies-save");
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &ws,
        app_store: None,
        locale: Locale::English,
        toasts: &mut toasts,
        root: std::path::Path::new(""),
        runner: None,
    };

    let saved = ws.store.budget().unwrap();
    let mut budget = Edit {
        draft: Budget {
            max_agent_runs: Some(3),
            ..saved.clone()
        },
        saved,
        error: None,
    };
    save_budget(&mut budget, &mut cx);
    assert_eq!(ws.store.budget().unwrap().max_agent_runs, Some(3));
    assert_eq!(budget.saved, budget.draft);
    budget.draft.warning_threshold_percent = 0;
    save_budget(&mut budget, &mut cx);
    assert_eq!(budget.error, Some("budget_invalid"));
    assert_eq!(ws.store.budget().unwrap().warning_threshold_percent, 80);

    let saved = ws.store.tool_policy().unwrap();
    let mut policy = Edit {
        draft: PolicyForm::from_policy(&saved),
        saved,
        error: None,
    };
    policy.draft.denied_paths = "a\na".into();
    save_policy(&mut policy, &mut cx);
    assert_eq!(policy.error, Some("policy_invalid"));
    policy.draft.denied_paths = "a".into();
    save_policy(&mut policy, &mut cx);
    assert_eq!(policy.error, None);
    assert_eq!(ws.store.tool_policy().unwrap().denied_paths, ["a"]);
}

#[test]
fn tools_are_saved_with_ids_and_a_bad_one_stays_inline() {
    let (_dir, ws) = workspace("policies-tools");
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &ws,
        app_store: None,
        locale: Locale::English,
        toasts: &mut toasts,
        root: std::path::Path::new(""),
        runner: None,
    };
    let saved = ws.store.tool_policy().unwrap();
    let mut edit = Edit {
        draft: PolicyForm::from_policy(&saved),
        saved,
        error: None,
    };
    let blank = |name: &str, command: &str| Tool {
        id: String::new(),
        name: name.into(),
        description: String::new(),
        command: command.into(),
        enabled: true,
        agent_ids: Vec::new(),
    };
    edit.draft.add_tool(blank(" Tests ", "pipe | me"));
    save_policy(&mut edit, &mut cx);
    assert_eq!(edit.error, Some("tool_command_invalid"));
    assert!(ws.store.tool_policy().unwrap().tools.is_empty());

    edit.draft.tools[0].command = "cargo test".into();
    save_policy(&mut edit, &mut cx);
    assert_eq!(edit.error, None);
    let tool = &edit.draft.tools[0];
    assert_eq!(tool.name, "Tests");
    assert!(!tool.id.is_empty());
    assert_eq!(edit.draft.to_policy(), edit.saved);
    assert_eq!(ws.store.tool_policy().unwrap().tools[0].id, tool.id);

    edit.draft.add_tool(blank("tests", "git status"));
    save_policy(&mut edit, &mut cx);
    assert_eq!(edit.error, Some("tool_name_taken"));
}

#[test]
fn tools_preserve_assigned_global_agent_ids_on_save() {
    let (_dir, ws) = workspace("policies-agent-ids");
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &ws,
        app_store: None,
        locale: Locale::English,
        toasts: &mut toasts,
        root: std::path::Path::new(""),
        runner: None,
    };
    let saved = ws.store.tool_policy().unwrap();
    let mut edit = Edit {
        draft: PolicyForm::from_policy(&saved),
        saved,
        error: None,
    };
    edit.draft.add_tool(Tool {
        id: String::new(),
        name: "Tests".into(),
        description: String::new(),
        command: "cargo test".into(),
        enabled: true,
        agent_ids: vec!["agent-1".into(), "agent-1".into(), "agent-2".into()],
    });
    save_policy(&mut edit, &mut cx);
    assert_eq!(edit.error, None);
    assert_eq!(
        ws.store.tool_policy().unwrap().tools[0].agent_ids,
        vec!["agent-1", "agent-2"]
    );
}

#[test]
fn reload_if_clean_drops_clean_snapshots_and_keeps_dirty_edits() {
    let (_dir, ws) = workspace("policies-reload-clean");
    let mut state = State::default();
    load(&mut state, &ws.store).unwrap();
    assert!(state.budget.is_some());
    assert!(state.policy.is_some());

    // Clean state reloads both budget and policy.
    state.reload_if_clean();
    assert!(state.budget.is_none());
    assert!(state.policy.is_none());

    // Dirty edits are preserved while clean ones reload.
    load(&mut state, &ws.store).unwrap();
    state.budget.as_mut().unwrap().draft.max_agent_runs = Some(99);
    state.reload_if_clean();
    assert!(state.budget.is_some());
    assert_eq!(
        state.budget.as_ref().unwrap().draft.max_agent_runs,
        Some(99)
    );
    assert!(state.policy.is_none());
}
