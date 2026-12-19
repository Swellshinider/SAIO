use super::*;

#[test]
fn pull_request_merges_use_the_immediate_endpoint_and_require_a_confirmed_merge() {
    for (reply, exit, expected) in [
        (r#"{"merged":true}"#, 0, Ok(())),
        (r#"{"merged":false}"#, 0, Err("pr_merge_failed")),
        (r#"{"status":"enqueued"}"#, 0, Err("pr_merge_failed")),
        ("not json", 0, Err("pr_merge_failed")),
        // Required checks or a merge queue refuse the synchronous merge.
        (
            r#"{"message":"Method Not Allowed"}"#,
            1,
            Err("pr_merge_failed"),
        ),
        // A remote head that moved since the lookup cannot be merged.
        (
            r#"{"message":"Head branch was modified"}"#,
            1,
            Err("pr_merge_failed"),
        ),
        (r#"{"merged":true}"#, 1, Err("pr_merge_failed")),
    ] {
        let host = if exit == 0 {
            "github.com"
        } else {
            "github.example.com"
        };
        let fx = Fx::new(
            "gh",
            &format!(
                "argv\nsay {{\"number\":4,\"url\":\"https://{host}/owner/repo/pull/4\"}}\n---\nargv\nsay {reply}\nexit {exit}"
            ),
        );
        let config = fx.bin.0.join("gitconfig");
        fs::write(&config, "").unwrap();
        let hooks = fx.bin.0.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            std::iter::once(fx.bin.0.clone()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let git = crate::run::git::Git::with_hooks(&fx.root.0, hooks.clone())
            .with_path(path)
            .with_env("GIT_CONFIG_GLOBAL", &config)
            .with_env("GIT_CONFIG_SYSTEM", &config)
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
        let branch = "saio/run-1/work";
        for args in [
            vec!["init", "-q", "-b", branch],
            vec!["commit", "-q", "--allow-empty", "-m", "fixture"],
            vec![
                "remote",
                "add",
                "origin",
                &format!("https://{host}/owner/repo.git"),
            ],
        ] {
            let output = Command::new("git")
                .args(["-c", &format!("core.hooksPath={}", hooks.display())])
                .args(args)
                .current_dir(&fx.root.0)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_SYSTEM", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        let tip = git.head().unwrap();
        let merged = git.merge_pull_request(branch, crate::model::MergeMethod::Merge);
        assert_eq!(merged, expected, "{reply}, {exit}");
        let lookup: Vec<String> = fx.saw("argv-0.txt").lines().map(str::to_owned).collect();
        assert_eq!(lookup, ["pr", "view", branch, "--json", "number,url"]);
        let request: Vec<String> = fx.saw("argv-1.txt").lines().map(str::to_owned).collect();
        assert_eq!(
            request,
            [
                "api",
                "--hostname",
                host,
                "--method",
                "PUT",
                "repos/{owner}/{repo}/pulls/4/merge",
                "--raw-field",
                "merge_method=merge",
                "--raw-field",
                &format!("sha={tip}")
            ]
        );
        assert_eq!(fx.saw("calls.txt"), "2");
    }
}

// ---- Running a client -------------------------------------------------------------------

#[test]
fn a_client_runs_in_the_worktree_and_the_prompt_is_on_stdin_only() {
    let report = worker_report("Did it");
    let fx = Fx::claude(&format!(
        "stdin\nargv\ncwd\nsay {{\"type\":\"system\",\"subtype\":\"notice\"}}\n{}\nexit 0",
        claude_result(&report)
    ));
    let mut profile = with_schema("WorkerReport.v1");
    profile.model_policy.model = "sonnet".into();
    let result = fx.backend.run_agent(&fx.job(profile)).unwrap();

    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    assert!(!argv.contains("PROMPT-CANARY"), "{argv}");
    assert!(!argv.contains("do the thing"), "{argv}");
    assert!(argv.lines().any(|a| a == "stream-json"));
    assert_eq!(
        normal(Path::new(fx.saw("cwd-0.txt").trim())),
        normal(&fx.work)
    );
    // Cost and tokens are what the client reported. Cache reads are not counted.
    assert_eq!(result.cost_usd, Some(0.25));
    assert_eq!(result.tokens, Some(16));
    assert_eq!(result.verdict, None);
    let stored = result.report.unwrap();
    assert!(stored.contains("Did it") && !stored.contains('\n'));
    // The log has what the client printed, one JSON value per line.
    let log = fx.log();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(
        log.lines()
            .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok())
    );
    // And the files the client was told to read are SAIO's, next to the log.
    let settings =
        fs::read_to_string(fx.root.0.join(".saio/runs/run-1/a-0-1.claude.json")).unwrap();
    assert!(settings.contains("\"permissions\""));
}

#[test]
fn a_review_report_sets_the_verdict() {
    let fx = Fx::claude(&format!(
        "{}\nexit 0",
        claude_result(&review_report("changes_requested"))
    ));
    let profile = profile("reviewer", |i| i.output_schema = "ReviewReport.v1".into());
    let result = fx.backend.run_agent(&fx.job(profile)).unwrap();
    assert_eq!(result.verdict, Some(Verdict::ChangesRequested));
}

#[test]
fn structured_output_from_the_client_is_the_report() {
    let event = json!({"type": "result", "subtype": "success", "is_error": false,
        "result": "", "structured_output": serde_json::from_str::<serde_json::Value>(&worker_report("S")).unwrap(),
        "total_cost_usd": 0.1, "usage": {"input_tokens": 1, "output_tokens": 1}});
    let fx = Fx::claude(&format!("say {event}\nexit 0"));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("\"summary\":\"S\""));
}

#[test]
fn a_free_form_profile_keeps_the_final_message_as_text() {
    let fx = Fx::claude(&format!(
        "{}\nexit 0",
        claude_result("All done. Nothing to report.")
    ));
    let result = fx.backend.run_agent(&fx.job(reader())).unwrap();
    assert_eq!(
        result.report.as_deref(),
        Some("All done. Nothing to report.")
    );
    assert_eq!(result.verdict, None);
}

#[test]
fn a_report_that_does_not_fit_fails_the_node_with_invalid_report() {
    let wrong_version = worker_report("x").replace("WorkerReport.v1", "WorkerReport.v2");
    let extra = worker_report("x").replace('}', ",\"extra\":1}");
    for text in [
        "not json at all",
        wrong_version.as_str(),
        extra.as_str(),
        "{}",
    ] {
        let fx = Fx::claude(&format!("{}\nexit 0", claude_result(text)));
        let result = fx
            .backend
            .run_agent(&fx.job(with_schema("WorkerReport.v1")));
        assert_eq!(result.unwrap_err(), "invalid_report", "{text}");
    }
    // No final message at all is the same.
    let fx =
        Fx::claude("say {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\nexit 0");
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")));
    assert_eq!(result.unwrap_err(), "invalid_report");
    // A reviewer that is not asked for a review report cannot gate the run.
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("approved")));
    let result = fx.backend.run_agent(&fx.job(profile("reviewer", |_| {})));
    assert_eq!(result.unwrap_err(), "invalid_report");
    assert_eq!(fx.saw("calls.txt"), "", "the client was not even started");
}

#[test]
fn a_client_that_fails_is_client_failed() {
    for scenario in [
        "exit 3".to_owned(),
        // `is_error` with the subtype `success`, as an expired sign-in answers.
        "say {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"Not logged in\"}\nexit 1".to_owned(),
        // Exit 0 without ever saying it finished.
        "say {\"type\":\"system\"}\nexit 0".to_owned(),
        format!("{}\nexit 2", claude_result("fine")),
    ] {
        let fx = Fx::claude(&scenario);
        let result = fx.backend.run_agent(&fx.job(reader()));
        assert_eq!(result.unwrap_err(), "client_failed", "{scenario}");
    }
}

#[test]
fn the_client_budget_cap_is_its_own_failure() {
    let fx = Fx::claude(
        "say {\"type\":\"result\",\"subtype\":\"error_max_budget_usd\",\"is_error\":true}\nexit 1",
    );
    let result = fx.backend.run_agent(&fx.job(reader()));
    assert_eq!(result.unwrap_err(), "budget_exceeded");
}

#[test]
fn codex_is_started_with_its_own_flags_and_read() {
    let report = worker_report("Codex did it");
    let fx = Fx::new(
        "codex",
        &format!("stdin\nargv\n{}\nexit 0", codex_result(&report)),
    );
    let mut job = fx.job(codex_profile(|i| {
        i.output_schema = "WorkerReport.v1".into()
    }));
    job.policy = open_policy();
    let result = fx.backend.run_agent(&job).unwrap();
    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    assert!(argv.lines().next() == Some("exec"));
    assert!(argv.lines().any(|a| a == "--output-schema"));
    assert!(!argv.contains("PROMPT-CANARY"));
    // Input and output tokens. Cached input is part of the input.
    assert_eq!((result.tokens, result.cost_usd), (Some(120), None));
    assert!(result.report.unwrap().contains("Codex did it"));
    let schema = fs::read_to_string(fx.root.0.join(".saio/runs/run-1/a-0-1.schema.json")).unwrap();
    assert!(schema.contains("WorkerReport.v1"));
    // A retry of the connection is not a failure. A failed turn is.
    let fx = Fx::new(
        "codex",
        "say {\"type\":\"error\",\"message\":\"Reconnecting... 1/5\"}\nsay {\"type\":\"turn.failed\",\"error\":{\"message\":\"x\"}}\nexit 1",
    );
    let mut job = fx.job(codex_profile(|_| {}));
    job.policy = open_policy();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "client_failed");
}

#[test]
fn what_the_client_cannot_enforce_is_not_started_at_all() {
    let fx = Fx::claude("stdin\nexit 0");
    let secrets = profile("worker", |i| i.permissions.secrets = SecretsMode::Selected);
    assert_eq!(
        fx.backend.run_agent(&fx.job(secrets)).unwrap_err(),
        "permission_not_enforceable"
    );
    // Codex cannot express the default policy's denied paths.
    let fx = Fx::new("codex", "stdin\nexit 0");
    let result = fx.backend.run_agent(&fx.job(codex_profile(|_| {})));
    assert_eq!(result.unwrap_err(), "permission_not_enforceable");
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn the_environment_is_the_allowlist_and_nothing_else() {
    let fx = Fx::claude(&format!("env\n{}\nexit 0", claude_result("ok")));
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    let names: Vec<String> = fx.saw("env-0.txt").lines().map(str::to_owned).collect();
    assert!(!names.is_empty());
    let allowed: Vec<String> = INHERIT
        .iter()
        .chain(INHERIT_CLAUDE)
        .chain(INHERIT_CLIENT)
        .chain(&["PATH", "NoDefaultCurrentDirectoryInExePath", "NO_COLOR"])
        .map(|n| n.to_ascii_lowercase())
        .collect();
    for name in &names {
        assert!(
            allowed.contains(&name.to_ascii_lowercase()),
            "{name} is not on the allowlist"
        );
    }
    for banned in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "NODE_OPTIONS",
        "SSH_AUTH_SOCK",
    ] {
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case(banned)),
            "{banned}"
        );
    }
    assert!(
        !names
            .iter()
            .any(|n| n.to_ascii_uppercase().starts_with("GIT_"))
    );
}

