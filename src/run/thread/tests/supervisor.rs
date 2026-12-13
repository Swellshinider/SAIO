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
    });
    let mut profile = profile;
    profile.permissions.tools.push("custom-test".into());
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
    profile.permissions.tools = vec![
        "t-ok".into(),
        "t-off".into(),
        "t-denied".into(),
        "t-push".into(),
    ];
    let policy = ToolPolicy {
        tools: vec![
            Tool {
                id: "t-ok".into(),
                name: "Tests".into(),
                description: "Run tests\ntoken=example-secret-value".into(),
                command: "cargo test".into(),
                enabled: true,
            },
            Tool {
                id: "t-off".into(),
                name: "Lint".into(),
                description: "Disabled".into(),
                command: "cargo clippy".into(),
                enabled: false,
            },
            Tool {
                id: "t-unassigned".into(),
                name: "Status".into(),
                description: "Not assigned".into(),
                command: "git status".into(),
                enabled: true,
            },
            Tool {
                id: "t-denied".into(),
                name: "Sudo".into(),
                description: "Denied by policy".into(),
                command: "sudo ls".into(),
                enabled: true,
            },
            Tool {
                id: "t-push".into(),
                name: "Push".into(),
                description: "Forbidden git push".into(),
                command: "git push".into(),
                enabled: true,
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
fn multi_turn_streaming_tools_files_and_secret_redaction() {
    let (dir, ws, profile_id) = setup_project("th-stream", true);
    let fake = scripted_in(&dir);
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec![
            "Hello ".into(),
            "world! Secret is sk-ant-api03-".into(),
            "AbCdEfGhIjKlMnOpQrStUv\n-----BEGIN PRIVATE KEY-----\nMIIE".into(),
            "vQIBADANBgkqhkiG9w0BAQEF\n-----END PRIVATE KEY-----\ndone".into(),
        ],
        reasoning: vec!["Checking src/lib.rs".into()],
        tools: vec![(
            "call-1".into(),
            "Read".into(),
            "src/lib.rs".into(),
            "path: src/lib.rs".into(),
            Some("fn main() {}".into()),
            ToolItemState::Done,
        )],
        files: vec![(
            "src/lib.rs".into(),
            FileChangeKind::Modified,
            Some("+let token=supersecret123456".into()),
        )],
        usage: ThreadUsage {
            turns: 0,
            input_tokens: 100,
            output_tokens: 50,
            total_tokens: 150,
            cost_usd: Some(0.05),
            runtime_seconds: 2,
        },
    });

    let thread = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Inspect the crate and update lib.rs".into(),
        attachments: Vec::new(),
    });

    wait("turn 1 completes", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });

    let th = ws.store.thread(&thread.id).unwrap();
    assert_eq!(th.title, "Inspect the crate and update lib.rs");
    assert_eq!(th.usage.turns, 1);
    assert_eq!(th.usage.total_tokens, 150);
    assert_eq!(th.usage.cost_usd, Some(0.05));

    let (items, skipped) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert_eq!(skipped, 0);
    assert!(items.iter().any(|i| matches!(
        &i.kind,
        ThreadItemKind::AgentMessage { text, streaming: false }
            if text.contains("Hello world!")
                && text.contains("[redacted]")
                && !text.contains("AbCdEfGhIjKlMnOpQrStUv")
                && !text.contains("vQIBADANBgkqhkiG9w0BAQEF")
                && text.contains("done")
    )));
    assert!(items.iter().any(|i| matches!(
        &i.kind,
        ThreadItemKind::FileChange { diff: Some(d), .. }
            if d.contains("[redacted]") && !d.contains("supersecret123456")
    )));

    // Second turn fails -> records sanitized Error item and returns thread to Idle.
    fake.sessions.push(ScriptedTurn::Fail {
        code: "client_mismatch",
        detail: Some("token=secret999999".into()),
        usage: Some(ThreadUsage {
            total_tokens: 12,
            cost_usd: Some(0.01),
            ..ThreadUsage::default()
        }),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Follow up".into(),
        attachments: Vec::new(),
    });
    wait("turn 2 fails and settles", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.sessions.received_turns.lock().unwrap()[1].text,
        "Follow up"
    );
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.iter().any(|i| matches!(
        &i.kind,
        ThreadItemKind::Error { code, detail: Some(d) }
            if code == "client_mismatch" && d.contains("[redacted]") && !d.contains("secret999999")
    )));
}

