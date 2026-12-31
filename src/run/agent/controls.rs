use super::*;
use crate::model::GitPermissions;

// ---- Permissions -----------------------------------------------------------

/// Why a client cannot enforce what a profile asks for.
pub type Refusal = &'static str;

/// Every machine-readable refusal reason that [`check_profile_permissions`] and
/// [`check_flow_permissions`] can emit. Translated under `runs.refusal.permission.<reason>`.
#[cfg(test)]
pub const ALL_PERMISSION_REASONS: [&str; 25] = [
    "provider_not_runnable",
    "model_invalid",
    "review_report_required",
    "user_config",
    "secrets",
    "allowed_paths",
    "network_hosts",
    "tool_denied",
    "tool_runs_written_code",
    "tool_command_invalid",
    "tool_git_forbidden",
    "no_tools",
    "shell_writes",
    "shell_reads",
    "shell_network",
    "shell_paths",
    "denied_command",
    "denied_path",
    "no_read",
    "denied_paths",
    "denied_commands",
    "delete_denied",
    "git_read",
    "git_push",
    "agy_tool_folder",
];

/// One workflow step whose agent profile cannot run under a project's tool policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionIssue {
    pub node_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub provider: String,
    pub reason: Refusal,
    /// `true` when this finding is on a join step's conflict-resolution agent.
    pub conflict_resolver: bool,
}

/// Permissive baseline policy used when checking global workflows without an active project:
/// catches policy-independent profile issues (`allowed_paths`, `secrets`, `delete_denied`,
/// `git_read`, `no_read`, `user_config`, `shell_writes`, `shell_reads`, `no_tools`, agent
/// `network_hosts`, `model_invalid`, `review_report_required`) without false positives on
/// project-specific `denied_paths`, `denied_commands`, or custom tools.
pub fn permissive_baseline_policy() -> ToolPolicy {
    ToolPolicy {
        network_mode: NetworkMode::Unrestricted,
        denied_paths: Vec::new(),
        denied_commands: Vec::new(),
        tools: Vec::new(),
        ..ToolPolicy::default()
    }
}

/// Checks whether `profile` can run in a workflow step under `policy`, returning the exact
/// machine-readable refusal reason (from [`ALL_PERMISSION_REASONS`]) on failure.
pub fn check_profile_permissions(
    profile: &AgentProfile,
    policy: &ToolPolicy,
) -> Result<(), Refusal> {
    if !safe_model(&profile.model_policy.model) {
        return Err("model_invalid");
    }
    if needs_review_report(profile) {
        return Err("review_report_required");
    }
    let client =
        Client::for_provider(&profile.model_policy.provider).ok_or("provider_not_runnable")?;
    flow_controls(client, profile, policy).map(|_| ())
}

/// Checks every agent-backed step in `nodes` (regular agent nodes, AI `Condition` routers,
/// `SourceControl` text writers, and join conflict resolvers) against `agents` and `policy`
/// (or [`permissive_baseline_policy`] when `policy` is `None`).
pub fn check_flow_permissions(
    nodes: &[crate::model::FlowNode],
    agents: &[AgentProfile],
    policy: Option<&ToolPolicy>,
) -> Vec<PermissionIssue> {
    use crate::model::{ConditionMode, NodeKind};

    let baseline;
    let effective_base = match policy {
        Some(p) => p,
        None => {
            baseline = permissive_baseline_policy();
            &baseline
        }
    };
    let mut issues = Vec::new();
    for node in nodes {
        if let Some(id) = crate::run::engine::conflict_agent(node)
            && let Some(profile) = agents.iter().find(|p| p.id == id)
        {
            let files = &profile.permissions.filesystem;
            if files.write || files.delete {
                let (narrowed, allowed) =
                    crate::run::engine::resolver_profile(profile, effective_base);
                if let Err(reason) = check_profile_permissions(&narrowed, &allowed) {
                    issues.push(PermissionIssue {
                        node_id: node.id.clone(),
                        agent_id: profile.id.clone(),
                        agent_name: profile.name.clone(),
                        provider: profile.model_policy.provider.clone(),
                        reason,
                        conflict_resolver: true,
                    });
                }
            }
        }
        let is_condition_agent = node.kind == NodeKind::Condition
            && node.config.condition.mode == ConditionMode::AgentDecision
            && node.profile_id.is_some();
        let writes_text = crate::run::engine::step_writes_text(node);
        if node.kind != NodeKind::Agent && !is_condition_agent && !writes_text {
            continue;
        }
        let Some(profile) = agents
            .iter()
            .find(|p| Some(&p.id) == node.profile_id.as_ref())
        else {
            continue;
        };
        let (effective, effective_policy) = if is_condition_agent {
            (
                crate::run::condition_router_profile(profile),
                crate::run::condition_router_policy(effective_base),
            )
        } else if writes_text {
            (
                crate::run::engine::writer_profile(profile),
                crate::run::condition_router_policy(effective_base),
            )
        } else {
            (profile.clone(), effective_base.clone())
        };
        if let Err(reason) = check_profile_permissions(&effective, &effective_policy) {
            issues.push(PermissionIssue {
                node_id: node.id.clone(),
                agent_id: profile.id.clone(),
                agent_name: profile.name.clone(),
                provider: profile.model_policy.provider.clone(),
                reason,
                conflict_resolver: false,
            });
        }
    }
    issues
}

