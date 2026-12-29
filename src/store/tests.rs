use std::collections::BTreeMap;

use super::*;

mod bindings;
mod roles;
mod threads;

pub fn memory() -> Store {
    let conn = Connection::open_in_memory().unwrap();
    let store = Store { conn };
    store.migrate().unwrap();
    store.ensure_providers().unwrap();
    store
}

pub fn task_input(title: &str) -> TaskInput {
    TaskInput {
        title: title.into(),
        description: String::new(),
        acceptance_criteria: vec![],
        priority: Priority::Medium,
        labels: vec![],
    }
}

pub fn agent_input(name: &str, role: &str) -> AgentInput {
    AgentInput {
        name: name.into(),
        description: String::new(),
        role: role.into(),
        model_policy: ModelPolicy {
            provider: "claude-code".into(),
            model: "sonnet".into(),
            effort: ReasoningEffort::Default,
            fallbacks: vec![],
        },
        instructions: Instructions {
            preset: role.into(),
            custom: None,
        },
        permissions: AgentPermissions::read_only(),
        limits: AgentLimits::default(),
        output_schema: "ManagerAnalysis.v1".into(),
        skill_ids: Vec::new(),
        excluded_skill_ids: Vec::new(),
        instruction_ids: Vec::new(),
        excluded_instruction_ids: Vec::new(),
    }
}

/// `put` replaces on conflict, so an id has to be wide enough never to repeat.
#[test]
fn ids_carry_64_random_bits() {
    let id = memory().new_id("ev").unwrap();
    assert_eq!(id.len(), "ev-".len() + 16, "{id}");
}

#[test]
fn tasks_are_created_trimmed_listed_in_order_and_moved() {
    let store = memory();
    let mut input = task_input("  First  ");
    input.labels = vec![" a ".into(), "".into()];
    let first = store.create_task(input).unwrap();
    let second = store.create_task(task_input("Second")).unwrap();
    assert_eq!(first.title, "First");
    assert_eq!(first.labels, vec!["a"]);
    assert_eq!(first.status, TaskStatus::Open);

    store.set_task_status(&first.id, TaskStatus::Done).unwrap();
    let tasks = store.tasks().unwrap();
    assert_eq!(
        tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
        vec![first.id.clone(), second.id]
    );
    assert_eq!(tasks[0].status, TaskStatus::Done);

    assert_eq!(
        store.create_task(task_input("  ")).unwrap_err(),
        Error::Validation("title_required")
    );
    store.delete_task(&first.id).unwrap();
    assert_eq!(store.delete_task(&first.id).unwrap_err(), Error::NotFound);
}

#[test]
fn saving_an_agent_creates_a_version_only_when_something_changed() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Code Reviewer", "reviewer"))
        .unwrap();
    assert!(agent.id.starts_with("code-reviewer-"));
    assert_eq!((agent.version, agent.versions.len()), (1, 1));

    let same = store
        .update_agent(&agent.id, AgentInput::from_profile(&agent))
        .unwrap();
    assert_eq!(same.version, 1);

    let mut edit = AgentInput::from_profile(&agent);
    edit.description = "Reads diffs".into();
    let edited = store.update_agent(&agent.id, edit).unwrap();
    assert_eq!(
        (edited.version, edited.versions.last().unwrap().change),
        (2, AgentChange::Edited)
    );

    let disabled = store.set_agent_enabled(&agent.id, false).unwrap();
    assert_eq!(
        (disabled.version, disabled.versions.last().unwrap().change),
        (3, AgentChange::Disabled)
    );
    assert_eq!(
        store.set_agent_enabled(&agent.id, false).unwrap().version,
        3
    );
}

#[test]
fn agent_input_is_validated() {
    let store = memory();
    assert_eq!(
        store.create_agent(agent_input(" ", "worker")).unwrap_err(),
        Error::Validation("name_required")
    );
    assert_eq!(
        store.create_agent(agent_input("A", "")).unwrap_err(),
        Error::Validation("role_required")
    );
}

#[test]
fn agent_limits_allow_zero_questions_and_require_positive_execution_limits() {
    let store = memory();
    let mut input = agent_input("A", "worker");
    input.limits = AgentLimits {
        max_turns: None,
        max_runtime_seconds: None,
        max_tool_calls: None,
        max_instances: 1,
        max_questions: None,
    };
    let profile = store.create_agent(input.clone()).unwrap();
    assert_eq!(store.agent(&profile.id).unwrap().limits, input.limits);
    for limits in [
        AgentLimits {
            max_turns: Some(0),
            ..input.limits.clone()
        },
        AgentLimits {
            max_runtime_seconds: Some(0),
            ..input.limits.clone()
        },
        AgentLimits {
            max_tool_calls: Some(0),
            ..input.limits.clone()
        },
        AgentLimits {
            max_instances: 0,
            ..input.limits.clone()
        },
    ] {
        let mut invalid = input.clone();
        invalid.limits = limits;
        assert_eq!(
            store.update_agent(&profile.id, invalid).unwrap_err(),
            Error::Validation("limits_invalid")
        );
    }
    input.limits.max_questions = Some(0);
    store.update_agent(&profile.id, input.clone()).unwrap();
    let saved = store.agent(&profile.id).unwrap();
    assert_eq!(saved.limits, input.limits);
    store
        .update_agent(&profile.id, AgentInput::from_profile(&saved))
        .unwrap();
}

