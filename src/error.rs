use std::fmt;

/// Machine-readable failure. The UI translates `code()` under `error.<code>`;
/// no message here is user-facing prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NotFound,
    /// The input breaks a rule. The code names the rule, e.g. `agents_required`.
    Validation(&'static str),
    /// Another SAIO process already owns this project's data.
    Locked,
    AlreadyInitialized,
    NotInitialized,
    /// Filesystem or database failure. The detail is for logs, not the UI.
    Storage(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Every code `code()` can return. The catalog check uses it so no error goes untranslated.
    #[cfg(test)]
    pub const ALL_CODES: [&'static str; 125] = [
        "not_found",
        "workflow_not_found",
        "locked",
        "already_initialized",
        "not_initialized",
        "storage",
        "unsupported_schema",
        "path_invalid",
        "name_required",
        "instruction_name_required",
        "instruction_name_too_long",
        "instruction_content_required",
        "instruction_content_too_long",
        "instruction_roles_required",
        "instruction_priority_invalid",
        "title_required",
        "role_required",
        "model_required",
        "effort_invalid",
        "limits_invalid",
        "flow_invalid",
        "budget_invalid",
        "policy_invalid",
        "remote_invalid",
        "sections_required",
        "agents_required",
        "source_is_self",
        "unsafe_path",
        "run_active",
        "invalid_state",
        "provider_not_runnable",
        "app_db_unavailable",
        "provider_disabled",
        "provider_not_checked",
        "node_not_runnable",
        "agent_disabled",
        "approval_decided",
        "approval_expired",
        "not_a_git_repo",
        "git_missing",
        "gh_missing",
        "merge_conflict",
        "conflict_unresolved",
        "conflict_no_agent",
        "budget_exceeded",
        "merge_base_dirty",
        "merge_base_moved",
        "push_failed",
        "pr_failed",
        "remote_failed",
        "git_action_local_unsupported",
        "git_approval_stale",
        "base_branch_unknown",
        "git_failed",
        "git_timeout",
        "git_setup_unsafe",
        "worktree_failed",
        "worktree_busy",
        "commit_failed",
        "permission_not_enforceable",
        "tool_name_required",
        "tool_name_taken",
        "tool_command_invalid",
        "tool_command_denied",
        "tool_in_use",
        "tool_unknown",
        "tool_runs_written_code",
        "tool_denied",
        "tool_git_forbidden",
        "invalid_answer",
        "thread_active",
        "local_turn_active",
        "thread_archived",
        "thread_budget_exceeded",
        "empty_message",
        "session_unsupported",
        "approval_stale",
        "policy_denied",
        "session_closed",
        "client_missing",
        "client_unsafe",
        "client_mismatch",
        "turn_failed",
        "file_read_denied",
        "too_many_attachments",
        "attachment_not_found",
        "attachment_binary",
        "denied_path",
        "protected_path",
        "outside_workspace",
        "path_not_allowed",
        "update_check_failed",
        "update_download_failed",
        "update_checksum_mismatch",
        "update_unsupported_platform",
        "update_apply_failed",
        "update_unsafe_url",
        "memory_id_invalid",
        "memory_id_taken",
        "memory_text_required",
        "memory_text_too_long",
        "memory_full",
        "plan_profile_read_only",
        "version_content_unavailable",
        "workspace_too_large",
        "file_conflict",
        "untrusted_input",
        "expression_invalid",
        "secrets_unavailable",
        "secret_not_found",
        "destination_not_allowed",
        "destination_not_found",
        "invalid_webhook_url",
        "response_too_large",
        "http_failed",
        "transform_failed",
        "trigger_cycle",
        "trigger_invalid",
        "effect_uncertain",
        "subagent_disabled",
        "subagent_limit_reached",
        "subagent_write_denied",
        "subagent_workspace_busy",
        "subagent_not_found",
        "subagent_nesting_denied",
    ];

    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Validation(code) => code,
            Self::Locked => "locked",
            Self::AlreadyInitialized => "already_initialized",
            Self::NotInitialized => "not_initialized",
            Self::Storage(_) => "storage",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(detail) => write!(f, "storage: {detail}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Storage(error.to_string())
    }
}
