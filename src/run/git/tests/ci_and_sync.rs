use super::*;
use crate::run::git::config::parse_pr_checks;

#[test]
fn parse_pr_checks_handles_pass_pending_fail_cancel_empty_and_malformed() {
    // Empty array -> Passed.
    assert_eq!(parse_pr_checks("[]"), Ok(PrChecksStatus::Passed));

    // All pass / skipping -> Passed.
    let passed = r#"[
        {"name":"build","state":"SUCCESS","bucket":"pass","workflow":"CI"},
        {"name":"optional","state":"SKIPPED","bucket":"skipping","workflow":"CI"}
    ]"#;
    assert_eq!(parse_pr_checks(passed), Ok(PrChecksStatus::Passed));

    // Any pending (with no failures) -> Pending.
    let pending = r#"[
        {"name":"build","state":"SUCCESS","bucket":"pass","workflow":"CI"},
        {"name":"lint","state":"IN_PROGRESS","bucket":"pending","workflow":"CI"}
    ]"#;
    assert_eq!(parse_pr_checks(pending), Ok(PrChecksStatus::Pending));

    // Fail outranks pending, redacts secrets, and strips control characters.
    let failed = r#"[
        {"name":"lint","state":"IN_PROGRESS","bucket":"pending","workflow":"CI"},
        {"name":"test ghp_1234567890abcdef1234567890abcdef1234\u001b[31m","state":"FAILURE","bucket":"fail","workflow":"CI"}
    ]"#;
    let PrChecksStatus::Failed { summary } = parse_pr_checks(failed).unwrap() else {
        panic!("expected Failed");
    };
    assert!(summary.contains("CI / test"), "{summary}");
    assert!(summary.contains("FAILURE (fail)"), "{summary}");
    assert!(
        !summary.contains("ghp_1234567890abcdef1234567890abcdef1234"),
        "secret must be redacted: {summary}"
    );
    assert!(!summary.contains('\u{1b}'), "ANSI escape must be stripped");

    // Cancel bucket -> Failed.
    let cancelled = r#"[
        {"name":"deploy","state":"CANCELLED","bucket":"cancel","workflow":"Release"}
    ]"#;
    let PrChecksStatus::Failed { summary } = parse_pr_checks(cancelled).unwrap() else {
        panic!("expected Failed for cancel");
    };
    assert!(summary.contains("Release / deploy"), "{summary}");
    assert!(summary.contains("cancel"), "{summary}");

    // Size cap: many failing checks are bounded to 4 KiB.
    let many: Vec<_> = (0..60)
        .map(|i| {
            serde_json::json!({
                "name": format!("check-{i}-{}", "x".repeat(120)),
                "state": "FAILURE",
                "bucket": "fail",
                "workflow": "CI"
            })
        })
        .collect();
    let json = serde_json::to_string(&many).unwrap();
    let PrChecksStatus::Failed { summary } = parse_pr_checks(&json).unwrap() else {
        panic!("expected Failed for many checks");
    };
    assert!(
        summary.len() <= crate::model::MAX_NOTE_BYTES,
        "summary len {} exceeded 4 KiB",
        summary.len()
    );
    assert!(summary.contains("(more checks were left out)"), "{summary}");

    // Unrecognized bucket or state fails closed.
    let unknown_bucket = r#"[{"name":"ci","state":"UNKNOWN","bucket":"mystery","workflow":"CI"}]"#;
    assert_eq!(parse_pr_checks(unknown_bucket), Err("ci_check_failed"));
    let unknown_state = r#"[{"name":"ci","state":"WEIRD","bucket":"","workflow":"CI"}]"#;
    assert_eq!(parse_pr_checks(unknown_state), Err("ci_check_failed"));

    // Malformed JSON and non-object elements -> Err("ci_check_failed").
    for bad in ["", "not json", "{}", "[1, 2]", "[\"ok\"]"] {
        assert_eq!(parse_pr_checks(bad), Err("ci_check_failed"), "{bad}");
    }
}