#[test]
fn stored_numeric_agent_limits_and_node_timeouts_round_trip() {
    use serde_json::{from_value, json, to_value};

    let mut limits = json!({
        "max_turns": 150,
        "max_runtime_seconds": 1800,
        "max_tool_calls": 200,
        "max_instances": 1,
        "max_questions": 3
    });
    let loaded: AgentLimits = from_value(limits.clone()).unwrap();
    assert_eq!(
        loaded,
        AgentLimits {
            max_turns: Some(150),
            max_runtime_seconds: Some(1800),
            max_tool_calls: Some(200),
            ..AgentLimits::default()
        }
    );
    assert_eq!(to_value(loaded).unwrap(), limits);
    limits.as_object_mut().unwrap().remove("max_questions");
    let loaded: AgentLimits = from_value(limits).unwrap();
    assert_eq!(loaded.max_questions, Some(3));

    let node = FlowNode::new("step", NodeKind::Agent);
    let mut stored = to_value(&node).unwrap();
    for value in [Some(1800), Some(0), None] {
        stored["timeout_seconds"] = json!(value);
        let loaded: FlowNode = from_value(stored.clone()).unwrap();
        assert_eq!(loaded.timeout_seconds, value);
        assert_eq!(to_value(loaded).unwrap(), stored);
    }
}

#[test]
fn nothing_is_limited_by_default() {
    let limits = AgentLimits::default();
    assert_eq!(
        (
            limits.max_turns,
            limits.max_runtime_seconds,
            limits.max_tool_calls
        ),
        (None, None, None)
    );
    let budget = Budget::default();
    assert_eq!(
        (
            budget.max_cost_per_task,
            budget.max_agent_runs,
            budget.max_total_tokens,
            budget.max_runtime_minutes
        ),
        (None, None, None, None)
    );
    let node = FlowNode::new("step", NodeKind::Agent);
    assert_eq!(node.timeout_seconds, None);
    assert_eq!(node.config.ci_timeout_minutes, None);
    assert_eq!(FlowSettings::default().budget_usd, None);
    memory().save_budget(&budget).unwrap();

    let thread = ThreadBudget::default();
    let usage = ThreadUsage {
        turns: u32::MAX,
        total_tokens: u64::MAX,
        runtime_seconds: u64::MAX,
        cost_usd: Some(f64::MAX),
        ..ThreadUsage::default()
    };
    assert_eq!(thread.hard_exceeded(&usage), None);
    assert_eq!(thread.warning_dimension(&usage), None);
    let mut extended = thread.clone();
    extended.extend(BudgetDimension::Turns, 5, &usage);
    assert_eq!(extended.max_turns, None);
}

#[test]
fn stored_numeric_budgets_load_unchanged_and_no_ci_timeout_means_thirty_minutes() {
    use serde_json::{from_value, json, to_value};

    let mut budget = to_value(Budget::default()).unwrap();
    budget["max_cost_per_task"] = json!(10.0);
    budget["max_agent_runs"] = json!(10);
    budget["max_total_tokens"] = json!(500_000);
    budget["max_runtime_minutes"] = json!(60);
    let loaded: Budget = from_value(budget.clone()).unwrap();
    assert_eq!(loaded.max_cost_per_task, Some(10.0));
    assert_eq!(loaded.max_agent_runs, Some(10));
    assert_eq!(loaded.max_total_tokens, Some(500_000));
    assert_eq!(loaded.max_runtime_minutes, Some(60));
    assert_eq!(to_value(loaded).unwrap(), budget);

    let mut settings = to_value(FlowSettings::default()).unwrap();
    settings["budget_usd"] = json!(25.0);
    let loaded: FlowSettings = from_value(settings).unwrap();
    assert_eq!(loaded.budget_usd, Some(25.0));

    let mut config = to_value(NodeConfig::default()).unwrap();
    let loaded: NodeConfig = from_value(config.clone()).unwrap();
    assert_eq!(loaded.ci_timeout_minutes, None, "an explicit null stays");
    config.as_object_mut().unwrap().remove("ci_timeout_minutes");
    let loaded: NodeConfig = from_value(config).unwrap();
    assert_eq!(loaded.ci_timeout_minutes, Some(30));
}

#[test]
fn a_layout_is_saved_without_a_new_version() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Manager", "manager"))
        .unwrap();
    let mut node = FlowNode::new("manager", NodeKind::Agent);
    node.profile_id = Some(agent.id.clone());
    let input = FlowInput {
        name: "Flow".into(),
        description: String::new(),
        nodes: vec![node],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    };
    let created = store.create_flow(input.clone()).unwrap();
    assert!(created.layout.is_empty());

    let layout = BTreeMap::from([
        ("manager".to_owned(), [10.0, 20.0]),
        ("ghost".to_owned(), [1.0, 1.0]),
    ]);
    let saved = store.save_flow_layout(&created.id, &layout).unwrap();
    assert_eq!(saved.version, 1);
    assert_eq!(saved.layout.len(), 1, "unknown nodes are dropped");
    let bad = BTreeMap::from([("manager".to_owned(), [f32::NAN, 0.0])]);
    assert!(
        store
            .save_flow_layout(&created.id, &bad)
            .unwrap()
            .layout
            .is_empty()
    );

    let far = BTreeMap::from([("manager".to_owned(), [1e38, -1e38])]);
    assert_eq!(
        store.save_flow_layout(&created.id, &far).unwrap().layout["manager"],
        [LAYOUT_LIMIT, -LAYOUT_LIMIT]
    );

    store.save_flow_layout(&created.id, &layout).unwrap();
    let again = store.save_flow(&created.id, input).unwrap();
    assert_eq!(again.version, 1, "the same flow is not a new version");
    assert_eq!(
        store.flow(&created.id).unwrap().layout["manager"],
        [10.0, 20.0]
    );

    // A record from before layouts has no `layout` key.
    let mut json = serde_json::to_value(&created).unwrap();
    assert!(json.as_object_mut().unwrap().remove("layout").is_none());
    let old: WorkflowDefinition = serde_json::from_value(json).unwrap();
    assert!(old.layout.is_empty());
}