#[test]
fn the_environment_builder_drops_what_is_not_listed() {
    let parent = [
        ("HOME", "/home/me"),
        ("GH_TOKEN", "ghp_canary"),
        ("GITHUB_TOKEN", "canary"),
        ("ANTHROPIC_API_KEY", "sk-ant-canary"),
        ("OPENAI_API_KEY", "sk-canary"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_SSH_COMMAND", "evil"),
        ("NODE_OPTIONS", "--require evil.js"),
        ("LD_PRELOAD", "evil.so"),
        ("SAIO_CANARY_SECRET", "canary"),
        ("CLAUDE_CONFIG_DIR", "/home/me/.claude"),
        ("CODEX_HOME", "/home/me/.codex"),
        ("HTTPS_PROXY", "http://user:proxy-password@proxy:3128"),
        ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
    ];
    let lookup = |name: &str| {
        parent
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| OsString::from(v))
    };
    let names = |env: Vec<(OsString, OsString)>| -> Vec<String> {
        env.into_iter()
            .map(|(n, _)| n.to_string_lossy().into_owned())
            .collect()
    };
    let claude = names(child_env(
        &lookup,
        Some("/usr/bin".into()),
        Some(Client::ClaudeCode),
        false,
        &[],
    ));
    assert!(claude.contains(&"CLAUDE_CONFIG_DIR".to_owned()));
    assert!(!claude.contains(&"CODEX_HOME".to_owned()));
    let codex = names(child_env(&lookup, None, Some(Client::Codex), false, &[]));
    assert!(codex.contains(&"CODEX_HOME".to_owned()));
    assert!(!codex.contains(&"CLAUDE_CONFIG_DIR".to_owned()));
    assert!(
        !codex.contains(&"PATH".to_owned()),
        "no PATH when there is none"
    );
    let plain = names(child_env(&lookup, None, None, false, &[]));
    // Only a profile that may push reaches the SSH agent, and never a token.
    assert!(!plain.contains(&"SSH_AUTH_SOCK".to_owned()));
    let pushing = names(child_env(
        &lookup,
        None,
        Some(Client::ClaudeCode),
        true,
        &[],
    ));
    assert!(pushing.contains(&"SSH_AUTH_SOCK".to_owned()));
    assert!(!pushing.contains(&"GH_TOKEN".to_owned()));
    for kept in [
        "HOME",
        "HTTPS_PROXY",
        "NO_COLOR",
        "NoDefaultCurrentDirectoryInExePath",
    ] {
        assert!(plain.contains(&kept.to_owned()), "{kept}");
    }
    for dropped in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "GIT_CONFIG_COUNT",
        "GIT_SSH_COMMAND",
        "NODE_OPTIONS",
        "LD_PRELOAD",
        "SAIO_CANARY_SECRET",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
    ] {
        assert!(!plain.contains(&dropped.to_owned()), "{dropped}");
    }
    // A proxy address with a password is a value the log must never hold.
    let env = child_env(&lookup, None, None, false, &[]);
    assert_eq!(
        secret_values(&env),
        vec!["http://user:proxy-password@proxy:3128".to_owned()]
    );
}

