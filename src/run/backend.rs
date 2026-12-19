//! The real backend: the Claude Code and Codex clients, the test commands, and
//! Git. See `docs/agents/runner.md` and `docs/security.md`.
//!
//! The project folder, the task text and what an agent prints are untrusted.
//! A client is found only on the PATH, started directly with an environment
//! allowlist, in the agent's worktree, and the prompt goes on its standard input.
//! What it prints is redacted before it is written down.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::agent::{self, Client, Paths, Stream};
use super::engine::is_denied;
use super::git::{Git, is_safe_name, one_line};
use super::process::{self, End, Program, Spec, normal};
use super::recovery_profile;
use super::redact::{Redactor, Scrub};
use super::report::{CommandResult, MAX_REPORT_BYTES, TestReport};
use super::session::{InteractiveSession, SessionEvent, SessionOpen};
use super::session_wire::Launch;
use super::sessions::{NativeLaunch, Sessions};
use super::{AgentFailure, AgentJob, AgentResult, Backend, Failure, TestJob, TestResult, Vcs};
use super::{session_antigravity, session_claude, session_codex};
use crate::model::{AgentProfile, InstanceStatus, Run, RunStatus};

/// What a client or a test command inherits from SAIO, and nothing else:
/// the system and temporary folders, the home and `XDG_*` variables a program
/// uses to find its own configuration and sign-in, the locale, the proxy and
/// certificate variables. No `GIT_*` variable, no token and no provider key.
const INHERIT: &[&str] = &[
    "SystemRoot",
    "windir",
    "SystemDrive",
    "ComSpec",
    "PATHEXT",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "ProgramData",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "USERNAME",
    "USERDOMAIN",
    "USER",
    "LOGNAME",
    "SHELL",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// Where a client keeps its own sign-in and settings, and where Claude Code
/// finds a Git Bash on Windows.
/// What only a client gets: the session bus and the runtime folder, where a keyring holds its
/// sign-in. A test command has no use for either.
const INHERIT_CLIENT: &[&str] = &["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"];

const INHERIT_CLAUDE: &[&str] = &["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_GIT_BASH_PATH"];
const INHERIT_CODEX: &[&str] = &["CODEX_HOME"];
/// Antigravity signs in from the system keyring; these name an enterprise sign-in.
const INHERIT_ANTIGRAVITY: &[&str] = &[
    "AGY_ADC_AUTH",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
];
/// What a client whose profile may push also gets: the SSH agent, and where `gh` finds its
/// host and settings. Never a token.
const INHERIT_PUSH: &[&str] = &["SSH_AUTH_SOCK", "GH_HOST", "GH_CONFIG_DIR"];

/// The most of a test command's output kept, and the longest command text in a report.
const EXCERPT: usize = 4096;
const COMMAND_TEXT: usize = 200;
/// How long a client that ended is given to flush what it printed: long enough for a slow
/// machine to read a lot of output, short enough that a process it left holding the pipe
/// does not hold the run.
const DRAIN: Duration = Duration::from_secs(10);

/// The clients, the test commands and Git for the project at `root`.
pub struct RealBackend {
    root: PathBuf,
    /// `root` as `normal` makes it.
    root_key: PathBuf,
    git: Git,
    sessions: Arc<Sessions>,
    /// Looked up instead of the `PATH` variable. Tests use it.
    path: Option<OsString>,
    #[cfg(test)]
    recovery_home: Option<PathBuf>,
}

impl RealBackend {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            root_key: normal(root),
            git: Git::new(root),
            sessions: Arc::new(Sessions::new(root)),
            path: None,
            #[cfg(test)]
            recovery_home: None,
        }
    }

    #[cfg(test)]
    fn with_git(mut self, git: Git) -> Self {
        self.git = git;
        self
    }

    #[cfg(test)]
    fn with_path(mut self, path: OsString) -> Self {
        self.path = Some(path);
        self
    }

    fn path_var(&self) -> Option<OsString> {
        self.path.clone().or_else(|| std::env::var_os("PATH"))
    }

    /// Where programs are looked for: absolute entries outside the project.
    fn dirs(&self) -> Vec<PathBuf> {
        self.path_var()
            .map(|path| process::safe_dirs(&path, &self.root_key))
            .unwrap_or_default()
    }

    /// The whole environment of a client (or, without one, of a test command), with the
    /// variables the project's policy adds.
    fn env(
        &self,
        client: Option<Client>,
        push: bool,
        names: &[String],
    ) -> Vec<(OsString, OsString)> {
        let path = self
            .path_var()
            .and_then(|path| process::clean_path(&path, &self.root_key));
        child_env(&|name| std::env::var_os(name), path, client, push, names)
    }

    fn owned_home(&self, provider: &str) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(home) = &self.recovery_home {
            return Some(home.clone());
        }
        recovery_profile::owned(provider)
            .filter(|home| recovery_profile::disjoint(home, &self.root))
    }

    fn active_home(&self, job: &AgentJob, program: &Program) -> Option<PathBuf> {
        job.recovery_checkpoint.as_ref()?;
        #[cfg(test)]
        if let Some(home) = &self.recovery_home {
            return Some(home.clone());
        }
        let version = self.client_version(program, &job.cancel)?;
        recovery_profile::active(&job.profile.model_policy.provider, &self.root, &version)
    }

    fn client_version(&self, program: &Program, cancel: &AtomicBool) -> Option<String> {
        let out = Arc::new(Mutex::new(Vec::with_capacity(256)));
        let sink = out.clone();
        let ran = process::run(
            &Spec {
                program: &program.path,
                args: &["--version".into()],
                dir: program.path.parent()?,
                env: &self.env(None, false, &[]),
                input: None,
                merge_stderr: false,
                timeout: Some(Duration::from_secs(2)),
                drain: None,
                stop: &|| cancel.load(Ordering::SeqCst).then_some("cancelled"),
            },
            move |bytes| {
                let mut out = lock(&sink);
                let remaining = 256_usize.saturating_sub(out.len());
                out.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
            },
        );
        let out = lock(&out);
        if ran.end != End::Exit(Some(0)) || !ran.drained || out.len() >= 256 {
            return None;
        }
        Some(std::str::from_utf8(&out).ok()?.trim().to_owned())
    }
}