/// Fake `gh` controlled by `FAKE_GH_EXIT`, `FAKE_GH_OUT`, `FAKE_GH_ERR`, and
/// `FAKE_GH_ERR_REPEAT` for testing `Git::pr_checks` and separate stderr capture.
const FAKE_GH_CHECKS: &str = r#"
fn main() {
    let out = std::env::var("FAKE_GH_OUT").unwrap_or_default();
    let err = std::env::var("FAKE_GH_ERR").unwrap_or_default();
    let err_repeat: usize = std::env::var("FAKE_GH_ERR_REPEAT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let code: i32 = std::env::var("FAKE_GH_EXIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if !err.is_empty() {
        use std::io::Write;
        let mut stderr = std::io::stderr().lock();
        for _ in 0..err_repeat {
            let _ = writeln!(stderr, "{err}");
        }
    }
    if !out.is_empty() {
        println!("{out}");
    }
    std::process::exit(code);
}
"#;

fn fake_gh_checks() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        FAKE_GH_CHECKS.hash(&mut hash);
        let beside = std::env::current_exe().unwrap();
        let dir = beside
            .parent()
            .unwrap()
            .join(format!("saio-fake-gh-checks-{:x}", hash.finish()));
        let name = if cfg!(windows) { "gh.exe" } else { "gh" };
        let exe = dir.join(name);
        if !exe.is_file() {
            fs::create_dir_all(&dir).unwrap();
            let source = dir.join(format!("gh-checks-{}.rs", std::process::id()));
            let partial = dir.join(format!("partial-{}-{name}", std::process::id()));
            fs::write(&source, FAKE_GH_CHECKS).unwrap();
            let cargo = std::env::var_os("CARGO").map(PathBuf::from);
            let rustc = cargo.map_or_else(|| "rustc".into(), |path| path.with_file_name("rustc"));
            let built = Command::new(rustc)
                .args(["--edition", "2021", "-o"])
                .arg(&partial)
                .arg(&source)
                .output()
                .expect("rustc runs");
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let _ = fs::rename(&partial, &exe);
            let _ = fs::remove_file(&source);
            let _ = fs::remove_file(&partial);
            assert!(exe.is_file());
        }
        exe
    })
}

