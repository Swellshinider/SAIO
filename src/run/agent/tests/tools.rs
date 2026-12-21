use super::*;

// ---- Custom tools ---------------------------------------------------------------------------

const TOOLED_AGENT: &str = "agent-tooled";

fn tool(id: &str, command: &str) -> Tool {
    Tool {
        id: id.into(),
        name: format!("Tool {id}"),
        description: format!("Does {id}."),
        command: command.into(),
        enabled: true,
        agent_ids: vec![TOOLED_AGENT.into()],
    }
}

fn unassigned_tool(id: &str, command: &str) -> Tool {
    let mut t = tool(id, command);
    t.agent_ids.clear();
    t
}

/// Gives `profile` the ID referenced by `tool(...)` entries in these tests.
fn assign(mut profile: AgentProfile, _ids: &[&str]) -> AgentProfile {
    profile.id = TOOLED_AGENT.into();
    profile
}

fn with_tools(mut policy: ToolPolicy, tools: Vec<Tool>) -> ToolPolicy {
    policy.tools = tools;
    policy
}

#[test]
fn claude_code_read_only_with_a_tool_gets_bash_and_one_exact_rule() {
    let tools = with_tools(
        ToolPolicy::default(),
        vec![tool("t", "cargo test"), unassigned_tool("u", "git status")],
    );
    let agent = assign(profile(|_| {}), &["t"]);
    let c = controls(Client::ClaudeCode, &agent, &tools).unwrap();
    // The exact command only: no `*` form, so no other argument is allowed.
    assert_eq!(c.allow, ["Bash(cargo test)"]);
    assert!(c.shell && c.read && !c.write);
    for rule in ["Bash(sudo *)", "Bash(git push)", "Bash(git push *)"] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
    // The other deny rules stay.
    assert!(c.deny.contains(&"Read(**/.env)".to_owned()));

    let p = args(Client::ClaudeCode, &agent, &tools, true);
    assert_eq!(value(&p.args, "--tools"), Some("Read,Grep,Glob,Bash"));
    let expect = p.expect.unwrap();
    assert_eq!(expect.mode, "dontAsk");
    assert_eq!(expect.tools, ["Read", "Grep", "Glob", "Bash"]);
    let file: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    assert_eq!(file["permissions"]["defaultMode"], "dontAsk");
    assert_eq!(
        file["permissions"]["allow"],
        serde_json::json!(["Bash(cargo test)"])
    );

    // Nothing assigned, nothing changes.
    let none = controls(Client::ClaudeCode, &profile(|_| {}), &tools).unwrap();
    assert!(none.allow.is_empty() && !none.shell);
}

#[test]
fn a_shell_profile_keeps_its_rules_and_a_writer_without_one_is_refused() {
    let tools = with_tools(open(), vec![tool("t", "cargo test")]);
    let shell = assign(shell_profile(), &["t"]);
    let c = controls(Client::ClaudeCode, &shell, &tools).unwrap();
    assert_eq!(c.allow, ["Bash", "WebFetch", "WebSearch"]);

    // It could write code and run it through the tool, around every other rule.
    let writer = assign(profile(|i| i.permissions.filesystem.write = true), &["t"]);
    assert_eq!(
        refused(Client::ClaudeCode, &writer, &tools),
        "tool_runs_written_code"
    );
    assert_eq!(
        runnable(Client::ClaudeCode, &writer, &tools),
        Err("tool_runs_written_code")
    );
    // Without the tool it is the same writer as ever.
    assert!(
        controls(
            Client::ClaudeCode,
            &profile(|i| i.permissions.filesystem.write = true),
            &tools
        )
        .is_ok()
    );
}

#[test]
fn a_tool_that_the_policy_denies_is_refused_and_a_disabled_one_is_ignored() {
    let denying = with_tools(
        policy(|p| p.denied_commands = vec!["cargo *".into()]),
        vec![tool("t", "cargo test")],
    );
    let agent = assign(profile(|_| {}), &["t"]);
    for client in [Client::ClaudeCode, Client::Codex] {
        assert_eq!(refused(client, &agent, &denying), "tool_denied");
        assert_eq!(runnable(client, &agent, &denying), Err("tool_denied"));
    }

    let mut off = tool("t", "cargo test");
    off.enabled = false;
    let tools = with_tools(ToolPolicy::default(), vec![off]);
    let c = controls(Client::ClaudeCode, &agent, &tools).unwrap();
    assert!(c.allow.is_empty() && !c.shell);
    assert_eq!(assigned(&agent, &tools).count(), 0);
    // A disabled tool is not checked against the policy either.
    let both = with_tools(denying.clone(), tools.tools.clone());
    assert!(controls(Client::ClaudeCode, &agent, &both).is_ok());
}

#[test]
fn codex_cannot_list_commands_so_a_tool_means_a_shell_with_the_usual_refusals() {
    let tools = |p: ToolPolicy| with_tools(p, vec![tool("t", "cargo test")]);
    let agent = assign(codex(|_| {}), &["t"]);

    // Empty lists: it runs, with the shell left on.
    let ok = args(Client::Codex, &agent, &tools(open()), true);
    let off = disabled(&ok.args);
    assert!(!off.contains(&"shell_tool") && !off.contains(&"unified_exec"));
    // Without a tool the shell is turned off as before.
    let bare = args(Client::Codex, &codex(|_| {}), &tools(open()), true);
    assert!(disabled(&bare.args).contains(&"shell_tool"));

    // Denied commands cannot be enforced next to a shell, and nor can denied paths.
    let denying = tools(policy(|p| {
        p.denied_paths.clear();
        p.denied_commands = vec!["sudo *".into()];
    }));
    assert_eq!(refused(Client::Codex, &agent, &denying), "denied_commands");
    assert_eq!(
        refused(Client::Codex, &agent, &tools(ToolPolicy::default())),
        "denied_paths"
    );
    // The same policy is fine for a Codex agent with no tool.
    assert!(controls(Client::Codex, &codex(|_| {}), &denying).is_ok());
}

