use super::*;

// ---- Worktrees and commits -----------------------------------------------------

#[test]
fn each_instance_gets_its_own_worktree_and_branch_and_none_touches_the_project() {
    let fx = Fx::new("trees");
    let (a, b) = (fx.worker("a-0"), fx.worker("a-1"));
    let trees = fx.root.0.join(".saio").join("worktrees").join("run-1");
    assert_eq!(a, trees.join("a-0"));
    assert_eq!(b, trees.join("a-1"));
    assert_eq!(
        fx.sh_in(&a, &["branch", "--show-current"]),
        "saio/run-1/a-0"
    );
    assert_eq!(
        fx.sh_in(&b, &["branch", "--show-current"]),
        "saio/run-1/a-1"
    );
    assert_eq!(fx.sh_in(&a, &["rev-parse", "HEAD"]), fx.head());

    fs::write(a.join("only-a.txt"), "a").unwrap();
    fs::write(a.join("a.txt"), "changed in a\n").unwrap();
    assert!(!b.join("only-a.txt").exists());
    assert_eq!(fs::read_to_string(b.join("a.txt")).unwrap().trim(), "base");
    assert!(!fx.root.0.join("only-a.txt").exists());
    assert_eq!(
        fs::read_to_string(fx.root.0.join("a.txt")).unwrap().trim(),
        "base"
    );
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    assert!(!fx.git.inspect().unwrap().dirty);
}

#[test]
fn a_retry_replaces_the_stale_worktree_and_starts_fresh() {
    let fx = Fx::new("retry");
    let first = fx.committing("a-0", "old.txt", "old");
    assert!(first.join("old.txt").is_file());
    fs::write(first.join("untracked.txt"), "x").unwrap();
    let again = fx.worker("a-0");
    assert_eq!(first, again);
    assert!(!again.join("old.txt").exists(), "back at the base commit");
    assert!(!again.join("untracked.txt").exists());
    assert_eq!(fx.sh_in(&again, &["rev-parse", "HEAD"]), fx.head());
}

#[test]
fn a_later_stage_starts_from_the_run_branch_when_it_exists_and_from_the_base_otherwise() {
    let fx = Fx::new("start");
    fx.committing("w-0", "w.txt", "w");
    let integration = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/w-0"]);
    fx.git.worktree(&integration).unwrap();

    let mut later = fx.spec("review-0", Some("saio/run-1/review-0"), &[]);
    later.start = Some("saio/t-1-run-1".into());
    let tree = fx.git.worktree(&later).unwrap();
    assert!(tree.join("w.txt").is_file(), "it sees the integrated work");

    later.name = "other-0".into();
    later.branch = Some("saio/run-1/other-0".into());
    later.start = Some("saio/t-1-nothing".into());
    let tree = fx.git.worktree(&later).unwrap();
    assert!(
        !tree.join("w.txt").exists(),
        "no such branch: the base commit"
    );
}