#[test]
fn a_deleted_flow_is_gone_and_deleting_it_twice_is_not_found() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Manager", "manager"))
        .unwrap();
    let mut node = FlowNode::new("manager", NodeKind::Agent);
    node.profile_id = Some(agent.id.clone());
    let created = store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![node],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    store.delete_flow(&created.id).unwrap();
    assert!(store.flows().unwrap().is_empty());
    assert_eq!(store.delete_flow(&created.id), Err(Error::NotFound));
}

#[test]
fn flows_are_validated_and_versioned() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Manager", "manager"))
        .unwrap();
    let mut node = FlowNode::new("manager", NodeKind::Agent);
    node.profile_id = Some(agent.id.clone());
    let input = FlowInput {
        name: "Flow".into(),
        description: String::new(),
        nodes: vec![node],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    };
    let created = store.create_flow(input.clone()).unwrap();
    assert!(created.id.starts_with("wf-flow-"));
    assert_eq!(
        store.save_flow(&created.id, input.clone()).unwrap().version,
        1
    );

    let mut edit = input.clone();
    edit.description = "changed".into();
    assert_eq!(store.save_flow(&created.id, edit).unwrap().version, 2);

    let mut ghost = input;
    ghost.nodes[0].profile_id = Some("ghost".into());
    assert_eq!(
        store.create_flow(ghost).unwrap_err(),
        Error::Validation("flow_invalid")
    );
    assert_eq!(store.flows().unwrap().len(), 1);
}

#[test]
fn only_the_app_database_is_seeded_with_providers() {
    let dir = crate::project::tests::Scratch::new("app-db");
    let project = Store::open(&dir.0.join("project.db")).unwrap();
    assert!(project.providers().unwrap().is_empty());

    let path = dir.0.join("nested").join("saio.db");
    let app = Store::open_app(&path).unwrap();
    assert_eq!(app.providers().unwrap().len(), providers::catalog().len());
    app.set_provider_enabled("codex", true).unwrap();
    drop(app);
    let again = Store::open_app(&path).unwrap();
    assert!(again.provider("codex").unwrap().enabled);
}

#[test]
fn an_empty_app_database_path_is_refused() {
    assert_eq!(
        Store::open_app(Path::new("")).err(),
        Some(Error::Validation("app_db_unavailable"))
    );
}

#[test]
fn providers_are_seeded_once_and_checks_are_recorded() {
    let store = memory();
    let providers = store.providers().unwrap();
    assert_eq!(providers.len(), providers::catalog().len());
    assert!(providers.iter().all(|p| !p.enabled
        && p.status == ProviderStatus::Configured
        && p.last_checked_at.is_none()));

    store.set_provider_enabled("claude-code", true).unwrap();
    store.ensure_providers().unwrap();
    assert!(
        store.provider("claude-code").unwrap().enabled,
        "seeding must not reset a provider"
    );

    let checked = store
        .record_check(
            "claude-code",
            ProviderStatus::Available,
            Some("1.2.3".into()),
            Vec::new(),
        )
        .unwrap();
    assert_eq!(checked.version.as_deref(), Some("1.2.3"));
    assert!(checked.last_checked_at.is_some());
}

#[test]
fn legacy_api_providers_are_purged_on_open_app() {
    let dir = crate::project::tests::Scratch::new("app-db-api-purge");
    let path = dir.0.join("saio.db");
    {
        let app = Store::open_app(&path).unwrap();
        for (id, name) in [("anthropic", "Anthropic API"), ("openai", "OpenAI API")] {
            app.put(
                "providers",
                id,
                &Provider {
                    id: id.into(),
                    name: name.into(),
                    kind: ProviderKind::Api,
                    enabled: true,
                    status: ProviderStatus::Configured,
                    last_checked_at: None,
                    version: None,
                    usage: None,
                    endpoint: None,
                    models: Vec::new(),
                    model_catalog: Vec::new(),
                },
            )
            .unwrap();
        }
    }

    let reopened = Store::open_app(&path).unwrap();
    let list = reopened.providers().unwrap();
    assert_eq!(list.len(), 5);
    assert!(list.iter().all(|p| p.kind != ProviderKind::Api));
    assert!(reopened.provider("anthropic").is_err());
    assert!(reopened.provider("openai").is_err());
}

