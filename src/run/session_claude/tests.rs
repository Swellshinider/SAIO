use super::*;

fn state() -> State {
    let mut state = State::new(
        PathBuf::from("/work"),
        "claude-code".into(),
        Some("2.1.332 (Claude Code)".into()),
        vec!["Read", "Grep", "Glob", "Edit", "Write", "Bash"],
    );
    state.closed = false;
    state
}

fn line(state: &mut State, text: &str) -> Vec<Out> {
    state.on_line(&serde_json::from_str(text).unwrap())
}

fn events(outs: Vec<Out>) -> Vec<SessionEvent> {
    outs.into_iter()
        .map(|out| match out {
            Out::Event(event) => event,
            other => panic!("expected an event, got {other:?}"),
        })
        .collect()
}

const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s-1","tools":["Bash","Edit","Glob","Grep","Read","Write"],"mcp_servers":[],"permissionMode":"default"}"#;

fn controls(read: bool, write: bool, shell: bool, web: bool) -> Controls {
    Controls {
        read,
        write,
        shell,
        web,
        allow: vec!["Bash".into(), "WebFetch".into()],
        deny: vec!["Bash(git push)".into()],
        codex_off: Vec::new(),
    }
}

#[test]
fn tools_follow_controls_and_read_only_mode() {
    let all = controls(true, true, true, true);
    assert_eq!(
        tools(&all, PermissionMode::Auto),
        [
            "Read",
            "Grep",
            "Glob",
            "Edit",
            "Write",
            "Bash",
            "WebFetch",
            "WebSearch"
        ]
    );
    assert_eq!(tools(&all, PermissionMode::ReadOnly), READ_TOOLS);
    assert_eq!(tools(&all, PermissionMode::Plan), READ_TOOLS);
    assert!(
        tools(
            &controls(false, true, true, false),
            PermissionMode::ReadOnly
        )
        .is_empty()
    );
    assert!(tools(&controls(false, true, true, false), PermissionMode::Plan).is_empty());
}

#[test]
fn settings_allow_only_readers_and_ask_for_bash() {
    let all = controls(true, true, true, true);
    let tools = tools(&all, PermissionMode::Auto);
    let settings: Value = serde_json::from_str(&settings_json(
        &tools, &all.deny, false, false, false, false,
    ))
    .unwrap();
    assert_eq!(
        settings,
        json!({"permissions": {"allow": ["Read", "Grep", "Glob"],
            "deny": ["Bash(git push)"], "ask": ["Bash"]}})
    );
    let readers: Value =
        serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, false, false, false)).unwrap();
    assert_eq!(readers["permissions"]["ask"], json!([]));
    // With the operator's settings loaded, SAIO's file still sets the mode it checks for.
    let user: Value =
        serde_json::from_str(&settings_json(&READ_TOOLS, &[], true, false, false, false)).unwrap();
    assert_eq!(user["permissions"]["defaultMode"], "default");
}

#[test]
fn the_settings_file_is_named_from_the_workdir() {
    let root = Path::new("/my project");
    let settings = root.join(".saio/sessions/th-1/claude-settings.json");
    let rel = |dir: &Path| relative_to(&settings, dir).replace('\\', "/");
    assert_eq!(
        rel(&root.join(".saio/worktrees/th-1/th-1")),
        "../../../sessions/th-1/claude-settings.json"
    );
    assert_eq!(rel(root), ".saio/sessions/th-1/claude-settings.json");
}

#[test]
fn args_are_plain_and_one_per_flag() {
    let args = args(
        "claude-haiku-4-5",
        None,
        "C:/p/.saio/sessions/t1/claude-settings.json",
        "Read,Grep,Glob",
        false,
        None,
    );
    assert!(args.iter().all(|arg| agent::shim_safe(arg)));
    assert!(!args.iter().any(|a| a == "--effort"));
    for flag in [
        "--restricted",
        "--include-partial-messages",
        "--no-session-persistence",
        "--setting-sources=",
        "--strict-mcp-config",
        "--disable-slash-commands",
    ] {
        assert!(args.iter().any(|a| a == flag), "{flag}");
    }
    let at = args
        .iter()
        .position(|a| a == "--permission-prompt-tool")
        .unwrap();
    assert_eq!(args[at + 1], "stdio");
    // Explicit reasoning effort passes `--effort <level>` and stays shim-safe.
    let with_effort = super::args("opus", Some("high"), "s.json", "Read", false, None);
    assert!(with_effort.iter().all(|arg| agent::shim_safe(arg)));
    let effort_at = with_effort.iter().position(|a| a == "--effort").unwrap();
    assert_eq!(with_effort[effort_at + 1], "high");
    // The operator's own configuration: their settings, MCP servers and commands load.
    let user = super::args("m", None, "s.json", "Read", true, None);
    assert!(user.iter().all(|arg| agent::shim_safe(arg)));
    assert!(user.iter().any(|a| a == "--setting-sources=user"));
    assert!(user.iter().any(|a| a == "--settings"));
    for gone in [
        "--restricted",
        "--setting-sources=",
        "--strict-mcp-config",
        "--disable-slash-commands",
    ] {
        assert!(!user.iter().any(|a| a == gone), "{gone}");
    }
}

