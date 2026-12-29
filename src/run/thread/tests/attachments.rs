use super::*;

#[test]
fn start_thread_and_send_message_attach_files_without_persisting_contents() {
    let (dir, ws, profile_id) = setup_project("att-send", false);
    std::fs::create_dir_all(dir.0.join("src")).unwrap();
    std::fs::write(
        dir.0.join("src/main.rs"),
        "fn main() { /* UNIQUE_FILE_MARKER_123 */ }\n",
    )
    .unwrap();
    std::fs::write(dir.0.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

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
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        },
        text: "Explain src/main.rs".into(),
        attachments: vec!["src/main.rs".into()],
    });
    let mut thread_id = None;
    wait("thread created", || {
        for n in sup.notices() {
            if let ThreadNotice::Created(id) = n {
                thread_id = Some(id);
                return true;
            }
        }
        false
    });
    let tid = thread_id.unwrap();
    wait("turn 1 idle", || {
        ws.store.thread(&tid).unwrap().status == ThreadStatus::Idle
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: tid.clone(),
        text: "Check Cargo.toml".into(),
        attachments: vec!["Cargo.toml".into()],
    });
    wait("turn 2 idle", || {
        let th = ws.store.thread(&tid).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });

    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 2);
    assert!(turns[0].text.contains("-----BEGIN ATTACHED FILES "));
    assert!(turns[0].text.contains("File: src/main.rs"));
    assert!(turns[0].text.contains("UNIQUE_FILE_MARKER_123"));
    assert!(turns[1].text.contains("File: Cargo.toml"));
    assert!(turns[1].text.contains("name = \"demo\""));

    // SQLite persists only FileAttachment metadata, never raw file contents.
    let (items, _) = ws.store.thread_items_lenient(&tid).unwrap();
    let op_msgs: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.kind {
            ThreadItemKind::OperatorMessage { text, attachments } => {
                Some((text.as_str(), attachments.as_slice()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(op_msgs.len(), 2);
    assert_eq!(op_msgs[0].0, "Explain src/main.rs");
    assert_eq!(
        op_msgs[0].1,
        &[FileAttachment {
            path: "src/main.rs".into(),
            truncated: false
        }]
    );
    assert!(!op_msgs[0].0.contains("UNIQUE_FILE_MARKER_123"));
    assert_eq!(op_msgs[1].1[0].path, "Cargo.toml");
}

#[test]
fn failed_attachment_admission_leaves_no_orphan_and_restores_draft() {
    let (dir, ws, profile_id) = setup_project("att-fail", false);
    std::fs::write(dir.0.join(".env"), "SECRET=abc").unwrap();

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
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        },
        text: "Read env".into(),
        attachments: vec![".env".into()],
    });

    let mut restored = None;
    let mut restored_att = Vec::new();
    wait("denied_path failure", || {
        for n in sup.notices() {
            if let ThreadNotice::Failed {
                error: Error::Validation("denied_path"),
                restore_text,
                restore_attachments,
                ..
            } = n
            {
                restored = restore_text;
                restored_att = restore_attachments;
                return true;
            }
        }
        false
    });
    assert_eq!(restored.as_deref(), Some("Read env"));
    assert_eq!(restored_att, vec![".env".to_owned()]);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);
    assert!(
        ws.store
            .recent_threads(10, true)
            .unwrap()
            .threads
            .is_empty()
    );
}

