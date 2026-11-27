//! The real Git and `gh` for the runner. See `docs/agents/runner.md` and
//! `docs/security.md`.
//!
//! The project folder and its Git configuration are untrusted: a repository can
//! carry hooks and settings that run programs. So `git` and `gh` are found only
//! on the PATH, run as direct executables (no shell), start with an environment
//! allowlist and have the settings that run code overridden. Everything that
//! becomes a ref or a path is checked first, and text such as a task title is
//! only ever passed as one argument or on standard input.

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::{Author, Failure, Repo, TreeSpec, Vcs};
use crate::providers::kill_tree;

/// The one remote SAIO pushes to.
const REMOTE: &str = "origin";

/// Git's well-known empty tree. Attributes are read from it instead of the
/// repository, so `.gitattributes` cannot attach a filter program to a file.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Only protocols a push or a lookup needs. `ext::` and `git://` (with its
/// proxy command) are out.
const PROTOCOLS: &str = "file:https:http:ssh";

/// Commands that can run a filter or a merge driver.
const USES_DRIVERS: [&str; 6] = ["worktree", "add", "status", "merge", "reset", "commit"];

/// The configuration keys that name such a program.
const DRIVER_KEYS: &str = r"^(filter|merge)[.].+[.](clean|smudge|process|required|driver)$";

const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
const OUTPUT_LIMIT: u64 = 64 * 1024;

/// The only variables a `git` or `gh` process inherits. Home folders let them
/// find the operator's own configuration and sign-in.
const INHERIT: [&str; 19] = [
    "PATH",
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
    "SSH_AUTH_SOCK",
    "LANG",
];

/// What `gh` additionally needs to find its own sign-in.
const INHERIT_GH: [&str; 6] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_CONFIG_DIR",
];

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
}

impl Done {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Git and `gh` for the project at `root`.
pub struct Git {
    root: PathBuf,
    /// An empty folder SAIO owns, used as `core.hooksPath`.
    hooks: PathBuf,
    /// Looked up instead of the `PATH` variable. Tests use it.
    path: Option<OsString>,
    /// Added to every process. Tests use it to ignore the machine's own configuration.
    env: Vec<(OsString, OsString)>,
    /// Worktrees and branches change one at a time, so two jobs never race on Git's locks.
    gate: Mutex<()>,
    /// The operator's own `credential.helper` values and ssh command, read from
    /// the user and system configuration and never from the repository.
    trusted: OnceLock<(Vec<String>, Option<String>)>,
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
            hooks,
            path: None,
            env: Vec::new(),
            gate: Mutex::new(()),
            trusted: OnceLock::new(),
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

