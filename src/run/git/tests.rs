//! The real Git layer, against temporary repositories and a local bare
//! repository as the remote. No test calls `gh` or touches a network, and none
//! reads the machine's own Git configuration.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::*;
use crate::project::tests::Scratch;

mod ci_and_sync;
mod hostile;
mod remotes;
mod repo;
mod review;
mod threads;
mod worktrees;

use hostile::link_dir;
use repo::program;
use review::tripwire;
use worktrees::with_remote;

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