#[test]
fn a_client_that_does_not_open_leaves_the_message_and_the_error_in_the_conversation() {
    let (dir, ws, profile_id) = setup_project("th-open-fail", true);
    let fake = scripted_in(&dir);
    *fake.sessions.open_error.lock().unwrap() = Some("session_unsupported");

    let sup =
        ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.app_db(), &dir.0, fake).unwrap();
    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        },
        text: "Keep my prompt!".into(),
        attachments: Vec::new(),
    });
    let mut restored = Some("unset".to_owned());
    wait("StartThread failure notice", || {
        for n in sup.notices() {
            if let ThreadNotice::Failed {
                error: Error::Validation("session_unsupported"),
                restore_text,
                ..
            } = n
            {
                restored = restore_text;
                return true;
            }
        }
        false
    });
    assert_eq!(restored, None, "the message is in the history already");
    let threads = ws.store.recent_threads(10, true).unwrap().threads;
    assert_eq!(threads[0].status, ThreadStatus::Idle);
    let items = ws.store.thread_items_lenient(&threads[0].id).unwrap().0;
    assert!(matches!(
        items.as_slice(),
        [
            ThreadItem {
                kind: ThreadItemKind::OperatorMessage { .. },
                ..
            },
            ThreadItem {
                kind: ThreadItemKind::Error { .. },
                ..
            },
        ]
    ));
}

#[test]
fn a_conversation_is_saved_and_announced_while_its_client_is_still_opening() {
    let (dir, ws, profile_id) = setup_project("th-slow-open", true);
    let fake = scripted_in(&dir);
    fake.sessions.hold_open.store(true, Ordering::SeqCst);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        },
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    let mut id = String::new();
    wait("Created while opening", || {
        for notice in sup.notices() {
            if let ThreadNotice::Created(created) = notice {
                id = created;
            }
        }
        !id.is_empty()
    });
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);
    assert_eq!(ws.store.thread(&id).unwrap().status, ThreadStatus::Running);
    assert_eq!(ws.store.thread_items_lenient(&id).unwrap().0.len(), 1);
    fake.sessions.hold_open.store(false, Ordering::SeqCst);
    wait("the turn ends", || {
        ws.store.thread(&id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn stop_pressed_while_the_client_opens_ends_the_turn_unsent() {
    let (dir, ws, profile_id) = setup_project("th-stop-opening", true);
    let fake = scripted_in(&dir);
    fake.sessions.hold_open.store(true, Ordering::SeqCst);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        },
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    let mut id = String::new();
    wait("Created while opening", || {
        for notice in sup.notices() {
            if let ThreadNotice::Created(created) = notice {
                id = created;
            }
        }
        !id.is_empty()
    });
    sup.send(ThreadCommand::Stop {
        thread_id: id.clone(),
    });
    fake.sessions.hold_open.store(false, Ordering::SeqCst);
    wait("interrupted", || {
        ws.store.thread(&id).unwrap().status == ThreadStatus::Interrupted
    });
    assert!(fake.sessions.received_turns.lock().unwrap().is_empty());
}

#[test]
fn policy_escalation_approval_stale_reply_and_path_denial() {
    let (dir, ws, profile_id) = setup_project("th-approvals", true);
    let fake = scripted_in(&dir);

    // Turn 1: Policy-denied path (.env) must be denied immediately without prompting.
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-policy".into(),
        action: ThreadApprovalAction::WriteFile {
            path: ".env".into(),
        },
        description: "Write .env".into(),
        after_approve: "should never happen".into(),
        after_deny: "Policy blocked .env write.".into(),
        usage: ThreadUsage {
            total_tokens: 20,
            cost_usd: None,
            ..ThreadUsage::default()
        },
    });
    // Turn 2: An opaque action follows the policy escalation and resumes on Approve.
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-ok".into(),
        action: ThreadApprovalAction::ToolCall {
            tool: "unmapped".into(),
            summary: "Review the requested edit".into(),
        },
        description: "Update main.rs".into(),
        after_approve: "Updated src/main.rs.".into(),
        after_deny: "Denied.".into(),
        usage: ThreadUsage {
            total_tokens: 40,
            cost_usd: Some(0.02),
            ..ThreadUsage::default()
        },
    });

    let thread = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Approvals".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Write .env".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 auto-denied by policy", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.iter().any(|i| matches!(
        &i.kind,
        ThreadItemKind::Approval {
            request_id,
            status: ThreadApprovalStatus::PolicyDenied,
            ..
        } if request_id == "req-policy"
    )));
    assert_eq!(ws.store.thread(&thread.id).unwrap().usage.cost_usd, None);

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Edit main.rs".into(),
        attachments: Vec::new(),
    });
    wait("turn 2 awaits approval", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::AwaitingApproval
    });

    // Stale request id is rejected cleanly.
    sup.send(ThreadCommand::Approve {
        thread_id: thread.id.clone(),
        request_id: "req-wrong".into(),
    });
    wait("stale approval rejected", || {
        sup.notices().any(|n| {
            matches!(
                n,
                ThreadNotice::Failed {
                    error: Error::Validation("approval_stale"),
                    ..
                }
            )
        })
    });

    // Approving the live request completes turn 2.
    sup.send(ThreadCommand::Approve {
        thread_id: thread.id.clone(),
        request_id: "req-ok".into(),
    });
    wait("turn 2 finishes after approval", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.iter().any(|i| matches!(
        &i.kind,
        ThreadItemKind::Approval {
            request_id,
            status: ThreadApprovalStatus::Approved,
            ..
        } if request_id == "req-ok"
    )));
}

