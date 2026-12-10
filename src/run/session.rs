//! Interactive session boundary, policy/permission gate, and stream sanitization.
//!
//! See `docs/security/sessions.md#interactive-sessions`.
//! All side effects requested by an interactive agent pass through `evaluate_effect`
//! before any approval prompt is shown or any action is authorized. Every fragment
//! of text is redacted (including across chunk boundaries and multiline PEM blocks)
//! and stripped of control and invisible bidi characters without mangling spaces.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use super::Failure;
use super::engine::{file_name, is_denied, normalize as normalize_cmd};
use super::process::normal;
use super::redact::Redactor;
use crate::model::{
    AgentProfile, ExecutionLocation, FileChangeKind, NetworkMode, PermissionMode,
    ThreadApprovalAction, ThreadSessionRef, ThreadUsage, ToolItemState, ToolPolicy, assigned,
};

mod gate;
mod paths;
mod sanitize;

pub use gate::{EffectDecision, evaluate_effect};
use paths::check_file_path;
pub(crate) use paths::{
    MAX_ATTACHMENT_PATH_CHARS, check_read_attachment_lexical, clean_absolute_lexical,
    has_protected_segment, has_unsafe_path_char, is_allowed_path, is_denied_path_clean,
    is_link_meta, normal_workdir_slash, open_read_attachment,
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

/// Configuration handed to `Backend::open_session` to start one long-lived session.
/// Fields are read by client adapters and scripted test sessions.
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