/// What a profile and the tool policy become for one client.
#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    pub read: bool,
    pub write: bool,
    pub shell: bool,
    /// Web search and fetch, and network access for commands.
    pub web: bool,
    /// Permission rules the client reads from a settings file (Claude Code).
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    /// Codex features turned off, out of `CODEX_OFF` (the policy may keep some on).
    pub codex_off: Vec<&'static str>,
}

fn whole_tree(path: &str) -> bool {
    matches!(path.trim(), "**" | "**/*" | "./**")
}

fn listed(entries: &[String]) -> impl Iterator<Item = &str> {
    entries.iter().map(|e| e.trim()).filter(|e| !e.is_empty())
}

/// A path the policy denies, as a Claude Code path rule. `/x` in the policy is
/// an absolute path, which the client writes `//x`. Anything it cannot say is `None`.
fn claude_path(entry: &str) -> Option<String> {
    let bad = entry.contains(['(', ')', '\\', ':'])
        || entry.chars().any(char::is_control)
        || entry.starts_with("//");
    (!bad).then(|| {
        if entry.starts_with('/') {
            format!("/{entry}")
        } else {
            entry.to_owned()
        }
    })
}

/// A command the policy denies, as Claude Code shell rules: the command alone
/// and the command with arguments, as the policy matches them.
fn claude_command(entry: &str) -> Option<Vec<String>> {
    if entry.contains(['(', ')']) || entry.chars().any(char::is_control) {
        return None;
    }
    Some(match entry.strip_suffix('*') {
        Some(prefix) => {
            let alone = prefix.trim_end();
            let mut rules = vec![format!("Bash({entry})")];
            if !alone.is_empty() {
                rules.push(format!("Bash({alone})"));
            }
            rules
        }
        None => vec![format!("Bash({entry})"), format!("Bash({entry} *)")],
    })
}

/// `text` as a regular expression that matches only itself.
fn literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A command the policy denies, as an Antigravity rule: the command alone or with arguments,
/// wherever it starts in the line. The client matches a rule against the whole line and does
/// not split compound commands, so `cd x && git push` has to be matched here.
fn antigravity_command(entry: &str) -> Option<String> {
    if entry.contains(['(', ')']) || entry.chars().any(char::is_control) {
        return None;
    }
    const END: &str = r"([\s;&|)].*)?";
    let (text, rest) = match entry.strip_suffix('*') {
        Some(prefix) if !prefix.ends_with(' ') => (prefix, ".*"),
        Some(prefix) => (prefix.trim_end(), END),
        None => (entry, END),
    };
    Some(format!(
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?{}{rest})",
        literal(text)
    ))
}

/// The commands a shell may run (`None`: any) and the ones it is denied, as text each client
/// writes in its own rules, or why the client's shell cannot be held to the profile.
type ShellCommands<'a> = (Option<Vec<&'a str>>, Vec<&'a str>);

fn shell_commands<'a>(
    profile: &AgentProfile,
    policy: &'a ToolPolicy,
    tools: &[&'a Tool],
    web: bool,
) -> Result<ShellCommands<'a>, Refusal> {
    let p = &profile.permissions;
    let fs = &p.filesystem;
    let mut denied: Vec<&str> = listed(&policy.denied_commands).collect();
    if !p.git.push {
        denied.push("git push");
    }
    if !p.shell_execute {
        // Only the exact commands of the tools. The agent could write code and run it
        // through one of them, around every path and network rule, so a writer is refused.
        if fs.write && !p.guarded_shell {
            return Err("tool_runs_written_code");
        }
        for tool in tools {
            if !Tool::command_ok(&tool.command) {
                return Err("tool_command_invalid");
            }
            if !tool_git_allowed(&tool.command, &p.git) {
                return Err("tool_git_forbidden");
            }
        }
        return Ok((
            Some(tools.iter().map(|t| t.command.as_str()).collect()),
            denied,
        ));
    }
    // The shell tool is not confined by a client's file or network rules, so what it may
    // do has to be everything the profile may do, unless the profile takes a guarded
    // shell, held only by the text rules below.
    if !p.guarded_shell {
        if !fs.write || !fs.delete {
            return Err("shell_writes");
        }
        if !fs.read {
            return Err("shell_reads");
        }
        if !web {
            return Err("shell_network");
        }
        if listed(&policy.denied_paths).next().is_some() {
            return Err("shell_paths");
        }
    }
    if !p.git.pull_request {
        denied.push("gh pr create");
    }
    // Text rules like the denied commands, which a shell can get around. A commit
    // in the agent's own worktree stays on its own branch whatever they say.
    if !p.git.commit {
        denied.push("git commit");
    }
    if !p.git.read {
        denied.push("git");
    }
    Ok((None, denied))
}