/// The variables SAIO sets itself, which the policy cannot add.
const SET: [&str; 3] = ["PATH", "NoDefaultCurrentDirectoryInExePath", "NO_COLOR"];

/// The environment a client or a test command starts with: the allowlist, the variables the
/// policy names (`ToolPolicy::inherit_env`), the `PATH` rebuilt without the project, and a few
/// variables SAIO sets. A name that is not a plain variable name is skipped.
fn child_env(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    path: Option<OsString>,
    client: Option<Client>,
    push: bool,
    names: &[String],
) -> Vec<(OsString, OsString)> {
    let extra: &[&str] = match client {
        Some(Client::ClaudeCode) => &[INHERIT_CLIENT, INHERIT_CLAUDE].concat(),
        Some(Client::Codex) => &[INHERIT_CLIENT, INHERIT_CODEX].concat(),
        Some(Client::Antigravity) => &[INHERIT_CLIENT, INHERIT_ANTIGRAVITY].concat(),
        None => &[],
    };
    let pushing: &[&str] = if push { INHERIT_PUSH } else { &[] };
    let mut listed = [INHERIT, extra, pushing].concat();
    for name in names.iter().map(|name| name.trim()) {
        let plain = name.len() <= 128
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let taken = listed
            .iter()
            .chain(&SET)
            .any(|n| n.eq_ignore_ascii_case(name));
        if plain && !taken {
            listed.push(name);
        }
    }
    let mut env = process::inherit(&listed, lookup);
    env.extend(path.map(|path| ("PATH".into(), path)));
    env.push(("NoDefaultCurrentDirectoryInExePath".into(), "1".into()));
    env.push(("NO_COLOR".into(), "1".into()));
    env
}

/// Points a local server provider's client at its server: the variables that could send it
/// elsewhere go, and the server's are added. Nothing changes for another provider.
fn local_server(
    env: &mut Vec<(OsString, OsString)>,
    provider: &str,
    endpoint: Option<&str>,
    model: &str,
) -> std::result::Result<(), &'static str> {
    if !crate::providers::is_local(provider) {
        return Ok(());
    }
    let endpoint = endpoint
        .and_then(crate::providers::local::endpoint)
        .ok_or("endpoint_invalid")?;
    env.retain(|(name, _)| !crate::providers::local::replaces(&name.to_string_lossy()));
    env.extend(crate::providers::local::env(&endpoint, model));
    Ok(())
}

