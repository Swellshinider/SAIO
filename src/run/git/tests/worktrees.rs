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
    // `discard` takes the project checkout itself (a local conversation), see `repo.rs`.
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
    fx.git.push("saio/t-1-run-1", false).unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
    assert_eq!(
        fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/t-1-run-1"]),
        fx.sh(&["rev-parse", "refs/heads/saio/t-1-run-1"])
    );
    // Pushing the same thing again changes nothing and is not an error.
    fx.git.push("saio/t-1-run-1", false).unwrap();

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
fn a_push_is_forced_only_when_asked_and_only_over_what_was_seen() {
    let fx = Fx::new("noforce");
    let remote = with_remote(&fx);
    let dir = fx.committing("w-0", "w.txt", "w");
    fx.git.push("saio/run-1/w-0", false).unwrap();
    let pushed = fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]);
    // The local branch is rewritten, so it no longer descends from what the remote has.
    fx.sh_in(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    fs::write(dir.join("other.txt"), "o").unwrap();
    let who = Author {
        name: "x".into(),
        email: "x@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "diverged").unwrap();
    assert_eq!(fx.git.push("saio/run-1/w-0", false), Err("push_failed"));
    let after = fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]);
    assert_eq!(after, pushed, "the remote branch was not overwritten");

    // Forced, it is overwritten with a lease on the commit just seen there.
    fx.git.push("saio/run-1/w-0", true).unwrap();
    assert_eq!(
        fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]),
        fx.sh(&["rev-parse", "refs/heads/saio/run-1/w-0"])
    );
    // A missing branch is created with a lease that expects it to remain absent.
    fx.sh(&["branch", "saio/run-1/new", "saio/run-1/w-0"]);
    fx.git.push("saio/run-1/new", true).unwrap();
    assert_eq!(fx.git.remote_has("saio/run-1/new"), Ok(true));
}

#[test]
fn force_push_and_reconciliation_use_the_push_url_instead_of_the_fetch_url() {
    let fx = Fx::new("push-url");
    let fetch = with_remote(&fx);
    let push = Scratch::new("push-destination");
    fx.sh_in(&push.0, &["init", "-q", "--bare", "-b", "main"]);
    let branch = "saio/run-1/w-0";
    let reference = format!("refs/heads/{branch}");
    let dir = fx.committing("w-0", "w.txt", "w");
    fx.sh(&["push", &slashes(&fetch.0), &format!("{branch}:{reference}")]);
    let fetch_tip = fx.sh_in(&fetch.0, &["rev-parse", &reference]);
    assert_eq!(fx.git.remote_has(branch), Ok(true));

    fx.sh(&["config", "remote.origin.pushurl", &slashes(&push.0)]);
    assert_eq!(fx.git.remote_has(branch), Ok(false));
    fx.git.push(branch, true).unwrap();
    assert_eq!(fx.git.remote_has(branch), Ok(true));
    fs::write(dir.join("push-only.txt"), "only at the push destination").unwrap();
    fx.sh_in(&dir, &["add", "-A"]);
    fx.sh_in(&dir, &["commit", "-q", "-m", "push destination tip"]);
    fx.git.push(branch, false).unwrap();
    fx.sh_in(&dir, &["reset", "-q", "--hard", "HEAD~2"]);
    fs::write(dir.join("other.txt"), "different history").unwrap();
    fx.git
        .commit(
            &dir,
            &Author {
                name: "Worker".into(),
                email: "worker@saio.invalid".into(),
            },
            "diverged",
        )
        .unwrap();
    fx.git.push(branch, true).unwrap();
    let local_tip = fx.sh(&["rev-parse", &reference]);
    assert_ne!(local_tip, fetch_tip);
    assert_eq!(fx.sh_in(&push.0, &["rev-parse", &reference]), local_tip);
    assert_eq!(fx.sh_in(&fetch.0, &["rev-parse", &reference]), fetch_tip);
    assert_eq!(fx.git.remote_has(branch), Ok(true));
}

