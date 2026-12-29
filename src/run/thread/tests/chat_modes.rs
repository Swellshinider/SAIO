use super::*;

fn spawn_sup(dir: &Scratch, fake: Arc<Scripted>) -> ThreadSupervisor {
    let app_db = project::tests::app_db_beside(&dir.0);
    ThreadSupervisor::spawn(&project::db_path(&dir.0), &app_db, &dir.0, fake).unwrap()
}

fn direct_input(chat_mode: ChatMode, location: ExecutionLocation) -> ThreadCreate {
    ThreadCreate {
        profile_id: String::new(),
        provider_id: Some("claude-code".into()),
        model_override: Some("sonnet".into()),
        location,
        chat_mode,
        ..Default::default()
    }
}

#[test]
fn config_mode_start_forces_read_only_local_attaches_mcp_and_emits_notice() {
    let (dir, ws, _profile_id) = setup_project("th-config-start", true);
    let app_store = app_store_of(&ws);
    app_store
        .create_skill(
            SkillInput {
                name: "global-coding-skill".into(),
                description: String::new(),
                category: String::new(),
                tags: Vec::new(),
                content: "Always run cargo clippy.".into(),
                activation: SkillActivation::Global,
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    app_store
        .create_instruction(AgentInstructionInput {
            name: "global-coding-inst".into(),
            description: String::new(),
            content: "Follow Rust 2024 idioms.".into(),
            activation: SkillActivation::Global,
            priority: 0,
        })
        .unwrap();

    let fake = scripted_in(&dir);
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Configured your role.".into()],
        reasoning: vec![],
        tools: vec![(
            "call-cfg-1".into(),
            "mcp__saio_config__saio_save_role".into(),
            "save role".into(),
            "{}".into(),
            Some("saved".into()),
            ToolItemState::Done,
        )],
        files: vec![],
        usage: ThreadUsage {
            total_tokens: 40,
            ..ThreadUsage::default()
        },
    });
    let sup = spawn_sup(&dir, fake.clone());

    sup.send(ThreadCommand::StartThread {
        input: direct_input(ChatMode::Config, ExecutionLocation::Worktree),
        text: "Add a qa role".into(),
        attachments: vec![],
    });

    let mut thread_id = None;
    let mut config_changed_notices = 0usize;
    wait(
        "config thread completes and emits SaioConfigChanged",
        || {
            for notice in sup.notices() {
                match notice {
                    ThreadNotice::Created(id) => thread_id = Some(id),
                    ThreadNotice::SaioConfigChanged => config_changed_notices += 1,
                    _ => {}
                }
            }
            thread_id
                .as_deref()
                .and_then(|id| ws.store.thread(id).ok())
                .is_some_and(|th| th.status == ThreadStatus::Idle && th.active_turn == 1)
                && config_changed_notices >= 2
        },
    );

    let id = thread_id.unwrap();
    let thread = ws.store.thread(&id).unwrap();
    assert_eq!(thread.chat_mode, ChatMode::Config);
    assert_eq!(thread.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(thread.location, ExecutionLocation::Local);
    assert!(thread.worktree_branch.is_none());

    // Session opened with ReadOnly, memory=false, and config_mcp=Some(app_db parent).
    assert_eq!(
        *fake.sessions.opened_modes.lock().unwrap(),
        vec![PermissionMode::ReadOnly]
    );
    assert_eq!(*fake.sessions.memory.lock().unwrap(), vec![false]);
    let expected_cfg_dir = project::tests::app_db_beside(&dir.0)
        .parent()
        .unwrap()
        .to_path_buf();
    assert_eq!(fake.sessions.config_mcp(), vec![Some(expected_cfg_dir)]);

    // Preamble contains PROMPT_NOTE and excludes project coding skills/instructions.
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns.len(), 1);
    assert!(turns[0].text.contains(crate::config_mcp::PROMPT_NOTE));
    assert!(!turns[0].text.contains("global-coding-skill"));
    assert!(!turns[0].text.contains("global-coding-inst"));

    // No PlanProposal emitted.
    let (items, _) = ws.store.thread_items_lenient(&id).unwrap();
    assert!(
        !items
            .iter()
            .any(|i| matches!(i.kind, ThreadItemKind::PlanProposal { .. }))
    );
}

