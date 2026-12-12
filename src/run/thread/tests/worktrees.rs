use super::*;

#[test]
fn worktree_is_made_once_verified_every_turn_and_rebuilt_when_its_folder_is_gone() {
    let (dir, ws, profile_id) = setup_project("th-tree-reuse", true);
    let fake = scripted_in(&dir);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::StartThread {
        input: create_input(profile_id, ExecutionLocation::Worktree),
        text: "First".into(),
        attachments: Vec::new(),
    });
    let mut id = None;
    wait("first turn settles", || {
        for n in sup.notices() {
            if let ThreadNotice::Created(created) = n {
                id = Some(created);
            }
        }
        id.as_deref()
            .and_then(|i| ws.store.thread(i).ok())
            .is_some_and(|t| t.active_turn == 1 && t.status == ThreadStatus::Idle)
    });
    let id = id.unwrap();
    let tree = tree_dir(&dir.0, &id);

    let th = ws.store.thread(&id).unwrap();
    assert_eq!(th.worktree_branch, Some(format!("saio/{id}/{id}")));
    assert_eq!(th.base_commit.as_deref(), Some(crate::run::fake::BASE));
    assert!(th.worktree_checkpoint.is_some());
    assert_eq!(*fake.sessions.workdirs.lock().unwrap(), vec![tree.clone()]);

    // The next turn verifies the tree and keeps the session: no second `worktree`.
    send_and_settle(&sup, &ws, &id, "Second", 2);
    assert_eq!(
        fake.git.calls(),
        vec![format!("worktree:{id}"), format!("resume:{id}:some")]
    );
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 1);

    // Its folder is deleted: the tree is rebuilt from the branch, and the client restarts in it.
    std::fs::remove_dir_all(&tree).unwrap();
    send_and_settle(&sup, &ws, &id, "Third", 3);
    assert!(tree.join(".git").exists());
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
    let calls = fake.git.calls();
    assert_eq!(calls.last(), Some(&format!("resume:{id}:some")));
    assert!(!calls.iter().skip(1).any(|c| c.starts_with("worktree:")));
}

#[test]
fn thread_from_before_worktrees_gets_its_tree_on_the_next_message() {
    let (dir, ws, profile_id) = setup_project("th-tree-lazy", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    assert_eq!(thread.worktree_branch, None);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    let th = ws.store.thread(&thread.id).unwrap();
    assert!(th.worktree_branch.is_some() && th.worktree_checkpoint.is_some());
    assert_eq!(fake.git.calls(), vec![format!("worktree:{}", thread.id)]);
}

#[test]
fn a_tree_without_its_checkpoint_is_never_remade_or_resumed_blind() {
    let (dir, ws, profile_id) = setup_project("th-tree-nocheck", true);
    let fake = scripted_in(&dir);
    let mut thread = worktree_thread(&ws, profile_id);
    thread.worktree_branch = Some(format!("saio/{0}/{0}", thread.id));
    thread.base_commit = Some(crate::run::fake::BASE.into());
    ws.store.save_thread(&thread).unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "worktree_failed");
    assert!(fake.git.calls().is_empty(), "{:?}", fake.git.calls());
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);
}

#[test]
fn a_session_that_cannot_open_takes_its_worktree_and_branch_away_again() {
    let (dir, ws, profile_id) = setup_project("th-tree-undo", true);
    let fake = scripted_in(&dir);
    *fake.sessions.open_error.lock().unwrap() = Some("client_mismatch");
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::StartThread {
        input: create_input(profile_id, ExecutionLocation::Worktree),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "client_mismatch");
    let calls = fake.git.calls();
    let id = calls[0].strip_prefix("worktree:").unwrap().to_owned();
    assert_eq!(calls[1], format!("delete_branch:saio/{id}/{id}"));
    assert_eq!(*fake.git.removed.lock().unwrap(), vec![id.clone()]);
    assert!(!tree_dir(&dir.0, &id).exists());
    assert!(
        ws.store
            .recent_threads(10, true)
            .unwrap()
            .threads
            .is_empty()
    );
}

