use super::controls::agy;
use super::*;

// ---- Command line -------------------------------------------------------------------------

pub(super) fn paths() -> Paths<'static> {
    Paths {
        settings: "../../../runs/r/a-0-1.claude.json",
        schema: "../../../runs/r/a-0-1.schema.json",
        mcp: "../../../runs/r/a-0-1.mcp.json",
        home: "C:/demo/.saio/runs/r/a-0.agy",
        memory: None,
    }
}

pub(super) fn args(
    client: Client,
    profile: &AgentProfile,
    policy: &ToolPolicy,
    inline: bool,
) -> Plan {
    let c = controls(client, profile, policy).unwrap();
    plan(
        client,
        &c,
        profile,
        Some(2.5),
        &paths(),
        inline,
        Ask::default(),
    )
    .unwrap()
}

pub(super) fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

#[test]
fn claude_code_is_started_read_only_with_its_own_controls() {
    let reviewer = profile(|i| i.output_schema = "ReviewReport.v1".into());
    let p = args(Client::ClaudeCode, &reviewer, &ToolPolicy::default(), true);
    let a = &p.args;
    assert_eq!(a[0], "-p");
    assert_eq!(value(a, "--output-format"), Some("stream-json"));
    assert!(a.contains(&"--verbose".to_owned()));
    assert_eq!(value(a, "--model"), Some("sonnet"));
    // The mode is in SAIO's settings file and not a flag, so the client's own report of its
    // mode shows that the file was read.
    assert!(!a.contains(&"--permission-mode".to_owned()));
    let file: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    assert_eq!(file["permissions"]["defaultMode"], "dontAsk");
    assert_eq!(
        p.expect,
        Some(Expect {
            mode: "dontAsk",
            tools: vec!["Read".into(), "Grep".into(), "Glob".into()],
            user_config: false,
            memory: false,
        })
    );
    assert_eq!(value(a, "--permission-prompts"), Some("none"));
    assert_eq!(value(a, "--tools"), Some("Read,Grep,Glob"));
    // No settings source at all: not the user's, the project's or the local ones.
    assert!(a.contains(&"--setting-sources=".to_owned()));
    assert!(!a.contains(&"--setting-sources".to_owned()) && !a.contains(&"user".to_owned()));
    assert_eq!(value(a, "--max-budget-usd"), Some("2.5"));
    for flag in [
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
    ] {
        assert!(a.contains(&flag.to_owned()), "{flag}");
    }
    assert_eq!(value(a, "--settings"), Some(paths().settings));
    // The schema the client is given is the one of the report.
    let schema: serde_json::Value =
        serde_json::from_str(value(a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::schema("ReviewReport.v1").unwrap());
    // The rules are in the file SAIO writes, not in the arguments.
    let settings: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    assert!(settings["permissions"]["deny"].as_array().unwrap().len() >= 3);
    assert!(!a.iter().any(|x| x.contains("Read(") || x.contains("Bash")));
    // No file for a schema the client takes inline.
    assert!(p.schema.is_none());
}

#[test]
fn claude_code_flags_follow_the_permissions() {
    let writer = profile(|i| i.permissions.filesystem.write = true);
    let a = args(Client::ClaudeCode, &writer, &ToolPolicy::default(), false).args;
    let writer_plan = args(Client::ClaudeCode, &writer, &ToolPolicy::default(), false);
    assert_eq!(writer_plan.expect.unwrap().mode, "acceptEdits");
    assert_eq!(value(&a, "--tools"), Some("Read,Grep,Glob,Edit,Write"));
    // Free-form profile, and a shim: no schema argument.
    assert!(!a.contains(&"--json-schema".to_owned()));
    let shell = args(Client::ClaudeCode, &shell_profile(), &open(), true);
    assert_eq!(
        value(&shell.args, "--tools"),
        Some("Read,Grep,Glob,Edit,Write,Bash,WebFetch,WebSearch")
    );
    let settings: serde_json::Value =
        serde_json::from_str(shell.settings.as_ref().unwrap()).unwrap();
    assert_eq!(settings["permissions"]["allow"][0], "Bash");
    // A known report on a shim: no inline schema either.
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let plain = args(Client::ClaudeCode, &known, &ToolPolicy::default(), false).args;
    assert!(!plain.contains(&"--json-schema".to_owned()));
    // No budget, no flag.
    let c = controls(Client::ClaudeCode, &known, &ToolPolicy::default()).unwrap();
    let none = plan(
        Client::ClaudeCode,
        &c,
        &known,
        None,
        &paths(),
        false,
        Ask::default(),
    )
    .unwrap()
    .args;
    assert!(!none.contains(&"--max-budget-usd".to_owned()));
    // A tiny budget is still a budget.
    let tiny = plan(
        Client::ClaudeCode,
        &c,
        &known,
        Some(0.00001),
        &paths(),
        false,
        Ask::default(),
    )
    .unwrap()
    .args;
    assert_eq!(value(&tiny, "--max-budget-usd"), Some("0.00001"));
}

#[test]
fn codex_is_started_with_a_sandbox_and_no_prompts() {
    let reader = codex(|_| {});
    let p = args(Client::Codex, &reader, &open(), true);
    let a = &p.args;
    assert_eq!(a[0], "exec");
    assert_eq!(
        a.last().unwrap(),
        "-",
        "the prompt is read from standard input"
    );
    for flag in [
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--ignore-rules",
        "--skip-git-repo-check",
    ] {
        assert!(a.contains(&flag.to_owned()), "{flag}");
    }
    assert_eq!(value(a, "--sandbox"), Some("read-only"));
    assert!(a.contains(&"approval_policy=never".to_owned()));
    assert!(a.contains(&"web_search=live".to_owned()));
    // The shell tools are turned off without `shell_execute` (as far as the client lets them
    // be), and so is everything else that acts beyond the profile. No model flag for the
    // default model.
    let off = disabled(a);
    for feature in ["shell_tool", "unified_exec"] {
        assert!(off.contains(&feature), "{feature}");
    }
    assert_eq!(off.len(), 18);
    assert!(!a.contains(&"-m".to_owned()));
    assert!(!a.iter().any(|x| x.contains("workspace_write")));
    // A free-form profile has no schema file.
    assert!(!a.contains(&"--output-schema".to_owned()) && p.schema.is_none());

    let mut writer = codex(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
        i.permissions.shell_execute = true;
        i.permissions.git.push = true;
        i.output_schema = "WorkerReport.v1".into();
    });
    writer.model_policy.model = "gpt-5.1".into();
    let p = args(Client::Codex, &writer, &open(), true);
    let a = &p.args;
    assert_eq!(value(a, "--sandbox"), Some("workspace-write"));
    assert_eq!(value(a, "-m"), Some("gpt-5.1"));
    let off = disabled(a);
    assert!(!off.contains(&"shell_tool") && !off.contains(&"unified_exec"));
    assert_eq!(off.len(), 16, "the rest stays off whatever the profile has");
    // The network is on because it is on in the profile and in the policy.
    assert!(a.contains(&"sandbox_workspace_write.network_access=true".to_owned()));
    assert!(a.contains(&"web_search=live".to_owned()));
    for setting in [
        "sandbox_workspace_write.exclude_slash_tmp=true",
        "sandbox_workspace_write.exclude_tmpdir_env_var=true",
    ] {
        assert!(a.contains(&setting.to_owned()), "{setting}");
    }
    assert_eq!(value(a, "--output-schema"), Some(paths().schema));
    let schema: serde_json::Value = serde_json::from_str(p.schema.as_ref().unwrap()).unwrap();
    assert_eq!(schema, report::schema("WorkerReport.v1").unwrap());

    let off = codex(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
    });
    let a = args(
        Client::Codex,
        &off,
        &open().tap(|p| p.network_mode = NetworkMode::Disabled),
        true,
    )
    .args;
    assert!(a.contains(&"sandbox_workspace_write.network_access=false".to_owned()));
    assert!(a.contains(&"web_search=disabled".to_owned()));
}