/// The client program and its environment for a query that belongs to no project. No `PATH`
/// entry inside one of the `excluded` folders is used.
pub(super) fn app_client(
    client: Client,
    excluded: &[PathBuf],
) -> Option<(process::Program, Vec<(OsString, OsString)>)> {
    let dirs = process::dirs_outside(&std::env::var_os("PATH")?, excluded);
    let program = process::find_program(&dirs, client.program())?;
    if program.shim && !shim_path_safe(&program.path) {
        return None;
    }
    let env = child_env(
        &|name| std::env::var_os(name),
        std::env::join_paths(&dirs).ok(),
        Some(client),
        false,
        &[],
    );
    Some((program, env))
}

/// The values passed on that look secret by their name, or carry a password
/// in a proxy address. The log never holds them.
fn secret_values(env: &[(OsString, OsString)]) -> Vec<String> {
    env.iter()
        .filter_map(|(name, value)| {
            let name = name.to_string_lossy().to_ascii_lowercase();
            let value = value.to_string_lossy().into_owned();
            let named = ["token", "secret", "password", "key", "auth"]
                .iter()
                .any(|word| name.contains(word));
            let proxy = name.ends_with("_proxy") && value.contains('@');
            (named || proxy).then_some(value)
        })
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn redact_answer(text: &str) -> String {
    let env: Vec<_> = std::env::vars_os().collect();
    let text = text.trim();
    let text: String = text.chars().take(super::report::MAX_ANSWER).collect();
    Redactor::new(secret_values(&env))
        .text(&text)
        .chars()
        .take(super::report::MAX_ANSWER)
        .collect()
}

// ---- The files of a run ---------------------------------------------------------------

/// A folder, and not a link to one.
pub(super) fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Makes the folder if it is missing. Two agents of a run start together and both make
/// it, so one that already exists is fine, as long as it is a folder and not a link.
fn ensure_dir(path: &Path) -> Result<(), Failure> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(_) => return Err("log_failed"),
    }
    if real_dir(path) {
        Ok(())
    } else {
        Err("log_failed")
    }
}

/// `.saio/runs/<run>/`, where a run's logs and the files its clients read live.
struct RunFiles {
    dir: PathBuf,
    /// `<node>-<instance>-<round>`, which every file's name starts with.
    stem: String,
    run_id: String,
    /// True when a strictly read-only job (such as the AI Task Picker) runs directly in the
    /// project root rather than inside `.saio/worktrees/<run>/<name>`.
    at_root: bool,
}

impl RunFiles {
    /// The folder of the job's run, made if it is missing. A link anywhere on the
    /// way is refused: the project is untrusted, and must not redirect a write.
    fn new(root: &Path, job: &AgentJob) -> Result<Self, Failure> {
        if !is_safe_name(&job.run_id) || !is_safe_name(&job.node_id) {
            return Err("client_unsafe");
        }
        // The worktree is `.saio/worktrees/<run>/<name>`, and the client reaches the
        // files by a path relative to it, made of checked names only. A strictly read-only
        // job (such as the AI Task Picker) may run directly in `root` without creating a worktree.
        let saio = root.join(crate::project::DIR);
        let in_worktree = job
            .workdir
            .parent()
            .and_then(|run| {
                let worktrees = run.parent()?;
                let dir = worktrees.parent()?;
                let named = run.file_name()? == job.run_id.as_str()
                    && worktrees.file_name()? == "worktrees"
                    && normal(dir) == normal(&saio);
                named.then_some(())
            })
            .is_some();
        let at_root = !in_worktree
            && job.read_only_root
            && job.profile.permissions == crate::model::AgentPermissions::read_only()
            && normal(&job.workdir) == normal(root)
            && real_dir(&job.workdir);
        if !in_worktree && !at_root {
            return Err("worktree_failed");
        }
        let runs = saio.join("runs");
        let dir = runs.join(&job.run_id);
        if !real_dir(&saio) {
            return Err("log_failed");
        }
        for folder in [&runs, &dir] {
            ensure_dir(folder)?;
        }
        Ok(Self {
            dir,
            stem: format!("{}-{}-{}", job.node_id, job.instance, job.round),
            run_id: job.run_id.clone(),
            at_root,
        })
    }