#[test]
fn the_policy_adds_variables_by_name_and_a_secret_one_is_still_redacted() {
    let parent = [
        ("HOME", "/h"),
        ("JAVA_HOME", "/opt/java"),
        ("MY_API_TOKEN", "canary-token-value"),
        ("PATH", "/project/bin"),
        ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
    ];
    let lookup = |name: &str| {
        parent
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| OsString::from(v))
    };
    let names: Vec<String> = [
        "JAVA_HOME",
        " MY_API_TOKEN ",
        "PATH",
        "home",
        "A B",
        "1X",
        "UNSET",
    ]
    .map(String::from)
    .to_vec();
    let env = child_env(&lookup, None, Some(Client::Codex), false, &names);
    let got: Vec<String> = env
        .iter()
        .map(|(n, _)| n.to_string_lossy().into_owned())
        .collect();
    assert!(got.contains(&"JAVA_HOME".to_owned()));
    assert!(got.contains(&"MY_API_TOKEN".to_owned()));
    // SAIO's own PATH stays, a listed name is not doubled, and what is not a name is skipped.
    assert!(!got.contains(&"PATH".to_owned()));
    assert_eq!(
        got.iter()
            .filter(|n| n.eq_ignore_ascii_case("HOME"))
            .count(),
        1
    );
    assert!(!got.iter().any(|n| n == "A B" || n == "1X" || n == "UNSET"));
    assert!(secret_values(&env).contains(&"canary-token-value".to_owned()));
    // A profile that may only open a pull request still reaches the remote.
    let mut pr = profile("coder", |_| {});
    assert!(!pushes(&pr));
    pr.permissions.git.pull_request = true;
    assert!(pushes(&pr));
}

