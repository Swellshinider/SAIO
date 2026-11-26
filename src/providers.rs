//! Built-in provider catalog and the real local check.
//!
//! SAIO makes no provider calls. "Test" on a native client only runs
//! `<client> --version`; API providers are never checked.

use std::io::Read;
use std::process::{Command, Stdio};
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

const CATALOG: [Entry; 4] = [
    Entry {
        id: "claude-code",
        name: "Claude Code (subscription)",
        kind: ProviderKind::NativeClient,
        command: Some("claude"),
    },
    Entry {
        id: "codex",
        name: "Codex (subscription)",
        kind: ProviderKind::NativeClient,
        command: Some("codex"),
    },
    Entry {
        id: "anthropic",
        name: "Anthropic API",
        kind: ProviderKind::Api,
        command: None,
    },
    Entry {
        id: "openai",
        name: "OpenAI API",
        kind: ProviderKind::Api,
        command: None,
    },
];

/// Models SAIO suggests per provider. Agents may name any model the provider accepts.
const MODELS: [Model; 8] = [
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
        provider_id: "anthropic",
        name: "claude-opus-5-5",
    },
    Model {
        provider_id: "anthropic",
        name: "claude-sonnet-5-5",
    },
    Model {
        provider_id: "anthropic",
        name: "claude-haiku-5-5",
    },
    Model {
        provider_id: "anthropic",
        name: "claude-fable-5-1",
    },
    Model {
        provider_id: "codex",
        name: "default",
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

pub fn models_for(provider_id: &str) -> Vec<&'static Model> {
    MODELS
        .iter()
        .filter(|m| m.provider_id == provider_id)
        .collect()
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
    // npm-installed clients are `.cmd` shims on Windows, which only the shell resolves.
    let mut process = if cfg!(windows) {
        let mut p = Command::new("cmd");
        p.args(["/C", command, "--version"]);
        p
    } else {
        let mut p = Command::new(command);
        p.arg("--version");
        p
    };
    run_version(&mut process, TIMEOUT)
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
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                let mut output = String::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(4096).read_to_string(&mut output);
                }
                let line = output.lines().map(str::trim).find(|l| !l.is_empty());
                return match (exit.success(), line) {
                    (true, Some(line)) => (
                        ProviderStatus::Available,
                        Some(line.chars().take(80).collect()),
                    ),
                    _ => (ProviderStatus::Unavailable, None),
                };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return (ProviderStatus::Unavailable, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_matches_commands_and_models() {
        let providers = catalog();
        assert_eq!(providers.len(), 4);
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
        assert!(models_for("openai").is_empty());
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
    fn api_providers_are_not_checked() {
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
}
