use super::*;

#[test]
fn conversation_mode_follows_profile_and_refreshes_legacy_modes_between_turns() {
    let (dir, ws, profile_id) = setup_project("th-profile-mode", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let mut thread = worktree_thread(&ws, profile_id.clone());
    thread.permission_mode = PermissionMode::Ask;
    ws.store.save_thread(&thread).unwrap();
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-auto".into(),
        action: ThreadApprovalAction::WriteFile {
            path: "src/app.rs".into(),
        },
        description: "Write within profile permissions".into(),
        after_approve: "Written".into(),
        after_deny: "Denied".into(),
        usage: ThreadUsage::default(),
    });
    send_and_settle(&sup, &ws, &thread.id, "Allowed write", 1);
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().permission_mode,
        PermissionMode::Auto
    );
    assert!(
        fake.sessions
            .replies
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.request_id == "req-auto" && r.approved)
    );

    let app_store = Store::open_app(&dir.app_db()).unwrap();
    let profile = app_store.agent(&profile_id).unwrap();
    let mut input = AgentInput::from_profile(&profile);
    input.permissions.filesystem.write = false;
    input.permissions.filesystem.delete = false;
    input.permissions.shell_execute = false;
    app_store.update_agent(&profile_id, input).unwrap();
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-read-only".into(),
        action: ThreadApprovalAction::WriteFile {
            path: "src/app.rs".into(),
        },
        description: "Write outside profile permissions".into(),
        after_approve: "Written".into(),
        after_deny: "Denied".into(),
        usage: ThreadUsage::default(),
    });
    send_and_settle(&sup, &ws, &thread.id, "Read only", 2);
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().permission_mode,
        PermissionMode::ReadOnly
    );
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
    assert!(
        fake.sessions
            .replies
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.request_id == "req-read-only" && !r.approved)
    );
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns[0].permission_mode, PermissionMode::Auto);
    assert_eq!(turns[1].permission_mode, PermissionMode::ReadOnly);
    assert!(turns[1].text.contains("-----BEGIN CONVERSATION HISTORY "));
}

#[test]
fn profile_changes_apply_to_queued_turns_without_changing_the_running_turn() {
    let (dir, ws, profile_id) = setup_project("queued-profile-mode", true);
    let fake = scripted_in(&dir);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let thread = worktree_thread(&ws, profile_id.clone());
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Running with write permission".into(),
        attachments: Vec::new(),
    });
    wait("first turn runs", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    let app_store = Store::open_app(&dir.app_db()).unwrap();
    let mut input = AgentInput::from_profile(&app_store.agent(&profile_id).unwrap());
    input.permissions.filesystem.write = false;
    input.permissions.filesystem.delete = false;
    input.permissions.shell_execute = false;
    app_store.update_agent(&profile_id, input).unwrap();
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Next turn reads only".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("follow-up queued", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().permission_mode,
        PermissionMode::Auto
    );
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("queued turn completes", || {
        let thread = ws.store.thread(&thread.id).unwrap();
        thread.active_turn == 2 && thread.status == ThreadStatus::Idle
    });
    let thread = ws.store.thread(&thread.id).unwrap();
    assert_eq!(thread.permission_mode, PermissionMode::ReadOnly);
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns[0].permission_mode, PermissionMode::Auto);
    assert_eq!(turns[1].permission_mode, PermissionMode::ReadOnly);
}

