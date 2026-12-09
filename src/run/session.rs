//! Interactive session boundary, policy/permission gate, and stream sanitization.
//!
//! See ADR-0015 (`docs/adr/0015-interactive-sessions.md`) and `docs/security.md`.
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

// ---- Policy & permission mode gate -----------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectDecision {
    /// Allowed immediately without prompting (Auto mode, within profile & policy).
    Allow,
    /// Must prompt the operator once for this exact request (Ask mode, within profile & policy).
    Ask,
    /// Forbidden by profile permissions, project tool policy, protected paths, workspace
    /// boundary, or Read-only mode. Never prompts the operator.
    PolicyDenied(&'static str),
}

/// Evaluates whether `action` may run, must prompt, or must be denied before prompting.
///
/// Order of checks (fail-closed):
/// 1. Workspace confinement, lexical normalization, symlink verification, protected `.saio`/`.git`
///    metadata, `ToolPolicy::denied_paths` / `denied_commands` / `network_mode`.
/// 2. `AgentProfile::permissions` (`filesystem`, `allowed_paths`, `shell_execute`, `git`, `network`,
///    assigned custom `tools`).
/// 3. Thread `PermissionMode` (`ReadOnly` denies all side effects; `Ask` prompts; `Auto` allows
///    verified in-policy effects while keeping unmapped `ToolCall` actions gated by `Ask`).
pub fn evaluate_effect(
    action: &ThreadApprovalAction,
    profile: &AgentProfile,
    policy: &ToolPolicy,
    mode: PermissionMode,
    workdir: &Path,
) -> EffectDecision {
    let p = &profile.permissions;
    match action {
        ThreadApprovalAction::WriteFile { path } => {
            if let Err(code) = check_file_path(path, workdir, policy, &p.filesystem.allowed_paths) {
                return EffectDecision::PolicyDenied(code);
            }
            if !p.filesystem.write {
                return EffectDecision::PolicyDenied("write_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::DeleteFile { path } => {
            if let Err(code) = check_file_path(path, workdir, policy, &p.filesystem.allowed_paths) {
                return EffectDecision::PolicyDenied(code);
            }
            if !p.filesystem.delete {
                return EffectDecision::PolicyDenied("delete_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::ExecCommand { command } => {
            if let Err(code) = check_exec_command(command, profile, policy) {
                return EffectDecision::PolicyDenied(code);
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::NetworkAccess { host } => {
            if !network_allowed(host, p.network, policy) {
                return EffectDecision::PolicyDenied("network_denied");
            }
            decide_by_mode(mode)
        }
        ThreadApprovalAction::ToolCall { tool, .. } => {
            if mode == PermissionMode::ReadOnly {
                return EffectDecision::PolicyDenied("read_only_mode");
            }
            // Fail closed: an opaque ToolCall cannot be verified against file/net/exec rules,
            // so even in Auto it still requires explicit operator approval unless it matches an
            // explicitly assigned custom tool whose command clears policy.
            let assigned_ok = assigned(p, policy).any(|t| {
                (t.id == *tool || t.name.eq_ignore_ascii_case(tool))
                    && check_exec_command(&t.command, profile, policy).is_ok()
            });
            if assigned_ok && mode == PermissionMode::Auto {
                EffectDecision::Allow
            } else {
                EffectDecision::Ask
            }
        }
    }
}

fn decide_by_mode(mode: PermissionMode) -> EffectDecision {
    match mode {
        PermissionMode::ReadOnly => EffectDecision::PolicyDenied("read_only_mode"),
        PermissionMode::Ask => EffectDecision::Ask,
        PermissionMode::Auto => EffectDecision::Allow,
    }
}

// ---- Path confinement, normalization, symlinks, denied & allowed paths -----

fn check_file_path(
    raw: &str,
    workdir: &Path,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.chars().any(char::is_control) {
        return Err("outside_workspace");
    }

    // Reject UNC paths (`\\server\share` or `//server/share`) and Windows drive-relative paths (`C:foo`).
    let slashed = trimmed.replace('\\', "/");
    if slashed.starts_with("//") {
        // Still check denied_paths on collapsed form so `//etc/passwd` reports denied_path.
        let collapsed = clean_abs_unix(&slashed);
        if is_denied_path_clean(&collapsed, &policy.denied_paths) {
            return Err("denied_path");
        }
        return Err("outside_workspace");
    }
    let bytes = slashed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if has_drive && bytes.get(2) != Some(&b'/') {
        // Drive-relative path like `C:.git/HEAD`: ambiguous and unsafe.
        return Err("outside_workspace");
    }

    let is_abs = slashed.starts_with('/') || has_drive;
    let rel_clean = if is_abs {
        let abs_clean = clean_absolute_lexical(&slashed);
        if is_denied_path_clean(&abs_clean, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_parent_traversal(&slashed) {
            return Err("outside_workspace");
        }
        let work_clean = clean_absolute_lexical(&normal_workdir_slash(workdir));
        // A worktree lives under `.saio/`, so only the part below the workdir can be protected.
        match strip_workdir_prefix(&abs_clean, &work_clean) {
            Some(rel) => rel,
            None if has_protected_segment(&abs_clean) => return Err("protected_path"),
            None => return Err("outside_workspace"),
        }
    } else {
        let rel = clean_relative_lexical(&slashed).ok_or("outside_workspace")?;
        if is_denied_path_clean(&rel, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_protected_segment(&rel) {
            return Err("protected_path");
        }
        // Reject ANY `..` segment even when lexical collapsing stays inside the workspace,
        // because an intermediate symlink (`docs/link/../passwd` where `docs/link -> /etc/nginx`)
        // would be skipped by lexical collapse while the OS resolves the symlink first.
        if has_parent_traversal(&slashed) {
            return Err("outside_workspace");
        }
        rel
    };

    if rel_clean.is_empty() {
        return Err("outside_workspace");
    }
    if has_protected_segment(&rel_clean) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&rel_clean, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Also check full resolved path against denied_paths (e.g., `/home/user/.ssh/...`).
    let full_abs = format!(
        "{}/{}",
        clean_absolute_lexical(&normal_workdir_slash(workdir)).trim_end_matches('/'),
        rel_clean
    );
    if is_denied_path_clean(&full_abs, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Verify no existing path component is a symlink escaping `workdir` or pointing into `.git`/`.saio`.
    check_symlinks_inside_workdir(workdir, &rel_clean, &policy.denied_paths)?;

    // Enforce `profile.permissions.filesystem.allowed_paths` fail-closed.
    if !is_allowed_path(&rel_clean, allowed_paths) {
        return Err("path_not_allowed");
    }
    Ok(())
}

/// Maximum character length allowed for an operator-attached workspace file path.
pub(crate) const MAX_ATTACHMENT_PATH_CHARS: usize = 300;

/// True when `s` contains control, NUL, line/paragraph separator, or invisible bidi/format chars.
pub(crate) fn has_unsafe_path_char(s: &str) -> bool {
    s.chars().any(|c| {
        c == '\0' || c.is_control() || is_format_char(c) || matches!(c, '\u{2028}' | '\u{2029}')
    })
}

/// Pure lexical + policy validation for a workspace-relative attachment path.
/// Can run before a worktree is created so invalid attachments fail fast without touching Git.
pub(crate) fn check_read_attachment_lexical(
    raw: &str,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_ATTACHMENT_PATH_CHARS
        || has_unsafe_path_char(trimmed)
    {
        return Err("outside_workspace");
    }

    let slashed = trimmed.replace('\\', "/");
    if slashed.starts_with("//") {
        let collapsed = clean_abs_unix(&slashed);
        if is_denied_path_clean(&collapsed, &policy.denied_paths) {
            return Err("denied_path");
        }
        return Err("outside_workspace");
    }
    let bytes = slashed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if has_drive || slashed.starts_with('/') {
        let abs_clean = clean_absolute_lexical(&slashed);
        if is_denied_path_clean(&abs_clean, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_protected_segment(&abs_clean) {
            return Err("protected_path");
        }
        return Err("outside_workspace");
    }
    if has_parent_traversal(&slashed) {
        return Err("outside_workspace");
    }

    let mut display_segs: Vec<&str> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg.contains(':') {
            return Err("outside_workspace");
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned != raw_seg {
            return Err("outside_workspace");
        }
        display_segs.push(raw_seg);
    }
    if display_segs.is_empty() {
        return Err("outside_workspace");
    }
    let display_rel = display_segs.join("/");
    let check_rel = clean_relative_lexical(&display_rel).ok_or("outside_workspace")?;

    if has_protected_segment(&check_rel) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&check_rel, &policy.denied_paths) {
        return Err("denied_path");
    }
    if !is_allowed_path(&check_rel, allowed_paths) {
        return Err("path_not_allowed");
    }
    Ok(display_rel)
}

/// Validates and opens a workspace-relative path for reading an operator-attached file (`@file`).
///
/// Enforces fail-closed confinement inside `workdir`: lexical + policy checks, non-symlink
/// component walk, canonicalization re-verification (preventing Windows 8.3 short-name and
/// case-folding bypasses), and symlink/FIFO-safe opening via `O_NOFOLLOW | O_NONBLOCK` (Unix)
/// or `FILE_FLAG_OPEN_REPARSE_POINT` (Windows) with handle metadata re-check.
pub(crate) fn open_read_attachment(
    raw: &str,
    workdir: &Path,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<(String, fs::File), &'static str> {
    let display_rel = check_read_attachment_lexical(raw, policy, allowed_paths)?;
    let check_rel = clean_relative_lexical(&display_rel).ok_or("outside_workspace")?;
    let work_abs = clean_absolute_lexical(&normal_workdir_slash(workdir));
    let full_abs = format!("{}/{}", work_abs.trim_end_matches('/'), check_rel);
    if is_denied_path_clean(&full_abs, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Walk every component without following symlinks and verify the leaf is a regular file.
    let segs: Vec<&str> = display_rel.split('/').collect();
    let mut current = workdir.to_path_buf();
    let last_idx = segs.len() - 1;
    for (idx, seg) in segs.iter().enumerate() {
        current.push(seg);
        let meta = fs::symlink_metadata(&current).map_err(|_| "attachment_not_found")?;
        if is_link_meta(&meta) {
            return Err("unsafe_path");
        }
        if idx < last_idx {
            if !meta.is_dir() {
                return Err("attachment_not_found");
            }
        } else if !meta.is_file() {
            return Err("unsafe_path");
        }
    }

    // Canonicalize and re-verify against workdir + protected/denied/allowed rules so Windows
    // 8.3 short names (e.g. `SAIO~1`, `GIT~1`) or reserved device names cannot bypass checks.
    let work_real = normal(workdir);
    let canon = fs::canonicalize(&current).map_err(|_| "attachment_not_found")?;
    let canon_norm = normal(&canon);
    let rel_canon = canon_norm
        .strip_prefix(&work_real)
        .map_err(|_| "outside_workspace")?;
    let rel_canon_str = rel_canon.to_string_lossy().replace('\\', "/");
    let canon_check = clean_relative_lexical(&rel_canon_str).ok_or("outside_workspace")?;
    if canon_check.is_empty() {
        return Err("outside_workspace");
    }
    if has_protected_segment(&canon_check) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&canon_check, &policy.denied_paths) {
        return Err("denied_path");
    }
    let canon_abs = clean_absolute_lexical(&canon_norm.to_string_lossy().replace('\\', "/"));
    if is_denied_path_clean(&canon_abs, &policy.denied_paths) {
        return Err("denied_path");
    }
    if !is_allowed_path(&canon_check, allowed_paths) {
        return Err("path_not_allowed");
    }

    // Open immediately without following reparse points / symlinks and without blocking on FIFOs.
    let file = open_regular_nofollow(&current)?;
    let handle_meta = file.metadata().map_err(|_| "attachment_not_found")?;
    if !handle_meta.is_file() || is_link_meta(&handle_meta) {
        return Err("unsafe_path");
    }

    Ok((display_rel, file))
}

fn open_regular_nofollow(path: &Path) -> Result<fs::File, &'static str> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT (0x0020_0000): open the link itself rather than its target
        // so `is_link_meta(&file.metadata())` catches any TOCTOU swap to a symlink/junction.
        opts.custom_flags(0x0020_0000);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW (0x20000) | O_NONBLOCK (0x800)
        opts.custom_flags(0x20000 | 0x800);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW (0x0100) | O_NONBLOCK (0x0004)
        opts.custom_flags(0x0100 | 0x0004);
    }
    opts.open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            "attachment_not_found"
        } else {
            "unsafe_path"
        }
    })
}

pub(crate) fn normal_workdir_slash(workdir: &Path) -> String {
    let resolved = normal(workdir);
    resolved.to_string_lossy().replace('\\', "/")
}

fn has_parent_traversal(slashed: &str) -> bool {
    slashed
        .split('/')
        .any(|seg| seg == ".." || seg.trim() == "..")
}

/// Strips trailing dots and spaces from a path segment (Windows silently strips them, so
/// `.git.` and `.env ` refer to `.git` and `.env`). Applied on all platforms for fail-closed parity.
fn clean_segment(seg: &str) -> &str {
    seg.trim_end_matches(['.', ' '])
}

fn clean_relative_lexical(slashed: &str) -> Option<String> {
    let mut stack: Vec<String> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            stack.pop()?;
            continue;
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return None;
        }
        let norm = if cfg!(windows) {
            cleaned.to_ascii_lowercase()
        } else {
            cleaned.to_owned()
        };
        stack.push(norm);
    }
    Some(stack.join("/"))
}

fn clean_abs_unix(slashed: &str) -> String {
    let mut stack: Vec<String> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            stack.pop();
            continue;
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() {
            continue;
        }
        stack.push(if cfg!(windows) {
            cleaned.to_ascii_lowercase()
        } else {
            cleaned.to_owned()
        });
    }
    format!("/{}", stack.join("/"))
}

pub(crate) fn clean_absolute_lexical(slashed: &str) -> String {
    let bytes = slashed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = &slashed[2..];
        let mut stack: Vec<String> = Vec::new();
        for raw_seg in rest.split('/') {
            if raw_seg.is_empty() || raw_seg == "." {
                continue;
            }
            if raw_seg == ".." {
                stack.pop();
                continue;
            }
            let cleaned = clean_segment(raw_seg);
            if cleaned.is_empty() {
                continue;
            }
            stack.push(cleaned.to_ascii_lowercase());
        }
        format!("{drive}:/{}", stack.join("/"))
    } else {
        clean_abs_unix(slashed)
    }
}

