use super::*;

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
/// 1. Workspace confinement, lexical normalization, symlink verification, protected `.saio`
///    metadata, `ToolPolicy::denied_paths` / `denied_commands` / `network_mode`.
/// 2. `AgentProfile::permissions` (`filesystem`, `allowed_paths`, `shell_execute`, `git`, `network`,
///    assigned custom `tools`).
/// 3. Thread `PermissionMode` (`ReadOnly` denies all side effects; `Ask` prompts; `Auto` allows
///    verified in-policy effects, asks for destructive commands under `guarded_shell`, and
///    settles any other `ToolCall` by `ToolPolicy::escalation_default`).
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
            if p.guarded_shell && mode == PermissionMode::Auto && is_destructive(command) {
                return EffectDecision::Ask;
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
            if mode == PermissionMode::Plan {
                return EffectDecision::PolicyDenied("plan_mode");
            }
            // An opaque ToolCall cannot be checked against file/net/exec rules: an assigned
            // custom tool whose command clears policy runs in Auto, anything else in Auto is
            // settled by the policy's escalation default, and Ask always asks.
            let assigned_ok = assigned(profile, policy).any(|t| {
                (t.id == *tool || t.name.eq_ignore_ascii_case(tool))
                    && check_exec_command(&t.command, profile, policy).is_ok()
            });
            match (mode, policy.escalation_default) {
                (PermissionMode::Auto, _) if assigned_ok => EffectDecision::Allow,
                (PermissionMode::Auto, Escalation::AutoAllow) => EffectDecision::Allow,
                (PermissionMode::Auto, Escalation::AutoDeny) => {
                    EffectDecision::PolicyDenied("tool_denied")
                }
                _ => EffectDecision::Ask,
            }
        }
    }
}

fn decide_by_mode(mode: PermissionMode) -> EffectDecision {
    match mode {
        PermissionMode::ReadOnly => EffectDecision::PolicyDenied("read_only_mode"),
        PermissionMode::Plan => EffectDecision::PolicyDenied("plan_mode"),
        PermissionMode::Ask => EffectDecision::Ask,
        PermissionMode::Auto => EffectDecision::Allow,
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
    // Command/process substitution and nested shells can hide a denied command, a Git step the
    // profile may not take, or a destructive one the operator wants to see, so they are refused
    // only when there is something to hide.
    let hide = !policy.denied_commands.is_empty()
        || !p.git.read
        || !p.git.commit
        || !p.git.push
        || !p.git.pull_request
        || p.guarded_shell;
    if hide && has_substitution(trimmed) {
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
        if hide && SHELL_WRAPPERS.contains(&prog) {
            return Err("shell_wrapper_denied");
        }
        if prog == "git" {
            // Inspect subcommand tokens (skipping leading flags such as `-C <dir>`, `--git-dir=...`).
            let sub_words = &words[1..];
            if sub_words.contains(&"push") && !p.git.push {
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
            if sub.contains(&"push") && !p.git.push {
                return Err("git_push_denied");
            }
            if sub.contains(&"commit") && !p.git.commit {
                return Err("git_commit_denied");
            }
            if !p.git.read {
                return Err("git_read_denied");
            }
        }
        if let Some(at) = words.iter().position(|w| file_name(w) == "gh")
            && words[at + 1..].starts_with(&["pr", "create"])
            && !p.git.pull_request
        {
            return Err("git_pr_denied");
        }
    }

    let single_cmd = parts.len() == 1 && !trimmed.contains([';', '&', '|', '\n', '\r', '\'', '"']);
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let matches_assigned_tool =
        single_cmd && assigned(profile, policy).any(|tool| tool.command == collapsed);
    if !p.shell_execute && !matches_assigned_tool && !git_step_allowed(trimmed, &parts, p) {
        return Err("shell_denied");
    }
    Ok(())
}

fn has_substitution(command: &str) -> bool {
    ["$(", "`", "<(", ">("].iter().any(|s| command.contains(s))
}

/// One plain `git add`, `git commit`, unforced `git push` or `gh pr create` the profile's Git
/// rights cover, which runs without `shell_execute`. No expansion, redirection or second
/// command may ride along, and the subcommand comes first so no `-c` option can change it.
fn git_step_allowed(command: &str, parts: &[String], p: &AgentPermissions) -> bool {
    if parts.len() != 1 || command.contains(['$', '`', '<', '>', ';', '&', '|', '\n', '\r']) {
        return false;
    }
    let words: Vec<&str> = parts[0].split_whitespace().collect();
    // `NAME=value` and wrappers such as `env` before the program are not plain.
    if command.split_whitespace().next().map(file_name).as_deref() != words.first().copied() {
        return false;
    }
    match words.as_slice() {
        ["git", "add", ..] | ["git", "commit", ..] => p.git.commit,
        ["git", "push", rest @ ..] => {
            p.git.push
                && !rest.iter().any(|w| {
                    matches!(*w, "-f" | "--force" | "--mirror" | "--delete" | "-d")
                        || w.starts_with("--force")
                        || w.starts_with("--receive-pack")
                        || w.starts_with("--exec")
                        || w.starts_with('+')
                        || w.starts_with(':')
                        || (w.starts_with('-') && !w.starts_with("--") && w.contains('f'))
                })
        }
        ["gh", "pr", "create", ..] => p.git.pull_request,
        _ => false,
    }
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