#[test]
fn nothing_secret_looking_reaches_the_log_or_the_stored_report() {
    let secret_report = json!({"version": "WorkerReport.v1", "changed_paths": [],
        "summary": "key sk-ant-api03-CanaryCanaryCanary1234 and password=hunter2hunter2",
        "notes": "Authorization: Bearer canarycanarycanary"})
    .to_string();
    let fx = Fx::claude(&format!(
        "say {{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"token=abcdef1234567890 and ghp_abcdefghijklmnopqrstuvwxyz0123456789\"}}]}}}}\n\
         say {{\"api_key\":\"sk-ant-api03-CanaryCanaryCanary1234\"}}\n\
         say plain text with Authorization: Bearer canarycanarycanary in it\n\
         err stderr says password: hunter2hunter2\n\
         {}\nexit 0",
        claude_result(&secret_report)
    ));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    let log = fx.log();
    for canary in [
        "CanaryCanaryCanary1234",
        "hunter2hunter2",
        "canarycanarycanary",
        "abcdef1234567890",
        "abcdefghijklmnopqrstuvwxyz0123456789",
    ] {
        assert!(!log.contains(canary), "{canary} is in the log: {log}");
        assert!(
            !result.report.as_ref().unwrap().contains(canary),
            "{canary}"
        );
    }
    assert!(log.contains("[redacted]"));
    // Still one JSON value per line, with the lines that are not JSON wrapped.
    assert!(
        log.lines()
            .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok()),
        "{log}"
    );
    assert!(log.contains("\"saio\":\"text\""));
    // And the cost is still read, because events are read before they are redacted.
    assert_eq!(result.cost_usd, Some(0.25));
}

