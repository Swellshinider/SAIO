use super::*;

// ---- Names -----------------------------------------------------------------

#[test]
fn only_plain_lowercase_names_become_refs_and_paths() {
    for good in ["a", "worker-1", "plan.v2", "t-1a2b", "a_b"] {
        assert!(is_safe_name(good), "{good}");
    }
    for bad in [
        "",
        "-x",
        ".x",
        "a..b",
        "..",
        "x.",
        "x.lock",
        "A",
        "a b",
        "a/b",
        "a\\b",
        "a:b",
        "a~b",
        "a^b",
        "a?b",
        "a*b",
        "a[b",
        "a@{b",
        "ñ",
        "a".repeat(65).as_str(),
    ] {
        assert!(!is_safe_name(bad), "{bad}");
    }
    assert!(is_safe_branch("saio/run-1/a-0"));
    assert!(!is_safe_branch("saio//a"));
    assert!(!is_safe_branch("saio/../a"));
    assert!(!is_safe_branch("/a"));
    assert_eq!(
        run_branch("t-1", "run-2").as_deref(),
        Some("saio/t-1-run-2")
    );
    assert_eq!(run_branch("t-1", "..").as_deref(), None);
    assert_eq!(worker_branch("run-2", "work", 1), "saio/run-2/work-1");
    assert_eq!(tree_name("work", 1), "work-1");
}

#[test]
fn text_for_a_commit_or_a_title_is_one_clean_line() {
    assert_eq!(one_line("  a\r\nb\tc \u{7} ", 100), "a b c");
    assert_eq!(one_line("abcdef", 3), "abc");
}

#[test]
fn a_hostile_ref_or_path_is_refused_before_git_runs() {
    let fx = Fx::new("names");
    let bad_spec = |edit: &dyn Fn(&mut TreeSpec)| {
        let mut spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
        edit(&mut spec);
        assert_eq!(fx.git.worktree(&spec), Err("worktree_failed"));
    };
    bad_spec(&|s| s.name = "../escape".into());
    bad_spec(&|s| s.name = "-rf".into());
    bad_spec(&|s| s.name = "a..b".into());
    bad_spec(&|s| s.run_id = "..".into());
    bad_spec(&|s| s.run_id = "a/b".into());
    bad_spec(&|s| s.branch = Some("--detach".into()));
    bad_spec(&|s| s.branch = Some("saio/../x".into()));
    bad_spec(&|s| s.start = Some("-x".into()));
    bad_spec(&|s| s.merge = vec!["--abort".into()]);
    bad_spec(&|s| s.base = "main".into());
    assert!(
        !fx.root
            .0
            .join(".saio")
            .join("worktrees")
            .join("..")
            .join("escape")
            .exists()
    );
    assert_eq!(fx.git.push("--force", false), Err("push_failed"));
    assert_eq!(fx.git.remote_has("-x"), Err("remote_failed"));
    assert_eq!(fx.git.pull_request_exists("-x"), Err("pr_failed"));
    assert_eq!(
        fx.git.open_pull_request("-x", "", "t", "b"),
        Err("pr_failed")
    );
}

// ---- Finding git and gh ------------------------------------------------------

