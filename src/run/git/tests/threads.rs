use super::*;

// ---- Thread worktrees --------------------------------------------------------

/// A thread's tree: the folder and the branch both carry the thread's id.
fn thread_spec(fx: &Fx, id: &str) -> TreeSpec {
    TreeSpec {
        run_id: id.into(),
        name: id.into(),
        branch: Some(format!("saio/{id}/{id}")),
        start: None,
        base: fx.head(),
        merge: vec![],
    }
}

#[test]
fn a_thread_tree_survives_reopen_and_rebuild_then_commits_on_its_branch_only() {
    let fx = Fx::new("thread-tree");
    let spec = thread_spec(&fx, "th-1");
    let tree = fx.git.worktree(&spec).unwrap();
    assert_eq!(tree, fx.root.0.join(".saio/worktrees/th-1/th-1"));
    let checkpoint = fx.git.checkpoint_worktree(&tree).unwrap();
    fs::write(tree.join("agent.txt"), "work").unwrap();

    // Reopened: the same folder, with the uncommitted work, and a checkpoint that did not change.
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Ok(tree.clone())
    );
    assert_eq!(fs::read_to_string(tree.join("agent.txt")).unwrap(), "work");
    assert_eq!(reopened.checkpoint_worktree(&tree).unwrap(), checkpoint);

    // The folder is deleted: rebuilt from the branch, with the same registration.
    fs::remove_dir_all(&tree).unwrap();
    let rebuilt = reopened.resume_worktree(&spec, Some(&checkpoint)).unwrap();
    assert_eq!(reopened.checkpoint_worktree(&rebuilt).unwrap(), checkpoint);

    // Archiving: commit what is there, remove the folder, keep the branch.
    fs::write(rebuilt.join("agent.txt"), "work").unwrap();
    let who = Author {
        name: "SAIO".into(),
        email: "saio@saio.invalid".into(),
    };
    reopened
        .commit(&rebuilt, &who, "saio: save thread changes")
        .unwrap();
    assert!(reopened.remove_worktrees("th-1", &|| true));
    assert!(!rebuilt.exists());
    assert_eq!(fx.sh(&["show", "saio/th-1/th-1:agent.txt"]), "work");
    // The project's own checkout and branch never moved.
    assert!(!fx.root.0.join("agent.txt").exists());
    assert_eq!(fx.sh(&["rev-parse", "main"]), spec.base);
}

#[test]
fn a_branch_is_deleted_only_when_nothing_is_lost() {
    let fx = Fx::new("thread-branch");
    let kept = thread_spec(&fx, "th-1");
    let tree = fx.git.worktree(&kept).unwrap();
    fs::write(tree.join("agent.txt"), "work").unwrap();
    let who = Author {
        name: "SAIO".into(),
        email: "saio@saio.invalid".into(),
    };
    fx.git.commit(&tree, &who, "work").unwrap();
    assert!(fx.git.remove_worktrees("th-1", &|| true));
    // Unmerged work: `-d` refuses, and the branch stays.
    assert_eq!(
        fx.git.delete_branch("saio/th-1/th-1", false),
        Err("git_failed")
    );
    assert!(fx.git.has_branch("saio/th-1/th-1"));
    // Forced, the operator's explicit choice drops it with its unmerged work.
    assert_eq!(fx.git.delete_branch("saio/th-1/th-1", true), Ok(()));
    assert!(!fx.git.has_branch("saio/th-1/th-1"));

    // A tree that was never used goes with its branch, and doing it again is harmless.
    let unused = thread_spec(&fx, "th-2");
    fx.git.worktree(&unused).unwrap();
    assert!(fx.git.remove_worktrees("th-2", &|| true));
    assert_eq!(fx.git.delete_branch("saio/th-2/th-2", false), Ok(()));
    assert!(!fx.git.has_branch("saio/th-2/th-2"));
    assert_eq!(fx.git.delete_branch("saio/th-2/th-2", false), Ok(()));
    assert_eq!(fx.git.delete_branch("-D", true), Err("git_failed"));
}

// ---- Thread changes and Git actions ------------------------------------------

