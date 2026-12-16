use super::*;

fn changes_notice(sup: &ThreadSupervisor, id: &str) -> Changes {
    let mut changes = None;
    wait("changes notice", || {
        for notice in sup.notices() {
            match notice {
                ThreadNotice::Changes {
                    thread_id,
                    changes: value,
                } if thread_id == id => changes = Some(value),
                ThreadNotice::Failed { error, .. } => panic!("unexpected failure: {error}"),
                _ => {}
            }
        }
        changes.is_some()
    });
    changes.unwrap()
}

fn git_items(ws: &project::Workspace, id: &str) -> Vec<ThreadItem> {
    ws.store
        .thread_items_lenient(id)
        .unwrap()
        .0
        .into_iter()
        .filter(|item| matches!(item.kind, ThreadItemKind::GitJob { .. }))
        .collect()
}

fn request_git(
    sup: &ThreadSupervisor,
    ws: &project::Workspace,
    id: &str,
    action: GitJobAction,
) -> String {
    let count = git_items(ws, id).len();
    sup.send(ThreadCommand::RequestGit {
        thread_id: id.into(),
        action,
    });
    wait("git job", || git_items(ws, id).len() == count + 1);
    match &git_items(ws, id).last().unwrap().kind {
        ThreadItemKind::GitJob { request_id, .. } => request_id.clone(),
        other => panic!("unexpected job: {other:?}"),
    }
}

/// A job saved as an older SAIO left it, waiting for a confirmation that no longer exists.
fn saved_job(ws: &project::Workspace, id: &str, action: GitJobAction) -> String {
    let thread = ws.store.thread(id).unwrap();
    let request_id = ws.store.new_id("git").unwrap();
    let item = ThreadItem {
        id: ws.store.new_id("ti").unwrap(),
        thread_id: id.into(),
        turn: thread.active_turn,
        seq: ws.store.next_thread_seq(id).unwrap(),
        created_at: ws.store.now().unwrap(),
        kind: ThreadItemKind::GitJob {
            request_id: request_id.clone(),
            action,
            branch: thread.worktree_branch.unwrap(),
            head: crate::run::fake::BASE.into(),
            status: GitJobStatus::Pending,
            decided_at: None,
            detail: None,
        },
    };
    ws.store.save_thread_item(&item).unwrap();
    request_id
}

fn wait_git(ws: &project::Workspace, id: &str, request: &str, wanted: GitJobStatus) -> ThreadItem {
    let mut found = None;
    wait("git job transition", || {
        found = git_items(ws, id).into_iter().find(|item| matches!(&item.kind,
            ThreadItemKind::GitJob { request_id, status, .. } if request_id == request && *status == wanted));
        found.is_some()
    });
    found.unwrap()
}