    fn name(&self, kind: &str) -> String {
        format!("{}.{kind}", self.stem)
    }

    /// How the client names the file, from its working directory.
    fn relative_path(&self, kind: &str) -> String {
        if self.at_root {
            format!(
                "{}/runs/{}/{}",
                crate::project::DIR,
                self.run_id,
                self.name(kind)
            )
        } else {
            format!("../../../runs/{}/{}", self.run_id, self.name(kind))
        }
    }

    /// A new file. One a start of the same number left is replaced, but never a
    /// link or a folder, and never followed.
    fn create(&self, kind: &str) -> Result<File, Failure> {
        let path = self.dir.join(self.name(kind));
        let open = || OpenOptions::new().write(true).create_new(true).open(&path);
        match open() {
            Ok(file) => Ok(file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let plain = fs::symlink_metadata(&path)
                    .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
                if plain && fs::remove_file(&path).is_ok() {
                    open().map_err(|_| "log_failed")
                } else {
                    Err("log_failed")
                }
            }
            Err(_) => Err("log_failed"),
        }
    }

    fn write(&self, kind: &str, text: &str) -> Result<(), Failure> {
        use std::io::Write;
        let mut file = self.create(kind)?;
        file.write_all(text.as_bytes()).map_err(|_| "log_failed")
    }
}

/// A shim's path is something `cmd.exe` takes whole, or it is not used.
fn shim_path_safe(path: &Path) -> bool {
    path.to_str().is_some_and(|text| {
        text.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'-' | b':' | b'\\' | b'/' | b' ')
        })
    })
}

/// Whether a profile reaches a remote: it may push, or open a pull request.
fn pushes(profile: &AgentProfile) -> bool {
    profile.permissions.git.push || profile.permissions.git.pull_request
}

fn claude_session_id() -> Result<String, Failure> {
    let conn = rusqlite::Connection::open_in_memory().map_err(|_| "log_failed")?;
    conn.query_row(
        "SELECT lower(hex(randomblob(4))||'-'||hex(randomblob(2))||'-4'||\
         substr(hex(randomblob(2)),2)||'-8'||substr(hex(randomblob(2)),2)||'-'||hex(randomblob(6)))",
        [],
        |row| row.get(0),
    )
    .map_err(|_| "log_failed")
}

impl Backend for RealBackend {
    fn vcs(&self) -> &dyn Vcs {
        &self.git
    }

    fn vcs_with_policy(&self, policy: &crate::model::ToolPolicy) -> Arc<dyn Vcs> {
        Arc::new(self.git.with_policy(policy))
    }

    fn sessions_supported(&self) -> bool {
        true
    }

