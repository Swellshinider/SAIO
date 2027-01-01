use super::*;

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
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: None,
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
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
            permission_mode: None,
            ..Default::default()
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
            permission_mode: None,
            ..Default::default()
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
            permission_mode: None,
            ..Default::default()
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
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Approvals".into()),
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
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
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Stop test".into()),
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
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
    budget.max_agent_runs = Some(1);
    ws.store.save_budget(&budget).unwrap();

    let fake = scripted_in(&dir);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });

    let th_a = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id: profile_id.clone(),
                title: Some("Local A".into()),
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            },
        )
        .unwrap();
    let th_b = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Local B".into()),
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            },
        )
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
    let profile = app_store_of(&ws).agent(&profile_id).unwrap();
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
            permission_mode: None,
            ..Default::default()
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
    let app_store = app_store_of(&ws);
    let sub_note = crate::subagents::build_prompt_note(
        &app_store.agents().unwrap(),
        &app_store.providers().unwrap(),
        ThreadLimits::default().max_concurrent_subagents,
        &default_redactor(),
    );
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
                Some(&sub_note),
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
        provider_id: None,
        model_override: Some("opus".into()),
        effort: ReasoningEffort::Default,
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
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Crash test".into()),
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            },
        )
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
    budget.max_agent_runs = Some(10);
    budget.max_total_tokens = Some(1_000);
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
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Budget warn".into()),
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            },
        )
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
fn direct_chat_runs_without_agents_switches_provider_and_effort_and_approves_plan() {
    let (dir, ws, _) = setup_project("th-direct-chat", true);
    // Delete every configured agent profile from the app database so we prove direct chat
    // depends only on active providers.
    let app_store = app_store_of(&ws);
    for agent in app_store.agents().unwrap() {
        app_store.remove(crate::store::AGENT, &agent.id).unwrap();
    }
    assert!(app_store.agents().unwrap().is_empty());

    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    // Start in Plan mode with Claude Code opus + High effort.
    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id: String::new(),
            provider_id: Some("claude-code".into()),
            model_override: Some("opus".into()),
            effort: ReasoningEffort::High,
            location: ExecutionLocation::Local,
            permission_mode: Some(PermissionMode::Plan),
            ..Default::default()
        },
        text: "Plan the refactor".into(),
        attachments: Vec::new(),
    });
    wait("direct chat thread created and plan turn finished", || {
        ws.store
            .recent_threads(10, false)
            .unwrap()
            .threads
            .first()
            .is_some_and(|t| t.active_turn == 1 && t.status == ThreadStatus::Idle)
    });

    let thread = ws.store.recent_threads(10, false).unwrap().threads[0].clone();
    assert!(thread.is_direct_chat());
    assert_eq!(thread.provider_id, "claude-code");
    assert_eq!(thread.effective_model(), "opus");
    assert_eq!(thread.effort, ReasoningEffort::High);
    assert_eq!(thread.permission_mode, PermissionMode::Plan);

    // Approve plan directly without a build_profile_id -> transitions to Auto on Claude Code.
    let proposal_id = ws
        .store
        .thread_items_lenient(&thread.id)
        .unwrap()
        .0
        .into_iter()
        .find_map(|i| match i.kind {
            ThreadItemKind::PlanProposal { proposal_id, .. } => Some(proposal_id),
            _ => None,
        })
        .expect("plan proposal recorded");
    sup.send(ThreadCommand::ApprovePlan {
        thread_id: thread.id.clone(),
        proposal_id,
        build_profile_id: None,
        note: None,
    });
    wait("plan approved and build turn finished", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    let after_approve = ws.store.thread(&thread.id).unwrap();
    assert_eq!(after_approve.permission_mode, PermissionMode::Auto);

    // Switch provider to Codex (`default`) and effort to Max between turns -> reopens session.
    sup.send(ThreadCommand::UpdateControls {
        thread_id: thread.id.clone(),
        provider_id: Some("codex".into()),
        model_override: Some("default".into()),
        effort: ReasoningEffort::Max,
    });
    wait("controls updated to codex max", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.provider_id == "codex"
            && th.effective_model() == "default"
            && th.effort == ReasoningEffort::Max
            && th.permission_mode == PermissionMode::Ask
    });

    send_and_settle(&sup, &ws, &thread.id, "Continue on Codex", 3);

    let targets = fake.sessions.opened_targets.lock().unwrap().clone();
    assert_eq!(
        targets,
        vec![
            (
                "claude-code".to_owned(),
                "opus".to_owned(),
                ReasoningEffort::High
            ),
            (
                "claude-code".to_owned(),
                "opus".to_owned(),
                ReasoningEffort::High
            ),
            (
                "codex".to_owned(),
                "default".to_owned(),
                ReasoningEffort::XHigh
            ),
        ]
    );
    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].effort, ReasoningEffort::High);
    assert_eq!(turns[2].effort, ReasoningEffort::XHigh);
    assert!(turns[2].text.contains("BEGIN CONVERSATION HISTORY"));
}