#[test]
fn the_prompt_lists_the_assigned_tools_as_operator_text_and_bounds_them() {
    let mut long = tool("a", "cargo test");
    long.description = format!("Runs\nthe tests. {}", "x".repeat(1000));
    let other = unassigned_tool("b", "git status");
    let mut off = tool("c", "git diff");
    off.enabled = false;
    let policy = with_tools(ToolPolicy::default(), vec![long, other, off]);
    let agent = assign(profile(|_| {}), &["a", "c"]);
    let dynamic = Dynamic {
        tools: assigned(&agent, &policy).collect(),
        ..Dynamic::default()
    };
    let text = prompt(Some(&task()), &agent, &[], &[], &dynamic);
    let tools = section(&text, "# Tools", "# What to return");
    assert!(
        tools.contains("- Tool a: `cargo test` (Runs the tests. x"),
        "{tools}"
    );
    // The heading, a blank line, the note, a blank line, one tool, a blank line and the next heading.
    assert_eq!(tools.lines().count(), 7, "{tools}");
    assert_eq!(tools.lines().filter(|l| l.starts_with("- ")).count(), 1);
    assert!(!tools.contains("git status"), "not assigned");
    assert!(!tools.contains("git diff"), "disabled");
    assert!(
        tools.len() < 1000,
        "the description is cut: {}",
        tools.len()
    );

    // No tools, no section.
    let plain = prompt(Some(&task()), &agent, &[], &[], &Dynamic::default());
    assert!(!plain.contains("# Tools"));
}

#[test]
fn a_stored_tool_that_is_not_plain_is_refused_when_the_client_is_set_up() {
    let agent = assign(profile(|_| {}), &["t"]);
    for bad in ["x(y)", "ls *", "a;b", "", "a\tb", "a\u{200b}b", "é"] {
        let tools = with_tools(ToolPolicy::default(), vec![tool("t", bad)]);
        assert_eq!(
            refused(Client::ClaudeCode, &agent, &tools),
            "tool_command_invalid",
            "{bad:?}"
        );
        assert_eq!(
            runnable(Client::ClaudeCode, &agent, &tools),
            Err("tool_command_invalid")
        );
    }
}

#[test]
fn a_tool_runs_git_only_as_far_as_the_profile_may() {
    let claude = Client::ClaudeCode;
    let status = |command: &str| with_tools(ToolPolicy::default(), vec![tool("t", command)]);
    let git = |read: bool, commit: bool| {
        assign(
            profile(|i| {
                i.permissions.git.read = read;
                i.permissions.git.commit = commit;
            }),
            &["t"],
        )
    };
    // Reading is allowed, a commit is not unless the profile may commit.
    assert!(controls(claude, &git(true, false), &status("git status")).is_ok());
    assert!(controls(claude, &git(true, false), &status("git diff --stat")).is_ok());
    assert_eq!(
        refused(claude, &git(true, false), &status("git commit -m wip")),
        "tool_git_forbidden"
    );
    assert!(controls(claude, &git(true, true), &status("git commit -m wip")).is_ok());
    // Without git access no git tool runs, however the program is spelled.
    for command in [
        "git status",
        "/usr/bin/git diff",
        "GIT.exe log",
        "env git status",
    ] {
        assert_eq!(
            refused(claude, &git(false, false), &status(command)),
            "tool_git_forbidden",
            "{command}"
        );
    }
    // A push needs the profile's permission.
    for command in ["git push", "git -C . push origin"] {
        assert_eq!(
            refused(claude, &git(true, true), &status(command)),
            "tool_git_forbidden",
            "{command}"
        );
    }
    let pusher = assign(profile(|i| i.permissions.git.push = true), &["t"]);
    let c = controls(claude, &pusher, &status("git push origin HEAD")).unwrap();
    assert!(c.allow.contains(&"Bash(git push origin HEAD)".to_owned()));
    assert!(!c.deny.iter().any(|r| r.starts_with("Bash(git push")));
    assert_eq!(
        runnable(claude, &git(false, false), &status("git status")),
        Err("tool_git_forbidden")
    );
    // Other programs are not Git.
    assert!(controls(claude, &git(false, false), &status("cargo test")).is_ok());
}

#[test]
fn a_pull_request_tool_respects_manual_and_autonomous_permissions() {
    for command in [
        "gh pr create --fill",
        "/usr/bin/gh pr create",
        "GH.exe pr create",
        "env gh pr create --fill",
        "gh --repo owner/project pr create --fill",
    ] {
        let policy = with_tools(ToolPolicy::default(), vec![tool("pr", command)]);
        let mut profile = assign(profile(|_| {}), &["pr"]);
        assert_eq!(
            refused(Client::ClaudeCode, &profile, &policy),
            "tool_git_forbidden",
            "{command}"
        );
        profile.permissions.git.pull_request = true;
        let controls = controls(Client::ClaudeCode, &profile, &policy).unwrap();
        assert!(controls.allow.contains(&format!("Bash({command})")));
    }
    let policy = with_tools(ToolPolicy::default(), vec![tool("pr", "gh pr view")]);
    assert!(
        controls(
            Client::ClaudeCode,
            &assign(profile(|_| {}), &["pr"]),
            &policy
        )
        .is_ok()
    );
}
