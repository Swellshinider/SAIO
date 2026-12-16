use super::*;

#[test]
fn library_instructions_reopen_sessions_after_edits_and_overrides() {
    let (dir, ws, profile_id) = setup_project("thread-instructions", false);
    let app_db = dir.app_db();
    let app_store = Store::open_app(&app_db).unwrap();
    let instruction = app_store
        .create_instruction(AgentInstructionInput {
            name: "Project conventions".into(),
            description: String::new(),
            content: "INSTRUCTION_FIRST: preserve the public API.".into(),
            activation: SkillActivation::Global,
            priority: 0,
        })
        .unwrap();
    let fake = scripted_in(&dir);
    let thread = ws
        .store
        .create_thread_from(
            &app_store,
            create_input(profile_id, ExecutionLocation::Local),
        )
        .unwrap();
    let sup =
        ThreadSupervisor::spawn(&project::db_path(&dir.0), &app_db, &dir.0, fake.clone()).unwrap();

    send_and_settle(&sup, &ws, &thread.id, "First", 1);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
    assert!(
        fake.sessions.received_turns.lock().unwrap()[0]
            .text
            .contains("INSTRUCTION_FIRST")
    );

    let mut edit = AgentInstructionInput::from_instruction(&instruction);
    edit.content = "INSTRUCTION_EDITED: preserve the public API and validate callers.".into();
    app_store.update_instruction(&instruction.id, edit).unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Second", 2);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
    let text = fake.sessions.received_turns.lock().unwrap()[1].text.clone();
    assert!(text.contains("INSTRUCTION_EDITED"));
    assert!(!text.contains("INSTRUCTION_FIRST"));

    send_and_settle(&sup, &ws, &thread.id, "Third", 3);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);

    sup.send(ThreadCommand::UpdateInstructions {
        thread_id: thread.id.clone(),
        overrides: ThreadSkillOverrides {
            include: vec![],
            exclude: vec![instruction.id.clone()],
        },
    });
    wait("instruction override saved", || {
        ws.store
            .thread(&thread.id)
            .unwrap()
            .instruction_overrides
            .exclude
            == vec![instruction.id.clone()]
    });
    send_and_settle(&sup, &ws, &thread.id, "Fourth", 4);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 3);
    assert!(
        !fake.sessions.received_turns.lock().unwrap()[3]
            .text
            .contains("INSTRUCTION_EDITED")
    );
}