#[test]
fn git_pr_checks_interprets_gh_exit_codes_and_rejects_unsafe_branch() {
    let mut fx = Fx::new("gh-pr-checks");
    let bin = Scratch::new("gh-pr-checks-bin");
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let program = bin.0.join(name);
    if fs::hard_link(fake_gh_checks(), &program).is_err() {
        fs::copy(fake_gh_checks(), &program).unwrap();
    }
    let mut paths = vec![bin.0.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    fx.git = fx.git.with_path(std::env::join_paths(paths).unwrap());
    fx.sh(&[
        "remote",
        "add",
        "origin",
        "https://github.com/owner/repo.git",
    ]);

    // Unsafe branch rejected before calling gh.
    assert_eq!(fx.git.pr_checks("-bad"), Err("ci_check_failed"));

    // Exit 0 with passing checks -> Passed.
    let g0 = fx.git.clone().with_env("FAKE_GH_EXIT", "0").with_env(
        "FAKE_GH_OUT",
        r#"[{"name":"ci","state":"SUCCESS","bucket":"pass","workflow":"CI"}]"#,
    );
    assert_eq!(g0.pr_checks("saio/t1-r1"), Ok(PrChecksStatus::Passed));

    // Exit 8 with pending checks -> Pending.
    let g8 = fx.git.clone().with_env("FAKE_GH_EXIT", "8").with_env(
        "FAKE_GH_OUT",
        r#"[{"name":"ci","state":"IN_PROGRESS","bucket":"pending","workflow":"CI"}]"#,
    );
    assert_eq!(g8.pr_checks("saio/t1-r1"), Ok(PrChecksStatus::Pending));

    // Exit 1 with failing check JSON -> Failed { summary }.
    let g1 = fx.git.clone().with_env("FAKE_GH_EXIT", "1").with_env(
        "FAKE_GH_OUT",
        r#"[{"name":"unit","state":"FAILURE","bucket":"fail","workflow":"CI"}]"#,
    );
    assert!(matches!(
        g1.pr_checks("saio/t1-r1"),
        Ok(PrChecksStatus::Failed { summary }) if summary.contains("CI / unit")
    ));

    // Exit 1 with empty array or passing JSON must fail closed, never report Passed.
    let g1_empty = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "1")
        .with_env("FAKE_GH_OUT", "[]");
    assert_eq!(g1_empty.pr_checks("saio/t1-r1"), Err("ci_check_failed"));

    let g1_pass = fx.git.clone().with_env("FAKE_GH_EXIT", "1").with_env(
        "FAKE_GH_OUT",
        r#"[{"name":"ci","state":"SUCCESS","bucket":"pass","workflow":"CI"}]"#,
    );
    assert_eq!(g1_pass.pr_checks("saio/t1-r1"), Err("ci_check_failed"));

    // Exit 1 with non-JSON error -> Err("ci_check_failed").
    let g_err = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "1")
        .with_env("FAKE_GH_OUT", "not json");
    assert_eq!(g_err.pr_checks("saio/t1-r1"), Err("ci_check_failed"));

    // Exit 1 with empty stdout (or `[]`) and "no checks reported" on stderr -> NoChecks.
    let g_no_checks_empty = fx.git.clone().with_env("FAKE_GH_EXIT", "1").with_env(
        "FAKE_GH_ERR",
        "no checks reported on the 'saio/t1-r1' branch",
    );
    assert_eq!(
        g_no_checks_empty.pr_checks("saio/t1-r1"),
        Ok(PrChecksStatus::NoChecks)
    );

    let g_no_checks_array = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "1")
        .with_env("FAKE_GH_OUT", "[]")
        .with_env(
            "FAKE_GH_ERR",
            "No checks reported on the 'saio/t1-r1' branch",
        );
    assert_eq!(
        g_no_checks_array.pr_checks("saio/t1-r1"),
        Ok(PrChecksStatus::NoChecks)
    );

    // Exit 1 with unrelated stderr (e.g. auth error) fails closed.
    let g_auth_err = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "1")
        .with_env("FAKE_GH_ERR", "HTTP 401: Bad credentials");
    assert_eq!(g_auth_err.pr_checks("saio/t1-r1"), Err("ci_check_failed"));

    // Exit 1 with non-JSON stdout still fails closed even if stderr mentions no checks.
    let g_bad_out = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "1")
        .with_env("FAKE_GH_OUT", "not json")
        .with_env(
            "FAKE_GH_ERR",
            "no checks reported on the 'saio/t1-r1' branch",
        );
    assert_eq!(g_bad_out.pr_checks("saio/t1-r1"), Err("ci_check_failed"));
}