#[test]
fn stop_confirmed_and_unconfirmed_reconciles_thread_and_keeps_it_usable() {
    let (dir, ws, profile_id) = setup_project("th-stop", true);
    let fake = scripted_in(&dir);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Working...".into()),
    });
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: false,
        initial_delta: Some("Unresponsive...".into()),
    });

    let thread = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Stop test".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Start long task".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("turn 1 interrupted", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Interrupted
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Start unresponsive task".into(),
        attachments: Vec::new(),
    });
    wait("turn 2 running", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("turn 2 force-reconciled", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Interrupted
    });
    assert!(fake.sessions.shut_down.load(Ordering::SeqCst) >= 1);

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Continue".into(),
        attachments: Vec::new(),
    });
    wait("turn 3 completes", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 3 && th.status == ThreadStatus::Idle
    });
}

#[test]
fn local_turn_limit_idle_timeout_budget_extension_and_shutdown_withdraws_pending() {
    let (dir, ws, profile_id) = setup_project("th-limits", true);
    let mut budget = ws.store.budget().unwrap();
    budget.max_agent_runs = 1;
    ws.store.save_budget(&budget).unwrap();

    let fake = scripted_in(&dir);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });

    let th_a = ws
        .store
        .create_thread(ThreadCreate {
            profile_id: profile_id.clone(),
            title: Some("Local A".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let th_b = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Local B".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();

    let sup = ThreadSupervisor::spawn_with_timeouts(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
        Duration::from_millis(150),
        Duration::from_millis(200),
    )
    .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: th_a.id.clone(),
        text: "Work locally".into(),
        attachments: Vec::new(),
    });
    wait("Local A active", || {
        ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: th_b.id.clone(),
        text: "Second local".into(),
        attachments: Vec::new(),
    });
    wait("Local B refused", || {
        sup.notices().any(|n| {
            matches!(
                n,
                ThreadNotice::Failed {
                    error: Error::Validation("local_turn_active"),
                    ..
                }
            )
        })
    });

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("Local A hits turn budget", || {
        ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::BudgetExceeded
    });
    wait("idle session shut down", || {
        fake.sessions.shut_down.load(Ordering::SeqCst) >= 1
    });

    sup.send(ThreadCommand::ExtendBudget {
        thread_id: th_a.id.clone(),
        dimension: BudgetDimension::Turns,
        delta: 5,
    });
    wait("Local A budget extended", || {
        ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::Idle
    });

    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-shutdown".into(),
        action: ThreadApprovalAction::ToolCall {
            tool: "unmapped".into(),
            summary: "Review an opaque effect".into(),
        },
        description: "Edit README".into(),
        after_approve: "done".into(),
        after_deny: "denied".into(),
        usage: ThreadUsage::default(),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: th_a.id.clone(),
        text: "Ask before shutdown".into(),
        attachments: Vec::new(),
    });
    wait("Local A awaits approval", || {
        ws.store.thread(&th_a.id).unwrap().status == ThreadStatus::AwaitingApproval
    });

    drop(sup);
    assert_eq!(
        ws.store.thread(&th_a.id).unwrap().status,
        ThreadStatus::Interrupted
    );
    let replies = fake.sessions.replies.lock().unwrap();
    assert!(
        replies
            .iter()
            .any(|r| r.request_id == "req-shutdown" && !r.approved)
    );
}

