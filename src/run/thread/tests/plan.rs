use super::*;

fn reply_turn(text: &str) -> ScriptedTurn {
    ScriptedTurn::Reply {
        deltas: vec![text.into()],
        reasoning: vec![],
        tools: vec![],
        files: vec![],
        usage: ThreadUsage {
            turns: 1,
            input_tokens: 10,
            output_tokens: 20,
            total_tokens: 30,
            cost_usd: Some(0.01),
            runtime_seconds: 1,
        },
    }
}

fn plan_proposals(
    ws: &project::Workspace,
    thread_id: &str,
) -> Vec<(String, u32, PlanProposalStatus, Option<String>)> {
    ws.store
        .thread_items_lenient(thread_id)
        .unwrap()
        .0
        .into_iter()
        .filter_map(|item| match item.kind {
            ThreadItemKind::PlanProposal {
                proposal_id,
                turn,
                status,
                build_profile_id,
                ..
            } => Some((proposal_id, turn, status, build_profile_id)),
            _ => None,
        })
        .collect()
}

fn wait_created(sup: &ThreadSupervisor) -> String {
    let mut created = None;
    wait("thread created", || {
        for notice in sup.notices() {
            if let ThreadNotice::Created(id) = notice {
                created = Some(id);
            }
        }
        created.is_some()
    });
    created.unwrap()
}

#[test]
fn start_thread_in_plan_mode_and_follow_up_supersedes_previous_proposal() {
    let (dir, ws, profile_id) = setup_project("th-plan-start", true);
    let fake = scripted_in(&dir);
    fake.sessions
        .push(reply_turn("## Plan v1\n1. Inspect code"));
    fake.sessions
        .push(reply_turn("## Plan v2\n1. Inspect code\n2. Add tests"));

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let mut input = create_input(profile_id, ExecutionLocation::Local);
    input.permission_mode = Some(PermissionMode::Plan);
    sup.send(ThreadCommand::StartThread {
        input,
        text: "Design the refactor".into(),
        attachments: vec![],
    });

    let thread_id = wait_created(&sup);
    wait("plan turn 1 settles", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });

    let thread = ws.store.thread(&thread_id).unwrap();
    assert_eq!(thread.permission_mode, PermissionMode::Plan);
    assert_eq!(
        *fake.sessions.opened_modes.lock().unwrap(),
        vec![PermissionMode::Plan]
    );

    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].permission_mode, PermissionMode::Plan);
    assert!(turns[0].text.contains("Permission mode: Plan (read-only)"));
    assert!(
        turns[0]
            .text
            .contains("blocked until the operator approves the plan")
    );

    let proposals = plan_proposals(&ws, &thread_id);
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].1, 1);
    assert_eq!(proposals[0].2, PlanProposalStatus::Pending);
    assert!(proposals[0].0.starts_with("pp-"));
    let first_id = proposals[0].0.clone();

    // Sending a follow-up in Plan mode stays in Plan mode, reuses the Plan session,
    // supersedes the first pending proposal, and creates a new pending proposal for turn 2.
    send_and_settle(&sup, &ws, &thread_id, "Also include migration steps", 2);

    let thread = ws.store.thread(&thread_id).unwrap();
    assert_eq!(thread.permission_mode, PermissionMode::Plan);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);

    let proposals = plan_proposals(&ws, &thread_id);
    assert_eq!(proposals.len(), 2);
    assert_eq!(proposals[0].0, first_id);
    assert_eq!(proposals[0].2, PlanProposalStatus::Superseded);
    assert_eq!(proposals[1].1, 2);
    assert_eq!(proposals[1].2, PlanProposalStatus::Pending);
}

#[test]
fn approve_plan_switches_to_writable_session_and_dispatches_build_turn() {
    let (dir, ws, profile_id) = setup_project("th-plan-approve", true);
    let fake = scripted_in(&dir);
    fake.sessions
        .push(reply_turn("## Plan\n- Update parser.rs"));
    fake.sessions
        .push(reply_turn("Implemented parser.rs changes."));

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let mut input = create_input(profile_id.clone(), ExecutionLocation::Local);
    input.permission_mode = Some(PermissionMode::Plan);
    sup.send(ThreadCommand::StartThread {
        input,
        text: "Plan parser update".into(),
        attachments: vec![],
    });
    let thread_id = wait_created(&sup);
    wait("plan turn 1 settles", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });

    let proposal_id = plan_proposals(&ws, &thread_id)[0].0.clone();

    sup.send(ThreadCommand::ApprovePlan {
        thread_id: thread_id.clone(),
        proposal_id: proposal_id.clone(),
        build_profile_id: None,
        note: Some("Keep changes minimal.".into()),
    });

    wait("build turn 2 settles", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });

    let thread = ws.store.thread(&thread_id).unwrap();
    assert_eq!(thread.permission_mode, PermissionMode::Auto);
    assert_eq!(thread.profile_id, profile_id);

    // The read-only Plan session was closed and a fresh writable session opened.
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 1);
    assert_eq!(
        *fake.sessions.opened_modes.lock().unwrap(),
        vec![PermissionMode::Plan, PermissionMode::Auto]
    );

    let proposals = plan_proposals(&ws, &thread_id);
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].0, proposal_id);
    assert_eq!(proposals[0].2, PlanProposalStatus::Approved);
    assert_eq!(proposals[0].3.as_deref(), Some(profile_id.as_str()));

    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].permission_mode, PermissionMode::Auto);
    assert!(turns[1].text.contains("Permission mode: Auto"));
    assert!(turns[1].text.contains("Update parser.rs"));
    assert!(
        turns[1]
            .text
            .contains("Plan approved. Implement the approved plan.\n\nKeep changes minimal.")
    );
}