#[test]
fn a_failed_worktree_is_cleaned_up_and_no_thread_is_made() {
    let (dir, ws, profile_id) = setup_project("th-tree-fail", true);
    let fake = scripted_in(&dir);
    *fake.git.worktree_error.lock().unwrap() = Some("worktree_failed");
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::StartThread {
        input: create_input(profile_id, ExecutionLocation::Worktree),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "worktree_failed");
    assert!(
        fake.git
            .calls()
            .iter()
            .any(|c| c.starts_with("delete_branch:"))
    );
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
fn a_backend_without_sessions_makes_nothing_on_disk() {
    let (dir, ws, profile_id) = setup_project("th-tree-unsupported", true);
    let fake = scripted_in(&dir);
    fake.sessions.unsupported.store(true, Ordering::SeqCst);
    let thread = worktree_thread(&ws, profile_id.clone());
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::StartThread {
        input: create_input(profile_id, ExecutionLocation::Worktree),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "session_unsupported");
    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id,
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "session_unsupported");
    assert!(fake.git.calls().is_empty());
    assert!(!dir.0.join(".saio").join("worktrees").exists());
}

#[test]
fn local_threads_work_in_the_project_folder_and_make_no_worktree() {
    let (dir, ws, profile_id) = setup_project("th-tree-local", true);
    let fake = scripted_in(&dir);
    let input = create_input(profile_id, ExecutionLocation::Local);
    let thread = ws.store.create_thread(input).unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    assert!(fake.git.calls().is_empty());
    assert_eq!(*fake.sessions.workdirs.lock().unwrap(), vec![dir.0.clone()]);
}

#[test]
fn approvals_are_judged_against_the_worktree_not_the_project_folder() {
    let (dir, ws, profile_id) = setup_project("th-tree-gate", true);
    let fake = scripted_in(&dir);
    let mut thread = worktree_thread(&ws, profile_id);
    thread.permission_mode = PermissionMode::Ask;
    ws.store.save_thread(&thread).unwrap();
    let inside = tree_dir(&dir.0, &thread.id).join("src").join("lib.rs");
    let outside = dir.0.join("src").join("lib.rs");
    for (request_id, path) in [("req-in", &inside), ("req-out", &outside)] {
        fake.sessions.push(ScriptedTurn::RequestApproval {
            request_id: request_id.into(),
            action: ThreadApprovalAction::WriteFile {
                path: path.to_string_lossy().into_owned(),
            },
            description: "Write".into(),
            after_approve: "ok".into(),
            after_deny: "no".into(),
            usage: ThreadUsage::default(),
        });
    }
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    send_and_settle(&sup, &ws, &thread.id, "Inside", 1);

    send_and_settle(&sup, &ws, &thread.id, "Outside", 2);
    let (items, _) = ws.store.thread_items_lenient(&thread.id).unwrap();
    let status = |wanted: &str| {
        items.iter().find_map(|i| match &i.kind {
            ThreadItemKind::Approval {
                request_id, status, ..
            } if request_id == wanted => Some(*status),
            _ => None,
        })
    };
    assert_eq!(status("req-in"), None);
    assert!(
        fake.sessions
            .replies
            .lock()
            .unwrap()
            .iter()
            .any(|reply| reply.request_id == "req-in" && reply.approved)
    );
    assert_eq!(status("req-out"), Some(ThreadApprovalStatus::PolicyDenied));
}