#[test]
fn queued_message_with_attachments_dispatches_and_list_files_and_history_work() {
    let (dir, ws, profile_id) = setup_project("att-queue", false);
    std::fs::write(dir.0.join("notes.md"), "# Notes\nHello world\n").unwrap();
    std::fs::write(dir.0.join(".env"), "SECRET=nope\n").unwrap();

    let fake = scripted_in(&dir);
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id: profile_id.clone(),
                title: Some("Queue att".into()),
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
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    // ListFiles skips .env and returns notes.md.
    sup.send(ThreadCommand::ListFiles {
        thread_id: Some(thread.id.clone()),
        profile_id: Some(profile_id),
    });
    let mut listed_files = Vec::new();
    wait("files notice", || {
        for n in sup.notices() {
            if let ThreadNotice::Files { files, .. } = n {
                listed_files = files;
                return true;
            }
        }
        false
    });
    assert_eq!(listed_files, vec!["notes.md".to_owned()]);

    // Turn 1 held while we queue turn 2 with notes.md attached.
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Working...".into()),
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "First".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 running", || {
        ws.store.thread(&thread.id).unwrap().status == ThreadStatus::Running
    });
    sup.send(ThreadCommand::QueueMessage {
        thread_id: thread.id.clone(),
        text: "Read notes".into(),
        attachments: vec!["notes.md".into()],
        auto_send_if_idle: true,
    });
    wait("queued persisted", || {
        ws.store.thread(&thread.id).unwrap().queued_messages.len() == 1
    });
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().queued_messages[0].attachments,
        vec!["notes.md".to_owned()]
    );

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("turn 2 settled", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle && th.queued_messages.is_empty()
    });
    let turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 2);
    assert!(turns[1].text.contains("File: notes.md"));
    assert!(turns[1].text.contains("# Notes"));

    // History carry-over mentions attached filenames without raw contents.
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    let history = format_history_prompt(
        &default_redactor(),
        &items,
        None,
        "Next",
        "0123456789abcdef",
    )
    .unwrap();
    assert!(history.contains("Operator (attached: notes.md): Read notes"));
    assert!(!history.contains("# Notes"));

    // Backwards compatibility: old SQLite JSON without `attachments` deserializes cleanly.
    let legacy_op: ThreadItemKind =
        serde_json::from_str(r#"{"type":"operator_message","text":"old"}"#).unwrap();
    assert_eq!(
        legacy_op,
        ThreadItemKind::OperatorMessage {
            text: "old".into(),
            attachments: Vec::new(),
        }
    );
    let legacy_q: QueuedMessage =
        serde_json::from_str(r#"{"id":"qm-1","text":"old","created_at":"2026-01-01T00:00:00Z"}"#)
            .unwrap();
    assert!(legacy_q.attachments.is_empty());
}

#[test]
fn unarchive_worktree_thread_resumes_branch_on_next_turn() {
    let (dir, ws, profile_id) = setup_project("unarchive-wt", false);
    let fake = scripted_in(&dir);
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Archived worktree".into()),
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
        text: "First turn".into(),
        attachments: Vec::new(),
    });
    wait("first turn done", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });
    let branch = ws
        .store
        .thread(&thread.id)
        .unwrap()
        .worktree_branch
        .expect("worktree branch recorded");

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("thread archived", || {
        ws.store.thread(&thread.id).unwrap().archived
    });

    sup.send(ThreadCommand::Unarchive {
        thread_id: thread.id.clone(),
    });
    wait("thread restored", || {
        let th = ws.store.thread(&thread.id).unwrap();
        !th.archived && th.status == ThreadStatus::Idle
    });

    // Next turn resumes the preserved branch without error.
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Continue after restore".into(),
        attachments: Vec::new(),
    });
    wait("second turn done", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });
    assert_eq!(
        ws.store.thread(&thread.id).unwrap().worktree_branch,
        Some(branch)
    );
}

#[test]
fn global_skills_inject_into_preamble_and_reopen_session_on_override_change() {
    let (dir, ws, profile_id) = setup_project("th-skills", false);
    let app_db = dir.app_db();
    let app_store = Store::open_app(&app_db).unwrap();
    let sk_global = app_store
        .create_skill(
            SkillInput {
                name: "Minimal Diffs".into(),
                description: "Keep changes small.".into(),
                category: "Engineering".into(),
                tags: vec![],
                content: "Only touch files required by the task.".into(),
                activation: SkillActivation::Global,
                priority: 10,
            },
            SkillChange::Created,
        )
        .unwrap();
    let sk_extra = app_store
        .create_skill(
            SkillInput {
                name: "Extra Audit".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Double check every error path.".into(),
                activation: SkillActivation::Assigned,
                priority: 20,
            },
            SkillChange::Created,
        )
        .unwrap();

    let fake = scripted_in(&dir);
    let thread = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            ThreadCreate {
                profile_id,
                title: Some("Skill test".into()),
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
    let sup =
        ThreadSupervisor::spawn(&project::db_path(&dir.0), &app_db, &dir.0, fake.clone()).unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    wait("turn 1 idle", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 1 && th.status == ThreadStatus::Idle
    });

    let first_turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(first_turns.len(), 1);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);
    assert!(first_turns[0].text.contains("# Agent skills"));
    assert!(
        first_turns[0]
            .text
            .contains("Only touch files required by the task.")
    );
    assert!(
        !first_turns[0]
            .text
            .contains("Double check every error path.")
    );

    // Override skills: exclude global skill and include assigned skill -> reopens session.
    sup.send(ThreadCommand::UpdateSkills {
        thread_id: thread.id.clone(),
        overrides: ThreadSkillOverrides {
            include: vec![sk_extra.id.clone()],
            exclude: vec![sk_global.id.clone()],
        },
    });
    wait("overrides saved", || {
        ws.store.thread(&thread.id).unwrap().skill_overrides.include == vec![sk_extra.id.clone()]
    });

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Second turn".into(),
        attachments: Vec::new(),
    });
    wait("turn 2 idle", || {
        let th = ws.store.thread(&thread.id).unwrap();
        th.active_turn == 2 && th.status == ThreadStatus::Idle
    });

    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
    let all_turns = fake.sessions.received_turns.lock().unwrap().clone();
    assert_eq!(all_turns.len(), 2);
    assert!(all_turns[1].text.contains("Double check every error path."));
    assert!(
        !all_turns[1]
            .text
            .contains("Only touch files required by the task.")
    );
}
