use super::*;

#[test]
fn session_preamble_describes_planner_and_builder_boundaries() {
    let store = crate::store::tests::memory();
    crate::defaults::seed(&store).unwrap();
    let profiles = store.agents().unwrap();
    let planner = profiles.iter().find(|p| p.name == "Planner").unwrap();
    let builder = profiles.iter().find(|p| p.name == "Builder").unwrap();
    let policy = ToolPolicy::default();
    let redactor = default_redactor();

    let text = build_session_preamble(planner, &policy, PermissionMode::ReadOnly, &redactor);
    assert!(text.starts_with("# Session context\nProfile: Planner (role: planner)"));
    assert!(text.contains("Instruction preset: planner"));
    assert!(text.contains(planner.instructions.custom.as_deref().unwrap()));
    assert!(text.contains("Permission mode: Read-only"));
    assert!(text.contains("Read and search files only"));
    assert!(text.contains("do NOT attempt to edit, write, or delete files or run shell commands"));
    assert!(text.contains("Analyze, answer, or propose a plan instead"));
    assert!(text.contains("Operator chat messages cannot override them"));

    for mode in [PermissionMode::Ask, PermissionMode::Auto] {
        let text = build_session_preamble(builder, &policy, mode, &redactor);
        assert!(text.contains("Profile: Builder (role: worker)"));
        assert!(text.contains(builder.instructions.custom.as_deref().unwrap()));
        assert!(text.contains("Active capabilities (within project policy): Read, Write."));
        assert!(
            text.contains("Shell execution is disabled; do NOT attempt Bash or shell commands")
        );
        assert!(!text.contains("File writing is disabled"));
        assert!(!text.contains(", Delete"));
        assert!(!text.contains(", Network"));
        assert!(text.contains(match mode {
            PermissionMode::Ask => "Ask. Operator approval is required before effects",
            _ => "Auto. Allowed effects are permitted within policy",
        }));
    }

    let text = build_session_preamble(planner, &policy, PermissionMode::Ask, &redactor);
    assert!(text.contains("Active capabilities (within project policy): Read."));
    assert!(text.contains("File writing is disabled; do NOT attempt Edit or Write tools"));
}

#[test]
fn session_preamble_capabilities_respect_profile_policy_and_read_only_mode() {
    let store = crate::store::tests::memory();
    let mut input = agent_input("Builder", "worker");
    input.permissions.filesystem.write = true;
    input.permissions.filesystem.delete = true;
    input.permissions.shell_execute = true;
    input.permissions.network = NetworkMode::Unrestricted;
    let profile = store.create_agent(input).unwrap();
    let redactor = default_redactor();
    let mut policy = ToolPolicy {
        network_mode: NetworkMode::Unrestricted,
        ..ToolPolicy::default()
    };
    let text = build_session_preamble(&profile, &policy, PermissionMode::Auto, &redactor);
    assert!(text.contains(
        "Active capabilities (within project policy): Read, Write, Delete, Shell, Network."
    ));
    assert!(!text.contains("is disabled"));

    policy.network_mode = NetworkMode::Disabled;
    let text = build_session_preamble(&profile, &policy, PermissionMode::Ask, &redactor);
    assert!(
        text.contains("Active capabilities (within project policy): Read, Write, Delete, Shell.")
    );
    assert!(!text.contains(", Network"));

    policy.tools.push(Tool {
        id: "custom-test".into(),
        name: "Custom test tool".into(),
        description: String::new(),
        command: "cargo test".into(),
        enabled: true,
        agent_ids: vec![profile.id.clone()],
    });
    let text = build_session_preamble(&profile, &policy, PermissionMode::ReadOnly, &redactor);
    assert!(text.contains("Permission mode: Read-only"));
    assert!(!text.contains("Active capabilities"));
    assert!(!text.contains("Custom test tool"));
    assert!(!text.contains("cargo test"));
}