#[test]
fn settings_default_then_validate() {
    let store = memory();
    assert_eq!(store.budget().unwrap(), Budget::default());
    assert_eq!(store.tool_policy().unwrap(), ToolPolicy::default());

    let mut budget = Budget {
        max_cost_per_task: Some(25.0),
        ..Budget::default()
    };
    store.save_budget(&budget).unwrap();
    assert_eq!(store.budget().unwrap().max_cost_per_task, Some(25.0));
    for bad in [
        Budget {
            warning_threshold_percent: 101,
            ..budget.clone()
        },
        Budget {
            max_concurrency: 0,
            ..budget.clone()
        },
        Budget {
            max_plan_items: 0,
            ..budget.clone()
        },
    ] {
        assert_eq!(
            store.save_budget(&bad).unwrap_err(),
            Error::Validation("budget_invalid")
        );
    }
    budget.max_concurrency = 1;
    budget.max_plan_items = 256;
    store.save_budget(&budget).unwrap();

    let mut policy = ToolPolicy {
        allowlist: vec!["api.example.com".into(), "*.example.org:8443".into()],
        ..ToolPolicy::default()
    };
    store.save_tool_policy(&policy).unwrap();
    for bad in [
        "https://example.com",
        "localhost",
        "-a.example.com",
        "a.example.com:",
        "a b.example.com",
    ] {
        policy.allowlist = vec![bad.into()];
        assert_eq!(
            store.save_tool_policy(&policy).unwrap_err(),
            Error::Validation("policy_invalid"),
            "{bad}"
        );
    }
    policy.allowlist = vec!["a.example.com".into(), "a.example.com".into()];
    assert!(
        store.save_tool_policy(&policy).is_err(),
        "duplicates are rejected"
    );
}

#[test]
fn policy_checks_env_names_codex_features_and_remote() {
    let store = memory();
    let good = ToolPolicy {
        inherit_env: vec!["JAVA_HOME".into(), "_X1".into()],
        codex_features: vec!["hooks".into(), "image_generation2".into()],
        remote: "my-fork.v2_x".into(),
        ..ToolPolicy::default()
    };
    store.save_tool_policy(&good).unwrap();
    assert_eq!(store.tool_policy().unwrap().remote, "my-fork.v2_x");

    for env in ["1ABC", "A-B", "A B", "PATH=x"] {
        let bad = ToolPolicy {
            inherit_env: vec![env.into()],
            ..good.clone()
        };
        let err = store.save_tool_policy(&bad).unwrap_err();
        assert_eq!(err, Error::Validation("policy_invalid"), "{env}");
    }
    for feature in ["Hooks", "multi-agent", "a b"] {
        let bad = ToolPolicy {
            codex_features: vec![feature.into()],
            ..good.clone()
        };
        let err = store.save_tool_policy(&bad).unwrap_err();
        assert_eq!(err, Error::Validation("policy_invalid"), "{feature}");
    }
    for remote in ["", "-u", ".hidden", "a/b", "a b", "o:x"] {
        let bad = ToolPolicy {
            remote: remote.into(),
            ..good.clone()
        };
        let err = store.save_tool_policy(&bad).unwrap_err();
        assert_eq!(err, Error::Validation("remote_invalid"), "{remote}");
    }
}

fn tool(name: &str, command: &str) -> Tool {
    Tool {
        id: String::new(),
        name: name.into(),
        description: String::new(),
        command: command.into(),
        enabled: true,
        agent_ids: Vec::new(),
    }
}

fn with_tools(tools: Vec<Tool>) -> ToolPolicy {
    ToolPolicy {
        tools,
        ..ToolPolicy::default()
    }
}

#[test]
fn tools_are_validated_and_given_ids_on_save() {
    let store = memory();
    let saved = store
        .save_tool_policy(&with_tools(vec![
            tool("  Run tests  ", " cargo test "),
            tool("Status", "git status"),
        ]))
        .unwrap();
    assert_eq!(saved.tools[0].name, "Run tests");
    assert_eq!(saved.tools[0].command, "cargo test");
    assert!(saved.tools[0].id.starts_with("run-tests-"));
    assert_ne!(saved.tools[0].id, saved.tools[1].id);
    assert_eq!(store.tool_policy().unwrap(), saved);
    // Saving again keeps the ids.
    assert_eq!(store.save_tool_policy(&saved).unwrap(), saved);

    let code = |tools: Vec<Tool>| match store.save_tool_policy(&with_tools(tools)) {
        Err(Error::Validation(code)) => code,
        other => panic!("{other:?}"),
    };
    assert_eq!(code(vec![tool("  ", "ls")]), "tool_name_required");
    assert_eq!(
        code(vec![tool(&"n".repeat(121), "ls")]),
        "tool_name_required"
    );
    assert_eq!(
        code(vec![tool("A", "ls"), tool("a", "pwd")]),
        "tool_name_taken"
    );
    let long = format!("echo {}", "x".repeat(200));
    for bad in [
        "",
        "  ",
        &long,
        "ls | wc",
        "ls; pwd",
        "a && b",
        "echo $HOME",
        "echo `x`",
        "x > y",
        "x < y",
        "ls *",
        "(ls)",
        "echo 'x'",
        "echo \"x\"",
        "a\\b",
        "a\nb",
        "a\tb",
        "ls ?",
        "ls [a]",
        "ls {a}",
        "ls ~",
        "ls !",
        "ls #",
        "a\u{200b}b",
        "a\u{202e}b",
        "a\u{a0}b",
        "caf\u{e9}",
    ] {
        assert_eq!(
            code(vec![tool("T", bad)]),
            "tool_command_invalid",
            "{bad:?}"
        );
    }
    // Nothing was saved by the refusals.
    assert_eq!(store.tool_policy().unwrap(), saved);
    // The allowed punctuation is accepted, and runs of spaces become one.
    let more = store
        .save_tool_policy(&with_tools(vec![tool(
            "Odd",
            "run  --a=b,c  ./x/y:z+w@v%u_t-s",
        )]))
        .unwrap();
    assert_eq!(more.tools[0].command, "run --a=b,c ./x/y:z+w@v%u_t-s");
}

