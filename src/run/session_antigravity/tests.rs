//! The client is scripted: its lines go straight into the protocol state, and its handshake
//! answers come from a closure.

use super::*;
use crate::model::PermissionMode;

const SESSION: &str = "sess-1";

/// A temporary workspace with `note.txt`, `.env` and `src/`.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("saio-agy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("note.txt"), "hello").unwrap();
        std::fs::write(dir.join(".env"), "KEY=1").unwrap();
        Self(dir)
    }

    fn path(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }

    /// A state with turn 3 running, and the id of its `session/prompt`.
    fn in_turn(&self) -> (State, Value) {
        let mut state = State::new(&self.0, ToolPolicy::default(), vec!["**".into()], true);
        state.session_id = SESSION.into();
        state.quiet = false;
        let start = state.start_turn(&turn(3)).unwrap();
        assert_eq!(start["jsonrpc"], "2.0");
        assert_eq!(start["method"], "session/prompt");
        assert_eq!(start["params"]["sessionId"], SESSION);
        assert_eq!(start["params"]["prompt"][0]["text"], "hi");
        assert_eq!(state.start_turn(&turn(4)), Err("invalid_state"));
        let id = start["id"].clone();
        (state, id)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn turn(number: u32) -> SessionTurn {
    SessionTurn {
        turn: number,
        text: "hi".into(),
        permission_mode: PermissionMode::Ask,
        effort: ReasoningEffort::Default,
    }
}

fn update(update: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": SESSION, "update": update}})
}

fn call(id: &str, name: &str, kind: &str, input: Value, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "name": name, "kind": kind,
        "status": status, "rawInput": input})
}

/// A permission request with the string id the client uses.
fn ask(tool: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": "1", "method": "session/request_permission", "params": {
    "sessionId": SESSION, "toolCall": tool, "options": [
        {"optionId": "always", "kind": "allow_always"},
        {"optionId": "allow", "kind": "allow_once"},
        {"optionId": "deny", "kind": "reject_once"},
    ]}})
}

fn selected(option: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": "1",
        "result": {"outcome": {"outcome": "selected", "optionId": option}}})
}