#[test]
fn changes_and_diffs_use_the_thread_base_or_local_head_even_during_a_turn() {
    for location in [ExecutionLocation::Worktree, ExecutionLocation::Local] {
        let (dir, ws, profile) = setup_project("th-changes", true);
        let fake = scripted_in(&dir);
        let th = ws
            .store
            .create_thread_from(&app_store_of(&ws), create_input(profile, location))
            .unwrap();
        let sup = ThreadSupervisor::spawn(
            &project::db_path(&dir.0),
            &dir.app_db(),
            &dir.0,
            fake.clone(),
        )
        .unwrap();
        send_and_settle(&sup, &ws, &th.id, "Hello", 1);
        let expected = Changes {
            files: vec![crate::run::ChangedFile {
                path: "new.txt".into(),
                kind: FileChangeKind::Created,
                additions: 3,
                deletions: 0,
            }],
            truncated: true,
        };
        *fake.git.changes_result.lock().unwrap() = Ok(expected.clone());
        let expected_diff = FileDiff {
            path: "new.txt".into(),
            text: "+hello".into(),
            truncated: true,
        };
        *fake.git.file_diff_result.lock().unwrap() = Ok(expected_diff.clone());
        for active in [false, true] {
            if active {
                fake.sessions.hold_turn.store(true, Ordering::SeqCst);
                fake.sessions.push(ScriptedTurn::Hold {
                    confirm_interrupt: true,
                    initial_delta: None,
                });
                sup.send(ThreadCommand::SendMessage {
                    thread_id: th.id.clone(),
                    text: "Hold".into(),
                    attachments: Vec::new(),
                });
                wait("active turn", || {
                    ws.store.thread(&th.id).unwrap().status.is_active()
                });
            }
            sup.send(ThreadCommand::RefreshChanges {
                thread_id: th.id.clone(),
            });
            assert_eq!(changes_notice(&sup, &th.id), expected);
            sup.send(ThreadCommand::LoadDiff {
                thread_id: th.id.clone(),
                path: "new.txt".into(),
            });
            wait("diff notice", || {
                sup.notices().any(|notice| matches!(notice,
                ThreadNotice::Diff { thread_id, diff } if thread_id == th.id && diff == expected_diff))
            });
        }
        let (target, base) = if location == ExecutionLocation::Local {
            (dir.0.clone(), "HEAD")
        } else {
            (tree_dir(&dir.0, &th.id), crate::run::fake::BASE)
        };
        let calls = fake.git.git_calls.lock().unwrap();
        assert_eq!(
            calls
                .iter()
                .filter(|call| **call == format!("changes:{}:{base}", target.display()))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| **call == format!("file_diff:{}:{base}:new.txt", target.display()))
                .count(),
            2
        );
        drop(calls);
        *fake.git.changes_result.lock().unwrap() = Err("git_failed");
        sup.send(ThreadCommand::RefreshChanges {
            thread_id: th.id.clone(),
        });
        failure_code(&sup, "git_failed");
        *fake.git.file_diff_result.lock().unwrap() = Err("unsafe_path");
        sup.send(ThreadCommand::LoadDiff {
            thread_id: th.id.clone(),
            path: "../escape".into(),
        });
        failure_code(&sup, "unsafe_path");
    }
}

