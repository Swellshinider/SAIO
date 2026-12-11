use super::*;

// ---- Interactive sessions ------------------------------------------------------------

use crate::run::session::SessionOpen;
#[cfg(windows)]
use crate::run::session::{ApprovalReply, SessionEvent, SessionTurn};

fn session_open(fx: &Fx, profile: AgentProfile) -> SessionOpen {
    SessionOpen {
        thread_id: "th-1".into(),
        profile,
        model_override: None,
        policy: ToolPolicy::default(),
        permission_mode: PermissionMode::Ask,
        location: ExecutionLocation::Worktree,
        workdir: fx.work.clone(),
        idle_timeout: Duration::from_secs(600),
        allow_unverified: false,
        memory: false,
    }
}

#[cfg(windows)]
fn turn(turn: u32, text: &str) -> SessionTurn {
    SessionTurn {
        turn,
        text: text.into(),
        permission_mode: PermissionMode::Ask,
        model_override: None,
    }
}

#[cfg(windows)]
/// The next event that is not a streamed fragment or usage, or a panic after a while.
fn next_event(events: &std::sync::mpsc::Receiver<SessionEvent>) -> SessionEvent {
    events
        .recv_timeout(Duration::from_secs(20))
        .expect("an event from the session")
}

#[test]
fn a_client_build_not_verified_for_sessions_is_refused() {
    let fx = Fx::new("claude", "say 2.0.1 (Claude Code)");
    let (tx, _rx) = std::sync::mpsc::channel();
    let refused = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx);
    assert_eq!(refused.err(), Some("session_unverified"));
    assert_eq!(
        session_verified("claude-code", Some("2.1.332 (Claude Code)")),
        cfg!(windows)
    );
    assert_eq!(
        session_verified("codex", Some("codex-cli 0.172.0")),
        cfg!(windows)
    );
    assert!(!session_verified("codex", Some("codex-cli 0.173.0")));
    assert!(!session_verified("claude-code", None));
}

#[test]
fn an_unverified_build_starts_when_the_operator_allows_it() {
    let fx = Fx::new("claude", "say 2.0.1 (Claude Code)\n---\nargv\nexit 0");
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut open = session_open(&fx, profile("coder", |_| {}));
    open.allow_unverified = true;
    let result = fx.backend.open_session(open, tx);
    // It is started, and fails only because this fake never answers the handshake.
    assert_eq!(result.err(), Some("session_closed"));
    assert!(
        fx.saw("argv-1.txt")
            .lines()
            .any(|a| a == "--setting-sources=")
    );
}