#[test]
fn queued_messages_auto_dispatch_in_fifo_order_with_edit_remove_redaction_and_limit() {
    let (dir, ws, profile_id) = setup_project("queued-fifo", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    // The queue length comes from App Settings.
    let max_queued = 5;
    sup.set_limits(ThreadLimits {
        max_queued,
        ..ThreadLimits::default()
    });
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Queue FIFO".into()),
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

    // Turn 1 waits on an inline approval so the thread stays active while we manipulate the queue.
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-hold-1".into(),
        action: ThreadApprovalAction::ToolCall {
            tool: "unmapped".into(),
            summary: "Review an opaque effect".into(),
        },
        description: "Write lib.rs".into(),
        after_approve: "Turn 1 done".into(),
        after_deny: "Denied".into(),
        usage: ThreadUsage::default(),
    });
    // Turns 2 and 3 will be auto-dispatched from the queue.
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Turn 2 done".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Turn 3 done".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "First turn".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 awaiting approval", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::AwaitingApproval
    });

    // Enqueue with a secret token to confirm redaction happens before saving to SQLite.
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Use key sk-ant-secret12345678901234567890".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Drop me".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Third original".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("3 queued messages saved", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 3
    });

    let saved = ws.store.thread(&thread.id).unwrap();
    assert!(!saved.queued_messages[0].text.contains("sk-ant-secret"));
    assert!(
        saved.queued_messages[0]
            .text
            .contains(crate::run::redact::REDACTED)
    );
    let drop_id = saved.queued_messages[1].id.clone();
    let edit_id = saved.queued_messages[2].id.clone();

    // Fill up to the configured limit, then verify one more fails with `queue_full`.
    for idx in 3..max_queued {
        sup.send(ThreadCommand::QueueMessage {
            thread_id: thread.id.clone(),
            text: format!("Extra {idx}"),
            attachments: Vec::new(),
            auto_send_if_idle: true,
        });
    }
    wait("queue reaches max", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == max_queued
    });
    // Drain prior notices before asserting the `queue_full` failure.
    for _ in sup.notices() {}
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Overflow message".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("queue_full restores draft", || {
        sup.notices().any(|n| {
            matches!(
                n,
                ThreadNotice::Failed {
                    error: Error::Validation("queue_full"),
                    restore_text: Some(ref t),
                    ..
                } if t == "Overflow message"
            )
        })
    });

    // Remove the extra items and "Drop me", and edit the remaining second message.
    let snapshot = ws.store.thread(&thread.id).unwrap();
    for extra in &snapshot.queued_messages[3..] {
        sup.send(ThreadCommand::RemoveQueuedMessage {
            thread_id: thread.id.clone(),
            message_id: extra.id.clone(),
        });
    }
    sup.send(ThreadCommand::RemoveQueuedMessage {
        thread_id: thread.id.clone(),
        message_id: drop_id,
    });
    sup.send(ThreadCommand::UpdateQueuedMessage {
        thread_id: thread.id.clone(),
        message_id: edit_id.clone(),
        text: "Third edited".into(),
    });
    wait("queue edited down to 2 items", || {
        let q = &ws.store.thread(&thread.id).unwrap().queued_messages;
        q.len() == 2 && q[1].id == edit_id && q[1].text == "Third edited"
    });

    // Approving turn 1 finishes it cleanly and auto-dispatches turns 2 and 3 in FIFO order.
    sup.send(ThreadCommand::Approve {
        thread_id: thread.id.clone(),
        request_id: "req-hold-1".into(),
    });
    wait("all 3 turns completed and queue drained", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::Idle && th.active_turn == 3 && th.queued_messages.is_empty()
    });

    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns.len(), 3);
    assert!(turns[1].text.contains(crate::run::redact::REDACTED));
    assert!(!turns[1].text.contains("sk-ant-secret"));
    assert_eq!(turns[2].text, "Third edited");
}

