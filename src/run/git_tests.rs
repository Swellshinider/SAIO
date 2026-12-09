//! The real Git layer, against temporary repositories and a local bare
//! repository as the remote. No test calls `gh` or touches a network, and none
//! reads the machine's own Git configuration.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::*;
use crate::project::tests::Scratch;

/// A repository with one commit, and the `Git` that works on it.
struct Fx {
    root: Scratch,
    home: Scratch,
    git: Git,
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Runs the real `git` with the same isolation the layer under test gets.
fn run(dir: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .expect("git runs")
}

impl Fx {
    fn isolated_git(root: &Path, home: &Path) -> Git {
        Git::with_hooks(root, home.join("hooks"))
            .with_env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .with_env("GIT_CONFIG_SYSTEM", home.join("gitconfig-system"))
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
    }

    fn bare(label: &str) -> Self {
        let (root, home) = (Scratch::new(label), Scratch::new("home"));
        fs::write(home.0.join("gitconfig"), "").unwrap();
        let git = Self::isolated_git(&root.0, &home.0);
        fs::write(home.0.join("gitconfig-system"), "").unwrap();
        Self { root, home, git }
    }

    /// `git init`, one commit, and the `.saio` folder a project has.
    fn new(label: &str) -> Self {
        let fx = Self::bare(label);
        fx.sh(&["init", "-q", "-b", "main"]);
        fs::write(fx.root.0.join("a.txt"), "base\n").unwrap();
        fs::create_dir_all(fx.root.0.join(".saio")).unwrap();
        fs::write(fx.root.0.join(".saio").join(".gitignore"), "*\n").unwrap();
        fx.sh(&["add", "-A"]);
        fx.sh(&["commit", "-q", "-m", "base"]);
        fx
    }

