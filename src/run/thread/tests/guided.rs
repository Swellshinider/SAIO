use super::*;

// ---- Guided conversations -------------------------------------------------------------

/// A project with the seeded agents and flows; the thread runs on the seeded Builder.
fn guide_project(label: &str) -> (Scratch, project::Workspace, String, String) {
    let dir = Scratch::new(label);
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    crate::run::fake::ready_app_db(&dir);
    crate::defaults::seed(&ws.store).unwrap();
    let builder = ws
        .store
        .agents()
        .unwrap()
        .into_iter()
        .find(|a| a.name == "Builder")
        .unwrap();
    let guided = ws
        .store
        .flows()
        .unwrap()
        .into_iter()
        .find(|f| f.name.starts_with("Guided:"))
        .unwrap();
    (dir, ws, builder.id, guided.id)
}

fn guide_thread(ws: &project::Workspace, profile_id: &str) -> Thread {
    ws.store
        .create_thread(ThreadCreate {
            profile_id: profile_id.into(),
            title: Some("Guided".into()),
            model_override: None,
            permission_mode: Some(PermissionMode::Ask),
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        })
        .unwrap()
}

fn guide_of(ws: &project::Workspace, thread_id: &str) -> ThreadGuide {
    ws.store.thread(thread_id).unwrap().guide.unwrap()
}

/// `(index, status)` of every stage card, in transcript order.
fn stage_cards(ws: &project::Workspace, thread_id: &str) -> Vec<(usize, GuideStatus)> {
    let (mut items, _) = ws.store.thread_items_lenient(thread_id).unwrap();
    items.sort_by_key(|i| i.seq);
    items
        .into_iter()
        .filter_map(|i| match i.kind {
            ThreadItemKind::GuideStage { index, status, .. } => Some((index, status)),
            _ => None,
        })
        .collect()
}

fn guide_cmd(thread_id: &str, action: GuideAction) -> ThreadCommand {
    ThreadCommand::Guide {
        thread_id: thread_id.into(),
        action,
    }
}

fn approve(ws: &project::Workspace, thread_id: &str) -> ThreadCommand {
    guide_cmd(
        thread_id,
        GuideAction::Approve {
            item_id: guide_of(ws, thread_id).item_id.unwrap(),
        },
    )
}

fn start_guide(thread_id: &str, flow_id: &str, text: &str) -> ThreadCommand {
    guide_cmd(
        thread_id,
        GuideAction::Start {
            flow_id: flow_id.into(),
            text: text.into(),
            attachments: Vec::new(),
        },
    )
}

fn spawn_guide_sup(dir: &Scratch, fake: &Arc<Scripted>) -> ThreadSupervisor {
    ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap()
}

fn settled(ws: &project::Workspace, id: &str, status: GuideStatus) -> bool {
    let th = ws.store.thread(id).unwrap();
    th.status == ThreadStatus::Idle && th.guide.is_some_and(|g| g.status == status)
}

fn request_changes(ws: &project::Workspace, thread_id: &str, text: &str) -> ThreadCommand {
    guide_cmd(
        thread_id,
        GuideAction::RequestChanges {
            item_id: guide_of(ws, thread_id).item_id.unwrap(),
            text: text.into(),
        },
    )
}

#[test]
fn guided_plan_revisions_repeat_the_planning_brief_and_require_a_fresh_gate() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-revise-plan");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "Add dark mode"));
    wait("first plan waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let mut old_card = guide_of(&ws, &thread.id).item_id.unwrap();
    for (turn, text) in [(2, "  Preserve the current colors  "), (3, "Include tests")] {
        let stale_approval = approve(&ws, &thread.id);
        sup.send(request_changes(&ws, &thread.id, text));
        wait("revision waits for approval", || {
            ws.store.thread(&thread.id).unwrap().active_turn == turn
                && settled(&ws, &thread.id, GuideStatus::Waiting)
        });
        let guide = guide_of(&ws, &thread.id);
        assert_eq!(guide.current, 1);
        assert_ne!(guide.item_id.as_ref(), Some(&old_card));
        sup.send(stale_approval);
        failure_code(&sup, "guide_state");
        assert_eq!(guide_of(&ws, &thread.id), guide);
        {
            let turns = fake.sessions.received_turns.lock().unwrap();
            let message = &turns.last().unwrap().text;
            assert!(message.starts_with(text.trim()));
            assert!(message.contains("Stage 1/4: Plan"));
            assert!(message.contains("Do not change any files in this stage."));
            assert!(!turns.iter().any(|t| t.text.contains("Stage 3/4: Build")));
        }
        sup.send(guide_cmd(
            &thread.id,
            GuideAction::RequestChanges {
                item_id: old_card,
                text: "Stale request".into(),
            },
        ));
        failure_code(&sup, "guide_state");
        old_card = guide.item_id.unwrap();
    }
    assert_eq!(ws.store.thread(&thread.id).unwrap().usage.turns, 3);
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    let operator: Vec<_> = items
        .iter()
        .filter_map(|item| match &item.kind {
            ThreadItemKind::OperatorMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        operator,
        vec![
            "Add dark mode",
            "Preserve the current colors",
            "Include tests"
        ]
    );
    sup.send(approve(&ws, &thread.id));
    wait("approved revision runs build and review", || {
        settled(&ws, &thread.id, GuideStatus::Done)
    });
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 5);
}