#[test]
fn commit_cleans_and_bounds_the_message_and_refreshes_even_when_nothing_changed() {
    let (dir, ws, profile) = setup_project("th-commit", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    sup.notices().for_each(drop);
    for (message, made) in [
        (" Title\u{1b}[31m\n\nBody\0\u{202e} ".into(), true),
        ("é".repeat(5000), false),
    ] {
        *fake.git.commit_message_result.lock().unwrap() = Ok(made);
        sup.send(ThreadCommand::Commit {
            thread_id: th.id.clone(),
            message,
        });
        changes_notice(&sup, &th.id);
    }
    let messages = fake.git.commit_messages.lock().unwrap();
    assert_eq!(
        messages[0],
        (
            Author {
                name: "SAIO".into(),
                email: "saio@saio.invalid".into()
            },
            "Title\n\nBody ".into()
        )
    );
    assert_eq!(messages[1].1.chars().count(), 4000);
    drop(messages);
    sup.send(ThreadCommand::Commit {
        thread_id: th.id.clone(),
        message: " \n\t\0 ".into(),
    });
    failure_code(&sup, "empty_message");
    assert_eq!(fake.git.commit_messages.lock().unwrap().len(), 2);
    *fake.git.commit_message_result.lock().unwrap() = Err("commit_failed");
    sup.send(ThreadCommand::Commit {
        thread_id: th.id.clone(),
        message: "Save".into(),
    });
    failure_code(&sup, "commit_failed");
    *fake.git.resume_error.lock().unwrap() = Some("worktree_failed");
    sup.send(ThreadCommand::Commit {
        thread_id: th.id.clone(),
        message: "Save".into(),
    });
    failure_code(&sup, "worktree_failed");
    assert_eq!(fake.git.commit_messages.lock().unwrap().len(), 3);
}

#[test]
fn merge_and_discard_refresh_changes_and_propagate_failures() {
    let (dir, ws, profile) = setup_project("th-merge-discard", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    sup.notices().for_each(drop);
    for outcome in [
        crate::run::Merged::Done {
            head: "merged".into(),
        },
        crate::run::Merged::UpToDate,
    ] {
        *fake.git.merge_into_base_result.lock().unwrap() = Ok(outcome);
        sup.send(ThreadCommand::Merge {
            thread_id: th.id.clone(),
        });
        let mut changed = false;
        let mut refreshed = false;
        wait("merge changed then refreshed", || {
            for notice in sup.notices() {
                match notice {
                    ThreadNotice::Changed(id) if id == th.id => changed = true,
                    ThreadNotice::Changes { thread_id, .. } if thread_id == th.id => {
                        assert!(changed);
                        refreshed = true;
                    }
                    ThreadNotice::Failed { error, .. } => panic!("merge failed: {error}"),
                    _ => {}
                }
            }
            refreshed
        });
    }
    for code in [
        "merge_base_dirty",
        "merge_base_moved",
        "merge_conflict",
        "git_failed",
        "worktree_failed",
    ] {
        *fake.git.merge_into_base_result.lock().unwrap() = Err(code);
        sup.send(ThreadCommand::Merge {
            thread_id: th.id.clone(),
        });
        failure_code(&sup, code);
    }
    let mut saved = ws.store.thread(&th.id).unwrap();
    let branch = saved.worktree_branch.clone();
    let base = saved.base_commit.clone();
    for unknown in [None, Some("--unsafe".into())] {
        saved.base_branch = unknown;
        ws.store.save_thread(&saved).unwrap();
        sup.send(ThreadCommand::Merge {
            thread_id: th.id.clone(),
        });
        failure_code(&sup, "base_branch_unknown");
    }
    sup.send(ThreadCommand::Discard {
        thread_id: th.id.clone(),
    });
    changes_notice(&sup, &th.id);
    assert!(
        fake.git
            .git_calls
            .lock()
            .unwrap()
            .contains(&format!("discard:{}", tree_dir(&dir.0, &th.id).display()))
    );
    let saved = ws.store.thread(&th.id).unwrap();
    assert_eq!(saved.worktree_branch, branch);
    assert_eq!(saved.base_commit, base);
    *fake.git.discard_result.lock().unwrap() = Err("git_failed");
    sup.send(ThreadCommand::Discard {
        thread_id: th.id.clone(),
    });
    failure_code(&sup, "git_failed");
}

fn mutating_git_commands(id: &str) -> Vec<ThreadCommand> {
    vec![
        ThreadCommand::Commit {
            thread_id: id.into(),
            message: "Save".into(),
        },
        ThreadCommand::Merge {
            thread_id: id.into(),
        },
        ThreadCommand::Discard {
            thread_id: id.into(),
        },
        ThreadCommand::RequestGit {
            thread_id: id.into(),
            action: GitJobAction::Push,
        },
        ThreadCommand::ApproveGit {
            thread_id: id.into(),
            request_id: "unknown".into(),
        },
        ThreadCommand::DenyGit {
            thread_id: id.into(),
            request_id: "unknown".into(),
        },
    ]
}

#[test]
fn mutating_git_actions_refuse_local_active_and_archived_threads() {
    let (dir, ws, profile) = setup_project("th-git-guards", true);
    let fake = scripted_in(&dir);
    let local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile.clone(), ExecutionLocation::Local),
        )
        .unwrap();
    let mut th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    // A Local thread commits and discards in the checkout, but has no branch to merge or push.
    for command in mutating_git_commands(&local.id).into_iter().filter(|c| {
        !matches!(
            c,
            ThreadCommand::Commit { .. } | ThreadCommand::Discard { .. }
        )
    }) {
        sup.send(command);
        failure_code(&sup, "git_action_local_unsupported");
    }
    th.status = ThreadStatus::Running;
    ws.store.save_thread(&th).unwrap();
    for command in mutating_git_commands(&th.id) {
        sup.send(command);
        failure_code(&sup, "thread_active");
    }
    th.status = ThreadStatus::Archived;
    th.archived = true;
    ws.store.save_thread(&th).unwrap();
    for command in mutating_git_commands(&th.id) {
        sup.send(command);
        failure_code(&sup, "thread_archived");
    }
    // Looking is refused too: it would rebuild the worktree that archive removed.
    for command in [
        ThreadCommand::RefreshChanges {
            thread_id: th.id.clone(),
        },
        ThreadCommand::LoadDiff {
            thread_id: th.id.clone(),
            path: "a.txt".into(),
        },
    ] {
        sup.send(command);
        failure_code(&sup, "thread_archived");
    }
    assert!(fake.git.git_calls.lock().unwrap().is_empty());
    assert!(fake.git.calls().is_empty());
    for command in mutating_git_commands(&th.id) {
        assert_eq!(
            admits(&command),
            !matches!(command, ThreadCommand::DenyGit { .. })
        );
    }
}

