//! The real Git and `gh` for the runner. See `docs/agents/runner.md` and
//! `docs/security/git.md`.
//!
//! The project folder and its Git configuration are untrusted: a repository can
//! carry hooks and settings that run programs. So `git` and `gh` are found only
//! on the PATH, run as direct executables (no shell), start with an environment
//! allowlist and have the settings that run code overridden. Everything that
//! becomes a ref or a path is checked first, and text such as a task title is
//! only ever passed as one argument or on standard input.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use super::process::{self, End, Spec, normal};
use super::session::{default_redactor, sanitize_line, sanitize_multiline};
use super::{
    Author, ChangedFile, Changes, Failure, FileDiff, Merged, PrChecksStatus, Repo, SyncOutcome,
    TreeSpec, Vcs,
};
use crate::model::{
    ConflictFile, ConflictState, FileChangeKind, MAX_CONFLICT_FILES, MergeConflict, MergeMethod,
    ToolPolicy,
};

mod config;
mod conflicts;
mod exec;
mod names;
mod reword;
mod vcs;

use config::{
    config_args, is_helper_key, parse_merge_target, parse_merged_at, parse_pr_checks,
    parse_pull_requests, pr_checks_args, pr_create_args, pr_list_args, pr_merge_args,
    pr_merge_lookup_args, pr_merged_args, repo_pairs, safe_driver,
};
pub use conflicts::{SHOWN_RESOLUTION_FILES, conflict_folder, resolution_diffs};
use names::is_commit_id;
pub use names::{
    ad_hoc_run_branch, is_safe_branch, is_safe_name, is_safe_remote, one_line, run_branch,
    step_name, tree_name, worker_branch,
};

/// Git's well-known empty tree. Attributes are read from it instead of the
/// repository, so `.gitattributes` cannot attach a filter program to a file.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Only protocols a push or a lookup needs. `ext::` and `git://` (with its
/// proxy command) are out.
const PROTOCOLS: &str = "file:https:http:ssh";

/// Commands that can reach what the repository's own configuration defines:
/// a filter, a merge driver, a credential helper.
const CHECKED: [&str; 15] = [
    "credential",
    "worktree",
    "add",
    "status",
    "merge",
    "merge-tree",
    "reset",
    "commit",
    "fetch",
    "ls-remote",
    "push",
    "diff",
    "diff-index",
    "ls-files",
    "update-index",
];

const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// What a start of a run waits for Git, so the caller is not held for minutes.
const INSPECT_TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: u64 = 64 * 1024;
const STDERR_LIMIT: usize = 8 * 1024;
/// Untracked files whose added lines are counted in `changes`, one Git process each.
const UNTRACKED_STAT_LIMIT: usize = 32;
const MAX_WORKTREE_POINTER: u64 = 32 * 1024;

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
}

fn worktree_pointer(path: &Path) -> Result<String, Failure> {
    let meta = fs::symlink_metadata(path).map_err(|_| "worktree_failed")?;
    if !meta.is_file() || is_link(&meta) || meta.len() > MAX_WORKTREE_POINTER {
        return Err("worktree_failed");
    }
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_WORKTREE_POINTER + 1)
                .read_to_string(&mut text)
        })
        .map_err(|_| "worktree_failed")?;
    if text.len() as u64 > MAX_WORKTREE_POINTER {
        return Err("worktree_failed");
    }
    Ok(text)
}

fn pointer_path(parent: &Path, pointer: &str) -> PathBuf {
    parent.join(pointer.trim_end_matches(['\r', '\n']))
}

/// The only variables a `git` or `gh` process inherits, with `PATH` rebuilt
/// without the project. Home folders let them find the operator's own
/// configuration and sign-in. Proxy and certificate variables let a proxied
/// network work. No `GIT_*` variable and no token is passed on.
const INHERIT: &[&str] = &[
    "SystemRoot",
    "windir",
    "ComSpec",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "LANG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "ALL_PROXY",
    "all_proxy",
];