fn strip_workdir_prefix(abs_clean: &str, work_clean: &str) -> Option<String> {
    let work = work_clean.trim_end_matches('/');
    let rest = if cfg!(windows) {
        let abs_low = abs_clean.to_ascii_lowercase();
        let work_low = work.to_ascii_lowercase();
        if abs_low == work_low {
            return Some(String::new());
        }
        let prefix = format!("{work_low}/");
        abs_low.strip_prefix(&prefix)?.to_owned()
    } else {
        if abs_clean == work {
            return Some(String::new());
        }
        let prefix = format!("{work}/");
        abs_clean.strip_prefix(&prefix)?.to_owned()
    };
    Some(rest)
}

pub(crate) fn has_protected_segment(clean_path: &str) -> bool {
    clean_path.split('/').any(|seg| {
        let s = clean_segment(seg);
        s.eq_ignore_ascii_case(".saio") || s.eq_ignore_ascii_case(".git")
    })
}

pub(crate) fn is_link_meta(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || (meta.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn check_symlinks_inside_workdir(
    workdir: &Path,
    rel_clean: &str,
    denied_paths: &[String],
) -> Result<(), &'static str> {
    let work_real = normal(workdir);
    let mut current = workdir.to_path_buf();
    for seg in rel_clean.split('/') {
        current.push(seg);
        let Ok(meta) = fs::symlink_metadata(&current) else {
            break;
        };
        if is_link_meta(&meta) {
            let Ok(target) = fs::canonicalize(&current) else {
                return Err("outside_workspace");
            };
            let target_norm = normal(&target);
            if !target_norm.starts_with(&work_real) {
                return Err("outside_workspace");
            }
            let target_slash =
                clean_absolute_lexical(&target_norm.to_string_lossy().replace('\\', "/"));
            // The target is inside the workdir (checked above), so only its relative part is
            // checked for `.git`/`.saio`: a worktree's own path contains `.saio`.
            if is_denied_path_clean(&target_slash, denied_paths) {
                return Err("denied_path");
            }
            // Check relative target segments against denied_paths too.
            if let Ok(rel_target) = target_norm.strip_prefix(&work_real) {
                let rel_str = rel_target.to_string_lossy().replace('\\', "/");
                if has_protected_segment(&rel_str) {
                    return Err("protected_path");
                }
                if is_denied_path_clean(&rel_str, denied_paths) {
                    return Err("denied_path");
                }
            }
        }
    }
    // Also double-check the full path does not contain any ParentDir component.
    if Path::new(rel_clean).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err("outside_workspace");
    }
    Ok(())
}

