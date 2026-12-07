//! The real Git and `gh` for the runner. See `docs/agents/runner.md` and
//! `docs/security.md`.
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
use super::{Author, ChangedFile, Changes, Failure, FileDiff, Merged, Repo, TreeSpec, Vcs};
use crate::model::FileChangeKind;

/// The one remote SAIO pushes to.
const REMOTE: &str = "origin";

/// Git's well-known empty tree. Attributes are read from it instead of the
/// repository, so `.gitattributes` cannot attach a filter program to a file.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Only protocols a push or a lookup needs. `ext::` and `git://` (with its
/// proxy command) are out.
const PROTOCOLS: &str = "file:https:http:ssh";

/// Commands that can reach what the repository's own configuration defines:
/// a filter, a merge driver, a credential helper.
const CHECKED: [&str; 13] = [
    "credential",
    "worktree",
    "add",
    "status",
    "merge",
    "merge-tree",
    "reset",
    "commit",
    "ls-remote",
    "push",
    "diff",
    "diff-index",
    "ls-files",
];

const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// What a start of a run waits for Git, so the caller is not held for minutes.
const INSPECT_TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: u64 = 64 * 1024;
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

// ---- Names -----------------------------------------------------------------

/// Whether `name` may be a ref component or a folder name: lowercase letters,
/// digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..` and
/// no `.lock` or `.` ending.
pub fn is_safe_name(name: &str) -> bool {
    let chars = name
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'));
    chars
        && (1..=64).contains(&name.len())
        && !name.starts_with(['-', '.'])
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
}

/// A branch name made of safe components, such as `saio/run-1/a-0`.
pub fn is_safe_branch(branch: &str) -> bool {
    !branch.is_empty() && branch.split('/').all(is_safe_name)
}

fn is_commit_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `saio/<task>-<run>`, where integration puts the run's result.
pub fn run_branch(task_id: &str, run_id: &str) -> Option<String> {
    let name = format!("{task_id}-{run_id}");
    (is_safe_name(task_id) && is_safe_name(run_id) && is_safe_name(&name))
        .then(|| format!("saio/{name}"))
}

/// The worktree folder of instance `instance` of `node`.
pub fn tree_name(node_id: &str, instance: u32) -> String {
    format!("{node_id}-{instance}")
}

/// `saio/<run>/<node>-<n>`, the branch of one agent instance.
pub fn worker_branch(run_id: &str, node_id: &str, instance: u32) -> String {
    format!("saio/{run_id}/{}", tree_name(node_id, instance))
}