/// What `gh` additionally needs to find its own configuration.
const INHERIT_GH: &[&str] = &["GH_HOST", "GH_CONFIG_DIR"];

// ---- Running programs ------------------------------------------------------

struct Done {
    code: Option<i32>,
    stdout: String,
    /// Bounded standard error, captured for `gh` calls.
    stderr: String,
    /// There was more output than was kept.
    truncated: bool,
}

impl Done {
    fn success(&self) -> bool {
        self.code == Some(0)
    }

    fn nul_fields(&self) -> impl Iterator<Item = &str> {
        self.stdout
            .split_inclusive('\0')
            .filter_map(|field| field.strip_suffix('\0'))
    }
}

/// Why a program did not run to an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// Not found on the PATH.
    Missing,
    /// SAIO could not set Git up safely: its hooks folder is not empty, or the
    /// repository defines more settings than can be checked.
    Unsafe,
    /// It was found and could not be started.
    Spawn,
    Timeout,
}

impl Why {
    fn code(self) -> Failure {
        match self {
            Self::Missing => "git_missing",
            Self::Unsafe => "git_setup_unsafe",
            Self::Spawn => "git_failed",
            Self::Timeout => "git_timeout",
        }
    }
}

/// A worktree SAIO made, as it was made. Anything that no longer matches is refused.
#[derive(Clone)]
struct Tree {
    git_dir: PathBuf,
    /// What the worktree's `.git` file said when Git made it.
    dot_git: String,
    /// The branch it is on, `None` for a detached one.
    branch: Option<String>,
}

#[derive(Default, Clone, Copy)]
struct Opts<'a> {
    identity: Option<&'a Author>,
    /// Allows the operator's own credential helpers and ssh command.
    network: bool,
    input: Option<&'a str>,
    timeout: Option<Duration>,
    /// Runs on exactly this worktree, whatever its `.git` file says.
    tree: Option<&'a Tree>,
}

/// The operator's own settings, read from the user and system configuration.
struct Trusted {
    /// `credential.helper` and `credential.<url>.helper`, as (key, value).
    helpers: Vec<(String, String)>,
    ssh: Option<String>,
}

/// What the project's policy lets SAIO's own Git do, from `ToolPolicy`.
#[derive(Clone)]
struct Settings {
    /// The repository's hooks run, and nothing passes `--no-verify`.
    hooks: bool,
    /// The repository's signing configuration applies.
    signing: bool,
    /// The remote pushed to and asked, by name.
    remote: String,
}

impl From<&ToolPolicy> for Settings {
    fn from(policy: &ToolPolicy) -> Self {
        Self {
            hooks: policy.git_hooks,
            signing: policy.git_signing,
            remote: policy.remote.clone(),
        }
    }
}

/// Git and `gh` for the project at `root`.
#[derive(Clone)]
pub struct Git {
    root: PathBuf,
    /// `root` as `normal` makes it.
    root_key: PathBuf,
    /// An empty folder SAIO owns, used as `core.hooksPath`.
    hooks: PathBuf,
    /// Looked up instead of the `PATH` variable. Tests use it.
    path: Option<OsString>,
    /// Added to every process. Tests use it to ignore the machine's own configuration.
    env: Vec<(OsString, OsString)>,
    /// Worktrees and branches change one at a time, so two jobs never race on Git's locks.
    gate: Arc<Mutex<()>>,
    trusted: Arc<OnceLock<Trusted>>,
    /// The worktrees made and not yet removed, by `normal` path.
    trees: Arc<Mutex<HashMap<PathBuf, Tree>>>,
    /// Fixed for this handle. The defaults run no hook and sign nothing.
    settings: Settings,
}

/// The settings and variables every `git` starts with.
struct Base {
    pairs: Vec<(String, String)>,
    env: Vec<(OsString, OsString)>,
}

#[cfg(test)]
mod tests;