#[test]
fn invalid_revision_text_and_pre_dispatch_failures_leave_the_gate_unchanged() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-revise-invalid");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("plan waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let before = guide_of(&ws, &thread.id);
    for text in [
        " \n ".to_owned(),
        "é".repeat(crate::run::report::MAX_ANSWER + 1),
    ] {
        sup.send(request_changes(&ws, &thread.id, &text));
        failure_code(&sup, "invalid_answer");
        assert_eq!(guide_of(&ws, &thread.id), before);
    }
    let mut blocked = ws.store.thread(&thread.id).unwrap();
    blocked.budget.max_turns = blocked.usage.turns;
    ws.store.save_thread(&blocked).unwrap();
    sup.send(request_changes(&ws, &thread.id, "Include tests"));
    failure_code(&sup, "thread_budget_exceeded");
    assert_eq!(guide_of(&ws, &thread.id), before);
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 1);
}

#[test]
fn failed_revision_send_pauses_the_planner_and_continue_returns_to_approval() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-revise-send-fail");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("plan waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let feedback = format!(
        "{}AFTER_THREE_THOUSAND{}",
        "a".repeat(3_100),
        "b".repeat(880)
    );
    assert_eq!(feedback.chars().count(), 4_000);
    *fake.sessions.send_error.lock().unwrap() = Some("turn_failed");
    sup.send(request_changes(&ws, &thread.id, &feedback));
    failure_code(&sup, "turn_failed");
    wait("failed revision pauses planning", || {
        settled(&ws, &thread.id, GuideStatus::Paused)
    });
    assert_eq!(guide_of(&ws, &thread.id).current, 0);
    assert_eq!(
        guide_of(&ws, &thread.id).revision.as_deref(),
        Some(feedback.as_str())
    );
    sup.send(approve(&ws, &thread.id));
    failure_code(&sup, "guide_state");
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("retried revision waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    assert!(guide_of(&ws, &thread.id).revision.is_none());
    let turns = fake.sessions.received_turns.lock().unwrap();
    let message = &turns.last().unwrap().text;
    assert!(message.contains("Stage 1/4: Plan"));
    assert!(message.contains(&feedback));
    assert!(!turns.iter().any(|t| t.text.contains("Stage 3/4: Build")));
}

#[test]
fn interrupted_revision_keeps_full_feedback_across_reopening_and_side_chat() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-revise-reopen");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("plan waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let feedback = format!(
        "{}CANARY_AFTER_3000{}end",
        "x ".repeat(1_600),
        "y ".repeat(390)
    );
    assert_eq!(feedback.chars().count(), 4_000);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(request_changes(&ws, &thread.id, &feedback));
    wait("revision runs", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("revision pauses", || {
        let thread = ws.store.thread(&thread.id).unwrap();
        thread.status == ThreadStatus::Interrupted
            && thread
                .guide
                .is_some_and(|guide| guide.status == GuideStatus::Paused)
    });
    assert_eq!(
        guide_of(&ws, &thread.id).revision.as_deref(),
        Some(feedback.trim())
    );
    drop(sup);
    let sup = spawn_guide_sup(&dir, &fake);
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "A separate side conversation".into(),
        attachments: Vec::new(),
    });
    wait("side chat ends", || {
        let thread = ws.store.thread(&thread.id).unwrap();
        thread.active_turn == 3 && thread.status == ThreadStatus::Idle
    });
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("continued revision waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    let posted = items.iter().filter(|item| {
        matches!(&item.kind, ThreadItemKind::OperatorMessage { text, .. } if text == feedback.trim())
    });
    assert_eq!(
        posted.count(),
        1,
        "Continue does not post the feedback again"
    );
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert!(turns.last().unwrap().text.starts_with(feedback.trim()));
    assert!(turns.last().unwrap().text.contains("Stage 1/4: Plan"));
    assert!(guide_of(&ws, &thread.id).revision.is_none());
}