fn normalize_pattern(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let stripped = replaced.strip_prefix("./").unwrap_or(&replaced);
    if cfg!(any(windows, target_os = "macos")) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

pub(crate) fn is_denied_path_clean(clean_path: &str, denied: &[String]) -> bool {
    let p = if cfg!(any(windows, target_os = "macos")) {
        clean_path.to_ascii_lowercase()
    } else {
        clean_path.to_owned()
    };
    denied.iter().any(|pattern| {
        let pat = normalize_pattern(pattern);
        !pat.is_empty() && path_glob_match(&p, &pat)
    })
}

pub(crate) fn is_allowed_path(rel_clean: &str, allowed: &[String]) -> bool {
    let entries: Vec<String> = allowed
        .iter()
        .map(|e| normalize_pattern(e))
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty() {
        return false;
    }
    let p = if cfg!(any(windows, target_os = "macos")) {
        rel_clean.to_ascii_lowercase()
    } else {
        rel_clean.to_owned()
    };
    entries.iter().any(|pat| path_glob_match(&p, pat))
}

fn path_glob_match(path: &str, pattern: &str) -> bool {
    if pattern == "**" || pattern == "**/*" {
        return true;
    }
    if let Some(rest) = pattern.strip_prefix("**/") {
        if path_glob_match(path, rest) {
            return true;
        }
        return path
            .match_indices('/')
            .any(|(idx, _)| path_glob_match(&path[idx + 1..], rest));
    }
    if let Some(prefix) = pattern.strip_suffix("/**") {
        if path == prefix || path.starts_with(&format!("{prefix}/")) {
            return true;
        }
        if let Some(after_tilde) = prefix.strip_prefix("~/") {
            let needle = format!("/{after_tilde}");
            if path.ends_with(&needle) || path.contains(&format!("{needle}/")) {
                return true;
            }
        }
        return false;
    }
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

// ---- Hardened command policy check -----------------------------------------

fn check_exec_command(
    command: &str,
    profile: &AgentProfile,
    policy: &ToolPolicy,
) -> Result<(), &'static str> {
    let p = &profile.permissions;
    let trimmed = command.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("denied_command");
    }
    // Always block command/process substitution, even if `denied_commands` is empty.
    if ["$(", "`", "<(", ">("].iter().any(|s| trimmed.contains(s)) {
        return Err("denied_command");
    }
    if is_denied(trimmed, &policy.denied_commands) {
        return Err("denied_command");
    }

    // Split on shell control operators and normalize each subcommand using `engine::normalize`
    // (strips quotes, skips env assignments/wrappers, resolves executable basename).
    let parts: Vec<String> = trimmed
        .split([';', '&', '|', '\n', '\r'])
        .map(normalize_cmd)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("denied_command");
    }

    for part in &parts {
        let words: Vec<&str> = part.split_whitespace().collect();
        let Some(&prog) = words.first() else {
            continue;
        };
        // Reject nested shell invocations (`sh -c ...`, `cmd /c ...`, `pwsh -c ...`) because they
        // can hide `git push`, `git commit`, or denied commands from static inspection.
        if SHELL_WRAPPERS.contains(&prog) {
            return Err("shell_wrapper_denied");
        }
        if prog == "git" {
            // Inspect subcommand tokens (skipping leading flags such as `-C <dir>`, `--git-dir=...`).
            let sub_words = &words[1..];
            if sub_words.contains(&"push") {
                return Err("git_push_denied");
            }
            if sub_words.contains(&"commit") && !p.git.commit {
                return Err("git_commit_denied");
            }
            if !p.git.read {
                return Err("git_read_denied");
            }
        }
        // Catch `git` appearing after an unrecognized wrapper or option token (e.g., `xargs git push`).
        if let Some(at) = words.iter().position(|w| file_name(w) == "git") {
            let sub = &words[at + 1..];
            if sub.contains(&"push") {
                return Err("git_push_denied");
            }
            if sub.contains(&"commit") && !p.git.commit {
                return Err("git_commit_denied");
            }
            if !p.git.read {
                return Err("git_read_denied");
            }
        }
    }

    let single_cmd = parts.len() == 1 && !trimmed.contains([';', '&', '|', '\n', '\r', '\'', '"']);
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let matches_assigned_tool =
        single_cmd && assigned(p, policy).any(|tool| tool.command == collapsed);
    if !p.shell_execute && !matches_assigned_tool {
        return Err("shell_denied");
    }
    Ok(())
}