#[test]
fn archiving_saves_the_work_on_the_branch_then_removes_the_folder() {
    let (dir, ws, profile_id) = setup_project("th-tree-archive", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    let tree = tree_dir(&dir.0, &thread.id);
    assert!(tree.exists());

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived", || ws.store.thread(&thread.id).unwrap().archived);
    let calls = fake.git.calls();
    let id = &thread.id;
    assert_eq!(
        calls[calls.len() - 2..],
        [format!("resume:{id}:some"), format!("commit:{id}")]
    );
    assert_eq!(*fake.git.removed.lock().unwrap(), vec![id.clone()]);
    assert!(!tree.exists());
    assert_eq!(fake.sessions.shut_down.load(Ordering::SeqCst), 1);
    // The branch stays: only a failed start deletes one.
    assert!(!calls.iter().any(|c| c.starts_with("delete_branch:")));
}

#[test]
fn archiving_is_refused_and_the_folder_kept_when_its_work_cannot_be_saved() {
    let (dir, ws, profile_id) = setup_project("th-tree-archive-fail", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    *fake.git.commit_error.lock().unwrap() = Some("commit_failed");

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    failure_code(&sup, "commit_failed");
    assert!(!ws.store.thread(&thread.id).unwrap().archived);
    assert!(tree_dir(&dir.0, &thread.id).exists());
    assert!(fake.git.removed.lock().unwrap().is_empty());

    // The operator can still talk to it: a new session opens in the same tree.
    *fake.git.commit_error.lock().unwrap() = None;
    send_and_settle(&sup, &ws, &thread.id, "Again", 2);
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 2);
}

#[test]
fn archiving_a_thread_whose_folder_is_already_gone_does_not_touch_git() {
    let (dir, ws, profile_id) = setup_project("th-tree-archive-gone", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    std::fs::remove_dir_all(tree_dir(&dir.0, &thread.id)).unwrap();
    let before = fake.git.calls();

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived", || ws.store.thread(&thread.id).unwrap().archived);
    assert_eq!(fake.git.calls(), before);
}

#[test]
fn archiving_waits_for_a_folder_still_in_use_and_can_be_tried_again() {
    let (dir, ws, profile_id) = setup_project("th-tree-busy", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    fake.git.remove_busy.store(true, Ordering::SeqCst);

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    failure_code(&sup, "worktree_busy");
    assert!(!ws.store.thread(&thread.id).unwrap().archived);
    let tries = fake.git.removed.lock().unwrap().len();
    assert_eq!(tries, TREE_REMOVE_TRIES as usize);

    fake.git.remove_busy.store(false, Ordering::SeqCst);
    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived on the second try", || {
        ws.store.thread(&thread.id).unwrap().archived
    });
    assert!(!tree_dir(&dir.0, &thread.id).exists());
}

#[test]
fn archiving_is_refused_when_the_worktree_cannot_be_verified() {
    let (dir, ws, profile_id) = setup_project("th-tree-unverified", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    *fake.git.resume_error.lock().unwrap() = Some("worktree_failed");

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    failure_code(&sup, "worktree_failed");
    assert!(!ws.store.thread(&thread.id).unwrap().archived);
    assert!(tree_dir(&dir.0, &thread.id).exists());
    let calls = fake.git.calls();
    assert!(!calls.iter().any(|c| c.starts_with("commit:")), "{calls:?}");
    assert!(fake.git.removed.lock().unwrap().is_empty());
}

#[test]
fn archiving_without_a_saved_checkpoint_never_touches_the_folder() {
    let (dir, ws, profile_id) = setup_project("th-tree-archive-nocheck", true);
    let fake = scripted_in(&dir);
    let mut thread = worktree_thread(&ws, profile_id);
    thread.worktree_branch = Some(format!("saio/{0}/{0}", thread.id));
    thread.base_commit = Some(crate::run::fake::BASE.into());
    ws.store.save_thread(&thread).unwrap();
    std::fs::create_dir_all(tree_dir(&dir.0, &thread.id)).unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    failure_code(&sup, "worktree_failed");
    assert!(!ws.store.thread(&thread.id).unwrap().archived);
    assert!(tree_dir(&dir.0, &thread.id).exists());
    assert!(fake.git.calls().is_empty());
}

#[test]
fn a_tree_that_fails_on_a_later_message_leaves_the_thread_without_one() {
    let (dir, ws, profile_id) = setup_project("th-tree-lazy-fail", true);
    let fake = scripted_in(&dir);
    *fake.git.worktree_error.lock().unwrap() = Some("worktree_failed");
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "worktree_failed");
    let th = ws.store.thread(&thread.id).unwrap();
    assert_eq!(th.worktree_branch, None);
    assert_eq!(th.active_turn, 0);
    assert!(
        fake.git
            .calls()
            .iter()
            .any(|c| c.starts_with("delete_branch:"))
    );
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);
}

#[test]
fn archive_counts_as_work_that_the_window_asks_about_before_closing() {
    let archive = ThreadCommand::Archive {
        thread_id: "th-1".into(),
    };
    let rename = ThreadCommand::Rename {
        thread_id: "th-1".into(),
        title: "x".into(),
    };
    assert!(admits(&archive));
    assert!(!admits(&rename));
}