#[test]
fn a_tool_never_matches_a_denied_command() {
    let store = memory();
    assert_eq!(
        store
            .save_tool_policy(&with_tools(vec![tool("Sudo", "sudo ls")]))
            .unwrap_err(),
        Error::Validation("tool_command_denied")
    );
    // The matcher reads the command as the policy does, so a variant does not get past it.
    for variant in [
        "SUDO ls",
        "sudo   ls",
        "/usr/bin/sudo ls",
        "env sudo ls",
        "Sudo.exe ls",
    ] {
        assert_eq!(
            store
                .save_tool_policy(&with_tools(vec![tool("V", variant)]))
                .unwrap_err(),
            Error::Validation("tool_command_denied"),
            "{variant}"
        );
    }
    // The other way round: a deny entry that hits a saved tool is refused.
    let saved = store
        .save_tool_policy(&with_tools(vec![tool("Install", "npm install")]))
        .unwrap();
    let mut deny = saved.clone();
    deny.denied_commands.push("npm *".into());
    assert_eq!(
        store.save_tool_policy(&deny).unwrap_err(),
        Error::Validation("tool_command_denied")
    );
    // A disabled tool counts too.
    deny.tools[0].enabled = false;
    assert!(store.save_tool_policy(&deny).is_err());
}

#[test]
fn tools_assign_global_agents_and_can_be_disabled_or_removed() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Checker", "Reviewer"))
        .unwrap();
    let other = store
        .create_agent(agent_input("Builder", "Worker"))
        .unwrap();

    let mut t = tool("Tests", "cargo test");
    t.agent_ids = vec![agent.id.clone(), agent.id.clone()];
    let saved = store.save_tool_policy(&with_tools(vec![t])).unwrap();
    assert_eq!(saved.tools[0].agent_ids, vec![agent.id.clone()]);
    assert_eq!(crate::model::assigned(&agent, &saved).count(), 1);
    assert_eq!(crate::model::assigned(&other, &saved).count(), 0);

    // Disabling hides the tool from assignment; removing succeeds cleanly.
    let mut policy = saved.clone();
    policy.tools[0].enabled = false;
    let disabled = store.save_tool_policy(&policy).unwrap();
    assert_eq!(crate::model::assigned(&agent, &disabled).count(), 0);
    policy.tools.clear();
    store.save_tool_policy(&policy).unwrap();
    assert!(store.tool_policy().unwrap().tools.is_empty());
}

#[test]
fn agent_models_and_fallbacks_must_belong_to_provider_catalog() {
    let store = memory();
    let mut bad = agent_input("BadModel", "Worker");
    bad.model_policy.model = "nonexistent-model-99".into();
    assert_eq!(
        store.create_agent(bad).unwrap_err(),
        Error::Validation("model_invalid")
    );

    let mut bad_fb = agent_input("BadFallback", "Worker");
    bad_fb.model_policy.fallbacks = vec!["gpt-5.4".into()];
    assert_eq!(
        store.create_agent(bad_fb).unwrap_err(),
        Error::Validation("model_invalid")
    );

    let mut good = agent_input("Good", "Worker");
    good.model_policy.model = "sonnet".into();
    good.model_policy.fallbacks = vec!["opus".into(), "sonnet".into(), "opus".into()];
    let saved = store.create_agent(good).unwrap();
    assert_eq!(saved.model_policy.fallbacks, vec!["opus"]);
}