// ---- Strict host parsing & allowlist matching ------------------------------

fn network_allowed(host: &str, profile_net: NetworkMode, policy: &ToolPolicy) -> bool {
    let Some((parsed_host, parsed_port)) = parse_host_and_port(host) else {
        return false;
    };
    match (profile_net, policy.network_mode) {
        (NetworkMode::Disabled, _) | (_, NetworkMode::Disabled) => false,
        (NetworkMode::Unrestricted, NetworkMode::Unrestricted) => true,
        (NetworkMode::Allowlist, _)
        | (_, NetworkMode::Allowlist)
        | (NetworkMode::Restricted, _)
        | (_, NetworkMode::Restricted) => {
            host_in_allowlist(&parsed_host, parsed_port, &policy.allowlist)
        }
    }
}

/// Parses a bare host (or `[ipv6]`) with an optional `:port`. Rejects userinfo (`@`), paths
/// (`/`), queries (`?`), fragments (`#`), schemes (`://`), whitespace, and malformed labels.
fn parse_host_and_port(raw: &str) -> Option<(String, Option<u16>)> {
    let s = raw.trim();
    if s.is_empty()
        || s.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '@' | '/' | '\\' | '?' | '#')
        })
    {
        return None;
    }
    if let Some(after_open) = s.strip_prefix('[') {
        let close = after_open.find(']')?;
        let inner = &after_open[..close];
        let rest = &after_open[close + 1..];
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
            || !inner.contains(':')
        {
            return None;
        }
        let port = if rest.is_empty() {
            None
        } else {
            let p_str = rest.strip_prefix(':')?;
            if p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(p_str.parse::<u16>().ok()?)
        };
        return Some((format!("[{}]", inner.to_ascii_lowercase()), port));
    }

    let (host_part, port) = match s.split_once(':') {
        Some((h, p_str)) => {
            if p_str.contains(':') || p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            (h, Some(p_str.parse::<u16>().ok()?))
        }
        None => (s, None),
    };

    if !valid_hostname(host_part) {
        return None;
    }
    Some((host_part.to_ascii_lowercase(), port))
}