#[test]
fn a_writer_is_committed_as_its_profile_and_a_read_only_role_is_discarded() {
    let fx = Fx::new("commit");
    let dir = fx.committing("w-0", "new.txt", "new");
    assert_eq!(
        fx.sh_in(&dir, &["log", "-1", "--format=%an|%ae|%cn|%ce|%s"]),
        "Worker One|ag-1@saio.invalid|Worker One|ag-1@saio.invalid|work"
    );
    assert_eq!(fx.sh_in(&dir, &["status", "--porcelain"]), "");
    // Nothing changed, so nothing is committed.
    let who = Author {
        name: "Worker One".into(),
        email: "ag-1@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "again").unwrap();
    assert_eq!(fx.sh_in(&dir, &["rev-list", "--count", "HEAD"]), "2");

    let reader = fx.worker("r-0");
    fs::write(reader.join("a.txt"), "tampered\n").unwrap();
    fs::write(reader.join("loose.txt"), "x").unwrap();
    fx.git.discard(&reader).unwrap();
    assert_eq!(fx.sh_in(&reader, &["status", "--porcelain"]), "");
    assert_eq!(fx.sh_in(&reader, &["rev-parse", "HEAD"]), fx.head());
    assert!(!reader.join("loose.txt").exists());
}

#[test]
fn commit_and_discard_only_work_inside_the_worktrees_folder() {
    let fx = Fx::new("inside");
    let who = Author {
        name: "x".into(),
        email: "x@saio.invalid".into(),
    };
    fs::write(fx.root.0.join("a.txt"), "dirty\n").unwrap();
    assert_eq!(
        fx.git.commit(&fx.root.0, &who, "no"),
        Err("worktree_failed")
    );
    assert_eq!(fx.git.discard(&fx.root.0), Err("worktree_failed"));
    let sneaky = fx
        .root
        .0
        .join(".saio")
        .join("worktrees")
        .join("..")
        .join("..");
    assert_eq!(fx.git.discard(&sneaky), Err("worktree_failed"));
    assert_eq!(
        fs::read_to_string(fx.root.0.join("a.txt")).unwrap(),
        "dirty\n"
    );
}

// ---- Integration ---------------------------------------------------------------

#[test]
fn integration_merges_the_worker_branches_in_order_and_leaves_the_project_alone() {
    let fx = Fx::new("integrate");
    fx.committing("one-0", "one.txt", "1");
    fx.committing("two-0", "two.txt", "2");
    let before = fx.head();

    let spec = fx.spec(
        "merge-0",
        Some("saio/t-1-run-1"),
        &[
            "saio/run-1/one-0",
            "saio/run-1/two-0",
            "saio/run-1/skipped-0",
        ],
    );
    let dir = fx.git.worktree(&spec).unwrap();
    assert!(dir.join("one.txt").is_file() && dir.join("two.txt").is_file());
    let parents = fx.sh(&["log", "--merges", "--format=%s", "saio/t-1-run-1"]);
    assert_eq!(
        parents.lines().collect::<Vec<_>>(),
        [
            "saio: merge saio/run-1/two-0",
            "saio: merge saio/run-1/one-0"
        ]
    );
    assert_eq!(
        fx.sh(&["log", "-1", "--format=%an|%ae", "saio/t-1-run-1"]),
        "SAIO|saio@saio.invalid"
    );
    // The project: same branch, same commit, same files.
    assert_eq!(fx.head(), before);
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    assert!(!fx.root.0.join("one.txt").exists());
    assert!(!fx.git.inspect().unwrap().dirty);
}

#[test]
fn a_conflict_fails_integration_aborts_the_merge_and_leaves_the_project_untouched() {
    let fx = Fx::new("conflict");
    fx.committing("one-0", "a.txt", "one\n");
    fx.committing("two-0", "a.txt", "two\n");
    let before = fx.head();

    let spec = fx.spec(
        "merge-0",
        Some("saio/t-1-run-1"),
        &["saio/run-1/one-0", "saio/run-1/two-0"],
    );
    assert_eq!(fx.git.worktree(&spec), Err("merge_conflict"));

    let dir = fx.root.0.join(".saio/worktrees/run-1/merge-0");
    assert_eq!(
        fx.sh_in(&dir, &["status", "--porcelain"]),
        "",
        "merge aborted"
    );
    assert!(
        !run(
            &dir,
            &fx.home.0,
            &["rev-parse", "-q", "--verify", "MERGE_HEAD"]
        )
        .status
        .success()
    );
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "one");
    assert_eq!(fx.head(), before);
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    assert_eq!(
        fs::read_to_string(fx.root.0.join("a.txt")).unwrap().trim(),
        "base"
    );
    assert!(!fx.git.inspect().unwrap().dirty);
}

#[test]
fn drift_is_seen_by_comparing_head_with_the_base_commit() {
    let fx = Fx::new("drift");
    let base = fx.head();
    assert_eq!(fx.git.head().unwrap(), base);
    fs::write(fx.root.0.join("later.txt"), "x").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "moved on"]);
    assert_ne!(fx.git.head().unwrap(), base);
    // The run does not rebase: its worktrees still start from the base commit.
    let mut spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    spec.base = base.clone();
    let dir = fx.git.worktree(&spec).unwrap();
    assert_eq!(fx.sh_in(&dir, &["rev-parse", "HEAD"]), base);
}

// ---- The remote ----------------------------------------------------------------

/// `fx` with a local bare repository as `origin`.
pub(super) fn with_remote(fx: &Fx) -> Scratch {
    let remote = Scratch::new("remote");
    fx.sh_in(&remote.0, &["init", "-q", "--bare", "-b", "main"]);
    fx.sh(&["remote", "add", "origin", &slashes(&remote.0)]);
    remote
}

#[test]
fn the_run_branch_is_pushed_and_found_again_by_reconciliation() {
    let fx = Fx::new("push");
    let remote = with_remote(&fx);
    fx.committing("w-0", "w.txt", "w");
    let spec = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/w-0"]);
    fx.git.worktree(&spec).unwrap();

    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
    fx.git.push("saio/t-1-run-1").unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
    assert_eq!(
        fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/t-1-run-1"]),
        fx.sh(&["rev-parse", "refs/heads/saio/t-1-run-1"])
    );
    // Pushing the same thing again changes nothing and is not an error.
    fx.git.push("saio/t-1-run-1").unwrap();

    // The branch moved locally, so the remote no longer has this commit.
    let dir = fx.root.0.join(".saio/worktrees/run-1/merge-0");
    fs::write(dir.join("more.txt"), "m").unwrap();
    let who = Author {
        name: "x".into(),
        email: "x@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "more").unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
}

#[test]
fn a_push_is_never_forced() {
    let fx = Fx::new("noforce");
    let remote = with_remote(&fx);
    let dir = fx.committing("w-0", "w.txt", "w");
    fx.git.push("saio/run-1/w-0").unwrap();
    let pushed = fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]);
    // The local branch is rewritten, so it no longer descends from what the remote has.
    fx.sh_in(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    fs::write(dir.join("other.txt"), "o").unwrap();
    let who = Author {
        name: "x".into(),
        email: "x@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "diverged").unwrap();
    assert_eq!(fx.git.push("saio/run-1/w-0"), Err("push_failed"));
    let after = fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]);
    assert_eq!(after, pushed, "the remote branch was not overwritten");
}

