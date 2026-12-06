//! Interactive session boundary, policy/permission gate, and stream sanitization.
//!
//! See ADR-0015 (`docs/adr/0015-interactive-sessions.md`) and `docs/security.md`.
//! All side effects requested by an interactive agent pass through `evaluate_effect`
//! before any approval prompt is shown or any action is authorized. Every fragment
//! of text is redacted (including across chunk boundaries) and stripped of control
//! and invisible bidi characters before being stored or displayed.

use std::path::PathBuf;
use std::time::Duration;

use super::Failure;
use super::engine::{file_name, is_denied};
use super::logs::plain;
use super::redact::Redactor;
use crate::model::{
    AgentProfile, ExecutionLocation, FileChangeKind, NetworkMode, PermissionMode,
    ThreadApprovalAction, ThreadSessionRef, ThreadUsage, ToolItemState, ToolPolicy, assigned,
};

/// Bounded sizes for persisted transcript items so SQLite documents stay small and fast.
pub const MAX_MESSAGE_CHARS: usize = 32_000;
pub const MAX_REASONING_CHARS: usize = 16_000;
pub const MAX_TOOL_IO_CHARS: usize = 8_000;
pub const MAX_DIFF_CHARS: usize = 16_000;
pub const MAX_SUMMARY_CHARS: usize = 240;
pub const MAX_NAME_CHARS: usize = 120;
pub const MAX_OPERATOR_MESSAGE_CHARS: usize = 16_000;

/// Configuration handed to `Backend::open_session` to start one long-lived session.
/// Fields are read by client adapters (Phase 2) and scripted test sessions.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SessionOpen {
    pub thread_id: String,
    pub profile: AgentProfile,
    pub model_override: Option<String>,
    pub policy: ToolPolicy,
    pub permission_mode: PermissionMode,
    pub location: ExecutionLocation,
    pub workdir: PathBuf,
    pub idle_timeout: Duration,
}

/// One operator turn dispatched into an already-open `InteractiveSession`.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SessionTurn {
    pub turn: u32,
    pub text: String,
    pub permission_mode: PermissionMode,
    pub model_override: Option<String>,
}

/// One-time decision returned to the live session for a specific pending approval request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalReply {
    pub request_id: String,
    pub turn: u32,
    pub approved: bool,
    pub reason: Option<&'static str>,
}

/// Events emitted asynchronously by an `InteractiveSession` toward the `ThreadSupervisor`.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum SessionEvent {
    Started {
        session_ref: Option<ThreadSessionRef>,
    },
    TextDelta {
        turn: u32,
        text: String,
    },
    ReasoningDelta {
        turn: u32,
        text: String,
    },
    ToolStarted {
        turn: u32,
        call_id: String,
        name: String,
        summary: String,
        input: String,
    },
    ToolUpdated {
        turn: u32,
        call_id: String,
        output: Option<String>,
        state: ToolItemState,
    },
    FileChanged {
        turn: u32,
        path: String,
        kind: FileChangeKind,
        diff: Option<String>,
    },
    ApprovalRequested {
        turn: u32,
        request_id: String,
        action: ThreadApprovalAction,
        description: String,
    },
    UsageUpdated {
        turn: u32,
        usage: ThreadUsage,
    },
    TurnCompleted {
        turn: u32,
        usage: Option<ThreadUsage>,
    },
    TurnInterrupted {
        turn: u32,
        usage: Option<ThreadUsage>,
    },
    TurnFailed {
        turn: u32,
        code: Failure,
        detail: Option<String>,
        usage: Option<ThreadUsage>,
    },
    SessionClosed {
        reason: Option<Failure>,
    },
}

/// A live interactive agent session behind `Backend`.
/// Real adapters (Claude Code stream-json, Codex app-server) and scripted fakes both
/// implement this trait so the supervisor, policy gate and UI are tested identically.
pub trait InteractiveSession: Send {
    fn send_turn(&mut self, turn: SessionTurn) -> std::result::Result<(), Failure>;
    fn respond_approval(&mut self, reply: ApprovalReply) -> std::result::Result<(), Failure>;
    fn interrupt(&mut self) -> std::result::Result<(), Failure>;
    fn shutdown(&mut self);
}