#[test]
fn partial_lines_invalid_utf8_and_huge_lines_are_survived() {
    let report = worker_report("end");
    let result_event = claude_result(&report).replacen("say ", "", 1);
    // The result is the last line and has no line break; before it, bytes that are
    // not UTF-8 and one line of three million characters.
    let fx = Fx::claude(&format!(
        "hex ff fe 41 0a\nflood 1 3000000\nflood 3 100\nraw {result_event}"
    ));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("end"));
    let log = fx.log();
    assert!(log.len() < 100_000, "{} bytes", log.len());
    assert!(log.contains("\"cut\":true"));
    assert!(log.contains('\u{fffd}'));
}

#[test]
fn a_client_that_never_reads_its_input_is_not_waited_on() {
    // A prompt far larger than a pipe, and a client that exits at once.
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let mut job = fx.job(reader());
    job.prompt = "p".repeat(4 * 1024 * 1024);
    assert!(fx.backend.run_agent(&job).is_ok());
}

#[test]
fn a_client_that_hangs_is_stopped_at_the_timeout() {
    let fx = Fx::claude("hang");
    let mut job = fx.job(reader());
    job.timeout_seconds = Some(1);
    let started = Instant::now();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "timeout");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_stop_ends_the_client_and_everything_it_started() {
    let fx = Fx::claude("child\nsay {\"type\":\"system\"}\nsleep 60000");
    let mut job = fx.job(reader());
    job.timeout_seconds = None;
    let cancel = job.cancel.clone();
    let backend = Arc::new(fx.backend);
    let runner = {
        let backend = backend.clone();
        std::thread::spawn(move || backend.run_agent(&job))
    };
    let pid_file = fx.bin.0.join("child.pid");
    eventually("the client started its child", || {
        assert!(!runner.is_finished(), "the client ended early");
        fs::read_to_string(&pid_file).is_ok_and(|t| t.trim().parse::<u32>().is_ok())
    });
    let pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let child_started = pid_alive(pid);
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(runner.join().unwrap().unwrap_err(), "cancelled");
    assert!(child_started);
    eventually("the child is gone", || !pid_alive(pid));
}