#[test]
fn help_mode_start_forces_read_only_local_no_mcp_and_injects_help_reference() {
    let (dir, ws, _profile_id) = setup_project("th-help-start", true);
    let fake = scripted_in(&dir);
    let sup = spawn_sup(&dir, fake.clone());

    sup.send(ThreadCommand::StartThread {
        input: direct_input(ChatMode::Help, ExecutionLocation::Worktree),
        text: "Where is zoom configured?".into(),
        attachments: vec![],
    });

    let mut thread_id = None;
    let mut saw_config_changed = false;
    wait("help thread completes", || {
        for notice in sup.notices() {
            match notice {
                ThreadNotice::Created(id) => thread_id = Some(id),
                ThreadNotice::SaioConfigChanged => saw_config_changed = true,
                _ => {}
            }
        }
        thread_id
            .as_deref()
            .and_then(|id| ws.store.thread(id).ok())
            .is_some_and(|th| th.status == ThreadStatus::Idle && th.active_turn == 1)
    });

    assert!(!saw_config_changed);
    let id = thread_id.unwrap();
    let thread = ws.store.thread(&id).unwrap();
    assert_eq!(thread.chat_mode, ChatMode::Help);
    assert_eq!(thread.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(thread.location, ExecutionLocation::Local);
    assert_eq!(*fake.sessions.memory.lock().unwrap(), vec![false]);
    assert_eq!(fake.sessions.config_mcp(), vec![None]);

    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns.len(), 1);
    assert!(turns[0].text.contains("BEGIN SAIO HELP REFERENCE"));
    assert!(turns[0].text.contains("Where is zoom configured?"));
}

#[test]
fn switching_chat_modes_reopens_session_with_history_and_right_mcp() {
    let (dir, ws, _profile_id) = setup_project("th-switch-modes", true);
    let fake = scripted_in(&dir);
    let sup = spawn_sup(&dir, fake.clone());

    // Turn 1: Project mode.
    sup.send(ThreadCommand::StartThread {
        input: direct_input(ChatMode::Project, ExecutionLocation::Local),
        text: "Inspect main.rs".into(),
        attachments: vec![],
    });
    let mut thread_id = None;
    wait("turn 1 settles", || {
        for notice in sup.notices() {
            if let ThreadNotice::Created(id) = notice {
                thread_id = Some(id);
            }
        }
        thread_id
            .as_deref()
            .and_then(|id| ws.store.thread(id).ok())
            .is_some_and(|th| th.status == ThreadStatus::Idle && th.active_turn == 1)
    });
    let id = thread_id.unwrap();
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);

    // Switch to Config mode: closes existing session.
    sup.send(ThreadCommand::SetChatMode {
        thread_id: id.clone(),
        mode: ChatMode::Config,
    });
    wait("switched to Config", || {
        let th = ws.store.thread(&id).unwrap();
        th.chat_mode == ChatMode::Config
            && th.permission_mode == PermissionMode::ReadOnly
            && fake.sessions.shut_down.load(Ordering::SeqCst) == 1
    });

    // Turn 2 in Config mode: opens new session with config_mcp, memory=false, and prior history.
    send_and_settle(&sup, &ws, &id, "Enable dark theme", 2);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
    {
        let turns = fake.sessions.received_turns.lock().unwrap();
        assert!(turns[1].text.contains(crate::config_mcp::PROMPT_NOTE));
        assert!(turns[1].text.contains("BEGIN CONVERSATION HISTORY"));
        assert!(turns[1].text.contains("Inspect main.rs"));
    }

    // Switch to Help mode: closes Config session.
    sup.send(ThreadCommand::SetChatMode {
        thread_id: id.clone(),
        mode: ChatMode::Help,
    });
    wait("switched to Help", || {
        let th = ws.store.thread(&id).unwrap();
        th.chat_mode == ChatMode::Help
            && th.permission_mode == PermissionMode::ReadOnly
            && fake.sessions.shut_down.load(Ordering::SeqCst) == 2
    });

    // Turn 3 in Help mode: opens new session with config_mcp=None and Help Reference.
    send_and_settle(&sup, &ws, &id, "How do triggers work?", 3);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 3);
    {
        let turns = fake.sessions.received_turns.lock().unwrap();
        assert!(turns[2].text.contains("BEGIN SAIO HELP REFERENCE"));
        assert!(turns[2].text.contains("BEGIN CONVERSATION HISTORY"));
    }

    // Switch back to Project via SetChatMode: restores default permission mode (Auto for Claude).
    sup.send(ThreadCommand::SetChatMode {
        thread_id: id.clone(),
        mode: ChatMode::Project,
    });
    wait("switched back to Project", || {
        let th = ws.store.thread(&id).unwrap();
        th.chat_mode == ChatMode::Project
            && th.permission_mode == PermissionMode::Auto
            && fake.sessions.shut_down.load(Ordering::SeqCst) == 3
    });

    send_and_settle(&sup, &ws, &id, "Back to coding", 4);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 4);

    let cfg_mcps = fake.sessions.config_mcp();
    assert_eq!(cfg_mcps.len(), 4);
    assert!(cfg_mcps[0].is_none());
    assert!(cfg_mcps[1].is_some());
    assert!(cfg_mcps[2].is_none());
    assert!(cfg_mcps[3].is_none());

    let memories = fake.sessions.memory.lock().unwrap().clone();
    assert_eq!(memories, vec![true, false, false, true]);
}
