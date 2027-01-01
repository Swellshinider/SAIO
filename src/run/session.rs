//! Interactive session boundary, policy/permission gate, and stream sanitization.
//!
//! See `docs/security/sessions.md#interactive-sessions`.
//! All side effects requested by an interactive agent pass through `evaluate_effect`
//! before any approval prompt is shown or any action is authorized. Every fragment
//! of text is redacted (including across chunk boundaries and multiline PEM blocks)
//! and stripped of control and invisible bidi characters without mangling spaces.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::Failure;
use super::engine::{file_name, is_denied, normalize as normalize_cmd};
use super::process::normal;
use super::redact::Redactor;
use crate::model::{
    AgentPermissions, AgentProfile, Escalation, FileChangeKind, NetworkMode, PermissionMode,
    ReasoningEffort, ThreadApprovalAction, ThreadSessionRef, ThreadUsage, ToolItemState,
    ToolPolicy, assigned,
};

mod gate;
mod paths;
mod sanitize;

pub use gate::{EffectDecision, evaluate_effect};
pub(crate) use paths::check_file_path;
pub(crate) use paths::{
    MAX_ATTACHMENT_PATH_CHARS, check_read_attachment_lexical, clean_absolute_lexical,
    clean_unc_lexical, has_protected_segment, has_unsafe_path_char, is_allowed_path,
    is_denied_path_clean, is_link_meta, normal_workdir_slash, open_read_attachment,
};
use sanitize::is_format_char;
pub use sanitize::{StreamRedactor, default_redactor, sanitize_line, sanitize_multiline};

/// Bounded sizes for persisted transcript items so SQLite documents stay small and fast.
pub const MAX_MESSAGE_CHARS: usize = 32_000;
pub const MAX_REASONING_CHARS: usize = 16_000;
pub const MAX_TOOL_IO_CHARS: usize = 8_000;
pub const MAX_DIFF_CHARS: usize = 16_000;
pub const MAX_SUMMARY_CHARS: usize = 240;
pub const MAX_NAME_CHARS: usize = 120;
pub const MAX_OPERATOR_MESSAGE_CHARS: usize = 16_000;
const MAX_PEM_BLOCK_BYTES: usize = 128 * 1024;
const STREAM_REDACT_WINDOW_CHARS: usize = 512;

/// Shells that can hide an inner command (`sh -c "git push"` / `cmd /c ...`).
const SHELL_WRAPPERS: [&str; 8] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "cmd",
    "pwsh",
    "powershell",
];

/// What an agent with `AgentPermissions::guarded_shell` is told in a conversation.
pub(crate) const GUARDED_SHELL_NOTE: &str = "Guarded shell: do NOT run destructive actions \
    (deleting files, discarding changes) without the operator's approval. SAIO asks the operator \
    for each destructive command it recognizes.";

/// Programs that delete files or wipe a disk, by the name `normalize_cmd` gives them.
const DESTRUCTIVE: [&str; 9] = [
    "rm",
    "del",
    "erase",
    "rmdir",
    "rd",
    "remove-item",
    "ri",
    "format",
    "shred",
];

/// Whether a part of `command` deletes files or discards changes: one of `DESTRUCTIVE`,
/// `git clean`, `git reset --hard` or `git checkout --`.
// ponytail: matches the program of each `;`, `&`, `|` part by name, so a wrapper (`xargs rm`)
// or a script slips by; `guarded_shell` also refuses nested shells and substitution.
pub(crate) fn is_destructive(command: &str) -> bool {
    command
        .split([';', '&', '|', '\n', '\r'])
        .map(normalize_cmd)
        .any(|part| {
            let words: Vec<&str> = part.split_whitespace().collect();
            match words.as_slice() {
                [prog, ..] if DESTRUCTIVE.contains(prog) => true,
                ["git", rest @ ..] => {
                    rest.contains(&"clean")
                        || (rest.contains(&"reset") && rest.contains(&"--hard"))
                        || (rest.contains(&"checkout") && rest.contains(&"--"))
                }
                _ => false,
            }
        })
}

/// Configuration handed to `Backend::open_session` to start one long-lived session.
#[derive(Clone, Debug)]
pub struct SessionOpen {
    pub thread_id: String,
    pub profile: AgentProfile,
    pub model_override: Option<String>,
    pub effort: ReasoningEffort,
    pub policy: ToolPolicy,
    pub permission_mode: PermissionMode,
    pub workdir: PathBuf,
    /// The client gets the project memory tool.
    pub memory: bool,
    /// The app config directory for the `saio_config` MCP server (`Some` only in `ChatMode::Config`).
    pub config_mcp: Option<PathBuf>,
    /// Per-session token for the `saio_subagents` MCP server (`Some` only for top-level
    /// `ChatMode::Project` conversations when subagents are enabled; always `None` for subagents).
    pub subagents: Option<String>,
    /// The local server the client talks to, for a local server provider.
    pub endpoint: Option<String>,
}

/// One operator turn dispatched into an already-open `InteractiveSession`.
#[derive(Clone, Debug)]
pub struct SessionTurn {
    pub turn: u32,
    pub text: String,
    // Read by scripted session tests verifying mode propagation across turns.
    #[cfg_attr(not(test), allow(dead_code))]
    pub permission_mode: PermissionMode,
    pub effort: ReasoningEffort,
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
pub trait InteractiveSession: Send {
    fn send_turn(&mut self, turn: SessionTurn) -> std::result::Result<(), Failure>;
    fn respond_approval(&mut self, reply: ApprovalReply) -> std::result::Result<(), Failure>;
    fn interrupt(&mut self) -> std::result::Result<(), Failure>;
    fn shutdown(&mut self);

    /// Whether this live session can switch between `from` and `to` permission modes on the
    /// next turn without restarting its underlying client process.
    fn supports_mode_switch(&self, _from: PermissionMode, _to: PermissionMode) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