#[test]
fn reconcile_turn_usage_never_double_counts_or_drops_runtime() {
    let recorded = ThreadUsage {
        turns: 0,
        input_tokens: 100,
        output_tokens: 50,
        total_tokens: 150,
        cost_usd: Some(0.05),
        runtime_seconds: 0,
    };
    // Client sends cumulative turn totals on TurnCompleted; supervisor already charged 4 of 5s.
    let final_rep = ThreadUsage {
        turns: 0,
        input_tokens: 120,
        output_tokens: 80,
        total_tokens: 200,
        cost_usd: Some(0.07),
        runtime_seconds: 5,
    };
    let (delta, summary) = reconcile_turn_usage(Some(final_rep), &recorded, 5, 1);
    assert_eq!(delta.total_tokens, 50);
    assert!((delta.cost_usd.unwrap() - 0.02).abs() < 1e-9);
    assert_eq!(delta.runtime_seconds, 1);
    assert_eq!(summary.total_tokens, 200);
    assert!((summary.cost_usd.unwrap() - 0.07).abs() < 1e-9);
    assert_eq!(summary.runtime_seconds, 5);
}

#[test]
fn start_thread_rename_model_change_and_archive_via_supervisor() {
    let (dir, ws, profile_id) = setup_project("th-sup-cmds", true);
    let profile = ws.store.agent(&profile_id).unwrap();
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        },
        text: "  \u{1b}[31mFirst turn\u{1b}[0m  ".into(),
        attachments: Vec::new(),
    });

    let mut created_id = None;
    wait("thread created and completed", || {
        for notice in sup.notices() {
            if let ThreadNotice::Created(id) = notice {
                created_id = Some(id);
            }
        }
        created_id
            .as_deref()
            .and_then(|id| ws.store.thread(id).ok())
            .is_some_and(|th| th.active_turn == 1 && th.status == ThreadStatus::Idle)
    });
    let tid = created_id.unwrap();
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
    assert_eq!(ws.store.thread(&tid).unwrap().title, "First turn");
    assert_eq!(
        fake.sessions.received_turns.lock().unwrap()[0].text,
        format!(
            "{}\n\nOperator message:\nFirst turn",
            build_session_preamble_with_guidance(
                &profile,
                &ws.store.tool_policy().unwrap(),
                PermissionMode::Auto,
                &crate::skills::ResolvedSkills::default(),
                &crate::skills::ResolvedSkills::default(),
                true,
                &default_redactor(),
            )
        )
    );
    let (items, _) = ws.store.thread_items_lenient(&tid).unwrap();
    let operator_messages: Vec<&str> = items
        .iter()
        .filter_map(|item| match &item.kind {
            ThreadItemKind::OperatorMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(operator_messages, ["First turn"]);

    // Rename through supervisor.
    sup.send(ThreadCommand::Rename {
        thread_id: tid.clone(),
        title: "Renamed via worker".into(),
    });
    wait("thread renamed", || {
        ws.store.thread(&tid).unwrap().title == "Renamed via worker"
    });

    // A model change between turns opens a fresh session.
    sup.send(ThreadCommand::UpdateControls {
        thread_id: tid.clone(),
        model_override: Some("opus".into()),
    });
    wait("model updated", || {
        ws.store.thread(&tid).unwrap().model_override.as_deref() == Some("opus")
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: tid.clone(),
        text: "Second turn under Auto".into(),
        attachments: Vec::new(),
    });
    wait("second turn completes on fresh session", || {
        let th = ws.store.thread(&tid).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);

    // Archive through supervisor emits Archived notice.
    let mut archived_seen = false;
    sup.send(ThreadCommand::Archive {
        thread_id: tid.clone(),
    });
    wait("archived notice delivered", || {
        for notice in sup.notices() {
            if matches!(notice, ThreadNotice::Archived(ref id) if id == &tid) {
                archived_seen = true;
            }
        }
        archived_seen && ws.store.thread(&tid).unwrap().archived
    });
}

#[test]
fn session_closed_mid_turn_cleans_up_streaming_tools_and_pending_approvals() {
    let (dir, ws, profile_id) = setup_project("th-crash-clean", true);
    let fake = scripted_in(&dir);
    fake.sessions.push(ScriptedTurn::CrashMidTurn {
        delta: "Partial answer".into(),
        request_id: "req-crash".into(),
        action: ThreadApprovalAction::ToolCall {
            tool: "unmapped".into(),
            summary: "Review an opaque effect".into(),
        },
    });
    let thread = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Crash test".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let sup =
        ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.app_db(), &dir.0, fake).unwrap();
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Trigger crash".into(),
        attachments: Vec::new(),
    });
    wait("thread settles to Idle with error item", || {
        let th = ws.store.thread(&thread.id).unwrap();
        let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
        th.status == ThreadStatus::Idle
            && items
                .iter()
                .any(|it| matches!(it.kind, ThreadItemKind::Error { .. }))
    });
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.iter().any(|it| matches!(
        &it.kind,
        ThreadItemKind::AgentMessage {
            streaming: false,
            ..
        }
    )));
    assert!(items.iter().any(|it| matches!(
        &it.kind,
        ThreadItemKind::ToolCall {
            state: ToolItemState::Failed,
            ..
        }
    )));
    assert!(items.iter().any(|it| matches!(
        &it.kind,
        ThreadItemKind::Approval {
            request_id,
            status: ThreadApprovalStatus::Withdrawn,
            ..
        } if request_id == "req-crash"
    )));
}