/// The features a Codex command line turns off.
pub(super) fn disabled(args: &[String]) -> Vec<&str> {
    let mut off = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if arg == "--disable" {
            off.push(args[i + 1].as_str());
        }
    }
    off
}

pub(super) fn codex(edit: impl FnOnce(&mut AgentInput)) -> AgentProfile {
    profile(|i| {
        i.model_policy.provider = "codex".into();
        i.model_policy.model = "default".into();
        i.permissions.network = NetworkMode::Unrestricted;
        edit(i);
    })
}

#[test]
fn nothing_in_the_arguments_is_more_than_plain_text_for_a_shim() {
    // Every combination of tools, for both clients, with the schema left out as for a shim.
    for client in [Client::ClaudeCode, Client::Codex, Client::Antigravity] {
        let first = if client == Client::ClaudeCode { 1 } else { 0 };
        for bits in first..16u32 {
            let c = Controls {
                read: bits & 1 != 0,
                write: bits & 2 != 0,
                shell: bits & 4 != 0,
                web: bits & 8 != 0,
                allow: vec!["Bash".into()],
                deny: vec!["Bash(sudo *)".into()],
                codex_off: CODEX_OFF.to_vec(),
            };
            for schema in [
                "",
                "ManagerAnalysis.v1",
                "WorkerReport.v1",
                "PlanReport.v1",
                "ReviewReport.v1",
            ] {
                let p = profile(|i| i.output_schema = schema.into());
                let plan = plan(
                    client,
                    &c,
                    &p,
                    Some(12.3456),
                    &paths(),
                    false,
                    Ask::default(),
                )
                .unwrap();
                for arg in &plan.args {
                    assert!(shim_safe(arg), "{client:?} {bits} {schema}: {arg:?}");
                }
            }
        }
    }
}