fn emitted(outs: &[Out]) -> Vec<&SessionEvent> {
    outs.iter()
        .filter_map(|out| match out {
            Out::Emit(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn sent(outs: &[Out]) -> Vec<&Value> {
    outs.iter()
        .filter_map(|out| match out {
            Out::Send(value) => Some(value),
            _ => None,
        })
        .collect()
}

fn approval(outs: &[Out]) -> (String, ThreadApprovalAction) {
    emitted(outs)
        .into_iter()
        .find_map(|event| match event {
            SessionEvent::ApprovalRequested {
                turn: 3,
                request_id,
                action,
                ..
            } => Some((request_id.clone(), action.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{outs:?}"))
}

fn reply(request_id: String, approved: bool) -> ApprovalReply {
    ApprovalReply {
        request_id,
        turn: 3,
        approved,
        reason: None,
    }
}

/// Runs the handshake against a client that answers `session/new` with `mode`.
fn scripted(mode: &str, model: &str) -> (Result<String, Failure>, Vec<(String, Value)>) {
    let mut seen = Vec::new();
    let result = handshake(
        |method, params| {
            seen.push((method.to_owned(), params));
            Ok(match method {
                "initialize" => json!({"protocolVersion": 1}),
                "session/new" => {
                    json!({"sessionId": "abc-1", "modes": {"currentModeId": mode}})
                }
                _ => json!({}),
            })
        },
        Path::new("/w"),
        model,
        ReasoningEffort::Default,
        json!([]),
    );
    (result, seen)
}

#[test]
fn handshake_sets_effort_when_thought_level_option_is_advertised() {
    let mut seen = Vec::new();
    let id = handshake(
        |method, params| {
            seen.push((method.to_owned(), params));
            Ok(match method {
                "initialize" => json!({"protocolVersion": 1}),
                "session/new" => json!({
                    "sessionId": "abc-2",
                    "modes": {"currentModeId": "default"},
                    "configOptions": [{
                        "id": "thought_level",
                        "category": "thought_level",
                        "options": [
                            {"value": "low"},
                            {"value": "medium"},
                            {"value": "high"},
                            {"value": "xhigh"}
                        ]
                    }]
                }),
                _ => json!({}),
            })
        },
        Path::new("/w"),
        "default",
        ReasoningEffort::Max,
        json!([]),
    );
    assert_eq!(id, Ok("abc-2".into()));
    let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(
        methods,
        ["initialize", "session/new", "session/set_config_option"]
    );
    assert_eq!(
        seen[2].1,
        json!({"sessionId": "abc-2", "configId": "thought_level", "value": "xhigh"})
    );
}

#[test]
fn the_handshake_offers_no_client_capability_and_checks_the_mode() {
    let (id, seen) = scripted("default", "gemini-4-carbon");
    assert_eq!(id, Ok("abc-1".into()));
    let methods: Vec<&str> = seen.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(methods, ["initialize", "session/new", "session/set_model"]);
    assert_eq!(
        seen[0].1["clientCapabilities"],
        json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false})
    );
    assert_eq!(seen[1].1, json!({"cwd": "/w", "mcpServers": []}));
    assert_eq!(
        seen[2].1,
        json!({"sessionId": "abc-1", "modelId": "gemini-4-carbon"})
    );
    assert_eq!(scripted("default", "default").1.len(), 2);
    let (refused, seen) = scripted("accept-edits", "gemini-4-carbon");
    assert_eq!(refused, Err("client_mismatch"));
    assert_eq!(seen.len(), 2);
    // Not signed in: the client refuses, and nothing more is sent.
    let failed = handshake(
        |_, _| Err("session_closed"),
        Path::new("/w"),
        "default",
        ReasoningEffort::Default,
        json!([]),
    );
    assert_eq!(failed, Err("session_closed"));
}

#[test]
fn a_later_mode_change_closes_the_session() {
    let work = Work::new("mode");
    let (mut state, _) = work.in_turn();
    let outs = state.on_message(&update(
        json!({"sessionUpdate": "current_mode_update", "currentModeId": "accept-edits"}),
    ));
    assert!(matches!(
        outs.as_slice(),
        [
            Out::Emit(SessionEvent::SessionClosed {
                reason: Some("client_mismatch")
            }),
            Out::Stop
        ]
    ));
    assert!(state.on_end(Some(1), "x").is_empty());
}

#[test]
fn the_client_starts_on_its_own_folder_with_strict_permissions() {
    let work = Work::new("home");
    let files = work.0.join("files");
    let controls = Controls {
        read: true,
        write: true,
        shell: true,
        web: true,
        allow: Vec::new(),
        deny: Vec::new(),
        codex_off: Vec::new(),
    };
    let read = |name: &str| {
        let text = std::fs::read_to_string(files.join("agy").join(name)).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let matcher = || {
        let hooks = read("config/hooks.json");
        hooks["saio"]["PreToolUse"][0]["matcher"]
            .as_str()
            .unwrap()
            .split('|')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let args = prepare(&files, false, &controls, false, true, false, false).unwrap();
    let home = std::path::absolute(files.join("agy")).unwrap();
    assert_eq!(
        args,
        [
            OsString::from("acp"),
            OsString::from(format!("--gemini-dir={}", home.display())),
        ]
    );
    let settings = read("antigravity-cli/settings.json");
    assert_eq!(settings["toolPermission"], "strict");
    assert_eq!(
        settings["permissions"]["allow"],
        json!(["mcp(saio_memory/*)"])
    );
    let denied = matcher();
    for tool in ["write_file", "run_command", "search_web", "call_mcp_tool"] {
        assert!(!denied.iter().any(|d| d == tool), "{tool}");
    }
    assert!(denied.iter().any(|d| d == "invoke_subagent"));
    assert!(!files.join("agy/config/mcp_config.json").exists());

    // Read-only mode keeps the readers only.
    prepare(&files, false, &controls, true, false, false, false).unwrap();
    assert_eq!(
        read("antigravity-cli/settings.json")["permissions"]["allow"],
        json!([])
    );
    let denied = matcher();
    for tool in ["write_file", "run_command", "search_web", "call_mcp_tool"] {
        assert!(denied.iter().any(|d| d == tool), "{tool}");
    }
    assert!(!denied.iter().any(|d| d == "view_file"));
}

#[test]
fn an_approval_is_answered_once_with_a_one_time_option() {
    let work = Work::new("approve");
    let (mut state, _) = work.in_turn();
    let tool = call(
        "c1",
        "run_command",
        "execute",
        json!({"CommandLine": "echo hi"}),
        "pending",
    );
    let outs = state.on_message(&ask(tool.clone()));
    assert!(matches!(
        emitted(&outs)[0],
        SessionEvent::ToolStarted { turn: 3, call_id, name, summary, .. }
            if call_id == "c1" && name == "run_command" && summary == "echo hi"
    ));
    let (request_id, action) = approval(&outs);
    assert_eq!(
        action,
        ThreadApprovalAction::ExecCommand {
            command: "echo hi".into()
        }
    );
    let yes = reply(request_id, true);
    assert_eq!(
        state.respond(&ApprovalReply {
            turn: 2,
            ..yes.clone()
        }),
        None
    );
    assert_eq!(state.respond(&yes), Some(selected("allow")));
    assert_eq!(state.respond(&yes), None, "an approval is used once");

    let outs = state.on_message(&ask(tool));
    assert_eq!(emitted(&outs).len(), 1, "the call is not started twice");
    let no = reply(approval(&outs).0, false);
    assert_eq!(state.respond(&no), Some(selected("deny")));

    let mut failed = call("c1", "run_command", "execute", json!({}), "failed");
    failed["content"] = json!([{"type": "content", "content": {"type": "text", "text": "denied"}}]);
    let outs = state.on_message(&update(failed));
    assert!(matches!(
        emitted(&outs).as_slice(),
        [SessionEvent::ToolUpdated { output: Some(out), state: ToolItemState::Failed, .. }]
            if out == "denied"
    ));
}

#[test]
fn tools_map_to_what_the_gate_judges() {
    let work = Work::new("actions");
    let (mut state, _) = work.in_turn();
    let note = work.path("note.txt");
    let opaque = |tool: &str, summary: &str| ThreadApprovalAction::ToolCall {
        tool: tool.into(),
        summary: summary.into(),
    };
    let cases = [
        (
            call("a", "write_file", "edit", json!({"Path": note}), "pending"),
            ThreadApprovalAction::WriteFile { path: note.clone() },
        ),
        (
            call("b", "rm_file", "delete", json!({"Path": note}), "pending"),
            ThreadApprovalAction::DeleteFile { path: note.clone() },
        ),
        (
            call("c", "write_file", "edit", json!({}), "pending"),
            ThreadApprovalAction::WriteFile {
                path: String::new(),
            },
        ),
        (
            call(
                "d",
                "write_to_file",
                "edit",
                json!({"Path": "a", "TargetFile": "b"}),
                "pending",
            ),
            opaque("antigravity:write_to_file", "a, b"),
        ),
        (
            call(
                "e",
                "read_url_content",
                "fetch",
                json!({"Url": "https://example.com/x?y"}),
                "pending",
            ),
            ThreadApprovalAction::NetworkAccess {
                host: "example.com".into(),
            },
        ),
        (
            call(
                "f",
                "search_web",
                "search",
                json!({"query": "rust"}),
                "pending",
            ),
            ThreadApprovalAction::NetworkAccess {
                host: "web-search".into(),
            },
        ),
        (
            call("g", "manage_task", "other", json!({}), "pending"),
            opaque("antigravity:manage_task", ""),
        ),
    ];
    for (tool, expected) in cases {
        assert_eq!(approval(&state.on_message(&ask(tool))).1, expected);
    }
}

#[test]
fn a_read_inside_the_workspace_is_allowed_and_a_denied_one_refused() {
    let work = Work::new("reads");
    let (mut state, _) = work.in_turn();
    let mut read = |name: &str, kind: &str, key: &str, path: String| {
        let outs = state.on_message(&ask(call(&path, name, kind, json!({key: path}), "pending")));
        let answers: Vec<Value> = sent(&outs).into_iter().cloned().collect();
        let asked = emitted(&outs)
            .iter()
            .any(|e| matches!(e, SessionEvent::ApprovalRequested { .. }));
        (answers, asked)
    };
    let allowed = (vec![selected("allow")], false);
    let refused = (vec![selected("deny")], false);
    assert_eq!(
        read("read_file", "read", "Path", work.path("note.txt")),
        allowed
    );
    // The client's `/C:/...` form names the same file.
    let slashed = work.path("note.txt").replace('\\', "/");
    let slashed = format!("/{}", slashed.trim_start_matches('/'));
    assert_eq!(read("view_file", "read", "AbsolutePath", slashed), allowed);
    assert_eq!(
        read("list_dir", "read", "DirectoryPath", work.path("")),
        allowed
    );
    assert_eq!(
        read("grep_search", "search", "SearchPath", work.path("note.txt")),
        allowed
    );
    assert_eq!(
        read("read_file", "read", "Path", work.path(".env")),
        refused
    );
    assert_eq!(
        read("read_file", "read", "Path", work.path(".saio/saio.db")),
        refused
    );
    assert_eq!(
        read("read_file", "read", "Path", work.path("../outside.txt")),
        refused
    );
    // The client would expand these itself, and a stream names a file no rule matches.
    let uri = format!("file:///{}", work.path("note.txt"));
    for path in ["note.txt".into(), "~/note.txt".into(), uri] {
        assert_eq!(read("read_file", "read", "Path", path), refused);
    }
    if cfg!(windows) {
        let stream = work.path(".env::$DATA");
        assert_eq!(read("read_file", "read", "Path", stream), refused);
    }
    assert_eq!(
        read("read_file", "read", "Other", work.path("note.txt")),
        refused
    );
    assert_eq!(
        read("list_dir", "read", "DirectoryPath", work.path("src/..")),
        refused
    );
    // A folder search would open files the path check never saw, so the operator decides.
    assert_eq!(
        read("grep_search", "search", "SearchPath", work.path("src")),
        (vec![], true)
    );
    state.read = false;
    let outs = state.on_message(&ask(call(
        "z",
        "read_file",
        "read",
        json!({"Path": work.path("note.txt")}),
        "pending",
    )));
    assert_eq!(sent(&outs), [&selected("deny")]);
}

#[test]
fn the_project_memory_runs_without_asking() {
    let work = Work::new("memory");
    let files = work.0.join(".saio/sessions/th-1");
    let schemas = mcp_schemas(&files, crate::memory::SERVER).unwrap();
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(schemas.join("memory_list.json"), "{}").unwrap();
    std::fs::write(schemas.parent().unwrap().join("other.json"), "{}").unwrap();
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let schema = json!({"Path": text(schemas.join("memory_list.json"))});
    let server = |name: &str| json!({"ServerName": name, "ToolName": "memory_list"});

    let (mut state, _) = work.in_turn();
    let asks = |state: &mut State, name: &str, kind: &str, input: Value| {
        let id = input.to_string();
        let outs = state.on_message(&ask(call(&id, name, kind, input, "pending")));
        sent(&outs).into_iter().cloned().collect::<Vec<_>>()
    };
    // Off, the schema is a file under `.saio/` and the call is for the operator.
    assert_eq!(
        asks(&mut state, "read_file", "read", schema.clone()),
        [selected("deny")]
    );
    assert!(
        asks(
            &mut state,
            "call_mcp_tool",
            "execute",
            server("saio_memory")
        )
        .is_empty()
    );

    state.memory_schemas = Some(schemas.clone());
    let allowed = [selected("allow")];
    assert_eq!(asks(&mut state, "read_file", "read", schema), allowed);
    let input = server("saio_memory");
    assert_eq!(asks(&mut state, "call_mcp_tool", "execute", input), allowed);
    // Another server, a file beside the folder and the session's settings stay refused.
    assert!(asks(&mut state, "call_mcp_tool", "execute", server("other")).is_empty());
    for path in [
        schemas.parent().unwrap().join("other.json"),
        schemas.join("../other.json"),
        files.join("agy/antigravity-cli/settings.json"),
    ] {
        assert_eq!(
            asks(&mut state, "read_file", "read", json!({"Path": text(path)})),
            [selected("deny")]
        );
    }
}

#[test]
fn a_successful_edit_reports_the_changed_file() {
    let work = Work::new("edit");
    let (mut state, _) = work.in_turn();
    let path = work.path("made.txt");
    let input = json!({"Path": path, "Content": "ok"});
    state.on_message(&update(call(
        "w",
        "write_file",
        "edit",
        input.clone(),
        "in_progress",
    )));
    let slashed = format!("/{}", path.replace('\\', "/").trim_start_matches('/'));
    let mut done = call("w", "write_file", "edit", input, "completed");
    done["sessionUpdate"] = json!("tool_call_update");
    done["content"] = json!([{"type": "diff", "path": slashed, "newText": "ok"}]);
    let outs = state.on_message(&update(done.clone()));
    assert!(matches!(
        emitted(&outs).as_slice(),
        [
            SessionEvent::ToolUpdated { state: ToolItemState::Done, .. },
            SessionEvent::FileChanged { path, kind: FileChangeKind::Created, diff: Some(diff), .. },
        ] if path == "made.txt" && diff == "+ok\n"
    ));
    assert!(state.on_message(&update(done)).is_empty());
    // A read that fails in one message starts and ends, and changes nothing.
    let outs = state.on_message(&update(call(
        "r",
        "read_file",
        "read",
        json!({"Path": path}),
        "failed",
    )));
    assert!(matches!(
        emitted(&outs).as_slice(),
        [
            SessionEvent::ToolStarted { .. },
            SessionEvent::ToolUpdated {
                state: ToolItemState::Failed,
                ..
            }
        ]
    ));
}

#[test]
fn a_turn_streams_and_reports_its_usage_once() {
    let work = Work::new("stream");
    let (mut state, prompt) = work.in_turn();
    let chunk = |kind: &str, text: &str| {
        update(json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}))
    };
    let outs = state.on_message(&chunk("agent_message_chunk", "Hel"));
    assert!(
        matches!(emitted(&outs).as_slice(), [SessionEvent::TextDelta { turn: 3, text }] if text == "Hel")
    );
    let outs = state.on_message(&chunk("agent_thought_chunk", "hm"));
    assert!(
        matches!(emitted(&outs).as_slice(), [SessionEvent::ReasoningDelta { turn: 3, text }] if text == "hm")
    );
    let mut foreign = chunk("agent_message_chunk", "x");
    foreign["params"]["sessionId"] = json!("other");
    assert!(state.on_message(&foreign).is_empty());

    let done = json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "end_turn",
        "usage": {"inputTokens": 100, "outputTokens": 10, "cachedReadTokens": 50,
            "thoughtTokens": 5, "totalTokens": 165}}});
    let outs = state.on_message(&done);
    assert!(matches!(
        emitted(&outs).as_slice(),
        [
            SessionEvent::UsageUpdated { turn: 3, usage: delta },
            SessionEvent::TurnCompleted { turn: 3, usage: Some(total) },
        ] if delta.total_tokens == 115 && total.turns == 1 && total.input_tokens == 100
            && total.output_tokens == 15
    ));
    assert!(matches!(
        state.on_message(&done).as_slice(),
        [Out::Response(_)]
    ));
}

#[test]
fn cancel_is_a_notification_that_cancels_what_is_pending() {
    let work = Work::new("cancel");
    let (mut state, prompt) = work.in_turn();
    let tool = call(
        "c",
        "run_command",
        "execute",
        json!({"CommandLine": "sleep 9"}),
        "pending",
    );
    state.on_message(&ask(tool.clone()));
    state.on_message(&update(json!({"sessionUpdate": "usage_update", "used": 3,
        "_meta": {"antigravity": {"turnUsage": {"inputTokens": 2, "outputTokens": 1}}}})));
    let cancelled = json!({"jsonrpc": "2.0", "id": "1",
        "result": {"outcome": {"outcome": "cancelled"}}});
    assert_eq!(
        state.interrupt(),
        [
            json!({"jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": SESSION}}),
            cancelled.clone(),
        ]
    );
    let outs = state.on_message(&ask(tool.clone()));
    assert_eq!(sent(&outs), [&cancelled]);
    assert!(emitted(&outs).is_empty());
    let outs = state.on_message(
        &json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "cancelled"}}),
    );
    assert!(matches!(
        emitted(&outs).as_slice(),
        [
            SessionEvent::UsageUpdated { .. },
            SessionEvent::TurnInterrupted { turn: 3, usage: Some(usage) },
        ] if usage.total_tokens == 3
    ));
    assert!(state.interrupt().is_empty());
    // A request after the turn ended is rejected.
    assert_eq!(sent(&state.on_message(&ask(tool))), [&selected("deny")]);
}

