use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::*;
use crate::subagents::ipc::{
    IpcOp, IpcRequest, IpcResponse, ipc_dir, new_request_id, poll_response, write_request,
};

fn call_ipc(root: &Path, thread_id: &str, token: &str, op: IpcOp) -> IpcResponse {
    let dir = ipc_dir(root, thread_id, false)
        .unwrap()
        .expect("ipc dir active");
    let req_id = new_request_id();
    write_request(
        &dir,
        &IpcRequest {
            request_id: req_id.clone(),
            token: token.to_owned(),
            op,
        },
    )
    .unwrap();
    poll_response(
        &dir,
        &req_id,
        Duration::from_secs(10),
        &AtomicBool::new(false),
    )
    .expect("ipc response")
}

#[test]
fn blocking_subagent_spawn_rolls_up_usage_and_forbids_nesting() {
    let (dir, ws, profile_id) = setup_project("sub-blocking", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    // Parent turn 1 holds open while calling the subagent IPC (simulating an in-flight MCP tool call).
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Delegating exploration...".into()),
    });
    // Subagent turn 1 replies with findings and usage.
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Found auth handler in src/auth.rs:42".into()],
        reasoning: vec![],
        tools: vec![(
            "tc_1".into(),
            "Grep".into(),
            "auth".into(),
            "{\"pattern\":\"auth\"}".into(),
            Some("src/auth.rs:42".into()),
            ToolItemState::Done,
        )],
        files: vec![],
        usage: ThreadUsage {
            turns: 0,
            input_tokens: 120,
            output_tokens: 40,
            total_tokens: 160,
            cost_usd: Some(0.02),
            runtime_seconds: 2,
        },
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Investigate auth".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let parent_token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .expect("parent has subagent token");

    // Parent calls blocking subagent_spawn targeting a cheaper model ("haiku").
    let res = call_ipc(
        &dir.0,
        &thread.id,
        &parent_token,
        IpcOp::Spawn {
            task: "Locate the auth handler".into(),
            title: Some("Codebase Explorer".into()),
            profile: None,
            provider: Some("claude-code".into()),
            model: Some("haiku".into()),
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: false,
            timeout_seconds: Some(10),
        },
    );
    assert!(res.ok, "spawn failed: {res:?}");
    assert_eq!(res.data["status"], "completed");
    assert_eq!(res.data["model"], "haiku");
    assert_eq!(res.data["access"], "read_only");
    let result_text = res.data["result"].as_str().unwrap();
    assert!(result_text.contains("BEGIN SUBAGENT RESULT"));
    assert!(result_text.contains("src/auth.rs:42"));

    // Verify child session NEVER received saio_subagents (no recursive nesting).
    let sub_tokens = fake.sessions.subagents.lock().unwrap().clone();
    assert_eq!(sub_tokens.len(), 2);
    assert!(sub_tokens[0].is_some());
    assert!(sub_tokens[1].is_none());

    // Verify SubagentCard was persisted in parent stream and usage rolled up into parent thread.
    let (parent_items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(
        parent_items
            .iter()
            .any(|it| matches!(it.kind, ThreadItemKind::SubagentCard { .. }))
    );
    let updated_parent = ws.store.thread(&thread.id).unwrap();
    assert!(updated_parent.usage.total_tokens >= 160);

    // Release parent turn cleanly.
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn background_subagents_support_parallel_wait_and_reactive_wakeup() {
    let (dir, ws, profile_id) = setup_project("sub-bg-wakeup", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    // Parent turn 1 holds until we spawn the background subagent.
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Starting background search...".into()),
    });
    // Subagent completes immediately once opened.
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Background analysis complete".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage {
            total_tokens: 50,
            ..ThreadUsage::default()
        },
    });
    // Parent turn 2 is the reactive wakeup turn!
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Thanks, I received the subagent update.".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Run a background check".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let parent_token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    // Spawn in background: returns immediately with status "opening" / "running".
    let spawn = call_ipc(
        &dir.0,
        &thread.id,
        &parent_token,
        IpcOp::Spawn {
            task: "Inspect tests".into(),
            title: Some("BG Explorer".into()),
            profile: None,
            provider: Some("antigravity".into()),
            model: Some("gemini-4-carbon".into()),
            effort: ReasoningEffort::Low,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(spawn.ok, "bg spawn failed: {spawn:?}");
    let sub_id = spawn.data["subagent_id"].as_str().unwrap().to_owned();

    // Wait for subagent to complete while parent is still on turn 1.
    wait("subagent completed", || {
        ws.store
            .subagent(&sub_id)
            .is_ok_and(|s| s.status == SubagentStatus::Completed)
    });

    // Now release parent turn 1 -> supervisor automatically dispatches reactive wakeup turn 2!
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("reactive wakeup completed", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn >= 2 && th.status == ThreadStatus::Idle
    });

    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.iter().any(|it| matches!(
        &it.kind,
        ThreadItemKind::SubagentNotification { subagent_id, status: SubagentStatus::Completed, .. }
            if subagent_id == &sub_id
    )));
    let received = fake.sessions.received_turns.lock().unwrap();
    assert!(
        received
            .iter()
            .any(|t| t.text.contains("Background subagent update")
                && t.text.contains("Background analysis complete"))
    );
}

