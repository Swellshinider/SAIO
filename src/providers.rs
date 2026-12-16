//! Built-in provider catalog and the real local check.
//!
//! SAIO makes no provider calls. "Test" on a native client only runs
//! `<client> --version`.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::model::{Model, Provider, ProviderKind, ProviderStatus};

struct Entry {
    id: &'static str,
    name: &'static str,
    kind: ProviderKind,
    /// The client to run for the check. `None` for API providers.
    command: Option<&'static str>,
}

const CATALOG: [Entry; 3] = [
    Entry {
        id: "claude-code",
        name: "Claude Code",
        kind: ProviderKind::NativeClient,
        command: Some("claude"),
    },
    Entry {
        id: "codex",
        name: "Codex",
        kind: ProviderKind::NativeClient,
        command: Some("codex"),
    },
    Entry {
        id: "antigravity",
        name: "Antigravity",
        kind: ProviderKind::NativeClient,
        command: Some("agy"),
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
        })
        .collect()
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
    if p.kind != ProviderKind::NativeClient || command(&p.id).is_none() {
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

/// Whether `model` is an available model in `provider_id`'s catalog.
pub fn is_known_model(provider_id: &str, model: &str) -> bool {
    let model = model.trim();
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
}

const TIMEOUT: Duration = Duration::from_secs(5);

/// Runs the provider's check on a thread. The receiver yields one result.
pub fn spawn_check(provider_id: &str) -> mpsc::Receiver<CheckResult> {
    let (sender, receiver) = mpsc::channel();
    let id = provider_id.to_owned();
    let command = command(provider_id);
    std::thread::spawn(move || {
        let (status, version) = match command {
            Some(command) => check_client(command),
            None => (ProviderStatus::Configured, None),
        };
        let _ = sender.send(CheckResult {
            provider_id: id,
            status,
            version,
        });
    });
    receiver
}

fn check_client(command: &str) -> (ProviderStatus, Option<String>) {
    run_version(&mut client_command(command), TIMEOUT)
}

/// `<client> --version`, run from a neutral folder. The project folder is untrusted
/// (it may hold a `claude.cmd` of its own), so the client is found only on the PATH.
fn client_command(name: &str) -> Command {
    let mut process = if cfg!(windows) {
        // npm-installed clients are `.cmd` shims, which only the shell resolves.
        let shell = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
        let mut p = Command::new(shell);
        p.args(["/D", "/C", name, "--version"]);
        p.env("NoDefaultCurrentDirectoryInExePath", "1");
        p
    } else {
        let mut p = Command::new(name);
        p.arg("--version");
        p
    };
    process.current_dir(std::env::temp_dir());
    process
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
        assert_eq!(providers.len(), 3);
        for provider in &providers {
            assert_eq!(
                command(&provider.id).is_some(),
                provider.kind == ProviderKind::NativeClient,
                "{}",
                provider.id
            );
        }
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
        let result = spawn_check("anthropic").recv().unwrap();
        assert_eq!(
            result,
            CheckResult {
                provider_id: "anthropic".into(),
                status: ProviderStatus::Configured,
                version: None
            }
        );
    }

    #[test]
    fn the_client_runs_from_a_neutral_folder() {
        let process = client_command("claude");
        assert_eq!(
            process.get_current_dir(),
            Some(std::env::temp_dir().as_path())
        );
        if cfg!(windows) {
            // No lookup in the folder the user launched SAIO from, and no AutoRun.
            let args: Vec<_> = process.get_args().collect();
            assert_eq!(args[..2], ["/D", "/C"]);
            let env = process
                .get_envs()
                .find(|(name, _)| *name == "NoDefaultCurrentDirectoryInExePath");
            assert_eq!(env.and_then(|(_, value)| value), Some("1".as_ref()));
        }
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