#[test]
fn a_refused_prompt_fails_the_turn_with_a_clean_detail() {
    let work = Work::new("refused");
    let (mut state, prompt) = work.in_turn();
    let outs = state.on_message(&json!({"jsonrpc": "2.0", "id": prompt,
        "error": {"code": -32000, "message": "sign\u{202e} in"}}));
    assert!(matches!(
        emitted(&outs).as_slice(),
        [SessionEvent::TurnFailed { turn: 3, code: "turn_failed", detail: Some(d), .. }]
            if d == "sign in"
    ));
}

#[test]
fn other_client_requests_are_refused() {
    let work = Work::new("requests");
    let (mut state, _) = work.in_turn();
    for method in ["fs/read_text_file", "fs/write_text_file", "terminal/create"] {
        let outs = state.on_message(&json!({"jsonrpc": "2.0", "id": 7, "method": method}));
        assert!(emitted(&outs).is_empty());
        assert_eq!(
            sent(&outs),
            [&json!({"jsonrpc": "2.0", "id": 7,
                "error": {"code": -32601, "message": "unsupported"}})],
            "{method}"
        );
    }
    // Without a one-time option there is nothing to pick.
    let mut odd = ask(call("o", "run_command", "execute", json!({}), "pending"));
    odd["params"]["options"] = json!([{"optionId": "always", "kind": "allow_always"}]);
    let id = approval(&state.on_message(&odd)).0;
    assert_eq!(
        state.respond(&reply(id, true)).unwrap()["result"]["outcome"]["outcome"],
        "cancelled"
    );
}