#[test]
fn a_stop_that_came_first_starts_nothing() {
    let fx = Fx::claude("stdin\nexit 0");
    let job = fx.job(reader());
    job.cancel.store(true, Ordering::SeqCst);
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "cancelled");
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn the_profile_limits_stop_a_client_that_goes_on_calling_tools() {
    let tool = |n: u32| {
        format!(
            r#"say {{"type":"assistant","message":{{"id":"m{n}","usage":{{"input_tokens":5,"output_tokens":1}},"content":[{{"type":"tool_use","id":"t{n}","name":"Read"}}]}}}}"#
        )
    };
    let script = format!("{}\n{}\n{}\n{}\nhang", tool(1), tool(2), tool(3), tool(4));
    let fx = Fx::claude(&script);
    let mut profile = reader();
    profile.limits.max_tool_calls = Some(2);
    let started = Instant::now();
    let failure = fx.backend.run_agent(&fx.job(profile)).unwrap_err();
    assert_eq!(failure, "limit_exceeded");
    // What the messages used before it was stopped is not lost, and no cost was reported.
    assert!(failure.tokens.unwrap() >= 18, "{failure:?}");
    assert_eq!(failure.cost_usd, None);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_successful_exit_cannot_hide_a_tool_call_over_the_limit() {
    let result = claude_result("done");
    let tool = r#"say {"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Read"}]}}"#;
    let fx = Fx::claude(&format!("{tool}\n{result}"));
    let mut job = fx.job(reader());
    job.profile.limits.max_tool_calls = Some(0);
    let failure = fx.backend.run_agent(&job).unwrap_err();
    assert_eq!(failure, "limit_exceeded");
    assert_eq!(failure.usage.tool_calls, 1);
}

#[test]
fn a_client_planted_in_the_project_is_never_used() {
    let fx = Fx::claude("stdin\nexit 0");
    // The PATH names a folder inside the project, and a relative one.
    let inside = fx.root.0.join("tools");
    fs::create_dir_all(&inside).unwrap();
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&inside.join(name));
    let path = std::env::join_paths([inside, PathBuf::from("tools")]).unwrap();
    let backend = RealBackend::new(&fx.root.0).with_path(path);
    assert_eq!(
        backend.run_agent(&fx.job(reader())).unwrap_err(),
        "client_missing"
    );
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn a_link_where_the_logs_go_is_refused() {
    let fx = Fx::claude("stdin\nexit 0");
    let elsewhere = Scratch::new("agent-elsewhere");
    let runs = fx.root.0.join(".saio/runs");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&elsewhere.0, &runs).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&elsewhere.0, &runs).is_ok();
    if !linked {
        return; // this account may not make links
    }
    assert_eq!(
        fx.backend.run_agent(&fx.job(reader())).unwrap_err(),
        "log_failed"
    );
    assert_eq!(fs::read_dir(&elsewhere.0).unwrap().count(), 0);
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn a_log_is_never_written_through_a_link_planted_at_its_name() {
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let target = Scratch::new("agent-target");
    let secret = target.0.join("precious.txt");
    fs::write(&secret, "keep").unwrap();
    let dir = fx.root.0.join(".saio/runs/run-1");
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join("a-0-1.jsonl");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&secret, &log).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&secret, &log).is_ok();
    if !linked {
        return;
    }
    // A link at the file's name is not followed: the start fails, the file is untouched.
    assert!(fx.backend.run_agent(&fx.job(reader())).is_err());
    assert_eq!(fs::read_to_string(&secret).unwrap(), "keep");
}

#[test]
fn a_log_left_by_an_earlier_start_of_the_same_number_is_replaced() {
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let dir = fx.root.0.join(".saio/runs/run-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a-0-1.jsonl"), "old\n").unwrap();
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    assert!(!fx.log().contains("old"));
}

#[test]
fn a_worktree_outside_the_layout_is_refused() {
    let fx = Fx::claude("stdin\nexit 0");
    let mut job = fx.job(reader());
    job.workdir = fx.root.0.clone();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");
    let mut job = fx.job(reader());
    job.run_id = "other".into();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");
    for bad in ["../x", "a b", "A", "a&b"] {
        let mut job = fx.job(reader());
        job.node_id = bad.into();
        assert_eq!(
            fx.backend.run_agent(&job).unwrap_err(),
            "client_unsafe",
            "{bad}"
        );
    }
}