#[test]
fn roles_crud_enforces_uniqueness_and_cascades_renames() {
    let store = memory();
    assert_eq!(
        store
            .create_role(RoleInput {
                name: "   ".into(),
                description: String::new(),
            })
            .unwrap_err(),
        Error::Validation("role_name_required")
    );
    assert_eq!(
        store
            .create_role(RoleInput {
                name: "x".repeat(MAX_ROLE_NAME + 1),
                description: String::new(),
            })
            .unwrap_err(),
        Error::Validation("role_name_too_long")
    );

    let role = store
        .create_role(RoleInput {
            name: " Architect ".into(),
            description: "Designs systems.".into(),
        })
        .unwrap();
    assert_eq!(role.name, "architect");
    assert_eq!(
        store
            .create_role(RoleInput {
                name: "architect".into(),
                description: String::new(),
            })
            .unwrap_err(),
        Error::Validation("role_name_taken")
    );

    let agent = store
        .create_agent(agent_input("Lead", "Architect"))
        .unwrap();
    assert_eq!(agent.role, "architect");
    let skill = store
        .create_skill(
            SkillInput {
                name: "Design Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check boundaries.".into(),
                activation: SkillActivation::ByRole {
                    roles: vec!["architect".into(), "System Architect".into()],
                },
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    let instr = store
        .create_instruction(AgentInstructionInput {
            name: "Design Rules".into(),
            description: String::new(),
            content: "Document invariants.".into(),
            activation: SkillActivation::ByRole {
                roles: vec!["Architect".into()],
            },
            priority: 0,
        })
        .unwrap();

    let renamed = store
        .update_role(
            &role.id,
            RoleInput {
                name: "System Architect".into(),
                description: "Designs distributed systems.".into(),
            },
        )
        .unwrap();
    assert_eq!(renamed.name, "system architect");
    assert_eq!(store.agent(&agent.id).unwrap().role, "system architect");
    assert_eq!(
        store.skill(&skill.id).unwrap().activation,
        SkillActivation::ByRole {
            roles: vec!["system architect".into()]
        }
    );
    assert_eq!(
        store.instruction(&instr.id).unwrap().activation,
        SkillActivation::ByRole {
            roles: vec!["system architect".into()]
        }
    );

    store.delete_role(&role.id).unwrap();
    assert!(store.roles().unwrap().is_empty());
}

#[test]
fn role_rename_updates_matching_agent_presets_across_app_reopen() {
    let dir = crate::project::tests::Scratch::new("app-rename-role");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    let role = store
        .create_role(RoleInput {
            name: "planner".into(),
            description: String::new(),
        })
        .unwrap();
    let mut planner = agent_input("Planner", "planner");
    planner.instructions.custom = Some("Outline the steps.\nState assumptions.".into());
    let mut architect = planner.clone();
    architect.name = "Architect".into();
    architect.role = "architect".into();
    architect.instructions.preset = " PLANNER ".into();
    let mut agents = [
        store.create_agent(planner).unwrap(),
        store.create_agent(architect).unwrap(),
    ];

    store
        .update_role(
            &role.id,
            RoleInput {
                name: "architect".into(),
                description: String::new(),
            },
        )
        .unwrap();
    for agent in &mut agents {
        agent.role = "architect".into();
        agent.instructions.preset = "architect".into();
        assert_eq!(&store.agent(&agent.id).unwrap(), agent);
    }
    drop(store);

    let reopened = Store::open_app(&path).unwrap();
    for agent in agents {
        assert_eq!(reopened.agent(&agent.id).unwrap(), agent);
    }
}

#[test]
fn open_app_lowercases_saved_roles_and_their_references() {
    let dir = crate::project::tests::Scratch::new("app-normalize-roles");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    let mut role = AgentRole {
        id: "role-editor".into(),
        name: "Éditeur".into(),
        description: "Reviews drafts.".into(),
        updated_at: store.now().unwrap(),
    };
    store.put(ROLE, &role.id, &role).unwrap();

    let mut agent = store
        .create_agent(agent_input("Editor", "Éditeur"))
        .unwrap();
    agent.role = "ÉDITEUR".into();
    store.put(AGENT, &agent.id, &agent).unwrap();
    let mut orphan = store.create_agent(agent_input("Reader", "Reader")).unwrap();
    orphan.role = "Reader".into();
    store.put(AGENT, &orphan.id, &orphan).unwrap();

    let activation = SkillActivation::ByRole {
        roles: vec!["ÉDITEUR".into(), "Éditeur".into(), "another".into()],
    };
    let mut skill = store
        .create_skill(
            SkillInput {
                name: "Draft Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check consistency.".into(),
                activation: activation.clone(),
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    let mut instruction = store
        .create_instruction(AgentInstructionInput {
            name: "Editorial Rules".into(),
            description: String::new(),
            content: "Preserve headings.".into(),
            activation,
            priority: 0,
        })
        .unwrap();
    drop(store);

    role.name = "éditeur".into();
    agent.role = "éditeur".into();
    agent.instructions.preset = "éditeur".into();
    orphan.role = "reader".into();
    skill.activation = SkillActivation::ByRole {
        roles: vec!["éditeur".into(), "another".into()],
    };
    instruction.activation = skill.activation.clone();
    for _ in 0..2 {
        let reopened = Store::open_app(&path).unwrap();
        assert_eq!(reopened.role(&role.id).unwrap(), role);
        assert_eq!(reopened.agent(&agent.id).unwrap(), agent);
        assert_eq!(reopened.agent(&orphan.id).unwrap(), orphan);
        assert_eq!(reopened.skill(&skill.id).unwrap(), skill);
        assert_eq!(reopened.instruction(&instruction.id).unwrap(), instruction);
    }
}

#[test]
fn open_app_moves_a_distinct_preset_into_custom_instructions_once() {
    let dir = crate::project::tests::Scratch::new("app-normalize-presets");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    let mut distinct = agent_input("Checker", "reviewer");
    distinct.instructions.preset = "Review for regressions.".into();
    distinct.instructions.custom = Some("Be terse.".into());
    let distinct = store.create_agent(distinct).unwrap();
    let mut same = agent_input("Plain", "worker");
    same.instructions.preset = " WORKER ".into();
    let same = store.create_agent(same).unwrap();
    drop(store);

    for _ in 0..2 {
        let reopened = Store::open_app(&path).unwrap();
        let moved = reopened.agent(&distinct.id).unwrap();
        assert_eq!(moved.instructions.preset, "reviewer");
        assert_eq!(
            moved.instructions.custom.as_deref(),
            Some("Review for regressions.\n\nBe terse.")
        );
        assert_eq!(reopened.agent(&same.id).unwrap(), same);
    }
}

#[test]
fn open_app_seeds_global_defaults_once_and_does_not_reseed_after_deletion() {
    let dir = crate::project::tests::Scratch::new("app-seed-once");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app(&path).unwrap();
    assert_eq!(
        store.roles().unwrap().len(),
        crate::defaults::DEFAULT_ROLES.len()
    );
    assert_eq!(store.agents().unwrap().len(), 3);
    assert_eq!(store.flows().unwrap().len(), 1);

    for role in store.roles().unwrap() {
        store.delete_role(&role.id).unwrap();
    }
    for flow in store.flows().unwrap() {
        store.remove(FLOW, &flow.id).unwrap();
    }
    for agent in store.agents().unwrap() {
        store.remove(AGENT, &agent.id).unwrap();
    }
    drop(store);

    let reopened = Store::open_app(&path).unwrap();
    assert!(reopened.roles().unwrap().is_empty());
    assert!(reopened.agents().unwrap().is_empty());
    assert!(reopened.flows().unwrap().is_empty());
}

#[test]
fn documents_saved_before_tools_still_load() {
    let store = memory();
    let old = serde_json::json!({
        "network_mode": "disabled", "allowlist": [], "denied_paths": [],
        "denied_commands": ["sudo *"], "escalation_default": "human_approval"
    });
    store.put(SETTINGS, POLICY_ID, &old).unwrap();
    let policy = store.tool_policy().unwrap();
    assert!(policy.tools.is_empty());
    assert_eq!(policy.denied_commands, ["sudo *"]);

    let mut permissions = serde_json::to_value(AgentPermissions::read_only()).unwrap();
    permissions.as_object_mut().unwrap().remove("tools");
    let permissions: AgentPermissions = serde_json::from_value(permissions).unwrap();
    assert!(permissions.tools.is_empty());
}

#[test]
fn atomic_rolls_back_on_error() {
    let store = memory();
    let result: Result<()> = store.atomic(|s| {
        s.create_task(task_input("kept?"))?;
        Err(Error::Validation("boom"))
    });
    assert!(result.is_err());
    assert!(store.tasks().unwrap().is_empty());
}

#[test]
fn global_skills_crud_versioning_validation_and_budget_work() {
    let store = memory();
    assert!(store.skills().unwrap().is_empty());
    assert_eq!(store.skill_budget().unwrap(), SkillBudgetConfig::default());

    let created = store
        .create_skill(
            SkillInput {
                name: "  Rust Safety  ".into(),
                description: "Prefer safe Rust idioms.".into(),
                category: "Engineering".into(),
                tags: vec!["rust".into(), "rust".into(), " safety ".into()],
                content: "Avoid unwrap in production code.".into(),
                activation: SkillActivation::ByRole {
                    roles: vec!["worker".into(), "worker".into()],
                },
                priority: 10,
            },
            SkillChange::Created,
        )
        .unwrap();
    assert_eq!(created.name, "Rust Safety");
    assert_eq!(created.version, 1);
    assert_eq!(created.tags, vec!["rust", "safety"]);
    assert_eq!(
        created.activation,
        SkillActivation::ByRole {
            roles: vec!["worker".into()]
        }
    );

    // No-op edit does not bump version.
    let same = store
        .update_skill(&created.id, SkillInput::from_skill(&created))
        .unwrap();
    assert_eq!(same.version, 1);

    // Real edit bumps version and records history.
    let mut edited_input = SkillInput::from_skill(&created);
    edited_input.content.push_str("\nAdd focused tests.");
    let edited = store.update_skill(&created.id, edited_input).unwrap();
    assert_eq!(edited.version, 2);
    assert_eq!(edited.versions.last().unwrap().change, SkillChange::Edited);

    // Toggle enabled/disabled.
    let disabled = store.set_skill_enabled(&created.id, false).unwrap();
    assert!(!disabled.enabled);
    assert_eq!(disabled.version, 3);
    assert_eq!(
        disabled.versions.last().unwrap().change,
        SkillChange::Disabled
    );

    // Validation errors.
    assert_eq!(
        store
            .create_skill(
                SkillInput {
                    name: "   ".into(),
                    description: String::new(),
                    category: String::new(),
                    tags: vec![],
                    content: "Body".into(),
                    activation: SkillActivation::Global,
                    priority: 0,
                },
                SkillChange::Created,
            )
            .unwrap_err(),
        Error::Validation("skill_name_required")
    );
    assert_eq!(
        store
            .create_skill(
                SkillInput {
                    name: "Roleless".into(),
                    description: String::new(),
                    category: String::new(),
                    tags: vec![],
                    content: "Body".into(),
                    activation: SkillActivation::ByRole { roles: vec![] },
                    priority: 0,
                },
                SkillChange::Created,
            )
            .unwrap_err(),
        Error::Validation("skill_roles_required")
    );

    // Skill budget config.
    let saved_budget = store
        .save_skill_budget(SkillBudgetConfig {
            target_tokens_per_agent: 2_500,
            reference_context_tokens: 200_000,
            warning_threshold_percent: 75,
        })
        .unwrap();
    assert_eq!(store.skill_budget().unwrap(), saved_budget);
    assert_eq!(
        store
            .save_skill_budget(SkillBudgetConfig {
                target_tokens_per_agent: 0,
                ..SkillBudgetConfig::default()
            })
            .unwrap_err(),
        Error::Validation("skill_budget_invalid")
    );

    // Delete removes the record.
    store.delete_skill(&created.id).unwrap();
    assert!(store.skills().unwrap().is_empty());
}

#[test]
fn a_local_server_keeps_a_checked_loopback_address_and_its_models() {
    let store = memory();
    let lm = store.provider("lm-studio").unwrap();
    assert_eq!(lm.kind, ProviderKind::LocalServer);
    assert_eq!(lm.endpoint.as_deref(), Some("http://127.0.0.1:1234"));
    let checked = store
        .record_check(
            "lm-studio",
            ProviderStatus::Available,
            Some("2.1.0".into()),
            vec!["openai/gpt-oss-20b".into()],
        )
        .unwrap();
    assert_eq!(checked.models, ["openai/gpt-oss-20b"]);
    // A failed check keeps the last list.
    let failed = store
        .record_check("lm-studio", ProviderStatus::Unavailable, None, Vec::new())
        .unwrap();
    assert_eq!(failed.models, ["openai/gpt-oss-20b"]);
    for bad in [
        "http://192.168.0.2:1234",
        "https://localhost:1234",
        "localhost:1234",
    ] {
        assert_eq!(
            store.set_provider_endpoint("lm-studio", bad).err(),
            Some(Error::Validation("endpoint_invalid")),
            "{bad}"
        );
    }
    assert_eq!(
        store
            .set_provider_endpoint("codex", "http://localhost:1")
            .err(),
        Some(Error::Validation("provider_not_runnable"))
    );
    // The same address changes nothing; a new one clears what belonged to the old one.
    let same = store
        .set_provider_endpoint("lm-studio", "http://127.0.0.1:1234/")
        .unwrap();
    assert_eq!(same.models, ["openai/gpt-oss-20b"]);
    let moved = store
        .set_provider_endpoint("lm-studio", "http://localhost:5555")
        .unwrap();
    assert_eq!(moved.endpoint.as_deref(), Some("http://localhost:5555"));
    assert!(moved.models.is_empty() && moved.status == ProviderStatus::Configured);
    assert!(moved.last_checked_at.is_none());
}

#[test]
fn a_provider_stored_before_local_servers_still_loads() {
    let old = r#"{"id":"codex","name":"Codex","kind":"native_client","enabled":true,
        "status":"available","last_checked_at":null,"version":"1"}"#;
    let provider: Provider = serde_json::from_str(old).unwrap();
    assert_eq!(provider.endpoint, None);
    assert!(provider.models.is_empty());
}

#[test]
fn agents_can_be_deleted_and_validate_reasoning_effort() {
    let store = memory();

    // Valid effort on Claude Code opus, and XHigh normalizes to Max for Claude.
    let mut input = agent_input("Deep Planner", "planner");
    input.model_policy.model = "opus".into();
    input.model_policy.effort = ReasoningEffort::XHigh;
    let saved = store.create_agent(input).unwrap();
    assert_eq!(saved.model_policy.effort, ReasoningEffort::Max);
    assert_eq!(saved.version, 1);

    // Updating effort bumps the agent version.
    let mut edit = AgentInput::from_profile(&saved);
    edit.model_policy.effort = ReasoningEffort::Medium;
    let updated = store.update_agent(&saved.id, edit).unwrap();
    assert_eq!(updated.model_policy.effort, ReasoningEffort::Medium);
    assert_eq!(updated.version, 2);

    // Haiku does not support reasoning effort.
    let mut bad_haiku = agent_input("Fast", "explorer");
    bad_haiku.model_policy.model = "haiku".into();
    bad_haiku.model_policy.effort = ReasoningEffort::High;
    assert_eq!(
        store.create_agent(bad_haiku),
        Err(Error::Validation("effort_invalid"))
    );

    // Local server rejects non-default effort.
    let mut bad_local = agent_input("Local", "worker");
    bad_local.model_policy.provider = "llama-cpp".into();
    bad_local.model_policy.model = "qwen3-coder".into();
    bad_local.model_policy.effort = ReasoningEffort::Low;
    assert_eq!(
        store.create_agent(bad_local),
        Err(Error::Validation("effort_invalid"))
    );

    // Codex normalizes Max -> XHigh.
    let mut codex = agent_input("Codex Worker", "worker");
    codex.model_policy.provider = "codex".into();
    codex.model_policy.model = "default".into();
    codex.model_policy.effort = ReasoningEffort::Max;
    let codex_saved = store.create_agent(codex).unwrap();
    assert_eq!(codex_saved.model_policy.effort, ReasoningEffort::XHigh);

    // Antigravity carbon supports Low/Medium/High, not XHigh.
    let mut bad_carbon = agent_input("Carbon", "worker");
    bad_carbon.model_policy.provider = "antigravity".into();
    bad_carbon.model_policy.model = "gemini-4-carbon".into();
    bad_carbon.model_policy.effort = ReasoningEffort::XHigh;
    assert_eq!(
        store.create_agent(bad_carbon),
        Err(Error::Validation("effort_invalid"))
    );

    // Setting an explicit effort on an effort-suffixed grouped model normalizes to the base ID.
    let mut suffixed_agy = agent_input("Neon", "worker");
    suffixed_agy.model_policy.provider = "antigravity".into();
    suffixed_agy.model_policy.model = "gemini-4-neon-high".into();
    suffixed_agy.model_policy.effort = ReasoningEffort::Low;
    let suffixed_saved = store.create_agent(suffixed_agy).unwrap();
    assert_eq!(suffixed_saved.model_policy.model, "gemini-4-neon");
    assert_eq!(suffixed_saved.model_policy.effort, ReasoningEffort::Low);

    // Profile-backed thread inherits profile effort when input effort is Default.
    let thread = store
        .build_thread_with_profile(
            "th-1".into(),
            ThreadCreate {
                profile_id: updated.id.clone(),
                ..ThreadCreate::default()
            },
            &updated,
        )
        .unwrap();
    assert_eq!(thread.effort, ReasoningEffort::Medium);

    // Deleting an agent removes it and returns NotFound if repeated.
    store.delete_agent(&saved.id).unwrap();
    assert_eq!(store.agent(&saved.id), Err(Error::NotFound));
    assert_eq!(store.delete_agent(&saved.id), Err(Error::NotFound));
}