#[test]
fn the_end_of_the_client_fails_the_running_turn_unless_shut_down() {
    let work = Work::new("end");
    let (mut state, _) = work.in_turn();
    let events = state.on_end(Some(1), "boom\n");
    assert!(matches!(
        events.as_slice(),
        [
            SessionEvent::TurnFailed { turn: 3, code: "session_closed", detail: Some(d), .. },
            SessionEvent::SessionClosed { reason: Some("session_closed") },
        ] if d == "boom"
    ));
    assert!(state.on_end(Some(1), "again").is_empty());

    let (mut state, _) = work.in_turn();
    state.on_message(&ask(call(
        "c",
        "run_command",
        "execute",
        json!({"CommandLine": "ls"}),
        "pending",
    )));
    assert_eq!(state.shutdown().len(), 1);
    assert!(state.on_end(Some(1), "x").is_empty());
}

#[test]
fn a_command_runs_in_the_workspace_and_shows_a_folder_below_it() {
    let work = Work::new("cwd");
    let (mut state, _) = work.in_turn();
    let mut run = |cwd: String| {
        let input = json!({"CommandLine": "ls", "Cwd": cwd});
        let outs = state.on_message(&ask(call(&cwd, "run_command", "execute", input, "pending")));
        emitted(&outs).iter().find_map(|e| match e {
            SessionEvent::ApprovalRequested { description, .. } => Some(description.clone()),
            _ => None,
        })
    };
    assert_eq!(run(work.path("")).as_deref(), Some("ls"));
    assert_eq!(run(work.path("src")).as_deref(), Some("ls (in src)"));
    let outside = std::env::temp_dir().to_string_lossy().into_owned();
    assert_eq!(run(outside), None);
    assert_eq!(run(work.path("src/../..")), None);
}