#[test]
fn a_model_name_that_is_not_plain_is_refused_whatever_the_client_is() {
    for model in ["a&b", "a\"b", "%PATH%", "a^b", "a\nb", "x y", ""] {
        let mut p = profile(|_| {});
        p.model_policy.model = model.into();
        for client in [Client::ClaudeCode, Client::Codex, Client::Antigravity] {
            let c = Controls {
                read: true,
                write: false,
                shell: false,
                web: false,
                allow: vec![],
                deny: vec![],
                codex_off: CODEX_OFF.to_vec(),
            };
            for inline in [true, false] {
                let result = plan(client, &c, &p, None, &paths(), inline, Ask::default());
                assert_eq!(result.unwrap_err(), "client_unsafe", "{model:?}");
            }
        }
    }
}

#[test]
fn the_operators_own_configuration_loads_only_when_the_profile_says_so() {
    let mine = |client| {
        let mut p = if client == Client::Codex {
            codex(|_| {})
        } else {
            profile(|_| {})
        };
        p.permissions.load_user_config = true;
        p
    };
    // Claude Code reads the user's settings, MCP servers and commands, and still SAIO's file.
    let p = args(
        Client::ClaudeCode,
        &mine(Client::ClaudeCode),
        &ToolPolicy::default(),
        false,
    );
    assert!(p.args.contains(&"--setting-sources=user".to_owned()));
    assert_eq!(value(&p.args, "--settings"), Some(paths().settings));
    for gone in [
        "--setting-sources=",
        "--strict-mcp-config",
        "--disable-slash-commands",
    ] {
        assert!(!p.args.contains(&gone.to_owned()), "{gone}");
    }
    assert!(p.expect.unwrap().user_config);
    // Codex reads the user's configuration and the repository's rules.
    let a = args(Client::Codex, &mine(Client::Codex), &open(), false).args;
    for gone in ["--ignore-user-config", "--ignore-rules"] {
        assert!(!a.contains(&gone.to_owned()), "{gone}");
    }
    assert!(a.iter().all(|arg| shim_safe(arg)));
}

