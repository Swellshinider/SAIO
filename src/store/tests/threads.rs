use super::*;

#[test]
fn threads_crud_controls_archive_lenient_listing_and_crash_recovery() {
    let store = memory();
    let ro_agent = store
        .create_agent(agent_input("Planner", "planner"))
        .unwrap();
    let mut rw_input = agent_input("Builder", "worker");
    rw_input.permissions.filesystem.write = true;
    let rw_agent = store.create_agent(rw_input).unwrap();

    // Default permission mode follows profile write capability.
    let mut th_ro = store
        .create_thread(ThreadCreate {
            profile_id: ro_agent.id.clone(),
            title: None,
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(th_ro.permission_mode, PermissionMode::ReadOnly);
    assert!(th_ro.title_is_default);
    assert_eq!(th_ro.base_branch, None);
    let mut old_thread = serde_json::to_value(&th_ro).unwrap();
    old_thread.as_object_mut().unwrap().remove("base_branch");
    let restored: Thread = serde_json::from_value(old_thread.clone()).unwrap();
    assert_eq!(restored, th_ro);
    store.put(THREAD, &th_ro.id, &old_thread).unwrap();
    assert_eq!(store.thread(&th_ro.id).unwrap(), th_ro);

    let mut th_rw = store
        .create_thread(ThreadCreate {
            profile_id: rw_agent.id.clone(),
            title: Some("  Fix parser\u{1b}[31m  ".into()),
            model_override: Some("opus".into()),
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(th_rw.permission_mode, PermissionMode::Auto);
    let mut codex = rw_agent.clone();
    codex.model_policy.provider = "codex".into();
    assert_eq!(PermissionMode::default_for(&codex), PermissionMode::Ask);
    assert_eq!(th_rw.title, "Fix parser");
    assert_eq!(th_rw.effective_model(), "opus");
    let mut legacy = serde_json::to_value(&th_rw).unwrap();
    legacy["permission_mode"] = serde_json::json!("ask");
    let restored: Thread = serde_json::from_value(legacy).unwrap();
    assert_eq!(restored.permission_mode, PermissionMode::Ask);
    store.save_thread(&restored).unwrap();

    // Between-turn control updates work while Idle.
    th_rw = store.update_thread_controls(&th_rw.id, None).unwrap();
    assert_eq!(th_rw.permission_mode, PermissionMode::Auto);
    assert_eq!(th_rw.effective_model(), "sonnet");

    // Rename works and rejects blank titles.
    assert_eq!(
        store.rename_thread(&th_rw.id, "   ").unwrap_err(),
        Error::Validation("title_required")
    );
    th_rw = store.rename_thread(&th_rw.id, "Renamed thread").unwrap();
    assert_eq!(th_rw.title, "Renamed thread");

    // Simulate active Local thread with streaming item + pending approval.
    th_rw.status = ThreadStatus::AwaitingApproval;
    th_rw.active_turn = 1;
    store.save_thread(&th_rw).unwrap();
    assert!(store.has_active_thread().unwrap());
    assert!(store.has_active_local_thread(None).unwrap());
    assert!(!store.has_active_local_thread(Some(&th_rw.id)).unwrap());

    // Controls and archive are refused while active.
    assert_eq!(
        store.update_thread_controls(&th_rw.id, None).unwrap_err(),
        Error::Validation("thread_active")
    );
    assert_eq!(
        store.archive_thread(&th_rw.id).unwrap_err(),
        Error::Validation("thread_active")
    );

    let now = store.now().unwrap();
    store
        .save_thread_item(&ThreadItem {
            id: "ti-1".into(),
            thread_id: th_rw.id.clone(),
            turn: 1,
            seq: 1,
            created_at: now.clone(),
            kind: ThreadItemKind::AgentMessage {
                text: "partial".into(),
                streaming: true,
            },
        })
        .unwrap();
    store
        .save_thread_item(&ThreadItem {
            id: "ti-2".into(),
            thread_id: th_rw.id.clone(),
            turn: 1,
            seq: 2,
            created_at: now,
            kind: ThreadItemKind::Approval {
                request_id: "req-1".into(),
                turn: 1,
                action: ThreadApprovalAction::WriteFile {
                    path: "src/lib.rs".into(),
                },
                description: "Write src/lib.rs".into(),
                status: ThreadApprovalStatus::Pending,
                decided_at: None,
                reason: None,
                subagent_id: None,
                subagent_title: None,
            },
        })
        .unwrap();

    // Corrupted thread doc is skipped leniently in active_threads and recent_threads
    // without inflating `total` or consuming `limit`.
    store.put_raw(THREAD, "th-broken", "{not-json");
    let active = store.active_threads().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, th_rw.id);
    let recent = store.recent_threads(10, false).unwrap();
    assert_eq!(recent.threads.len(), 2);
    assert_eq!(recent.total, 2);
    assert_eq!(recent.skipped, 1);
    let limited = store.recent_threads(2, false).unwrap();
    assert_eq!(limited.threads.len(), 2);
    assert_eq!(limited.total, 2);

    // Crash recovery interrupts active threads, closes streaming items, withdraws approvals,
    // and clears stale non-resumable session refs even on idle threads.
    th_ro.session = Some(ThreadSessionRef {
        provider: "claude-code".into(),
        session_id: "ext-stale".into(),
        client_version: None,
        resumable: false,
    });
    store.save_thread(&th_ro).unwrap();
    let interrupted = store.interrupt_threads().unwrap();
    assert_eq!(interrupted, vec![th_rw.id.clone()]);
    assert!(!store.has_active_thread().unwrap());
    assert!(store.thread(&th_ro.id).unwrap().session.is_none());
    let recovered = store.thread(&th_rw.id).unwrap();
    assert_eq!(recovered.status, ThreadStatus::Interrupted);
    let (items, _) = store.thread_items_lenient(&th_rw.id).unwrap();
    assert!(matches!(
        items[0].kind,
        ThreadItemKind::AgentMessage {
            streaming: false,
            ..
        }
    ));
    assert!(matches!(
        items[1].kind,
        ThreadItemKind::Approval {
            status: ThreadApprovalStatus::Withdrawn,
            ..
        }
    ));

    // Multi-dimension budget exhaustion: extending one dimension keeps BudgetExceeded
    // pointing at the remaining exhausted dimension until all exceeded limits are extended.
    let mut over = recovered;
    over.budget.max_turns = Some(10);
    over.budget.max_total_tokens = Some(1_000);
    over.usage.turns = 10;
    over.usage.total_tokens = 1_000;
    over.budget.exhausted = Some(BudgetDimension::Turns);
    over.status = ThreadStatus::BudgetExceeded;
    store.save_thread(&over).unwrap();
    let still_over = store
        .extend_thread_budget(&over.id, BudgetDimension::Turns, 5)
        .unwrap();
    assert_eq!(still_over.status, ThreadStatus::BudgetExceeded);
    assert_eq!(still_over.budget.exhausted, Some(BudgetDimension::Tokens));
    assert_eq!(still_over.usage.turns, over.usage.turns);
    assert_eq!(still_over.budget.max_turns, Some(15));

    let extended = store
        .extend_thread_budget(&over.id, BudgetDimension::Tokens, 100_000)
        .unwrap();
    assert_eq!(extended.status, ThreadStatus::Idle);
    assert_eq!(extended.budget.exhausted, None);

    // Archiving hides from default recent listing and blocks further mutations.
    let archived = store.archive_thread(&th_ro.id).unwrap();
    assert!(archived.archived);
    assert_eq!(archived.status, ThreadStatus::Archived);
    assert_eq!(store.recent_threads(10, false).unwrap().threads.len(), 1);
    assert_eq!(
        store.rename_thread(&th_ro.id, "nope").unwrap_err(),
        Error::Validation("thread_archived")
    );
}

#[test]
fn a_stored_stage_card_is_left_out_of_the_transcript_and_deleted_with_it() {
    let store = memory();
    let agent = store.create_agent(agent_input("Chat", "worker")).unwrap();
    let thread = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let row = serde_json::json!({
        "id": "ti-old",
        "thread_id": thread.id,
        "turn": 1,
        "seq": 1,
        "created_at": "2026-12-09T08:00:00Z",
        "kind": {"type": "guide_stage", "index": 0, "total": 1, "title": "Plan",
                 "gate": false, "status": "done"},
    });
    store.put(THREAD_ITEM, "ti-old", &row).unwrap();
    let (items, skipped) = store.thread_items_lenient(&thread.id).unwrap();
    assert!(items.is_empty());
    assert_eq!(skipped, 0, "no unreadable-item notice");

    store.delete_thread(&thread.id).unwrap();
    let left: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM docs WHERE id = 'ti-old'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(left, 0, "deleting removes the hidden row too");
}

#[test]
fn threads_for_task_lists_only_non_archived_linked_threads() {
    let store = memory();
    let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
    let task_a = store.create_task(task_input("Task A")).unwrap();
    let task_b = store.create_task(task_input("Task B")).unwrap();

    let th_a1 = store
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            title: Some("First A".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: Some(task_a.id.clone()),
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let th_a2 = store
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            title: Some("Archived A".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: Some(task_a.id.clone()),
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    store.archive_thread(&th_a2.id).unwrap();
    let _th_b = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: Some("For B".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: Some(task_b.id.clone()),
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();

    let linked = store.threads_for_task(&task_a.id).unwrap();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].id, th_a1.id);
}

#[test]
fn queued_messages_backward_compat_preserved_on_interrupt_and_cleared_on_archive() {
    let store = memory();
    let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
    let mut th = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: Some("Queued thread".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    assert!(th.queued_messages.is_empty());

    // JSON without `queued_messages` deserializes with an empty queue.
    let mut legacy = serde_json::to_value(&th).unwrap();
    legacy.as_object_mut().unwrap().remove("queued_messages");
    let decoded: Thread = serde_json::from_value(legacy).unwrap();
    assert!(decoded.queued_messages.is_empty());

    // Active thread with queued messages preserves them on crash/startup recovery.
    th.status = ThreadStatus::Running;
    th.queued_messages = vec![
        QueuedMessage {
            id: "qm-1".into(),
            text: "First queued".into(),
            attachments: Vec::new(),
            created_at: store.now().unwrap(),
        },
        QueuedMessage {
            id: "qm-2".into(),
            text: "Second queued".into(),
            attachments: Vec::new(),
            created_at: store.now().unwrap(),
        },
    ];
    store.save_thread(&th).unwrap();
    let interrupted = store.interrupt_threads().unwrap();
    assert_eq!(interrupted, vec![th.id.clone()]);
    let after_interrupt = store.thread(&th.id).unwrap();
    assert_eq!(after_interrupt.status, ThreadStatus::Interrupted);
    assert_eq!(after_interrupt.queued_messages.len(), 2);
    assert_eq!(after_interrupt.queued_messages[0].text, "First queued");
    assert_eq!(after_interrupt.queued_messages[1].text, "Second queued");

    // Archiving clears any leftover queued messages.
    let archived = store.archive_thread(&th.id).unwrap();
    assert!(archived.archived);
    assert!(archived.queued_messages.is_empty());
}

#[test]
fn unarchive_restores_idle_or_budget_exceeded_and_refuses_active_threads() {
    let store = memory();
    let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
    let mut th = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: Some("Restorable".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();

    // Refuses non-archived thread.
    assert_eq!(
        store.unarchive_thread(&th.id).unwrap_err(),
        Error::Validation("invalid_state")
    );

    // Normal archive -> restore -> Idle.
    store.archive_thread(&th.id).unwrap();
    assert_eq!(
        store
            .recent_threads(usize::MAX, true)
            .unwrap()
            .threads
            .iter()
            .filter(|t| t.archived)
            .count(),
        1
    );
    let restored = store.unarchive_thread(&th.id).unwrap();
    assert!(!restored.archived);
    assert_eq!(restored.status, ThreadStatus::Idle);
    assert_eq!(
        store
            .recent_threads(usize::MAX, true)
            .unwrap()
            .threads
            .iter()
            .filter(|t| t.archived)
            .count(),
        0
    );

    // Budget-exhausted thread archived -> restore -> BudgetExceeded.
    th = store.thread(&th.id).unwrap();
    th.budget.exhausted = Some(BudgetDimension::Turns);
    th.status = ThreadStatus::BudgetExceeded;
    store.save_thread(&th).unwrap();
    store.archive_thread(&th.id).unwrap();
    let restored_budget = store.unarchive_thread(&th.id).unwrap();
    assert!(!restored_budget.archived);
    assert_eq!(restored_budget.status, ThreadStatus::BudgetExceeded);
}

#[test]
fn search_project_matches_threads_messages_tasks_runs_and_redacts_snippets() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Builder", "worker"))
        .unwrap();
    let task = store
        .create_task(TaskInput {
            title: "Implement search bar".into(),
            description: "Add sidebar filter and archive restore".into(),
            acceptance_criteria: vec!["Works offline".into()],
            priority: Priority::High,
            labels: vec!["ui".into(), "history".into()],
        })
        .unwrap();
    let active_th = store
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            title: Some("Sidebar redesign".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: Some(task.id.clone()),
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let archived_th = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: Some("Old billing discussion".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    store
            .save_thread_item(&ThreadItem {
                id: "ti-secret".into(),
                thread_id: active_th.id.clone(),
                turn: 1,
                seq: 1,
                created_at: store.now().unwrap(),
                kind: ThreadItemKind::AgentMessage {
                    text: "Investigated \u{202E}zephyr token=sk-ant-api03-1234567890abcdefghijklmnop in logs".into(),
                    streaming: false,
                },
            })
            .unwrap();
    store.archive_thread(&archived_th.id).unwrap();
    // Insert a corrupt row to verify lenient skipping.
    store
        .conn
        .execute(
            "INSERT INTO docs (kind, id, data) VALUES (?1, ?2, ?3)",
            params![THREAD_ITEM, "ti-bad", "{not json"],
        )
        .unwrap();

    // Message body search finds active thread with redacted, sanitized snippet.
    let hits = store
        .search_project("zephyr", &SearchOptions::default())
        .unwrap();
    assert_eq!(hits.threads.len(), 1);
    assert_eq!(hits.threads[0].id, active_th.id);
    let snippet = hits.threads[0].snippet.as_deref().unwrap();
    assert!(snippet.contains("zephyr"));
    assert!(snippet.contains("[redacted]"));
    assert!(!snippet.contains("sk-ant-api03-"));
    assert!(!snippet.contains('\u{202E}'));

    // Archived filtering respected.
    let excl = store
        .search_project(
            "billing",
            &SearchOptions {
                thread_filter: ThreadSearchFilter::ActiveOnly,
                ..SearchOptions::default()
            },
        )
        .unwrap();
    assert!(excl.threads.is_empty());
    let incl = store
        .search_project("billing", &SearchOptions::default())
        .unwrap();
    assert_eq!(incl.threads.len(), 1);
    assert!(incl.threads[0].archived);

    // Task search matches description and labels.
    let task_hits = store
        .search_project("archive restore", &SearchOptions::default())
        .unwrap();
    assert_eq!(task_hits.tasks.len(), 1);
    assert_eq!(task_hits.tasks[0].id, task.id);
    assert!(task_hits.tasks[0].snippet.is_some());
}

#[test]
fn search_handles_expanding_unicode_snippets_non_ascii_prefilter_and_archived_limit() {
    let store = memory();
    let agent = store
        .create_agent(agent_input("Builder", "worker"))
        .unwrap();

    // 1. Expanding lowercase character (`İ` -> 2 chars) before match must never panic.
    let th_uni = store
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            title: Some("Unicode test".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let expanding = format!("{} needle AÇÃO", "İ".repeat(130));
    store
        .save_thread_item(&ThreadItem {
            id: "ti-uni".into(),
            thread_id: th_uni.id.clone(),
            turn: 1,
            seq: 1,
            created_at: store.now().unwrap(),
            kind: ThreadItemKind::AgentMessage {
                text: expanding,
                streaming: false,
            },
        })
        .unwrap();
    let needle_hits = store
        .search_project("needle", &SearchOptions::default())
        .unwrap();
    assert_eq!(needle_hits.threads.len(), 1);
    assert!(
        needle_hits.threads[0]
            .snippet
            .as_deref()
            .unwrap()
            .contains("needle")
    );

    // 2. Non-ASCII uppercase message (`AÇÃO`) is found when searching lowercase (`ação`).
    let acao_hits = store
        .search_project("ação", &SearchOptions::default())
        .unwrap();
    assert_eq!(acao_hits.threads.len(), 1);
    assert_eq!(acao_hits.threads[0].id, th_uni.id);

    // 3. ArchivedOnly filter applies BEFORE limit_per_kind so newer live threads cannot hide
    // older archived hits.
    let old_archived = store
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            title: Some("Shared keyword archived".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    store.archive_thread(&old_archived.id).unwrap();
    for idx in 0..6 {
        store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some(format!("Shared keyword live {idx}")),
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            })
            .unwrap();
    }
    let archived_only = store
        .search_project(
            "shared keyword",
            &SearchOptions {
                thread_filter: ThreadSearchFilter::ArchivedOnly,
                include_messages: true,
                limit_per_kind: 3,
            },
        )
        .unwrap();
    assert_eq!(archived_only.threads.len(), 1);
    assert_eq!(archived_only.threads[0].id, old_archived.id);
}

#[test]
fn delete_removes_the_thread_and_its_transcript_only() {
    let store = memory();
    let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
    let new_thread = || {
        store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: None,
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            })
            .unwrap()
    };
    let (gone, kept) = (new_thread(), new_thread());
    for (id, thread) in [("ti-gone", &gone), ("ti-kept", &kept)] {
        store
            .save_thread_item(&ThreadItem {
                id: id.into(),
                thread_id: thread.id.clone(),
                turn: 1,
                seq: 1,
                created_at: store.now().unwrap(),
                kind: ThreadItemKind::AgentMessage {
                    text: "hi".into(),
                    streaming: false,
                },
            })
            .unwrap();
    }

    store.delete_thread(&gone.id).unwrap();
    assert_eq!(store.thread(&gone.id).unwrap_err(), Error::NotFound);
    assert!(store.thread_items_lenient(&gone.id).unwrap().0.is_empty());
    assert_eq!(store.thread_items_lenient(&kept.id).unwrap().0.len(), 1);
    assert_eq!(store.delete_thread(&gone.id).unwrap_err(), Error::NotFound);

    // An archived thread can be deleted too; an active one cannot.
    store.archive_thread(&kept.id).unwrap();
    store.delete_thread(&kept.id).unwrap();
    let mut running = new_thread();
    running.status = ThreadStatus::Running;
    store.save_thread(&running).unwrap();
    assert_eq!(
        store.delete_thread(&running.id).unwrap_err(),
        Error::Validation("thread_active")
    );
    assert!(store.thread(&running.id).is_ok());
}

#[test]
fn build_thread_respects_plan_mode_and_stays_fail_closed_for_read_only_profiles() {
    let store = memory();
    let mut ro_input = agent_input("Reader", "reviewer");
    ro_input.permissions.filesystem.write = false;
    ro_input.permissions.filesystem.delete = false;
    ro_input.permissions.shell_execute = false;
    let ro_agent = store.create_agent(ro_input).unwrap();

    // Starting in Plan mode is allowed even on a read-only profile.
    let th_plan = store
        .create_thread(ThreadCreate {
            profile_id: ro_agent.id.clone(),
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: Some(PermissionMode::Plan),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(th_plan.permission_mode, PermissionMode::Plan);

    // Updating model controls preserves Plan mode.
    let updated = store
        .update_thread_controls(&th_plan.id, Some("opus".into()))
        .unwrap();
    assert_eq!(updated.permission_mode, PermissionMode::Plan);

    // Asking for Auto on a read-only profile stays ReadOnly (fail-closed).
    let th_auto_attempt = store
        .create_thread(ThreadCreate {
            profile_id: ro_agent.id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: Some(PermissionMode::Auto),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(th_auto_attempt.permission_mode, PermissionMode::ReadOnly);
}