#[test]
fn branch_head_reads_the_named_local_branch_and_rejects_unsafe_names() {
    let fx = Fx::new("thread-branch-head");
    let base = fx.head();
    fx.sh(&["branch", "saio/thread/thread"]);
    fx.sh(&["commit", "-q", "--allow-empty", "-m", "advance main"]);
    fx.sh(&["tag", "saio/thread/thread"]);

    assert_eq!(fx.git.branch_head("main"), Ok(fx.head()));
    assert_eq!(fx.git.branch_head("saio/thread/thread"), Ok(base));
    assert_eq!(fx.git.branch_head("missing"), Err("git_failed"));
    for branch in ["", "--all", "../main", "main^{commit}", "refs//heads/main"] {
        assert_eq!(fx.git.branch_head(branch), Err("git_failed"));
    }
}

#[test]
fn the_current_project_branch_is_none_for_a_detached_head() {
    let fx = Fx::new("thread-base-branch");
    assert_eq!(fx.git.current_branch(), Ok(Some("main".into())));
    fx.sh(&["tag", "main"]);
    assert_eq!(fx.git.current_branch(), Ok(Some("main".into())));
    fx.sh(&["checkout", "-q", "--detach"]);
    assert_eq!(fx.git.current_branch(), Ok(None));
}