    fn open_session(
        &self,
        config: SessionOpen,
        events: std::sync::mpsc::Sender<SessionEvent>,
    ) -> std::result::Result<Box<dyn InteractiveSession>, Failure> {
        let provider = &config.profile.model_policy.provider;
        let client = Client::for_provider(provider).ok_or("client_missing")?;
        let program =
            process::find_program(&self.dirs(), client.program()).ok_or("client_missing")?;
        if program.shim && !shim_path_safe(&program.path) {
            return Err("client_unsafe");
        }
        let version = self.client_version(&program, &AtomicBool::new(false));
        if config.thread_id.is_empty()
            || !config
                .thread_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("unsafe_path");
        }
        let mut env = self.env(
            Some(client),
            pushes(&config.profile),
            &config.policy.inherit_env,
        );
        let model = config
            .model_override
            .as_deref()
            .unwrap_or(&config.profile.model_policy.model);
        local_server(&mut env, provider, config.endpoint.as_deref(), model)?;
        let launch = Launch {
            program: program.path,
            shim: program.shim,
            env,
            version,
            files: crate::project::session_dir(&self.root, &config.thread_id)
                .map_err(|_| "unsafe_path")?,
            memory: if config.memory {
                Some(crate::memory::Server::current(&self.root).ok_or("client_unsafe")?)
            } else {
                None
            },
        };
        match client {
            Client::ClaudeCode => session_claude::open(launch, config, events),
            Client::Codex => session_codex::open(launch, config, events),
            Client::Antigravity => session_antigravity::open(launch, config, events),
        }
    }

    fn recovery_configured(&self, profile: &AgentProfile) -> bool {
        #[cfg(test)]
        if self.recovery_home.is_some() {
            return true;
        }
        recovery_profile::configured(&profile.model_policy.provider, &self.root)
    }

    fn session_available(&self, job: &AgentJob, id: &str) -> bool {
        let provider = &job.profile.model_policy.provider;
        let (Some(home), Some(checkpoint)) = (
            self.owned_home(provider),
            job.recovery_checkpoint.as_deref(),
        ) else {
            return false;
        };
        self.sessions
            .available(
                &job.run_id,
                &job.node_id,
                job.instance,
                provider,
                id,
                |entry| {
                    self.sessions
                        .authorize_native(&job.run_id, &home, entry, Some(checkpoint))
                },
            )
            .unwrap_or(false)
    }

    fn cleanup_sessions(&self, run: &Run, current: &dyn Fn() -> bool) {
        let terminal = matches!(
            run.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        );
        let _ = self.sessions.sweep(
            &run.id,
            |entry| {
                let Some(node) = run.nodes.iter().find(|node| node.node_id == entry.node) else {
                    return !terminal && run.status != RunStatus::Interrupted;
                };
                if terminal {
                    return false;
                }
                if node
                    .agent_instances
                    .get(entry.instance as usize)
                    .is_some_and(|instance| {
                        instance.status == InstanceStatus::Running
                            || instance.session.as_ref() == Some(&entry.id)
                            || (instance.native_recovery
                                && instance.status == InstanceStatus::AwaitingResume
                                && instance.dispatch == entry.dispatch)
                    })
                {
                    return true;
                }
                run.status != RunStatus::Interrupted && !node.status.satisfies_dependents()
            },
            |entry| {
                let home = self.owned_home(&entry.client)?;
                self.sessions.authorize_native(&run.id, &home, entry, None)
            },
            current,
        );
    }

    fn run_agent(&self, job: &AgentJob) -> Result<AgentResult, AgentFailure> {
        let profile = &job.profile;
        let client =
            Client::for_provider(&profile.model_policy.provider).ok_or("client_missing")?;
        // A reviewer's verdict gates the run, so it has to be one SAIO can read.
        if agent::needs_review_report(profile) {
            return Err("invalid_report".into());
        }
        let controls = agent::flow_controls(client, profile, &job.policy)
            .map_err(|_| "permission_not_enforceable")?;
        let program =
            process::find_program(&self.dirs(), client.program()).ok_or("client_missing")?;
        if program.shim && !shim_path_safe(&program.path) {
            return Err("client_unsafe".into());
        }
        let files = RunFiles::new(&self.root, job)?;
        let agy = client == Client::Antigravity;
        if agy && agent::antigravity::repository_runs_code(&job.workdir) {
            return Err("agy_repo_config".into());
        }
        // Antigravity's folder, named without the round, so a later one finds the
        // conversation in it. It takes only absolute paths.
        let gemini_dir = files
            .dir
            .join(format!("{}-{}.agy", job.node_id, job.instance));
        let gemini_text = gemini_dir.to_str().filter(|_| gemini_dir.is_absolute());
        if agy && gemini_text.is_none() {
            return Err("client_unsafe".into());
        }
        let (settings, schema, mcp) = (
            files.relative_path("claude.json"),
            if agy {
                let path = files.dir.join(files.name("schema.json"));
                path.to_str().ok_or("client_unsafe")?.to_owned()
            } else {
                files.relative_path("schema.json")
            },
            files.relative_path("mcp.json"),
        );
        let memory = if job.memory {
            Some(crate::memory::Server::current(&self.root).ok_or("client_unsafe")?)
        } else {
            None
        };
        let paths = Paths {
            settings: &settings,
            schema: &schema,
            mcp: &mcp,
            home: gemini_text.unwrap_or_default(),
            memory: memory.as_ref(),
        };
        let resume = job.recovery_checkpoint.as_ref().and(job.session.as_deref());
        // `agy` has no variable for a home of its own: native recovery is not supported.
        let home = self.active_home(job, &program).filter(|_| !agy);
        if resume.is_some_and(|id| home.is_none() || !self.session_available(job, id)) {
            return Err("session_unavailable".into());
        }
        let mut env = self.env(Some(client), pushes(profile), &job.policy.inherit_env);
        local_server(
            &mut env,
            &profile.model_policy.provider,
            job.endpoint.as_deref(),
            &profile.model_policy.model,
        )?;
        let fresh_id = if home.is_some() && resume.is_none() && client == Client::ClaudeCode {
            Some(claude_session_id()?)
        } else {
            None
        };
        let launch = home
            .zip(job.recovery_checkpoint.as_ref())
            .map(|(home, checkpoint)| {
                let name = if client == Client::ClaudeCode {
                    "CLAUDE_CONFIG_DIR"
                } else {
                    "CODEX_HOME"
                };
                env.retain(|(key, _)| key != name);
                env.push((name.into(), home.as_os_str().to_owned()));
                NativeLaunch {
                    client: profile.model_policy.provider.clone(),
                    home,
                    run: job.run_id.clone(),
                    node: job.node_id.clone(),
                    instance: job.instance,
                    dispatch: job.round,
                    worktree: job.workdir.clone(),
                    checkpoint: checkpoint.clone(),
                    expected: fresh_id.as_deref().or(resume).map(str::to_owned),
                    resuming: resume.is_some(),
                }
            });
        let plan = agent::plan(
            client,
            &controls,
            profile,
            job.budget_left_usd,
            &paths,
            !program.shim,
            agent::Ask {
                asking: job.asking,
                persist: launch.is_some(),
                resume,
                start_id: fresh_id.as_deref(),
            },
        )?;
        // A shim goes through `cmd.exe`: only plain arguments, or nothing runs.
        if program.shim && !plan.args.iter().all(|arg| agent::shim_safe(arg)) {
            return Err("client_unsafe".into());
        }
        if let Some(text) = &plan.schema {
            files.write("schema.json", text)?;
        }
        if agy {
            let settings = plan.settings.as_deref().ok_or("client_unsafe")?;
            let (hooks, mcp) = (plan.hooks.as_deref(), plan.mcp.as_deref());
            agent::antigravity::write_home(&gemini_dir, settings, hooks, mcp)?;
        } else if let Some(text) = &plan.settings {
            files.write("claude.json", text)?;
        }
        if let Some(text) = plan.mcp.as_ref().filter(|_| !agy) {
            files.write("mcp.json", text)?;
        }
        let log = files.create("jsonl")?;

        if let Some(launch) = &launch {
            self.sessions.begin_native(launch)?;
        }
        let redactor = Arc::new(Redactor::new(secret_values(&env)));
        let over_limit = Arc::new(AtomicBool::new(false));
        let mismatch = Arc::new(AtomicBool::new(false));
        let limits = (profile.limits.max_turns, profile.limits.max_tool_calls);
        let stream = Stream::new(
            client,
            redactor.clone(),
            Some(log),
            limits,
            over_limit.clone(),
            (plan.expect.clone(), mismatch.clone()),
        )
        .asking(job.asking, resume);
        let stream = Arc::new(Mutex::new(match &launch {
            Some(launch) => stream.native(launch.expected.as_deref()),
            None => stream,
        }));
        let args: Vec<OsString> = plan.args.iter().map(OsString::from).collect();
        let cancel = job.cancel.clone();
        let stop = move || {
            if cancel.load(Ordering::SeqCst) {
                Some("cancelled")
            } else if over_limit.load(Ordering::SeqCst) {
                Some("limit_exceeded")
            } else if mismatch.load(Ordering::SeqCst) {
                Some("client_mismatch")
            } else {
                None
            }
        };
        // Antigravity reads the prompt as one line of its input protocol.
        let line = agy.then(|| {
            let event = serde_json::json!({"event": "user", "message": {"content": job.prompt}});
            format!("{event}\n")
        });
        let spec = Spec {
            program: &program.path,
            args: &args,
            dir: &job.workdir,
            env: &env,
            input: Some(line.as_deref().unwrap_or(&job.prompt)),
            merge_stderr: true,
            timeout: job
                .timeout_seconds
                .map(|seconds| Duration::from_secs(seconds.into())),
            drain: Some(DRAIN),
            stop: &stop,
        };
        let sink = stream.clone();
        let sessions = self.sessions.clone();
        let observed_launch = launch.clone();
        let mut recorded = false;
        let started = Instant::now();
        let ran = process::run(&spec, move |chunk| {
            let mut stream = lock(&sink);
            stream.feed(chunk);
            if !recorded
                && let (Some(launch), Some(id)) = (&observed_launch, stream.native_session())
            {
                let _ = sessions.record_started(launch, id);
                recorded = true;
            }
        });
        let elapsed = started.elapsed();
        let seconds = elapsed
            .as_secs()
            .saturating_add(u64::from(elapsed.subsec_nanos() != 0))
            .min(u64::from(u32::MAX)) as u32;
        let mut stream = lock(&stream);
        let events = stream.close();
        let observed = events.native_session();
        let mut result = events.result(ran.end, profile, &redactor);
        let recoverable = launch.as_ref().and_then(|launch| {
            if events.mismatched() || !ran.drained {
                return None;
            }
            if let Some(id) = observed {
                if self.sessions.record_started(launch, id).is_err() {
                    return None;
                }
                if !launch.resuming {
                    return self
                        .sessions
                        .register_native(launch, id)
                        .ok()
                        .filter(|&registered| registered)
                        .map(|_| id);
                }
            }
            resume.filter(|id| self.session_available(job, id))
        });
        match &mut result {
            Ok(result) => {
                result.usage.seconds = seconds;
                // A normal answer still uses a fresh prompt. A completed native
                // turn can be kept if shutdown wins the race to the Git step.
                result.session = result
                    .question
                    .is_none()
                    .then_some(recoverable)
                    .flatten()
                    .map(str::to_owned);
            }
            Err(failure) => {
                failure.usage.seconds = seconds;
                match failure.code {
                    "client_failed" if launch.is_some() && ran.end != End::NotStarted => {
                        failure.session = recoverable.map(Box::from);
                        failure.code = if failure.session.is_some() {
                            "session_interrupted"
                        } else {
                            "session_unavailable"
                        };
                    }
                    "client_mismatch" if resume.is_some() => failure.code = "session_unavailable",
                    "cancelled" => failure.session = recoverable.map(Box::from),
                    _ => {}
                }
            }
        }
        result
    }

    fn run_tests(&self, job: &TestJob) -> Result<TestResult, Failure> {
        let dirs = self.dirs();
        // Every command is checked before the first runs: one that cannot run
        // without a shell fails the node, and nothing is half done.
        let commands = job
            .commands
            .iter()
            .map(|text| parse_command(text, &dirs))
            .collect::<Result<Vec<_>, _>>()?;
        // The policy is applied to what will run: the file found on the PATH, whatever
        // case or `.cmd` the text spelled it with.
        for (_, program, args) in &commands {
            let name = program
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let words = args.iter().map(|a| a.to_string_lossy());
            let effective = std::iter::once(name).chain(words).collect::<Vec<_>>();
            if is_denied(&effective.join(" "), &job.denied_commands) {
                return Err("command_denied");
            }
        }
        let env = self.env(None, false, &[]);
        let redactor = Arc::new(Redactor::new(secret_values(&env)));
        let started = Instant::now();
        let total = job
            .timeout_seconds
            .map(|seconds| Duration::from_secs(seconds.into()));
        let cancel = job.cancel.clone();
        let stop = move || cancel.load(Ordering::SeqCst).then_some("cancelled");

        let mut results = Vec::new();
        for (index, (text, program, args)) in commands.iter().enumerate() {
            let left = total.map(|total| total.saturating_sub(started.elapsed()));
            if left.is_some_and(|left| left.is_zero()) {
                return Err("timeout");
            }
            let tail = Arc::new(Mutex::new(Tail::default()));
            let sink = tail.clone();
            let scrubber = redactor.clone();
            let spec = Spec {
                program: &program.path,
                args,
                dir: &job.workdir,
                env: &env,
                input: None,
                merge_stderr: true,
                timeout: left,
                drain: Some(DRAIN),
                stop: &stop,
            };
            let ran = process::run(&spec, move |chunk| lock(&sink).feed(&scrubber, chunk));
            let code = match ran.end {
                End::Exit(code) => code,
                End::Timeout => return Err("timeout"),
                End::Stopped(reason) => return Err(reason),
                End::NotStarted => return Err("command_missing"),
            };
            let output = lock(&tail).finish(&redactor);
            let passed = code == Some(0);
            results.push(CommandResult {
                command: one_line(&redactor.text(text), COMMAND_TEXT),
                exit_code: code,
                passed,
                output,
            });
            if !passed {
                let not_run = (commands.len() - index - 1) as u32;
                return Ok(finish(results, not_run));
            }
        }
        Ok(finish(results, 0))
    }
}