#[test]
fn force_push_rejects_a_destination_that_moves_after_the_probe_even_if_it_was_absent() {
    let bin = Scratch::new("push-race-git");
    let source = bin.0.join("wrapper.rs");
    fs::write(
        &source,
        r#"
use std::io::Write;
use std::process::Command;
fn main() {
    let real = std::env::var_os("SAIO_TEST_REAL_GIT").unwrap();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let out = Command::new(&real).args(&args).output().unwrap();
    if args.iter().any(|arg| arg == "ls-remote") && matches!(out.status.code(), Some(0 | 2)) {
        let remote = std::env::var_os("SAIO_TEST_PUSH_REPO").unwrap();
        let reference = std::env::var_os("SAIO_TEST_PUSH_REF").unwrap();
        let moved = std::env::var_os("SAIO_TEST_PUSH_MOVED").unwrap();
        assert!(Command::new(&real).arg("--git-dir").arg(remote)
            .arg("update-ref").arg(reference).arg(moved).status().unwrap().success());
    }
    std::io::stdout().write_all(&out.stdout).unwrap();
    std::io::stderr().write_all(&out.stderr).unwrap();
    std::process::exit(out.status.code().unwrap_or(1));
}
"#,
    )
    .unwrap();
    let executable = bin.0.join(if cfg!(windows) { "git.exe" } else { "git" });
    let rustc = std::env::var_os("CARGO").map(PathBuf::from).map_or_else(
        || PathBuf::from("rustc"),
        |cargo| cargo.with_file_name("rustc"),
    );
    let built = Command::new(rustc)
        .args(["--edition", "2021", "-o"])
        .arg(&executable)
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );

    for initially_present in [true, false] {
        let mut fx = Fx::new("push-race");
        let remote = with_remote(&fx);
        let base = fx.head();
        let branch = "saio/run-1/w-0";
        let reference = format!("refs/heads/{branch}");
        let dir = fx.committing("w-0", "w.txt", "first");
        let moved = fx.sh_in(&dir, &["rev-parse", "HEAD"]);
        fs::write(dir.join("later.txt"), "desired").unwrap();
        fx.sh_in(&dir, &["add", "-A"]);
        fx.sh_in(&dir, &["commit", "-q", "-m", "desired tip"]);
        fx.sh(&["push", "origin", &format!("{branch}:refs/heads/seed")]);
        if initially_present {
            fx.sh_in(&remote.0, &["update-ref", &reference, &base]);
        }
        let real = fx.git.find("git").unwrap();
        let mut paths = vec![bin.0.clone()];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        fx.git = fx
            .git
            .with_path(std::env::join_paths(paths).unwrap())
            .with_env("SAIO_TEST_REAL_GIT", real)
            .with_env("SAIO_TEST_PUSH_REPO", &remote.0)
            .with_env("SAIO_TEST_PUSH_REF", &reference)
            .with_env("SAIO_TEST_PUSH_MOVED", &moved);
        assert_eq!(fx.git.push(branch, true), Err("push_failed"));
        assert_eq!(fx.sh_in(&remote.0, &["rev-parse", &reference]), moved);
    }
}

#[test]
fn the_policy_names_the_remote_and_a_bad_name_is_refused() {
    let mut fx = Fx::new("remote");
    with_remote(&fx);
    let upstream = Scratch::new("upstream");
    fx.sh_in(&upstream.0, &["init", "-q", "--bare", "-b", "main"]);
    fx.sh(&["remote", "add", "Upstream", &slashes(&upstream.0)]);
    fx.committing("w-0", "w.txt", "w");
    let mut policy = crate::model::ToolPolicy {
        remote: "Upstream".into(),
        ..Default::default()
    };
    fx.git = fx.git.with_policy(&policy);
    fx.git.push("saio/run-1/w-0", false).unwrap();
    assert_eq!(
        fx.sh_in(&upstream.0, &["rev-parse", "refs/heads/saio/run-1/w-0"]),
        fx.sh(&["rev-parse", "refs/heads/saio/run-1/w-0"])
    );
    for bad in ["", "-x", "a/b", "..", "a b"] {
        policy.remote = bad.into();
        fx.git = fx.git.with_policy(&policy);
        assert_eq!(fx.git.remote_has("saio/run-1/w-0"), Err("remote_invalid"));
        assert_eq!(fx.git.push("saio/run-1/w-0", false), Err("remote_invalid"));
        assert_eq!(fx.git.push("saio/run-1/w-0", true), Err("remote_invalid"));
    }
}

