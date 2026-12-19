//! Built-in provider catalog and the real local check.
//!
//! SAIO makes no calls to hosted providers. "Test" on a native client only runs
//! `<client> --version`; on a local server it also lists the server's models over loopback
//! ([`local`]).

pub mod local;

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::model::{Model, Provider, ProviderKind, ProviderStatus};
use crate::run::backend;

struct Entry {
    id: &'static str,
    name: &'static str,
    kind: ProviderKind,
    /// The client to run for the check. `None` for API providers.
    command: Option<&'static str>,
    /// A local server's default address.
    endpoint: Option<&'static str>,
}

const CATALOG: [Entry; 5] = [
    Entry {
        id: "claude-code",
        name: "Claude Code",
        kind: ProviderKind::NativeClient,
        command: Some("claude"),
        endpoint: None,
    },
    Entry {
        id: "codex",
        name: "Codex",
        kind: ProviderKind::NativeClient,
        command: Some("codex"),
        endpoint: None,
    },
    Entry {
        id: "antigravity",
        name: "Antigravity",
        kind: ProviderKind::NativeClient,
        command: Some("agy"),
        endpoint: None,
    },
    Entry {
        id: "llama-cpp",
        name: "llama.cpp",
        kind: ProviderKind::LocalServer,
        command: Some("claude"),
        endpoint: Some("http://127.0.0.1:8080"),
    },
    Entry {
        id: "lm-studio",
        name: "LM Studio",
        kind: ProviderKind::LocalServer,
        command: Some("claude"),
        endpoint: Some("http://127.0.0.1:1234"),
    },
];

/// Static catalog entry for an API-key provider displayed in App Settings → Providers → API Key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub env_var: &'static str,
}

const API_CATALOG: [ApiProviderInfo; 3] = [
    ApiProviderInfo {
        id: "anthropic-api",
        name: "Anthropic API",
        env_var: "ANTHROPIC_API_KEY",
    },
    ApiProviderInfo {
        id: "openai-api",
        name: "OpenAI API",
        env_var: "OPENAI_API_KEY",
    },
    ApiProviderInfo {
        id: "google-gemini-api",
        name: "Google Gemini API",
        env_var: "GEMINI_API_KEY",
    },
];

/// API-key providers shown under the API Key tab of App Settings → Providers.
pub fn api_catalog() -> &'static [ApiProviderInfo] {
    &API_CATALOG
}

/// Models available per native client provider. Agents pick from this catalog.
const MODELS: [Model; 7] = [
    Model {
        provider_id: "claude-code",
        name: "opus",
    },
    Model {
        provider_id: "claude-code",
        name: "sonnet",
    },
    Model {
        provider_id: "claude-code",
        name: "haiku",
    },
    Model {
        provider_id: "codex",
        name: "default",
    },
    Model {
        provider_id: "antigravity",
        name: "default",
    },
    Model {
        provider_id: "antigravity",
        name: "gemini-4-neon-medium",
    },
    Model {
        provider_id: "antigravity",
        name: "gemini-4-carbon-medium",
    },
];

/// A new project's providers: all disabled and never checked.
pub fn catalog() -> Vec<Provider> {
    CATALOG
        .iter()
        .map(|e| Provider {
            id: e.id.into(),
            name: e.name.into(),
            kind: e.kind,
            enabled: false,
            status: ProviderStatus::Configured,
            last_checked_at: None,
            version: None,
            usage: None,
            endpoint: e.endpoint.map(str::to_owned),
            models: Vec::new(),
        })
        .collect()
}

/// Whether `provider_id` is a local model server, which runs on Claude Code.
pub fn is_local(provider_id: &str) -> bool {
    CATALOG
        .iter()
        .any(|e| e.id == provider_id && e.kind == ProviderKind::LocalServer)
}

/// The client a provider's check runs, if it has one.
pub fn command(provider_id: &str) -> Option<&'static str> {
    CATALOG
        .iter()
        .find(|e| e.id == provider_id)
        .and_then(|e| e.command)
}