#[test]
fn deleting_keeps_the_branch_by_default_and_drops_it_when_asked() {
    for (name, delete_branch) in [
        ("th-tree-delete-keep", false),
        ("th-tree-delete-drop", true),
    ] {
        let (dir, ws, profile_id) = setup_project(name, true);
        let fake = scripted_in(&dir);
        let thread = worktree_thread(&ws, profile_id);
        let sup = ThreadSupervisor::spawn(
            &project::db_path(&dir.0),
            &dir.app_db(),
            &dir.0,
            fake.clone(),
        )
        .unwrap();
        send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
        let tree = tree_dir(&dir.0, &thread.id);
        assert!(tree.exists());

        sup.send(ThreadCommand::Delete {
            thread_id: thread.id.clone(),
            delete_branch,
        });
        wait("deleted", || ws.store.thread(&thread.id).is_err());
        let id = &thread.id;
        let calls = fake.git.calls();
        assert!(!tree.exists());
        assert_eq!(*fake.git.removed.lock().unwrap(), vec![id.clone()]);
        assert!(ws.store.thread_items_lenient(id).unwrap().0.is_empty());
        assert_eq!(
            calls.contains(&format!("commit:{id}")),
            !delete_branch,
            "work is saved on the branch only when the branch is kept"
        );
        assert_eq!(
            calls.contains(&format!("delete_branch:saio/{id}/{id}:force")),
            delete_branch
        );
        assert!(
            sup.notices()
                .into_iter()
                .any(|n| matches!(n, ThreadNotice::Deleted(ref d) if d == id))
        );
    }
}

#[test]
fn deleting_is_refused_and_the_thread_kept_when_its_work_cannot_be_saved() {
    let (dir, ws, profile_id) = setup_project("th-tree-delete-fail", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    *fake.git.commit_error.lock().unwrap() = Some("commit_failed");

    sup.send(ThreadCommand::Delete {
        thread_id: thread.id.clone(),
        delete_branch: false,
    });
    failure_code(&sup, "commit_failed");
    assert!(ws.store.thread(&thread.id).is_ok());
    assert!(tree_dir(&dir.0, &thread.id).exists());
    assert!(fake.git.removed.lock().unwrap().is_empty());
}

#[test]
fn deleting_an_archived_thread_only_drops_its_branch_and_a_repeat_is_harmless() {
    let (dir, ws, profile_id) = setup_project("th-tree-delete-archived", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived", || ws.store.thread(&thread.id).unwrap().archived);
    let before = fake.git.calls().len();
    let id = &thread.id;

    sup.send(ThreadCommand::Delete {
        thread_id: id.clone(),
        delete_branch: true,
    });
    wait("deleted", || ws.store.thread(id).is_err());
    assert_eq!(
        fake.git.calls()[before..],
        [format!("delete_branch:saio/{id}/{id}:force")]
    );

    // A second request, as a double click sends, reports the thread gone rather than failing.
    sup.notices().for_each(drop);
    sup.send(ThreadCommand::Delete {
        thread_id: id.clone(),
        delete_branch: true,
    });
    let mut seen = Vec::new();
    wait("second delete answered", || {
        seen.extend(sup.notices());
        seen.iter()
            .any(|n| matches!(n, ThreadNotice::Deleted(d) if d == id))
    });
    assert!(
        !seen
            .iter()
            .any(|n| matches!(n, ThreadNotice::Failed { .. }))
    );
}

#[test]
fn deleting_never_force_deletes_a_branch_the_thread_does_not_own() {
    let (dir, ws, profile_id) = setup_project("th-tree-delete-foreign", true);
    let fake = scripted_in(&dir);
    let thread = worktree_thread(&ws, profile_id);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &thread.id, "Hello", 1);
    let mut damaged = ws.store.thread(&thread.id).unwrap();
    damaged.worktree_branch = Some("main".into());
    ws.store.save_thread(&damaged).unwrap();

    sup.send(ThreadCommand::Delete {
        thread_id: thread.id.clone(),
        delete_branch: true,
    });
    failure_code(&sup, "worktree_failed");
    assert!(ws.store.thread(&thread.id).is_ok());
    assert!(
        !fake
            .git
            .calls()
            .iter()
            .any(|c| c.starts_with("delete_branch:"))
    );
    assert!(tree_dir(&dir.0, &thread.id).exists());
}