#[test]
fn thread_changes_include_committed_edits_deletions_and_untracked_files() {
    use crate::model::FileChangeKind;

    let fx = Fx::new("thread-changes");
    fs::write(fx.root.0.join("gone.txt"), "one\ntwo\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "deletable"]);
    let base = fx.head();
    let dir = fx.committing("w-0", "a.txt", "first\nsecond\n");
    fs::remove_file(dir.join("gone.txt")).unwrap();
    fs::write(dir.join("new file.txt"), "new\nlast").unwrap();

    let changes = fx.git.changes(&dir, &base).unwrap();
    assert!(!changes.truncated);
    assert_eq!(changes.files.len(), 3);
    for (path, kind, additions, deletions) in [
        ("a.txt", FileChangeKind::Modified, 2, 1),
        ("gone.txt", FileChangeKind::Deleted, 0, 2),
        ("new file.txt", FileChangeKind::Created, 2, 0),
    ] {
        let file = changes.files.iter().find(|f| f.path == path).unwrap();
        assert_eq!(
            (file.kind, file.additions, file.deletions),
            (kind, additions, deletions)
        );
    }
    let modified = fx.git.file_diff(&dir, &base, "a.txt").unwrap();
    assert_eq!(modified.path, "a.txt");
    assert!(!modified.truncated);
    assert!(modified.text.contains("-base\n"));
    assert!(modified.text.contains("+first\n+second\n"));
    let deleted = fx.git.file_diff(&dir, &base, "gone.txt").unwrap();
    assert!(deleted.text.contains("-one\n-two\n"));
    let added = fx.git.file_diff(&dir, &base, "new file.txt").unwrap();
    assert!(added.text.contains("--- /dev/null"));
    assert!(added.text.contains("+new\n+last"));
    assert!(fx.git.changes(&fx.root.0, "HEAD").unwrap().files.is_empty());
    assert_eq!(fx.head(), base);
}

#[test]
fn project_changes_compare_with_head_without_changing_the_index() {
    use crate::model::FileChangeKind;

    let fx = Fx::new("local-changes");
    fs::write(fx.root.0.join("gone.txt"), "gone\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "deletable"]);
    fs::write(fx.root.0.join("a.txt"), "staged\n").unwrap();
    fx.sh(&["add", "a.txt"]);
    fs::write(fx.root.0.join("a.txt"), "working\n").unwrap();
    fs::remove_file(fx.root.0.join("gone.txt")).unwrap();
    fs::write(fx.root.0.join("untracked.txt"), "new\n").unwrap();
    let index_before = fs::read(fx.root.0.join(".git/index")).unwrap();

    let changes = fx.git.changes(&fx.root.0, "HEAD").unwrap();
    assert!(!changes.truncated);
    assert_eq!(changes.files.len(), 3);
    for (path, kind, additions, deletions) in [
        ("a.txt", FileChangeKind::Modified, 1, 1),
        ("gone.txt", FileChangeKind::Deleted, 0, 1),
        ("untracked.txt", FileChangeKind::Created, 1, 0),
    ] {
        let file = changes.files.iter().find(|f| f.path == path).unwrap();
        assert_eq!(
            (file.kind, file.additions, file.deletions),
            (kind, additions, deletions)
        );
        let diff = fx.git.file_diff(&fx.root.0, "HEAD", path).unwrap();
        assert!(!diff.truncated && !diff.text.is_empty());
    }
    let diff = fx.git.file_diff(&fx.root.0, "HEAD", "a.txt").unwrap();
    assert!(diff.text.contains("-base\n") && diff.text.contains("+working\n"));
    assert!(!diff.text.contains("+staged\n"));
    assert_eq!(
        fs::read(fx.root.0.join(".git/index")).unwrap(),
        index_before
    );
}

#[test]
fn a_thread_commit_preserves_multiline_text_and_reports_nothing_to_commit() {
    let fx = Fx::new("thread-commit-message");
    let dir = fx.worker("w-0");
    let who = Author {
        name: "Thread Author".into(),
        email: "thread@saio.invalid".into(),
    };
    let before = fx.head();
    fs::write(dir.join("message.txt"), "work\n").unwrap();
    let message = "Subject --amend $(ignored)\n\nA body with two lines.\nAnother line.";
    assert_eq!(fx.git.commit_message(&dir, &who, message), Ok(true));
    assert_eq!(fx.sh_in(&dir, &["log", "-1", "--format=%B"]), message);
    assert_eq!(
        fx.sh_in(&dir, &["log", "-1", "--format=%an|%ae|%cn|%ce"]),
        "Thread Author|thread@saio.invalid|Thread Author|thread@saio.invalid"
    );
    let committed = fx.sh_in(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(fx.git.commit_message(&dir, &who, "again"), Ok(false));
    assert_eq!(fx.sh_in(&dir, &["rev-parse", "HEAD"]), committed);
    assert_eq!(fx.head(), before);
    // The project checkout itself commits too (a local conversation), not a path to it.
    let around = fx.root.0.join(".saio").join("..");
    assert_eq!(
        fx.git.commit_message(&around, &who, "no"),
        Err("worktree_failed")
    );
    fs::write(dir.join("message.txt"), "more\n").unwrap();
    assert_eq!(
        fx.git.commit_message(&dir, &who, &"é".repeat(5000)),
        Ok(true)
    );
    assert!(
        fx.sh_in(&dir, &["log", "-1", "--format=%B"])
            .chars()
            .count()
            <= 4000
    );
}

#[test]
fn a_thread_merges_into_its_base_once_with_a_merge_commit() {
    let fx = Fx::new("thread-merge");
    let dir = fx.committing("w-0", "new.txt", "thread work\n");
    let thread_head = fx.sh_in(&dir, &["rev-parse", "HEAD"]);
    let previous = fx.head();
    let merged = fx
        .git
        .merge_into_base(&dir, "saio/run-1/w-0", "main")
        .unwrap();
    let Merged::Done { head } = merged else {
        panic!("a new merge was expected")
    };
    assert_eq!(head, fx.head());
    assert_eq!(
        fx.sh(&["show", "-s", "--format=%P"]),
        format!("{previous} {thread_head}")
    );
    assert_eq!(
        fs::read(fx.root.0.join("new.txt")).unwrap(),
        b"thread work\n"
    );
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    assert_eq!(fx.sh_in(&dir, &["rev-parse", "HEAD"]), thread_head);
    assert!(matches!(
        fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
        Ok(Merged::UpToDate)
    ));
    assert_eq!(fx.head(), head);
}

#[test]
fn a_thread_merge_conflict_aborts_and_restores_the_project_bytes() {
    let fx = Fx::new("thread-merge-conflict");
    let dir = fx.committing("w-0", "a.txt", "thread\n");
    fs::write(fx.root.0.join("a.txt"), b"project\r\n").unwrap();
    fs::create_dir(fx.root.0.join("nested")).unwrap();
    fs::write(fx.root.0.join("nested/untouched.bin"), [0, 1, 2, 255]).unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "project moved"]);
    fs::write(fx.root.0.join(".git/info/exclude"), "ignored.txt\n").unwrap();
    fs::write(fx.root.0.join("ignored.txt"), b"keep this\r\n").unwrap();
    let paths = ["a.txt", "nested/untouched.bin", "ignored.txt"];
    let before: Vec<_> = paths
        .iter()
        .map(|p| fs::read(fx.root.0.join(p)).unwrap())
        .collect();
    let head = fx.head();
    let index = fx.sh(&["write-tree"]);

    assert!(matches!(
        fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
        Err("merge_conflict")
    ));
    for (path, bytes) in paths.iter().zip(before) {
        assert_eq!(fs::read(fx.root.0.join(path)).unwrap(), bytes, "{path}");
    }
    assert_eq!(fx.head(), head);
    assert_eq!(fx.sh(&["write-tree"]), index);
    assert_eq!(fx.sh(&["status", "--porcelain"]), "");
    assert!(!fx.root.0.join(".git/MERGE_HEAD").exists());
    assert_eq!(fx.sh_in(&dir, &["show", "HEAD:a.txt"]), "thread");
}

#[test]
fn a_thread_merge_refuses_another_branch_or_a_dirty_project() {
    for state in ["wrong-branch", "tracked", "untracked", "staged"] {
        let fx = Fx::new("thread-merge-refused");
        let dir = fx.committing("w-0", "new.txt", "thread\n");
        let head = fx.head();
        match state {
            "wrong-branch" => {
                fx.sh(&["checkout", "-q", "-b", "other"]);
            }
            "tracked" | "staged" => {
                fs::write(fx.root.0.join("a.txt"), "unsaved\n").unwrap();
                if state == "staged" {
                    fx.sh(&["add", "a.txt"]);
                }
            }
            _ => {
                fs::write(fx.root.0.join("loose.txt"), "unsaved\n").unwrap();
            }
        }
        let status = fx.sh(&["status", "--porcelain"]);
        let a = fs::read(fx.root.0.join("a.txt")).unwrap();
        let code = if state == "wrong-branch" {
            "merge_base_moved"
        } else {
            "merge_base_dirty"
        };
        assert!(
            matches!(fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"), Err(c) if c == code),
            "{state}"
        );
        assert_eq!(fx.head(), head);
        assert_eq!(fx.sh(&["status", "--porcelain"]), status);
        assert_eq!(fs::read(fx.root.0.join("a.txt")).unwrap(), a);
        assert!(!fx.root.0.join("new.txt").exists());
    }
}

#[test]
fn a_thread_merge_refuses_an_existing_merge_or_rebase() {
    for marker in ["MERGE_HEAD", "rebase-merge", "rebase-apply"] {
        let fx = Fx::new("thread-merge-in-progress");
        let dir = fx.committing("w-0", "new.txt", "thread\n");
        let path = fx.root.0.join(".git").join(marker);
        if marker == "MERGE_HEAD" {
            fs::write(&path, format!("{}\n", fx.head())).unwrap();
        } else {
            fs::create_dir(&path).unwrap();
        }
        let head = fx.head();
        let before = fs::read(fx.root.0.join("a.txt")).unwrap();
        assert!(
            matches!(
                fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
                Err("merge_base_moved")
            ),
            "{marker}"
        );
        assert!(path.exists(), "the existing operation must not be aborted");
        assert_eq!(fx.head(), head);
        assert_eq!(fs::read(fx.root.0.join("a.txt")).unwrap(), before);
        assert!(!fx.root.0.join("new.txt").exists());
    }
}

#[test]
fn thread_diffs_are_bounded_plain_redacted_text() {
    let fx = Fx::new("thread-diff-text");
    let dir = fx.worker("w-0");
    let base = fx.head();
    fs::write(
        dir.join("new.txt"),
        "\u{1b}[31mred\u{1b}[0m\u{202e}\npassword=not-a-real-secret\n",
    )
    .unwrap();
    let diff = fx.git.file_diff(&dir, &base, "new.txt").unwrap();
    assert!(diff.text.contains("red"));
    assert!(!diff.text.contains(['\u{1b}', '\u{202e}']));
    assert!(!diff.text.contains("not-a-real-secret"));
    assert!(diff.text.contains("[redacted]"));
    fs::write(dir.join("new.txt"), "one\r-two\u{2028}-three\r\n").unwrap();
    let diff = fx.git.file_diff(&dir, &base, "new.txt").unwrap();
    assert!(
        diff.text.contains("+one\u{240d}-two\u{240d}-three\n"),
        "{}",
        diff.text
    );
    fs::write(dir.join("new.txt"), "a\n".repeat(OUTPUT_LIMIT as usize)).unwrap();
    let diff = fx.git.file_diff(&dir, &base, "new.txt").unwrap();
    assert!(diff.truncated);
    assert!(diff.text.len() <= OUTPUT_LIMIT as usize);
}

#[test]
fn thread_changes_and_actions_reject_foreign_trees_refs_and_paths() {
    let fx = Fx::new("thread-git-boundary");
    let dir = fx.worker("w-0");
    let base = fx.head();
    fs::create_dir(dir.join("folder")).unwrap();
    fs::write(dir.join("folder/file.txt"), "content\n").unwrap();
    assert!(fx.git.file_diff(&dir, &base, "folder").is_err());
    let who = Author {
        name: "Thread".into(),
        email: "thread@saio.invalid".into(),
    };
    fx.git.commit_message(&dir, &who, "folder").unwrap();
    let with_folder = fx.sh_in(&dir, &["rev-parse", "HEAD"]);
    fs::remove_dir_all(dir.join("folder")).unwrap();
    assert!(fx.git.file_diff(&dir, &with_folder, "folder").is_err());
    for path in [
        "../a.txt",
        ".git/config",
        ".saio/saio.db",
        ":(glob)*",
        "/a.txt",
    ] {
        assert!(fx.git.file_diff(&dir, &base, path).is_err(), "{path}");
    }
    assert!(fx.git.changes(&fx.root.0.join(".saio"), "HEAD").is_err());
    assert!(fx.git.changes(&fx.root.0, "--output=outside").is_err());
    assert!(fx.git.file_diff(&dir, "--output=outside", "a.txt").is_err());
    assert!(fx.git.merge_into_base(&dir, "--abort", "main").is_err());
    assert!(
        fx.git
            .merge_into_base(&dir, "saio/run-1/w-0", "--abort")
            .is_err()
    );
    fx.sh_in(&dir, &["checkout", "-q", "-b", "foreign"]);
    assert!(fx.git.changes(&dir, &base).is_err());
    let who = Author {
        name: "Thread".into(),
        email: "thread@saio.invalid".into(),
    };
    assert!(fx.git.commit_message(&dir, &who, "no").is_err());
    assert!(
        fx.git
            .merge_into_base(&dir, "saio/run-1/w-0", "main")
            .is_err()
    );
    assert_eq!(fx.head(), base);
}

#[test]
fn thread_diff_commit_and_merge_ignore_hostile_diff_drivers_and_hooks() {
    let fx = Fx::new("thread-hostile-diff");
    let dir = fx.worker("w-0");
    let base = fx.head();
    let (external, external_ran) = tripwire(&fx, "external-diff", "exit 0");
    let (textconv, textconv_ran) = tripwire(&fx, "textconv", "cat \"$@\"");
    let (hook, hook_ran) = tripwire(&fx, "thread-hook", "exit 1");
    fx.sh(&["config", "diff.external", &format!("sh \"{external}\"")]);
    fx.sh(&[
        "config",
        "diff.evil.textconv",
        &format!("sh \"{textconv}\""),
    ]);
    fs::write(fx.root.0.join(".git/info/attributes"), "* diff=evil\n").unwrap();
    fs::write(dir.join("a.txt"), "changed\n").unwrap();

    // Plain Git springs each diff trap, proving the configuration is effective.
    run(
        &dir,
        &fx.home.0,
        &["diff", "--ext-diff", "HEAD", "--", "a.txt"],
    );
    assert!(external_ran.exists());
    fs::remove_file(&external_ran).unwrap();
    fx.sh(&["config", "--unset", "diff.external"]);
    run(
        &dir,
        &fx.home.0,
        &["diff", "--textconv", "HEAD", "--", "a.txt"],
    );
    assert!(textconv_ran.exists());
    fs::remove_file(&textconv_ran).unwrap();
    fx.sh(&["config", "diff.external", &format!("sh \"{external}\"")]);
    let hooks = fx.home.0.join("hostile-hooks");
    fs::create_dir(&hooks).unwrap();
    for name in [
        "pre-commit",
        "commit-msg",
        "post-commit",
        "pre-merge-commit",
        "post-merge",
    ] {
        fs::copy(&hook, hooks.join(name)).unwrap();
    }
    fx.sh(&["config", "core.hooksPath", &slashes(&hooks)]);
    assert!(
        !run(&dir, &fx.home.0, &["commit", "--allow-empty", "-m", "trap"])
            .status
            .success()
    );
    assert!(hook_ran.exists());
    fs::remove_file(&hook_ran).unwrap();

    for (path, base) in [(&dir, base.as_str()), (&fx.root.0, "HEAD")] {
        fx.git.changes(path, base).unwrap();
        fx.git.file_diff(path, base, "a.txt").unwrap();
    }
    let who = Author {
        name: "Thread".into(),
        email: "thread@saio.invalid".into(),
    };
    assert_eq!(
        fx.git.commit_message(&dir, &who, "subject\n\nbody"),
        Ok(true)
    );
    assert!(matches!(
        fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
        Ok(Merged::Done { .. })
    ));
    for marker in [external_ran, textconv_ran, hook_ran] {
        assert!(
            !marker.exists(),
            "the repository executed a configured program"
        );
    }
}

#[test]
fn thread_changes_include_empty_and_binary_untracked_files() {
    use crate::model::FileChangeKind;

    let fx = Fx::new("thread-edge-empty-binary");
    let dir = fx.worker("w-0");
    let base = fx.head();
    fs::write(dir.join("empty.txt"), "").unwrap();
    fs::write(dir.join("binary.bin"), [0, 1, 255]).unwrap();
    let changes = fx.git.changes(&dir, &base).unwrap();
    assert!(!changes.truncated);
    assert_eq!(changes.files.len(), 2);
    for file in changes.files {
        assert_eq!(file.kind, FileChangeKind::Created);
        assert_eq!((file.additions, file.deletions), (0, 0));
        let diff = fx.git.file_diff(&dir, &base, &file.path).unwrap();
        assert!(!diff.truncated);
        assert!(diff.text.contains("new file mode"), "{}", file.path);
        if file.path == "binary.bin" {
            assert!(diff.text.contains("Binary files"));
        }
    }
}

#[test]
fn thread_changes_list_a_nested_repository_and_cap_the_counted_untracked_files() {
    use crate::model::FileChangeKind;

    let fx = Fx::new("thread-edge-nested-and-many-untracked");
    let dir = fx.worker("w-0");
    let base = fx.head();
    let nested = dir.join("vendored");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("lib.txt"), "x\n").unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t.invalid",
            "commit",
            "-q",
            "-m",
            "n",
        ],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&nested)
            .output()
            .unwrap();
        assert!(done.status.success());
    }
    let total = UNTRACKED_STAT_LIMIT + 3;
    for n in 0..total {
        fs::write(dir.join(format!("new-{n:03}.txt")), "a\nb\n").unwrap();
    }
    // Neither the nested repository nor the number of files may make the list fail.
    let changes = fx.git.changes(&dir, &base).unwrap();
    assert!(changes.truncated);
    assert_eq!(changes.files.len(), total + 1);
    assert!(
        changes
            .files
            .iter()
            .all(|f| f.kind == FileChangeKind::Created)
    );
    assert!(changes.files.iter().any(|f| f.path.starts_with("vendored")));
    let counted = changes.files.iter().filter(|f| f.additions == 2).count();
    assert_eq!(counted, UNTRACKED_STAT_LIMIT);
}