/// The git rules of a profile bind a tool too.
pub fn tool_git_allowed(command: &str, git: &GitPermissions) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    let git_ok = match words.iter().position(|w| file_name(w) == "git") {
        None => true,
        Some(at) if words[at..].contains(&"push") => git.read && git.push,
        Some(at) if words[at..].contains(&"commit") => git.read && git.commit,
        Some(_) => git.read,
    };
    let pr_ok = !words.iter().enumerate().any(|(at, word)| {
        file_name(word) == "gh"
            && words[at + 1..]
                .windows(2)
                .any(|pair| pair == ["pr", "create"])
            && !git.pull_request
    });
    git_ok && pr_ok
}

/// Commands that delete or throw work away. A guarded shell in a workflow is denied them,
/// as text rules a shell can get around.
const DESTRUCTIVE: [&str; 12] = [
    "rm",
    "del",
    "erase",
    "rmdir",
    "rd",
    "Remove-Item",
    "ri",
    "git clean",
    "git reset --hard",
    "git checkout --",
    "format",
    "shred",
];

/// The Antigravity deny rules for `DESTRUCTIVE`.
pub(super) fn antigravity_destructive_rules() -> Vec<String> {
    DESTRUCTIVE
        .iter()
        .filter_map(|cmd| antigravity_command(cmd))
        .collect()
}

/// The Claude Code deny rules for `DESTRUCTIVE`.
pub(super) fn destructive_rules() -> Vec<String> {
    DESTRUCTIVE
        .iter()
        .flat_map(|cmd| claude_command(cmd).unwrap_or_default())
        .collect()
}

/// What `client` can enforce of the profile's permissions and the project's
/// tool policy, or why it cannot. The table is in `docs/agents/agent-execution.md`.
pub fn controls(
    client: Client,
    profile: &AgentProfile,
    policy: &ToolPolicy,
) -> Result<Controls, Refusal> {
    let p = &profile.permissions;
    let fs = &p.filesystem;
    // The operator's own settings could point a local server's client at another host.
    if p.load_user_config && crate::providers::is_local(&profile.model_policy.provider) {
        return Err("user_config");
    }
    // Neither client has a place for credentials, and SAIO has none to give.
    if p.secrets != SecretsMode::None {
        return Err("secrets");
    }
    // The agent works in its worktree, and a path list inside it is not expressible.
    if !listed(&fs.allowed_paths).all(whole_tree) {
        return Err("allowed_paths");
    }
    // A host list cannot be enforced by either client: only on and off can.
    let web = match (p.network, policy.network_mode) {
        (NetworkMode::Disabled, _) | (_, NetworkMode::Disabled) => false,
        (NetworkMode::Unrestricted, NetworkMode::Unrestricted) => true,
        _ => return Err("network_hosts"),
    };
    // A tool is a command the operator wrote. It must still clear the policy of this run,
    // which may have changed since the tool was saved.
    let tools: Vec<&Tool> = assigned(profile, policy).collect();
    if tools
        .iter()
        .any(|t| is_denied(&t.command, &policy.denied_commands))
    {
        return Err("tool_denied");
    }
    // `shell` here means a client runs commands: the whole shell, or just the exact commands
    // of the tools. Codex cannot allow a list of commands, so it gets its shell.
    let (read, write, delete, shell) = (
        fs.read,
        fs.write,
        fs.delete,
        p.shell_execute || !tools.is_empty(),
    );
    let mut controls = Controls {
        read,
        write,
        shell,
        web,
        allow: Vec::new(),
        deny: Vec::new(),
        codex_off: codex_off(policy).collect(),
    };
    match client {
        Client::ClaudeCode => {
            if !(read || write || shell || web) {
                return Err("no_tools");
            }
            if shell {
                let (exact, denied) = shell_commands(profile, policy, &tools, web)?;
                match exact {
                    None => controls.allow.push("Bash".into()),
                    Some(commands) => controls
                        .allow
                        .extend(commands.iter().map(|c| format!("Bash({c})"))),
                }
                for entry in denied {
                    controls
                        .deny
                        .extend(claude_command(entry).ok_or("denied_command")?);
                }
            }
            if web {
                controls
                    .allow
                    .extend(["WebFetch".into(), "WebSearch".into()]);
            }
            for entry in listed(&policy.denied_paths) {
                let rule = claude_path(entry).ok_or("denied_path")?;
                if read {
                    controls.deny.push(format!("Read({rule})"));
                }
                if write {
                    controls.deny.push(format!("Edit({rule})"));
                }
            }
        }
        Client::Codex => {
            // The sandbox does not hide files from reads, and has no rules for paths.
            if !read {
                return Err("no_read");
            }
            if listed(&policy.denied_paths).next().is_some() {
                return Err("denied_paths");
            }
            if shell && listed(&policy.denied_commands).next().is_some() {
                return Err("denied_commands");
            }
            // Its patch tool can remove a file as well as change one.
            if write && !delete {
                return Err("delete_denied");
            }
            // Its commands run in the sandbox whatever `shell_execute` says, and the sandbox has
            // no say about Git: a profile that may not read Git cannot be held to it.
            if !p.git.read {
                return Err("git_read");
            }
            // Commands reach the network only from a writable sandbox, and nothing there
            // tells a push from any other connection.
            if write && web && !p.git.push {
                return Err("git_push");
            }
        }
        Client::Antigravity => {
            // SAIO starts it with a folder of its own, which never holds the operator's.
            if p.load_user_config {
                return Err("user_config");
            }
            // Its path rules take literal paths only, no globs.
            if listed(&policy.denied_paths).next().is_some() {
                return Err("denied_paths");
            }
            if !(read || write || shell || web) {
                return Err("no_tools");
            }
            // Under `request-review` the workspace is read and written without asking and
            // commands and URLs are refused, so what differs from that is a rule.
            if !read {
                controls.deny.push("read_file(*)".into());
            }
            if !write {
                controls.deny.push("write_file(*)".into());
            }
            if shell {
                let (exact, denied) = shell_commands(profile, policy, &tools, web)?;
                match exact {
                    None => controls.allow.push("command(*)".into()),
                    Some(commands) => controls.allow.extend(
                        commands
                            .iter()
                            .map(|c| format!("command(regex:{})", literal(c))),
                    ),
                }
                for entry in denied {
                    controls
                        .deny
                        .push(antigravity_command(entry).ok_or("denied_command")?);
                }
            } else {
                controls.deny.push("command(*)".into());
            }
            if web {
                controls.allow.push("read_url(*)".into());
            } else {
                controls
                    .deny
                    .extend(["read_url(*)".into(), "execute_url(*)".into()]);
            }
        }
    }
    Ok(controls)
}