    /// `git` or `gh` on the PATH. Relative entries, and entries inside the
    /// project, are skipped: the project must not be able to supply the program.
    fn find(&self, name: &str) -> Option<PathBuf> {
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        };
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute() && !dir.starts_with(&self.root))
            .map(|dir| dir.join(&file))
            .find(|candidate| is_program(candidate))
    }

    /// The settings that would let the repository run code, overridden.
    fn neutral(&self) -> Option<Vec<(&'static str, String)>> {
        // An empty folder of ours. If anything got into it, git is not run at all.
        let hooks = &self.hooks;
        let linked = fs::symlink_metadata(hooks).is_ok_and(|m| m.file_type().is_symlink());
        if linked || fs::create_dir_all(hooks).is_err() {
            return None;
        }
        if fs::read_dir(hooks).ok()?.next().is_some() {
            return None;
        }
        Some(vec![
            ("core.hooksPath", hooks.to_string_lossy().into_owned()),
            ("core.fsmonitor", "false".into()),
            ("protocol.ext.allow", "never".into()),
            ("commit.gpgsign", "false".into()),
            ("tag.gpgsign", "false".into()),
            ("gc.auto", "0".into()),
            ("maintenance.auto", "false".into()),
        ])
    }

    /// Runs `program`. `None` when it could not start or did not finish in time.
    fn exec(
        &self,
        program: &Path,
        dir: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        input: Option<&str>,
        timeout: Duration,
    ) -> Option<Done> {
        let mut process = Command::new(program);
        process.args(args).current_dir(dir).env_clear();
        let gh = program.file_stem().is_some_and(|name| name == "gh");
        let extra: &[&str] = if gh { &INHERIT_GH } else { &[] };
        for name in INHERIT.iter().chain(extra) {
            if let Some(value) = std::env::var_os(name) {
                process.env(name, value);
            }
        }
        process.env("NoDefaultCurrentDirectoryInExePath", "1");
        process.envs(self.env.iter().map(|(k, v)| (k, v)));
        process.envs(env.iter().map(|(k, v)| (k, v)));
        process
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = process.spawn().ok()?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            let text = text.to_owned();
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        }
        // Read on a thread, so a grandchild that keeps the pipe open cannot stall us.
        let (sender, output) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let mut stdout = stdout;
                let _ = (&mut stdout).take(OUTPUT_LIMIT).read_to_end(&mut bytes);
                let _ = std::io::copy(&mut stdout, &mut std::io::sink());
                let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
            });
        }
        let deadline = Instant::now() + timeout;
        let exit = loop {
            match child.try_wait() {
                Ok(Some(exit)) => break exit,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    kill_tree(&mut child);
                    return None;
                }
            }
        };
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(500));
        Some(Done {
            code: exit.code(),
            stdout: output.recv_timeout(wait).unwrap_or_default(),
        })
    }

    /// `git <args>` in `dir`. `identity` sets who commits, `network` allows
    /// the operator's own credential helpers and ssh command.
    fn git_with(
        &self,
        dir: &Path,
        args: &[&str],
        identity: Option<&Author>,
        network: bool,
    ) -> Option<Done> {
        let program = self.find("git")?;
        let mut all: Vec<OsString> = Vec::new();
        for (key, value) in self.neutral()? {
            all.push("-c".into());
            all.push(format!("{key}={value}").into());
        }
        let mut env: Vec<(OsString, OsString)> = vec![
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ASKPASS".into(), "".into()),
            ("GIT_ATTR_SOURCE".into(), EMPTY_TREE.into()),
            ("GIT_ALLOW_PROTOCOL".into(), PROTOCOLS.into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
            ("GIT_MERGE_AUTOEDIT".into(), "no".into()),
        ];
        if network {
            let (helpers, ssh) = self.trusted();
            // The repository's own helper is replaced by the operator's.
            all.push("-c".into());
            all.push("credential.helper=".into());
            for helper in helpers {
                all.push("-c".into());
                all.push(format!("credential.helper={helper}").into());
            }
            let ssh = ssh.as_deref().unwrap_or("ssh");
            env.push(("GIT_SSH_COMMAND".into(), ssh.into()));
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
        if args
            .first()
            .is_some_and(|command| USES_DRIVERS.contains(command))
        {
            let found = self.driver_overrides(&program, dir, &all, &env);
            all.extend(found);
        }
        all.extend(args.iter().map(OsString::from));
        let timeout = if network {
            NETWORK_TIMEOUT
        } else {
            LOCAL_TIMEOUT
        };
        self.exec(&program, dir, &all, &env, None, timeout)
    }

    /// `-c` options that blank the filter and merge drivers the repository's own
    /// configuration defines, so an `info/attributes` file cannot run them either. An
    /// empty command means no filter and the built-in merge; a filter that is
    /// `required` would fail the command, so that is turned off.
    fn driver_overrides(
        &self,
        program: &Path,
        dir: &Path,
        base: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Vec<OsString> {
        let mut args = base.to_vec();
        args.extend(
            [
                "config",
                "--local",
                "--includes",
                "--name-only",
                "--get-regexp",
                DRIVER_KEYS,
            ]
            .map(OsString::from),
        );
        let Some(found) = self.exec(program, dir, &args, env, None, LOCAL_TIMEOUT) else {
            return Vec::new();
        };
        let mut overrides = Vec::new();
        for key in found.stdout.lines().filter(|key| !key.contains(['=', ' '])) {
            let value = if key.ends_with(".required") {
                "false"
            } else {
                ""
            };
            overrides.push("-c".into());
            overrides.push(format!("{key}={value}").into());
        }
        overrides
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Option<Done> {
        self.git_with(dir, args, None, false)
    }

    fn git_ok(&self, dir: &Path, args: &[&str]) -> bool {
        self.git(dir, args).is_some_and(|d| d.success())
    }

    /// `credential.helper` and `core.sshCommand` from the user and system
    /// configuration. Asked with an explicit scope, so no repository is read.
    fn trusted(&self) -> (Vec<String>, Option<String>) {
        self.trusted
            .get_or_init(|| {
                let ask = |key: &str| -> Vec<String> {
                    let mut found = Vec::new();
                    for scope in ["--system", "--global"] {
                        let args = ["config", scope, "--get-all", key];
                        if let Some(done) = self.git(&std::env::temp_dir(), &args) {
                            found.extend(done.stdout.lines().map(str::to_owned));
                        }
                    }
                    found.retain(|line| !line.is_empty());
                    found
                };
                (ask("credential.helper"), ask("core.sshCommand").pop())
            })
            .clone()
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
        let base = self.trees_dir();
        let run_dir = base.join(run_id);
        for folder in [&base, &run_dir] {
            match fs::symlink_metadata(folder) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err("worktree_failed");
                }
                Ok(_) => {}
                Err(_) => fs::create_dir(folder).map_err(|_| "worktree_failed")?,
            }
        }
        Ok(run_dir.join(name))
    }

    /// `dir` is a worktree of ours: inside `.saio/worktrees`, with no `..`.
    fn check_tree(&self, dir: &Path) -> Result<(), Failure> {
        let inside = dir.starts_with(self.trees_dir())
            && !dir.components().any(|c| c == Component::ParentDir);
        if inside {
            Ok(())
        } else {
            Err("worktree_failed")
        }
    }

    /// Removes a worktree and what is left of its folder. Branches stay.
    fn drop_tree(&self, dir: &Path) {
        let path = dir.to_string_lossy();
        let _ = self.git(
            &self.root,
            &["worktree", "remove", "--force", "--force", "--", &path],
        );
        if fs::symlink_metadata(dir).is_ok() {
            let _ = fs::remove_dir_all(dir);
        }
        let _ = self.git(&self.root, &["worktree", "prune"]);
    }

    /// Merges `branch` into the worktree at `dir`. A conflict is aborted.
    fn merge(&self, dir: &Path, branch: &str) -> Result<(), Failure> {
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
            "--quiet",
            "-m",
            &message,
            &reference,
        ];
        if self
            .git_with(dir, &args, Some(&who), false)
            .is_some_and(|d| d.success())
        {
            return Ok(());
        }
        let conflicted = self.git_ok(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]);
        if conflicted {
            let _ = self.git(dir, &["merge", "--abort"]);
            Err("merge_conflict")
        } else {
            Err("git_failed")
        }
    }

    fn program_missing(&self, name: &str) -> bool {
        self.find(name).is_none()
    }
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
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
    fn inspect(&self) -> Result<Repo, Failure> {
        if self.program_missing("git") {
            return Err("git_missing");
        }
        let inside = self
            .git(
                &self.root,
                &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
            )
            .ok_or("git_missing")?;
        let mut lines = inside.stdout.lines();
        // The project folder itself is the top of the repository.
        let top = inside.success()
            && lines.next() == Some("true")
            && lines.next().is_none_or(str::is_empty);
        if !top {
            return Err("not_a_git_repo");
        }
        let head = self.head().map_err(|_| "not_a_git_repo")?;
        let status = self
            .git(&self.root, &["status", "--porcelain"])
            .filter(Done::success)
            .ok_or("not_a_git_repo")?;
        Ok(Repo {
            head,
            dirty: !status.stdout.trim().is_empty(),
        })
    }

    fn gh_available(&self) -> bool {
        self.find("gh").is_some()
    }

    fn head(&self) -> Result<String, Failure> {
        let done = self
            .git(
                &self.root,
                &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
            )
            .filter(Done::success)
            .ok_or("git_failed")?;
        let head = done.stdout.trim();
        if is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err("git_failed")
        }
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
            dir
        };
        for branch in &spec.merge {
            if self.has_branch(branch) {
                self.merge(&dir, branch)?;
            }
        }
        Ok(dir)
    }

    fn commit(&self, dir: &Path, author: &Author, message: &str) -> Result<(), Failure> {
        self.check_tree(dir)?;
        if !self.git_ok(dir, &["add", "-A"]) {
            return Err("commit_failed");
        }
        // Exit 1 means something is staged. Plumbing never runs an external diff.
        let staged = self.git(dir, &["diff-index", "--cached", "--quiet", "HEAD", "--"]);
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
        match self.git_with(dir, &args, Some(author), false) {
            Some(done) if done.success() => Ok(()),
            _ => Err("commit_failed"),
        }
    }

    fn discard(&self, dir: &Path) -> Result<(), Failure> {
        self.check_tree(dir)?;
        let reset = self.git_ok(dir, &["reset", "--hard", "--quiet", "HEAD"]);
        let clean = self.git_ok(dir, &["clean", "-ffdxq"]);
        if reset && clean {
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
        let args = [
            "ls-remote",
            "--exit-code",
            "--heads",
            "--",
            REMOTE,
            &reference,
        ];
        let done = self
            .git_with(&self.root, &args, None, true)
            .ok_or("remote_failed")?;
        match done.code {
            // Exit 2: reachable, and no such branch.
            Some(2) => Ok(false),
            Some(0) => {
                let remote = done.stdout.split_whitespace().next();
                Ok(remote == Some(local.stdout.trim()))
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
        let args = [
            "push",
            "--no-verify",
            "--no-recurse-submodules",
            "--",
            REMOTE,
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

    fn remove_worktrees(&self, run_id: &str) -> bool {
        if !is_safe_name(run_id) {
            return true;
        }
        let run_dir = self.trees_dir().join(run_id);
        if fs::symlink_metadata(self.trees_dir()).is_ok_and(|m| m.file_type().is_symlink()) {
            return true; // a link there is not ours to follow
        }
        let _gate = self.lock();
        if let Ok(entries) = fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                self.drop_tree(&entry.path());
            }
        }
        // Only an empty folder goes. What a stuck process holds is left for next time.
        let _ = fs::remove_dir(&run_dir);
        let _ = self.git(&self.root, &["worktree", "prune"]);
        fs::symlink_metadata(&run_dir).is_err()
    }
}

impl Git {
    /// `gh <args>` from the project folder, with the same Git overrides in the
    /// environment for the `git` that `gh` starts.
    fn gh(&self, args: &[String], input: Option<&str>) -> Option<Done> {
        let program = self.find("gh")?;
        let neutral = self.neutral()?;
        let mut env: Vec<(OsString, OsString)> = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ASKPASS".into(), "".into()),
            ("GIT_ATTR_SOURCE".into(), EMPTY_TREE.into()),
            ("GIT_ALLOW_PROTOCOL".into(), PROTOCOLS.into()),
            ("GIT_CONFIG_COUNT".into(), neutral.len().to_string().into()),
        ];
        for (i, (key, value)) in neutral.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}").into(), key.into()));
            env.push((format!("GIT_CONFIG_VALUE_{i}").into(), value.into()));
        }
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        self.exec(&program, &self.root, &args, &env, input, NETWORK_TIMEOUT)
    }
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