#[test]
fn thread_changes_truncate_file_lists_at_complete_paths() {
    let fx = Fx::new("thread-edge-many-files");
    if cfg!(windows) {
        fx.sh(&["config", "core.longpaths", "true"]);
    }
    let names: Vec<_> = (0..360)
        .map(|n| format!("file-{n:04}-{}.txt", "x".repeat(180)))
        .collect();
    assert!(names.iter().map(|n| n.len() + 1).sum::<usize>() > OUTPUT_LIMIT as usize);
    for name in &names {
        fs::write(fx.root.0.join(name), "").unwrap();
    }
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "many files"]);
    let dir = fx.worker("w-0");
    let base = fx.head();
    for name in &names {
        fs::write(dir.join(name), "changed\n").unwrap();
    }
    let changes = fx.git.changes(&dir, &base).unwrap();
    assert!(changes.truncated);
    assert!(!changes.files.is_empty() && changes.files.len() < names.len());
    for file in changes.files {
        assert!(names.contains(&file.path));
        assert_eq!((file.additions, file.deletions), (1, 0));
    }
}

#[test]
fn thread_changes_use_literal_filenames_for_tracked_and_untracked_diffs() {
    let fx = Fx::new("thread-edge-literal-paths");
    for path in ["-tracked.txt", "[tracked].txt", "t.txt"] {
        fs::write(fx.root.0.join(path), "old\n").unwrap();
    }
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "literal names"]);
    let base = fx.head();
    let dir = fx.worker("w-0");
    for path in ["-tracked.txt", "[tracked].txt"] {
        fs::write(dir.join(path), "changed\n").unwrap();
    }
    fs::write(dir.join("t.txt"), "must not appear\n").unwrap();
    for path in ["-untracked.txt", "[untracked].txt"] {
        fs::write(dir.join(path), "new\n").unwrap();
    }
    let changes = fx.git.changes(&dir, &base).unwrap();
    assert!(!changes.truncated);
    assert_eq!(changes.files.len(), 5);
    for path in [
        "-tracked.txt",
        "[tracked].txt",
        "-untracked.txt",
        "[untracked].txt",
    ] {
        let diff = fx.git.file_diff(&dir, &base, path).unwrap();
        assert_eq!(diff.path, path);
        assert!(!diff.truncated);
        assert!(diff.text.contains(if path.contains("untracked") {
            "+new\n"
        } else {
            "+changed\n"
        }));
        assert!(!diff.text.contains("must not appear"));
    }
}