#[test]
fn queued_messages_pause_on_stop_failure_budget_and_preserve_item_on_failed_dispatch() {
    let (dir, ws, profile_id) = setup_project("queued-pause", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let mut thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id: profile_id.clone(),
                title: Some("Pause tests".into()),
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
    // Allow 3 turns initially so we can test Stop, Fail, and BudgetExceeded in sequence.
    thread.budget.max_turns = Some(3);
    ws.store.save_thread(&thread).unwrap();

    // 1. Stop pauses the queue without dispatching.
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Working...".into()),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Turn 1".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "After stop".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("queued 1 message", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("turn 1 interrupted and queue stayed paused", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::Interrupted && th.queued_messages.len() == 1
    });
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 1);

    // 2. Atomic pop safety: if another Local turn blocks dispatch, front item stays in queue.
    let other_local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Other local".into()),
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
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: other_local.id.clone(),
        text: "Hold local".into(),
        attachments: Vec::new(),
    });
    wait("other local active", || {
        ws.store.thread(&other_local.id).unwrap().status == ThreadStatus::Running
    });
    for _ in sup.notices() {}
    sup.send(ThreadCommand::SendNextQueued {
        thread_id: thread.id.clone(),
    });
    failure_code(&sup, "local_turn_active");
    let after_blocked = ws.store.thread(&thread.id).unwrap();
    assert_eq!(after_blocked.queued_messages.len(), 1);
    assert_eq!(after_blocked.queued_messages[0].text, "After stop");

    // Release other local thread.
    sup.send(ThreadCommand::Stop {
        thread_id: other_local.id.clone(),
    });
    wait("other local stopped", || {
        ws.store.thread(&other_local.id).unwrap().status == ThreadStatus::Interrupted
    });

    // 3. Manual SendNextQueued resumes and fails (TurnFailed) -> remaining queue stays paused,
    // and `QueueMessage { auto_send_if_idle: true }` does NOT auto-dispatch after failure.
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Queued behind failing turn".into(),
        attachments: Vec::new(),
        auto_send_if_idle: false,
    });
    wait("2 items queued", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 2
    });
    fake.sessions.push(ScriptedTurn::Fail {
        code: "turn_failed",
        detail: Some("boom".into()),
        usage: None,
    });
    sup.send(ThreadCommand::SendNextQueued {
        thread_id: thread.id.clone(),
    });
    wait("turn 2 failed, item 2 paused", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2
            && th.status == ThreadStatus::Idle
            && th.queued_messages.len() == 1
            && th.queued_messages[0].text == "Queued behind failing turn"
    });
    // Even with empty queue after clear, `auto_send_if_idle: true` stays queued after failure.
    sup.send(ThreadCommand::ClearQueue {
        thread_id: thread.id.clone(),
    });
    wait("queue cleared", || {
        ws.store
            .thread(&thread.id)
            .unwrap()
            .queued_messages
            .is_empty()
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Must stay queued after failure".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("stayed queued after failed last turn", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::Idle && th.queued_messages.len() == 1
    });
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 2);

    // 4. BudgetExceeded pauses the queue; ExtendBudget keeps it paused until SendNextQueued.
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Wait for budget extend".into(),
        attachments: Vec::new(),
        auto_send_if_idle: false,
    });
    wait("2 queued before turn 3", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 2
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Turn 3 ok".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    sup.send(ThreadCommand::SendNextQueued {
        thread_id: thread.id.clone(),
    });
    wait("turn 3 hits max_turns=3 and pauses remaining queue", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 3
            && th.status == ThreadStatus::BudgetExceeded
            && th.queued_messages.len() == 1
            && th.queued_messages[0].text == "Wait for budget extend"
    });
    sup.send(ThreadCommand::ExtendBudget {
        thread_id: thread.id.clone(),
        dimension: BudgetDimension::Turns,
        delta: 5,
    });
    wait(
        "budget extended, thread idle with queue still paused",
        || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.status == ThreadStatus::Idle && th.queued_messages.len() == 1
        },
    );
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 3);

    // 5. Explicit SendNextQueued dispatches turn 4; then idle `auto_send_if_idle: true` on
    // a clean idle thread with empty queue dispatches turn 5 immediately.
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Turn 4 ok".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    sup.send(ThreadCommand::SendNextQueued {
        thread_id: thread.id.clone(),
    });
    wait("turn 4 done and queue empty", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 4 && th.status == ThreadStatus::Idle && th.queued_messages.is_empty()
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Turn 5 ok".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Idle race dispatch".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("idle race dispatched turn 5", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 5 && th.status == ThreadStatus::Idle && th.queued_messages.is_empty()
    });
}