#[test]
fn init_starts_once_and_rejects_other_tools() {
    let mut s = state();
    let first = events(line(&mut s, INIT));
    assert!(
        matches!(&first[..], [SessionEvent::Started { session_ref: Some(r) }]
        if r.session_id == "s-1" && r.provider == "claude-code" && !r.resumable
            && r.client_version.as_deref() == Some("2.1.332 (Claude Code)"))
    );
    assert!(line(&mut s, INIT).is_empty());

    for bad in [
        INIT.replace(r#""Write"]"#, r#""Write","WebFetch"]"#),
        INIT.replace(r#""mcp_servers":[]"#, r#""mcp_servers":[{"name":"x"}]"#),
        INIT.replace(r#""default""#, r#""bypassPermissions""#),
    ] {
        let mut s = state();
        let outs = line(&mut s, &bad);
        assert!(
            matches!(
                &outs[..],
                [
                    Out::Event(SessionEvent::SessionClosed {
                        reason: Some("client_mismatch")
                    }),
                    Out::Stop
                ]
            ),
            "{bad}"
        );
        assert!(s.on_end(Some(1), "").is_empty());
    }
    // With the operator's configuration, their MCP servers and tools are expected.
    let mut s = state();
    s.user_config = true;
    let mcp = INIT
        .replace(r#""mcp_servers":[]"#, r#""mcp_servers":[{"name":"x"}]"#)
        .replace(r#""Write"]"#, r#""Write","mcp__x__y"]"#);
    assert!(matches!(
        &events(line(&mut s, &mcp))[..],
        [SessionEvent::Started { .. }]
    ));
}

#[test]
fn the_memory_server_and_tools_are_accepted_and_nothing_else_is() {
    let with = |servers: &str, extra: &str| {
        INIT.replace(
            r#""mcp_servers":[]"#,
            &format!(r#""mcp_servers":{servers}"#),
        )
        .replace(r#""Write"]"#, &format!(r#""Write"{extra}]"#))
    };
    let memory = with(
        r#"[{"name":"saio_memory","status":"connected"}]"#,
        r#","mcp__saio_memory__memory_list","mcp__saio_memory__memory_write""#,
    );
    let started = |init: &str, on: bool| {
        let mut s = state();
        s.memory = on;
        matches!(
            &line(&mut s, init)[..],
            [Out::Event(SessionEvent::Started { .. })]
        )
    };
    assert!(started(&memory, true));
    // Off, the same start-up is refused.
    assert!(!started(&memory, false));
    // On, any other server or tool is still refused.
    let other_server = with(r#"[{"name":"saio_memory"},{"name":"x"}]"#, "");
    let other_tool = with(r#"[{"name":"saio_memory"}]"#, r#","mcp__x__memory_list""#);
    let other_memory_tool = with(
        r#"[{"name":"saio_memory"}]"#,
        r#","mcp__saio_memory__shell""#,
    );
    for bad in [other_server, other_tool, other_memory_tool] {
        assert!(!started(&bad, true), "{bad}");
    }
}

#[test]
fn memory_adds_its_configuration_and_permissions_only_when_on() {
    let plain = args("m", None, "s.json", "Read", false, None);
    assert!(!plain.iter().any(|a| a == "--mcp-config"));
    let on = args("m", None, "s.json", "Read", false, Some("../mcp.json"));
    assert!(on.iter().all(|arg| agent::shim_safe(arg)));
    let at = on.iter().position(|a| a == "--mcp-config").unwrap();
    assert_eq!(on[at + 1], "../mcp.json");
    // The option takes several values, so a flag follows it, and the others stay as they were.
    assert!(on[at + 2].starts_with("--"));
    assert!(on.iter().any(|a| a == "--strict-mcp-config"));
    let mut without = on.clone();
    without.drain(at..at + 2);
    assert_eq!(without, plain);

    let off: Value =
        serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, false, false, false)).unwrap();
    let allowed: Value =
        serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, true, false, false)).unwrap();
    let allow = |v: &Value| -> Vec<String> {
        v["permissions"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(allow(&off), ["Read", "Grep", "Glob"]);
    let mut expected: Vec<String> = ["Read", "Grep", "Glob"].map(String::from).into();
    expected.extend(crate::memory::claude_tools());
    assert_eq!(allow(&allowed), expected);
}
#[test]
fn streams_text_reasoning_tools_and_files() {
    let mut s = state();
    // Nothing is reported outside a turn.
    assert!(line(&mut s, r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"x"}}}"#).is_empty());
    s.turn = Some(3);
    let got = events(line(
        &mut s,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}}"#,
    ));
    assert!(matches!(&got[..], [SessionEvent::TextDelta { turn: 3, text }] if text == "Hi"));
    let got = events(line(
        &mut s,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}}"#,
    ));
    assert!(matches!(&got[..], [SessionEvent::ReasoningDelta { turn: 3, text }] if text == "hm"));
    // Full text blocks were streamed already.
    assert!(
        line(
            &mut s,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#
        )
        .is_empty()
    );

    let got = events(line(
        &mut s,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"/work/src/a.txt","content":"hi"}}]}}"#,
    ));
    assert!(
        matches!(&got[..], [SessionEvent::ToolStarted { turn: 3, call_id, name, summary, input }]
        if call_id == "t1" && name == "Write" && summary == "/work/src/a.txt"
            && serde_json::from_str::<Value>(input).unwrap()
                == json!({"file_path": "/work/src/a.txt", "content": "hi"}))
    );
    let got = events(line(
        &mut s,
        r#"{"type":"user","message":{"content":[{"tool_use_id":"t1","type":"tool_result","content":"File created"}]},"tool_use_result":{"type":"create","filePath":"/work/src/a.txt"}}"#,
    ));
    assert!(matches!(&got[..], [
        SessionEvent::ToolUpdated { turn: 3, call_id, output: Some(out), state: ToolItemState::Done },
        SessionEvent::FileChanged { turn: 3, path, kind: FileChangeKind::Created, diff: None },
    ] if call_id == "t1" && out == "File created" && path == "src/a.txt"));

    // An edit outside the workdir keeps its path; a failed one changes nothing.
    line(
        &mut s,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"/elsewhere/b.rs"}}]}}"#,
    );
    let got = events(line(
        &mut s,
        r#"{"type":"user","message":{"content":[{"tool_use_id":"t2","type":"tool_result","content":"ok"}]},"tool_use_result":{"filePath":"/elsewhere/b.rs"}}"#,
    ));
    assert!(
        matches!(&got[1], SessionEvent::FileChanged { path, kind: FileChangeKind::Modified, .. }
        if path == "/elsewhere/b.rs")
    );
    line(
        &mut s,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"/work/c.rs"}}]}}"#,
    );
    let got = events(line(
        &mut s,
        r#"{"type":"user","message":{"content":[{"tool_use_id":"t3","type":"tool_result","is_error":true,"content":[{"type":"text","text":"no"},{"type":"text","text":"match"}]}]},"tool_use_result":"Error"}"#,
    ));
    assert!(
        matches!(&got[..], [SessionEvent::ToolUpdated { output: Some(out), state: ToolItemState::Failed, .. }]
        if out == "no\nmatch")
    );

    // Lines SAIO does not use.
    for other in [
        r#"{"type":"rate_limit_event"}"#,
        r#"{"type":"system","subtype":"status"}"#,
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"saio-interrupt-1"}}"#,
    ] {
        assert!(line(&mut s, other).is_empty());
    }
}

