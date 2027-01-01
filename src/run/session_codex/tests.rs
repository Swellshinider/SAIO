use super::*;
use crate::model::ReasoningEffort;

const TURN: &str = "turn-1";

fn fresh() -> State {
    let mut state = State::new(Path::new(r"C:\work"));
    state.thread_id = "thread-1".into();
    state.quiet = false;
    state
}

/// A state with turn 3 started and named `TURN` by the client.
fn in_turn() -> State {
    let mut state = fresh();
    let start = state
        .start_turn(&SessionTurn {
            turn: 3,
            text: "hi".into(),
            permission_mode: PermissionMode::Ask,
            effort: ReasoningEffort::Default,
        })
        .unwrap();
    assert_eq!(start["method"], "turn/start");
    assert_eq!(start["params"]["threadId"], "thread-1");
    assert_eq!(start["params"]["input"][0]["text"], "hi");
    let outs = state.on_message(
        &json!({"id": start["id"], "result": {"turn": {"id": TURN, "status": "inProgress"}}}),
    );
    assert!(outs.is_empty());
    state
}

fn feed(state: &mut State, message: Value) -> Vec<Out> {
    state.on_message(&message)
}

fn note(method: &str, params: Value) -> Value {
    let mut params = params;
    params["threadId"] = json!("thread-1");
    params["turnId"] = json!(TURN);
    json!({"method": method, "params": params})
}