#[test]
fn direct_chat_resolves_antigravity_effort_variant_and_clamps_unsupported_effort() {
    let (dir, ws, _) = setup_project("thread-dynamic-models", true);
    let fake = scripted_in(&dir);
    let app_store = Store::open_app(&dir.app_db()).unwrap();
    app_store.set_provider_enabled("antigravity", true).unwrap();
    app_store
        .record_check("antigravity", ProviderStatus::Available, None, Vec::new())
        .unwrap();
    app_store
        .record_models(
            "antigravity",
            vec![ProviderModel {
                id: "gemini-4-neon".into(),
                display_name: "Gemini 4 Neon".into(),
                supported_efforts: vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                default_effort: Some(ReasoningEffort::Medium),
                effort_models: vec![
                    EffortModelVariant {
                        effort: ReasoningEffort::Low,
                        model_id: "gemini-4-neon-low".into(),
                    },
                    EffortModelVariant {
                        effort: ReasoningEffort::Medium,
                        model_id: "gemini-4-neon-medium".into(),
                    },
                    EffortModelVariant {
                        effort: ReasoningEffort::High,
                        model_id: "gemini-4-neon-high".into(),
                    },
                    EffortModelVariant {
                        effort: ReasoningEffort::XHigh,
                        model_id: "gemini-4-neon-xhigh".into(),
                    },
                ],
            }],
        )
        .unwrap();
    app_store.set_provider_enabled("claude-code", true).unwrap();
    app_store
        .record_check("claude-code", ProviderStatus::Available, None, Vec::new())
        .unwrap();
    app_store
        .record_models(
            "claude-code",
            vec![ProviderModel {
                id: "claude-haiku-4-5".into(),
                display_name: "Claude Haiku 4.5".into(),
                supported_efforts: Vec::new(),
                default_effort: None,
                effort_models: Vec::new(),
            }],
        )
        .unwrap();

    let sup = ThreadSupervisor::spawn(
        &dir.0.join(crate::project::DIR).join("saio.db"),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    // Antigravity base model + High effort -> opens with `gemini-4-neon-high` and omitted effort.
    sup.send(ThreadCommand::StartThread {
        input: ThreadCreate {
            profile_id: String::new(),
            provider_id: Some("antigravity".into()),
            model_override: Some("gemini-4-neon".into()),
            effort: ReasoningEffort::High,
            location: ExecutionLocation::Local,
            ..Default::default()
        },
        text: "Hello Antigravity".into(),
        attachments: Vec::new(),
    });
    wait("antigravity turn finished", || {
        ws.store
            .recent_threads(10, false)
            .unwrap()
            .threads
            .first()
            .is_some_and(|t| t.active_turn == 1 && t.status == ThreadStatus::Idle)
    });
    let thread_id = ws.store.recent_threads(10, false).unwrap().threads[0]
        .id
        .clone();

    // Switch to discovered non-reasoning Claude model with High effort -> clamped to Default.
    sup.send(ThreadCommand::UpdateControls {
        thread_id: thread_id.clone(),
        provider_id: Some("claude-code".into()),
        model_override: Some("claude-haiku-4-5".into()),
        effort: ReasoningEffort::High,
    });
    wait("switched to claude-haiku-4-5", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.provider_id == "claude-code" && th.effective_model() == "claude-haiku-4-5"
    });
    send_and_settle(&sup, &ws, &thread_id, "Follow up on Haiku", 2);

    let targets = fake.sessions.opened_targets.lock().unwrap().clone();
    assert_eq!(
        targets,
        vec![
            (
                "antigravity".to_owned(),
                "gemini-4-neon-high".to_owned(),
                ReasoningEffort::Default
            ),
            (
                "claude-code".to_owned(),
                "claude-haiku-4-5".to_owned(),
                ReasoningEffort::Default
            ),
        ]
    );
}