#[test]
fn a_missing_remote_is_a_failure_with_a_code() {
    let fx = Fx::new("noremote");
    fx.committing("w-0", "w.txt", "w");
    assert_eq!(fx.git.remote_has("saio/run-1/w-0"), Err("remote_failed"));
    assert_eq!(fx.git.push("saio/run-1/w-0", false), Err("push_failed"));
    assert_eq!(fx.git.push("saio/run-1/never", false), Err("push_failed"));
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
    let args = pr_create_args("saio/t-1-run-1", "", "--web\nFix $(rm -rf /) `x` & more");
    assert_eq!(args.len(), 7);
    assert_eq!(args[4], "--title=--web Fix $(rm -rf /) `x` & more");
    assert_eq!(&args[5..], ["--body-file", "-"]);
    assert_eq!(pr_create_args("b", "", "  ")[4], "--title=SAIO run");
    // A known base is the target; without one the repository's default is.
    let based = pr_create_args("b", "develop", "t");
    assert_eq!(&based[5..], ["--body-file", "-", "--base=develop"]);
    assert_eq!(parse_pull_requests("[]\n"), Some(false));
    assert_eq!(parse_pull_requests("[{\"number\":4}]"), Some(true));
    assert_eq!(parse_pull_requests("no"), None);

    let merge = pr_merge_args(4, "github.example.com", "abc", MergeMethod::Merge);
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
    for method in MergeMethod::ALL {
        let args = pr_merge_args(4, "h", "abc", method);
        assert_eq!(args[7], format!("merge_method={}", method.key()));
    }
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

#[test]
fn work_built_on_the_run_branch_joins_it_again_without_a_conflict() {
    let fx = Fx::new("rejoin");
    fx.committing("one-0", "a.txt", "one\n");
    let branch = "saio/t-1-run-1";
    let first = fx.spec("ship-0", Some(branch), &["saio/run-1/one-0"]);
    fx.git.worktree(&first).unwrap();

    // The second writer starts from the run branch and changes the same line.
    let mut second = fx.spec("two-0", Some("saio/run-1/two-0"), &[]);
    second.start = Some(branch.into());
    let dir = fx.git.worktree(&second).unwrap();
    fs::write(dir.join("a.txt"), "two\n").unwrap();
    let who = Author {
        name: "Worker Two".into(),
        email: "ag-2@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "work").unwrap();

    let mut join = fx.spec("again-0", Some(branch), &["saio/run-1/two-0"]);
    join.start = Some(branch.into());
    let dir = fx.git.worktree(&join).unwrap();
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "two");

    // A retried or resumed join leaves the branch where it is, so nothing is pushed twice.
    let tip = fx.sh(&["rev-parse", branch]);
    fx.git.worktree(&join).unwrap();
    assert_eq!(fx.sh(&["rev-parse", branch]), tip);
}

/// One turn of a repeated writer, as the engine asks for it: its branch from `start`, with
/// `merge` merged in, then the one line of `a.txt` rewritten.
fn turn(fx: &Fx, name: &str, start: Option<&str>, merge: &[&str], text: &str) {
    let branch = format!("saio/run-1/{name}");
    let mut spec = fx.spec(name, Some(&branch), merge);
    spec.start = start.map(str::to_owned);
    let dir = fx.git.worktree(&spec).unwrap();
    fs::write(dir.join("a.txt"), text).unwrap();
    let who = Author {
        name: "Worker".into(),
        email: "ag@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "work").unwrap();
}

#[test]
fn two_writers_taking_turns_on_one_line_never_conflict() {
    let fx = Fx::new("turns");
    let (a, b) = ("saio/run-1/a-0", "saio/run-1/b-0");
    turn(&fx, "a-0", None, &[], "a1\n");
    turn(&fx, "b-0", None, &[a], "b1\n");
    turn(&fx, "a-0", Some(a), &[b], "a2\n");
    turn(&fx, "b-0", Some(b), &[a], "b2\n");
    let end = fx.spec("end-0", Some("saio/t-1-run-1"), &[a, b]);
    let dir = fx.git.worktree(&end).unwrap();
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "b2");
}

#[test]
fn writers_taking_turns_around_a_join_never_conflict() {
    let fx = Fx::new("turns-joined");
    let (a, b) = ("saio/run-1/a-0", "saio/run-1/b-0");
    let shared = "saio/t-1-run-1";
    let join = |merge: &[&str]| {
        let mut spec = fx.spec("mid-0", Some(shared), merge);
        spec.start = Some(shared.into());
        fx.git.worktree(&spec).unwrap()
    };
    turn(&fx, "a-0", None, &[], "a1\n");
    join(&[a]);
    turn(&fx, "b-0", Some(shared), &[], "b1\n");
    turn(&fx, "a-0", Some(a), &[shared, b], "a2\n");
    join(&[a]);
    turn(&fx, "b-0", Some(b), &[shared], "b2\n");
    let dir = join(&[b]);
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "b2");
}