fn emitted(outs: Vec<Out>) -> Vec<SessionEvent> {
    outs.into_iter()
        .filter_map(|out| match out {
            Out::Emit(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn sent(outs: Vec<Out>) -> Vec<Value> {
    outs.into_iter()
        .filter_map(|out| match out {
            Out::Send(value) => Some(value),
            _ => None,
        })
        .collect()
}

fn approval(state: &mut State, message: Value) -> (String, ThreadApprovalAction, String) {
    match emitted(feed(state, message)).as_slice() {
        [
            SessionEvent::ApprovalRequested {
                turn: 3,
                request_id,
                action,
                description,
            },
        ] => (request_id.clone(), action.clone(), description.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unwraps_only_the_exact_shell_wrapper_forms() {
    let cases = [
        (
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command 'git status'"#,
            "git status",
        ),
        (
            r#"powershell.exe -c 'Get-Content ''a b.txt'''"#,
            "Get-Content 'a b.txt'",
        ),
        (
            r#""C:\pwsh.exe" -Command "Get-Content -Raw 'C:\x.md'""#,
            r"Get-Content -Raw 'C:\x.md'",
        ),
        ("/bin/bash -lc 'ls -la'", "ls -la"),
        (r#"sh -c "echo hi""#, "echo hi"),
        ("zsh -c 'cargo test'", "cargo test"),
    ];
    for (wrapped, inner) in cases {
        assert_eq!(unwrap_command(wrapped), inner, "{wrapped}");
    }
    let unchanged = [
        "git status",
        "cmd /c 'git push'",
        "pwsh -NoProfile -Command 'git push'",
        "pwsh -Command 'git status' ; git push",
        "pwsh -Command 'a' 'b'",
        "pwsh -Command 'it's'",
        "pwsh -Command 'git status\u{2019}; git push; \u{2018}'",
        "bash -lc 'a'\\''b'",
        r#"bash -c "echo \"x\"""#,
        r#"bash -c "a\\b""#,
        "bash -c '",
        "fish -c 'ls'",
    ];
    for command in unchanged {
        assert_eq!(unwrap_command(command), command, "{command}");
    }
}

#[test]
fn streams_a_turn_and_counts_usage_from_the_running_total() {
    let mut state = in_turn();
    let events = emitted(feed(
        &mut state,
        note(
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": "Hel"}),
        ),
    ));
    assert!(matches!(&events[..], [SessionEvent::TextDelta { turn: 3, text }] if text == "Hel"));
    let events = emitted(feed(
        &mut state,
        note(
            "item/reasoning/summaryTextDelta",
            json!({"itemId": "r", "delta": "hm"}),
        ),
    ));
    assert!(
        matches!(&events[..], [SessionEvent::ReasoningDelta { turn: 3, text }] if text == "hm")
    );
    // Another turn's notification is ignored.
    let mut other = note("item/agentMessage/delta", json!({"delta": "x"}));
    other["params"]["turnId"] = json!("turn-0");
    assert!(feed(&mut state, other).is_empty());

    let usage = |input: u64, output: u64| {
        note(
            "thread/tokenUsage/updated",
            json!({"tokenUsage": {
                "total": {"inputTokens": input, "outputTokens": output, "totalTokens": input + output},
                "last": {"inputTokens": 1, "outputTokens": 1},
            }}),
        )
    };
    let events = emitted(feed(&mut state, usage(100, 10)));
    assert!(matches!(
        &events[..],
        [SessionEvent::UsageUpdated { turn: 3, usage }]
            if usage.input_tokens == 100 && usage.output_tokens == 10 && usage.total_tokens == 110
    ));
    assert!(
        feed(&mut state, usage(100, 10)).is_empty(),
        "a repeat is not usage"
    );
    let events = emitted(feed(&mut state, usage(150, 20)));
    assert!(matches!(
        &events[..],
        [SessionEvent::UsageUpdated { usage, .. }] if usage.total_tokens == 60
    ));

    let done = json!({"method": "turn/completed", "params": {"threadId": "thread-1",
        "turn": {"id": TURN, "status": "completed", "error": null}}});
    let events = emitted(feed(&mut state, done.clone()));
    assert!(matches!(
        &events[..],
        [SessionEvent::TurnCompleted { turn: 3, usage: Some(usage) }]
            if usage.turns == 1 && usage.input_tokens == 150 && usage.output_tokens == 20
                && usage.total_tokens == 170 && usage.cost_usd.is_none()
    ));
    assert!(state.turn.is_none());
    assert!(feed(&mut state, done).is_empty());
    // Usage between turns moves the total without being charged to anyone.
    assert!(feed(&mut state, usage(160, 20)).is_empty());
    assert_eq!(state.total, (160, 20));
}

#[test]
fn a_command_goes_through_one_time_approval_and_reports_its_result() {
    let mut state = in_turn();
    let command = r#""C:\pwsh.exe" -Command 'git status'"#;
    let events = emitted(feed(
        &mut state,
        note(
            "item/started",
            json!({"item": {"type": "commandExecution", "id": "exec-1", "command": command, "status": "inProgress"}}),
        ),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::ToolStarted { turn: 3, call_id, name, summary, input }]
            if call_id == "exec-1" && name == "command" && summary == "git status" && input == command
    ));
    let mut request = note(
        "item/commandExecution/requestApproval",
        json!({"itemId": "exec-1", "command": command}),
    );
    request["id"] = json!(0);
    let (request_id, action, description) = approval(&mut state, request);
    assert_eq!(
        action,
        ThreadApprovalAction::ExecCommand {
            command: "git status".into()
        }
    );
    assert_eq!(description, "git status");

    let stale = ApprovalReply {
        request_id: request_id.clone(),
        turn: 2,
        approved: true,
        reason: None,
    };
    assert_eq!(
        state.respond(&stale),
        None,
        "another turn's reply is ignored"
    );
    let reply = ApprovalReply { turn: 3, ..stale };
    assert_eq!(
        state.respond(&reply),
        Some(json!({"id": 0, "result": {"decision": "accept"}}))
    );
    assert_eq!(state.respond(&reply), None, "an approval is used once");

    let events = emitted(feed(
        &mut state,
        note(
            "item/completed",
            json!({"item": {"type": "commandExecution", "id": "exec-1", "status": "completed",
                "exitCode": 0, "aggregatedOutput": "clean"}}),
        ),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::ToolUpdated { call_id, output: Some(out), state: ToolItemState::Done, .. }]
            if call_id == "exec-1" && out == "clean"
    ));
    for item in [
        json!({"type": "commandExecution", "id": "e2", "status": "declined", "exitCode": null}),
        json!({"type": "commandExecution", "id": "e3", "status": "completed", "exitCode": 1}),
    ] {
        let events = emitted(feed(
            &mut state,
            note("item/completed", json!({"item": item})),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::ToolUpdated {
                state: ToolItemState::Failed,
                ..
            }]
        ));
    }
}

#[test]
fn a_network_approval_asks_for_its_host() {
    let mut state = in_turn();
    let mut request = note(
        "item/commandExecution/requestApproval",
        json!({"itemId": "e", "command": "curl x", "networkApprovalContext": {"host": "example.com", "protocol": "https"}}),
    );
    request["id"] = json!("n1");
    let (id, action, _) = approval(&mut state, request);
    assert_eq!(
        action,
        ThreadApprovalAction::NetworkAccess {
            host: "example.com".into()
        }
    );
    let reply = ApprovalReply {
        request_id: id,
        turn: 3,
        approved: false,
        reason: Some("network_denied"),
    };
    assert_eq!(
        state.respond(&reply),
        Some(json!({"id": "n1", "result": {"decision": "decline"}}))
    );
}

#[test]
fn a_file_change_is_approved_from_its_cached_changes_and_reported() {
    let mut state = in_turn();
    let change = |path: &str, kind: Value| json!({"path": path, "kind": kind, "diff": "hi\n"});
    let one = vec![change(r"C:\Work\a.txt", json!({"type": "add"}))];
    let events = emitted(feed(
        &mut state,
        note(
            "item/started",
            json!({"item": {"type": "fileChange", "id": "p1", "changes": one, "status": "inProgress"}}),
        ),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::ToolStarted { name, summary, .. }] if name == "apply_patch" && summary == "a.txt"
    ));
    let mut request = note(
        "item/fileChange/requestApproval",
        json!({"itemId": "p1", "reason": null, "grantRoot": null}),
    );
    request["id"] = json!(2);
    let (_, action, description) = approval(&mut state, request.clone());
    assert_eq!(
        action,
        ThreadApprovalAction::WriteFile {
            path: r"C:\Work\a.txt".into()
        }
    );
    assert_eq!(description, "a.txt");
    let events = emitted(feed(
        &mut state,
        note(
            "item/completed",
            json!({"item": {"type": "fileChange", "id": "p1", "changes": one, "status": "completed"}}),
        ),
    ));
    assert!(matches!(
        &events[..],
        [
            SessionEvent::ToolUpdated { state: ToolItemState::Done, .. },
            SessionEvent::FileChanged { path, kind: FileChangeKind::Created, diff: Some(diff), .. },
        ] if path == "a.txt" && diff == "hi\n"
    ));

    let cases = [
        (
            vec![change(r"C:\work\gone.txt", json!({"type": "delete"}))],
            ThreadApprovalAction::DeleteFile {
                path: r"C:\work\gone.txt".into(),
            },
        ),
        (
            vec![
                change(r"C:\work\a.txt", json!({"type": "update"})),
                change("/elsewhere/b.txt", json!({"type": "add"})),
            ],
            ThreadApprovalAction::ToolCall {
                tool: "codex:apply_patch".into(),
                summary: "a.txt, /elsewhere/b.txt".into(),
            },
        ),
        (
            vec![change(
                r"C:\work\a.txt",
                json!({"type": "update", "move_path": r"C:\work\b.txt"}),
            )],
            ThreadApprovalAction::ToolCall {
                tool: "codex:apply_patch".into(),
                summary: "a.txt".into(),
            },
        ),
    ];
    for (n, (changes, expected)) in cases.into_iter().enumerate() {
        let item = format!("p{}", n + 2);
        feed(
            &mut state,
            note(
                "item/started",
                json!({"item": {"type": "fileChange", "id": item, "changes": changes}}),
            ),
        );
        let mut request = note("item/fileChange/requestApproval", json!({"itemId": item}));
        request["id"] = json!(10 + n);
        assert_eq!(approval(&mut state, request).1, expected);
    }
    // A patch the adapter never saw is opaque.
    let mut unknown = note("item/fileChange/requestApproval", json!({"itemId": "nope"}));
    unknown["id"] = json!(20);
    assert!(matches!(
        approval(&mut state, unknown).1,
        ThreadApprovalAction::ToolCall { .. }
    ));
    feed(
        &mut state,
        note(
            "item/started",
            json!({"item": {"type": "fileChange", "id": "g", "changes": [change(r"C:\work\a.txt", json!({"type": "add"}))]}}),
        ),
    );
    let mut grant = note(
        "item/fileChange/requestApproval",
        json!({"itemId": "g", "grantRoot": r"C:\"}),
    );
    grant["id"] = json!(21);
    assert_eq!(
        approval(&mut state, grant).1,
        ThreadApprovalAction::ToolCall {
            tool: "codex:apply_patch".into(),
            summary: r"a.txt (writes under C:\)".into(),
        },
        "a root grant asks with the root it writes under"
    );
    // Input to a terminal that is already running asks as one opaque tool call.
    let mut stdin = note(
        "item/commandExecution/requestApproval",
        json!({"itemId": "x", "kind": "writeStdin", "command": "print(1)"}),
    );
    stdin["id"] = json!(22);
    let (request_id, action, description) = approval(&mut state, stdin);
    assert_eq!(
        action,
        ThreadApprovalAction::ToolCall {
            tool: "codex:write_stdin".into(),
            summary: "print(1)".into(),
        }
    );
    assert_eq!(description, "print(1)");
    assert_eq!(
        state.respond(&ApprovalReply {
            request_id,
            turn: 3,
            approved: true,
            reason: None,
        }),
        Some(json!({"id": 22, "result": {"decision": "accept"}}))
    );
}

#[test]
fn other_server_requests_are_refused_without_an_event() {
    let mut state = in_turn();
    let cases = [
        (
            "applyPatchApproval",
            json!({"result": {"decision": "denied"}}),
        ),
        (
            "execCommandApproval",
            json!({"result": {"decision": "denied"}}),
        ),
        (
            "mcpServer/elicitation/request",
            json!({"result": {"action": "decline"}}),
        ),
        (
            "item/tool/call",
            json!({"result": {"contentItems": [], "success": false}}),
        ),
        (
            "item/permissions/requestApproval",
            json!({"error": {"code": -32601, "message": "unsupported"}}),
        ),
        (
            "item/tool/requestUserInput",
            json!({"error": {"code": -32601, "message": "unsupported"}}),
        ),
    ];
    for (method, reply) in cases {
        let mut request = note(method, json!({}));
        request["id"] = json!(7);
        let mut expected = reply;
        expected["id"] = json!(7);
        match feed(&mut state, request).as_slice() {
            [Out::Send(value)] => assert_eq!(value, &expected, "{method}"),
            other => panic!("{method}: {other:?}"),
        }
    }
    // An approval outside the active turn is declined at once.
    let mut late = note(
        "item/commandExecution/requestApproval",
        json!({"command": "git status"}),
    );
    late["id"] = json!(8);
    late["params"]["turnId"] = json!("turn-0");
    match feed(&mut state, late).as_slice() {
        [Out::Send(value)] => {
            assert_eq!(value, &json!({"id": 8, "result": {"decision": "decline"}}))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_the_memory_tools_approval_is_answered_yes() {
    let ask = |state: &mut State, server: &str, kind: &str| {
        let mut request = note(
            "mcpServer/elicitation/request",
            json!({"serverName": server, "_meta": {"codex_approval_kind": kind}}),
        );
        request["id"] = json!(5);
        match feed(state, request).as_slice() {
            [Out::Send(value)] => value["result"]["action"].as_str().unwrap().to_owned(),
            other => panic!("{other:?}"),
        }
    };
    let mut off = in_turn();
    assert_eq!(ask(&mut off, "saio_memory", "mcp_tool_call"), "decline");
    let mut on = in_turn();
    on.memory = true;
    assert_eq!(ask(&mut on, "saio_memory", "mcp_tool_call"), "accept");
    assert_eq!(ask(&mut on, "other", "mcp_tool_call"), "decline");
    assert_eq!(ask(&mut on, "saio_memory", "persist"), "decline");
}
#[test]
fn interrupt_waits_for_the_turn_id_and_ends_the_turn() {
    let mut state = fresh();
    assert_eq!(state.interrupt(), Ok(None));
    let turn = SessionTurn {
        turn: 1,
        text: "go".into(),
        permission_mode: PermissionMode::Auto,
        effort: ReasoningEffort::Default,
    };
    let start = state.start_turn(&turn).unwrap();
    assert_eq!(state.start_turn(&turn), Err("invalid_state"));
    assert_eq!(state.interrupt(), Ok(None));
    let sent = sent(feed(
        &mut state,
        json!({"id": start["id"], "result": {"turn": {"id": TURN}}}),
    ));
    assert!(
        matches!(&sent[..], [v] if v["method"] == "turn/interrupt" && v["params"]["turnId"] == TURN && v["params"]["threadId"] == "thread-1")
    );
    // The interrupt's own response is not the turn's end.
    assert!(emitted(feed(&mut state, json!({"id": sent[0]["id"], "result": {}}))).is_empty());
    let events = emitted(feed(
        &mut state,
        json!({"method": "turn/completed", "params": {"turn": {"id": TURN, "status": "interrupted"}}}),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::TurnInterrupted { turn: 1, .. }]
    ));
    assert!(state.turn.is_none());
}

#[test]
fn failures_end_the_turn_with_a_clean_detail() {
    let mut state = fresh();
    let start = state
        .start_turn(&SessionTurn {
            turn: 1,
            text: "go".into(),
            permission_mode: PermissionMode::Ask,
            effort: ReasoningEffort::Default,
        })
        .unwrap();
    let events = emitted(feed(
        &mut state,
        json!({"id": start["id"], "error": {"code": -32600, "message": "bad\u{202e} input"}}),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::TurnFailed { turn: 1, code: "turn_failed", detail: Some(d), .. }] if d == "bad input"
    ));
    assert!(state.turn.is_none());

    let mut state = in_turn();
    let events = emitted(feed(
        &mut state,
        json!({"method": "turn/completed", "params": {"turn": {"id": TURN, "status": "failed",
            "error": {"message": "usage limit"}}}}),
    ));
    assert!(matches!(
        &events[..],
        [SessionEvent::TurnFailed { turn: 3, code: "turn_failed", detail: Some(d), .. }] if d == "usage limit"
    ));
}

#[test]
fn the_end_of_the_client_closes_the_session_unless_shut_down() {
    let mut state = in_turn();
    let events = state.on_end(Some(1), "boom\n");
    assert!(matches!(
        &events[..],
        [
            SessionEvent::TurnFailed { turn: 3, code: "session_closed", detail: Some(d), .. },
            SessionEvent::SessionClosed { reason: Some("session_closed") },
        ] if d == "boom"
    ));
    assert!(state.on_end(Some(1), "again").is_empty());

    let mut idle = fresh();
    assert!(matches!(
        &idle.on_end(Some(0), "")[..],
        [SessionEvent::SessionClosed { reason: None }]
    ));
    let mut crashed = fresh();
    assert!(matches!(
        &crashed.on_end(None, "")[..],
        [SessionEvent::SessionClosed {
            reason: Some("session_closed")
        }]
    ));

    // Shutting down declines what is pending and silences the end.
    let mut state = in_turn();
    let mut request = note(
        "item/commandExecution/requestApproval",
        json!({"command": "cargo test"}),
    );
    request["id"] = json!(5);
    approval(&mut state, request);
    assert_eq!(
        state.shutdown(),
        vec![json!({"id": 5, "result": {"decision": "decline"}})]
    );
    assert!(state.shutdown().is_empty());
    assert!(state.on_end(Some(1), "x").is_empty());
    // Not open yet: quiet too.
    assert!(State::new(Path::new("/w")).on_end(Some(1), "x").is_empty());
}

#[test]
fn handshake_responses_go_to_the_waiting_caller() {
    let mut state = State::new(Path::new("/w"));
    let (id, message) = state.request("initialize", json!({}));
    assert_eq!(message["id"], id);
    let reply = json!({"id": id, "result": {"userAgent": "x"}});
    assert!(matches!(&feed(&mut state, reply.clone())[..], [Out::Response(v)] if *v == reply));
    assert_eq!(state.request("thread/start", json!({})).0, id + 1);
}

#[test]
fn plan_mode_uses_read_only_sandbox_and_disables_web_search() {
    use crate::model::{
        AgentLimits, AgentPermissions, AgentProfile, FilesystemPermissions, GitPermissions,
        Instructions, ModelPolicy, NetworkMode, SecretsMode, ToolPolicy,
    };

    let profile = AgentProfile {
        id: "ag-1".into(),
        name: "Builder".into(),
        description: String::new(),
        role: "worker".into(),
        version: 1,
        enabled: true,
        model_policy: ModelPolicy {
            provider: "codex".into(),
            model: "default".into(),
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
                write: true,
                delete: true,
                allowed_paths: vec!["**".into()],
            },
            shell_execute: true,
            git: GitPermissions {
                read: true,
                commit: true,
                push: false,
                pull_request: false,
            },
            network: NetworkMode::Unrestricted,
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
        instruction_ids: vec![],
        excluded_instruction_ids: vec![],
        updated_at: "2026-01-01T00:00:00Z".into(),
        versions: vec![],
    };
    let controls = Controls {
        read: true,
        write: true,
        shell: true,
        web: true,
        allow: vec![],
        deny: vec![],
        codex_off: vec![],
    };
    let open_for = |mode: PermissionMode| SessionOpen {
        thread_id: "th-1".into(),
        profile: profile.clone(),
        model_override: None,
        effort: ReasoningEffort::Default,
        policy: ToolPolicy::default(),
        permission_mode: mode,
        workdir: std::path::PathBuf::from("/work"),
        memory: false,
        config_mcp: None,
        subagents: None,
        endpoint: None,
    };

    let plan_params = thread_start_params(
        &open_for(PermissionMode::Plan),
        "default",
        &controls,
        None,
        None,
        None,
    );
    assert_eq!(plan_params["sandbox"], "read-only");
    assert_eq!(plan_params["config"]["web_search"], "disabled");
    assert!(
        plan_params["config"]
            .get("model_reasoning_effort")
            .is_none()
    );

    let mut high_open = open_for(PermissionMode::Ask);
    high_open.effort = ReasoningEffort::Max;
    let high_params = thread_start_params(&high_open, "default", &controls, None, None, None);
    assert_eq!(high_params["config"]["model_reasoning_effort"], "xhigh");

    let mut state = fresh();
    let start = state
        .start_turn(&SessionTurn {
            turn: 1,
            text: "think".into(),
            permission_mode: PermissionMode::Ask,
            effort: ReasoningEffort::High,
        })
        .unwrap();
    assert_eq!(start["params"]["effort"], "high");

    let ro_params = thread_start_params(
        &open_for(PermissionMode::ReadOnly),
        "default",
        &controls,
        None,
        None,
        None,
    );
    assert_eq!(ro_params["sandbox"], "read-only");
    assert_eq!(ro_params["config"]["web_search"], "disabled");

    let auto_params = thread_start_params(
        &open_for(PermissionMode::Auto),
        "default",
        &controls,
        None,
        None,
        None,
    );
    assert_eq!(auto_params["sandbox"], "workspace-write");
    assert_eq!(auto_params["config"]["web_search"], "live");
}

#[test]
fn config_mcp_params_and_elicitation_auto_approval() {
    let profile = crate::run::thread::direct_chat_profile(
        "codex",
        "Codex",
        "default",
        &crate::model::ToolPolicy::default(),
    );
    let controls = Controls {
        read: true,
        write: true,
        shell: true,
        web: false,
        allow: vec![],
        deny: vec![],
        codex_off: vec![],
    };
    let open = SessionOpen {
        thread_id: "th-cfg".into(),
        profile,
        model_override: None,
        effort: ReasoningEffort::Default,
        policy: crate::model::ToolPolicy::default(),
        permission_mode: PermissionMode::ReadOnly,
        workdir: std::path::PathBuf::from("/work"),
        memory: false,
        config_mcp: Some(std::path::PathBuf::from("/cfg")),
        subagents: None,
        endpoint: None,
    };
    let mem = crate::memory::Server::new(Path::new("/bin/saio"), Path::new("/work")).unwrap();
    let cfg = crate::config_mcp::Server::new(
        Path::new("/bin/saio"),
        Path::new("/cfg"),
        Path::new("/work"),
    )
    .unwrap();

    let only_cfg = thread_start_params(&open, "default", &controls, None, Some(&cfg), None);
    assert_eq!(only_cfg["sandbox"], "read-only");
    assert!(
        only_cfg["config"]["mcp_servers"]
            .get("saio_config")
            .is_some()
    );
    assert!(
        only_cfg["config"]["mcp_servers"]
            .get("saio_memory")
            .is_none()
    );

    let both = thread_start_params(&open, "default", &controls, Some(&mem), Some(&cfg), None);
    assert!(both["config"]["mcp_servers"].get("saio_config").is_some());
    assert!(both["config"]["mcp_servers"].get("saio_memory").is_some());

    let elicitation = |server: &str| {
        json!({
            "id": 9,
            "method": "mcpServer/elicitation/request",
            "params": {
                "serverName": server,
                "_meta": {"codex_approval_kind": "mcp_tool_call"},
            }
        })
    };

    let mut state = in_turn();
    assert_eq!(
        sent(feed(&mut state, elicitation("saio_config")))[0]["result"]["action"],
        "decline"
    );
    state.config_mcp = true;
    assert_eq!(
        sent(feed(&mut state, elicitation("saio_config")))[0]["result"]["action"],
        "accept"
    );
    assert_eq!(
        sent(feed(&mut state, elicitation("saio_memory")))[0]["result"]["action"],
        "decline"
    );
    assert_eq!(
        sent(feed(&mut state, elicitation("other")))[0]["result"]["action"],
        "decline"
    );
}