#[test]
fn approve_plan_rejects_read_only_profile_and_allows_switching_to_writable_build_profile() {
    let (dir, ws, ro_profile_id) = setup_project("th-plan-switch", false);
    let app_store = app_store_of(&ws);
    let mut rw_input = agent_input("Codex Builder", "worker");
    rw_input.model_policy.provider = "codex".into();
    rw_input.model_policy.model = "default".into();
    rw_input.permissions.filesystem.write = true;
    rw_input.permissions.filesystem.delete = true;
    rw_input.permissions.shell_execute = true;
    let rw_profile = app_store.create_agent(rw_input).unwrap();

    let fake = scripted_in(&dir);
    fake.sessions.push(reply_turn("## Plan\n1. Edit lib.rs"));
    fake.sessions.push(reply_turn("Built with Codex."));

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let mut input = create_input(ro_profile_id.clone(), ExecutionLocation::Local);
    input.permission_mode = Some(PermissionMode::Plan);
    input.model_override = Some("sonnet".into());
    sup.send(ThreadCommand::StartThread {
        input,
        text: "Plan lib.rs change".into(),
        attachments: vec![],
    });
    let thread_id = wait_created(&sup);
    wait("plan turn 1 settles", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });

    let proposal_id = plan_proposals(&ws, &thread_id)[0].0.clone();

    // Approving without switching away from the read-only profile fails closed.
    sup.send(ThreadCommand::ApprovePlan {
        thread_id: thread_id.clone(),
        proposal_id: proposal_id.clone(),
        build_profile_id: None,
        note: None,
    });
    failure_code(&sup, "plan_profile_read_only");

    // Proposal remains Pending and thread remains in Plan mode.
    assert_eq!(
        ws.store.thread(&thread_id).unwrap().permission_mode,
        PermissionMode::Plan
    );
    assert_eq!(
        plan_proposals(&ws, &thread_id)[0].2,
        PlanProposalStatus::Pending
    );

    // Approving with a writable build profile switches profile, clears model_override,
    // opens a fresh writable session (Codex -> Ask), and starts the build.
    sup.send(ThreadCommand::ApprovePlan {
        thread_id: thread_id.clone(),
        proposal_id: proposal_id.clone(),
        build_profile_id: Some(rw_profile.id.clone()),
        note: None,
    });
    wait("build turn 2 settles", || {
        let th = ws.store.thread(&thread_id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });

    let thread = ws.store.thread(&thread_id).unwrap();
    assert_eq!(thread.profile_id, rw_profile.id);
    assert_eq!(thread.profile_name, "Codex Builder");
    assert_eq!(thread.provider_id, "codex");
    assert_eq!(thread.profile_model, "default");
    assert_eq!(thread.model_override, None);
    assert_eq!(thread.permission_mode, PermissionMode::Ask);

    assert_eq!(
        *fake.sessions.opened_modes.lock().unwrap(),
        vec![PermissionMode::Plan, PermissionMode::Ask]
    );
    assert_eq!(
        *fake.sessions.opened_profiles.lock().unwrap(),
        vec![ro_profile_id, rw_profile.id.clone()]
    );
    let proposals = plan_proposals(&ws, &thread_id);
    assert_eq!(proposals[0].2, PlanProposalStatus::Approved);
    assert_eq!(proposals[0].3.as_deref(), Some(rw_profile.id.as_str()));
}

