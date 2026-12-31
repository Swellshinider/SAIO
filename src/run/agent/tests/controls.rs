use super::*;

// ---- What each client can enforce -----------------------------------------------------

#[test]
fn the_providers_of_the_catalog_are_the_clients() {
    for id in [
        "claude-code",
        "codex",
        "antigravity",
        "llama-cpp",
        "lm-studio",
    ] {
        let client = Client::for_provider(id).unwrap();
        assert_eq!(crate::providers::command(id), Some(client.program()));
    }
    assert_eq!(Client::for_provider("lm-studio"), Some(Client::ClaudeCode));
    assert_eq!(Client::for_provider("anthropic"), None);
    assert_eq!(Client::for_provider("openai"), None);
}

#[test]
fn claude_code_reads_with_deny_rules_for_the_policys_paths() {
    let c = controls(Client::ClaudeCode, &profile(|_| {}), &ToolPolicy::default()).unwrap();
    assert_eq!(
        (c.read, c.write, c.shell, c.web),
        (true, false, false, false)
    );
    assert!(c.allow.is_empty());
    // `/etc/**` in the policy is absolute, which the client writes with two slashes.
    for rule in ["Read(//etc/**)", "Read(~/.ssh/**)", "Read(**/.env)"] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
    // Nothing can edit, so there are no edit rules and no shell rules.
    assert!(
        !c.deny
            .iter()
            .any(|r| r.starts_with("Edit(") || r.starts_with("Bash("))
    );
}

#[test]
fn claude_code_writes_without_a_shell_and_the_edit_rules_follow() {
    let writer = profile(|i| i.permissions.filesystem.write = true);
    let c = controls(Client::ClaudeCode, &writer, &ToolPolicy::default()).unwrap();
    assert!(c.write && !c.shell);
    assert!(c.deny.contains(&"Edit(//etc/**)".to_owned()));
    // Edit and write tools cannot delete a file, so `delete` off holds without a shell.
    assert!(!writer.permissions.filesystem.delete);
}

#[test]
fn claude_code_gets_a_shell_only_when_the_profile_may_do_everything_it_can() {
    let c = controls(Client::ClaudeCode, &shell_profile(), &open()).unwrap();
    assert_eq!((c.read, c.write, c.shell, c.web), (true, true, true, true));
    assert_eq!(c.allow, ["Bash", "WebFetch", "WebSearch"]);
    assert!(c.deny.is_empty() || c.deny.iter().all(|r| r.starts_with("Bash(")));

    // The policy's denied commands become shell rules, the command alone and with arguments.
    let denying = policy(|p| {
        *p = open();
        p.denied_commands = vec!["rm -rf /".into(), "sudo *".into()];
    });
    let c = controls(Client::ClaudeCode, &shell_profile(), &denying).unwrap();
    for rule in [
        "Bash(rm -rf /)",
        "Bash(rm -rf / *)",
        "Bash(sudo *)",
        "Bash(sudo)",
        "Bash(git push)",
        "Bash(git push *)",
    ] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
}

#[test]
fn claude_code_refuses_what_its_shell_would_break() {
    let claude = Client::ClaudeCode;
    let shell = |edit: &dyn Fn(&mut AgentInput)| {
        profile(|i| {
            let p = &mut i.permissions;
            p.shell_execute = true;
            p.filesystem.write = true;
            p.filesystem.delete = true;
            p.network = NetworkMode::Unrestricted;
            edit(i);
        })
    };
    let cases: Vec<(AgentProfile, ToolPolicy, Refusal)> = vec![
        (
            shell(&|i| i.permissions.filesystem.write = false),
            open(),
            "shell_writes",
        ),
        (
            shell(&|i| i.permissions.filesystem.delete = false),
            open(),
            "shell_writes",
        ),
        (
            shell(&|i| i.permissions.filesystem.read = false),
            open(),
            "shell_reads",
        ),
        (
            shell(&|i| i.permissions.network = NetworkMode::Disabled),
            open(),
            "shell_network",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.network_mode = NetworkMode::Disabled),
            "shell_network",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.denied_paths = vec!["~/.ssh/**".into()]),
            "shell_paths",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.denied_commands = vec!["x(y)".into()]),
            "denied_command",
        ),
        (
            profile(|i| {
                i.permissions.filesystem.read = false;
            }),
            ToolPolicy::default(),
            "no_tools",
        ),
    ];
    for (profile, policy, why) in cases {
        assert_eq!(refused(claude, &profile, &policy), why);
    }
}

/// Lets a test change a value in a chain.
pub(super) trait Tap: Sized {
    fn tap(mut self, edit: impl FnOnce(&mut Self)) -> Self {
        edit(&mut self);
        self
    }
}

impl Tap for ToolPolicy {}