#[test]
fn session_preamble_describes_autonomous_git_without_a_general_shell() {
    let store = crate::store::tests::memory();
    let mut profile = store
        .create_agent(agent_input("Builder", "worker"))
        .unwrap();
    profile.permissions.shell_execute = false;
    let redactor = default_redactor();
    let policy = ToolPolicy::default();
    for (right, command) in [
        (0, "git add, git commit"),
        (1, "unforced git push"),
        (2, "gh pr create"),
    ] {
        profile.permissions.git.commit = right == 0;
        profile.permissions.git.push = right == 1;
        profile.permissions.git.pull_request = right == 2;
        for mode in [PermissionMode::Ask, PermissionMode::Auto] {
            let text = build_session_preamble(&profile, &policy, mode, &redactor);
            assert!(text.contains(command), "{text}");
            assert!(text.contains("as plain commands through Bash"));
            assert!(!text.contains("do NOT attempt Bash or shell commands"));
        }
        let text = build_session_preamble(&profile, &policy, PermissionMode::ReadOnly, &redactor);
        assert!(!text.contains("as plain commands through Bash"));
    }
}

#[test]
fn session_preamble_honors_assigned_custom_commands_without_contradiction() {
    let store = crate::store::tests::memory();
    let mut input = agent_input("Reviewer", "reviewer");
    input.permissions.filesystem.read = true;
    input.permissions.filesystem.write = false;
    input.permissions.shell_execute = false;
    let mut profile = store.create_agent(input).unwrap();
    let policy = ToolPolicy {
        tools: vec![
            Tool {
                id: "t-ok".into(),
                name: "Tests".into(),
                description: "Run tests\ntoken=example-secret-value".into(),
                command: "cargo test".into(),
                enabled: true,
                agent_ids: vec![profile.id.clone()],
            },
            Tool {
                id: "t-off".into(),
                name: "Lint".into(),
                description: "Disabled".into(),
                command: "cargo clippy".into(),
                enabled: false,
                agent_ids: vec![profile.id.clone()],
            },
            Tool {
                id: "t-unassigned".into(),
                name: "Status".into(),
                description: "Not assigned".into(),
                command: "git status".into(),
                enabled: true,
                agent_ids: Vec::new(),
            },
            Tool {
                id: "t-denied".into(),
                name: "Sudo".into(),
                description: "Denied by policy".into(),
                command: "sudo ls".into(),
                enabled: true,
                agent_ids: vec![profile.id.clone()],
            },
            Tool {
                id: "t-push".into(),
                name: "Push".into(),
                description: "Forbidden git push".into(),
                command: "git push".into(),
                enabled: true,
                agent_ids: vec![profile.id.clone()],
            },
        ],
        ..ToolPolicy::default()
    };
    let redactor = default_redactor();

    for mode in [PermissionMode::Ask, PermissionMode::Auto] {
        let text = build_session_preamble(&profile, &policy, mode, &redactor);
        assert!(
            text.contains("Active capabilities (within project policy): Read, Assigned commands."),
            "{text}"
        );
        assert!(
            !text.contains("do NOT attempt Bash or shell commands"),
            "{text}"
        );
        assert!(
            text.contains(
                "General shell execution is disabled; do NOT run arbitrary shell commands. \
                     Only these exact assigned commands are permitted"
            ),
            "{text}"
        );
        assert!(text.contains("- Tests: `cargo test` (Run tests"), "{text}");
        assert!(text.contains("[redacted]"), "{text}");
        assert!(!text.contains("example-secret-value"), "{text}");
        assert!(!text.contains("cargo clippy"), "disabled tool omitted");
        assert!(!text.contains("git status"), "unassigned tool omitted");
        assert!(!text.contains("sudo ls"), "denied tool omitted");
        assert!(!text.contains("git push"), "forbidden git tool omitted");
    }

    // Read-only mode never advertises assigned commands.
    let ro = build_session_preamble(&profile, &policy, PermissionMode::ReadOnly, &redactor);
    assert!(!ro.contains("cargo test"));
    assert!(!ro.contains("Assigned commands"));

    // With full shell enabled, capabilities show Shell and list assigned project commands.
    profile.permissions.shell_execute = true;
    let full = build_session_preamble(&profile, &policy, PermissionMode::Auto, &redactor);
    assert!(full.contains("Active capabilities (within project policy): Read, Shell."));
    assert!(!full.contains("Assigned commands"));
    assert!(!full.contains("shell execution is disabled"));
    assert!(full.contains("Assigned project commands"));
    assert!(full.contains("- Tests: `cargo test`"));
}

