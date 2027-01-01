use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};

use super::ipc::{
    IpcOp, IpcRequest, IpcResponse, ipc_dir, new_request_id, poll_response, reset_ipc_dir,
    take_requests, write_request, write_response,
};
use super::{SERVER, Server, TOOLS, claude_tools, is_claude_tool, mcp, valid_id, valid_token};

fn temp_project() -> crate::project::tests::Scratch {
    let dir = crate::project::tests::Scratch::new("subagents-mcp");
    std::fs::create_dir_all(dir.0.join(".saio")).unwrap();
    dir
}

#[test]
fn server_config_builders_and_tool_names() {
    let server = Server::new(
        Path::new("/usr/bin/saio"),
        Path::new("/proj"),
        "th_123",
        "0123456789abcdef0123456789abcdef",
    )
    .expect("valid server");

    assert_eq!(
        server.args(),
        [
            "--subagent-mcp",
            "/proj",
            "th_123",
            "0123456789abcdef0123456789abcdef"
        ]
    );
    assert_eq!(server.claude_entry()["type"], "stdio");
    assert_eq!(server.acp_server()["name"], SERVER);
    assert_eq!(
        server.codex_entry()["default_tools_approval_mode"],
        "approve"
    );

    let claude = claude_tools();
    assert_eq!(claude.len(), TOOLS.len());
    for tool in &claude {
        assert!(is_claude_tool(tool), "expected {tool} to match");
    }
    assert!(!is_claude_tool("mcp__saio_subagents__unknown"));
    assert!(!is_claude_tool("mcp__other__subagent_spawn"));

    // Reject invalid ids and tokens.
    assert!(!valid_id("../escape"));
    assert!(!valid_token("short"));
    assert!(!valid_token("not-hex-characters!!"));
    assert!(
        Server::new(
            Path::new("/saio"),
            Path::new("/proj"),
            "../bad",
            "0123456789abcdef"
        )
        .is_none()
    );
}

#[test]
fn ipc_round_trip_and_reset() {
    let dir = temp_project();
    let ipc = reset_ipc_dir(&dir.0, "th_parent").unwrap();
    let req = IpcRequest {
        request_id: new_request_id(),
        token: "0123456789abcdef0123456789abcdef".into(),
        op: IpcOp::List,
    };
    write_request(&ipc, &req).unwrap();
    let taken = take_requests(&ipc);
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0], req);
    // Consumed requests are deleted.
    assert!(take_requests(&ipc).is_empty());

    let res = IpcResponse::ok(req.request_id.clone(), json!({"subagents": []}));
    write_response(&ipc, &res).unwrap();
    let got = poll_response(
        &ipc,
        &req.request_id,
        Duration::from_secs(2),
        &AtomicBool::new(false),
    )
    .expect("response");
    assert_eq!(got, res);

    // Reset wipes leftover files cleanly.
    write_request(&ipc, &req).unwrap();
    let ipc2 = reset_ipc_dir(&dir.0, "th_parent").unwrap();
    assert_eq!(ipc, ipc2);
    assert!(take_requests(&ipc).is_empty());
}

#[test]
fn mcp_handshake_tools_list_and_ipc_call() {
    let dir = temp_project();
    let thread_id = "th_parent";
    let token = "abcdef0123456789abcdef0123456789";
    let ipc = reset_ipc_dir(&dir.0, thread_id).unwrap();

    // Background responder simulates ThreadSupervisor handling one List request.
    let ipc_responder = ipc.clone();
    let expected_token = token.to_owned();
    let handle = std::thread::spawn(move || {
        for _ in 0..100 {
            if let Some(req) = take_requests(&ipc_responder).into_iter().next() {
                assert_eq!(req.token, expected_token);
                assert_eq!(req.op, IpcOp::List);
                write_response(
                    &ipc_responder,
                    &IpcResponse::ok(req.request_id, json!({"subagents": [{"id": "sa_1"}]})),
                )
                .unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never received IPC request");
    });

    let input = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "subagent_list", "arguments": {}}}),
    );
    let mut output = Vec::new();
    mcp::serve(
        &dir.0,
        thread_id,
        token,
        Cursor::new(input.as_bytes()),
        &mut output,
    )
    .unwrap();
    handle.join().unwrap();

    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "saio-subagents");
    let listed = lines[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), TOOLS.len());
    let text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("sa_1"), "unexpected response: {text}");
    assert!(lines[2]["result"]["isError"].is_null());
}

#[test]
fn ipc_rejects_invalid_thread_id() {
    let dir = temp_project();
    assert!(ipc_dir(&dir.0, "../outside", true).is_err());
    assert!(ipc_dir(&dir.0, "", true).is_err());
}