#[test]
fn merge_waits_for_a_local_turn_that_works_in_the_checkout() {
    let (dir, ws, profile) = setup_project("th-git-merge-local-turn", true);
    let fake = scripted_in(&dir);
    let mut local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile.clone(), ExecutionLocation::Local),
        )
        .unwrap();
    local.status = ThreadStatus::Running;
    ws.store.save_thread(&local).unwrap();
    let mut th = worktree_thread(&ws, profile);
    th.base_branch = Some("main".into());
    ws.store.save_thread(&th).unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    sup.send(ThreadCommand::Merge {
        thread_id: th.id.clone(),
    });
    failure_code(&sup, "local_turn_active");
    assert!(fake.git.calls().is_empty());
}

#[test]
fn local_commit_and_discard_wait_for_another_local_turn() {
    let (dir, ws, profile) = setup_project("th-git-local-exclusion", true);
    let fake = scripted_in(&dir);
    let idle = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile.clone(), ExecutionLocation::Local),
        )
        .unwrap();
    let active = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile, ExecutionLocation::Local),
        )
        .unwrap();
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
    sup.send(ThreadCommand::SendMessage {
        thread_id: active.id.clone(),
        text: "Work locally".into(),
        attachments: Vec::new(),
    });
    wait("other Local turn running", || {
        ws.store.thread(&active.id).unwrap().status == ThreadStatus::Running
    });
    let commands = || {
        [
            ThreadCommand::Commit {
                thread_id: idle.id.clone(),
                message: "Save".into(),
            },
            ThreadCommand::Discard {
                thread_id: idle.id.clone(),
            },
        ]
    };
    for command in commands() {
        sup.send(command);
        failure_code(&sup, "local_turn_active");
    }
    assert!(fake.git.commit_messages.lock().unwrap().is_empty());
    assert!(
        !fake
            .git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.starts_with("commit_message:") || call.starts_with("discard:"))
    );
    assert_eq!(
        ws.store.thread(&idle.id).unwrap().status,
        ThreadStatus::Idle
    );

    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    wait("other Local turn finished", || {
        ws.store.thread(&active.id).unwrap().status == ThreadStatus::Idle
    });
    for command in commands() {
        sup.send(command);
        changes_notice(&sup, &idle.id);
    }
    let calls = fake.git.git_calls.lock().unwrap();
    for action in ["commit_message", "discard"] {
        assert_eq!(
            calls
                .iter()
                .filter(|call| **call == format!("{action}:{}", dir.0.display()))
                .count(),
            1,
            "{action}: {calls:?}"
        );
    }
}

#[test]
fn commit_and_discard_on_a_local_thread_work_in_the_project_checkout() {
    let (dir, ws, profile) = setup_project("th-git-local", true);
    let fake = scripted_in(&dir);
    let local = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile, ExecutionLocation::Local),
        )
        .unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    sup.send(ThreadCommand::Commit {
        thread_id: local.id.clone(),
        message: "Save".into(),
    });
    changes_notice(&sup, &local.id);
    sup.send(ThreadCommand::Discard {
        thread_id: local.id.clone(),
    });
    changes_notice(&sup, &local.id);
    let calls = fake.git.git_calls.lock().unwrap();
    for call in ["commit_message", "discard"] {
        assert!(
            calls.contains(&format!("{call}:{}", dir.0.display())),
            "{call}: {calls:?}"
        );
    }
    assert!(!calls.iter().any(|c| c.starts_with("merge_into_base:")));
}