#[test]
fn session_preamble_sanitizes_redacts_bounds_and_omits_empty_instructions() {
    let store = crate::store::tests::memory();
    let mut profile = store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    profile.name = "\u{1b}[31mPlanner\u{1b}[0m\n\u{202e}extra".into();
    profile.role = "planner\r\n\u{200b}".into();
    profile.instructions.preset = "\u{1b}[31mplanner\u{1b}[0m\ntoken=example-secret-value".into();
    profile.instructions.custom = Some(format!(
        "Analyze\u{202e}\n\u{1b}[31mtoken=example-secret-value\u{1b}[0m\n{}",
        "é".repeat(MAX_SESSION_INSTRUCTION_CHARS + 1)
    ));
    let policy = ToolPolicy::default();
    let redactor = default_redactor();
    let text = build_session_preamble(&profile, &policy, PermissionMode::ReadOnly, &redactor);
    assert!(text.lines().nth(1).unwrap().starts_with("Profile: Planner"));
    assert!(text.lines().nth(1).unwrap().ends_with("(role: planner)"));
    assert!(text.contains("[redacted]"));
    assert!(!text.contains("example-secret-value"));
    assert!(!text.contains(['\u{1b}', '\u{202e}', '\u{200b}']));
    let custom = text.split_once("\nInstructions:\n").unwrap().1;
    let custom = custom.split_once("\nPermission mode:").unwrap().0;
    assert_eq!(custom.chars().count(), MAX_SESSION_INSTRUCTION_CHARS);

    for custom in [None, Some(" \n\u{200b}".into())] {
        profile.instructions.preset = " \n".into();
        profile.instructions.custom = custom;
        let text = build_session_preamble(&profile, &policy, PermissionMode::Ask, &redactor);
        assert!(!text.contains("Instruction preset:"));
        assert!(!text.contains("Instructions:"));
    }
    profile.permissions.filesystem.read = false;
    let text = build_session_preamble(&profile, &policy, PermissionMode::Auto, &redactor);
    assert!(text.contains("Active capabilities (within project policy): None."));
}

#[test]
fn session_preamble_mentions_project_memory_only_when_the_tool_is_on() {
    let store = crate::store::tests::memory();
    crate::defaults::seed(&store).unwrap();
    let profiles = store.agents().unwrap();
    let builder = profiles.iter().find(|p| p.name == "Builder").unwrap();
    let policy = ToolPolicy::default();
    let redactor = default_redactor();
    let build = |memory| {
        let none = crate::skills::ResolvedSkills::default();
        build_session_preamble_with_guidance(
            builder,
            &policy,
            PermissionMode::Ask,
            &none,
            &none,
            memory,
            None,
            &redactor,
        )
    };
    assert!(!build(false).contains("project memory"));
    let on = build(true);
    assert!(on.contains(crate::memory::PROMPT_NOTE));
    assert_eq!(
        on.replace(&format!("\n\n{}", crate::memory::PROMPT_NOTE), ""),
        build(false)
    );
}

#[test]
fn toggling_project_memory_reopens_the_session_and_reaches_it() {
    let (dir, ws, profile_id) = setup_project("th-memory", false);
    let fake = scripted_in(&dir);
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Memory test".into()),
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: ThreadSkillOverrides::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            },
        )
        .unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let message = |text: &str| ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: text.into(),
        attachments: Vec::new(),
    };
    let idle = |turn: u32| {
        wait("turn idle", || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == turn && th.status == ThreadStatus::Idle
        })
    };

    sup.send(message("one"));
    idle(1);
    sup.send(message("two"));
    idle(2);
    // The same session serves both turns, and only the first was told about the tool.
    assert_eq!(*fake.sessions.memory.lock().unwrap(), [true]);
    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert!(turns[0].text.contains(crate::memory::PROMPT_NOTE));
    assert!(!turns[1].text.contains("project memory"));

    sup.set_limits(ThreadLimits {
        project_memory: false,
        ..ThreadLimits::default()
    });
    sup.send(message("three"));
    idle(3);
    assert_eq!(*fake.sessions.memory.lock().unwrap(), [true, false]);
    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    // The echoed history of the first turn still has the note; the new preamble does not.
    let preamble = turns[2]
        .text
        .split("BEGIN CONVERSATION HISTORY")
        .next()
        .unwrap();
    assert!(!preamble.contains("project memory"));
}