#[test]
fn read_only_root_opt_in_allows_strictly_read_only_root_only() {
    let pick = serde_json::json!({
        "version": crate::run::report::TASK_PICK,
        "task_id": "t-1234",
        "reason": "Highest priority",
    })
    .to_string();
    let fx = Fx::claude(&format!("cwd\nargv\n{}\nexit 0", claude_result(&pick)));

    // Opt-in + strictly read-only profile + root workdir succeeds, runs in root, and writes run
    // files under `.saio/runs/` via relative path `.saio/runs/...`.
    let mut profile = reader();
    profile.output_schema = crate::run::report::TASK_PICK.into();
    let mut job = fx.job(profile);
    job.workdir = fx.root.0.clone();
    job.read_only_root = true;
    let res = fx.backend.run_agent(&job).unwrap();
    assert!(res.report.as_deref().unwrap_or_default().contains("t-1234"));
    assert_eq!(
        normal(Path::new(fx.saw("cwd-0.txt").trim())),
        normal(&fx.root.0)
    );
    assert!(
        fx.saw("argv-0.txt")
            .contains(".saio/runs/run-1/a-0-1.claude.json")
    );

    // Opt-in with a mutating profile is still refused fail-closed.
    let mut mutating = reader();
    mutating.permissions.filesystem.write = true;
    let mut job = fx.job(mutating);
    job.workdir = fx.root.0.clone();
    job.read_only_root = true;
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");

    // Opt-in with a workdir outside the project root is still refused fail-closed.
    let outside = Scratch::new("outside-root");
    let mut job = fx.job(reader());
    job.workdir = outside.0.clone();
    job.read_only_root = true;
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");
}

#[test]
fn a_model_name_with_shell_syntax_never_reaches_a_client() {
    let fx = Fx::claude("stdin\nexit 0");
    for model in [
        "x&calc",
        "x\"y",
        "%PATH%",
        "a^b",
        "a\nb",
        "a|b",
        "a b",
        "a;b",
        "$(x)",
        "`x`",
        "",
        "a>b",
        "x'y",
        "..\\x",
        &"m".repeat(129),
    ] {
        let mut profile = reader();
        profile.model_policy.model = model.into();
        let result = fx.backend.run_agent(&fx.job(profile));
        assert_eq!(result.unwrap_err(), "client_unsafe", "{model:?}");
        assert!(!agent::safe_model(model), "{model:?}");
    }
    assert_eq!(fx.saw("calls.txt"), "");
}

#[cfg(windows)]
#[test]
fn an_npm_shim_gets_plain_arguments_only_and_still_runs() {
    // Only a `.cmd` on the PATH, as with an npm-installed client.
    let (root, bin) = (Scratch::new("shim-root"), Scratch::new("shim-bin"));
    put_fake(&bin.0.join("fake.exe"));
    fs::write(
        bin.0.join("claude.cmd"),
        "@ECHO off\r\n\"%~dp0fake.exe\" %*\r\n",
    )
    .unwrap();
    let report = worker_report("via shim");
    fs::write(
        bin.0.join("scenario.txt"),
        format!("init\nstdin\nargv\n{}\nexit 0", claude_result(&report)),
    )
    .unwrap();
    let work = root.0.join(".saio/worktrees/run-1/a-0");
    fs::create_dir_all(&work).unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let fx = Fx {
        root,
        bin,
        work,
        backend,
    };
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("via shim"));
    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    // The inline schema needs quotes, which a shim cannot be trusted with.
    assert!(!argv.contains("--json-schema"), "{argv}");
    assert!(argv.lines().all(agent::shim_safe), "{argv}");
}