#[test]
fn a_missing_remote_is_a_failure_with_a_code() {
    let fx = Fx::new("noremote");
    fx.committing("w-0", "w.txt", "w");
    assert_eq!(fx.git.remote_has("saio/run-1/w-0"), Err("remote_failed"));
    assert_eq!(fx.git.push("saio/run-1/w-0"), Err("push_failed"));
    assert_eq!(fx.git.push("saio/run-1/never"), Err("push_failed"));
    assert_eq!(fx.git.remote_has("saio/run-1/never"), Err("remote_failed"));
}

#[test]
fn gh_is_asked_with_the_text_as_data() {
    assert_eq!(
        pr_list_args("saio/t-1-run-1"),
        [
            "pr",
            "list",
            "--head",
            "saio/t-1-run-1",
            "--state",
            "open",
            "--json",
            "number",
            "--limit",
            "1"
        ]
    );
    let args = pr_create_args("saio/t-1-run-1", "--web\nFix $(rm -rf /) `x` & more");
    assert_eq!(args.len(), 7);
    assert_eq!(args[4], "--title=--web Fix $(rm -rf /) `x` & more");
    assert_eq!(&args[5..], ["--body-file", "-"]);
    assert_eq!(pr_create_args("b", "  ")[4], "--title=SAIO run");
    assert_eq!(parse_pull_requests("[]\n"), Some(false));
    assert_eq!(parse_pull_requests("[{\"number\":4}]"), Some(true));
    assert_eq!(parse_pull_requests("no"), None);

    let merge = pr_merge_args(4, "github.example.com", "abc");
    assert_eq!(
        merge,
        [
            "api",
            "--hostname",
            "github.example.com",
            "--method",
            "PUT",
            "repos/{owner}/{repo}/pulls/4/merge",
            "--raw-field",
            "merge_method=merge",
            "--raw-field",
            "sha=abc"
        ]
    );
    assert_eq!(
        parse_merge_target(r#"{"number":4,"url":"https://github.example.com/o/r/pull/4"}"#),
        Some((4, "github.example.com".into()))
    );
    for bad in [
        "[]",
        "no",
        "{}",
        r#"{"number":0,"url":"https://github.com/o/r/pull/4"}"#,
        r#"{"number":-1,"url":"https://github.com/o/r/pull/4"}"#,
        r#"{"number":"4","url":"https://github.com/o/r/pull/4"}"#,
        r#"{"number":4}"#,
        r#"{"number":4,"url":"http://github.com/o/r/pull/4"}"#,
        r#"{"number":4,"url":"https:///o/r/pull/4"}"#,
        r#"{"number":4,"url":"https://user@github.com/o/r/pull/4"}"#,
    ] {
        assert_eq!(parse_merge_target(bad), None, "{bad}");
    }
    assert!(pr_merged_args("b").contains(&"merged".to_owned()));
    let merged = "[{\"headRefOid\":\"abc\"}]";
    assert_eq!(parse_merged_at(merged, "abc"), Some(true));
    // A branch that went on after its merge is not merged yet.
    assert_eq!(parse_merged_at(merged, "def"), Some(false));
    assert_eq!(parse_merged_at("[]", "abc"), Some(false));
    assert_eq!(parse_merged_at("no", "abc"), None);
}

// ---- Cleanup -------------------------------------------------------------------

#[test]
fn removing_a_runs_worktrees_keeps_every_branch() {
    let fx = Fx::new("cleanup");
    fx.committing("w-0", "w.txt", "w");
    fx.worker("r-0");
    fx.git
        .worktree(&fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/w-0"]))
        .unwrap();
    fx.worker("other");
    let trees = fx.root.0.join(".saio").join("worktrees");

    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(!trees.join("run-1").exists());
    let branches = fx.sh(&["branch", "--list", "saio/*", "--format=%(refname:short)"]);
    assert_eq!(
        branches.lines().collect::<Vec<_>>(),
        [
            "saio/run-1/other",
            "saio/run-1/r-0",
            "saio/run-1/w-0",
            "saio/t-1-run-1"
        ]
    );
    let listed = fx.sh(&["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
    // Again, and for a run that never had one.
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(fx.git.remove_worktrees("run-9", &|| true));
    assert!(fx.git.remove_worktrees("..", &|| true));
}
