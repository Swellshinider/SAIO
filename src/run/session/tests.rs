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
