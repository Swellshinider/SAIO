//! The real Git layer, against temporary repositories and a local bare
//! repository as the remote. No test calls `gh` or touches a network, and none
//! reads the machine's own Git configuration.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    fn bare(label: &str) -> Self {
        let (root, home) = (Scratch::new(label), Scratch::new("home"));
        fs::write(home.0.join("gitconfig"), "").unwrap();
        let git = Git::with_hooks(&root.0, home.0.join("hooks"))
            .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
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
    fs::write(&file, "not really").unwrap();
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

    assert!(fx.git.remove_worktrees("run-1"));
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
    assert!(fx.git.remove_worktrees("run-1"));
    assert!(fx.git.remove_worktrees("run-9"));
    assert!(fx.git.remove_worktrees(".."));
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
    assert!(fx.git.remove_worktrees("run-1"));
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
    assert!(fx.git.remove_worktrees("run-1"));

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
    assert_eq!(fx.git.inspect(), Err("git_missing"));
}

#[test]
fn the_operators_own_configuration_still_applies() {
    let fx = Fx::new("trusted");
    fs::write(
        fx.home.0.join("gitconfig"),
        "[credential]\n\thelper = store --file=/nowhere\n[core]\n\tsshCommand = ssh -i /key\n",
    )
    .unwrap();
    let (helpers, ssh) = fx.git.trusted();
    assert_eq!(helpers, ["store --file=/nowhere"]);
    assert_eq!(ssh.as_deref(), Some("ssh -i /key"));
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