/// Why `id` cannot run an agent right now, as an error code: not a native client SAIO can
/// run, disabled, or not checked as available. `None` when it is ready.
pub fn not_ready(list: &[Provider], id: &str) -> Option<&'static str> {
    let Some(p) = list.iter().find(|p| p.id == id) else {
        return Some("provider_not_runnable");
    };
    let runnable = matches!(
        p.kind,
        ProviderKind::NativeClient | ProviderKind::LocalServer
    );
    if !runnable || command(&p.id).is_none() {
        Some("provider_not_runnable")
    } else if !p.enabled {
        Some("provider_disabled")
    } else if p.status != ProviderStatus::Available {
        Some("provider_not_checked")
    } else {
        None
    }
}

pub fn models_for(provider_id: &str) -> Vec<&'static Model> {
    MODELS
        .iter()
        .filter(|m| m.provider_id == provider_id)
        .collect()
}

/// The model names to offer for `provider_id`: what a local server listed at its last check,
/// or the catalog's.
pub fn model_names(list: &[Provider], provider_id: &str) -> Vec<String> {
    if is_local(provider_id) {
        return list
            .iter()
            .find(|p| p.id == provider_id)
            .map(|p| p.models.clone())
            .unwrap_or_default();
    }
    models_for(provider_id)
        .iter()
        .map(|m| m.name.to_owned())
        .collect()
}

/// Whether `model` is an available model in `provider_id`'s catalog. A local server takes any
/// safe name: the server, not SAIO, knows what it has loaded.
pub fn is_known_model(provider_id: &str, model: &str) -> bool {
    let model = model.trim();
    if is_local(provider_id) {
        return crate::run::agent::safe_model(model);
    }
    MODELS
        .iter()
        .any(|m| m.provider_id == provider_id && m.name == model)
}

/// First enabled native client in catalog order, falling back to Claude Code when none are enabled.
pub fn preferred_native(list: &[Provider]) -> crate::run::agent::Client {
    list.iter()
        .filter(|p| p.enabled && p.kind == ProviderKind::NativeClient)
        .find_map(|p| crate::run::agent::Client::for_provider(&p.id))
        .unwrap_or(crate::run::agent::Client::ClaudeCode)
}

#[derive(Debug, PartialEq, Eq)]
pub struct CheckResult {
    pub provider_id: String,
    pub status: ProviderStatus,
    pub version: Option<String>,
    /// The models a local server listed. Empty for a native client.
    pub models: Vec<String>,
    /// The address a local server was checked at, so a result for an old one is dropped.
    pub endpoint: Option<String>,
}

const TIMEOUT: Duration = Duration::from_secs(5);

/// Runs the provider's check on a thread. The receiver yields one result. A local server
/// (`endpoint`) is available only when its client answers and the server lists its models.
/// No folder in `projects` supplies the client.
pub fn spawn_check(
    provider_id: &str,
    endpoint: Option<&str>,
    projects: &[PathBuf],
) -> mpsc::Receiver<CheckResult> {
    let (sender, receiver) = mpsc::channel();
    let id = provider_id.to_owned();
    let command = command(provider_id);
    let endpoint = endpoint
        .filter(|_| is_local(provider_id))
        .map(str::to_owned);
    let projects = projects.to_vec();
    std::thread::spawn(move || {
        let (mut status, version) = match command {
            Some(command) => check_client(command, &projects),
            None => (ProviderStatus::Configured, None),
        };
        let mut models = Vec::new();
        if is_local(&id) && status == ProviderStatus::Available {
            match endpoint.as_deref().map(local::list_models) {
                Some(Ok(listed)) => models = listed,
                _ => status = ProviderStatus::Unavailable,
            }
        }
        let _ = sender.send(CheckResult {
            provider_id: id,
            status,
            version,
            models,
            endpoint,
        });
    });
    receiver
}

fn check_client(command: &str, projects: &[PathBuf]) -> (ProviderStatus, Option<String>) {
    match client_command(command, projects) {
        Some(mut process) => run_version(&mut process, TIMEOUT),
        None => (ProviderStatus::Unavailable, None),
    }
}