#[test]
fn gh_large_stderr_is_bounded_without_truncating_stdout_or_deadlocking() {
    let mut fx = Fx::new("gh-large-stderr");
    let bin = Scratch::new("gh-large-stderr-bin");
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let program = bin.0.join(name);
    if fs::hard_link(fake_gh_checks(), &program).is_err() {
        fs::copy(fake_gh_checks(), &program).unwrap();
    }
    let mut paths = vec![bin.0.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    fx.git = fx.git.with_path(std::env::join_paths(paths).unwrap());
    fx.sh(&[
        "remote",
        "add",
        "origin",
        "https://github.com/owner/repo.git",
    ]);

    // Write ~130 KiB to stderr (exceeding both STDERR_LIMIT = 8 KiB and OS pipe buffers)
    // before writing valid JSON to stdout.
    let line = "e".repeat(64);
    let json = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass","workflow":"CI"}]"#;
    let g = fx
        .git
        .clone()
        .with_env("FAKE_GH_EXIT", "0")
        .with_env("FAKE_GH_ERR", &line)
        .with_env("FAKE_GH_ERR_REPEAT", "2048")
        .with_env("FAKE_GH_OUT", json);

    let done = g
        .exec(
            &program,
            &fx.root.0,
            &[],
            &[],
            None,
            Duration::from_secs(10),
        )
        .unwrap();
    assert_eq!(done.code, Some(0));
    assert!(
        !done.truncated,
        "large stderr must not mark stdout truncated"
    );
    assert_eq!(done.stdout.trim(), json);
    assert_eq!(done.stderr.len(), STDERR_LIMIT);
    assert_eq!(g.pr_checks("saio/t1-r1"), Ok(PrChecksStatus::Passed));
}

/// Sets up a local repo with a bare `origin` remote and a second clone that pushes
/// a new commit to `origin/main` (simulating a merged PR on GitHub).
fn with_ahead_remote(label: &str) -> (Fx, Scratch, String) {
    let fx = Fx::new(label);
    let bare = with_remote(&fx);
    fx.sh(&["push", "-q", "origin", "main"]);
    let peer = Scratch::new(&format!("{label}-peer"));
    let url = bare.0.to_string_lossy().into_owned();
    let out = run(&peer.0, &fx.home.0, &["clone", "-q", &url, "repo"]);
    assert!(out.status.success(), "clone failed");
    let peer_repo = peer.0.join("repo");
    fs::write(peer_repo.join("merged.txt"), "from pr\n").unwrap();
    fx.sh_in(&peer_repo, &["add", "-A"]);
    fx.sh_in(&peer_repo, &["commit", "-q", "-m", "merged pr"]);
    fx.sh_in(&peer_repo, &["push", "-q", "origin", "main"]);
    let remote_head = fx.sh_in(&peer_repo, &["rev-parse", "HEAD"]);
    (fx, bare, remote_head)
}

#[test]
fn sync_base_branch_fast_forwards_when_clean_and_reports_already_up_to_date() {
    let (fx, _bare, remote_head) = with_ahead_remote("sync-clean");
    assert_ne!(fx.head(), remote_head);
    assert_eq!(fx.git.sync_base_branch("main"), Ok(SyncOutcome::Updated));
    assert_eq!(fx.head(), remote_head);
    assert_eq!(
        fs::read_to_string(fx.root.0.join("merged.txt")).unwrap(),
        "from pr\n"
    );
    // Calling again when already at remote tip reports AlreadyUpToDate.
    assert_eq!(
        fx.git.sync_base_branch("main"),
        Ok(SyncOutcome::AlreadyUpToDate)
    );
    // Empty base_branch (detached HEAD recorded at run start) returns SkippedDetached.
    assert_eq!(
        fx.git.sync_base_branch(""),
        Ok(SyncOutcome::SkippedDetached)
    );
}

#[test]
fn sync_base_branch_updates_ref_when_on_another_branch() {
    let (fx, _bare, remote_head) = with_ahead_remote("sync-other");
    let local_head = fx.head();
    fx.sh(&["checkout", "-q", "-b", "feature/wip"]);
    assert_eq!(fx.git.sync_base_branch("main"), Ok(SyncOutcome::Updated));
    assert_eq!(
        fx.sh(&["rev-parse", "refs/heads/main"]),
        remote_head,
        "main ref was fast-forwarded"
    );
    assert_eq!(
        fx.sh(&["branch", "--show-current"]),
        "feature/wip",
        "current branch stayed unchanged"
    );
    assert_eq!(fx.head(), local_head);
}

#[test]
fn sync_base_branch_skips_when_working_tree_is_dirty() {
    let (fx, _bare, _remote_head) = with_ahead_remote("sync-dirty");
    let before = fx.head();
    fs::write(fx.root.0.join("dirty.txt"), "uncommitted\n").unwrap();
    assert_eq!(
        fx.git.sync_base_branch("main"),
        Ok(SyncOutcome::SkippedDirty)
    );
    assert_eq!(fx.head(), before, "dirty checkout was not touched");
    assert!(!fx.root.0.join("merged.txt").exists());
}

#[test]
fn sync_base_branch_skips_when_colliding_gitignored_file_exists_locally() {
    let fx = Fx::new("sync-ignored");
    fs::write(fx.root.0.join(".gitignore"), "secret.env\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "ignore secret.env"]);
    let bare = with_remote(&fx);
    fx.sh(&["push", "-q", "origin", "main"]);

    // Remote PR force-adds `secret.env` onto origin/main.
    let peer = Scratch::new("sync-ignored-peer");
    let url = bare.0.to_string_lossy().into_owned();
    let out = run(&peer.0, &fx.home.0, &["clone", "-q", &url, "repo"]);
    assert!(out.status.success(), "clone failed");
    let peer_repo = peer.0.join("repo");
    fs::write(peer_repo.join("secret.env"), "from remote\n").unwrap();
    fx.sh_in(&peer_repo, &["add", "-f", "secret.env"]);
    fx.sh_in(&peer_repo, &["commit", "-q", "-m", "add secret.env"]);
    fx.sh_in(&peer_repo, &["push", "-q", "origin", "main"]);

    // Local repo has its own gitignored `secret.env` (so `git status --porcelain` is clean!).
    fs::write(fx.root.0.join("secret.env"), "local private value\n").unwrap();
    let before = fx.head();
    assert_eq!(
        fx.git.sync_base_branch("main"),
        Ok(SyncOutcome::SkippedDirty)
    );
    assert_eq!(fx.head(), before, "HEAD must remain unchanged");
    assert_eq!(
        fs::read_to_string(fx.root.0.join("secret.env")).unwrap(),
        "local private value\n",
        "local gitignored file must not be overwritten"
    );
}

#[test]
fn sync_base_branch_skips_when_local_branch_has_diverged() {
    let (fx, _bare, _remote_head) = with_ahead_remote("sync-diverged");
    fs::write(fx.root.0.join("local.txt"), "local work\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "local diverged commit"]);
    let local_head = fx.head();
    assert_eq!(
        fx.git.sync_base_branch("main"),
        Ok(SyncOutcome::SkippedDiverged)
    );
    assert_eq!(
        fx.head(),
        local_head,
        "diverged local commits were never overwritten"
    );
}

#[test]
fn incremental_worktree_preserves_round_one_commits_on_existing_run_branch() {
    let fx = Fx::new("incr-rework");
    let run_branch = "saio/t1-run1";

    // Round 1: worker 1 writes first.txt, integration creates run_branch from base.
    fx.committing("build-0", "first.txt", "round 1\n");
    let r1_spec = fx.spec("integrate-0", Some(run_branch), &["saio/run-1/build-0"]);
    fx.git.worktree(&r1_spec).unwrap();
    let r1_tip = fx.sh(&["rev-parse", run_branch]);

    // Round 2: worker starts from run_branch, sees first.txt, adds second.txt and edits first.txt.
    let mut w2_spec = fx.spec("build-0", Some("saio/run-1/build-0"), &[]);
    w2_spec.start = Some(run_branch.into());
    let w2_dir = fx.git.worktree(&w2_spec).unwrap();
    assert_eq!(
        fs::read_to_string(w2_dir.join("first.txt")).unwrap(),
        "round 1\n"
    );
    fs::write(w2_dir.join("first.txt"), "round 2 fixed\n").unwrap();
    fs::write(w2_dir.join("second.txt"), "round 2 added\n").unwrap();
    let who = Author {
        name: "Builder".into(),
        email: "ag-1@saio.invalid".into(),
    };
    fx.git.commit(&w2_dir, &who, "round 2 fix").unwrap();

    // Round 2 integration resumes existing run_branch (`start == branch`) and merges worker 2.
    let mut r2_spec = fx.spec("integrate-0", Some(run_branch), &["saio/run-1/build-0"]);
    r2_spec.start = Some(run_branch.into());
    fx.git.worktree(&r2_spec).unwrap();
    let r2_tip = fx.sh(&["rev-parse", run_branch]);
    assert_ne!(r2_tip, r1_tip);

    // Round 1 tip is an ancestor of round 2 tip (fast-forwardable push to existing PR!).
    let ancestor = run(
        &fx.root.0,
        &fx.home.0,
        &["merge-base", "--is-ancestor", &r1_tip, &r2_tip],
    );
    assert!(
        ancestor.status.success(),
        "r1_tip must be ancestor of r2_tip"
    );
    assert_eq!(
        fx.sh(&["show", &format!("{run_branch}:first.txt")]),
        "round 2 fixed"
    );
    assert_eq!(
        fx.sh(&["show", &format!("{run_branch}:second.txt")]),
        "round 2 added"
    );
}