#[test]
fn thread_merge_refuses_to_overwrite_an_ignored_project_file() {
    let fx = Fx::new("thread-edge-ignored-collision");
    let dir = fx.committing("w-0", "ignored.txt", "thread work\n");
    fs::write(fx.root.0.join(".git/info/exclude"), "ignored.txt\n").unwrap();
    let ignored = fx.root.0.join("ignored.txt");
    fs::write(&ignored, b"keep my ignored work\r\n").unwrap();
    let head = fx.head();
    let before = fs::read(&ignored).unwrap();
    let index = fx.sh(&["write-tree"]);
    assert_eq!(fx.sh(&["status", "--porcelain"]), "");
    assert!(
        fx.git
            .merge_into_base(&dir, "saio/run-1/w-0", "main")
            .is_err()
    );
    assert_eq!(fs::read(&ignored).unwrap(), before);
    assert_eq!(fx.head(), head);
    assert_eq!(fx.sh(&["write-tree"]), index);
    assert!(!fx.root.0.join(".git/MERGE_HEAD").exists());
}

#[test]
fn thread_merge_ignores_repository_merge_strategy_settings() {
    for (key, value) in [
        ("branch.main.mergeOptions", "-s ours"),
        ("merge.twohead", "ours"),
    ] {
        let fx = Fx::new("thread-merge-strategy");
        let dir = fx.committing("w-0", "new.txt", "thread work\n");
        fx.sh(&["config", key, value]);
        assert!(matches!(
            fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
            Ok(Merged::Done { .. })
        ));
        assert_eq!(
            fs::read(fx.root.0.join("new.txt")).unwrap(),
            b"thread work\n",
            "{key} must not select the merge strategy"
        );
    }
}