#[test]
fn a_writer_keeps_its_branch_whether_or_not_the_join_ran() {
    let fx = Fx::new("own-branch");
    let (a, shared) = ("saio/run-1/a-0", "saio/t-1-run-1");
    turn(&fx, "a-0", None, &[], "a1\n");
    // The join was left out: there is no run branch to merge, and the own branch keeps item 1.
    turn(&fx, "a-0", Some(a), &[shared], "a2\n");
    assert_eq!(fx.sh(&["rev-list", "--count", &format!("main..{a}")]), "2");

    // The join ran and its worktree still has the run branch checked out.
    let join = fx.spec("mid-0", Some(shared), &[a]);
    let joined = fx.git.worktree(&join).unwrap();
    turn(&fx, "a-0", Some(a), &[shared], "a3\n");
    assert_eq!(
        fs::read_to_string(joined.join("a.txt")).unwrap().trim(),
        "a2"
    );
    let mut again = fx.spec("end-0", Some(shared), &[a]);
    again.start = Some(shared.into());
    let dir = fx.git.worktree(&again).unwrap();
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "a3");
}

#[test]
fn a_join_commit_is_reworded_only_while_nothing_else_depends_on_it() {
    let fx = Fx::new("reword");
    fx.committing("one-0", "a.txt", "one\n");
    let branch = "saio/t-1-run-1";
    let join = fx.spec("ship-0", Some(branch), &["saio/run-1/one-0"]);
    let dir = fx.git.worktree(&join).unwrap();
    let parts = |at: &str| fx.sh(&["log", "-1", "--format=%T %P", at]);
    let tip = fx.sh(&["rev-parse", branch]);
    let before = parts(&tip);

    // Another branch built on it, and a commit that is not the tip or not a merge.
    fx.sh(&["branch", "saio/run-1/holder", branch]);
    assert_eq!(fx.git.reword(branch, &tip, "Add a file"), Ok(false));
    fx.sh(&["branch", "-D", "saio/run-1/holder"]);
    let worker = fx.sh(&["rev-parse", "saio/run-1/one-0"]);
    assert_eq!(fx.git.reword(branch, &worker, "No"), Ok(false));
    assert_eq!(fx.git.reword("saio/run-1/one-0", &worker, "No"), Ok(false));
    assert_eq!(fx.sh(&["rev-parse", branch]), tip);

    assert_eq!(fx.git.reword(branch, &tip, "Add a file\n$(x)"), Ok(true));
    assert_eq!(parts(branch), before, "same tree and parents");
    assert_eq!(
        fx.sh(&["log", "-1", "--format=%s %an", branch]),
        "Add a file $(x) SAIO"
    );
    assert_eq!(fx.sh_in(&dir, &["status", "--porcelain"]), "");
    assert_eq!(fx.git.reword(branch, &tip, "Again"), Ok(false));

    // A later join merges the same writer's new work without a conflict.
    let branch_one = "saio/run-1/one-0";
    let mut resumed = fx.spec("one-0", Some(branch_one), &[]);
    resumed.start = Some(branch_one.into());
    let dir = fx.git.worktree(&resumed).unwrap();
    fs::write(dir.join("a.txt"), "two\n").unwrap();
    let who = Author {
        name: "Worker".into(),
        email: "ag@saio.invalid".into(),
    };
    fx.git.commit(&dir, &who, "work").unwrap();
    let mut again = fx.spec("again-0", Some(branch), &["saio/run-1/one-0"]);
    again.start = Some(branch.into());
    let dir = fx.git.worktree(&again).unwrap();
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap().trim(), "two");
}