#[test]
fn push_and_pull_request_run_at_the_operator_click_bound_to_the_branch_head() {
    let (dir, ws, profile) = setup_project("th-git-approval", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    let branch = ws.store.thread(&th.id).unwrap().worktree_branch.unwrap();
    let pushes = || {
        fake.git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| **c == format!("push:{branch}"))
            .count()
    };

    // The click pushes without a confirmation.
    let request = request_git(&sup, &ws, &th.id, GitJobAction::Push);
    let item = wait_git(&ws, &th.id, &request, GitJobStatus::Done);
    assert!(matches!(
        item.kind,
        ThreadItemKind::GitJob {
            decided_at: Some(_),
            ..
        }
    ));
    assert_eq!(pushes(), 1);
    assert!(ws.store.threads_with_pending_git_job().unwrap().is_empty());
    assert!(fake.git.pull_requests.lock().unwrap().is_empty());
    for command in [
        ThreadCommand::ApproveGit {
            thread_id: th.id.clone(),
            request_id: request,
        },
        ThreadCommand::DenyGit {
            thread_id: th.id.clone(),
            request_id: "unknown".into(),
        },
    ] {
        sup.send(command);
        failure_code(&sup, "git_approval_stale");
    }

    // A pull request needs the branch on the remote.
    let request = request_git(&sup, &ws, &th.id, GitJobAction::PullRequest);
    failure_code(&sup, "remote_failed");
    let item = wait_git(&ws, &th.id, &request, GitJobStatus::Failed);
    assert!(
        matches!(item.kind, ThreadItemKind::GitJob { detail: Some(ref code), .. } if code == "remote_failed")
    );
    assert!(fake.git.pull_requests.lock().unwrap().is_empty());

    *fake.git.remote_result.lock().unwrap() = Ok(true);
    let request = request_git(&sup, &ws, &th.id, GitJobAction::PullRequest);
    wait_git(&ws, &th.id, &request, GitJobStatus::Done);
    assert_eq!(
        *fake.git.pull_requests.lock().unwrap(),
        vec![(
            branch.clone(),
            "Hello".into(),
            format!("SAIO thread {} on branch {branch}.", th.id)
        )]
    );
    *fake.git.pr_exists_result.lock().unwrap() = Ok(true);
    for action in [GitJobAction::Push, GitJobAction::PullRequest] {
        let request = request_git(&sup, &ws, &th.id, action);
        wait_git(&ws, &th.id, &request, GitJobStatus::Done);
    }
    assert_eq!(fake.git.pull_requests.lock().unwrap().len(), 1);
    assert_eq!(pushes(), 1);

    // A job an older SAIO left waiting is replaced by the next click.
    let left = saved_job(&ws, &th.id, GitJobAction::Push);
    let request = request_git(&sup, &ws, &th.id, GitJobAction::Push);
    wait_git(&ws, &th.id, &left, GitJobStatus::Withdrawn);
    wait_git(&ws, &th.id, &request, GitJobStatus::Done);
}

#[test]
fn git_workers_keep_the_supervisor_responsive_and_count_as_busy() {
    let (dir, ws, profile) = setup_project("th-git-worker", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    fake.git.hold_remote.store(true, Ordering::SeqCst);
    let request = request_git(&sup, &ws, &th.id, GitJobAction::Push);
    wait("remote call entered", || {
        fake.git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("remote_has:"))
    });
    assert!(sup.busy());
    sup.send(ThreadCommand::RefreshChanges {
        thread_id: th.id.clone(),
    });
    changes_notice(&sup, &th.id);
    for command in [
        ThreadCommand::RequestGit {
            thread_id: th.id.clone(),
            action: GitJobAction::Push,
        },
        ThreadCommand::SendMessage {
            thread_id: th.id.clone(),
            text: "Race".into(),
            attachments: Vec::new(),
        },
        ThreadCommand::Archive {
            thread_id: th.id.clone(),
        },
    ] {
        sup.send(command);
        failure_code(&sup, "thread_active");
    }
    for command in [
        ThreadCommand::ApproveGit {
            thread_id: th.id.clone(),
            request_id: request.clone(),
        },
        ThreadCommand::DenyGit {
            thread_id: th.id.clone(),
            request_id: request.clone(),
        },
    ] {
        sup.send(command);
        failure_code(&sup, "git_approval_stale");
    }
    *fake.git.branch_head_result.lock().unwrap() = Ok("changed-while-checking-remote".into());
    fake.git.hold_remote.store(false, Ordering::SeqCst);
    failure_code(&sup, "git_approval_stale");
    wait_git(&ws, &th.id, &request, GitJobStatus::Withdrawn);
    assert!(
        !fake
            .git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("push:"))
    );
    wait("worker no longer busy", || !sup.busy());
}