#[test]
fn what_no_client_can_express_is_refused_for_both() {
    let table: Vec<(AgentProfile, ToolPolicy, Refusal)> = vec![
        (
            profile(|i| i.permissions.secrets = SecretsMode::Selected),
            open(),
            "secrets",
        ),
        (
            profile(|i| i.permissions.secrets = SecretsMode::RuntimeInjected),
            open(),
            "secrets",
        ),
        (
            profile(|i| i.permissions.filesystem.allowed_paths = vec!["src/**".into()]),
            open(),
            "allowed_paths",
        ),
        (
            profile(|i| i.permissions.filesystem.allowed_paths = vec!["**".into(), "docs".into()]),
            open(),
            "allowed_paths",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Allowlist),
            open(),
            "network_hosts",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Restricted),
            open(),
            "network_hosts",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Unrestricted),
            open().tap(|p| p.network_mode = NetworkMode::Allowlist),
            "network_hosts",
        ),
    ];
    for client in [Client::ClaudeCode, Client::Codex, Client::Antigravity] {
        for (profile, policy, why) in &table {
            assert_eq!(refused(client, profile, policy), *why, "{client:?}");
        }
    }
    // The whole worktree, spelled the usual ways, is the one path list that works.
    for paths in [vec!["**"], vec!["./**", " **/* "], vec![""], vec![]] {
        let paths: Vec<String> = paths.into_iter().map(String::from).collect();
        let p = profile(|i| i.permissions.filesystem.allowed_paths = paths);
        assert!(controls(Client::ClaudeCode, &p, &open()).is_ok());
    }
    // A network that is off in either place is off.
    let net = profile(|i| i.permissions.network = NetworkMode::Disabled);
    let c = controls(Client::ClaudeCode, &net, &open()).unwrap();
    assert!(!c.web);
}

#[test]
fn codex_reads_everything_and_the_sandbox_is_all_it_has() {
    let codex = Client::Codex;
    // Its sandbox does not hide files, and it has no path or command rules.
    assert_eq!(
        refused(codex, &profile(|_| {}), &ToolPolicy::default()),
        "denied_paths"
    );
    let paths_only = policy(|p| p.denied_commands.clear());
    assert_eq!(
        refused(codex, &profile(|_| {}), &paths_only),
        "denied_paths"
    );
    assert!(controls(codex, &profile(|_| {}), &open()).is_ok());
    // Denied commands matter only to a profile that has the shell.
    let commands = open().tap(|p| p.denied_commands = vec!["sudo *".into()]);
    assert!(controls(codex, &profile(|_| {}), &commands).is_ok());
    let shell = profile(|i| i.permissions.shell_execute = true);
    assert_eq!(refused(codex, &shell, &commands), "denied_commands");
    assert!(controls(codex, &shell, &open()).is_ok());
    // It cannot be kept from reading, or from deleting while it may write.
    let blind = profile(|i| i.permissions.filesystem.read = false);
    assert_eq!(refused(codex, &blind, &open()), "no_read");
    let no_delete = profile(|i| i.permissions.filesystem.write = true);
    assert_eq!(refused(codex, &no_delete, &open()), "delete_denied");
    let both = profile(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
    });
    assert!(controls(codex, &both, &open()).is_ok());
    // Delete without write changes nothing: the sandbox is read-only then.
    let only_delete = profile(|i| i.permissions.filesystem.delete = true);
    assert!(controls(codex, &only_delete, &open()).is_ok());
}

#[test]
fn a_profile_that_cannot_run_is_refused_with_the_code_that_says_why() {
    let claude = Client::ClaudeCode;
    let policy = ToolPolicy::default();
    assert_eq!(runnable(claude, &profile(|_| {}), &policy), Ok(()));
    let secret = profile(|i| i.permissions.secrets = SecretsMode::Selected);
    assert_eq!(
        runnable(claude, &secret, &policy),
        Err("permission_not_enforceable")
    );
    let mut model = profile(|_| {});
    model.model_policy.model = "opus&calc".into();
    assert_eq!(runnable(claude, &model, &policy), Err("node_not_runnable"));
}

#[test]
fn a_reviewer_has_to_answer_with_a_review_report() {
    let mut reviewer = profile(|_| {});
    reviewer.role = "reviewer".into();
    assert!(needs_review_report(&reviewer));
    reviewer.output_schema = "ReviewReport.v1".into();
    assert!(!needs_review_report(&reviewer));
    reviewer.role = "review_synthesizer".into();
    reviewer.output_schema = "WorkerReport.v1".into();
    assert!(needs_review_report(&reviewer));
    assert!(!needs_review_report(&profile(|_| {})));
}