#[test]
fn pause_for_approval_budget_warning_blocks_thread_on_warning_dimension() {
    let (dir, ws, profile_id) = setup_project("th-pause-warn", true);
    let mut budget = ws.store.budget().unwrap();
    budget.max_agent_runs = 10;
    budget.max_total_tokens = 1_000;
    budget.warning_threshold_percent = 50;
    budget.on_threshold = BudgetAction::PauseForApproval;
    ws.store.save_budget(&budget).unwrap();

    let fake = scripted_in(&dir);
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Halfway".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage {
            turns: 0,
            input_tokens: 300,
            output_tokens: 300,
            total_tokens: 600,
            cost_usd: Some(0.01),
            runtime_seconds: 1,
        },
    });
    let thread = ws
        .store
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Budget warn".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap();
    let sup =
        ThreadSupervisor::spawn(&project::db_path(&dir.0), &dir.app_db(), &dir.0, fake).unwrap();
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Use 600 tokens".into(),
        attachments: Vec::new(),
    });
    wait("thread pauses at warning threshold", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::BudgetExceeded
    });
    let updated = ws.store.thread(&thread.id).unwrap();
    assert_eq!(updated.budget.exhausted, Some(BudgetDimension::Tokens));
    assert!(updated.budget.warning_noticed);

    // A follow-up message must be refused with `thread_budget_exceeded` even though hard
    // limit (1000 tokens) was not yet reached — operator must explicitly extend the limit.
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Try to bypass warning pause".into(),
        attachments: Vec::new(),
    });
    wait("follow-up refused with thread_budget_exceeded", || {
        sup.notices().any(|n| {
            matches!(
                n,
                ThreadNotice::Failed {
                    error: Error::Validation("thread_budget_exceeded"),
                    ..
                }
            )
        })
    });
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().status,
        ThreadStatus::BudgetExceeded
    );
}

#[test]
fn settings_limits_apply_to_a_running_supervisor() {
    let (dir, ws, profile_id) = setup_project("th-limits", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let thread = worktree_thread(&ws, profile_id);
    send_and_settle(&sup, &ws, &thread.id, "First turn", 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 0);

    sup.set_limits(ThreadLimits {
        max_attachments: 1,
        idle_timeout: Duration::from_millis(100),
        ..ThreadLimits::default()
    });
    wait("idle session closes under the new timeout", || {
        fake.sessions.shut_down.load(Ordering::SeqCst) >= 1
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Two files".into(),
        attachments: vec!["a.txt".into(), "b.txt".into()],
    });
    failure_code(&sup, "too_many_attachments");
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
        .create_thread(ThreadCreate {
            profile_id,
            title: Some("Memory test".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: ThreadSkillOverrides::default(),
            instruction_overrides: Default::default(),
        })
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