#[test]
fn codex_writes_extra_folders_only_when_they_are_plain() {
    let writer = |roots: &[&str]| {
        let mut p = codex(|i| {
            i.permissions.filesystem.write = true;
            i.permissions.filesystem.delete = true;
            i.permissions.git.push = true;
        });
        p.permissions.writable_roots = roots.iter().map(|r| (*r).to_owned()).collect();
        p
    };
    let a = args(
        Client::Codex,
        &writer(&["C:/cache", " /tmp/x ", ""]),
        &open(),
        false,
    )
    .args;
    let roots = "sandbox_workspace_write.writable_roots=['C:/cache','/tmp/x']";
    assert!(a.contains(&roots.to_owned()), "{a:?}");
    assert!(shim_safe(roots));
    // None: no setting at all.
    let a = args(Client::Codex, &writer(&[]), &open(), false).args;
    assert!(!a.iter().any(|x| x.contains("writable_roots")));
    for bad in ["C:\\cache", "a b", "x'y", "a]b", "%TEMP%", "a&b"] {
        let p = writer(&[bad]);
        let c = controls(Client::Codex, &p, &open()).unwrap();
        let result = plan(Client::Codex, &c, &p, None, &paths(), false, Ask::default());
        assert_eq!(result.unwrap_err(), "client_unsafe", "{bad:?}");
    }
}

#[test]
fn a_guarded_shell_in_a_workflow_is_denied_destructive_commands() {
    let guarded = profile(|i| {
        i.permissions.shell_execute = true;
        i.permissions.guarded_shell = true;
    });
    let p = args(Client::ClaudeCode, &guarded, &ToolPolicy::default(), false);
    assert_eq!(value(&p.args, "--tools"), Some("Read,Grep,Glob,Bash"));
    let settings: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    let deny: Vec<&str> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r.as_str())
        .collect();
    for rule in [
        "Bash(rm)",
        "Bash(rm *)",
        "Bash(Remove-Item *)",
        "Bash(git reset --hard *)",
        "Bash(git clean *)",
        "Bash(git checkout -- *)",
        "Bash(git push *)",
        "Read(//etc/**)",
    ] {
        assert!(deny.contains(&rule), "{rule}: {deny:?}");
    }
    // Without the guard nothing of the kind is added.
    let plain = args(Client::ClaudeCode, &shell_profile(), &open(), false);
    let settings: serde_json::Value =
        serde_json::from_str(plain.settings.as_ref().unwrap()).unwrap();
    assert!(
        !settings["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("Bash(rm *)"))
    );
}

fn with_memory(client: Client, profile: &AgentProfile, inline: bool, on: bool) -> Plan {
    let server = crate::memory::Server::new(
        std::path::Path::new("/bin/saio"),
        std::path::Path::new("/work/demo"),
    )
    .unwrap();
    let paths = Paths {
        memory: on.then_some(&server),
        ..paths()
    };
    let c = controls(client, profile, &open()).unwrap();
    plan(
        client,
        &c,
        profile,
        Some(2.5),
        &paths,
        inline,
        Ask::default(),
    )
    .unwrap()
}