    fn sh_in(&self, dir: &Path, args: &[&str]) -> String {
        let out = run(dir, &self.home.0, args);
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn sh(&self, args: &[&str]) -> String {
        self.sh_in(&self.root.0, args)
    }

    fn head(&self) -> String {
        self.sh(&["rev-parse", "HEAD"])
    }

    fn spec(&self, name: &str, branch: Option<&str>, merge: &[&str]) -> TreeSpec {
        TreeSpec {
            run_id: "run-1".into(),
            name: name.into(),
            branch: branch.map(str::to_owned),
            start: None,
            base: self.head(),
            merge: merge.iter().map(|b| b.to_string()).collect(),
        }
    }

    /// A worker's tree on `saio/run-1/<name>`.
    fn worker(&self, name: &str) -> PathBuf {
        let branch = format!("saio/run-1/{name}");
        self.git
            .worktree(&self.spec(name, Some(&branch), &[]))
            .unwrap()
    }

    fn committing(&self, name: &str, file: &str, text: &str) -> PathBuf {
        let dir = self.worker(name);
        fs::write(dir.join(file), text).unwrap();
        let who = Author {
            name: "Worker One".into(),
            email: "ag-1@saio.invalid".into(),
        };
        self.git.commit(&dir, &who, "work").unwrap();
        dir
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.home.0.join(name)
    }
}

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
    assert_eq!(fx.git.push("--force"), Err("push_failed"));
    assert_eq!(fx.git.remote_has("-x"), Err("remote_failed"));
    assert_eq!(fx.git.pull_request_exists("-x"), Err("pr_failed"));
    assert_eq!(fx.git.open_pull_request("-x", "t", "b"), Err("pr_failed"));
}

// ---- Finding git and gh ------------------------------------------------------

fn program(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    // On Unix, a missing shebang interpreter fails directly in `execve`/`posix_spawn` on both
    // Linux and macOS (avoiding macOS's `/bin/sh` fallback on plain text executables).
    let contents = if cfg!(windows) {
        "not really"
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
fn with_remote(fx: &Fx) -> Scratch {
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

// ---- Links -----------------------------------------------------------------------

fn link_dir(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(target, at);
    made.is_ok()
}

#[test]
fn a_link_where_the_worktrees_go_is_never_followed() {
    let (fx, outside) = (Fx::new("link"), Scratch::new("outside"));
    let saio = fx.root.0.join(".saio");
    if !link_dir(&outside.0, &saio.join("worktrees")) {
        return; // this account may not create links here; the Linux run covers it
    }
    assert_eq!(
        fx.git
            .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[])),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
    // Cleanup does not follow it either.
    fs::write(outside.0.join("keep.txt"), "keep").unwrap();
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(outside.0.join("keep.txt").is_file());
}

#[test]
fn a_link_in_place_of_a_runs_folder_is_never_followed() {
    let (fx, outside) = (Fx::new("runlink"), Scratch::new("outside"));
    let trees = fx.root.0.join(".saio").join("worktrees");
    fs::create_dir_all(&trees).unwrap();
    if !link_dir(&outside.0, &trees.join("run-1")) {
        return;
    }
    assert_eq!(
        fx.git
            .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[])),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}

// ---- A hostile repository ------------------------------------------------------------

/// A repository whose own configuration would run `sh` scripts that write a
/// marker file: a hook, a file system monitor and a clean/smudge filter.
fn hostile(fx: &Fx) {
    let script = |name: &str, body: &str| -> String {
        let path = fx.home.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        slashes(&path)
    };
    let mark = |name: &str| slashes(&fx.marker(name));

    // The attribute is committed first, while no filter is configured.
    fs::write(fx.root.0.join(".gitattributes"), "* filter=evil\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "attributes"]);

    let hooks = fx.home.0.join("evil-hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in [
        "pre-commit",
        "post-checkout",
        "pre-merge-commit",
        "commit-msg",
        "post-commit",
    ] {
        let path = hooks.join(hook);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\necho x >> \"{}\" || true\nexit 0\n",
                mark("hook")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fx.sh(&["config", "core.hooksPath", &slashes(&hooks)]);

    let monitor = script(
        "fsmonitor.sh",
        &format!("echo x >> \"{}\" || true", mark("monitor")),
    );
    fx.sh(&["config", "core.fsmonitor", &format!("sh \"{monitor}\"")]);

    let filter = script(
        "filter.sh",
        &format!("echo x >> \"{}\" || true\ncat", mark("filter")),
    );
    for side in ["clean", "smudge"] {
        let value = format!("sh \"{filter}\"");
        fx.sh(&["config", &format!("filter.evil.{side}"), &value]);
    }

    // The same programs again, named only in `info/attributes` and the repository's
    // own configuration, which no committed file and no attribute source can reach.
    let driver = script(
        "merge.sh",
        &format!("echo x >> \"{}\" || true\nexit 1", mark("merge")),
    );
    fx.sh(&[
        "config",
        "merge.evil.driver",
        &format!("sh \"{driver}\" %O %A %B"),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* filter=evil\n* merge=evil\n",
    )
    .unwrap();
    fx.sh(&["config", "filter.evil.required", "true"]);
}

#[test]
fn a_repository_that_carries_hooks_a_monitor_and_filters_runs_none_of_them() {
    let fx = Fx::new("hostile");
    hostile(&fx);
    let hook = fx.marker("hook");
    let monitor = fx.marker("monitor");
    let filter = fx.marker("filter");
    let merge = fx.marker("merge");

    // Proof that the trap is real: plain git on this repository springs it.
    fs::write(fx.root.0.join("a.txt"), "plain\n").unwrap();
    fx.sh(&["status"]);
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "plain"]);
    assert!(hook.is_file(), "the hook runs under plain git");
    assert!(filter.is_file(), "the filter runs under plain git");
    assert!(
        monitor.is_file(),
        "the file system monitor runs under plain git"
    );
    // And a merge of two edits of one file runs the repository's merge driver.
    for (branch, text) in [
        (
            "ctl1", "one
",
        ),
        (
            "ctl2", "two
",
        ),
    ] {
        fx.sh(&["checkout", "-q", "-b", branch, "main"]);
        fs::write(fx.root.0.join("a.txt"), text).unwrap();
        fx.sh(&["commit", "-q", "-a", "-m", branch]);
    }
    assert!(
        !run(&fx.root.0, &fx.home.0, &["merge", "--no-edit", "ctl1"])
            .status
            .success()
    );
    assert!(merge.is_file(), "the merge driver runs under plain git");
    fx.sh(&["merge", "--abort"]);
    fx.sh(&["checkout", "-q", "main"]);
    for marker in [&hook, &monitor, &filter, &merge] {
        fs::remove_file(marker).unwrap();
    }

    // The whole run: inspect, worktrees, a commit, integration, discard, cleanup.
    fx.git.inspect().unwrap();
    let work = fx.worker("w-0");
    fs::write(work.join("new.txt"), "n").unwrap();
    fs::write(work.join("a.txt"), "edited by an agent\n").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&work, &who, "work").unwrap();
    let reader = fx.worker("r-0");
    fs::write(reader.join("a.txt"), "tampered\n").unwrap();
    fx.git.discard(&reader).unwrap();
    let spec = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/w-0"]);
    fx.git.worktree(&spec).unwrap();
    fx.git.head().unwrap();
    // Two edits of one file conflict: a plain merge, with no driver run.
    let other = fx.committing(
        "w-1",
        "a.txt",
        "edited by another
",
    );
    assert!(other.is_dir());
    let clash = fx.spec(
        "merge-1",
        Some("saio/t-1-run-2"),
        &["saio/run-1/w-0", "saio/run-1/w-1"],
    );
    assert_eq!(fx.git.worktree(&clash), Err("merge_conflict"));
    assert!(fx.git.remove_worktrees("run-1", &|| true));

    for (name, marker) in [
        ("hook", &hook),
        ("monitor", &monitor),
        ("filter", &filter),
        ("merge driver", &merge),
    ] {
        assert!(!marker.exists(), "the repository ran its {name}");
    }
}

#[test]
fn the_hooks_folder_must_stay_empty() {
    let fx = Fx::new("hooksdir");
    fx.git.inspect().unwrap();
    // Something in the folder SAIO points `core.hooksPath` at: git is not run at all.
    fs::write(fx.home.0.join("hooks").join("pre-commit"), "x").unwrap();
    assert_eq!(fx.git.inspect(), Err("git_setup_unsafe"));
}

#[test]
fn instances_started_at_once_each_get_their_worktree() {
    let fx = Fx::new("parallel");
    let names: Vec<String> = (0..6).map(|n| format!("w-{n}")).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = names
            .iter()
            .map(|name| {
                let (git, spec) = (
                    &fx.git,
                    fx.spec(name, Some(&format!("saio/run-1/{name}")), &[]),
                );
                scope.spawn(move || git.worktree(&spec))
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
    });
    let listed = fx.sh(&["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 7, "{listed}");
}

// ---- Review findings ---------------------------------------------------------------

/// A `sh` script in the home folder, made executable. Returns its path with forward slashes.
fn write_script(fx: &Fx, name: &str, body: &str) -> String {
    let path = fx.home.0.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    slashes(&path)
}

/// A script that records that it ran, then does `then`.
fn tripwire(fx: &Fx, name: &str, then: &str) -> (String, PathBuf) {
    let marker = fx.marker(&format!("{name}.marker"));
    let body = format!("echo x >> \"{}\" || true\n{then}", slashes(&marker));
    (write_script(fx, name, &body), marker)
}

/// Writes a commit object by hand, so it can carry a header Git would not make.
fn hash_commit(fx: &Fx, body: &str) -> String {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .current_dir(&fx.root.0)
        .env("GIT_CONFIG_GLOBAL", fx.home.0.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn remote_settings_in_the_repository_run_no_program_on_a_lookup_or_a_push() {
    let fx = Fx::new("remotecfg");
    let remote = with_remote(&fx);
    fx.committing("w-0", "w.txt", "w");
    fx.sh(&["branch", "saio/t-1-run-1", "saio/run-1/w-0"]);
    let (upload, uploaded) = tripwire(&fx, "upload", "exec git-upload-pack \"$@\"");
    let (receive, received) = tripwire(&fx, "receive", "exec git-receive-pack \"$@\"");
    fx.sh(&[
        "config",
        "remote.origin.uploadpack",
        &format!("sh \"{upload}\""),
    ]);
    fx.sh(&[
        "config",
        "remote.origin.receivepack",
        &format!("sh \"{receive}\""),
    ]);

    // Plain git runs them: that is the trap.
    run(&fx.root.0, &fx.home.0, &["ls-remote", "origin"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["push", "origin", "HEAD:refs/heads/control"],
    );
    assert!(uploaded.is_file(), "uploadpack runs under plain git");
    assert!(received.is_file(), "receivepack runs under plain git");
    fs::remove_file(&uploaded).unwrap();
    fs::remove_file(&received).unwrap();

    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
    fx.git.push("saio/t-1-run-1").unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
    assert_eq!(
        fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/t-1-run-1"]),
        fx.sh(&["rev-parse", "refs/heads/saio/t-1-run-1"])
    );
    assert!(!uploaded.exists(), "the repository ran its uploadpack");
    assert!(!received.exists(), "the repository ran its receivepack");
}

#[test]
fn a_linked_run_folder_is_never_followed_when_worktrees_are_removed() {
    let (fx, outside) = (Fx::new("runlinkclean"), Scratch::new("precious"));
    let trees = fx.root.0.join(".saio").join("worktrees");
    fs::create_dir_all(&trees).unwrap();
    fs::create_dir_all(outside.0.join("keep-me")).unwrap();
    fs::write(outside.0.join("keep-me").join("precious.txt"), "keep").unwrap();
    fs::write(outside.0.join("precious.txt"), "keep").unwrap();
    if !link_dir(&outside.0, &trees.join("run-9")) {
        return; // this account may not create links here; the Linux run covers it
    }
    assert!(fx.git.remove_worktrees("run-9", &|| true));
    assert!(outside.0.join("precious.txt").is_file());
    assert!(outside.0.join("keep-me").join("precious.txt").is_file());
}

#[test]
fn a_link_inside_a_worktree_is_never_followed_when_it_is_removed() {
    let (fx, outside) = (Fx::new("innerlink"), Scratch::new("precious"));
    fs::write(outside.0.join("precious.txt"), "keep").unwrap();
    let work = fx.worker("w-0");
    if !link_dir(&outside.0, &work.join("escape")) {
        return;
    }
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(!work.exists());
    assert!(outside.0.join("precious.txt").is_file());
}

#[test]
fn a_worktree_whose_git_file_was_redirected_is_refused_and_the_project_branch_stays() {
    let fx = Fx::new("redirect");
    let before = fx.head();
    let work = fx.worker("w-0");
    fs::write(work.join("agent.txt"), "x").unwrap();
    // The agent points the worktree at the project's own repository.
    fs::write(
        work.join(".git"),
        format!("gitdir: {}\n", slashes(&fx.root.0.join(".git"))),
    )
    .unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.git.discard(&work), Err("worktree_failed"));
    assert_eq!(fx.head(), before);
    assert_eq!(fx.sh(&["rev-parse", "main"]), before);
    assert!(!fx.root.0.join("agent.txt").exists());
    assert_eq!(fx.sh(&["status", "--porcelain"]), "");

    // Removing the file is just as much a change.
    fs::remove_file(work.join(".git")).unwrap();
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.sh(&["rev-parse", "main"]), before);
}

#[test]
fn a_worktree_moved_to_another_branch_is_refused_and_that_branch_stays() {
    let fx = Fx::new("switched");
    fx.sh(&["branch", "elsewhere"]);
    let elsewhere = fx.sh(&["rev-parse", "elsewhere"]);
    let work = fx.worker("w-0");
    fx.sh_in(&work, &["checkout", "-q", "elsewhere"]);
    fs::write(work.join("agent.txt"), "x").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.sh(&["rev-parse", "elsewhere"]), elsewhere);
}

/// Twenty lines, committed on `main`, so two workers can edit different places.
fn lines_file(fx: &Fx) {
    let text: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    fs::write(fx.root.0.join("lines.txt"), text).unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "lines"]);
}

fn edit_line(dir: &Path, n: usize, text: &str) {
    let path = dir.join("lines.txt");
    let old = fs::read_to_string(&path).unwrap();
    let new: Vec<String> = old
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i + 1 == n {
                text.to_owned()
            } else {
                l.to_owned()
            }
        })
        .collect();
    fs::write(path, new.join("\n") + "\n").unwrap();
}