#[test]
fn antigravity_gets_a_folder_of_rules_and_the_prompt_as_one_line() {
    let init = json!({"event": "init", "conversation_id": "c-1",
        "init": {"permission_mode": "request-review", "tools": ["view_file"]}});
    let done = json!({"event": "result", "result": {"status": "SUCCESS",
        "response": "done", "usage": {"total_tokens": 7}}});
    let fx = Fx::new("agy", &format!("argv\nstdin\nsay {init}\nsay {done}"));
    let mut job = fx.job(profile("worker", |i| {
        i.model_policy.provider = "antigravity".into();
        i.model_policy.model = "default".into();
        i.output_schema = "free".into();
    }));
    job.policy = open_policy();
    job.prompt = "first line\nsecond \"line\"".into();
    let result = fx.backend.run_agent(&job).unwrap();
    assert_eq!(
        (result.report.as_deref(), result.tokens),
        (Some("done"), Some(7))
    );
    assert!(result.session.is_none());

    let dir = fx.root.0.join(".saio/runs/run-1/a-0.agy");
    let args = fx.saw("argv-0.txt");
    let flag = args.lines().next().unwrap();
    let given = Path::new(flag.strip_prefix("--gemini_dir=").unwrap());
    assert!(given.is_absolute() && given.ends_with("a-0.agy"), "{flag}");
    assert!(!args.lines().any(|a| a == "-p" || a == "--model"));
    let stdin = fx.saw("stdin-0.txt");
    assert_eq!(stdin.matches('\n').count(), 1);
    let sent: serde_json::Value = serde_json::from_str(&stdin).unwrap();
    assert_eq!(sent["event"], "user");
    assert_eq!(sent["message"]["content"], job.prompt);
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    assert!(read("antigravity-cli/settings.json").contains("request-review"));
    assert!(read("config/hooks.json").contains("PreToolUse"));
    assert!(!dir.join("config/mcp_config.json").exists());
}

#[test]
fn a_local_server_job_points_claude_at_the_server_and_nowhere_else() {
    let fx = Fx::claude(&format!("env\nargv\n{}\nexit 0", claude_result("ok")));
    let mut profile = reader();
    profile.model_policy.provider = "lm-studio".into();
    profile.model_policy.model = "openai/gpt-oss-20b".into();
    let mut job = fx.job(profile.clone());
    job.endpoint = Some("http://127.0.0.1:1234".into());
    fx.backend.run_agent(&job).unwrap();
    let names = fx.saw("env-0.txt");
    for name in [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    ] {
        assert!(names.lines().any(|n| n == name), "{name}");
    }
    assert!(fx.saw("argv-0.txt").contains("openai/gpt-oss-20b"));
    // Without its address a local server job never starts the client.
    let mut job = fx.job(profile);
    job.endpoint = Some("http://10.0.0.1:1234".into());
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "endpoint_invalid");
}

#[test]
fn a_local_server_drops_proxies_and_inherited_anthropic_variables() {
    let mut env: Vec<(OsString, OsString)> = [
        ("HOME", "/h"),
        ("https_proxy", "http://proxy:3128"),
        ("ANTHROPIC_API_KEY", "sk-ant-canary"),
        ("ANTHROPIC_BASE_URL", "https://elsewhere"),
        ("NO_PROXY", "corp"),
    ]
    .map(|(n, v)| (OsString::from(n), OsString::from(v)))
    .to_vec();
    let untouched = env.clone();
    local_server(&mut env, "claude-code", None, "sonnet").unwrap();
    assert_eq!(env, untouched);
    local_server(
        &mut env,
        "llama-cpp",
        Some("http://localhost:8080/"),
        "qwen3",
    )
    .unwrap();
    let get = |name: &str| {
        env.iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(get("ANTHROPIC_BASE_URL"), ["http://localhost:8080"]);
    assert!(get("ANTHROPIC_API_KEY").is_empty() && get("https_proxy").is_empty());
    assert_eq!(get("HOME"), ["/h"]);
    assert_eq!(get("NO_PROXY"), ["corp"]);
    assert_eq!(get("ANTHROPIC_DEFAULT_SONNET_MODEL"), ["qwen3"]);
    // The placeholder key is redacted like any secret-looking value.
    assert!(secret_values(&env).contains(&"saio-local".to_owned()));
    assert_eq!(
        local_server(&mut env, "lm-studio", None, "m").unwrap_err(),
        "endpoint_invalid"
    );
}