#[test]
fn git_worker_errors_and_panics_are_persisted_as_failure_codes() {
    let (dir, ws, profile) = setup_project("th-git-errors", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    for (action, code, panics) in [
        (GitJobAction::Push, "remote_failed", false),
        (GitJobAction::Push, "push_failed", false),
        (GitJobAction::PullRequest, "pr_failed", false),
        (GitJobAction::Push, "push_failed", true),
    ] {
        fake.git.panic_remote.store(panics, Ordering::SeqCst);
        *fake.git.remote_result.lock().unwrap() = if code == "remote_failed" {
            Err(code)
        } else {
            Ok(action == GitJobAction::PullRequest)
        };
        *fake.git.push_result.lock().unwrap() = Err("push_failed");
        *fake.git.pr_result.lock().unwrap() = Err("pr_failed");
        let request = request_git(&sup, &ws, &th.id, action);
        failure_code(&sup, code);
        let item = wait_git(&ws, &th.id, &request, GitJobStatus::Failed);
        assert!(
            matches!(item.kind, ThreadItemKind::GitJob { detail: Some(ref detail), .. } if detail == code)
        );
    }
}

#[test]
fn shutdown_stops_sessions_before_waiting_for_git_and_persists_the_result() {
    let (dir, ws, profile) = setup_project("th-git-shutdown", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile.clone());
    let other = ws
        .store
        .create_thread_from(
            &app_store_of(&ws),
            create_input(profile, ExecutionLocation::Local),
        )
        .unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: None,
    });
    sup.send(ThreadCommand::SendMessage {
        thread_id: other.id.clone(),
        text: "Hold".into(),
        attachments: Vec::new(),
    });
    wait("other turn running", || {
        ws.store.thread(&other.id).unwrap().status.is_active()
    });
    fake.git.hold_remote.store(true, Ordering::SeqCst);
    let request = request_git(&sup, &ws, &th.id, GitJobAction::Push);
    wait("remote entered", || {
        fake.git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("remote_has:"))
    });
    sup.request_shutdown();
    wait("sessions shut down before remote finishes", || {
        fake.sessions.shut_down.load(Ordering::SeqCst) == 2
    });
    wait_git(&ws, &th.id, &request, GitJobStatus::Approved);
    assert!(sup.busy());
    fake.git.hold_remote.store(false, Ordering::SeqCst);
    drop(sup);
    wait_git(&ws, &th.id, &request, GitJobStatus::Done);
    assert_eq!(
        ws.store.thread(&other.id).unwrap().status,
        ThreadStatus::Interrupted
    );
}

#[test]
fn archive_shutdown_and_startup_withdraw_unfinished_git_jobs() {
    let (dir, ws, profile) = setup_project("th-git-withdraw", true);
    let fake = scripted_in(&dir);
    let th = worktree_thread(&ws, profile.clone());
    let other = worktree_thread(&ws, profile);
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &dir.app_db(),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    send_and_settle(&sup, &ws, &th.id, "Hello", 1);
    send_and_settle(&sup, &ws, &other.id, "Other", 1);
    let request = saved_job(&ws, &th.id, GitJobAction::Push);
    let pending = saved_job(&ws, &other.id, GitJobAction::PullRequest);
    sup.send(ThreadCommand::Archive {
        thread_id: th.id.clone(),
    });
    wait("archived", || ws.store.thread(&th.id).unwrap().archived);
    wait_git(&ws, &th.id, &request, GitJobStatus::Withdrawn);
    drop(sup);
    wait_git(&ws, &other.id, &pending, GitJobStatus::Withdrawn);
    for status in [GitJobStatus::Pending, GitJobStatus::Approved] {
        let mut item = git_items(&ws, &other.id).pop().unwrap();
        if let ThreadItemKind::GitJob {
            status: saved,
            decided_at,
            ..
        } = &mut item.kind
        {
            *saved = status;
            *decided_at = None;
        }
        ws.store.save_thread_item(&item).unwrap();
        ws.store.interrupt_threads().unwrap();
        let item = wait_git(&ws, &other.id, &pending, GitJobStatus::Withdrawn);
        assert!(matches!(
            item.kind,
            ThreadItemKind::GitJob {
                decided_at: Some(_),
                ..
            }
        ));
    }
    assert!(
        !fake
            .git
            .git_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("push:") || c.starts_with("open_pull_request:"))
    );
}