#[test]
fn a_running_revision_refuses_approval_and_duplicate_requests() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-revise-busy");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("plan waits for approval", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let command = request_changes(&ws, &thread.id, "Revise this plan");
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(command.clone());
    wait("revision starts", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(command);
    failure_code(&sup, "guide_state");
    sup.send(approve(&ws, &thread.id));
    failure_code(&sup, "guide_state");
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("revision finishes at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 2);
}

#[test]
fn guided_conversation_runs_plan_gate_build_review_with_clean_stored_messages() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-happy");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);

    sup.send(start_guide(&thread.id, &flow_id, "Add dark mode"));
    wait("plan ends at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    let guide = guide_of(&ws, &thread.id);
    assert_eq!((guide.current, guide.stages.len()), (1, 4));
    assert!(guide.stages[1].gate);
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Done), (1, GuideStatus::Waiting)]
    );
    {
        let turns = fake.sessions.received_turns.lock().unwrap();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].text.contains("Add dark mode"));
        assert!(turns[0].text.contains("Stage 1/4: Plan"));
    }

    // Chatting while the gate waits does not move the guide.
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "One more thing".into(),
        attachments: Vec::new(),
    });
    wait("side chat ends", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    assert_eq!(guide_of(&ws, &thread.id).current, 1);
    assert_eq!(guide_of(&ws, &thread.id).status, GuideStatus::Waiting);

    sup.send(approve(&ws, &thread.id));
    wait("review ends the guide", || {
        settled(&ws, &thread.id, GuideStatus::Done)
    });
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 4);
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![
            (0, GuideStatus::Done),
            (1, GuideStatus::Done),
            (2, GuideStatus::Done),
            (3, GuideStatus::Done)
        ]
    );
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[1].text, "One more thing");
    assert!(turns[2].text.starts_with("Stage 3/4: Build"));
    assert!(turns[3].text.starts_with("Stage 4/4: Review"));
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    let operator: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.kind {
            ThreadItemKind::OperatorMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(operator, vec!["Add dark mode", "One more thing"]);
}

#[test]
fn start_guided_creates_a_guided_thread_and_an_empty_text_uses_only_the_stage_prompt() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-start");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    sup.send(ThreadCommand::StartGuided {
        input: ThreadCreate {
            profile_id,
            title: None,
            model_override: None,
            permission_mode: Some(PermissionMode::Ask),
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
        },
        flow_id,
        text: String::new(),
        attachments: Vec::new(),
    });
    wait("guided thread reaches the gate", || {
        ws.store
            .recent_threads(10, true)
            .unwrap()
            .threads
            .first()
            .is_some_and(|t| settled(&ws, &t.id, GuideStatus::Waiting))
    });
    let id = ws.store.recent_threads(10, true).unwrap().threads[0]
        .id
        .clone();
    assert_eq!(
        ws.store.thread(&id).unwrap().title,
        "Guided: plan, approve, build, review"
    );
    let (items, _) = ws.store.thread_items_lenient(&id).unwrap();
    assert!(
        !items
            .iter()
            .any(|i| matches!(i.kind, ThreadItemKind::OperatorMessage { .. }))
    );
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert!(turns[0].text.contains("Stage 1/4: Plan"));
}

#[test]
fn guide_refusals_flow_not_guided_guide_active_and_guide_state() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-refusals");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    let plain = ws
        .store
        .flows()
        .unwrap()
        .into_iter()
        .find(|f| !f.name.starts_with("Guided:"))
        .unwrap();

    sup.send(start_guide(&thread.id, &plain.id, "x"));
    failure_code(&sup, "flow_not_guided");
    assert!(ws.store.thread(&thread.id).unwrap().guide.is_none());

    // No guide yet: nothing to approve, continue or cancel.
    for action in [
        GuideAction::Approve {
            item_id: "missing".into(),
        },
        GuideAction::Continue,
        GuideAction::Cancel,
    ] {
        sup.send(guide_cmd(&thread.id, action));
        failure_code(&sup, "guide_state");
    }

    sup.send(start_guide(&thread.id, &flow_id, "go"));
    wait("waiting at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    sup.send(start_guide(&thread.id, &flow_id, "again"));
    failure_code(&sup, "guide_active");
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    failure_code(&sup, "guide_state");
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 1);
}