#[test]
fn claude_code_gets_the_memory_server_only_when_it_is_on() {
    let reviewer = profile(|i| i.output_schema = "ReviewReport.v1".into());
    let off = with_memory(Client::ClaudeCode, &reviewer, true, false);
    assert_eq!(off.mcp, None);
    assert!(!off.args.contains(&"--mcp-config".to_owned()));
    assert_eq!(off.expect.as_ref().map(|e| e.memory), Some(false));

    let on = with_memory(Client::ClaudeCode, &reviewer, true, true);
    assert_eq!(value(&on.args, "--mcp-config"), Some(paths().mcp));
    // The server is not a built-in tool: `--tools` is as it was, and the rest of the line too.
    assert_eq!(value(&on.args, "--tools"), Some("Read,Grep,Glob"));
    let at = on.args.iter().position(|a| a == "--mcp-config").unwrap();
    let mut rest = on.args.clone();
    rest.drain(at..at + 2);
    assert_eq!(rest, off.args);
    assert!(on.args.contains(&"--strict-mcp-config".to_owned()));
    let config: serde_json::Value = serde_json::from_str(on.mcp.as_ref().unwrap()).unwrap();
    assert_eq!(
        config["mcpServers"]["saio_memory"]["args"],
        serde_json::json!(["--memory-mcp", "/work/demo"])
    );
    let settings = |p: &Plan| -> serde_json::Value {
        serde_json::from_str(p.settings.as_ref().unwrap()).unwrap()
    };
    let allow = |p: &Plan| -> Vec<String> {
        serde_json::from_value(settings(p)["permissions"]["allow"].clone()).unwrap()
    };
    assert!(allow(&on).len() > allow(&off).len());
    for tool in crate::memory::claude_tools() {
        assert!(allow(&on).contains(&tool), "{tool}");
        assert!(!allow(&off).contains(&tool), "{tool}");
    }
    // Everything else in the settings is the same.
    assert_eq!(
        settings(&on)["permissions"]["deny"],
        settings(&off)["permissions"]["deny"]
    );
    assert_eq!(on.expect.as_ref().map(|e| e.memory), Some(true));
}

#[test]
fn codex_gets_the_memory_server_as_configuration_overrides() {
    let reader = codex(|_| {});
    let off = with_memory(Client::Codex, &reader, true, false);
    assert!(!off.args.iter().any(|a| a.contains("saio_memory")));
    for inline in [true, false] {
        let on = with_memory(Client::Codex, &reader, inline, true);
        let first = on
            .args
            .iter()
            .position(|a| a.contains("saio_memory"))
            .unwrap();
        // Three `-c` pairs, and the rest of the line as it was.
        let mut rest = on.args.clone();
        let pairs: Vec<String> = rest.drain(first - 1..first + 5).collect();
        assert_eq!(rest, off.args, "{inline}");
        assert_eq!(pairs[0], "-c");
        assert!(pairs[1].starts_with("mcp_servers.saio_memory.command="));
        assert!(pairs[3].starts_with("mcp_servers.saio_memory.args=["));
        assert!(pairs[5].ends_with("default_tools_approval_mode=approve"));
        if !inline {
            assert!(on.args.iter().all(|a| shim_safe(a)), "{:?}", on.args);
        }
    }
}

#[test]
fn codex_refuses_memory_paths_that_cannot_be_passed_safely() {
    let reader = codex(|_| {});
    let controls = controls(Client::Codex, &reader, &open()).unwrap();
    for (command, root, inline) in [
        ("/my bin/saio", "/work/demo", false),
        ("/bin/saio", "/work/my project", false),
        ("/bin/saio", "/work/it's", true),
    ] {
        let server = crate::memory::Server::new(command.as_ref(), root.as_ref()).unwrap();
        let paths = Paths {
            memory: Some(&server),
            ..paths()
        };
        assert_eq!(
            plan(
                Client::Codex,
                &controls,
                &reader,
                None,
                &paths,
                inline,
                Ask::default()
            )
            .unwrap_err(),
            "client_unsafe"
        );
    }
}

#[test]
fn antigravity_is_started_with_a_folder_of_its_own_rules_and_a_hook() {
    let reader = agy(|_| {});
    let p = args(Client::Antigravity, &reader, &open(), true);
    assert_eq!(
        p.args,
        [
            "--gemini_dir=C:/demo/.saio/runs/r/a-0.agy",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ]
    );
    let settings: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    assert_eq!(settings["toolPermission"], "request-review");
    assert_eq!(settings["permissions"]["allow"], serde_json::json!([]));
    let hooks = p.hooks.unwrap();
    assert!(hooks.contains("search_web") && hooks.contains("run_command"));
    assert!(!hooks.contains("view_file"));
    assert_eq!(p.mcp, None);
    let expect = p.expect.unwrap();
    assert_eq!((expect.mode, expect.memory), ("request-review", false));
    assert_eq!(expect.tools, antigravity::known_tools());

    // A model, a schema and the memory tool.
    let mut worker = agy(|i| i.output_schema = "WorkerReport.v1".into());
    worker.model_policy.model = "gemini-4-neon-medium".into();
    let server = crate::memory::Server::new(
        std::path::Path::new("/bin/saio"),
        std::path::Path::new("/work/demo"),
    )
    .unwrap();
    let c = controls(Client::Antigravity, &worker, &open()).unwrap();
    let paths = Paths {
        memory: Some(&server),
        ..paths()
    };
    let ask = Ask::default();
    let p = plan(Client::Antigravity, &c, &worker, None, &paths, true, ask).unwrap();
    assert_eq!(value(&p.args, "--model"), Some("gemini-4-neon-medium"));
    assert_eq!(value(&p.args, "--json-schema"), Some(paths.schema));
    assert!(p.schema.is_some());
    assert!(p.settings.unwrap().contains("mcp(saio_memory/*)"));
    assert!(p.mcp.unwrap().contains("--memory-mcp"));
    assert!(!p.hooks.unwrap().contains("call_mcp_tool"));
}