/// `<client> --version`, run from a neutral folder. A project folder is untrusted
/// (it may hold a `claude.cmd` of its own), so the client is found as the runner finds it,
/// on the PATH and outside `projects`: the version shown is the one that runs.
fn client_command(name: &str, projects: &[PathBuf]) -> Option<Command> {
    let (program, _) = backend::find_client(name, projects)?;
    // `Command` starts a `.cmd` shim through `cmd.exe` itself.
    let mut command = Command::new(program.path);
    command
        .arg("--version")
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .current_dir(std::env::temp_dir());
    Some(command)
}

/// Runs `process`, waiting at most `timeout`. Success with output means `Available`.
fn run_version(process: &mut Command, timeout: Duration) -> (ProviderStatus, Option<String>) {
    let Ok(mut child) = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return (ProviderStatus::Unavailable, None);
    };
    // Read on a thread: a child process that keeps the pipe open must not stall the check.
    let (sender, output) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.take(4096).read_to_string(&mut text);
            let _ = sender.send(text);
        });
    }
    let deadline = Instant::now() + timeout;
    let exit = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                kill_tree(&mut child);
                return (ProviderStatus::Unavailable, None);
            }
        }
    };
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(200));
    let text = output.recv_timeout(wait).unwrap_or_default();
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    match (exit.success(), line) {
        (true, Some(line)) => (
            ProviderStatus::Available,
            Some(line.chars().take(80).collect()),
        ),
        _ => (ProviderStatus::Unavailable, None),
    }
}