/// Keeps one line of text a commit, a pull request or a person field can hold.
pub fn one_line(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

// ---- Running programs ------------------------------------------------------

struct Done {
    code: Option<i32>,
    stdout: String,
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

/// Git and `gh` for the project at `root`.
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
    gate: Mutex<()>,
    trusted: OnceLock<Trusted>,
    /// The worktrees made and not yet removed, by `normal` path.
    trees: Mutex<HashMap<PathBuf, Tree>>,
}

impl Git {
    pub fn new(root: &Path) -> Self {
        let hooks = crate::project::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("saio-empty-hooks");
        Self::with_hooks(root, hooks)
    }

    pub fn with_hooks(root: &Path, hooks: PathBuf) -> Self {
        Self {
            root: root.to_path_buf(),
            root_key: normal(root),
            hooks,
            path: None,
            env: Vec::new(),
            gate: Mutex::new(()),
            trusted: OnceLock::new(),
            trees: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn with_path(mut self, path: OsString) -> Self {
        self.path = Some(path);
        self
    }

    #[cfg(test)]
    pub fn with_env(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    /// The entries of `path` a program may be taken from or started with:
    /// absolute, and not inside the project.
    fn safe_dirs(&self, path: &OsStr) -> Vec<PathBuf> {
        process::safe_dirs(path, &self.root_key)
    }

    /// The `PATH` children start with: what the operator's PATH holds, less
    /// the entries that are relative or inside the project.
    fn clean_path(&self) -> Option<OsString> {
        process::clean_path(&std::env::var_os("PATH")?, &self.root_key)
    }

    /// `git` or `gh` on the PATH. Relative entries, and entries inside the
    /// project, are skipped: the project must not be able to supply the program.
    fn find(&self, name: &str) -> Option<PathBuf> {
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        };
        self.safe_dirs(&path)
            .into_iter()
            .map(|dir| dir.join(&file))
            .find(|candidate| process::is_program(candidate))
    }

    /// The settings that would let the repository run code, overridden. `None`
    /// when the empty hooks folder is not usable.
    fn neutral(&self) -> Option<Vec<(String, String)>> {
        // An empty folder of ours. If anything got into it, git is not run at all.
        let hooks = &self.hooks;
        let linked = fs::symlink_metadata(hooks).is_ok_and(|m| m.file_type().is_symlink());
        if linked || fs::create_dir_all(hooks).is_err() {
            return None;
        }
        if fs::read_dir(hooks).ok()?.next().is_some() {
            return None;
        }
        let fixed = [
            ("core.fsmonitor", "false"),
            ("protocol.ext.allow", "never"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("push.gpgsign", "false"),
            // Nothing is ever signed or verified, and no program may be named for it.
            ("merge.verifysignatures", "false"),
            ("gpg.program", ""),
            ("gpg.openpgp.program", ""),
            ("gpg.x509.program", ""),
            ("gpg.ssh.program", ""),
            ("gpg.ssh.defaultkeycommand", ""),
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
        ];
        let mut pairs = vec![(
            "core.hooksPath".to_owned(),
            hooks.to_string_lossy().into_owned(),
        )];
        pairs.extend(fixed.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        Some(pairs)
    }

    /// Runs `program`.
    fn exec(
        &self,
        program: &Path,
        dir: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<Done, Why> {
        let gh = program.file_stem().is_some_and(|name| name == "gh");
        let extra: &[&str] = if gh { INHERIT_GH } else { &[] };
        let mut vars = process::inherit(&[INHERIT, extra].concat(), &|name| std::env::var_os(name));
        if let Some(path) = self.clean_path() {
            vars.push(("PATH".into(), path));
        }
        vars.push(("NoDefaultCurrentDirectoryInExePath".into(), "1".into()));
        vars.extend(self.env.iter().cloned());
        vars.extend(env.iter().cloned());
        // Only the first `OUTPUT_LIMIT` bytes are kept, and what is past them is noted.
        let kept = Arc::new(Mutex::new((Vec::<u8>::new(), false)));
        let sink = kept.clone();
        let spec = Spec {
            program,
            args,
            dir,
            env: &vars,
            input,
            merge_stderr: false,
            timeout,
            drain: None,
            stop: &|| None,
        };
        let ran = process::run(&spec, move |chunk| {
            let mut state = sink.lock().unwrap_or_else(|e| e.into_inner());
            let room = (OUTPUT_LIMIT as usize).saturating_sub(state.0.len());
            let take = room.min(chunk.len());
            state.0.extend_from_slice(&chunk[..take]);
            state.1 |= take < chunk.len();
        });
        match ran.end {
            End::NotStarted => Err(Why::Spawn),
            End::Timeout | End::Stopped(_) => Err(Why::Timeout),
            End::Exit(code) => {
                // Output that never ended (a grandchild holds the pipe) is not trusted.
                let (bytes, truncated) = if ran.drained {
                    std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()))
                } else {
                    Default::default()
                };
                Ok(Done {
                    code,
                    stdout: String::from_utf8_lossy(&bytes).into_owned(),
                    truncated,
                })
            }
        }
    }

    /// The settings and variables every `git` starts with.
    fn base(&self, tree: Option<&Tree>, identity: Option<&Author>) -> Option<Base> {
        let mut env: Vec<(OsString, OsString)> = vec![
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ASKPASS".into(), "".into()),
            ("GIT_ATTR_SOURCE".into(), EMPTY_TREE.into()),
            ("GIT_ALLOW_PROTOCOL".into(), PROTOCOLS.into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
            ("GIT_MERGE_AUTOEDIT".into(), "no".into()),
        ];
        if let Some(tree) = tree {
            // Whatever the worktree's `.git` file says, this is the repository used.
            env.push(("GIT_DIR".into(), tree.git_dir.clone().into_os_string()));
        }
        if let Some(who) = identity {
            for (name, value) in [
                ("GIT_AUTHOR_NAME", &who.name),
                ("GIT_AUTHOR_EMAIL", &who.email),
                ("GIT_COMMITTER_NAME", &who.name),
                ("GIT_COMMITTER_EMAIL", &who.email),
            ] {
                env.push((name.into(), value.into()));
            }
        }
        Some(Base {
            pairs: self.neutral()?,
            env,
        })
    }

    /// `git <args>` in `dir`.
    fn try_git(&self, dir: &Path, args: &[&str], opts: Opts) -> Result<Done, Why> {
        let program = self.find("git").ok_or(Why::Missing)?;
        let mut base = self.base(opts.tree, opts.identity).ok_or(Why::Unsafe)?;
        if opts.tree.is_some() {
            base.env
                .push(("GIT_WORK_TREE".into(), dir.as_os_str().to_owned()));
        }
        let mut pairs = base.pairs.clone();
        let mut credential_keys: Vec<String> = Vec::new();
        if args
            .first()
            .is_some_and(|command| CHECKED.contains(command))
        {
            let keys = self.local_keys(&program, dir, &base.pairs, &base.env)?;
            pairs.extend(repo_pairs(&keys, &safe_driver(&program)?));
            credential_keys = keys.into_iter().filter(|k| is_helper_key(k)).collect();
        }
        let mut env = base.env;
        if opts.network {
            let trusted = self.trusted();
            // The repository's own helpers are replaced by the operator's.
            credential_keys.push("credential.helper".into());
            credential_keys.extend(trusted.helpers.iter().map(|(k, _)| k.clone()));
            // Every list is reset before any helper is added: an empty value clears the
            // helpers collected so far, scoped ones too, so a late reset would drop the
            // operator's own.
            let mut seen: Vec<String> = Vec::new();
            for key in credential_keys {
                if !seen.contains(&key) {
                    pairs.push((key.clone(), String::new()));
                    seen.push(key);
                }
            }
            pairs.extend(trusted.helpers.iter().cloned());
            let ssh = trusted.ssh.as_deref().unwrap_or("ssh");
            env.push(("GIT_SSH_COMMAND".into(), ssh.into()));
        }
        let mut all = config_args(&pairs);
        all.extend(args.iter().map(OsString::from));
        let timeout = opts.timeout.unwrap_or(if opts.network {
            NETWORK_TIMEOUT
        } else {
            LOCAL_TIMEOUT
        });
        self.exec(&program, dir, &all, &env, opts.input, timeout)
    }

    /// The configuration keys the repository itself defines: its own file, what that
    /// includes, and the worktree's. The operator's user and system files are theirs.
    fn local_keys(
        &self,
        program: &Path,
        dir: &Path,
        base: &[(String, String)],
        env: &[(OsString, OsString)],
    ) -> Result<Vec<String>, Why> {
        let mut args = config_args(base);
        args.extend(
            [
                "config",
                "--show-scope",
                "--includes",
                "--list",
                "--name-only",
            ]
            .map(OsString::from),
        );
        let done = self.exec(program, dir, &args, env, None, LOCAL_TIMEOUT)?;
        if done.truncated {
            // More settings than can be checked: do not guess which are missing.
            return Err(Why::Unsafe);
        }
        Ok(done
            .stdout
            .lines()
            .filter_map(|line| {
                let (scope, key) = line.split_once('\t')?;
                matches!(scope, "local" | "worktree").then(|| key.to_owned())
            })
            .collect())
    }

    fn git_with(
        &self,
        dir: &Path,
        args: &[&str],
        identity: Option<&Author>,
        network: bool,
    ) -> Option<Done> {
        let opts = Opts {
            identity,
            network,
            ..Opts::default()
        };
        self.try_git(dir, args, opts).ok()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Option<Done> {
        self.git_with(dir, args, None, false)
    }

    fn git_ok(&self, dir: &Path, args: &[&str]) -> bool {
        self.git(dir, args).is_some_and(|d| d.success())
    }

    /// The operator's own credential helpers (also the ones for one URL, as
    /// `gh auth setup-git` writes them) and ssh command. Asked with an explicit
    /// scope and from a folder that is not a repository, so nothing the
    /// repository says is read.
    fn trusted(&self) -> &Trusted {
        self.trusted.get_or_init(|| {
            let neutral = std::env::temp_dir();
            let mut helpers = Vec::new();
            let mut ssh = None;
            for scope in ["--system", "--global"] {
                let ask = |args: &[&str]| self.try_git(&neutral, args, Opts::default()).ok();
                let listed = ask(&[
                    "config",
                    scope,
                    "--includes",
                    "--null",
                    "--get-regexp",
                    r"^credential\..*helper$",
                ]);
                for entry in listed.iter().flat_map(|d| d.stdout.split('\0')) {
                    let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
                    if is_helper_key(key) && !value.is_empty() {
                        helpers.push((key.to_owned(), value.to_owned()));
                    }
                }
                let command = ask(&[
                    "config",
                    scope,
                    "--includes",
                    "--get-all",
                    "core.sshCommand",
                ]);
                let last = command.iter().flat_map(|d| d.stdout.lines()).last();
                ssh = last
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .or(ssh);
            }
            Trusted { helpers, ssh }
        })
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn has_branch(&self, branch: &str) -> bool {
        is_safe_branch(branch)
            && self.git_ok(
                &self.root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
    }

    fn trees_dir(&self) -> PathBuf {
        self.root.join(crate::project::DIR).join("worktrees")
    }

    /// The folder of a worktree, with the folders above it made. Refuses a link
    /// anywhere on the way, so a worktree can never land outside `.saio/worktrees`.
    fn tree_dir(&self, run_id: &str, name: &str) -> Result<PathBuf, Failure> {
        if !is_safe_name(run_id) || !is_safe_name(name) {
            return Err("worktree_failed");
        }
        if !plain_dir(&self.root.join(crate::project::DIR)) {
            return Err("worktree_failed");
        }
        let base = self.trees_dir();
        let run_dir = base.join(run_id);
        for folder in [&base, &run_dir] {
            match fs::symlink_metadata(folder) {
                Ok(meta) if is_link(&meta) || !meta.is_dir() => {
                    return Err("worktree_failed");
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(folder).map_err(|_| "worktree_failed")?;
                }
                Err(_) => return Err("worktree_failed"),
            }
        }
        Ok(run_dir.join(name))
    }

    /// `dir` is a worktree of ours: inside `.saio/worktrees`, with no `..`.
    fn check_tree(&self, dir: &Path) -> Result<(), Failure> {
        let inside = dir.starts_with(self.trees_dir())
            && !dir.components().any(|c| c == Component::ParentDir);
        let mut ancestors = dir.ancestors().take_while(|path| *path != self.root);
        if inside && ancestors.all(plain_dir) {
            Ok(())
        } else {
            Err("worktree_failed")
        }
    }

    /// Notes how a worktree was made, right after Git made it.
    fn register(&self, dir: &Path, branch: Option<&str>) -> Result<(), Failure> {
        let ask = |args: &[&str]| {
            self.git(dir, args)
                .filter(Done::success)
                .map(|d| d.stdout.trim().to_owned())
                .ok_or("worktree_failed")
        };
        let git_dir = PathBuf::from(ask(&["rev-parse", "--absolute-git-dir"])?);
        let common = PathBuf::from(ask(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ])?);
        // A linked worktree's Git folder sits in `worktrees` of the project's own.
        let parent = git_dir.parent().map(normal);
        if parent != Some(normal(&common.join("worktrees")))
            || normal(&common) != normal(&self.root.join(".git"))
        {
            return Err("worktree_failed");
        }
        let dot_git = worktree_pointer(&dir.join(".git"))?;
        let tree = Tree {
            git_dir,
            dot_git,
            branch: branch.map(str::to_owned),
        };
        self.remember_tree(dir, tree);
        Ok(())
    }

    fn remember_tree(&self, dir: &Path, tree: Tree) {
        self.trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(normal(dir), tree);
    }

    /// Restores the registration from the checkpoint without trusting a replacement `.git` file.
    fn restore_tree(&self, dir: &Path, branch: &str, dot_git: &str) -> Result<Tree, Failure> {
        self.check_tree(dir)?;
        let dot_git_path = dir.join(".git");
        if worktree_pointer(&dot_git_path)? != dot_git {
            return Err("worktree_failed");
        }
        let pointer = dot_git.strip_prefix("gitdir: ").ok_or("worktree_failed")?;
        let target = pointer_path(dir, pointer);
        let common = self.root.join(".git");
        let worktrees = common.join("worktrees");
        let git_dir = worktrees.join(target.file_name().ok_or("worktree_failed")?);
        if ![&common, &worktrees, &git_dir]
            .into_iter()
            .all(|path| plain_dir(path))
            || normal(&target) != normal(&git_dir)
            || normal(&pointer_path(
                &git_dir,
                &worktree_pointer(&git_dir.join("commondir"))?,
            )) != normal(&common)
            || normal(&pointer_path(
                &git_dir,
                &worktree_pointer(&git_dir.join("gitdir"))?,
            )) != normal(&dot_git_path)
        {
            return Err("worktree_failed");
        }
        let tree = Tree {
            git_dir,
            dot_git: dot_git.to_owned(),
            branch: Some(branch.to_owned()),
        };
        self.check_tree_identity(dir, &tree)?;
        Ok(tree)
    }

    /// The worktree at `dir` as it was made, if it still is that: the same Git
    /// folder, the same `.git` file, on the same branch. An agent can change
    /// them, and a commit must never land anywhere else.
    fn tree(&self, dir: &Path) -> Result<Tree, Failure> {
        self.check_tree(dir)?;
        let found = self
            .trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&normal(dir))
            .cloned();
        let tree = found.ok_or("worktree_failed")?;
        self.check_tree_identity(dir, &tree)?;
        Ok(tree)
    }

    fn check_tree_identity(&self, dir: &Path, tree: &Tree) -> Result<(), Failure> {
        if worktree_pointer(&dir.join(".git"))? != tree.dot_git {
            return Err("worktree_failed");
        }
        let opts = Opts {
            tree: Some(tree),
            ..Opts::default()
        };
        let head = self
            .try_git(dir, &["symbolic-ref", "-q", "HEAD"], opts)
            .map_err(|_| "worktree_failed")?;
        let on = head.success().then(|| head.stdout.trim().to_owned());
        let wanted = tree.branch.as_ref().map(|b| format!("refs/heads/{b}"));
        if on != wanted {
            return Err("worktree_failed");
        }
        Ok(())
    }

    fn in_tree(
        &self,
        dir: &Path,
        tree: &Tree,
        args: &[&str],
        identity: Option<&Author>,
    ) -> Option<Done> {
        let opts = Opts {
            identity,
            tree: Some(tree),
            ..Opts::default()
        };
        self.try_git(dir, args, opts).ok()
    }

    /// Removes a worktree and what is left of its folder. Branches stay. A link
    /// is removed as a link, and never followed.
    fn drop_tree(&self, dir: &Path) {
        if let Ok(meta) = fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                let _ = fs::remove_dir(dir).or_else(|_| fs::remove_file(dir));
            } else {
                // `remove_dir_all` does not follow links inside either.
                let _ = fs::remove_dir_all(dir);
            }
        }
        self.trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&normal(dir));
        let _ = self.git(&self.root, &["worktree", "prune"]);
    }

    /// Makes `branch` free to be reset: an earlier worktree of ours that has it
    /// checked out (the first Integration node's) is removed. The project's own
    /// worktree never is.
    fn free_branch(&self, branch: &str) -> Result<(), Failure> {
        let listed = self
            .git(&self.root, &["worktree", "list", "--porcelain"])
            .filter(|d| d.success() && !d.truncated)
            .ok_or("worktree_failed")?;
        let wanted = format!("branch refs/heads/{branch}");
        let mut at: Option<PathBuf> = None;
        for line in listed.stdout.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                at = Some(PathBuf::from(path));
            } else if line == wanted {
                let path = at.clone().ok_or("worktree_failed")?;
                if !normal(&path).starts_with(normal(&self.trees_dir())) {
                    return Err("worktree_failed");
                }
                self.drop_tree(&path);
            }
        }
        Ok(())
    }

    /// Merges `branch` into the worktree at `dir`. A conflict is aborted.
    fn merge(&self, dir: &Path, branch: &str) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let message = format!("saio: merge {branch}");
        let reference = format!("refs/heads/{branch}");
        let args = [
            "merge",
            "--no-ff",
            "--no-edit",
            "--no-verify",
            "--no-verify-signatures",
            "--no-gpg-sign",
            "--quiet",
            "-m",
            &message,
            &reference,
        ];
        let merged = self.in_tree(dir, &tree, &args, Some(&who));
        if merged.is_some_and(|d| d.success()) {
            return Ok(());
        }
        let probe = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD"];
        let conflicted = self
            .in_tree(dir, &tree, &probe, None)
            .is_some_and(|d| d.success());
        if conflicted {
            let _ = self.in_tree(dir, &tree, &["merge", "--abort"], None);
            Err("merge_conflict")
        } else {
            Err("git_failed")
        }
    }

    /// Where `origin` fetches from, or pushes to. The remote is used by its URL,
    /// and the programs it runs on the other side are named on the command line,
    /// because `remote.<name>.uploadpack`, `receivepack` and `vcs` in the repository's
    /// own configuration would run code, and cannot be overridden by a later setting.
    /// A URL that names a transport helper (`<helper>::<address>`) is refused.
    fn remote_url(&self, push: bool) -> Option<String> {
        let mut args = vec!["remote", "get-url"];
        if push {
            args.push("--push");
        }
        args.extend(["--", REMOTE]);
        let done = self
            .git(&self.root, &args)
            .filter(|d| d.success() && !d.truncated)?;
        let url = done.stdout.trim().to_owned();
        let odd = url.is_empty()
            || url.starts_with('-')
            || url.contains("::")
            || url.contains(char::is_control);
        (!odd).then_some(url)
    }

    fn program_missing(&self, name: &str) -> bool {
        self.find(name).is_none()
    }

    fn head_within(&self, timeout: Duration) -> Result<String, Why> {
        let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let opts = Opts {
            timeout: Some(timeout),
            ..Opts::default()
        };
        let done = self.try_git(&self.root, &args, opts)?;
        let head = done.stdout.trim();
        if done.success() && is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err(Why::Spawn)
        }
    }

    /// Reads may target the project checkout or an owned, revalidated worktree.
    fn changes_tree(&self, dir: &Path, base: &str) -> Result<Option<Tree>, Failure> {
        if normal(dir) == self.root_key {
            if base != "HEAD" {
                return Err("git_failed");
            }
            self.inspect()?;
            Ok(None)
        } else if is_commit_id(base) {
            self.tree(dir).map(Some)
        } else {
            Err("git_failed")
        }
    }

    fn read_git(&self, dir: &Path, tree: Option<&Tree>, args: &[&str]) -> Result<Done, Failure> {
        self.try_git(
            dir,
            args,
            Opts {
                tree,
                ..Opts::default()
            },
        )
        .map_err(Why::code)
    }

    fn untracked(&self, dir: &Path, tree: Option<&Tree>) -> Result<Done, Failure> {
        let done = self.read_git(
            dir,
            tree,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        if !done.success() {
            return Err("git_failed");
        }
        Ok(done)
    }

    fn checked_file(&self, dir: &Path, path: &str) -> Result<(), Failure> {
        if path.is_empty() || path.contains(['\\', ':']) {
            return Err("unsafe_path");
        }
        let mut at = dir.to_path_buf();
        let parts: Vec<_> = Path::new(path).components().collect();
        for (i, part) in parts.iter().enumerate() {
            let Component::Normal(name) = part else {
                return Err("unsafe_path");
            };
            if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".saio") {
                return Err("unsafe_path");
            }
            at.push(name);
            // The final symlink is diffed as a link; never traverse a directory link.
            if i + 1 < parts.len() && fs::symlink_metadata(&at).is_ok_and(|m| is_link(&m)) {
                return Err("unsafe_path");
            }
        }
        if fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return Err("unsafe_path");
        }
        Ok(())
    }

    fn new_file_diff(
        &self,
        dir: &Path,
        tree: Option<&Tree>,
        path: &str,
        stat: bool,
    ) -> Result<Done, Failure> {
        self.checked_file(dir, path)?;
        let format = if stat { "--numstat" } else { "--patch" };
        let done = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                format,
                "-z",
                "--",
                "/dev/null",
                path,
            ],
        )?;
        if !matches!(done.code, Some(0 | 1)) {
            return Err("git_failed");
        }
        Ok(done)
    }
}