#[test]
fn plan_mode_denies_write_subagent_and_parallel_writers_require_worktree() {
    let (dir, ws, profile_id) = setup_project("sub-perms", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    // 1. Plan mode thread refuses read_write subagents.
    let mut plan_input = create_input(profile_id.clone(), ExecutionLocation::Local);
    plan_input.permission_mode = Some(PermissionMode::Plan);
    let plan_thread = ws
        .store
        .create_thread_from(&app_store_of(&ws), plan_input)
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: plan_thread.id.clone(),
        text: "Plan changes".into(),
        attachments: Vec::new(),
    });
    wait("plan opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let plan_token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let denied = call_ipc(
        &dir.0,
        &plan_thread.id,
        &plan_token,
        IpcOp::Spawn {
            task: "Edit code".into(),
            title: Some("Sneaky Writer".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(!denied.ok);
    assert_eq!(denied.error_code.as_deref(), Some("subagent_write_denied"));

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("plan settles", || {
        ws.store.thread(&plan_thread.id).unwrap().status == ThreadStatus::Idle
    });

    // 2. Writable thread allows 1 shared writer, refuses 2nd shared writer, allows worktree writer.
    let write_thread = worktree_thread(&ws, profile_id);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    // Parent hold
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    // First writer holds
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    // Worktree writer holds
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: write_thread.id.clone(),
        text: "Parallel build".into(),
        attachments: Vec::new(),
    });
    wait("write parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 2
    });
    let write_token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .get(1)
        .cloned()
        .flatten()
        .unwrap();

    let w1 = call_ipc(
        &dir.0,
        &write_thread.id,
        &write_token,
        IpcOp::Spawn {
            task: "Edit module A".into(),
            title: Some("Writer A".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(w1.ok, "w1 failed: {w1:?}");

    let w2_busy = call_ipc(
        &dir.0,
        &write_thread.id,
        &write_token,
        IpcOp::Spawn {
            task: "Edit module B".into(),
            title: Some("Writer B".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(!w2_busy.ok);
    assert_eq!(
        w2_busy.error_code.as_deref(),
        Some("subagent_workspace_busy")
    );

    // Passing workspace: Worktree succeeds alongside the shared writer!
    let w2_tree = call_ipc(
        &dir.0,
        &write_thread.id,
        &write_token,
        IpcOp::Spawn {
            task: "Edit module B in worktree".into(),
            title: Some("Writer B Tree".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Worktree,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(w2_tree.ok, "w2_tree failed: {w2_tree:?}");
    let w2_id = w2_tree.data["subagent_id"].as_str().unwrap().to_owned();
    wait("worktree recorded", || {
        ws.store
            .subagent(&w2_id)
            .is_ok_and(|s| s.worktree_branch.is_some())
    });

    // Stopping parent cancels all active subagents too.
    sup.send(ThreadCommand::Stop {
        thread_id: write_thread.id.clone(),
    });
    wait("parent and subagents stopped", || {
        ws.store
            .subagent(&w2_id)
            .is_ok_and(|s| s.status == SubagentStatus::Cancelled)
    });
}

#[test]
fn subagent_wait_gathers_parallel_subagents_and_supports_followup_message() {
    let (dir, ws, profile_id) = setup_project("sub-wait-msg", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Result A".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Result B".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Follow-up A2".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Parallel search".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let s1 = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "Search A".into(),
            title: Some("Explorer A".into()),
            profile: None,
            provider: Some("claude-code".into()),
            model: Some("haiku".into()),
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    let s2 = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "Search B".into(),
            title: Some("Explorer B".into()),
            profile: None,
            provider: Some("claude-code".into()),
            model: Some("haiku".into()),
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(s1.ok && s2.ok);
    let id1 = s1.data["subagent_id"].as_str().unwrap().to_owned();
    let id2 = s2.data["subagent_id"].as_str().unwrap().to_owned();

    let gathered = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Wait {
            subagent_ids: vec![id1.clone(), id2.clone()],
            wait_all: true,
            timeout_seconds: Some(10),
        },
    );
    assert!(gathered.ok, "wait failed: {gathered:?}");
    assert_eq!(gathered.data["timed_out"], false);
    let arr = gathered.data["subagents"].as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert!(arr[0]["result"].as_str().unwrap().contains("Result A"));
    assert!(arr[1]["result"].as_str().unwrap().contains("Result B"));

    // Send a blocking follow-up message to Explorer A (reuses its idle live session).
    let followup = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Message {
            subagent_id: id1.clone(),
            message: "Check line numbers too".into(),
            background: false,
            timeout_seconds: Some(10),
        },
    );
    assert!(followup.ok, "followup failed: {followup:?}");
    assert_eq!(followup.data["status"], "completed");
    assert!(
        followup.data["result"]
            .as_str()
            .unwrap()
            .contains("Follow-up A2")
    );

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn subagent_approval_surfaces_inline_on_parent_and_routes_reply() {
    let (dir, ws, _) = setup_project("sub-approval", true);
    let fake = scripted_in(&dir);
    let app_store = app_store_of(&ws);
    // Use Codex profile so default writable mode is `Ask`.
    let mut codex_input = agent_input("Codex Builder", "worker");
    codex_input.model_policy.provider = "codex".into();
    codex_input.model_policy.model = "default".into();
    codex_input.permissions.filesystem.write = true;
    codex_input.permissions.filesystem.delete = true;
    codex_input.permissions.shell_execute = true;
    let codex_profile = app_store.create_agent(codex_input).unwrap();

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let thread = ws
        .store
        .create_thread_from(
            &app_store,
            create_input(codex_profile.id, ExecutionLocation::Local),
        )
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req_edit".into(),
        action: ThreadApprovalAction::WriteFile {
            path: "src/lib.rs".into(),
        },
        description: "Edit src/lib.rs".into(),
        after_approve: "Edited src/lib.rs cleanly".into(),
        after_deny: "Denied edit".into(),
        usage: ThreadUsage::default(),
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Delegate edit".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let spawned = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "Edit src/lib.rs".into(),
            title: Some("Lib Editor".into()),
            profile: None,
            provider: Some("codex".into()),
            model: Some("default".into()),
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(spawned.ok, "spawn failed: {spawned:?}");
    let sub_id = spawned.data["subagent_id"].as_str().unwrap().to_owned();

    // Wait for the subagent's approval item to appear inline on the parent thread.
    let mut routed_req = String::new();
    wait("subagent approval visible on parent", || {
        let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
        for item in items {
            if let ThreadItemKind::Approval {
                request_id,
                status: ThreadApprovalStatus::Pending,
                subagent_id,
                subagent_title,
                ..
            } = item.kind
                && subagent_id.as_deref() == Some(sub_id.as_str())
                && subagent_title.as_deref() == Some("Lib Editor")
            {
                routed_req = request_id;
                return true;
            }
        }
        false
    });

    // Operator approves on the parent thread -> routes to the subagent and completes it!
    sup.send(ThreadCommand::Approve {
        thread_id: thread.id.clone(),
        request_id: routed_req,
    });
    wait("subagent completed after approval", || {
        ws.store
            .subagent(&sub_id)
            .is_ok_and(|s| s.status == SubagentStatus::Completed)
    });
    let finished = ws.store.subagent(&sub_id).unwrap();
    assert!(
        finished
            .result_summary
            .as_deref()
            .unwrap_or("")
            .contains("Edited src/lib.rs cleanly")
    );

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn subagent_message_refuses_write_after_parent_switches_to_plan_mode() {
    let (dir, ws, profile_id) = setup_project("sub-msg-plan", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    // Turn 1 (writable): spawn a ReadWrite subagent that finishes and stays idle.
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["First edit done".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Do edit".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let token1 = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let w = call_ipc(
        &dir.0,
        &thread.id,
        &token1,
        IpcOp::Spawn {
            task: "Edit file".into(),
            title: Some("Writer".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadWrite,
            workspace: SubagentWorkspace::Inherit,
            background: false,
            timeout_seconds: Some(10),
        },
    );
    assert!(w.ok, "initial write subagent failed: {w:?}");
    let sub_id = w.data["subagent_id"].as_str().unwrap().to_owned();

    // Settle parent turn 1, switch parent to Plan mode, then start turn 2.
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent idle after turn 1", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
    sup.send(ThreadCommand::SetPermissionMode {
        thread_id: thread.id.clone(),
        mode: PermissionMode::Plan,
    });
    wait("parent switched to plan", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::Plan
    });

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Now only plan".into(),
        attachments: Vec::new(),
    });
    wait("parent turn 2 opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 3
    });
    let token2 = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|t| t.clone())
        .unwrap();

    // Attempting to message the old writable subagent from Plan mode MUST fail closed.
    let denied = call_ipc(
        &dir.0,
        &thread.id,
        &token2,
        IpcOp::Message {
            subagent_id: sub_id,
            message: "Edit another file anyway".into(),
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(!denied.ok);
    assert_eq!(denied.error_code.as_deref(), Some("subagent_write_denied"));

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn stop_subagent_force_terminates_unresponsive_session_after_grace() {
    let (dir, ws, profile_id) = setup_project("sub-force-stop", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn_with_timeouts(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
        Duration::from_secs(600),
        Duration::from_millis(80),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    // Subagent ignores interrupt (confirm_interrupt: false) — grace timer must force-stop it!
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: false,
        initial_delta: None,
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Start stubborn subagent".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let s = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "Hang forever".into(),
            title: Some("Stubborn".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    assert!(s.ok);
    let sub_id = s.data["subagent_id"].as_str().unwrap().to_owned();
    wait("subagent running", || {
        ws.store
            .subagent(&sub_id)
            .is_ok_and(|r| r.status == SubagentStatus::Running)
    });

    sup.send(ThreadCommand::StopSubagent {
        thread_id: thread.id.clone(),
        subagent_id: sub_id.clone(),
    });
    wait("stubborn subagent force cancelled", || {
        ws.store
            .subagent(&sub_id)
            .is_ok_and(|r| r.status == SubagentStatus::Cancelled)
    });

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
}

#[test]
fn subagent_wait_all_does_not_enqueue_duplicate_reactive_wakeup() {
    let (dir, ws, profile_id) = setup_project("sub-wait-no-dup", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Fast A".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });
    fake.sessions.push(ScriptedTurn::Reply {
        deltas: vec!["Fast B".into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage::default(),
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Gather A and B".into(),
        attachments: Vec::new(),
    });
    wait("parent opened", || {
        fake.sessions.opened.load(Ordering::SeqCst) >= 1
    });
    let token = fake
        .sessions
        .subagents
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();

    let s1 = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "A".into(),
            title: Some("A".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    let s2 = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Spawn {
            task: "B".into(),
            title: Some("B".into()),
            profile: None,
            provider: None,
            model: None,
            effort: ReasoningEffort::Default,
            access: SubagentAccess::ReadOnly,
            workspace: SubagentWorkspace::Inherit,
            background: true,
            timeout_seconds: None,
        },
    );
    let id1 = s1.data["subagent_id"].as_str().unwrap().to_owned();
    let id2 = s2.data["subagent_id"].as_str().unwrap().to_owned();

    let gathered = call_ipc(
        &dir.0,
        &thread.id,
        &token,
        IpcOp::Wait {
            subagent_ids: vec![id1, id2],
            wait_all: true,
            timeout_seconds: Some(10),
        },
    );
    assert!(gathered.ok);

    // Release parent turn 1 -> NO reactive wakeup turn 2 should fire!
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("parent settles", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Idle
    });
    std::thread::sleep(Duration::from_millis(150));
    let th = ws.store.thread(&thread.id).unwrap();
    assert_eq!(
        th.active_turn, 1,
        "subagent_wait(all) should not trigger a duplicate reactive wakeup turn"
    );
}
