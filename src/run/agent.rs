//! The Claude Code, Codex and Antigravity adapters, without the process: what permissions
//! each client can enforce, the command line, the prompt, and how a client's
//! JSON event stream becomes a result. See `docs/agents/agent-execution.md`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use super::engine::{file_name, is_denied};
use super::git::one_line;
use super::process::End;
use super::redact::{Redactor, Scrub};
use super::report;
use super::{AgentFailure, AgentResult, Failure};
use crate::model::{
    AgentProfile, NetworkMode, SecretsMode, Task, Tool, ToolPolicy, WorkItem, assigned,
};

pub(super) mod antigravity;
mod controls;
mod output;
mod plan;
mod prompt;

#[cfg(test)]
pub use controls::Refusal;
use controls::destructive_rules;
pub(super) use controls::session_uuid;
pub use controls::{
    Controls, controls, flow_controls, needs_review_report, runnable, safe_model, safe_session,
};
pub use output::Lines;
#[cfg(test)]
pub use plan::Plan;
pub use plan::{Ask, Expect, Paths, plan, shim_safe};
pub(super) use prompt::append_question_history;
pub use prompt::{Dynamic, LIMIT_NOTE, answer_prompt, prompt, recovery_prompt, runtime_text};
use prompt::{cut, shorten};
pub(crate) use prompt::{neutralised, nonce};

/// The longest line of a client's output that is read whole. A longer line is
/// cut, and a cut line is not read as an event.
pub const MAX_LINE: usize = 1024 * 1024;
/// The longest line written to a log, after redaction.
const LOG_LINE: usize = 16 * 1024;
/// The most bytes kept of one string when a JSON line over `LOG_LINE` is shortened.
const LOG_STRING: usize = 4 * 1024;
/// The most a log file takes. The stream is read to its end all the same.
const LOG_MAX: u64 = 32 * 1024 * 1024;
/// The most a prompt holds: the task, then the reports of earlier steps.
const MAX_PROMPT: usize = 256 * 1024;
const MAX_TASK_TEXT: usize = 32 * 1024;
/// The most of a prompt that review feedback takes.
const MAX_FEEDBACK: usize = 32 * 1024;
/// The most of a tool's description a prompt holds.
const MAX_TOOL_NOTE: usize = 300;

/// Codex features turned off on every run. Each is one `codex features list` shows as on, and
/// that `--disable` turns off (checked on 0.172). An unknown name fails the start, so a
/// version without one of them is noticed and not run.
pub(super) const CODEX_OFF: [&str; 16] = [
    "apps",
    "browser_use",
    "browser_use_external",
    "browser_use_full_cdp_access",
    "computer_use",
    "in_app_browser",
    "in_app_local_automation",
    "plugins",
    "plugin_sharing",
    "remote_plugin",
    "hooks",
    "multi_agent",
    "image_generation",
    "skill_mcp_dependency_install",
    "tool_suggest",
    "daemon_auto_start",
];

/// The features of `CODEX_OFF` the policy does not keep on (`ToolPolicy::codex_features`).
pub(crate) fn codex_off(policy: &ToolPolicy) -> impl Iterator<Item = &'static str> + '_ {
    CODEX_OFF
        .into_iter()
        .filter(|f| !policy.codex_features.iter().any(|k| k == f))
}

/// Roles whose verdict gates the run. They have to answer with a `ReviewReport`.
const REVIEW_ROLES: [&str; 2] = ["reviewer", "review_synthesizer"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    ClaudeCode,
    Codex,
    Antigravity,
}

impl Client {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::Antigravity];

    /// The client that runs `id`'s agents. Local servers run on Claude Code, so this is not the
    /// inverse of [`Client::provider_id`].
    pub fn for_provider(id: &str) -> Option<Self> {
        match id {
            "claude-code" | "llama-cpp" | "lm-studio" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn provider_id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    /// The program on the PATH. It is the one the provider check runs.
    pub fn program(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
        }
    }
}

// The stream state is declared here so `output` and the tests both reach its private fields.

/// What a client's event stream said, as far as SAIO reads it.
#[derive(Default, Debug)]
pub struct Events {
    cost: Option<f64>,
    tokens: Option<u64>,
    /// The final message, or the structured output as JSON text.
    text: Option<String>,
    /// The client said it finished.
    done: bool,
    failed: bool,
    over_budget: bool,
    turns: u32,
    tool_calls: u32,
    /// Ids already counted. Claude Code writes one `assistant` line per content block
    /// of a message, all with the message's id, so a message is one turn and a tool
    /// use is one call however often its line is repeated.
    seen: std::collections::HashSet<String>,
    /// What each Claude Code message used, by id, for a run that ends before its result.
    message_tokens: std::collections::HashMap<String, u64>,
    /// What the client's first event has to say, and what it said.
    expect: Option<Expect>,
    init_seen: bool,
    mismatch: bool,
    /// The agent may end with a question: its final message is a question or a report.
    asking: bool,
    /// The client's session, as its first event named it, if it is a name SAIO passes on.
    session: Option<String>,
    /// Native starts must positively identify their transcript before it can be used.
    native: bool,
    expected_session: Option<String>,
}

/// Everything read from a client while it runs: lines, events, and the log.
pub struct Stream {
    client: Client,
    lines: Lines,
    events: Events,
    redactor: Arc<Redactor>,
    scrub: Scrub,
    log: Option<std::fs::File>,
    log_bytes: u64,
    log_max: u64,
    limits: (Option<u32>, Option<u32>),
    over_limit: Arc<AtomicBool>,
    mismatch: Arc<AtomicBool>,
    closed: bool,
}

#[cfg(test)]
mod tests;