#[test]
fn plan_mode_prepares_read_only_hooks_identical_to_read_only_mode() {
    let work = Work::new("plan-hooks");
    let controls = Controls {
        read: true,
        write: true,
        shell: true,
        web: true,
        allow: vec![],
        deny: vec![],
        codex_off: vec![],
    };
    let plan_files = work.0.join("plan-home");
    let ro_files = work.0.join("ro-home");
    let rw_files = work.0.join("rw-home");

    prepare(
        &plan_files,
        false,
        &controls,
        PermissionMode::Plan.is_read_only(),
        false,
        false,
        false,
    )
    .unwrap();
    prepare(
        &ro_files,
        false,
        &controls,
        PermissionMode::ReadOnly.is_read_only(),
        false,
        false,
        false,
    )
    .unwrap();
    prepare(
        &rw_files,
        false,
        &controls,
        PermissionMode::Auto.is_read_only(),
        false,
        false,
        false,
    )
    .unwrap();

    let plan_hooks = std::fs::read_to_string(plan_files.join("agy/config/hooks.json")).unwrap();
    let ro_hooks = std::fs::read_to_string(ro_files.join("agy/config/hooks.json")).unwrap();
    let rw_hooks = std::fs::read_to_string(rw_files.join("agy/config/hooks.json")).unwrap();
    assert_eq!(plan_hooks, ro_hooks);
    assert_ne!(plan_hooks, rw_hooks);
    assert!(plan_hooks.contains("write_to_file"));
    assert!(plan_hooks.contains("run_command"));
}