pub(super) fn program(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    // On Unix, a missing shebang interpreter fails directly in `execve`/`posix_spawn` on both
    // Linux and macOS (avoiding macOS's `/bin/sh` fallback on plain text executables).
    // On Windows, an empty `.exe` fails directly with `ERROR_BAD_EXE_FORMAT` without
    // triggering the Wow64 16-bit compatibility hard error (Event 1109).
    let contents = if cfg!(windows) {
        ""
    } else {
        "#!/nonexistent-saio-interpreter\n"
    };
    fs::write(&file, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn git_and_gh_are_found_only_on_an_absolute_path_outside_the_project() {
    let (root, elsewhere) = (Scratch::new("find"), Scratch::new("elsewhere"));
    let git = |path: std::ffi::OsString| Git::with_hooks(&root.0, root.0.join("h")).with_path(path);
    // A program planted in the project folder is never used.
    program(&root.0.join("bin"), "gh");
    let planted = std::env::join_paths([root.0.join("bin")]).unwrap();
    assert!(!git(planted).gh_available());
    // A relative entry means the current folder, which is not trusted either.
    program(&elsewhere.0.join("bin"), "gh");
    let relative = std::env::join_paths([Path::new("bin")]).unwrap();
    assert!(!git(relative).gh_available());
    let good = std::env::join_paths([root.0.join("bin"), elsewhere.0.join("bin")]).unwrap();
    assert!(git(good).gh_available());
    // Nothing on the path: git is missing, and so is the repository check.
    let empty = std::env::join_paths([elsewhere.0.join("nowhere")]).unwrap();
    assert_eq!(git(empty).inspect(), Err("git_missing"));
}

#[test]
fn git_runs_with_an_allowlisted_environment_and_the_overrides() {
    let fx = Fx::new("env");
    let shown = fx
        .git
        .git(&fx.root.0, &["-c", "alias.dump=!env", "dump"])
        .expect("env runs through an alias");
    let text = shown.stdout;
    assert!(text.contains("GIT_TERMINAL_PROMPT=0"), "{text}");
    assert!(text.contains(&format!("GIT_ATTR_SOURCE={EMPTY}")), "{text}");
    assert!(
        text.contains("GIT_ALLOW_PROTOCOL=file:https:http:ssh"),
        "{text}"
    );
    // `cargo test` sets these, and they are not on the list.
    assert!(!text.contains("CARGO"), "{text}");
}

const EMPTY: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

// ---- The repository ----------------------------------------------------------

#[test]
fn inspect_reports_the_head_and_whether_the_folder_is_dirty() {
    let fx = Fx::new("inspect");
    let repo = fx.git.inspect().unwrap();
    assert_eq!(repo.head, fx.head());
    assert!(!repo.dirty, "the .saio folder is ignored");
    fs::write(fx.root.0.join("a.txt"), "changed\n").unwrap();
    assert!(fx.git.inspect().unwrap().dirty);
    // Only the head moves when something is committed.
    fx.sh(&["commit", "-q", "-a", "-m", "second"]);
    let repo = fx.git.inspect().unwrap();
    assert_eq!(repo.head, fx.head());
    assert!(!repo.dirty);
    assert_eq!(fx.git.head().unwrap(), fx.head());
}

#[test]
fn a_folder_that_is_not_a_repository_with_a_commit_is_refused() {
    let plain = Fx::bare("plain");
    assert_eq!(plain.git.inspect(), Err("not_a_git_repo"));

    let unborn = Fx::bare("unborn");
    unborn.sh(&["init", "-q", "-b", "main"]);
    assert_eq!(unborn.git.inspect(), Err("not_a_git_repo"));

    // A project in a sub folder of a repository is not the repository.
    let parent = Fx::new("parent");
    let sub = parent.root.0.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let nested = Git::with_hooks(&sub, parent.home.0.join("hooks"))
        .with_env("GIT_CONFIG_SYSTEM", parent.home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_GLOBAL", parent.home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    assert_eq!(nested.inspect(), Err("not_a_git_repo"));
}

#[test]
fn a_local_conversation_commits_and_discards_on_the_project_checkout_only() {
    let fx = Fx::new("rootwork");
    let who = Author {
        name: "SAIO".into(),
        email: "saio@saio.invalid".into(),
    };
    fs::write(fx.root.0.join("new.txt"), "n").unwrap();
    fs::write(fx.root.0.join(".saio").join("data.db"), "d").unwrap();
    assert_eq!(
        fx.git.commit_message(&fx.root.0, &who, "local work"),
        Ok(true)
    );
    assert_eq!(fx.sh(&["log", "-1", "--format=%s"]), "local work");
    assert_eq!(fx.sh(&["status", "--porcelain"]), "", "`.saio` stays out");
    assert_eq!(fx.git.commit_message(&fx.root.0, &who, "again"), Ok(false));

    fs::write(fx.root.0.join("a.txt"), "edited\n").unwrap();
    fs::write(fx.root.0.join("junk.txt"), "j").unwrap();
    fx.git.discard(&fx.root.0).unwrap();
    assert_eq!(
        fs::read_to_string(fx.root.0.join("a.txt")).unwrap(),
        "base\n"
    );
    assert!(!fx.root.0.join("junk.txt").exists());
    assert!(fx.root.0.join(".saio").join("data.db").is_file());

    // Any other folder is neither the checkout nor a worktree of SAIO's.
    let sub = fx.root.0.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let outside = Scratch::new("outside");
    for dir in [&sub, &outside.0] {
        assert_eq!(
            fx.git.commit_message(dir, &who, "x"),
            Err("worktree_failed")
        );
        assert_eq!(fx.git.discard(dir), Err("worktree_failed"));
    }
    assert!(sub.is_dir());
}