#[test]
fn thread_merge_conflicts_preserve_clean_lf_and_crlf_checkout_bytes() {
    for project in [b"project\n".as_slice(), b"project\r\n".as_slice()] {
        let fx = Fx::new("thread-merge-line-endings");
        let dir = fx.committing("w-0", "a.txt", "thread\n");
        fx.sh(&["config", "core.autocrlf", "true"]);
        fs::write(fx.root.0.join("a.txt"), project).unwrap();
        fx.sh(&["add", "a.txt"]);
        fx.sh(&["commit", "-q", "-m", "project moved"]);
        assert_eq!(fx.sh(&["status", "--porcelain"]), "");
        let before = fs::read(fx.root.0.join("a.txt")).unwrap();
        let head = fx.head();
        let index = fx.sh(&["write-tree"]);
        assert!(matches!(
            fx.git.merge_into_base(&dir, "saio/run-1/w-0", "main"),
            Err("merge_conflict")
        ));
        assert_eq!(fs::read(fx.root.0.join("a.txt")).unwrap(), before);
        assert_eq!(fx.head(), head);
        assert_eq!(fx.sh(&["write-tree"]), index);
        assert_eq!(fx.sh(&["status", "--porcelain"]), "");
        assert!(!fx.root.0.join(".git/MERGE_HEAD").exists());
    }
}