/// The settings and variables every `git` starts with.
struct Base {
    pairs: Vec<(String, String)>,
    env: Vec<(OsString, OsString)>,
}

fn config_args(pairs: &[(String, String)]) -> Vec<OsString> {
    let mut args = Vec::new();
    for (key, value) in pairs {
        args.push("-c".into());
        args.push(format!("{key}={value}").into());
    }
    args
}

fn is_helper_key(key: &str) -> bool {
    key == "credential.helper" || (key.starts_with("credential.") && key.ends_with(".helper"))
}

/// What replaces the repository's own `merge.<name>.driver`: `git merge-file`,
/// the same three-way text merge Git does itself. A blank driver is not that,
/// it is a command that cannot start, and every merge would "conflict".
fn safe_driver(git: &Path) -> Result<String, Why> {
    let path = git.to_string_lossy().replace('\\', "/");
    if path.contains(['\'', '"', '%', '\n']) {
        return Err(Why::Unsafe);
    }
    Ok(format!(
        "'{path}' merge-file -L ours -L base -L theirs --marker-size=%L %A %O %B"
    ))
}

/// The settings that stop the programs a repository's own configuration names,
/// from the keys it defines: filters (blank, so nothing is run and the file is
/// kept as it is) and merge drivers (replaced by `driver`). A remote's programs are not
/// here: `remote.<name>.uploadpack` cannot be overridden by a later setting, so SAIO names
/// the remote by its URL and passes the programs itself, see `remote_url`.
fn repo_pairs(keys: &[String], driver: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for key in keys {
        let k = key.as_str();
        let value = if k.starts_with("filter.") {
            if k.ends_with(".required") {
                "false"
            } else if [".clean", ".smudge", ".process"]
                .iter()
                .any(|s| k.ends_with(s))
            {
                ""
            } else {
                continue;
            }
        } else if k.starts_with("merge.") && k.ends_with(".driver") {
            driver
        } else if k.starts_with("branch.") && k.ends_with(".mergeoptions") {
            ""
        } else {
            continue;
        };
        pairs.push((key.clone(), value.to_owned()));
    }
    pairs
}