#[test]
fn a_guarded_antigravity_shell_in_a_workflow_is_denied_destructive_commands() {
    let guarded = agy(|i| {
        i.permissions.shell_execute = true;
        i.permissions.guarded_shell = true;
    });
    let p = args(Client::Antigravity, &guarded, &open(), true);
    let settings = p.settings.unwrap();
    for rule in [
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?rm([\s;&|)].*)?)",
        r"command(regex:(?s)\s*(.*[;&|(\n]\s*)?git clean([\s;&|)].*)?)",
    ] {
        // As the settings file writes it: a JSON string.
        let written = serde_json::to_string(rule).unwrap();
        assert!(settings.contains(&written), "{rule}: {settings}");
    }
}

#[test]
fn reasoning_effort_is_passed_per_client_and_stays_shim_safe() {
    use crate::model::ReasoningEffort;

    // Claude Code: omitted on Default, passed as `--effort <level>` when set, omitted on local.
    let default_claude = profile(|_| {});
    let p = args(
        Client::ClaudeCode,
        &default_claude,
        &ToolPolicy::default(),
        false,
    );
    assert!(!p.args.contains(&"--effort".to_owned()));

    let high_claude = profile(|i| i.model_policy.effort = ReasoningEffort::Max);
    let p = args(
        Client::ClaudeCode,
        &high_claude,
        &ToolPolicy::default(),
        false,
    );
    assert_eq!(value(&p.args, "--effort"), Some("max"));
    assert!(p.args.iter().all(|a| shim_safe(a)));

    let mut local_claude = profile(|i| {
        i.model_policy.provider = "llama-cpp".into();
        i.model_policy.model = "qwen3-coder".into();
    });
    local_claude.model_policy.effort = ReasoningEffort::High;
    let p = args(
        Client::ClaudeCode,
        &local_claude,
        &ToolPolicy::default(),
        false,
    );
    assert!(!p.args.contains(&"--effort".to_owned()));

    // Codex: omitted on Default, passed as `-c model_reasoning_effort=<level>` when set.
    let default_codex = codex(|_| {});
    let p = args(Client::Codex, &default_codex, &open(), false);
    assert!(
        !p.args
            .iter()
            .any(|a| a.starts_with("model_reasoning_effort="))
    );

    let xhigh_codex = codex(|i| i.model_policy.effort = ReasoningEffort::XHigh);
    let p = args(Client::Codex, &xhigh_codex, &open(), false);
    assert!(p.args.contains(&"model_reasoning_effort=xhigh".to_owned()));
    assert!(p.args.iter().all(|a| shim_safe(a)));

    // Antigravity: grouped model resolves to effort-suffixed native model ID.
    let agy_neon = agy(|i| {
        i.model_policy.model = "gemini-4-neon".into();
        i.model_policy.effort = ReasoningEffort::High;
    });
    let p = args(Client::Antigravity, &agy_neon, &open(), false);
    assert_eq!(value(&p.args, "--model"), Some("gemini-4-neon-high"));
    assert!(p.args.iter().all(|a| shim_safe(a)));
}