#[test]
fn dismiss_plan_and_set_permission_mode_transitions() {
    let (dir, ws, profile_id) = setup_project("th-plan-dismiss", true);
    let fake = scripted_in(&dir);
    fake.sessions.push(reply_turn("Initial normal reply."));
    fake.sessions.push(reply_turn("## Plan A\n- Step 1"));
    fake.sessions.push(reply_turn("## Plan B\n- Step 2"));

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    // Start in default mode (Auto), then switch to Plan mode via SetPermissionMode.
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().permission_mode,
        PermissionMode::Auto
    );
    assert_eq!(plan_proposals(&ws, &thread.id).len(), 0);

    sup.send(ThreadCommand::SetPermissionMode {
        thread_id: thread.id.clone(),
        mode: PermissionMode::Plan,
    });
    wait("mode becomes Plan", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::Plan
    });
    // Live writable session was closed when entering Plan mode.
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 1);

    send_and_settle(&sup, &ws, &thread.id, "Make plan A", 2);
    let proposals = plan_proposals(&ws, &thread.id);
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].2, PlanProposalStatus::Pending);
    let prop_a = proposals[0].0.clone();

    // DismissPlan marks the proposal Dismissed, restores default_for(&profile), and closes Plan session.
    sup.send(ThreadCommand::DismissPlan {
        thread_id: thread.id.clone(),
        proposal_id: prop_a.clone(),
    });
    wait("plan dismissed", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::Auto
    });
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 2);
    assert_eq!(
        plan_proposals(&ws, &thread.id)[0].2,
        PlanProposalStatus::Dismissed
    );

    // Re-enter Plan mode, produce Plan B, then exit via SetPermissionMode(Auto) -> Pending proposal Dismissed.
    sup.send(ThreadCommand::SetPermissionMode {
        thread_id: thread.id.clone(),
        mode: PermissionMode::Plan,
    });
    wait("mode becomes Plan again", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::Plan
    });
    send_and_settle(&sup, &ws, &thread.id, "Make plan B", 3);
    assert_eq!(
        plan_proposals(&ws, &thread.id)[1].2,
        PlanProposalStatus::Pending
    );

    sup.send(ThreadCommand::SetPermissionMode {
        thread_id: thread.id.clone(),
        mode: PermissionMode::Auto,
    });
    wait("exited Plan via SetPermissionMode", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::Auto
    });
    assert_eq!(
        plan_proposals(&ws, &thread.id)[1].2,
        PlanProposalStatus::Dismissed
    );
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 3);
}

#[test]
fn set_permission_mode_never_elevates_read_only_profile() {
    let (dir, ws, ro_profile_id) = setup_project("th-plan-ro-cap", false);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake,
    )
    .unwrap();

    let mut input = create_input(ro_profile_id, ExecutionLocation::Local);
    input.permission_mode = Some(PermissionMode::Plan);
    let thread = ws
        .store
        .create_thread_from(&app_store_of(&ws), input)
        .unwrap();
    assert_eq!(thread.permission_mode, PermissionMode::Plan);

    // Trying to set Auto on a read-only profile restores ReadOnly (fail-closed).
    sup.send(ThreadCommand::SetPermissionMode {
        thread_id: thread.id.clone(),
        mode: PermissionMode::Auto,
    });
    wait("read-only cap enforced", || {
        ws.store.thread(&thread.id).unwrap().permission_mode == PermissionMode::ReadOnly
    });
}

#[test]
fn approve_plan_emits_changed_even_when_build_turn_open_fails() {
    let (dir, ws, profile_id) = setup_project("th-plan-approve-emit", true);
    let fake = scripted_in(&dir);
    fake.sessions.push(reply_turn("## Plan\n- Step 1"));

    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &project::tests::app_db_beside(&dir.0),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    let mut input = create_input(profile_id, ExecutionLocation::Local);
    input.permission_mode = Some(PermissionMode::Plan);
    let thread = ws
        .store
        .create_thread_from(&app_store_of(&ws), input)
        .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Plan this", 1);
    let prop_id = plan_proposals(&ws, &thread.id)[0].0.clone();

    // Drain earlier notices, then force the post-approval session open to fail.
    let _ = sup.notices();
    *fake.sessions.open_error.lock().unwrap() = Some("session_closed");

    sup.send(ThreadCommand::ApprovePlan {
        thread_id: thread.id.clone(),
        proposal_id: prop_id,
        build_profile_id: None,
        note: None,
    });

    let mut saw_changed = false;
    let mut saw_failed = false;
    wait(
        "Changed and Failed notices emitted on post-approval open failure",
        || {
            for notice in sup.notices() {
                match notice {
                    ThreadNotice::Changed(thread_id) if thread_id == thread.id => {
                        saw_changed = true;
                    }
                    ThreadNotice::Failed {
                        thread_id: Some(ref tid),
                        ..
                    } if tid == &thread.id => {
                        saw_failed = true;
                    }
                    _ => {}
                }
            }
            saw_changed && saw_failed
        },
    );
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().permission_mode,
        PermissionMode::Auto
    );
    assert_eq!(
        plan_proposals(&ws, &thread.id)[0].2,
        PlanProposalStatus::Approved
    );
}