/// The end of a command's output. Every line is redacted as it comes, and only whole lines
/// are dropped from the front, so what is kept is never the cut-off tail of a secret.
#[derive(Default)]
struct Tail {
    lines: agent::Lines,
    scrub: Scrub,
    kept: std::collections::VecDeque<String>,
    bytes: usize,
}

impl Tail {
    fn feed(&mut self, redactor: &Redactor, chunk: &[u8]) {
        let mut seen: Vec<String> = Vec::new();
        self.lines.feed(chunk, &mut |bytes, _| {
            seen.push(String::from_utf8_lossy(bytes).into_owned())
        });
        for text in seen {
            self.keep(redactor, &text);
        }
    }

    fn keep(&mut self, redactor: &Redactor, text: &str) {
        let line = self.scrub.line(redactor, text);
        self.bytes += line.len() + 1;
        self.kept.push_back(line);
        while self.bytes > 2 * EXCERPT && self.kept.len() > 1 {
            if let Some(old) = self.kept.pop_front() {
                self.bytes -= old.len() + 1;
            }
        }
    }

    /// What was kept, with the last line that had no line break, and at most `EXCERPT` bytes of it.
    fn finish(&mut self, redactor: &Redactor) -> String {
        let mut last: Vec<String> = Vec::new();
        self.lines
            .finish(&mut |bytes, _| last.push(String::from_utf8_lossy(bytes).into_owned()));
        for text in last {
            self.keep(redactor, &text);
        }
        let text = self
            .kept
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        let mut from = text.len().saturating_sub(EXCERPT);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        text[from..].to_owned()
    }
}