#[test]
fn model_names_are_plain() {
    for good in [
        "sonnet",
        "opus",
        "claude-sonnet-5-5",
        "gpt-5.1-codex",
        "o3:high",
        "default",
        "openai/gpt-oss-20b",
        "qwen/qwen3-coder@q4_k_m",
        &"m".repeat(128),
    ] {
        assert!(safe_model(good), "{good}");
    }
    for bad in [
        "",
        "a b",
        "a&b",
        "a\"b",
        "%X%",
        "a^b",
        "a\nb",
        "/models/a",
        "@args",
        "a\\b",
        "a;b",
        "é",
        &"m".repeat(129),
    ] {
        assert!(!safe_model(bad), "{bad:?}");
    }
}

#[test]
fn a_guarded_shell_runs_where_the_client_cannot_hold_it_to_the_rules() {
    let claude = Client::ClaudeCode;
    // A reader with a shell, no network and denied paths: refused, unless guarded.
    let reader = profile(|i| i.permissions.shell_execute = true);
    let policy = ToolPolicy::default();
    assert_eq!(refused(claude, &reader, &policy), "shell_writes");
    let mut guarded = reader.clone();
    guarded.permissions.guarded_shell = true;
    let c = controls(claude, &guarded, &policy).unwrap();
    assert!(c.shell && !c.write && !c.web);
    assert!(c.allow.contains(&"Bash".to_owned()));
    // The policy's paths and commands, and the Git rules, stay text rules.
    for rule in [
        "Read(//etc/**)",
        "Bash(sudo *)",
        "Bash(git push *)",
        "Bash(gh pr create *)",
    ] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
    // A writer whose tools could run what it writes.
    let with_tool = |guarded_shell| {
        let mut p = profile(|i| i.permissions.filesystem.write = true);
        p.id = "writer-tooled".into();
        p.permissions.guarded_shell = guarded_shell;
        p
    };
    let tool = Tool {
        id: "t".into(),
        name: "Test".into(),
        description: String::new(),
        command: "cargo test".into(),
        enabled: true,
        agent_ids: vec!["writer-tooled".into()],
    };
    let tools = open().tap(|p| p.tools = vec![tool.clone()]);
    assert_eq!(
        refused(claude, &with_tool(false), &tools),
        "tool_runs_written_code"
    );
    assert!(controls(claude, &with_tool(true), &tools).is_ok());
    // Codex's refusals are its limits, a guard changes none of them.
    let mut blind = profile(|i| i.permissions.filesystem.read = false);
    blind.permissions.guarded_shell = true;
    assert_eq!(refused(Client::Codex, &blind, &open()), "no_read");
}

#[test]
fn codex_cannot_be_kept_from_pushing_once_its_commands_reach_the_network() {
    let codex = Client::Codex;
    let writer = |push: bool| {
        profile(|i| {
            let p = &mut i.permissions;
            p.filesystem.write = true;
            p.filesystem.delete = true;
            p.network = NetworkMode::Unrestricted;
            p.git.push = push;
        })
    };
    assert_eq!(refused(codex, &writer(false), &open()), "git_push");
    assert!(controls(codex, &writer(true), &open()).is_ok());
    // No network, or a read-only sandbox: commands cannot reach a remote.
    let offline = open().tap(|p| p.network_mode = NetworkMode::Disabled);
    assert!(controls(codex, &writer(false), &offline).is_ok());
    let reader = profile(|i| i.permissions.network = NetworkMode::Unrestricted);
    assert!(controls(codex, &reader, &open()).is_ok());
}

#[test]
fn codex_turns_off_only_the_features_the_policy_does_not_keep() {
    let keeping = open().tap(|p| p.codex_features = vec!["hooks".into(), "unknown".into()]);
    let c = controls(Client::Codex, &profile(|_| {}), &keeping).unwrap();
    assert!(!c.codex_off.contains(&"hooks"));
    assert_eq!(c.codex_off.len(), CODEX_OFF.len() - 1);
}

pub(super) fn agy(edit: impl FnOnce(&mut AgentInput)) -> AgentProfile {
    profile(|i| {
        i.model_policy.provider = "antigravity".into();
        i.model_policy.model = "default".into();
        edit(i);
    })
}

#[test]
fn antigravity_says_in_rules_what_differs_from_its_defaults() {
    let client = Client::Antigravity;
    let c = controls(client, &agy(|_| {}), &open()).unwrap();
    assert!(c.allow.is_empty());
    assert_eq!(
        c.deny,
        [
            "write_file(*)",
            "command(*)",
            "read_url(*)",
            "execute_url(*)"
        ]
    );
    let full = agy(|i| {
        let p = &mut i.permissions;
        p.shell_execute = true;
        p.filesystem.write = true;
        p.filesystem.delete = true;
        p.network = NetworkMode::Unrestricted;
    });
    let denying = open().tap(|p| p.denied_commands = vec!["sudo *".into(), "rm -rf /".into()]);
    let c = controls(client, &full, &denying).unwrap();
    assert_eq!(c.allow, ["command(*)", "read_url(*)"]);
    for rule in [
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?sudo([\s;&|)].*)?)",
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?rm -rf /([\s;&|)].*)?)",
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?git push([\s;&|)].*)?)",
    ] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
}