fn valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn host_in_allowlist(host: &str, port: Option<u16>, allowlist: &[String]) -> bool {
    allowlist.iter().any(|entry| {
        let e = entry.trim().to_ascii_lowercase();
        if e.is_empty() {
            return false;
        }
        if let Some(after_star) = e.strip_prefix("*.") {
            let (pat_domain, pat_port) = match after_star.split_once(':') {
                Some((d, p)) => {
                    let Ok(parsed_p) = p.parse::<u16>() else {
                        return false;
                    };
                    (d, Some(parsed_p))
                }
                None => (after_star, None),
            };
            if !valid_hostname(pat_domain) {
                return false;
            }
            if let Some(pp) = pat_port
                && port != Some(pp)
            {
                return false;
            }
            let suffix = format!(".{pat_domain}");
            host.strip_suffix(&suffix).is_some_and(valid_hostname)
        } else {
            let Some((pat_host, pat_port)) = parse_host_and_port(&e) else {
                return false;
            };
            if let Some(pp) = pat_port
                && port != Some(pp)
            {
                return false;
            }
            host == pat_host
        }
    })
}

// ---- Sanitization & stateful streaming redaction ---------------------------

/// Strips terminal escape sequences (CSI/OSC/ESC), control characters (keeping `\n` when
/// `keep_newlines` is true), and invisible Unicode format/bidi characters WITHOUT trimming
/// leading/trailing spaces and WITHOUT truncating lines at `LINE_CHARS`.
fn strip_unsafe(text: &str, keep_newlines: bool, cap: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if count >= cap {
            break;
        }
        match c {
            '\u{1b}' | '\u{9b}' => {
                let csi = c == '\u{9b}' || chars.next_if_eq(&'[').is_some();
                if csi {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else if chars.next_if_eq(&']').is_some() {
                    while let Some(next) = chars.next() {
                        if next == '\u{7}'
                            || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some())
                        {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\r' => {
                if keep_newlines && chars.peek() == Some(&'\n') {
                    // Drop CR of CRLF; LF follows.
                } else if keep_newlines {
                    out.push('\n');
                    count += 1;
                } else {
                    out.push(' ');
                    count += 1;
                }
            }
            '\n' => {
                out.push(if keep_newlines { '\n' } else { ' ' });
                count += 1;
            }
            '\t' => {
                out.push(' ');
                count += 1;
            }
            '\u{2028}' | '\u{2029}' => {
                out.push(if keep_newlines { '\n' } else { ' ' });
                count += 1;
            }
            c if c.is_control() => {
                out.push(' ');
                count += 1;
            }
            c if is_format_char(c) => {}
            c => {
                out.push(c);
                count += 1;
            }
        }
    }
    out
}

fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Sanitizes multi-line untrusted text while preserving spaces, newlines and honoring `cap`.
pub fn sanitize_multiline(redactor: &Redactor, text: &str, cap: usize) -> String {
    let cleaned = strip_unsafe(text, true, cap.saturating_mul(2).max(cap));
    let redacted = redactor.text(&cleaned);
    redacted.chars().take(cap).collect()
}

/// Single-line sanitized & redacted string bounded to `cap` characters.
pub fn sanitize_line(redactor: &Redactor, text: &str, cap: usize) -> String {
    let cleaned = strip_unsafe(text, false, cap.saturating_mul(2).max(cap));
    redactor.text(&cleaned).trim().chars().take(cap).collect()
}

/// Stateful redactor for one streaming text item (`AgentMessage` or `Reasoning`).
/// Tracks open multiline PEM blocks across chunks and re-redacts a rolling boundary window
/// so secrets split across deltas (including `-----BEGIN ...` and provider tokens) never leak,
/// while preserving whitespace between token chunks.
#[derive(Default, Debug)]
pub struct StreamRedactor {
    in_pem_block: bool,
    pem_bytes: usize,
    pem_tail: String,
}

impl StreamRedactor {
    pub fn push(&mut self, redactor: &Redactor, accumulated: &mut String, delta: &str, cap: usize) {
        if delta.is_empty() || accumulated.chars().count() >= cap {
            return;
        }
        let cleaned = strip_unsafe(delta, true, cap.saturating_mul(2).max(cap));
        if cleaned.is_empty() {
            return;
        }

        let mut slice = cleaned.as_str();
        if self.in_pem_block {
            // Keep a small tail across chunks in case `-----END ...-----` is split across deltas.
            let mut probe = std::mem::take(&mut self.pem_tail);
            probe.push_str(slice);
            if let Some(end_idx) = find_pem_close(&probe) {
                self.in_pem_block = false;
                self.pem_bytes = 0;
                let remainder = probe[end_idx..].to_owned();
                if !remainder.is_empty() {
                    self.push_non_pem(redactor, accumulated, &remainder, cap);
                }
                return;
            }
            self.pem_bytes = self.pem_bytes.saturating_add(slice.len());
            if self.pem_bytes > MAX_PEM_BLOCK_BYTES {
                self.in_pem_block = false;
                self.pem_bytes = 0;
            } else {
                // Retain last 64 chars to detect a split closing banner.
                let keep = probe.chars().count().saturating_sub(64);
                let byte = probe.char_indices().nth(keep).map_or(0, |(i, _)| i);
                self.pem_tail = probe[byte..].to_owned();
            }
            return;
        }

        // Handle normal text (which may open a new PEM block, possibly split with the tail).
        self.push_non_pem(redactor, accumulated, slice, cap);
        let _ = &mut slice;
    }

    fn push_non_pem(
        &mut self,
        redactor: &Redactor,
        accumulated: &mut String,
        cleaned_delta: &str,
        cap: usize,
    ) {
        let keep_prefix_chars = accumulated
            .chars()
            .count()
            .saturating_sub(STREAM_REDACT_WINDOW_CHARS);
        let split_byte = accumulated
            .char_indices()
            .nth(keep_prefix_chars)
            .map_or(accumulated.len(), |(idx, _)| idx);

        let mut window = accumulated[split_byte..].to_owned();
        window.push_str(cleaned_delta);

        // Detect an unclosed PEM block beginning inside `window` BEFORE `redactor.text` erases
        // the `-----BEGIN ` header. Preserve the trailing 64 chars so a closing `-----END ` banner
        // split across the opening chunk and the next chunk is still recognized.
        if let Some(begin_at) = window.rfind("-----BEGIN ")
            && find_pem_close(&window[begin_at..]).is_none()
        {
            self.in_pem_block = true;
            self.pem_bytes = window.len().saturating_sub(begin_at);
            self.pem_tail = window[begin_at..]
                .chars()
                .rev()
                .take(64)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
        }

        let redacted_window: String = redactor
            .text(&window)
            .chars()
            .take(cap.saturating_sub(keep_prefix_chars))
            .collect();
        accumulated.truncate(split_byte);
        accumulated.push_str(&redacted_window);
    }
}

fn find_pem_close(text: &str) -> Option<usize> {
    let at = text.find("-----END ")?;
    let after = at + "-----END ".len();
    let close = text[after..].find("-----")?;
    Some(after + close + 5)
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
    use crate::project::tests::Scratch;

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
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            updated_at: "2026-01-01T00:00:00Z".into(),
            versions: vec![],
        }
    }

    #[test]
    fn policy_denials_block_before_prompting_in_every_mode() {
        let dir = Scratch::new("sess-policy");
        let profile = test_profile(true, true, true, NetworkMode::Unrestricted);
        let policy = ToolPolicy::default();

        for mode in PermissionMode::ALL {
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::WriteFile {
                        path: "config/.env".into()
                    },
                    &profile,
                    &policy,
                    mode,
                    &dir.0,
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
                    &dir.0,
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
                    &dir.0,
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
                    &dir.0,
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
                    &dir.0,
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
                    &dir.0,
                ),
                EffectDecision::PolicyDenied("network_denied")
            );
        }
    }

    #[test]
    fn path_traversal_windows_variants_and_allowed_paths_are_enforced() {
        let dir = Scratch::new("sess-paths");
        let mut profile = test_profile(true, true, true, NetworkMode::Disabled);
        profile.permissions.filesystem.allowed_paths = vec!["src/**".into()];
        let policy = ToolPolicy::default();

        for bad in [
            "../../outside.rs",
            "/tmp/pwned.rs",
            "//server/share/file.rs",
            "C:.git/HEAD",
            "/var/../etc/passwd",
            "//etc/passwd",
            ".saio./saio.db",
            ".git./HEAD",
            ".git /config",
            "././.env",
            "config/.env.",
            "README.md", // outside `src/**`
        ] {
            let dec = evaluate_effect(
                &ThreadApprovalAction::WriteFile { path: bad.into() },
                &profile,
                &policy,
                PermissionMode::Auto,
                &dir.0,
            );
            assert!(
                matches!(dec, EffectDecision::PolicyDenied(_)),
                "expected PolicyDenied for {bad}, got {dec:?}"
            );
        }

        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::WriteFile {
                    path: "src/lib.rs".into()
                },
                &profile,
                &policy,
                PermissionMode::Auto,
                &dir.0,
            ),
            EffectDecision::Allow
        );
    }

    #[test]
    fn command_obfuscation_shell_wrappers_and_opaque_tool_calls_fail_closed() {
        let dir = Scratch::new("sess-cmds");
        let profile = test_profile(true, true, true, NetworkMode::Disabled);
        let empty_policy = ToolPolicy {
            denied_commands: vec![],
            ..Default::default()
        };

        for bad_cmd in [
            "git \"push\" origin main",
            "git push;true",
            "echo ok;git push",
            "sh -c \"git push origin main\"",
            "cmd /c git push",
            "echo $(whoami)",
            "echo `id`",
            "env git push",
        ] {
            let dec = evaluate_effect(
                &ThreadApprovalAction::ExecCommand {
                    command: bad_cmd.into(),
                },
                &profile,
                &empty_policy,
                PermissionMode::Auto,
                &dir.0,
            );
            assert!(
                matches!(dec, EffectDecision::PolicyDenied(_)),
                "expected PolicyDenied for {bad_cmd}, got {dec:?}"
            );
        }

        // Opaque ToolCall never auto-approves even in Auto mode.
        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::ToolCall {
                    tool: "unknown_tool".into(),
                    summary: "do something".into(),
                },
                &profile,
                &empty_policy,
                PermissionMode::Auto,
                &dir.0,
            ),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::ToolCall {
                    tool: "unknown_tool".into(),
                    summary: "do something".into(),
                },
                &profile,
                &empty_policy,
                PermissionMode::ReadOnly,
                &dir.0,
            ),
            EffectDecision::PolicyDenied("read_only_mode")
        );
    }

    #[test]
    fn host_allowlist_rejects_userinfo_paths_and_malformed_wildcards() {
        let dir = Scratch::new("sess-net");
        let profile = test_profile(true, true, true, NetworkMode::Allowlist);
        let policy = ToolPolicy {
            network_mode: NetworkMode::Allowlist,
            allowlist: vec![
                "api.example.com".into(),
                "*.docs.rs".into(),
                "[::1]:8080".into(),
            ],
            ..Default::default()
        };

        for bad_host in [
            "api.example.com:443@evil.com",
            "api.example.com:80/x",
            "evil.com@sub.docs.rs",
            "docs.rs",
            "evil-docs.rs",
            "[::1]:9999",
            "https://api.example.com",
        ] {
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::NetworkAccess {
                        host: bad_host.into()
                    },
                    &profile,
                    &policy,
                    PermissionMode::Auto,
                    &dir.0,
                ),
                EffectDecision::PolicyDenied("network_denied"),
                "host {bad_host} must be denied"
            );
        }

        for ok_host in [
            "api.example.com",
            "api.example.com:443",
            "sub.docs.rs",
            "[::1]:8080",
        ] {
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::NetworkAccess {
                        host: ok_host.into()
                    },
                    &profile,
                    &policy,
                    PermissionMode::Auto,
                    &dir.0,
                ),
                EffectDecision::Allow,
                "host {ok_host} must be allowed"
            );
        }
    }

    #[test]
    fn permission_modes_enforce_read_only_ask_and_auto() {
        let dir = Scratch::new("sess-modes");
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

        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::ReadOnly, &dir.0),
            EffectDecision::PolicyDenied("read_only_mode")
        );
        assert_eq!(
            evaluate_effect(&cmd, &profile, &policy, PermissionMode::ReadOnly, &dir.0),
            EffectDecision::PolicyDenied("read_only_mode")
        );
        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::Ask, &dir.0),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&cmd, &profile, &policy, PermissionMode::Ask, &dir.0),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&net_ok, &profile, &policy, PermissionMode::Ask, &dir.0),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(&write, &profile, &policy, PermissionMode::Auto, &dir.0),
            EffectDecision::Allow
        );
        assert_eq!(
            evaluate_effect(&net_ok, &profile, &policy, PermissionMode::Auto, &dir.0),
            EffectDecision::Allow
        );
    }

    #[test]
    fn profile_without_shell_permits_only_assigned_custom_tools() {
        let dir = Scratch::new("sess-tools");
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
                &dir.0,
            ),
            EffectDecision::Ask
        );
        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::ExecCommand {
                    command: "cargo test; rm -rf x".into()
                },
                &profile,
                &policy,
                PermissionMode::Ask,
                &dir.0,
            ),
            EffectDecision::PolicyDenied("shell_denied")
        );
    }

    #[test]
    fn stream_redactor_preserves_spaces_long_lines_and_scrubs_split_pems_and_keys() {
        let redactor = Redactor::new([]);

        // 1. Token-by-token streaming preserves trailing spaces and does not truncate at 2000 chars.
        let mut sr = StreamRedactor::default();
        let mut acc = String::new();
        sr.push(&redactor, &mut acc, "Hello ", 10_000);
        sr.push(&redactor, &mut acc, "world!", 10_000);
        assert_eq!(acc, "Hello world!");

        let long_line = "a".repeat(3500);
        let sanitized = sanitize_multiline(&redactor, &long_line, 10_000);
        assert_eq!(sanitized.len(), 3500);

        // 2. Multiline PEM private key split across chunks never leaks any body chunk.
        let mut sr_pem = StreamRedactor::default();
        let mut pem_acc = String::new();
        sr_pem.push(&redactor, &mut pem_acc, "Key:\n-----BEG", 10_000);
        sr_pem.push(
            &redactor,
            &mut pem_acc,
            "IN PRIVATE KEY-----\nMIIEvQIBADAN",
            10_000,
        );
        sr_pem.push(
            &redactor,
            &mut pem_acc,
            "BgkqhkiG9w0BAQEFAASCBKcwggSj\n",
            10_000,
        );
        sr_pem.push(
            &redactor,
            &mut pem_acc,
            "-----END PRIVATE KEY-----\nAfter.",
            10_000,
        );
        assert!(!pem_acc.contains("MIIEvQIBADAN"), "{pem_acc}");
        assert!(
            !pem_acc.contains("BgkqhkiG9w0BAQEFAASCBKcwggSj"),
            "{pem_acc}"
        );
        assert!(pem_acc.contains("[redacted]"), "{pem_acc}");
        assert!(pem_acc.contains("After."), "{pem_acc}");

        // 3. Split provider key + ANSI/bidi stripping.
        let mut sr_key = StreamRedactor::default();
        let mut key_acc = String::new();
        sr_key.push(
            &redactor,
            &mut key_acc,
            "Key is \u{1b}[31msk-ant-api03-",
            1000,
        );
        sr_key.push(
            &redactor,
            &mut key_acc,
            "AbCdEfGhIjKlMnOpQrStUv\u{1b}[0m\nnext\u{202e}line",
            1000,
        );
        assert!(!key_acc.contains("AbCdEfGhIjKlMnOpQrStUv"), "{key_acc}");
        assert!(key_acc.contains("[redacted]"), "{key_acc}");
        assert!(!key_acc.contains('\u{1b}'), "{key_acc}");
        assert!(!key_acc.contains('\u{202e}'), "{key_acc}");
        assert!(key_acc.contains('\n'), "{key_acc}");

        // 4. PEM block whose closing banner starts in the same chunk as `-----BEGIN `.
        let mut sr_split_close = StreamRedactor::default();
        let mut split_acc = String::new();
        sr_split_close.push(
            &redactor,
            &mut split_acc,
            "-----BEGIN PRIVATE KEY-----\nSECRETBODY\n-----END PRIVATE ",
            10_000,
        );
        sr_split_close.push(&redactor, &mut split_acc, "KEY-----\nVisible tail", 10_000);
        assert!(!split_acc.contains("SECRETBODY"), "{split_acc}");
        assert!(split_acc.contains("Visible tail"), "{split_acc}");
    }

    #[test]
    fn parent_traversal_segments_are_rejected_even_when_lexically_inside_workspace() {
        let dir = crate::project::tests::Scratch::new("sess-parent-dotdot");
        let workdir = &dir.0;
        let profile = test_profile(true, true, true, NetworkMode::Disabled);
        let policy = ToolPolicy::default();

        // Lexical collapse of `docs/link/../passwd` would skip checking `docs/link` (which could
        // be a symlink outside the workspace), so any `..` segment must be denied fail-closed.
        let abs_traversal = format!("{}/docs/link/../passwd", workdir.display());
        for path in [
            "docs/link/../passwd",
            "src/../src/lib.rs",
            abs_traversal.as_str(),
        ] {
            assert_eq!(
                evaluate_effect(
                    &ThreadApprovalAction::WriteFile { path: path.into() },
                    &profile,
                    &policy,
                    PermissionMode::Auto,
                    workdir,
                ),
                EffectDecision::PolicyDenied("outside_workspace"),
                "expected outside_workspace for {path}"
            );
        }
    }

    #[test]
    fn worktree_workdir_under_saio_accepts_inner_absolute_paths_and_keeps_protections() {
        let project = crate::project::tests::Scratch::new("sess-worktree-workdir");
        let workdir = project
            .0
            .join(".saio")
            .join("worktrees")
            .join("th-1")
            .join("th-1");
        fs::create_dir_all(workdir.join("src")).unwrap();
        let profile = test_profile(true, true, true, NetworkMode::Disabled);
        let policy = ToolPolicy::default();
        let decide = |path: String| {
            evaluate_effect(
                &ThreadApprovalAction::WriteFile { path },
                &profile,
                &policy,
                PermissionMode::Auto,
                &workdir,
            )
        };
        let inside = |rel: &str| format!("{}/{rel}", workdir.display());
        let outside = |rel: &str| format!("{}/{rel}", project.0.display());

        assert_eq!(decide(inside("src/lib.rs")), EffectDecision::Allow);
        assert_eq!(decide("src/lib.rs".into()), EffectDecision::Allow);
        for denied in [inside(".git/HEAD"), inside(".saio/saio.db"), "../x".into()] {
            assert!(
                matches!(decide(denied.clone()), EffectDecision::PolicyDenied(_)),
                "{denied}"
            );
        }
        // The project checkout and its own protected folders stay out of reach.
        assert_eq!(
            decide(outside("src/lib.rs")),
            EffectDecision::PolicyDenied("outside_workspace")
        );
        assert_eq!(
            decide(outside(".saio/saio.db")),
            EffectDecision::PolicyDenied("protected_path")
        );
        assert_eq!(
            decide(outside(".git/HEAD")),
            EffectDecision::PolicyDenied("protected_path")
        );
    }
}