/// The test report, cut down to the limit if the commands printed a lot.
fn finish(mut results: Vec<CommandResult>, not_run: u32) -> TestResult {
    let mut report = TestReport::new(results.clone(), not_run);
    let mut text = serde_json::to_string(&report).unwrap_or_default();
    if text.len() > MAX_REPORT_BYTES {
        for result in &mut results {
            result.output.clear();
        }
        report = TestReport::new(results, not_run);
        text = serde_json::to_string(&report).unwrap_or_default();
    }
    TestResult {
        passed: report.passed,
        report: Some(text),
    }
}

// ---- Test commands ----------------------------------------------------------------------

/// A test command: the text, the program found on the PATH, and its arguments.
type Parsed = (String, Program, Vec<OsString>);

/// Splits `text` into words the way a shell would for plain commands (single
/// and double quotes group, nothing is expanded) and finds the program. Anything
/// that needs a shell to mean what it says is refused: pipes, redirection,
/// `&`, `;`, substitution, grouping, line breaks, an assignment before the program.
fn parse_command(text: &str, dirs: &[PathBuf]) -> Result<Parsed, Failure> {
    const UNSUPPORTED: Failure = "command_unsupported";
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut open = false;
    for c in text.chars() {
        // Nothing is expanded here, so a `$` or a backtick would not mean what it says.
        if c == '$' || c == '`' || c == '\n' || c == '\r' || c == '\0' {
            return Err(UNSUPPORTED);
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                open = true;
            }
            None if c.is_whitespace() => {
                if open || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                    open = false;
                }
            }
            None if "|&;<>()".contains(c) => return Err(UNSUPPORTED),
            None => word.push(c),
        }
    }
    if quote.is_some() {
        return Err(UNSUPPORTED);
    }
    if open || !word.is_empty() {
        words.push(word);
    }
    let (name, args) = words.split_first().ok_or(UNSUPPORTED)?;
    // `NAME=value program` sets a variable for a shell. There is none.
    let assignment = name.split_once('=').is_some_and(|(var, _)| {
        !var.is_empty() && var.chars().all(|c| c.is_alphanumeric() || c == '_')
    });
    if assignment {
        return Err(UNSUPPORTED);
    }
    let program = process::find_program(dirs, name).ok_or("command_missing")?;
    if program.shim && (!shim_path_safe(&program.path) || !args.iter().all(|a| agent::shim_safe(a)))
    {
        return Err(UNSUPPORTED);
    }
    Ok((
        text.to_owned(),
        program,
        args.iter().map(OsString::from).collect(),
    ))
}

#[cfg(test)]
mod tests;