#[test]
fn an_interrupted_stage_pauses_the_guide_and_continue_runs_it_again() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-pause");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Working...".into()),
    });
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("stage 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    assert_eq!(guide_of(&ws, &thread.id).status, GuideStatus::Running);
    // Cancel waits for the turn to stop.
    sup.send(guide_cmd(&thread.id, GuideAction::Cancel));
    failure_code(&sup, "guide_state");
    sup.send(ThreadCommand::Stop {
        thread_id: thread.id.clone(),
    });
    wait("guide paused", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::Interrupted
            && th.guide.is_some_and(|g| g.status == GuideStatus::Paused)
    });
    assert_eq!(guide_of(&ws, &thread.id).current, 0);
    assert_eq!(stage_cards(&ws, &thread.id), vec![(0, GuideStatus::Paused)]);

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("stage 1 runs again and reaches the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    // The paused card ran again instead of a second card being added.
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Done), (1, GuideStatus::Waiting)]
    );
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert!(turns.last().unwrap().text.contains("Stage 1/4: Plan"));
}

#[test]
fn a_failed_stage_pauses_the_guide() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-fail");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    fake.sessions.push(ScriptedTurn::Fail {
        code: "turn_failed",
        detail: None,
        usage: None,
    });
    sup.send(start_guide(&thread.id, &flow_id, ""));
    wait("guide paused by the failure", || {
        settled(&ws, &thread.id, GuideStatus::Paused)
    });
    assert_eq!(stage_cards(&ws, &thread.id), vec![(0, GuideStatus::Paused)]);
}

#[test]
fn a_queued_message_after_a_stage_advances_the_guide_and_pauses_it_so_the_queue_runs() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-queue");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("stage 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Also check the docs".into(),
        attachments: Vec::new(),
        auto_send_if_idle: true,
    });
    wait("message queued", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("queue ran and the guide waits paused", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2
            && th.status == ThreadStatus::Idle
            && th.queued_messages.is_empty()
            && th.guide.is_some_and(|g| g.status == GuideStatus::Paused)
    });
    // The finished stage is done, the next one (the gate) is where Continue picks up.
    assert_eq!(guide_of(&ws, &thread.id).current, 1);
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Done), (1, GuideStatus::Paused)]
    );
    assert_eq!(
        fake.sessions.received_turns.lock().unwrap()[1].text,
        "Also check the docs"
    );

    // Continue at a gate waits for Approve instead of sending anything.
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("gate waits", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 2);
}

#[test]
fn cancel_ends_the_guide_and_the_conversation_stays_a_normal_chat() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-cancel");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, "go"));
    wait("waiting at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    sup.send(guide_cmd(&thread.id, GuideAction::Cancel));
    wait("cancelled", || {
        settled(&ws, &thread.id, GuideStatus::Cancelled)
    });
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Done), (1, GuideStatus::Cancelled)]
    );
    sup.send(approve(&ws, &thread.id));
    failure_code(&sup, "guide_state");
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Just chat".into(),
        attachments: Vec::new(),
    });
    wait("plain chat turn", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    assert_eq!(guide_of(&ws, &thread.id).status, GuideStatus::Cancelled);
    // A cancelled guide can be replaced by a new one.
    sup.send(start_guide(&thread.id, &flow_id, "again"));
    wait("new guide waits at its gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });
    assert_eq!(ws.store.thread(&thread.id).unwrap().active_turn, 3);
}

#[test]
fn a_budget_stop_after_a_finished_stage_parks_the_guide_at_the_next_stage() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-budget");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let mut thread = guide_thread(&ws, &profile_id);
    thread.budget.max_turns = 1;
    ws.store.save_thread(&thread).unwrap();

    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("budget stop after the plan", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.status == ThreadStatus::BudgetExceeded
            && th.guide.is_some_and(|g| g.status == GuideStatus::Paused)
    });
    // The finished stage is not run again: the guide waits at the next one.
    assert_eq!(guide_of(&ws, &thread.id).current, 1);
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Done), (1, GuideStatus::Paused)]
    );
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 1);
}

#[test]
fn a_failed_send_after_approve_pauses_at_the_next_stage_and_continue_runs_it() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-approve-send-fail");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    sup.send(start_guide(&thread.id, &flow_id, ""));
    wait("waiting at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });

    *fake.sessions.send_error.lock().unwrap() = Some("turn_failed");
    sup.send(approve(&ws, &thread.id));
    failure_code(&sup, "turn_failed");
    wait("paused at the build stage", || {
        settled(&ws, &thread.id, GuideStatus::Paused)
    });
    assert_eq!(guide_of(&ws, &thread.id).current, 2);
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![
            (0, GuideStatus::Done),
            (1, GuideStatus::Done),
            (2, GuideStatus::Paused)
        ]
    );

    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("the guide runs to its end", || {
        settled(&ws, &thread.id, GuideStatus::Done)
    });
    let turns = fake.sessions.received_turns.lock().unwrap();
    assert!(turns.iter().any(|t| t.text.contains("Stage 3/4: Build")));
    assert!(turns.last().unwrap().text.contains("Stage 4/4: Review"));
}