#[test]
fn antigravity_refuses_what_its_rules_cannot_say() {
    let client = Client::Antigravity;
    let reader = agy(|_| {});
    assert_eq!(
        refused(client, &reader, &ToolPolicy::default()),
        "denied_paths"
    );
    let mine = agy(|i| i.permissions.load_user_config = true);
    assert_eq!(refused(client, &mine, &open()), "user_config");
    let shell = agy(|i| i.permissions.shell_execute = true);
    assert_eq!(refused(client, &shell, &open()), "shell_writes");
    let odd = open().tap(|p| p.denied_commands = vec!["a (b)".into()]);
    let mut guarded = shell;
    guarded.permissions.guarded_shell = true;
    assert_eq!(refused(client, &guarded, &odd), "denied_command");
}

#[test]
fn antigravity_runs_only_the_exact_commands_of_the_tools() {
    let mut reader = agy(|_| {});
    let tools = open().tap(|p| {
        p.tools = vec![Tool {
            id: "t".into(),
            name: "Test".into(),
            description: String::new(),
            command: "python -m pytest tests/a+b.py".into(),
            enabled: true,
            agent_ids: vec![reader.id.clone()],
        }]
    });
    let c = controls(Client::Antigravity, &reader, &tools).unwrap();
    assert_eq!(c.allow, [r"command(regex:python -m pytest tests/a\+b\.py)"]);
    assert!(!c.deny.contains(&"command(*)".to_owned()));
    // A workflow step cannot hold the folder a tool runs in, so only a full shell runs there.
    assert_eq!(
        runnable(Client::Antigravity, &reader, &tools),
        Err("permission_not_enforceable")
    );
    assert_eq!(runnable(Client::ClaudeCode, &reader, &tools), Ok(()));
    let mut shell = reader.clone();
    shell.permissions.shell_execute = true;
    shell.permissions.guarded_shell = true;
    assert_eq!(runnable(Client::Antigravity, &shell, &tools), Ok(()));
    reader.permissions.filesystem.write = true;
    assert_eq!(
        refused(Client::Antigravity, &reader, &tools),
        "tool_runs_written_code"
    );
}

#[test]
fn a_local_server_profile_never_loads_the_operators_client_configuration() {
    let local = profile(|i| {
        i.model_policy.provider = "lm-studio".into();
        i.model_policy.model = "qwen3".into();
        i.permissions.load_user_config = true;
    });
    assert_eq!(
        controls(Client::ClaudeCode, &local, &ToolPolicy::default()).unwrap_err(),
        "user_config"
    );
    let mut native = local.clone();
    native.model_policy.provider = "claude-code".into();
    native.model_policy.model = "sonnet".into();
    assert!(controls(Client::ClaudeCode, &native, &ToolPolicy::default()).is_ok());
}

#[test]
fn check_flow_permissions_names_step_agent_and_exact_reason() {
    use crate::model::{FlowNode, NodeKind};

    let restricted = profile(|i| {
        i.name = "Lead Finder".into();
        i.permissions.filesystem.allowed_paths = vec!["leads/**".into()];
    });
    let mut codex_agent = profile(|i| {
        i.name = "Codex Worker".into();
        i.model_policy.provider = "codex".into();
        i.model_policy.model = "default".into();
    });
    codex_agent.id = "codex-w".into();

    let mut n1 = FlowNode::new("find_leads", NodeKind::Agent);
    n1.profile_id = Some(restricted.id.clone());
    let mut n2 = FlowNode::new("codex_step", NodeKind::Agent);
    n2.profile_id = Some(codex_agent.id.clone());
    let nodes = vec![n1, n2];
    let agents = vec![restricted.clone(), codex_agent.clone()];

    // Without a project policy, policy-independent allowed_paths is caught while Codex denied_paths is not.
    let without_policy = check_flow_permissions(&nodes, &agents, None);
    assert_eq!(without_policy.len(), 1);
    assert_eq!(without_policy[0].node_id, "find_leads");
    assert_eq!(without_policy[0].agent_name, "Lead Finder");
    assert_eq!(without_policy[0].reason, "allowed_paths");

    // With default project ToolPolicy (factory denied_paths), both are caught with exact reasons.
    let with_policy = check_flow_permissions(&nodes, &agents, Some(&ToolPolicy::default()));
    assert_eq!(with_policy.len(), 2);
    assert_eq!(with_policy[0].reason, "allowed_paths");
    assert_eq!(with_policy[1].node_id, "codex_step");
    assert_eq!(with_policy[1].agent_name, "Codex Worker");
    assert_eq!(with_policy[1].reason, "denied_paths");
}