// ---- Policy & permission mode gate -----------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectDecision {
    /// Allowed immediately without prompting (Auto mode, within profile & policy).
    Allow,
    /// Must prompt the operator once for this exact request (Ask mode, within profile & policy).
    Ask,
    /// Forbidden by profile permissions, project tool policy, protected paths, or Read-only mode.
    /// Never prompts the operator.
    PolicyDenied(&'static str),
}

/// Evaluates whether `action` may run, must prompt, or must be denied before prompting.
///
/// Order of checks (fail-closed):
/// 1. Protected SAIO / Git internal metadata paths are always denied.
/// 2. Project `ToolPolicy` (denied paths, denied commands, network mode & allowlist).
/// 3. `AgentProfile::permissions` (write, delete, shell/tools, git, network).
/// 4. Thread `PermissionMode` (`ReadOnly` denies all side effects; `Ask` prompts; `Auto` allows).
pub fn evaluate_effect(
    action: &ThreadApprovalAction,
    profile: &AgentProfile,
    policy: &ToolPolicy,
    mode: PermissionMode,
) -> EffectDecision {
    let p = &profile.permissions;
    match action {
        ThreadApprovalAction::WriteFile { path } => {
            if is_protected_path(path) {
                return EffectDecision::PolicyDenied("protected_path");
            }
            if is_denied_path(path, &policy.denied_paths) {
                return EffectDecision::PolicyDenied("denied_path");
            }
            if !p.filesystem.write {
                return EffectDecision::PolicyDenied("write_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::DeleteFile { path } => {
            if is_protected_path(path) {
                return EffectDecision::PolicyDenied("protected_path");
            }
            if is_denied_path(path, &policy.denied_paths) {
                return EffectDecision::PolicyDenied("denied_path");
            }
            if !p.filesystem.delete {
                return EffectDecision::PolicyDenied("delete_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::ExecCommand { command } => {
            let trimmed = command.trim();
            if trimmed.is_empty() {
                return EffectDecision::PolicyDenied("denied_command");
            }
            if is_denied(trimmed, &policy.denied_commands) {
                return EffectDecision::PolicyDenied("denied_command");
            }
            // Git push is always a separate approved Git job, never an inline exec.
            let words: Vec<&str> = trimmed.split_whitespace().collect();
            if let Some(at) = words.iter().position(|w| file_name(w) == "git") {
                if words[at..].contains(&"push") {
                    return EffectDecision::PolicyDenied("git_push_denied");
                }
                if words[at..].contains(&"commit") && !p.git.commit {
                    return EffectDecision::PolicyDenied("git_commit_denied");
                }
                if !p.git.read {
                    return EffectDecision::PolicyDenied("git_read_denied");
                }
            }
            let normalized = words.join(" ");
            let matches_assigned_tool = assigned(p, policy).any(|tool| tool.command == normalized);
            if !p.shell_execute && !matches_assigned_tool {
                return EffectDecision::PolicyDenied("shell_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::NetworkAccess { host } => {
            if !network_allowed(host, p.network, policy) {
                return EffectDecision::PolicyDenied("network_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::ToolCall { .. } => decide_by_mode(mode),
    }
}

fn decide_by_mode(mode: PermissionMode) -> EffectDecision {
    match mode {
        PermissionMode::ReadOnly => EffectDecision::PolicyDenied("read_only_mode"),
        PermissionMode::Ask => EffectDecision::Ask,
        PermissionMode::Auto => EffectDecision::Allow,
    }
}

/// Protects `.saio/` and `.git/` metadata from direct writes/deletes in any mode.
pub fn is_protected_path(raw: &str) -> bool {
    let norm = normalize_path(raw);
    if norm.is_empty() {
        return true;
    }
    norm.split('/')
        .any(|seg| seg.eq_ignore_ascii_case(".saio") || seg.eq_ignore_ascii_case(".git"))
}

/// Checks `path` against the project's `denied_paths` patterns (e.g. `**/.env`, `/etc/**`, `~/.ssh/**`).
pub fn is_denied_path(path: &str, denied: &[String]) -> bool {
    let norm_path = normalize_path(path);
    if norm_path.is_empty() {
        return true;
    }
    denied.iter().any(|pattern| {
        let pat = normalize_path(pattern);
        !pat.is_empty() && path_glob_match(&norm_path, &pat)
    })
}

fn normalize_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let stripped = replaced.strip_prefix("./").unwrap_or(&replaced);
    if cfg!(windows) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

fn path_glob_match(path: &str, pattern: &str) -> bool {
    if pattern == "**" || pattern == "**/*" {
        return true;
    }
    // `**/suffix` matches `suffix` at root or after any `/`
    if let Some(rest) = pattern.strip_prefix("**/") {
        if path_glob_match(path, rest) {
            return true;
        }
        return path
            .match_indices('/')
            .any(|(idx, _)| path_glob_match(&path[idx + 1..], rest));
    }
    // `prefix/**` matches `prefix` or anything under `prefix/`
    if let Some(prefix) = pattern.strip_suffix("/**") {
        if path == prefix || path.starts_with(&format!("{prefix}/")) {
            return true;
        }
        // Handle `~/...` matching expanded home directories such as `/home/user/.ssh/id_rsa`.
        if let Some(after_tilde) = prefix.strip_prefix("~/") {
            let needle = format!("/{after_tilde}");
            if path.ends_with(&needle) || path.contains(&format!("{needle}/")) {
                return true;
            }
        }
        return false;
    }
    // Single-level `*` wildcard matching.
    wildcard_match(path, pattern)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return text == pattern;
    }
    let mut rest = text;
    if !parts[0].is_empty() {
        let Some(after) = rest.strip_prefix(parts[0]) else {
            return false;
        };
        rest = after;
    }
    let last = *parts.last().unwrap_or(&"");
    for mid in &parts[1..parts.len() - 1] {
        if mid.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(mid) else {
            return false;
        };
        rest = &rest[pos + mid.len()..];
    }
    if !last.is_empty() {
        rest.ends_with(last)
    } else {
        true
    }
}

fn network_allowed(host: &str, profile_net: NetworkMode, policy: &ToolPolicy) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    match (profile_net, policy.network_mode) {
        (NetworkMode::Disabled, _) | (_, NetworkMode::Disabled) => false,
        (NetworkMode::Unrestricted, NetworkMode::Unrestricted) => true,
        (NetworkMode::Allowlist, _)
        | (_, NetworkMode::Allowlist)
        | (NetworkMode::Restricted, _)
        | (_, NetworkMode::Restricted) => host_in_allowlist(&host, &policy.allowlist),
    }
}

fn host_in_allowlist(host: &str, allowlist: &[String]) -> bool {
    let host_no_port = host.split(':').next().unwrap_or(host);
    allowlist.iter().any(|entry| {
        let e = entry.trim().to_ascii_lowercase();
        if e.is_empty() {
            return false;
        }
        if let Some(suffix) = e.strip_prefix("*.") {
            let target = if e.contains(':') { host } else { host_no_port };
            target.len() > suffix.len() + 1
                && target.ends_with(suffix)
                && target.as_bytes()[target.len() - suffix.len() - 1] == b'.'
        } else if e.contains(':') {
            host == e
        } else {
            host_no_port == e
        }
    })
}

// ---- Sanitization & streaming redaction ------------------------------------

/// Sanitizes multi-line untrusted text: redacts secrets, strips terminal escapes, control
/// characters and invisible bidi/format characters per line while preserving `\n`, and bounds
/// total characters to `cap`.
pub fn sanitize_multiline(redactor: &Redactor, text: &str, cap: usize) -> String {
    let redacted = redactor.text(text);
    let mut out = String::new();
    let mut used = 0usize;
    for (idx, line) in redacted.split('\n').enumerate() {
        if idx > 0 {
            if used >= cap {
                break;
            }
            out.push('\n');
            used += 1;
        }
        let cleaned = plain(line.strip_suffix('\r').unwrap_or(line));
        let remaining = cap.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let chunk: String = cleaned.chars().take(remaining).collect();
        used += chunk.chars().count();
        out.push_str(&chunk);
    }
    out
}

/// Single-line sanitized & redacted string bounded to `cap` characters.
pub fn sanitize_line(redactor: &Redactor, text: &str, cap: usize) -> String {
    let redacted = redactor.text(text);
    plain(&redacted).chars().take(cap).collect()
}

/// Appends a streaming fragment onto an accumulated item string, re-running redaction across
/// the boundary window so secrets split across chunks are scrubbed before persistence.
pub fn append_stream_delta(redactor: &Redactor, accumulated: &mut String, delta: &str, cap: usize) {
    if accumulated.chars().count() >= cap || delta.is_empty() {
        return;
    }
    // Re-redact the trailing window together with the incoming fragment so tokens/headers/PEMs
    // split across delta boundaries are caught immediately.
    const WINDOW_CHARS: usize = 512;
    let keep_prefix_chars = accumulated.chars().count().saturating_sub(WINDOW_CHARS);
    let split_byte = accumulated
        .char_indices()
        .nth(keep_prefix_chars)
        .map_or(accumulated.len(), |(idx, _)| idx);
    let mut window = accumulated[split_byte..].to_owned();
    window.push_str(delta);
    let sanitized_window =
        sanitize_multiline(redactor, &window, cap.saturating_sub(keep_prefix_chars));
    accumulated.truncate(split_byte);
    accumulated.push_str(&sanitized_window);
}

/// Builds a `Redactor` seeded with secret-looking environment variables from the host process.
pub fn default_redactor() -> Redactor {
    let env: Vec<_> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let name = k.to_string_lossy().to_ascii_lowercase();
            let value = v.to_string_lossy().into_owned();
            let named = ["token", "secret", "password", "key", "auth"]
                .iter()
                .any(|w| name.contains(w));
            let proxy = name.ends_with("_proxy") && value.contains('@');
            (named || proxy).then_some(value)
        })
        .collect();
    Redactor::new(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AgentLimits, AgentPermissions, FilesystemPermissions, GitPermissions, Instructions,
        ModelPolicy, SecretsMode, Tool,
    };

    fn test_profile(write: bool, delete: bool, shell: bool, net: NetworkMode) -> AgentProfile {
        AgentProfile {
            id: "agent-1".into(),
            name: "Builder".into(),
            description: String::new(),
            role: "worker".into(),
            version: 1,
            enabled: true,
            model_policy: ModelPolicy {
                provider: "claude-code".into(),
                model: "sonnet".into(),
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: "worker".into(),
                custom: None,
            },
            permissions: AgentPermissions {
                filesystem: FilesystemPermissions {
                    read: true,
                    write,
                    delete,
                    allowed_paths: vec!["**".into()],
                },
                shell_execute: shell,
                git: GitPermissions {
                    read: true,
                    commit: write,
                    push: false,
                },
                network: net,
                secrets: SecretsMode::None,
                tools: vec![],
                can_ask: false,
            },
            limits: AgentLimits::default(),
            output_schema: String::new(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            versions: vec![],
        }
    }

    #[test]
    fn policy_denials_block_before_prompting_in_every_mode() {
        let profile = test_profile(true, true, true, NetworkMode::Unrestricted);
        let policy = ToolPolicy::default(); // denies **/.env, /etc/**, ~/.ssh/**, sudo *, rm -rf /, network disabled

        for mode in PermissionMode::ALL {
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::WriteFile {
                        path: "config/.env".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("denied_path")
            );
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::WriteFile {
                        path: ".saio/saio.db".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("protected_path")
            );
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::DeleteFile {
                        path: ".git/HEAD".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("protected_path")
            );
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::ExecCommand {
                        command: "sudo ls".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("denied_command")
            );
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::ExecCommand {
                        command: "git push origin main".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("git_push_denied")
            );
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::NetworkAccess {
                        host: "api.example.com".into()
                    },
                    &profile,
                    &policy,
                    mode,
                ),
                EffectDecision::PolicyDenied("network_denied")
            );
        }
    }

    #[test]
    fn permission_modes_enforce_read_only_ask_and_auto() {
        let profile = test_profile(true, true, true, NetworkMode::Allowlist);
        let policy = ToolPolicy {
            network_mode: NetworkMode::Allowlist,
            allowlist: vec!["api.example.com".into(), "*.docs.rs".into()],
            ..Default::default()
        };

        let write = ThreadApprovalAction::WriteFile {
            path: "src/lib.rs".into(),
        };
        let cmd = ThreadApprovalAction::ExecCommand {
            command: "cargo test".into(),
        };
        let net_ok = ThreadApprovalAction::NetworkAccess {
            host: "sub.docs.rs".into(),
        };
        let net_bad = ThreadApprovalAction::NetworkAccess {
            host: "evil.com".into(),
        };

        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::ReadOnly),
            EffectDecision::PolicyDenied("read_only_mode")
        );
        assert_eq!(
            evaluate_effect(&cmd, &profile, &policy, PermissionMode::ReadOnly),
            EffectDecision::PolicyDenied("read_only_mode")
        );
        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::Ask),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&cmd, &profile, &policy, PermissionMode::Ask),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&net_ok, &profile, &policy, PermissionMode::Ask),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::Auto),
            EffectDecision::Allow
        );
        assert_eq!(
            evaluate_effect(&net_ok, &profile, &policy, PermissionMode::Auto),
            EffectDecision::Allow
        );
        assert_eq!(
            evaluate_effect(&net_bad, &profile, &policy, PermissionMode::Auto),
            EffectDecision::PolicyDenied("network_denied")
        );
    }

    #[test]
    fn profile_without_shell_permits_only_assigned_custom_tools() {
        let mut profile = test_profile(false, false, false, NetworkMode::Disabled);
        profile.permissions.tools = vec!["tool-test".into()];
        let mut policy = ToolPolicy::default();
        policy.tools.push(Tool {
            id: "tool-test".into(),
            name: "Test".into(),
            description: String::new(),
            command: "cargo test".into(),
            enabled: true,
        });

        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::ExecCommand {
                    command: "cargo test".into()
                },
                &profile,
                &policy,
                PermissionMode::Ask,
            ),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::ExecCommand {
                    command: "cargo test --all".into()
                },
                &profile,
                &policy,
                PermissionMode::Ask,
            ),
            EffectDecision::PolicyDenied("shell_denied")
        );
    }

    #[test]
    fn streaming_redaction_catches_secrets_split_across_chunks_and_strips_ansi() {
        let redactor = Redactor::new([]);
        let mut acc = String::new();
        append_stream_delta(&redactor, &mut acc, "Key is \u{1b}[31msk-ant-api03-", 1000);
        append_stream_delta(
            &redactor,
            &mut acc,
            "AbCdEfGhIjKlMnOpQrStUv\u{1b}[0m\nnext\u{202e}line",
            1000,
        );
        assert!(!acc.contains("AbCdEfGhIjKlMnOpQrStUv"), "{acc}");
        assert!(acc.contains("[redacted]"), "{acc}");
        assert!(!acc.contains('\u{1b}'), "{acc}");
        assert!(!acc.contains('\u{202e}'), "{acc}");
        assert!(acc.contains('\n'), "{acc}");
    }
}