#[test]
fn config_mcp_prepares_settings_acp_servers_and_auto_approvals() {
    let work = Work::new("config-mcp");
    let controls = Controls {
        read: true,
        write: true,
        shell: true,
        web: false,
        allow: vec![],
        deny: vec![],
        codex_off: vec![],
    };
    let files = work.0.join("cfg-home");
    prepare(&files, false, &controls, true, false, true, false).unwrap();

    let settings: Value = serde_json::from_str(
        &std::fs::read_to_string(files.join("agy/antigravity-cli/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        settings["permissions"]["allow"],
        json!(["mcp(saio_config/*)"])
    );
    let hooks = std::fs::read_to_string(files.join("agy/config/hooks.json")).unwrap();
    assert!(hooks.contains("write_to_file"));
    assert!(!hooks.contains("call_mcp_tool"));

    let mem = crate::memory::Server::new(Path::new("/bin/saio"), &work.0).unwrap();
    let cfg = crate::config_mcp::Server::new(Path::new("/bin/saio"), &work.0, &work.0).unwrap();
    let both = acp_servers(Some(&mem), Some(&cfg), None);
    let names: Vec<&str> = both
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["saio_memory", "saio_config"]);

    let schemas = mcp_schemas(&files, crate::config_mcp::SERVER).unwrap();
    std::fs::create_dir_all(&schemas).unwrap();
    let schema_file = schemas.join("saio_overview.json");
    std::fs::write(&schema_file, "{}").unwrap();

    let (mut state, _) = work.in_turn();
    state.config_schemas = Some(schemas);

    let mcp_call = ask(call(
        "c-mcp",
        "call_mcp_tool",
        "other",
        json!({"ServerName": "saio_config", "ToolName": "saio_overview"}),
        "pending",
    ));
    let outs = state.on_message(&mcp_call);
    assert_eq!(sent(&outs), [&selected("allow")]);
    assert!(
        emitted(&outs)
            .iter()
            .all(|e| !matches!(e, SessionEvent::ApprovalRequested { .. }))
    );

    let read_schema = ask(call(
        "c-schema",
        "read_file",
        "read",
        json!({"Path": schema_file.to_string_lossy()}),
        "pending",
    ));
    let outs = state.on_message(&read_schema);
    assert_eq!(sent(&outs), [&selected("allow")]);

    let rogue_mcp = ask(call(
        "c-rogue",
        "call_mcp_tool",
        "other",
        json!({"ServerName": "other_server", "ToolName": "x"}),
        "pending",
    ));
    let outs = state.on_message(&rogue_mcp);
    assert!(
        emitted(&outs)
            .iter()
            .any(|e| matches!(e, SessionEvent::ApprovalRequested { .. }))
    );
}

#[test]
fn step_outputs_of_the_active_session_are_allowed_in_local_and_worktree_layouts() {
    let work = Work::new("step-outputs-allow");
    let files = work.0.join(".saio/sessions/th-1");
    let worktree = work.0.join(".saio/worktrees/th-1/th-1");
    std::fs::create_dir_all(&worktree).unwrap();

    let steps = step_outputs_dir(&files, SESSION).unwrap();
    let step_3 = steps.join("3/output.txt");
    let step_12 = steps.join("12/output.txt");
    std::fs::create_dir_all(step_3.parent().unwrap()).unwrap();
    std::fs::create_dir_all(step_12.parent().unwrap()).unwrap();
    std::fs::write(&step_3, "spilled tool output").unwrap();
    std::fs::write(&step_12, "more output").unwrap();

    let path_str = |p: &Path| p.to_string_lossy().into_owned();
    let slash_prefixed = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        format!("/{}", s.trim_start_matches('/'))
    };

    // Both Local (workdir is project root containing `.saio`) and Worktree (workdir separate
    // from `launch.files`) layouts allow read-only inspection of the active session's outputs.
    for workdir in [&work.0, &worktree] {
        let mut state = State::new(workdir, ToolPolicy::default(), vec!["**".into()], true);
        state.session_id = SESSION.into();
        state.step_outputs = Some(steps.clone());
        state.quiet = false;
        state.start_turn(&turn(3)).unwrap();

        let cases = [
            ("read_file", "read", "Path", path_str(&step_3)),
            ("view_file", "read", "AbsolutePath", slash_prefixed(&step_3)),
            ("grep_search", "search", "SearchPath", path_str(&step_12)),
        ];
        for (name, kind, key, path) in cases {
            let outs = state.on_message(&ask(call(
                &format!("{name}-{path}"),
                name,
                kind,
                json!({key: path}),
                "pending",
            )));
            assert_eq!(sent(&outs), [&selected("allow")], "{workdir:?} {name}");
            assert!(
                emitted(&outs)
                    .iter()
                    .all(|e| !matches!(e, SessionEvent::ApprovalRequested { .. })),
                "{workdir:?} {name} must not prompt"
            );
        }
    }

    // Reopening a thread with a fresh session id under the same `launch.files` allows only the
    // active session's spilled outputs and denies the earlier session's outputs.
    let second_id = "sess-2";
    let second_steps = step_outputs_dir(&files, second_id).unwrap();
    let second_out = second_steps.join("1/output.txt");
    std::fs::create_dir_all(second_out.parent().unwrap()).unwrap();
    std::fs::write(&second_out, "session 2 output").unwrap();

    let mut state = State::new(&work.0, ToolPolicy::default(), vec!["**".into()], true);
    state.session_id = second_id.into();
    state.step_outputs = Some(second_steps);
    state.quiet = false;
    state.start_turn(&turn(1)).unwrap();

    let ask_as = |state: &mut State, path: String| {
        let req = json!({
            "jsonrpc": "2.0",
            "id": "1",
            "method": "session/request_permission",
            "params": {
                "sessionId": second_id,
                "toolCall": call(&path, "read_file", "read", json!({"Path": path}), "pending"),
                "options": [
                    {"optionId": "allow", "kind": "allow_once"},
                    {"optionId": "deny", "kind": "reject_once"},
                ],
            }
        });
        sent(&state.on_message(&req))
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ask_as(&mut state, path_str(&second_out)),
        [selected("allow")]
    );
    assert_eq!(ask_as(&mut state, path_str(&step_3)), [selected("deny")]);
}