#[test]
fn approvals_map_actions_and_answer_once() {
    let mut s = state();
    let ask = |tool: &str, input: &str| {
        format!(
            r#"{{"type":"control_request","request_id":"r-{tool}","request":{{"subtype":"can_use_tool","tool_name":"{tool}","input":{input},"description":"d"}}}}"#
        )
    };
    // Outside a turn the client is told no at once.
    let outs = line(&mut s, &ask("Bash", r#"{"command":"ls"}"#));
    assert!(
        matches!(&outs[..], [Out::Reply(r)] if r["response"]["response"]["behavior"] == "deny")
    );

    s.turn = Some(2);
    let cases = [
        (
            "Write",
            r#"{"file_path":"/work/a"}"#,
            ThreadApprovalAction::WriteFile {
                path: "/work/a".into(),
            },
        ),
        (
            "NotebookEdit",
            r#"{"notebook_path":"/work/n.ipynb"}"#,
            ThreadApprovalAction::WriteFile {
                path: "/work/n.ipynb".into(),
            },
        ),
        (
            "Bash",
            r#"{"command":"cargo test"}"#,
            ThreadApprovalAction::ExecCommand {
                command: "cargo test".into(),
            },
        ),
        (
            "WebFetch",
            r#"{"url":"https://u@docs.rs:443/x?y"}"#,
            ThreadApprovalAction::NetworkAccess {
                host: "u@docs.rs:443".into(),
            },
        ),
        (
            "WebSearch",
            r#"{"query":"q"}"#,
            ThreadApprovalAction::NetworkAccess {
                host: "web-search".into(),
            },
        ),
        (
            "Task",
            r#"{"prompt":"p","path":"x"}"#,
            ThreadApprovalAction::ToolCall {
                tool: "Task".into(),
                summary: "x".into(),
            },
        ),
    ];
    for (tool, input, want) in cases {
        let got = events(line(&mut s, &ask(tool, input)));
        assert!(
            matches!(&got[..], [SessionEvent::ApprovalRequested { turn: 2, request_id, action, description }]
            if *request_id == format!("r-{tool}") && *action == want && description == "d"),
            "{tool}"
        );
    }

    let reply = |id: &str, turn, approved| ApprovalReply {
        request_id: id.into(),
        turn,
        approved,
        reason: Some("policy_denied"),
    };
    assert!(s.reply(&reply("r-unknown", 2, true)).is_none());
    assert!(s.reply(&reply("r-Write", 1, true)).is_none(), "wrong turn");
    let allow = s.reply(&reply("r-Write", 2, true)).unwrap();
    assert_eq!(allow["response"]["request_id"], "r-Write");
    assert_eq!(
        allow["response"]["response"],
        json!({"behavior": "allow", "updatedInput": {"file_path": "/work/a"}})
    );
    assert!(
        s.reply(&reply("r-Write", 2, true)).is_none(),
        "answered once"
    );
    let no = s.reply(&reply("r-Bash", 2, false)).unwrap();
    assert_eq!(no["response"]["response"]["behavior"], "deny");
    assert!(
        no["response"]["response"]["message"]
            .as_str()
            .unwrap()
            .contains("policy_denied")
    );
    assert!(
        no["response"]["response"]
            .get("updatedPermissions")
            .is_none()
    );

    // The client withdrew one; shutdown denies the rest and silences the end.
    line(
        &mut s,
        r#"{"type":"control_cancel_request","request_id":"r-Task"}"#,
    );
    let mut denied: Vec<String> = s
        .close()
        .iter()
        .map(|d| d["response"]["request_id"].as_str().unwrap().to_owned())
        .collect();
    denied.sort();
    assert_eq!(denied, ["r-NotebookEdit", "r-WebFetch", "r-WebSearch"]);
    assert!(s.close().is_empty());
    assert!(s.on_end(Some(1), "boom").is_empty());

    // Other control requests are refused so the client does not wait.
    let outs = line(
        &mut state(),
        r#"{"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback"}}"#,
    );
    assert!(matches!(&outs[..], [Out::Reply(r)] if r["response"]["subtype"] == "error"));
}

#[test]
fn results_carry_per_turn_usage_and_outcome() {
    let mut s = state();
    s.turn = Some(1);
    let got = events(line(
        &mut s,
        r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":13402,"total_cost_usd":0.0339,"usage":{"input_tokens":18,"cache_creation_input_tokens":15000,"cache_read_input_tokens":14378,"output_tokens":493}}"#,
    ));
    let [
        SessionEvent::TurnCompleted {
            turn: 1,
            usage: Some(u),
        },
    ] = &got[..]
    else {
        panic!("{got:?}");
    };
    assert_eq!(
        (
            u.turns,
            u.input_tokens,
            u.output_tokens,
            u.total_tokens,
            u.runtime_seconds
        ),
        (1, 15018, 493, 15511, 13)
    );
    assert!((u.cost_usd.unwrap() - 0.0339).abs() < 1e-9);
    assert!(s.turn.is_none());

    // Interrupted: per-turn cost from the client, the next turn works.
    s.turn = Some(2);
    s.interrupting = true;
    let got = events(line(
        &mut s,
        r#"{"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":4060,"total_cost_usd":0.04,"usage":{"input_tokens":10,"output_tokens":838},"model_usage_since_last_result":{"m":{"costUSD":0.00605}}}"#,
    ));
    assert!(
        matches!(&got[..], [SessionEvent::TurnInterrupted { turn: 2, usage: Some(u) }]
        if (u.cost_usd.unwrap() - 0.00605).abs() < 1e-9 && u.total_tokens == 848)
    );
    assert!(!s.interrupting);

    // Failed: the cost is the step in the running total.
    s.turn = Some(3);
    let got = events(line(
        &mut s,
        r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"total_cost_usd":0.05,"errors":["over budget"],"usage":{}}"#,
    ));
    assert!(
        matches!(&got[..], [SessionEvent::TurnFailed { turn: 3, code: "turn_failed", detail: Some(d), usage: Some(u) }]
        if d == "error_max_budget_usd: over budget" && (u.cost_usd.unwrap() - 0.01).abs() < 1e-9)
    );

    // A result outside a turn is ignored.
    assert!(line(&mut s, r#"{"type":"result","subtype":"success"}"#).is_empty());
}

#[test]
fn a_success_subtype_does_not_hide_a_client_error() {
    for (errors, result, expected) in [
        (json!([]), json!("Not logged in"), Some("Not logged in")),
        (
            json!(["request failed"]),
            json!("fallback"),
            Some("request failed"),
        ),
        (json!([]), Value::Null, None),
    ] {
        let mut s = state();
        s.turn = Some(1);
        let got = events(s.on_line(&json!({
            "type": "result", "subtype": "success", "is_error": true,
            "errors": errors, "result": result,
        })));
        assert!(
            matches!(&got[..], [SessionEvent::TurnFailed {
            turn: 1, code: "turn_failed", detail, usage: Some(_),
        }] if detail.as_deref() == expected),
            "{got:?}"
        );
        assert!(s.turn.is_none());
    }
}

#[test]
fn result_error_details_are_sanitized_redacted_and_bounded() {
    let mut s = state();
    s.turn = Some(1);
    let got = events(s.on_line(&json!({
        "type": "result", "subtype": "success", "is_error": true,
        "result": format!("\u{1b}[31mFailure\u{1b}[0m password=qa-canary-value {}", "x".repeat(MAX_SUMMARY_CHARS * 3)),
    })));
    let [
        SessionEvent::TurnFailed {
            detail: Some(detail),
            ..
        },
    ] = &got[..]
    else {
        panic!("{got:?}");
    };
    assert!(detail.starts_with("Failure password=[redacted] "));
    assert!(!detail.contains("qa-canary-value"));
    assert!(!detail.contains('\u{1b}'));
    assert_eq!(detail.chars().count(), MAX_SUMMARY_CHARS * 2);
}

#[test]
fn end_of_process_fails_the_active_turn() {
    let mut s = state();
    s.turn = Some(4);
    let got = s.on_end(None, "  fatal: crashed\n");
    assert!(matches!(&got[..], [
        SessionEvent::TurnFailed { turn: 4, code: "session_closed", detail: Some(d), usage: None },
        SessionEvent::SessionClosed { reason: Some("session_closed") },
    ] if d == "fatal: crashed"));
    assert!(s.on_end(None, "").is_empty(), "reported once");

    let mut idle = state();
    assert!(matches!(
        &idle.on_end(Some(0), "")[..],
        [SessionEvent::SessionClosed { reason: None }]
    ));
    let mut crashed = state();
    assert!(matches!(
        &crashed.on_end(Some(3), "")[..],
        [SessionEvent::SessionClosed {
            reason: Some("session_closed")
        }]
    ));
    // Before the handshake nothing is reported: `open` returns the error.
    let mut fresh = state();
    fresh.closed = true;
    assert!(fresh.on_end(Some(1), "").is_empty());
}

#[test]
fn url_authority_keeps_what_the_gate_must_judge() {
    assert_eq!(url_authority("https://docs.rs/x"), "docs.rs");
    assert_eq!(url_authority("http://[::1]:8080?q"), "[::1]:8080");
    assert_eq!(url_authority("docs.rs#a"), "docs.rs");
}

#[test]
fn supports_mode_switch_only_allows_ask_and_auto_transitions() {
    let all = controls(true, true, true, true);
    assert_eq!(
        tools(&all, PermissionMode::Ask),
        tools(&all, PermissionMode::Auto)
    );
    assert_ne!(
        tools(&all, PermissionMode::ReadOnly),
        tools(&all, PermissionMode::Ask)
    );

    assert!(claude_supports_mode_switch(
        PermissionMode::Ask,
        PermissionMode::Auto
    ));
    assert!(claude_supports_mode_switch(
        PermissionMode::Auto,
        PermissionMode::Ask
    ));
    for (from, to) in [
        (PermissionMode::ReadOnly, PermissionMode::Ask),
        (PermissionMode::ReadOnly, PermissionMode::Auto),
        (PermissionMode::Ask, PermissionMode::ReadOnly),
        (PermissionMode::Auto, PermissionMode::ReadOnly),
        (PermissionMode::ReadOnly, PermissionMode::ReadOnly),
        (PermissionMode::Plan, PermissionMode::Ask),
        (PermissionMode::Plan, PermissionMode::Auto),
        (PermissionMode::Plan, PermissionMode::ReadOnly),
        (PermissionMode::Plan, PermissionMode::Plan),
        (PermissionMode::Ask, PermissionMode::Plan),
        (PermissionMode::Auto, PermissionMode::Plan),
        (PermissionMode::ReadOnly, PermissionMode::Plan),
        (PermissionMode::Ask, PermissionMode::Ask),
        (PermissionMode::Auto, PermissionMode::Auto),
    ] {
        assert!(
            !claude_supports_mode_switch(from, to),
            "unexpected mode switch allowed: {from:?} -> {to:?}"
        );
    }
}

#[test]
fn config_mcp_combines_with_memory_and_is_verified_on_init() {
    let mem = crate::memory::Server::new(Path::new("/bin/saio"), Path::new("/proj")).unwrap();
    let cfg = crate::config_mcp::Server::new(
        Path::new("/bin/saio"),
        Path::new("/cfg"),
        Path::new("/proj"),
    )
    .unwrap();

    assert!(mcp_config_json(None, None, None).is_none());

    let only_cfg: Value =
        serde_json::from_str(&mcp_config_json(None, Some(&cfg), None).unwrap()).unwrap();
    assert!(
        only_cfg["mcpServers"]
            .get(crate::config_mcp::SERVER)
            .is_some()
    );
    assert!(only_cfg["mcpServers"].get(crate::memory::SERVER).is_none());

    let both: Value =
        serde_json::from_str(&mcp_config_json(Some(&mem), Some(&cfg), None).unwrap()).unwrap();
    assert!(both["mcpServers"].get(crate::config_mcp::SERVER).is_some());
    assert!(both["mcpServers"].get(crate::memory::SERVER).is_some());

    let cfg_settings: Value =
        serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, false, true, false)).unwrap();
    let allow: Vec<&str> = cfg_settings["permissions"]["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(allow.contains(&"mcp__saio_config__saio_overview"));
    assert!(!allow.contains(&"mcp__saio_memory__memory_list"));

    // Init accepts saio_config tools and server only when config_mcp is enabled.
    let init_cfg = json!({
        "type": "system",
        "subtype": "init",
        "session_id": "s-cfg",
        "tools": ["Read", "Grep", "Glob", "mcp__saio_config__saio_overview"],
        "mcp_servers": [{"name": "saio_config"}],
        "permissionMode": "default",
    });

    let mut s_off = State::new(
        PathBuf::from("/work"),
        "claude-code".into(),
        None,
        READ_TOOLS.to_vec(),
    );
    s_off.closed = false;
    let outs = s_off.on_line(&init_cfg);
    assert!(matches!(
        outs.as_slice(),
        [
            Out::Event(SessionEvent::SessionClosed {
                reason: Some("client_mismatch")
            }),
            Out::Stop
        ]
    ));

    let mut s_on = State::new(
        PathBuf::from("/work"),
        "claude-code".into(),
        None,
        READ_TOOLS.to_vec(),
    );
    s_on.closed = false;
    s_on.config_mcp = true;
    let outs = events(s_on.on_line(&init_cfg));
    assert!(matches!(outs.as_slice(), [SessionEvent::Started { .. }]));

    // Unexpected server is still refused when config_mcp is on.
    let init_extra = json!({
        "type": "system",
        "subtype": "init",
        "session_id": "s-cfg",
        "tools": ["Read"],
        "mcp_servers": [{"name": "saio_config"}, {"name": "rogue"}],
        "permissionMode": "default",
    });
    let outs = s_on.on_line(&init_extra);
    assert!(matches!(
        outs.as_slice(),
        [
            Out::Event(SessionEvent::SessionClosed {
                reason: Some("client_mismatch")
            }),
            Out::Stop
        ]
    ));
}
