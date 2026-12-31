use super::*;
use crate::model::{
    AgentLimits, FilesystemPermissions, GitPermissions, Instructions, ModelPolicy, SecretsMode,
    Tool,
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
            effort: crate::model::ReasoningEffort::Default,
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
                pull_request: false,
            },
            network: net,
            secrets: SecretsMode::None,
            tools: vec![],
            can_ask: false,
            guarded_shell: false,
            load_user_config: false,
            writable_roots: vec![],
        },
        limits: AgentLimits::default(),
        output_schema: String::new(),
        skill_ids: vec![],
        excluded_skill_ids: vec![],
        instruction_ids: Default::default(),
        excluded_instruction_ids: Default::default(),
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
            EffectDecision::PolicyDenied("denied_path")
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
fn a_profile_that_may_push_pushes_as_the_thread_mode_says() {
    let dir = Scratch::new("sess-push");
    let mut profile = test_profile(true, true, true, NetworkMode::Disabled);
    profile.permissions.git.push = true;
    let policy = ToolPolicy {
        denied_commands: vec![],
        ..Default::default()
    };
    let decide = |command: &str, mode| {
        let action = ThreadApprovalAction::ExecCommand {
            command: command.into(),
        };
        evaluate_effect(&action, &profile, &policy, mode, &dir.0)
    };
    let push = "git push origin main";
    assert_eq!(decide(push, PermissionMode::Auto), EffectDecision::Allow);
    assert_eq!(decide(push, PermissionMode::Ask), EffectDecision::Ask);
    assert!(matches!(
        decide(push, PermissionMode::ReadOnly),
        EffectDecision::PolicyDenied(_)
    ));
    assert!(matches!(
        decide("sh -c \"git push\"", PermissionMode::Auto),
        EffectDecision::PolicyDenied(_)
    ));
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

    // Plan mode denies every side effect fail-closed with `plan_mode`, even on a writable profile.
    let delete = ThreadApprovalAction::DeleteFile {
        path: "src/lib.rs".into(),
    };
    let tool = ThreadApprovalAction::ToolCall {
        tool: "custom".into(),
        summary: "run".into(),
    };
    for action in [&write, &delete, &cmd, &net_ok, &tool] {
        assert_eq!(
            evaluate_effect(action, &profile, &policy, PermissionMode::Plan, &dir.0),
            EffectDecision::PolicyDenied("plan_mode"),
            "Plan mode must deny {action:?}"
        );
    }
}