#[test]
fn claude_sessions_offer_gated_bash_for_autonomous_git_without_a_general_shell() {
    for right in 0..3 {
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::ReadOnly,
        ] {
            let fx = Fx::new(
                "claude",
                r#"say 2.1.332 (Claude Code)
---
argv
readline
say {"type":"control_response","response":{"subtype":"success","request_id":"{id}","response":{}}}
hang"#,
            );
            let profile = profile("coder", |input| {
                input.permissions.shell_execute = false;
                input.permissions.git.commit = right == 0;
                input.permissions.git.push = right == 1;
                input.permissions.git.pull_request = right == 2;
            });
            let controls =
                agent::controls(Client::ClaudeCode, &profile, &ToolPolicy::default()).unwrap();
            assert!(!controls.shell, "workflow controls keep Bash off");
            let mut config = session_open(&fx, profile);
            config.permission_mode = mode;
            config.allow_unverified = true;
            let (tx, _rx) = std::sync::mpsc::channel();
            let mut session = fx.backend.open_session(config, tx).unwrap();
            let argv: Vec<String> = fx.saw("argv-1.txt").lines().map(str::to_owned).collect();
            let tools = argv.iter().position(|arg| arg == "--tools").unwrap();
            assert_eq!(
                argv[tools + 1].contains("Bash"),
                mode != PermissionMode::ReadOnly
            );
            let settings: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(
                    fx.backend
                        .root
                        .join(".saio/sessions/th-1/claude-settings.json"),
                )
                .unwrap(),
            )
            .unwrap();
            assert!(
                !settings["permissions"]["allow"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("Bash"))
            );
            assert_eq!(
                settings["permissions"]["ask"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("Bash")),
                mode != PermissionMode::ReadOnly
            );
            session.shutdown();
        }
    }
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_claude_code_session_runs_two_turns_on_one_process_and_asks_before_a_write() {
    let fx = Fx::new(
        "claude",
        r#"say 2.1.332 (Claude Code)
---
argv
readline
say {"type":"control_response","response":{"subtype":"success","request_id":"{id}","response":{}}}
readline
say {"type":"system","subtype":"init","session_id":"s-1","tools":["Read","Grep","Glob"],"mcp_servers":[],"permissionMode":"default"}
say {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}}
say {"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"a.txt","content":"hi"},"tool_use_id":"toolu_1"}}
readline
say {"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.02,"usage":{"input_tokens":3,"output_tokens":4,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"model_usage_since_last_result":{"m":{"costUSD":0.02}}}
readline
say {"type":"system","subtype":"init","session_id":"s-1","tools":["Read","Grep","Glob"],"mcp_servers":[],"permissionMode":"default"}
say {"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.03,"usage":{"input_tokens":1,"output_tokens":1,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"model_usage_since_last_result":{"m":{"costUSD":0.01}}}
hang"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx)
        .expect("the session opens");
    let argv = fx.saw("argv-1.txt");
    for flag in [
        "--input-format",
        "--permission-prompt-tool",
        "--restricted",
        "--no-session-persistence",
        "--setting-sources=",
    ] {
        assert!(argv.lines().any(|a| a == flag), "{flag} in {argv}");
    }

    session.send_turn(turn(1, "PROMPT-ONE")).unwrap();
    let mut asked = None;
    let mut completed = None;
    let mut started = false;
    let mut text = String::new();
    while completed.is_none() {
        match next_event(&rx) {
            SessionEvent::Started { session_ref } => {
                started = session_ref.is_some_and(|r| r.session_id == "s-1" && !r.resumable);
            }
            SessionEvent::TextDelta { text: t, .. } => text.push_str(&t),
            SessionEvent::ApprovalRequested {
                turn: 1,
                request_id,
                action,
                ..
            } => {
                assert!(matches!(action, ThreadApprovalAction::WriteFile { .. }));
                session
                    .respond_approval(ApprovalReply {
                        request_id: request_id.clone(),
                        turn: 1,
                        approved: false,
                        reason: Some("operator_denied"),
                    })
                    .unwrap();
                asked = Some(request_id);
            }
            SessionEvent::TurnCompleted { turn: 1, usage } => completed = Some(usage),
            SessionEvent::TurnFailed { code, detail, .. } => panic!("{code} {detail:?}"),
            _ => {}
        }
    }
    assert!(started);
    assert_eq!(text, "Hello");
    assert!(asked.is_some());
    let usage = completed.flatten().expect("usage of the turn");
    assert_eq!(usage.cost_usd, Some(0.02));

    session.send_turn(turn(2, "PROMPT-TWO")).unwrap();
    loop {
        match next_event(&rx) {
            SessionEvent::TurnCompleted { turn: 2, usage } => {
                assert_eq!(usage.and_then(|u| u.cost_usd), Some(0.01));
                break;
            }
            SessionEvent::TurnFailed { code, .. } => panic!("{code}"),
            _ => {}
        }
    }
    let lines = fx.saw("lines-1.txt");
    assert!(lines.contains("\"initialize\""), "{lines}");
    assert!(lines.contains("PROMPT-ONE") && lines.contains("PROMPT-TWO"));
    assert!(
        lines.contains("\"perm-1\"") && lines.contains("\"deny\""),
        "{lines}"
    );
    session.shutdown();
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_codex_session_starts_a_thread_and_runs_a_turn() {
    let fx = Fx::new(
        "codex",
        r#"say codex-cli 0.172.0
---
argv
readline
say {"id":{id},"result":{"userAgent":"x"}}
readline
readline
say {"id":{id},"result":{"thread":{"id":"native-th"}}}
readline
say {"id":{id},"result":{"turn":{"id":"t-1","status":"inProgress"}}}
say {"method":"item/agentMessage/delta","params":{"threadId":"native-th","turnId":"t-1","itemId":"m1","delta":"Hi"}}
say {"method":"thread/tokenUsage/updated","params":{"threadId":"native-th","turnId":"t-1","tokenUsage":{"total":{"inputTokens":5,"cachedInputTokens":0,"outputTokens":2,"reasoningOutputTokens":0,"totalTokens":7},"last":{"inputTokens":5,"cachedInputTokens":0,"outputTokens":2,"reasoningOutputTokens":0,"totalTokens":7}}}}
say {"method":"turn/completed","params":{"threadId":"native-th","turn":{"id":"t-1","status":"completed","error":null}}}
hang"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, codex_profile(|_| {})), tx)
        .expect("the session opens");
    match next_event(&rx) {
        SessionEvent::Started { session_ref } => {
            assert_eq!(session_ref.unwrap().session_id, "native-th");
        }
        other => panic!("{other:?}"),
    }
    assert!(fx.saw("argv-1.txt").lines().any(|a| a == "app-server"));
    session.send_turn(turn(1, "PROMPT-ONE")).unwrap();
    let mut text = String::new();
    loop {
        match next_event(&rx) {
            SessionEvent::TextDelta { text: t, .. } => text.push_str(&t),
            SessionEvent::TurnCompleted { turn: 1, usage } => {
                assert_eq!(
                    usage.map(|u| (u.input_tokens, u.output_tokens)),
                    Some((5, 2))
                );
                break;
            }
            SessionEvent::TurnFailed { code, detail, .. } => panic!("{code} {detail:?}"),
            _ => {}
        }
    }
    assert_eq!(text, "Hi");
    let lines = fx.saw("lines-1.txt");
    for needle in [
        "\"thread/start\"",
        "\"untrusted\"",
        "\"turn/start\"",
        "PROMPT-ONE",
    ] {
        assert!(lines.contains(needle), "{needle} in {lines}");
    }
    session.shutdown();
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_client_that_dies_mid_turn_closes_the_session() {
    let fx = Fx::new(
        "claude",
        r#"say 2.1.332 (Claude Code)
---
readline
say {"type":"control_response","response":{"subtype":"success","request_id":"{id}","response":{}}}
readline
err CRASH-DETAIL
exit 3"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx)
        .expect("the session opens");
    session.send_turn(turn(1, "go")).unwrap();
    let mut failed = false;
    loop {
        match next_event(&rx) {
            SessionEvent::TurnFailed { code, .. } => {
                assert_eq!(code, "session_closed");
                failed = true;
            }
            SessionEvent::SessionClosed { reason } => {
                assert_eq!(reason, Some("session_closed"));
                break;
            }
            _ => {}
        }
    }
    assert!(failed);
}