#[test]
fn a_continued_stage_card_lists_after_the_messages_sent_while_it_was_paused() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-card-seq");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    fake.sessions.push(ScriptedTurn::Fail {
        code: "turn_failed",
        detail: None,
        usage: None,
    });
    sup.send(start_guide(&thread.id, &flow_id, ""));
    wait("paused by the failure", || {
        settled(&ws, &thread.id, GuideStatus::Paused)
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "chat while paused".into(),
        attachments: Vec::new(),
    });
    wait("side chat ends", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    sup.send(guide_cmd(&thread.id, GuideAction::Continue));
    wait("plan reruns and waits at the gate", || {
        settled(&ws, &thread.id, GuideStatus::Waiting)
    });

    let (mut items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    items.sort_by_key(|i| i.seq);
    let at =
        |find: &dyn Fn(&ThreadItemKind) -> bool| items.iter().position(|i| find(&i.kind)).unwrap();
    let chat = at(
        &|k| matches!(k, ThreadItemKind::OperatorMessage { text, .. } if text == "chat while paused"),
    );
    let card = at(&|k| matches!(k, ThreadItemKind::GuideStage { index: 0, .. }));
    assert!(card > chat);
}

#[test]
fn a_turn_end_that_cannot_be_saved_does_not_advance_the_guide() {
    let (dir, ws, profile_id, flow_id) = guide_project("guide-atomic");
    let fake = scripted_in(&dir);
    let sup = spawn_guide_sup(&dir, &fake);
    let thread = guide_thread(&ws, &profile_id);
    // The turn summary is part of the turn-end save, so refusing it fails that save.
    rusqlite::Connection::open(project::db_path(&dir.0))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_summary BEFORE INSERT ON docs \
                 WHEN NEW.kind = 'thread_item' AND NEW.data LIKE '%\"type\":\"turn_summary\"%' \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    sup.send(start_guide(&thread.id, &flow_id, "Plan it"));
    wait("the turn-end save fails", || {
        sup.notices()
            .any(|n| matches!(n, ThreadNotice::Failed { .. }))
    });
    // Nothing moved on: the guide is still on its stage and no further turn was sent.
    let guide = guide_of(&ws, &thread.id);
    assert_eq!((guide.current, guide.status), (0, GuideStatus::Running));
    assert_eq!(
        stage_cards(&ws, &thread.id),
        vec![(0, GuideStatus::Running)]
    );
    assert_eq!(fake.sessions.received_turns.lock().unwrap().len(), 1);
}

#[test]
fn without_an_app_database_a_start_is_refused_and_the_other_commands_still_work() {
    let (dir, ws, profile_id) = setup_project("th-no-app-db", true);
    let fake = scripted_in(&dir);
    // The parent of the app database is a file, so it cannot be created.
    let blocker = dir.0.join("blocker");
    std::fs::write(&blocker, "").unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &blocker.join("saio.db"),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let thread = guide_thread(&ws, &profile_id);

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "provider_not_runnable");
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived", || ws.store.thread(&thread.id).unwrap().archived);
}

#[test]
fn stage_kind_snapshots_sanitized_gate_brief_only_for_gates() {
    let mut guide = ThreadGuide {
        flow_id: "wf-1".into(),
        flow_name: "Guided".into(),
        stages: vec![
            GuideStage {
                node_id: "plan".into(),
                title: "Plan".into(),
                gate: false,
                prompt: "Write a plan.".into(),
            },
            GuideStage {
                node_id: "approve".into(),
                title: "Approve".into(),
                gate: true,
                prompt: "  Verify \u{1b}[31mtests\u{1b}[0m before approving.  ".into(),
            },
        ],
        current: 0,
        status: GuideStatus::Running,
        stage_turn: None,
        revision: None,
        item_id: None,
    };
    let ThreadItemKind::GuideStage { brief, .. } = stage_kind(&guide, GuideStatus::Running) else {
        panic!("expected GuideStage");
    };
    assert!(brief.is_empty(), "agent stages keep brief empty on card");

    guide.current = 1;
    let ThreadItemKind::GuideStage { brief, .. } = stage_kind(&guide, GuideStatus::Waiting) else {
        panic!("expected GuideStage");
    };
    assert_eq!(brief, "Verify tests before approving.");
}