#[test]
fn profile_without_shell_permits_only_assigned_custom_tools() {
    let dir = Scratch::new("sess-tools");
    let profile = test_profile(false, false, false, NetworkMode::Disabled);
    let mut policy = ToolPolicy::default();
    policy.tools.push(Tool {
        id: "tool-test".into(),
        name: "Test".into(),
        description: String::new(),
        command: "cargo test".into(),
        enabled: true,
        agent_ids: vec![profile.id.clone()],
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
        EffectDecision::PolicyDenied("denied_path")
    );
}

fn all_git(mut profile: AgentProfile) -> AgentProfile {
    profile.permissions.git = GitPermissions {
        read: true,
        commit: true,
        push: true,
        pull_request: true,
    };
    profile
}

fn exec(
    command: &str,
    profile: &AgentProfile,
    policy: &ToolPolicy,
    mode: PermissionMode,
) -> EffectDecision {
    let dir = Scratch::new("sess-exec");
    let action = ThreadApprovalAction::ExecCommand {
        command: command.into(),
    };
    evaluate_effect(&action, profile, policy, mode, &dir.0)
}

#[test]
fn nested_shells_and_substitution_are_refused_only_when_they_could_hide_something() {
    let open = all_git(test_profile(true, true, true, NetworkMode::Disabled));
    let no_denies = ToolPolicy {
        denied_commands: vec![],
        ..Default::default()
    };
    for command in [
        "sh -c \"echo hi\"",
        "pwsh -c Get-ChildItem",
        "echo $(whoami)",
        "echo `id`",
    ] {
        assert_eq!(
            exec(command, &open, &no_denies, PermissionMode::Auto),
            EffectDecision::Allow,
            "{command}"
        );
        assert!(matches!(
            exec(command, &open, &ToolPolicy::default(), PermissionMode::Auto),
            EffectDecision::PolicyDenied(_)
        ));
        let mut guarded = open.clone();
        guarded.permissions.guarded_shell = true;
        let mut no_pr = open.clone();
        no_pr.permissions.git.pull_request = false;
        for profile in [guarded, no_pr] {
            assert!(
                matches!(
                    exec(command, &profile, &no_denies, PermissionMode::Auto),
                    EffectDecision::PolicyDenied(_)
                ),
                "{command}"
            );
        }
    }
}

#[test]
fn an_unassigned_tool_call_in_auto_follows_the_escalation_default() {
    let dir = Scratch::new("sess-escalation");
    let profile = test_profile(true, true, true, NetworkMode::Disabled);
    for (escalation, auto) in [
        (Escalation::AutoAllow, EffectDecision::Allow),
        (
            Escalation::AutoDeny,
            EffectDecision::PolicyDenied("tool_denied"),
        ),
        (Escalation::HumanApproval, EffectDecision::Ask),
    ] {
        let policy = ToolPolicy {
            escalation_default: escalation,
            ..Default::default()
        };
        for tool in ["unknown_tool", "codex:apply_patch", "codex:write_stdin"] {
            let action = ThreadApprovalAction::ToolCall {
                tool: tool.into(),
                summary: "a.txt, b.txt".into(),
            };
            let decide = |mode| evaluate_effect(&action, &profile, &policy, mode, &dir.0);
            assert_eq!(decide(PermissionMode::Auto), auto, "{escalation:?} {tool}");
            assert_eq!(decide(PermissionMode::Ask), EffectDecision::Ask);
            assert_eq!(
                decide(PermissionMode::ReadOnly),
                EffectDecision::PolicyDenied("read_only_mode")
            );
        }
    }
}

#[test]
fn a_guarded_shell_asks_before_each_destructive_command_it_recognizes() {
    for command in [
        "rm -rf build",
        "cargo build && del /q out",
        "Remove-Item -Recurse dist",
        "ri dist",
        "rd /s /q dist",
        "git clean -fdx",
        "git reset --hard HEAD~1",
        "git checkout -- src/lib.rs",
        "/usr/bin/shred secrets.txt",
    ] {
        assert!(is_destructive(command), "{command}");
    }
    for command in [
        "cargo test",
        "git status",
        "git reset HEAD~1",
        "git checkout main",
        "echo rm",
    ] {
        assert!(!is_destructive(command), "{command}");
    }

    let mut profile = test_profile(true, true, true, NetworkMode::Disabled);
    let policy = ToolPolicy {
        denied_commands: vec![],
        ..Default::default()
    };
    assert_eq!(
        exec("rm -rf build", &profile, &policy, PermissionMode::Auto),
        EffectDecision::Allow
    );
    profile.permissions.guarded_shell = true;
    assert_eq!(
        exec("rm -rf build", &profile, &policy, PermissionMode::Auto),
        EffectDecision::Ask
    );
    assert_eq!(
        exec("rm -rf build", &profile, &policy, PermissionMode::Ask),
        EffectDecision::Ask
    );
    assert_eq!(
        exec("rm -rf build", &profile, &policy, PermissionMode::ReadOnly),
        EffectDecision::PolicyDenied("read_only_mode")
    );
    assert_eq!(
        exec("cargo test", &profile, &policy, PermissionMode::Auto),
        EffectDecision::Allow
    );
}

#[test]
fn git_rights_let_an_agent_commit_push_and_open_a_pull_request_without_a_shell() {
    let profile = all_git(test_profile(true, true, false, NetworkMode::Disabled));
    let policy = ToolPolicy::default();
    for command in [
        "git add -A",
        "git commit -m \"Add the parser\"",
        "git push origin saio/branch",
        "gh pr create --fill",
    ] {
        assert_eq!(
            exec(command, &profile, &policy, PermissionMode::Auto),
            EffectDecision::Allow,
            "{command}"
        );
        assert_eq!(
            exec(command, &profile, &policy, PermissionMode::Ask),
            EffectDecision::Ask
        );
    }
    // A forced push, a second command or anything that can run more is a plain shell command.
    for command in [
        "git push --force origin main",
        "git push -f",
        "git push --force-with-lease",
        "git push origin +main",
        "git push origin :main",
        "git push --receive-pack=evil",
        "GIT_SSH_COMMAND=evil git push",
        "env git push",
        "git -c core.hooksPath=x commit -m x",
        "git commit -m \"$(id)\"",
        "git add . > out.txt",
        "git status",
    ] {
        assert!(
            matches!(
                exec(command, &profile, &policy, PermissionMode::Auto),
                EffectDecision::PolicyDenied(_)
            ),
            "{command}"
        );
    }
    let mut manual = profile.clone();
    manual.permissions.git = GitPermissions {
        read: true,
        commit: false,
        push: false,
        pull_request: false,
    };
    for (command, code) in [
        ("git commit -m x", "git_commit_denied"),
        ("git add .", "shell_denied"),
        ("git push", "git_push_denied"),
        ("gh pr create --fill", "git_pr_denied"),
    ] {
        assert_eq!(
            exec(command, &manual, &policy, PermissionMode::Auto),
            EffectDecision::PolicyDenied(code),
            "{command}"
        );
    }
    // With a shell, a forced push is one more command the thread mode decides.
    let shell = all_git(test_profile(true, true, true, NetworkMode::Disabled));
    assert_eq!(
        exec("git push --force", &shell, &policy, PermissionMode::Auto),
        EffectDecision::Allow
    );
}

#[test]
fn git_metadata_is_left_to_denied_paths_while_saio_stays_protected() {
    let dir = Scratch::new("sess-git-meta");
    let profile = test_profile(true, true, true, NetworkMode::Disabled);
    let open = ToolPolicy {
        denied_paths: vec![],
        ..Default::default()
    };
    let decide = |path: &str, policy: &ToolPolicy| {
        evaluate_effect(
            &ThreadApprovalAction::WriteFile { path: path.into() },
            &profile,
            policy,
            PermissionMode::Auto,
            &dir.0,
        )
    };
    assert_eq!(
        decide(".git/hooks/pre-commit", &open),
        EffectDecision::Allow
    );
    assert_eq!(
        decide(".git/hooks/pre-commit", &ToolPolicy::default()),
        EffectDecision::PolicyDenied("denied_path")
    );
    assert_eq!(
        decide(".saio/saio.db", &open),
        EffectDecision::PolicyDenied("protected_path")
    );
}

#[test]
fn unc_paths_stay_blocked_on_local_workdirs_and_confined_on_unc_workdirs() {
    let local = Scratch::new("sess-unc-local");
    let profile = test_profile(true, true, true, NetworkMode::Disabled);
    let policy = ToolPolicy::default();

    // On a local workspace, any UNC path is rejected.
    assert_eq!(
        evaluate_effect(
            &ThreadApprovalAction::WriteFile {
                path: r"\\SERVER\share\Project\src\lib.rs".into(),
            },
            &profile,
            &policy,
            PermissionMode::Auto,
            &local.0,
        ),
        EffectDecision::PolicyDenied("outside_workspace")
    );

    // On a UNC workspace, paths strictly inside the same UNC root pass while foreign shares,
    // .saio, and denied_paths are rejected.
    let unc_root = Path::new(r"\\SERVER\share\Project");
    assert_eq!(
        evaluate_effect(
            &ThreadApprovalAction::WriteFile {
                path: r"\\SERVER\share\Project\src\lib.rs".into(),
            },
            &profile,
            &policy,
            PermissionMode::Auto,
            unc_root,
        ),
        EffectDecision::Allow
    );
    assert_eq!(
        evaluate_effect(
            &ThreadApprovalAction::WriteFile {
                path: r"\\OTHER\share\Project\src\lib.rs".into(),
            },
            &profile,
            &policy,
            PermissionMode::Auto,
            unc_root,
        ),
        EffectDecision::PolicyDenied("outside_workspace")
    );
    assert_eq!(
        evaluate_effect(
            &ThreadApprovalAction::WriteFile {
                path: r"\\SERVER\share\Project\.env".into(),
            },
            &profile,
            &policy,
            PermissionMode::Auto,
            unc_root,
        ),
        EffectDecision::PolicyDenied("denied_path")
    );
    assert_eq!(
        evaluate_effect(
            &ThreadApprovalAction::WriteFile {
                path: r"\\SERVER\share\Project\.saio\saio.db".into(),
            },
            &profile,
            &policy,
            PermissionMode::Auto,
            unc_root,
        ),
        EffectDecision::PolicyDenied("protected_path")
    );
    // Device namespaces, parent traversal, and trailing-dot server/share spoofing are rejected.
    for bad in [
        r"\\?\UNC\SERVER\share\Project\src\lib.rs",
        r"\\.\PhysicalDrive0",
        r"\\SERVER\share\Project\src\..\lib.rs",
        r"\\SERVER.\share\Project\src\lib.rs",
        r"\\SERVER\share.\Project\src\lib.rs",
        r"\\SERVER\share\Project\...\lib.rs",
    ] {
        assert_eq!(
            evaluate_effect(
                &ThreadApprovalAction::WriteFile { path: bad.into() },
                &profile,
                &policy,
                PermissionMode::Auto,
                unc_root,
            ),
            EffectDecision::PolicyDenied("outside_workspace"),
            "expected outside_workspace for {bad}"
        );
    }
}