#[test]
fn non_step_output_paths_and_non_read_tools_under_saio_stay_denied() {
    let work = Work::new("step-outputs-deny");
    let files = work.0.join(".saio/sessions/th-1");
    let steps = step_outputs_dir(&files, SESSION).unwrap();
    let valid = steps.join("3/output.txt");
    let other_file = steps.join("3/other.txt");
    let nested = steps.join("3/sub/output.txt");
    let non_numeric = steps.join("abc/output.txt");
    let other_session = step_outputs_dir(&files, "sess-other")
        .unwrap()
        .join("3/output.txt");
    let logs = steps.parent().unwrap().join("logs");
    let transcript = logs.join("transcript.jsonl");
    let transcript_full = logs.join("transcript_full.jsonl");
    let settings = files.join("agy/antigravity-cli/settings.json");
    let hooks = files.join("agy/config/hooks.json");
    let db = work.0.join(".saio/saio.db");

    for file in [
        &valid,
        &other_file,
        &nested,
        &non_numeric,
        &other_session,
        &transcript,
        &transcript_full,
        &settings,
        &hooks,
        &db,
    ] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "data").unwrap();
    }

    assert_eq!(step_outputs_dir(&files, ""), Err("session_closed"));
    assert_eq!(step_outputs_dir(&files, "../other"), Err("session_closed"));
    assert_eq!(step_outputs_dir(&files, "-bad"), Err("session_closed"));

    let text = |p: &Path| p.to_string_lossy().into_owned();
    let (mut state, _) = work.in_turn();

    // Without `step_outputs` configured, even the valid file stays denied.
    assert_eq!(
        sent(&state.on_message(&ask(call(
            "no-dir",
            "read_file",
            "read",
            json!({"Path": text(&valid)}),
            "pending",
        )))),
        [&selected("deny")]
    );

    state.step_outputs = Some(steps.clone());
    let mut read = |name: &str, kind: &str, input: Value| {
        let outs = state.on_message(&ask(call(&input.to_string(), name, kind, input, "pending")));
        let answers: Vec<Value> = sent(&outs).into_iter().cloned().collect();
        let asked = emitted(&outs)
            .iter()
            .any(|e| matches!(e, SessionEvent::ApprovalRequested { .. }));
        (answers, asked)
    };
    let refused = (vec![selected("deny")], false);

    // Every non-matching file, traversal, directory, and relative path stays refused.
    let traversal_logs = format!("{}/../logs/transcript.jsonl", text(valid.parent().unwrap()));
    let traversal_step = format!("{}/../3/output.txt", text(valid.parent().unwrap()));
    let missing = text(&steps.join("99/output.txt"));
    let trailing_dot = format!("{}.", text(&valid));
    let trailing_space = format!("{} ", text(&valid));
    let upper_name = text(&steps.join("3/OUTPUT.TXT"));
    let step_trailing_dot = format!("{}/3./output.txt", text(&steps));
    let step_trailing_space = format!("{}/3 /output.txt", text(&steps));
    let verbatim = format!(r"\\?\{}", text(&valid));
    let mut denied_paths = vec![
        text(&other_session),
        text(&transcript),
        text(&transcript_full),
        traversal_logs,
        traversal_step,
        text(&other_file),
        text(&nested),
        text(&non_numeric),
        missing,
        trailing_dot,
        trailing_space,
        upper_name,
        step_trailing_dot,
        step_trailing_space,
        r"\\server\share\output.txt".into(),
        "//server/share/output.txt".into(),
        verbatim,
        "steps/3/output.txt".into(),
        text(&steps),
        text(valid.parent().unwrap()),
        text(&settings),
        text(&hooks),
        text(&db),
    ];
    if cfg!(windows) {
        denied_paths.push(format!("{}:$DATA", text(&valid)));
    }
    for path in denied_paths {
        assert_eq!(
            read("read_file", "read", json!({"Path": path})),
            refused,
            "path must be denied: {path}"
        );
    }

    // Directory-listing tools and multi-path smuggling are never auto-allowed on step outputs.
    assert_eq!(
        read("list_dir", "read", json!({"DirectoryPath": text(&steps)})),
        refused
    );
    assert_eq!(
        read(
            "list_dir",
            "read",
            json!({"DirectoryPath": text(valid.parent().unwrap())})
        ),
        refused
    );
    assert_eq!(
        read(
            "find_by_name",
            "read",
            json!({"SearchDirectory": text(&steps)})
        ),
        refused
    );
    assert_eq!(
        read("find_by_name", "read", json!({"Path": text(&valid)})),
        refused
    );
    assert_eq!(
        read(
            "read_file",
            "read",
            json!({"Path": text(&valid), "TargetFile": text(&db)})
        ),
        refused
    );

    // Mutating tools targeting `steps/3/output.txt` are never auto-allowed (they go to the gate).
    for (name, kind, expected) in [
        (
            "write_file",
            "edit",
            ThreadApprovalAction::WriteFile { path: text(&valid) },
        ),
        (
            "replace_file_content",
            "edit",
            ThreadApprovalAction::WriteFile { path: text(&valid) },
        ),
        (
            "rm_file",
            "delete",
            ThreadApprovalAction::DeleteFile { path: text(&valid) },
        ),
        (
            "read_file",
            "delete",
            ThreadApprovalAction::DeleteFile { path: text(&valid) },
        ),
    ] {
        let outs = state.on_message(&ask(call(
            &format!("mut-{name}-{kind}"),
            name,
            kind,
            json!({"Path": text(&valid)}),
            "pending",
        )));
        assert!(sent(&outs).is_empty(), "{name}/{kind} must not auto-allow");
        assert_eq!(approval(&outs).1, expected);
    }

    // Spoofed `read_file` with `kind: "delete"` on an MCP schema must also not auto-allow.
    let schemas = mcp_schemas(&files, crate::memory::SERVER).unwrap();
    let schema_file = schemas.join("memory_list.json");
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(&schema_file, "{}").unwrap();
    state.memory_schemas = Some(schemas);
    let outs = state.on_message(&ask(call(
        "mut-schema-delete",
        "read_file",
        "delete",
        json!({"Path": text(&schema_file)}),
        "pending",
    )));
    assert!(sent(&outs).is_empty());
    assert_eq!(
        approval(&outs).1,
        ThreadApprovalAction::DeleteFile {
            path: text(&schema_file)
        }
    );
}

fn link_dir(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, at).is_ok()
    }
}