#[test]
fn two_workers_editing_different_places_merge_cleanly_where_a_merge_driver_is_defined() {
    let fx = Fx::new("cleanmerge");
    lines_file(&fx);
    let (driver, ran) = tripwire(&fx, "driver", "exit 1");
    fx.sh(&[
        "config",
        "merge.evil.driver",
        &format!("sh \"{driver}\" %O %A %B"),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* merge=evil\n",
    )
    .unwrap();
    let one = fx.worker("one-0");
    edit_line(&one, 2, "two, by one");
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&one, &who, "one").unwrap();
    let two = fx.worker("two-0");
    edit_line(&two, 18, "eighteen, by two");
    fx.git.commit(&two, &who, "two").unwrap();

    let spec = fx.spec(
        "merge-0",
        Some("saio/t-1-run-1"),
        &["saio/run-1/one-0", "saio/run-1/two-0"],
    );
    let merged = fx
        .git
        .worktree(&spec)
        .expect("a clean merge is not a conflict");
    let text = fs::read_to_string(merged.join("lines.txt")).unwrap();
    assert!(text.contains("two, by one") && text.contains("eighteen, by two"));
    assert!(!ran.exists(), "the repository ran its merge driver");

    // Plain git does run it, so the trap was real.
    fx.sh(&["checkout", "-q", "-b", "control", "saio/run-1/one-0"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["merge", "--no-edit", "saio/run-1/two-0"],
    );
    assert!(ran.is_file(), "the merge driver runs under plain git");
    fx.sh(&["merge", "--abort"]);
}

#[test]
fn a_second_integration_rebuilds_the_run_branch_while_the_first_worktree_exists() {
    let fx = Fx::new("twointegrations");
    fx.committing("one-0", "one.txt", "1");
    fx.committing("two-0", "two.txt", "2");
    let first = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/one-0"]);
    let first_dir = fx.git.worktree(&first).unwrap();
    let second = fx.spec(
        "merge-1",
        Some("saio/t-1-run-1"),
        &["saio/run-1/one-0", "saio/run-1/two-0"],
    );
    let second_dir = fx.git.worktree(&second).expect("the branch is rebuilt");
    assert!(second_dir.join("two.txt").is_file());
    assert!(
        !first_dir.exists(),
        "the first integration's tree was replaced"
    );
    assert_eq!(
        fx.sh(&["log", "--merges", "--format=%s", "saio/t-1-run-1"])
            .lines()
            .count(),
        2
    );
    // The project's own branch is never the one that gets replaced.
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    let held = fx.spec("grab", Some("main"), &[]);
    assert_eq!(fx.git.worktree(&held), Err("worktree_failed"));
}

#[test]
fn a_forged_signature_header_runs_no_gpg_program() {
    let fx = Fx::new("forged");
    let (gpg, ran) = tripwire(&fx, "gpg", "exit 1");
    fx.sh(&["config", "gpg.program", &gpg]);
    fx.sh(&["config", "merge.verifySignatures", "true"]);
    let tree = fx.sh(&["rev-parse", "HEAD^{tree}"]);
    let parent = fx.head();
    let forged = hash_commit(
        &fx,
        &format!(
            "tree {tree}\nparent {parent}\nauthor A <a@example.invalid> 0 +0000\n\
             committer A <a@example.invalid> 0 +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nforged\n"
        ),
    );
    fx.sh(&["branch", "saio/run-1/forged-0", &forged]);

    // Plain git calls the gpg program to check it: that is the trap.
    fx.sh(&["checkout", "-q", "-b", "control", "main"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["merge", "--no-ff", "--no-edit", "saio/run-1/forged-0"],
    );
    assert!(ran.is_file(), "gpg.program runs under plain git");
    fs::remove_file(&ran).unwrap();
    run(&fx.root.0, &fx.home.0, &["merge", "--abort"]);
    fx.sh(&["checkout", "-q", "main"]);

    let spec = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/forged-0"]);
    fx.git.worktree(&spec).unwrap();
    assert!(!ran.exists(), "the repository ran its gpg program");
}

#[test]
fn a_filter_in_the_worktree_configuration_is_not_run_either() {
    let fx = Fx::new("worktreecfg");
    fx.sh(&["config", "core.repositoryformatversion", "1"]);
    fx.sh(&["config", "extensions.worktreeConfig", "true"]);
    let (filter, ran) = tripwire(&fx, "wfilter", "cat");
    fx.sh(&[
        "config",
        "--worktree",
        "filter.wev.clean",
        &format!("sh \"{filter}\""),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* filter=wev\n",
    )
    .unwrap();

    fs::write(fx.root.0.join("a.txt"), "plain\n").unwrap();
    fx.sh(&["add", "-A"]);
    assert!(ran.is_file(), "the filter runs under plain git");
    fx.sh(&["reset", "-q"]);
    fs::remove_file(&ran).unwrap();

    assert!(fx.git.inspect().unwrap().dirty);
    let work = fx.worker("w-0");
    fs::write(work.join("new.txt"), "n").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&work, &who, "work").unwrap();
    assert!(!ran.exists(), "the repository ran its worktree filter");
}

#[test]
fn a_remote_branch_is_found_by_its_exact_name_only() {
    let fx = Fx::new("exactref");
    let remote = with_remote(&fx);
    fx.committing("w-0", "w.txt", "w");
    fx.sh(&["branch", "saio/t-1-run-1", "saio/run-1/w-0"]);
    // Another branch whose name merely ends the same way, on the same commit.
    fx.sh(&[
        "push",
        "origin",
        "saio/t-1-run-1:refs/heads/mirror/refs/heads/saio/t-1-run-1",
    ]);
    assert_eq!(
        fx.sh_in(&remote.0, &["branch", "--list", "mirror/*"])
            .lines()
            .count(),
        1
    );
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
    fx.git.push("saio/t-1-run-1").unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
}

#[test]
fn the_operators_own_configuration_still_applies_url_scoped_helpers_included() {
    let fx = Fx::new("trusted");
    fs::write(
        fx.home.0.join("gitconfig"),
        "[credential]\n\thelper = store --file=/nowhere\n\
         [credential \"https://example.invalid\"]\n\thelper = \"!f() { echo username=ok; }; f\"\n\
         [core]\n\tsshCommand = ssh -i /key\n",
    )
    .unwrap();
    let trusted = fx.git.trusted();
    assert_eq!(
        trusted.helpers,
        [
            (
                "credential.helper".to_owned(),
                "store --file=/nowhere".to_owned()
            ),
            (
                "credential.https://example.invalid.helper".to_owned(),
                "!f() { echo username=ok; }; f".to_owned()
            ),
        ]
    );
    assert_eq!(trusted.ssh.as_deref(), Some("ssh -i /key"));
}

#[test]
fn the_operators_url_scoped_helper_answers_and_none_of_the_repositorys_helpers_run() {
    let fx = Fx::new("helpers");
    fs::write(
        fx.home.0.join("gitconfig"),
        "[credential \"https://example.invalid\"]\n\
         \thelper = \"!f() { echo username=ok; echo password=okpw; }; f\"\n",
    )
    .unwrap();
    let marker = fx.marker("helper.marker");
    let evil = format!(
        "!f() {{ echo x >> \"{}\"; echo username=evil; }}; f",
        slashes(&marker)
    );
    fx.sh(&["config", "credential.https://example.invalid.helper", &evil]);
    fx.sh(&["config", "credential.helper", &evil]);
    let ask = Opts {
        network: true,
        input: Some("protocol=https\nhost=example.invalid\n\n"),
        ..Opts::default()
    };

    // Plain git, without the operator's own helper to answer first, asks the repository's: the trap.
    fs::write(fx.home.0.join("empty-config"), "").unwrap();
    let mut plain = Command::new("git")
        .args(["credential", "fill"])
        .current_dir(&fx.root.0)
        .env("GIT_CONFIG_GLOBAL", fx.home.0.join("empty-config"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    plain
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=example.invalid\n\n")
        .unwrap();
    plain.wait_with_output().unwrap();
    assert!(
        marker.is_file(),
        "the repository's helper runs under plain git"
    );
    fs::remove_file(&marker).unwrap();

    let done = fx
        .git
        .try_git(&fx.root.0, &["credential", "fill"], ask)
        .map_err(|why| why.code())
        .unwrap();
    assert!(
        done.stdout.contains("username=ok"),
        "code {:?} out {:?}",
        done.code,
        done.stdout
    );
    assert!(done.stdout.contains("password=okpw"), "{}", done.stdout);
    assert!(!marker.exists(), "the repository's helper ran");
}

#[test]
fn children_get_a_path_without_relative_or_project_entries() {
    let (fx, outside) = (Fx::new("pathclean"), Scratch::new("pathout"));
    let root = &fx.root.0;
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(outside.0.join("bin")).unwrap();
    let mut entries = vec![
        root.join("bin"),
        root.join("sub").join("..").join("bin"),
        PathBuf::from("bin"),
        PathBuf::from("."),
        outside.0.join("bin"),
    ];
    if cfg!(windows) {
        let upper = root.to_string_lossy().to_uppercase();
        entries.push(PathBuf::from(&upper).join("bin"));
        entries.push(PathBuf::from(format!(r"\\?\{}", root.to_string_lossy())).join("bin"));
    }
    if link_dir(&root.join("bin"), &outside.0.join("lnk")) {
        entries.push(outside.0.join("lnk"));
    }
    let joined = std::env::join_paths(&entries).unwrap();
    assert_eq!(fx.git.safe_dirs(&joined), vec![outside.0.join("bin")]);
    // A program in any of those is not found either.
    program(&root.join("bin"), "gh");
    let probe = Git::with_hooks(root, fx.home.0.join("hooks")).with_path(joined);
    assert!(!probe.gh_available());
}

#[test]
fn what_went_wrong_is_told_apart_a_missing_git_a_setup_problem_a_timeout_and_a_failure() {
    let fx = Fx::new("whys");
    let stop = Opts {
        timeout: Some(Duration::from_millis(300)),
        ..Opts::default()
    };
    // An alias that sleeps for a minute is stopped at the deadline, well before that, even
    // when the machine is too busy to be quick about it.
    let nap = ["-c", "alias.nap=!sleep 60", "nap"];
    let started = Instant::now();
    let slow = fx.git.try_git(&fx.root.0, &nap, stop);
    assert!(started.elapsed() < Duration::from_secs(40));
    assert_eq!(slow.err(), Some(Why::Timeout));
    assert_eq!(Why::Timeout.code(), "git_timeout");

    // Something in the hooks folder is a setup problem, not a missing git.
    fs::write(fx.home.0.join("hooks").join("pre-commit"), "x").unwrap();
    assert_eq!(fx.git.inspect(), Err("git_setup_unsafe"));
    fs::remove_file(fx.home.0.join("hooks").join("pre-commit")).unwrap();

    // A program that is found and cannot start is a failure.
    let (broken, dirs) = (Scratch::new("broken"), Scratch::new("brokenroot"));
    program(&broken.0, "git");
    let path = std::env::join_paths([broken.0.clone()]).unwrap();
    let unlucky = Git::with_hooks(&dirs.0, fx.home.0.join("hooks")).with_path(path);
    assert_eq!(unlucky.inspect(), Err("git_failed"));
}

#[test]
fn a_repository_with_more_settings_than_can_be_checked_is_refused() {
    let fx = Fx::new("manykeys");
    let mut lines = String::new();
    for n in 0..4000 {
        lines.push_str(&format!(
            "[filter \"padding-{n}-xxxxxxxxxxxxxxxxxxxxxxxx\"]\n\tclean = cat\n"
        ));
    }
    let mut config = fs::read_to_string(fx.root.0.join(".git").join("config")).unwrap();
    config.push_str(&lines);
    fs::write(fx.root.0.join(".git").join("config"), config).unwrap();
    assert_eq!(fx.git.inspect().map(|_| ()), Err("git_setup_unsafe"));
    let work = fx
        .git
        .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[]));
    assert_eq!(work, Err("worktree_failed"));
}

#[test]
fn the_remote_is_named_by_its_url_and_a_transport_helper_url_is_refused() {
    let fx = Fx::new("remoteurl");
    let remote = with_remote(&fx);
    assert_eq!(fx.git.remote_url(false), Some(slashes(&remote.0)));

    // A push URL that differs is the one a push goes to.
    let other = Scratch::new("pushremote");
    fx.sh_in(&other.0, &["init", "-q", "--bare", "-b", "main"]);
    fx.sh(&["config", "remote.origin.pushurl", &slashes(&other.0)]);
    assert_eq!(fx.git.remote_url(true), Some(slashes(&other.0)));
    fx.committing("w-0", "w.txt", "w");
    fx.git.push("saio/run-1/w-0").unwrap();
    assert!(
        fx.sh_in(&other.0, &["branch", "--list"])
            .contains("saio/run-1/w-0")
    );
    assert_eq!(fx.sh_in(&remote.0, &["branch", "--list"]), "");

    // `<helper>::<address>` runs a program named by the repository.
    let (helper, ran) = tripwire(&fx, "ext", "");
    let ext = format!("ext::sh {helper} %S");
    fx.sh(&["config", "remote.origin.url", &ext]);
    fx.sh(&["config", "--unset", "remote.origin.pushurl"]);
    assert_eq!(fx.git.remote_url(false), None);
    assert_eq!(fx.git.remote_has("saio/run-1/w-0"), Err("remote_failed"));
    assert_eq!(fx.git.push("saio/run-1/w-0"), Err("push_failed"));
    assert!(!ran.exists());
}

#[test]
fn a_run_that_started_again_keeps_its_worktrees_when_an_old_clean_up_asks() {
    let fx = Fx::new("stillwanted");
    let work = fx.worker("w-0");
    assert!(fx.git.remove_worktrees("run-1", &|| false));
    assert!(work.is_dir(), "not wanted any more: nothing is removed");
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(!work.exists());
}

#[test]
fn an_answer_keeps_the_owned_worktree_and_its_ignored_files_after_reopen() {
    let fx = Fx::new("resume");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let other = fx.worker("b-0");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    fs::write(fx.root.0.join(".git/info/exclude"), "scratch.txt\n").unwrap();
    fs::write(first.join("scratch.txt"), "ignored").unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    assert!(fx.sh_in(&first, &["status", "--porcelain"]).is_empty());

    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    assert!(reopened.remove_worktrees_except("run-1", &["a-0".into()], &|| true));
    assert!(!other.exists());
    let tree = reopened.resume_worktree(&spec, Some(&checkpoint)).unwrap();
    assert_eq!(
        tree, first,
        "the same folder, so the client finds its session"
    );
    assert_eq!(fs::read_to_string(tree.join("saved.txt")).unwrap(), "kept");
    assert_eq!(
        fs::read_to_string(tree.join("scratch.txt")).unwrap(),
        "ignored"
    );
    assert_eq!(reopened.checkpoint_worktree(&tree).unwrap(), checkpoint);
}

#[test]
fn session_recovery_requires_the_original_worktree_with_partial_edits() {
    let fx = Fx::new("session-worktree");
    let first = fx.worker("a-0");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    fs::write(first.join("unfinished.txt"), "uncommitted").unwrap();

    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    assert_eq!(
        reopened.resume_existing_worktree(&spec, &checkpoint),
        Ok(first.clone())
    );
    assert_eq!(
        fs::read_to_string(first.join("unfinished.txt")).unwrap(),
        "uncommitted"
    );
    assert_eq!(
        reopened.resume_existing_worktree(&spec, "other"),
        Err("worktree_failed")
    );
    assert!(reopened.remove_worktrees("run-1", &|| true));
    assert_eq!(
        reopened.resume_existing_worktree(&spec, &checkpoint),
        Err("worktree_failed")
    );
    assert!(!first.exists());
}

#[test]
fn a_missing_worktree_is_rebuilt_from_its_worker_branch() {
    let fx = Fx::new("resume-missing");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    let expected = fx.sh_in(&first, &["rev-parse", "HEAD"]);
    fs::remove_dir_all(&first).unwrap();
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    let rebuilt = reopened.resume_worktree(&spec, Some(&checkpoint)).unwrap();
    assert_eq!(rebuilt, first);
    assert_eq!(fx.sh_in(&rebuilt, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        fs::read_to_string(rebuilt.join("saved.txt")).unwrap(),
        "kept"
    );

    assert!(reopened.remove_worktrees("run-1", &|| true));
    fx.sh(&["branch", "-D", "saio/run-1/a-0"]);
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    assert!(!rebuilt.exists());
}

#[test]
fn a_legacy_question_rebuilds_a_verified_worktree_from_its_branch() {
    let fx = Fx::new("resume-legacy");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    fs::write(first.join("scratch.txt"), "uncommitted").unwrap();
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    let rebuilt = reopened.resume_worktree(&spec, None).unwrap();
    assert_eq!(rebuilt, first);
    assert_eq!(
        fs::read_to_string(rebuilt.join("saved.txt")).unwrap(),
        "kept"
    );
    assert!(!rebuilt.join("scratch.txt").exists());
}

#[test]
fn resume_refuses_an_intact_worktree_whose_ownership_changed() {
    let fx = Fx::new("resume-mismatch");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    fx.sh_in(&first, &["switch", "-qc", "elsewhere"]);
    assert_eq!(
        reopened.resume_worktree(&spec, None),
        Err("worktree_failed")
    );
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    fx.sh_in(&first, &["switch", "-q", "saio/run-1/a-0"]);

    let tree = fx.git.tree(&first).unwrap();
    fs::write(
        tree.git_dir.join("gitdir"),
        slashes(&fx.root.0.join(".git")),
    )
    .unwrap();
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_to_string(first.join("saved.txt")).unwrap(), "kept");
}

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
    assert_eq!(fx.git.delete_branch("saio/th-1/th-1"), Err("git_failed"));
    assert!(fx.git.has_branch("saio/th-1/th-1"));

    // A tree that was never used goes with its branch, and doing it again is harmless.
    let unused = thread_spec(&fx, "th-2");
    fx.git.worktree(&unused).unwrap();
    assert!(fx.git.remove_worktrees("th-2", &|| true));
    assert_eq!(fx.git.delete_branch("saio/th-2/th-2"), Ok(()));
    assert!(!fx.git.has_branch("saio/th-2/th-2"));
    assert_eq!(fx.git.delete_branch("saio/th-2/th-2"), Ok(()));
    assert_eq!(fx.git.delete_branch("-D"), Err("git_failed"));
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
    assert_eq!(
        fx.git.commit_message(&fx.root.0, &who, "no"),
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