#[test]
fn stop_racing_turn_completed_pauses_queue_and_edge_cases_hold() {
    let (dir, ws, profile_id) = setup_project("queued-stop-race", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id: profile_id.clone(),
                title: Some("Stop race".into()),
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

    // 1. Stop racing with a client that finishes naturally (`TurnCompleted`) MUST NOT
    // auto-dispatch the queued message, and must also pause a subsequent `auto_send_if_idle`.
    fake.sessions.push(ScriptedTurn::CompleteOnInterrupt {
        initial_delta: Some("Finishing right as Stop arrives...".into()),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Turn 1".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Must NOT auto-dispatch after Stop race".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("1 queued", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("turn 1 completed cleanly while queue stayed paused", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::Idle && th.active_turn == 1 && th.queued_messages.len() == 1
    });
    // Give the supervisor loop a brief window to prove no turn 2 was started.
    std::thread::sleep(Duration::from_millis(50));
    let th_after_race = ws.store.thread(&thread.id).unwrap();
    assert_eq!(th_after_race.active_turn, 1);
    assert_eq!(th_after_race.queued_messages.len(), 1);
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 1);

    // 2. UpdateQueuedMessage redacts secrets, rejects empty, and rejects missing IDs.
    let qid = th_after_race.queued_messages[0].id.clone();
    sup.send(ThreadCommand::UpdateQueuedMessage {
        thread_id: thread.id.clone(),
        message_id: qid.clone(),
        text: "Token sk-ant-secret99999999999999999999".into(),
    });
    wait("updated message redacted", || {
        ws.store.thread(&thread.id).unwrap().queued_messages[0]
            .text
            .contains(crate::run::redact::REDACTED)
    });
    assert!(
        !ws.store.thread(&thread.id).unwrap().queued_messages[0]
            .text
            .contains("sk-ant-secret")
    );
    for _ in sup.notices() {}
    sup.send(ThreadCommand::UpdateQueuedMessage {
        thread_id: thread.id.clone(),
        message_id: qid.clone(),
        text: "   ".into(),
    });
    failure_code(&sup, "empty_message");
    sup.send(ThreadCommand::UpdateQueuedMessage {
        thread_id: thread.id.clone(),
        message_id: "qm-missing".into(),
        text: "Nope".into(),
    });
    failure_code(&sup, "not_found");

    // 3. SessionClosed mid-turn pauses any queued messages without auto-dispatch.
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Wait behind crash".into(),
        attachments: Vec::new(),
        auto_send_if_idle: false,
    });
    wait("2 queued before crash", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 2
    });
    fake.sessions.push(ScriptedTurn::CrashMidTurn {
        delta: "Crashing...".into(),
        request_id: "req-crash".into(),
        action: ThreadApprovalAction::WriteFile {
            path: "src/lib.rs".into(),
        },
    });
    sup.send(ThreadCommand::SendNextQueued {
        thread_id: thread.id.clone(),
    });
    wait(
        "turn 2 failed on crash and remaining queued item stayed paused",
        || {
            let th = ws.store.thread(&thread.id).unwrap();
            th.active_turn == 2
                && th.status == ThreadStatus::Idle
                && th.queued_messages.len() == 1
                && th.queued_messages[0].text == "Wait behind crash"
        },
    );
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 2);

    // 4. Local thread `auto_send_if_idle: true` enqueues gracefully (instead of failing
    // with `local_turn_active`) when another Local thread holds the checkout.
    let other_local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Holding local".into()),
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
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: other_local.id.clone(),
        text: "Occupy local".into(),
        attachments: Vec::new(),
    });
    wait("other local running", || {
        ws.store.thread(&other_local.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::ClearQueue {
        thread_id: thread.id.clone(),
    });
    wait("cleared queue on first local", || {
        ws.store
            .thread(&thread.id)
            .unwrap()
            .queued_messages
            .is_empty()
    });
    // Clear paused state isn't even needed — make a fresh idle Local thread to test fast path.
    let fresh_local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id: thread.profile_id.clone(),
                title: Some("Fresh local".into()),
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
    sup.send(ThreadCommand::QueueMessage {
        thread_id: fresh_local.id.clone(),
        text: "Gracefully queued while other local runs".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("fresh local queued without local_turn_active error", || {
        let th = ws.store.thread(&fresh_local.id).unwrap();
        th.status == ThreadStatus::Idle
            && th.queued_messages.len() == 1
            && th.queued_messages[0].text == "Gracefully queued while other local runs"
    });

    // 5. Archiving via ThreadSupervisor clears leftover queued messages.
    sup.send(ThreadCommand::Archive {
        thread_id: fresh_local.id.clone(),
    });
    wait("archived and queue cleared", || {
        let th = ws.store.thread(&fresh_local.id).unwrap();
        th.archived && th.queued_messages.is_empty()
    });

    // 6. Shutdown while a turn is active with a queued message never pops the queued message.
    sup.send(ThreadCommand::QueueMessage {
        thread_id: other_local.id.clone(),
        text: "Survive shutdown".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("other local has 1 queued", || {
        ws.store
            .thread(&other_local.id)
            .unwrap()
            .queued_messages
            .len()
            == 1
    });
    // Release the held turn right as we request shutdown to exercise the Shutdown x TurnCompleted race.
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    sup.request_shutdown();
    drop(sup);
    let after_shutdown = ws.store.thread(&other_local.id).unwrap();
    assert_eq!(after_shutdown.active_turn, 1);
    assert_eq!(after_shutdown.queued_messages.len(), 1);
    assert_eq!(after_shutdown.queued_messages[0].text, "Survive shutdown");
}

#[test]
fn a_turn_end_that_cannot_be_saved_does_not_dispatch_the_queue() {
    let (dir, ws, profile_id) = setup_project("turn-end-save", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let input = create_input(profile_id, ExecutionLocation::Local);
    let thread = ws
        .store
        .create_thread_from(&app_store_of(&ws), input)
        .unwrap();
    // The turn summary is part of the turn-end save, so refusing it fails that save.
    rusqlite::Connection::open(project::db_path(&dir.0))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_summary BEFORE INSERT ON docs \
                 WHEN NEW.kind = 'thread_item' AND NEW.data LIKE '%\"type\":\"turn_summary\"%' \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Turn 1".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Next".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("message queued", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("the turn-end save fails", || {
        sup.notices()
            .any(|n| matches!(n, ThreadNotice::Failed { .. }))
    });

    assert_eq!(
        ws.store.thread(&thread.id).unwrap().queued_messages.len(),
        1
    );
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 1);
}