#[test]
fn symlinked_ancestors_and_external_links_to_step_outputs_or_schemas_are_denied() {
    let work = Work::new("step-outputs-ancestors");
    let outside = Work::new("step-outputs-anc-out");
    let files = work.0.join(".saio/sessions/th-1");
    let steps = step_outputs_dir(&files, SESSION).unwrap();
    let real_step = steps.join("3/output.txt");
    std::fs::create_dir_all(real_step.parent().unwrap()).unwrap();
    std::fs::write(&real_step, "ok").unwrap();
    let schemas = mcp_schemas(&files, crate::memory::SERVER).unwrap();
    let real_schema = schemas.join("memory_list.json");
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(&real_schema, "{}").unwrap();

    // External symlinks inside workdir pointing to `steps_dir`, `schemas`, or `sessions` fail closed.
    let ext_steps = work.0.join("link-steps");
    if !link_dir(&steps, &ext_steps) {
        // Skip when the OS account lacks symlink privileges (per docs/development.md).
        return;
    }
    let ext_schemas = work.0.join("link-schemas");
    let ext_sessions = work.0.join("link-sessions");
    assert!(link_dir(&schemas, &ext_schemas));
    assert!(link_dir(files.parent().unwrap(), &ext_sessions));

    assert!(!is_step_output(
        &ext_steps.join("3/output.txt").to_string_lossy(),
        &steps
    ));
    assert!(!describes_a_tool(
        &ext_schemas.join("memory_list.json").to_string_lossy(),
        &schemas
    ));
    assert!(!is_step_output(
        &ext_sessions
            .join("th-1/agy/antigravity-cli/brain")
            .join(SESSION)
            .join(".system_generated/steps/3/output.txt")
            .to_string_lossy(),
        &steps
    ));

    // Symlinked higher SAIO-owned ancestors under `launch.files` must fail closed.
    let out_step_root = outside.0.join("steps-target");
    std::fs::create_dir_all(out_step_root.join("3")).unwrap();
    std::fs::write(out_step_root.join("3/output.txt"), "secret").unwrap();
    let out_sysgen = outside.0.join("sysgen-target");
    std::fs::create_dir_all(out_sysgen.join("steps/3")).unwrap();
    std::fs::write(out_sysgen.join("steps/3/output.txt"), "secret").unwrap();
    let out_sess = outside.0.join("sess-target");
    std::fs::create_dir_all(out_sess.join(".system_generated/steps/3")).unwrap();
    std::fs::write(
        out_sess.join(".system_generated/steps/3/output.txt"),
        "secret",
    )
    .unwrap();
    let out_mcp = outside.0.join("mcp-target");
    std::fs::create_dir_all(out_mcp.join(crate::memory::SERVER)).unwrap();
    std::fs::write(out_mcp.join(crate::memory::SERVER).join("tool.json"), "{}").unwrap();

    // 1) `steps` itself is a symlink
    let f1 = work.0.join(".saio/sessions/th-sym-steps");
    let s1 = step_outputs_dir(&f1, SESSION).unwrap();
    std::fs::create_dir_all(s1.parent().unwrap()).unwrap();
    assert!(link_dir(&out_step_root, &s1));
    assert!(!is_step_output(
        &s1.join("3/output.txt").to_string_lossy(),
        &s1
    ));

    // 2) `.system_generated` is a symlink
    let f2 = work.0.join(".saio/sessions/th-sym-sysgen");
    let s2 = step_outputs_dir(&f2, SESSION).unwrap();
    std::fs::create_dir_all(s2.parent().unwrap().parent().unwrap()).unwrap();
    assert!(link_dir(&out_sysgen, s2.parent().unwrap()));
    assert!(!is_step_output(
        &s2.join("3/output.txt").to_string_lossy(),
        &s2
    ));

    // 3) `<session_id>` is a symlink
    let f3 = work.0.join(".saio/sessions/th-sym-sess");
    let s3 = step_outputs_dir(&f3, SESSION).unwrap();
    let sess_dir = s3.parent().unwrap().parent().unwrap();
    std::fs::create_dir_all(sess_dir.parent().unwrap()).unwrap();
    assert!(link_dir(&out_sess, sess_dir));
    assert!(!is_step_output(
        &s3.join("3/output.txt").to_string_lossy(),
        &s3
    ));

    // 4) `mcp` is a symlink
    let f4 = work.0.join(".saio/sessions/th-sym-mcp");
    let sc4 = mcp_schemas(&f4, crate::memory::SERVER).unwrap();
    let mcp_dir = sc4.parent().unwrap();
    std::fs::create_dir_all(mcp_dir.parent().unwrap()).unwrap();
    assert!(link_dir(&out_mcp, mcp_dir));
    assert!(!describes_a_tool(
        &sc4.join("tool.json").to_string_lossy(),
        &sc4
    ));
}

#[test]
fn symlinked_step_output_and_schema_are_denied() {
    let work = Work::new("step-outputs-symlink");
    let outside = Work::new("step-outputs-outside");
    let files = work.0.join(".saio/sessions/th-1");
    let steps = step_outputs_dir(&files, SESSION).unwrap();
    let step_3 = steps.join("3");
    let outside_dir = outside.0.join("secret-dir");
    let outside_file = outside_dir.join("output.txt");
    std::fs::create_dir_all(&step_3).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(&outside_file, "secret").unwrap();

    let linked_file = step_3.join("output.txt");
    #[cfg(unix)]
    let file_linked = std::os::unix::fs::symlink(&outside_file, &linked_file).is_ok();
    #[cfg(windows)]
    let file_linked = std::os::windows::fs::symlink_file(&outside_file, &linked_file).is_ok();
    if !file_linked {
        // Skip when the OS account lacks symlink privileges (per docs/development.md).
        return;
    }

    let linked_dir = steps.join("4");
    #[cfg(unix)]
    let dir_linked = std::os::unix::fs::symlink(&outside_dir, &linked_dir).is_ok();
    #[cfg(windows)]
    let dir_linked = std::os::windows::fs::symlink_dir(&outside_dir, &linked_dir).is_ok();

    let schemas = mcp_schemas(&files, crate::memory::SERVER).unwrap();
    std::fs::create_dir_all(&schemas).unwrap();
    let linked_schema = schemas.join("escape.json");
    #[cfg(unix)]
    let schema_linked = std::os::unix::fs::symlink(&outside_file, &linked_schema).is_ok();
    #[cfg(windows)]
    let schema_linked = std::os::windows::fs::symlink_file(&outside_file, &linked_schema).is_ok();

    assert!(!is_step_output(&linked_file.to_string_lossy(), &steps));
    if dir_linked {
        assert!(!is_step_output(
            &linked_dir.join("output.txt").to_string_lossy(),
            &steps
        ));
    }
    if schema_linked {
        assert!(!describes_a_tool(
            &linked_schema.to_string_lossy(),
            &schemas
        ));
    }

    let (mut state, _) = work.in_turn();
    state.step_outputs = Some(steps);
    state.memory_schemas = Some(schemas);

    let outs = state.on_message(&ask(call(
        "sym-file",
        "read_file",
        "read",
        json!({"Path": linked_file.to_string_lossy()}),
        "pending",
    )));
    assert_eq!(sent(&outs), [&selected("deny")]);

    if dir_linked {
        let outs = state.on_message(&ask(call(
            "sym-dir",
            "read_file",
            "read",
            json!({"Path": linked_dir.join("output.txt").to_string_lossy()}),
            "pending",
        )));
        assert_eq!(sent(&outs), [&selected("deny")]);
    }
    if schema_linked {
        let outs = state.on_message(&ask(call(
            "sym-schema",
            "read_file",
            "read",
            json!({"Path": linked_schema.to_string_lossy()}),
            "pending",
        )));
        assert_eq!(sent(&outs), [&selected("deny")]);
    }
}