/// `gh pr list` answers with a JSON array, empty when there is no pull request.
fn parse_pull_requests(output: &str) -> Option<bool> {
    let list: Vec<serde_json::Value> = serde_json::from_str(output.trim()).ok()?;
    Some(!list.is_empty())
}

fn pr_list_args(branch: &str) -> Vec<String> {
    [
        "pr", "list", "--head", branch, "--state", "open", "--json", "number", "--limit", "1",
    ]
    .map(String::from)
    .to_vec()
}

/// The title is one `--title=` argument, so it can never be read as an option.
/// The body goes on standard input.
fn pr_create_args(branch: &str, title: &str) -> Vec<String> {
    let title = one_line(title, 200);
    let title = if title.is_empty() {
        "SAIO run".into()
    } else {
        title
    };
    vec![
        "pr".into(),
        "create".into(),
        "--head".into(),
        branch.into(),
        format!("--title={title}"),
        "--body-file".into(),
        "-".into(),
    ]
}

impl Vcs for Git {
    fn branch_head(&self, branch: &str) -> Result<String, Failure> {
        if !is_safe_branch(branch) {
            return Err("git_failed");
        }
        let reference = format!("refs/heads/{branch}");
        let done = self.read_git(&self.root, None, &["rev-parse", "--verify", &reference])?;
        let head = done.stdout.trim();
        if done.success() && !done.truncated && is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err("git_failed")
        }
    }

    fn current_branch(&self) -> Result<Option<String>, Failure> {
        let done = self.read_git(&self.root, None, &["symbolic-ref", "--quiet", "HEAD"])?;
        match done.code {
            Some(0) if !done.truncated => done
                .stdout
                .trim()
                .strip_prefix("refs/heads/")
                .map(|branch| Some(branch.to_owned()))
                .ok_or("git_failed"),
            Some(1) => Ok(None),
            _ => Err("git_failed"),
        }
    }

    fn changes(&self, dir: &Path, base: &str) -> Result<Changes, Failure> {
        let _gate = self.lock();
        let tree = self.changes_tree(dir, base)?;
        let tree = tree.as_ref();
        let names = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-status",
                "-z",
                base,
                "--",
            ],
        )?;
        let stats = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--numstat",
                "-z",
                base,
                "--",
            ],
        )?;
        if !names.success() || !stats.success() {
            return Err("git_failed");
        }
        let mut kinds = HashMap::new();
        let mut fields = names.nul_fields();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            let kind = match status {
                "A" => FileChangeKind::Created,
                "D" => FileChangeKind::Deleted,
                _ => FileChangeKind::Modified,
            };
            kinds.insert(path, kind);
        }
        let redactor = default_redactor();
        let mut changes = Changes {
            files: Vec::new(),
            truncated: names.truncated || stats.truncated,
        };
        for stat in stats.nul_fields() {
            let mut fields = stat.splitn(3, '\t');
            let (Some(add), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(kind) = kinds.get(path) else {
                continue;
            };
            changes.files.push(ChangedFile {
                path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
                kind: *kind,
                additions: add.parse().unwrap_or(0),
                deletions: del.parse().unwrap_or(0),
            });
        }
        let untracked = self.untracked(dir, tree)?;
        changes.truncated |= untracked.truncated;
        // One Git process per untracked file runs on the supervisor thread, so only the first
        // few are counted. The rest are listed without counts and the list is marked cut.
        let mut counted = 0;
        for path in untracked.nul_fields() {
            if changes.files.iter().any(|file| file.path == path) {
                continue;
            }
            // A nested repository (`sub/`) or an odd name has no diff, but it must never
            // make the whole list fail: it is listed with no counts.
            let stat = if counted < UNTRACKED_STAT_LIMIT {
                counted += 1;
                self.new_file_diff(dir, tree, path, true).ok()
            } else {
                changes.truncated = true;
                None
            };
            if let Some(stat) = &stat {
                changes.truncated |= stat.truncated;
            }
            changes.files.push(ChangedFile {
                path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
                kind: FileChangeKind::Created,
                additions: stat
                    .and_then(|s| s.stdout.split('\t').next()?.parse().ok())
                    .unwrap_or(0),
                deletions: 0,
            });
        }
        changes.files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(changes)
    }

    fn file_diff(&self, dir: &Path, base: &str, path: &str) -> Result<FileDiff, Failure> {
        let _gate = self.lock();
        let tree = self.changes_tree(dir, base)?;
        let tree = tree.as_ref();
        self.checked_file(dir, path)?;
        if !dir.join(path).exists() {
            let object = format!("{base}:{path}");
            let kind = self.read_git(dir, tree, &["cat-file", "-t", &object])?;
            if kind.success() && kind.stdout.trim() == "tree" {
                return Err("unsafe_path");
            }
        }
        let literal = format!(":(literal){path}");
        let mut done = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--no-color",
                base,
                "--",
                &literal,
            ],
        )?;
        if !done.success() {
            return Err("git_failed");
        }
        if done.stdout.is_empty() {
            let untracked = self.read_git(
                dir,
                tree,
                &[
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    &literal,
                ],
            )?;
            if !untracked.success() || untracked.truncated {
                return Err("git_failed");
            }
            if untracked.nul_fields().any(|p| p == path) {
                done = self.new_file_diff(dir, tree, path, false)?;
            }
        }
        let redactor = default_redactor();
        Ok(FileDiff {
            path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
            text: sanitize_multiline(&redactor, &done.stdout, OUTPUT_LIMIT as usize),
            truncated: done.truncated,
        })
    }

    fn commit_message(&self, dir: &Path, author: &Author, message: &str) -> Result<bool, Failure> {
        let _gate = self.lock();
        let tree = self.tree(dir)?;
        if !self
            .in_tree(dir, &tree, &["add", "-A"], None)
            .is_some_and(|d| d.success())
        {
            return Err("commit_failed");
        }
        let staged = self.in_tree(
            dir,
            &tree,
            &[
                "diff-index",
                "--no-ext-diff",
                "--no-textconv",
                "--cached",
                "--quiet",
                "HEAD",
                "--",
            ],
            None,
        );
        match staged.and_then(|d| d.code) {
            Some(0) => return Ok(false),
            Some(1) => {}
            _ => return Err("commit_failed"),
        }
        let message = sanitize_multiline(&default_redactor(), message, 4000);
        let opts = Opts {
            tree: Some(&tree),
            identity: Some(author),
            input: Some(&message),
            ..Opts::default()
        };
        let done = self
            .try_git(
                dir,
                &[
                    "commit",
                    "--no-verify",
                    "--no-gpg-sign",
                    "--quiet",
                    "-F",
                    "-",
                ],
                opts,
            )
            .map_err(|_| "commit_failed")?;
        if done.success() {
            Ok(true)
        } else {
            Err("commit_failed")
        }
    }

    fn merge_into_base(
        &self,
        dir: &Path,
        branch: &str,
        base_branch: &str,
    ) -> Result<Merged, Failure> {
        if !is_safe_branch(branch) || !is_safe_branch(base_branch) {
            return Err("merge_base_moved");
        }
        let _gate = self.lock();
        let tree = self.tree(dir)?;
        if tree.branch.as_deref() != Some(branch) {
            return Err("worktree_failed");
        }
        if self.current_branch()?.as_deref() != Some(base_branch) {
            return Err("merge_base_moved");
        }
        let git_dir = self.read_git(&self.root, None, &["rev-parse", "--absolute-git-dir"])?;
        if !git_dir.success() || git_dir.truncated {
            return Err("git_failed");
        }
        let git_dir = PathBuf::from(git_dir.stdout.trim());
        if ["MERGE_HEAD", "rebase-merge", "rebase-apply"]
            .iter()
            .any(|name| fs::symlink_metadata(git_dir.join(name)).is_ok())
        {
            return Err("merge_base_moved");
        }
        let status = self.read_git(
            &self.root,
            None,
            &["status", "--porcelain", "--untracked-files=all"],
        )?;
        if !status.success() {
            return Err("git_failed");
        }
        if status.truncated || !status.stdout.is_empty() {
            return Err("merge_base_dirty");
        }
        let reference = format!("refs/heads/{branch}");
        let ancestor = self.read_git(
            &self.root,
            None,
            &["merge-base", "--is-ancestor", &reference, "HEAD"],
        )?;
        match ancestor.code {
            Some(0) => return Ok(Merged::UpToDate),
            Some(1) => {}
            _ => return Err("git_failed"),
        }
        // Detect conflicts without rewriting clean checkout bytes (including line endings).
        let preview = self.read_git(
            &self.root,
            None,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                "HEAD",
                &reference,
            ],
        )?;
        match preview.code {
            Some(0) => {}
            Some(1) => return Err("merge_conflict"),
            _ => return Err("git_failed"),
        }
        // The checkout is clean, so a file the merge adds that already exists there is an
        // ignored one, and Git would overwrite it without a word (`--no-overwrite-ignore`
        // is not honoured by the ort strategy). Refuse before touching anything.
        let result = preview.stdout.lines().next().unwrap_or_default().trim();
        if result.is_empty() || result.starts_with('-') || preview.truncated {
            return Err("git_failed");
        }
        let added = self.read_git(
            &self.root,
            None,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "--diff-filter=A",
                "-z",
                "HEAD",
                result,
                "--",
            ],
        )?;
        if !added.success() || added.truncated {
            return Err("git_failed");
        }
        if added
            .stdout
            .split('\0')
            .filter(|p| !p.is_empty())
            .any(|p| fs::symlink_metadata(self.root.join(p)).is_ok())
        {
            return Err("merge_base_dirty");
        }
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let message = format!("saio: merge {branch}");
        let merged = self.git_with(
            &self.root,
            &[
                "merge",
                "--no-ff",
                "--no-edit",
                "--no-overwrite-ignore",
                "--strategy=ort",
                "--no-verify",
                "--no-verify-signatures",
                "--no-gpg-sign",
                "--quiet",
                "-m",
                &message,
                &reference,
            ],
            Some(&who),
            false,
        );
        if merged.is_some_and(|d| d.success()) {
            return Ok(Merged::Done { head: self.head()? });
        }
        if self.git_ok(
            &self.root,
            &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"],
        ) {
            if !self.git_ok(&self.root, &["merge", "--abort"]) {
                return Err("git_failed");
            }
            return Err("merge_conflict");
        }
        Err("git_failed")
    }

    fn inspect(&self) -> Result<Repo, Failure> {
        if self.program_missing("git") {
            return Err("git_missing");
        }
        let opts = Opts {
            timeout: Some(INSPECT_TIMEOUT),
            ..Opts::default()
        };
        let ask = |args: &[&str]| self.try_git(&self.root, args, opts).map_err(Why::code);
        let inside = ask(&["rev-parse", "--is-inside-work-tree", "--show-prefix"])?;
        let mut lines = inside.stdout.lines();
        // The project folder itself is the top of the repository.
        let top = inside.success()
            && lines.next() == Some("true")
            && lines.next().is_none_or(str::is_empty);
        if !top {
            return Err("not_a_git_repo");
        }
        let head = self.head_within(INSPECT_TIMEOUT).map_err(|why| match why {
            Why::Spawn => "not_a_git_repo",
            other => other.code(),
        })?;
        let status = ask(&["status", "--porcelain"])?;
        if !status.success() {
            return Err("not_a_git_repo");
        }
        Ok(Repo {
            head,
            dirty: !status.stdout.trim().is_empty(),
        })
    }

    fn gh_available(&self) -> bool {
        self.find("gh").is_some()
    }

    fn head(&self) -> Result<String, Failure> {
        self.head_within(LOCAL_TIMEOUT).map_err(|_| "git_failed")
    }

    fn worktree(&self, spec: &TreeSpec) -> Result<PathBuf, Failure> {
        let named = spec.branch.iter().chain(&spec.start).chain(&spec.merge);
        if !named.into_iter().all(|b| is_safe_branch(b)) || !is_commit_id(&spec.base) {
            return Err("worktree_failed");
        }
        let dir = {
            // One at a time, folders included: two instances make the run's folder together.
            let _gate = self.lock();
            let dir = self.tree_dir(&spec.run_id, &spec.name)?;
            // A tree of an earlier attempt is replaced, so a retry starts fresh.
            if fs::symlink_metadata(&dir).is_ok() {
                self.drop_tree(&dir);
            }
            let _ = self.git(&self.root, &["worktree", "prune"]);
            if let Some(branch) = &spec.branch {
                self.free_branch(branch)?;
            }
            let start = match &spec.start {
                Some(branch) if self.has_branch(branch) => format!("refs/heads/{branch}"),
                _ => spec.base.clone(),
            };
            let path = dir.to_string_lossy();
            let mut args = vec!["worktree", "add", "--quiet"];
            match &spec.branch {
                Some(branch) => args.extend(["-B", branch]),
                None => args.push("--detach"),
            }
            args.extend(["--", &path, &start]);
            if !self.git_ok(&self.root, &args) {
                return Err("worktree_failed");
            }
            self.register(&dir, spec.branch.as_deref())?;
            dir
        };
        for branch in &spec.merge {
            if self.has_branch(branch) {
                self.merge(&dir, branch)?;
            }
        }
        Ok(dir)
    }

    fn checkpoint_worktree(&self, dir: &Path) -> Result<String, Failure> {
        let _gate = self.lock();
        Ok(self.tree(dir)?.dot_git)
    }

    fn resume_worktree(
        &self,
        spec: &TreeSpec,
        checkpoint: Option<&str>,
    ) -> Result<PathBuf, Failure> {
        let branch = spec.branch.as_deref().ok_or("worktree_failed")?;
        if !is_safe_branch(branch)
            || branch != format!("saio/{}/{}", spec.run_id, spec.name)
            || !spec.merge.is_empty()
        {
            return Err("worktree_failed");
        }
        let _gate = self.lock();
        let dir = self.tree_dir(&spec.run_id, &spec.name)?;
        if !self.has_branch(branch) {
            return Err("worktree_failed");
        }
        match fs::symlink_metadata(&dir) {
            Ok(_) => {
                if let Some(checkpoint) = checkpoint {
                    let tree = self.restore_tree(&dir, branch, checkpoint)?;
                    self.remember_tree(&dir, tree);
                    return Ok(dir);
                }
                // A legacy question has no checkpoint. Require Git's reciprocal
                // registration before replacing its checkout.
                self.check_tree(&dir)?;
                let pointer = worktree_pointer(&dir.join(".git"))?;
                self.restore_tree(&dir, branch, &pointer)?;
                self.drop_tree(&dir);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("worktree_failed"),
        }
        let _ = self.git(&self.root, &["worktree", "prune"]);
        let path = dir.to_str().ok_or("worktree_failed")?;
        let args = ["worktree", "add", "--quiet", "--", path, branch];
        if !self.git_ok(&self.root, &args) {
            return Err("worktree_failed");
        }
        self.register(&dir, Some(branch))?;
        self.tree(&dir)?;
        Ok(dir)
    }

    fn resume_existing_worktree(
        &self,
        spec: &TreeSpec,
        checkpoint: &str,
    ) -> Result<PathBuf, Failure> {
        let branch = spec.branch.as_deref().ok_or("worktree_failed")?;
        if !is_safe_branch(branch)
            || branch != format!("saio/{}/{}", spec.run_id, spec.name)
            || !spec.merge.is_empty()
        {
            return Err("worktree_failed");
        }
        let _gate = self.lock();
        let dir = self.tree_dir(&spec.run_id, &spec.name)?;
        if !self.has_branch(branch) {
            return Err("worktree_failed");
        }
        let tree = self.restore_tree(&dir, branch, checkpoint)?;
        self.remember_tree(&dir, tree);
        Ok(dir)
    }

    fn commit(&self, dir: &Path, author: &Author, message: &str) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        let run = |args: &[&str], who: Option<&Author>| self.in_tree(dir, &tree, args, who);
        if !run(&["add", "-A"], None).is_some_and(|d| d.success()) {
            return Err("commit_failed");
        }
        // Exit 1 means something is staged. Plumbing never runs an external diff.
        let staged = run(&["diff-index", "--cached", "--quiet", "HEAD", "--"], None);
        match staged.and_then(|d| d.code) {
            Some(0) => return Ok(()),
            Some(1) => {}
            _ => return Err("commit_failed"),
        }
        let message = one_line(message, 200);
        let args = [
            "commit",
            "--no-verify",
            "--no-gpg-sign",
            "--quiet",
            "-m",
            &message,
        ];
        match run(&args, Some(author)) {
            Some(done) if done.success() => Ok(()),
            _ => Err("commit_failed"),
        }
    }

    fn discard(&self, dir: &Path) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        let reset = self.in_tree(dir, &tree, &["reset", "--hard", "--quiet", "HEAD"], None);
        let clean = self.in_tree(dir, &tree, &["clean", "-ffdxq"], None);
        if reset.is_some_and(|d| d.success()) && clean.is_some_and(|d| d.success()) {
            Ok(())
        } else {
            Err("git_failed")
        }
    }

    fn remote_has(&self, branch: &str) -> Result<bool, Failure> {
        if !is_safe_branch(branch) {
            return Err("remote_failed");
        }
        let local = self
            .git(
                &self.root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}^{{commit}}"),
                ],
            )
            .filter(Done::success)
            .ok_or("remote_failed")?;
        let reference = format!("refs/heads/{branch}");
        let url = self.remote_url(false).ok_or("remote_failed")?;
        let args = [
            "ls-remote",
            "--exit-code",
            "--heads",
            "--upload-pack=git-upload-pack",
            "--",
            &url,
            &reference,
        ];
        let done = self
            .git_with(&self.root, &args, None, true)
            .ok_or("remote_failed")?;
        match done.code {
            // Exit 2: reachable, and no such branch.
            Some(2) => Ok(false),
            Some(0) if !done.truncated => {
                // The pattern also matches longer names that end the same way, so
                // only a line for exactly this ref counts.
                let local = local.stdout.trim();
                Ok(done.stdout.lines().any(|line| {
                    line.split_once(['\t', ' '])
                        .is_some_and(|(sha, name)| sha == local && name.trim() == reference)
                }))
            }
            _ => Err("remote_failed"),
        }
    }

    fn push(&self, branch: &str) -> Result<(), Failure> {
        if !is_safe_branch(branch) || !self.has_branch(branch) {
            return Err("push_failed");
        }
        // Never forced: a remote branch that moved on is refused, not overwritten.
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let url = self.remote_url(true).ok_or("push_failed")?;
        let args = [
            "push",
            "--no-verify",
            "--no-signed",
            "--receive-pack=git-receive-pack",
            "--no-recurse-submodules",
            "--",
            &url,
            &refspec,
        ];
        match self.git_with(&self.root, &args, None, true) {
            Some(done) if done.success() => Ok(()),
            _ => Err("push_failed"),
        }
    }

    fn pull_request_exists(&self, branch: &str) -> Result<bool, Failure> {
        if !is_safe_branch(branch) {
            return Err("pr_failed");
        }
        let done = self
            .gh(&pr_list_args(branch), None)
            .filter(Done::success)
            .ok_or("pr_failed")?;
        parse_pull_requests(&done.stdout).ok_or("pr_failed")
    }

    fn open_pull_request(&self, branch: &str, title: &str, body: &str) -> Result<(), Failure> {
        if !is_safe_branch(branch) {
            return Err("pr_failed");
        }
        match self.gh(&pr_create_args(branch, title), Some(body)) {
            Some(done) if done.success() => Ok(()),
            _ => Err("pr_failed"),
        }
    }

    fn remove_worktrees(&self, run_id: &str, current: &dyn Fn() -> bool) -> bool {
        self.remove_worktrees_except(run_id, &[], current)
    }

    fn delete_branch(&self, branch: &str) -> Result<(), Failure> {
        if !is_safe_branch(branch) {
            return Err("git_failed");
        }
        let _gate = self.lock();
        if !self.has_branch(branch) {
            return Ok(());
        }
        // `-d`, never `-D`: a branch with work on it that is not merged stays.
        if self.git_ok(&self.root, &["branch", "-d", "--", branch]) {
            Ok(())
        } else {
            Err("git_failed")
        }
    }

    fn remove_worktrees_except(
        &self,
        run_id: &str,
        keep: &[String],
        current: &dyn Fn() -> bool,
    ) -> bool {
        if !is_safe_name(run_id) {
            return true;
        }
        let run_dir = self.trees_dir().join(run_id);
        let _gate = self.lock();
        // Evaluated under the lock that making a worktree also takes, so a run that
        // started again since cannot have its new worktrees removed.
        if !current() {
            return true;
        }
        // Never through a link: not the worktrees folder, not the run's.
        if ![
            self.root.join(crate::project::DIR),
            self.trees_dir(),
            run_dir.clone(),
        ]
        .iter()
        .all(|folder| plain_dir(folder))
        {
            return true;
        }
        let retained = |name: &OsStr| keep.iter().any(|n| OsStr::new(n) == name);
        if let Ok(entries) = fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                if !retained(&entry.file_name()) {
                    self.drop_tree(&entry.path());
                }
            }
        }
        // Only an empty folder goes. What a stuck process holds is left for next time.
        let _ = fs::remove_dir(&run_dir);
        let _ = self.git(&self.root, &["worktree", "prune"]);
        match fs::read_dir(&run_dir) {
            Ok(mut entries) => entries.all(|entry| entry.is_ok_and(|e| retained(&e.file_name()))),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }
}

impl Git {
    /// `gh <args>` from the project folder, with the same Git overrides in the
    /// environment for the `git` that `gh` starts.
    fn gh(&self, args: &[String], input: Option<&str>) -> Option<Done> {
        let program = self.find("gh")?;
        let git = self.find("git")?;
        let base = self.base(None, None)?;
        let mut pairs = base.pairs.clone();
        let keys = self
            .local_keys(&git, &self.root, &base.pairs, &base.env)
            .ok()?;
        pairs.extend(repo_pairs(&keys, &safe_driver(&git).ok()?));
        let mut env = base.env;
        env.push(("GH_PROMPT_DISABLED".into(), "1".into()));
        env.push(("GH_NO_UPDATE_NOTIFIER".into(), "1".into()));
        env.push(("GIT_CONFIG_COUNT".into(), pairs.len().to_string().into()));
        for (i, (key, value)) in pairs.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}").into(), key.into()));
            env.push((format!("GIT_CONFIG_VALUE_{i}").into(), value.into()));
        }
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        self.exec(&program, &self.root, &args, &env, input, NETWORK_TIMEOUT)
            .ok()
    }
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