/// Stops the child and what it started. On Windows the shell runs the client as its own
/// process, so killing only the shell would leave the client behind.
pub(crate) fn kill_tree(child: &mut Child) {
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        // A busy machine can make `taskkill` fail to start or to finish, and what it does not
        // kill is left running when only the child is, so it is tried again while the child lives.
        for _ in 0..5 {
            let killed = Command::new(system.join("System32").join("taskkill.exe"))
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .current_dir(&system)
                .status()
                .is_ok_and(|status| status.success());
            if killed || child.try_wait().ok().flatten().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_matches_commands_and_models() {
        let providers = catalog();
        assert_eq!(providers.len(), 5);
        for provider in &providers {
            assert_eq!(
                command(&provider.id).is_some(),
                provider.kind != ProviderKind::Api,
                "{}",
                provider.id
            );
            assert_eq!(
                provider.endpoint.is_some(),
                provider.kind == ProviderKind::LocalServer,
                "{}",
                provider.id
            );
        }
        assert!(is_local("llama-cpp") && is_local("lm-studio") && !is_local("claude-code"));
        assert!(models_for("lm-studio").is_empty());
        assert!(
            MODELS
                .iter()
                .all(|m| providers.iter().any(|p| p.id == m.provider_id))
        );
        assert_eq!(models_for("claude-code").len(), 3);
        assert_eq!(models_for("codex").len(), 1);
        assert_eq!(models_for("antigravity").len(), 3);
        assert!(models_for("anthropic").is_empty());
    }

    #[test]
    fn preferred_native_picks_first_enabled_native_client() {
        let mut list = catalog();
        assert_eq!(
            preferred_native(&list),
            crate::run::agent::Client::ClaudeCode
        );
        list[2].enabled = true;
        assert_eq!(
            preferred_native(&list),
            crate::run::agent::Client::Antigravity
        );
        list[1].enabled = true;
        assert_eq!(preferred_native(&list), crate::run::agent::Client::Codex);
    }

    #[test]
    fn not_ready_names_the_first_missing_step() {
        let mut list = catalog();
        list.push(Provider {
            id: "anthropic".into(),
            name: "Anthropic API".into(),
            kind: ProviderKind::Api,
            enabled: true,
            status: ProviderStatus::Available,
            last_checked_at: None,
            version: None,
            usage: None,
            endpoint: None,
            models: Vec::new(),
        });
        let code = |list: &[Provider], id| not_ready(list, id);
        assert_eq!(code(&list, "nope"), Some("provider_not_runnable"));
        // A legacy API provider row stays non-runnable even if marked enabled/available.
        assert_eq!(code(&list, "anthropic"), Some("provider_not_runnable"));
        assert_eq!(code(&list, "codex"), Some("provider_disabled"));
        list[1].enabled = true;
        assert_eq!(code(&list, "codex"), Some("provider_not_checked"));
        list[1].status = ProviderStatus::Unavailable;
        assert_eq!(code(&list, "codex"), Some("provider_not_checked"));
        list[1].status = ProviderStatus::Available;
        assert_eq!(code(&list, "codex"), None);
        // A local server is runnable like a native client.
        assert_eq!(code(&list, "lm-studio"), Some("provider_disabled"));
        list[4].enabled = true;
        list[4].status = ProviderStatus::Available;
        assert_eq!(code(&list, "lm-studio"), None);
    }

    #[test]
    fn a_local_server_takes_any_safe_model_name() {
        assert!(is_known_model("llama-cpp", "qwen3-coder"));
        assert!(is_known_model("lm-studio", "openai/gpt-oss-20b"));
        assert!(!is_known_model("lm-studio", "a b"));
        assert!(!is_known_model("claude-code", "openai/gpt-oss-20b"));
    }

    #[test]
    fn a_missing_client_is_unavailable() {
        let mut process = Command::new("saio-definitely-not-installed");
        assert_eq!(
            run_version(&mut process, TIMEOUT),
            (ProviderStatus::Unavailable, None)
        );
    }

    #[test]
    fn a_working_client_reports_its_version() {
        // `cargo test` sets CARGO to the cargo binary that is running it.
        let cargo = std::env::var("CARGO").expect("run through cargo test");
        let mut process = Command::new(cargo);
        process.arg("--version");
        let (status, version) = run_version(&mut process, TIMEOUT);
        assert_eq!(status, ProviderStatus::Available);
        assert!(version.unwrap().starts_with("cargo"));
    }

    #[test]
    fn unknown_providers_are_not_checked() {
        let result = spawn_check("anthropic", None, &[]).recv().unwrap();
        assert_eq!(
            result,
            CheckResult {
                provider_id: "anthropic".into(),
                status: ProviderStatus::Configured,
                version: None,
                models: Vec::new(),
                endpoint: None,
            }
        );
    }

    #[test]
    fn the_client_is_found_on_the_path_and_runs_from_a_neutral_folder() {
        // `cargo test` puts cargo on the PATH.
        let process = client_command("cargo", &[]).expect("cargo on the PATH");
        assert!(std::path::Path::new(process.get_program()).is_absolute());
        assert_eq!(
            process.get_current_dir(),
            Some(std::env::temp_dir().as_path())
        );
        // No lookup in the folder the user launched SAIO from.
        let mut env = process.get_envs();
        assert!(env.any(|(name, value)| {
            name == "NoDefaultCurrentDirectoryInExePath" && value == Some("1".as_ref())
        }));
        assert!(client_command("saio-definitely-not-installed", &[]).is_none());
        // A folder the caller excludes does not supply the client.
        let home = std::path::Path::new(process.get_program())
            .parent()
            .unwrap()
            .to_path_buf();
        let outside = client_command("cargo", std::slice::from_ref(&home));
        assert!(outside.is_none_or(|p| !std::path::Path::new(p.get_program()).starts_with(&home)));
    }

    #[test]
    fn a_client_that_hangs_is_stopped_at_the_deadline() {
        let mut process = if cfg!(windows) {
            let mut p = Command::new("ping");
            p.args(["-n", "20", "127.0.0.1"]);
            p
        } else {
            let mut p = Command::new("sleep");
            p.arg("20");
            p
        };
        let started = Instant::now();
        let result = run_version(&mut process, Duration::from_millis(300));
        assert_eq!(result, (ProviderStatus::Unavailable, None));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }
}