/// `controls` for a workflow step, where the client decides each command by its own rules.
/// An Antigravity rule names a command and not its folder, so the exact commands of tools
/// are refused there. A conversation asks SAIO for each one and uses `controls`.
pub fn flow_controls(
    client: Client,
    profile: &AgentProfile,
    policy: &ToolPolicy,
) -> Result<Controls, Refusal> {
    let controls = controls(client, profile, policy)?;
    if client == Client::Antigravity && controls.shell && !profile.permissions.shell_execute {
        return Err("agy_tool_folder");
    }
    Ok(controls)
}

/// Whether a profile can run on `client` at all, as the error code that refuses it.
pub fn runnable(
    client: Client,
    profile: &AgentProfile,
    policy: &ToolPolicy,
) -> Result<(), &'static str> {
    if !safe_model(&profile.model_policy.model) {
        return Err("node_not_runnable");
    }
    // A reviewer's verdict gates the run, so it has to be one SAIO can read.
    if needs_review_report(profile) {
        return Err("node_not_runnable");
    }
    // A tool's own refusal says what to change, so the operator sees it as it is.
    flow_controls(client, profile, policy)
        .map(|_| ())
        .map_err(|why| {
            if why.starts_with("tool_") {
                why
            } else {
                "permission_not_enforceable"
            }
        })
}

/// A model name that is only letters, digits and `. _ - : / @`, so it is the same
/// to every shell and to the client. Local servers name models like `openai/gpt-oss-20b`
/// or `qwen/qwen3@q4_k_m`.
pub fn safe_model(model: &str) -> bool {
    // Not a leading `-`, which a client would read as an option, a leading `/`, a path, nor a
    // leading `@`, which some programs read as a file of arguments.
    (1..=128).contains(&model.len())
        && !model.starts_with(['-', '/', '@'])
        && model.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'/' | b'@')
        })
}

/// A client session id as it is passed back to the client: letters, digits and hyphens, not
/// starting with one. The client wrote it, so it is checked before it is an argument.
pub fn safe_session(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('-')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Whether this role must answer with a `ReviewReport`, because its verdict gates the run.
pub fn needs_review_report(profile: &AgentProfile) -> bool {
    REVIEW_ROLES
        .iter()
        .any(|role| profile.role.eq_ignore_ascii_case(role))
        && profile.output_schema.trim() != report::REVIEW
}
