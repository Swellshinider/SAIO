use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::project::tests::Scratch;

fn project(label: &str) -> Scratch {
    let dir = Scratch::new(label);
    fs::create_dir_all(dir.0.join(project::DIR)).unwrap();
    dir
}

fn files(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join(project::DIR).join(DIR))
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".lock")
        .collect();
    names.sort();
    names
}

#[test]
fn concurrent_first_writes_succeed() {
    let dir = project("memory-concurrent-first");
    let barrier = std::sync::Barrier::new(12);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..12)
            .map(|n| {
                let root = &dir.0;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    write(root, &format!("entry {n}"))
                })
            })
            .collect();
        for job in jobs {
            job.join().unwrap().unwrap();
        }
    });
    assert_eq!(list(&dir.0).unwrap().len(), 12);
}

#[test]
fn a_lock_file_link_is_not_followed() {
    let (dir, outside) = (
        project("memory-lock-link"),
        Scratch::new("memory-lock-outside"),
    );
    let memory = dir.0.join(project::DIR).join(DIR);
    fs::create_dir(&memory).unwrap();
    let target = outside.0.join("target");
    fs::write(&target, "keep").unwrap();
    if link_file(&target, &memory.join(".lock")) {
        assert!(write(&dir.0, "note").is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "keep");
    }
}

#[test]
fn an_update_waiting_for_a_delete_does_not_restore_the_entry() {
    let dir = project("memory-update-delete");
    let id = write(&dir.0, "forget this").unwrap();
    let memory_dir = dir.0.join(project::DIR).join(DIR);
    let guard = lock(&memory_dir).unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let root = &dir.0;
        let id = &id;
        scope.spawn(move || {
            started_tx.send(()).unwrap();
            done_tx.send(update(root, id, "updated")).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        fs::remove_file(memory_dir.join(format!("{id}.md"))).unwrap();
        drop(guard);
        assert_eq!(done_rx.recv().unwrap(), Err(Error::NotFound));
    });
    assert_eq!(read(&dir.0, &id), Err(Error::NotFound));
}

fn link_dir(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(target, at);
    made.is_ok()
}

fn link_file(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, at);
    made.is_ok()
}

#[test]
fn an_entry_goes_through_write_read_update_list_and_delete() {
    let dir = project("memory-round");
    assert_eq!(list(&dir.0).unwrap(), Vec::new());
    let first = write(&dir.0, "  Use pnpm, never npm.  ").unwrap();
    let second = write(&dir.0, "Do not ask before running the tests.").unwrap();
    assert!(valid_id(&first) && valid_id(&second) && first != second);
    assert_eq!(read(&dir.0, &first).unwrap().text, "Use pnpm, never npm.");
    // The file is the entry, and nothing else is left in the folder.
    assert_eq!(
        fs::read_to_string(
            dir.0
                .join(project::DIR)
                .join(DIR)
                .join(format!("{first}.md"))
        )
        .unwrap(),
        "Use pnpm, never npm."
    );
    assert_eq!(files(&dir.0).len(), 2);

    update(&dir.0, &first, "Use pnpm.").unwrap();
    let all = list(&dir.0).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|e| e.id == first && e.text == "Use pnpm."));
    assert_eq!(files(&dir.0).len(), 2);

    delete(&dir.0, &first).unwrap();
    assert_eq!(read(&dir.0, &first), Err(Error::NotFound));
    assert_eq!(delete(&dir.0, &first), Err(Error::NotFound));
    assert_eq!(update(&dir.0, &first, "x"), Err(Error::NotFound));
    assert_eq!(list(&dir.0).unwrap().len(), 1);
}

#[test]
fn an_id_is_validated_on_every_call() {
    let dir = project("memory-ids");
    write(&dir.0, "keep").unwrap();
    for bad in [
        "",
        "../x",
        "a/b",
        "a\\b",
        "A",
        "x.md",
        "x y",
        &"a".repeat(65),
    ] {
        assert!(!valid_id(bad), "{bad:?}");
        let invalid = Err(Error::Validation("memory_id_invalid"));
        assert_eq!(read(&dir.0, bad).map(|_| ()), invalid, "{bad:?}");
        assert_eq!(update(&dir.0, bad, "x"), invalid, "{bad:?}");
        assert_eq!(delete(&dir.0, bad), invalid, "{bad:?}");
    }
    assert!(valid_id(&"a".repeat(64)) && valid_id("0a-9z"));
    assert_eq!(list(&dir.0).unwrap().len(), 1);
}

#[test]
fn an_entry_is_bounded_and_the_count_is_capped() {
    let dir = project("memory-bounds");
    assert_eq!(
        write(&dir.0, "   "),
        Err(Error::Validation("memory_text_required"))
    );
    assert_eq!(
        write(&dir.0, &"x".repeat(MAX_CHARS + 1)),
        Err(Error::Validation("memory_text_too_long"))
    );
    let exact = "é".repeat(MAX_CHARS);
    let id = write(&dir.0, &exact).unwrap();
    assert_eq!(read(&dir.0, &id).unwrap().text, exact);
    assert_eq!(
        update(&dir.0, &id, &"x".repeat(MAX_CHARS + 1)),
        Err(Error::Validation("memory_text_too_long"))
    );
    for n in 1..MAX_ENTRIES {
        write(&dir.0, &format!("entry {n}")).unwrap();
    }
    assert_eq!(list(&dir.0).unwrap().len(), MAX_ENTRIES);
    assert_eq!(
        write(&dir.0, "one more"),
        Err(Error::Validation("memory_full"))
    );
    // A full memory still takes updates and frees room on delete.
    update(&dir.0, &id, "short").unwrap();
    delete(&dir.0, &id).unwrap();
    write(&dir.0, "fits again").unwrap();
}

#[test]
fn text_is_redacted_before_it_is_saved() {
    let dir = project("memory-redact");
    let id = write(
        &dir.0,
        "deploy with password=hunter2hunter2 and\u{1b}[31m color",
    )
    .unwrap();
    let text = read(&dir.0, &id).unwrap().text;
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        text.contains("[redacted]") && !text.contains('\u{1b}'),
        "{text}"
    );
    update(
        &dir.0,
        &id,
        "token: ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    )
    .unwrap();
    assert!(!read(&dir.0, &id).unwrap().text.contains("ghp_abc"));
}

#[test]
fn a_project_without_a_data_folder_has_no_memory() {
    let dir = Scratch::new("memory-none");
    assert_eq!(list(&dir.0), Err(Error::NotInitialized));
    assert_eq!(write(&dir.0, "x"), Err(Error::NotInitialized));
    assert!(!dir.0.join(project::DIR).exists());
}

#[test]
fn links_are_refused() {
    let (dir, outside) = (project("memory-link"), Scratch::new("memory-outside"));
    fs::write(outside.0.join("secret.md"), "secret").unwrap();
    let id = write(&dir.0, "plain").unwrap();
    // An entry that is a link is neither listed nor read, changed or deleted.
    let linked = "0000000000a-0000000b";
    let at = dir
        .0
        .join(project::DIR)
        .join(DIR)
        .join(format!("{linked}.md"));
    if link_file(&outside.0.join("secret.md"), &at) {
        assert_eq!(list(&dir.0).unwrap().len(), 1);
        assert_eq!(read(&dir.0, linked), Err(Error::NotFound));
        assert_eq!(update(&dir.0, linked, "x"), Err(Error::NotFound));
        assert_eq!(delete(&dir.0, linked), Err(Error::NotFound));
        assert_eq!(
            fs::read_to_string(outside.0.join("secret.md")).unwrap(),
            "secret"
        );
    }
    // The folder itself as a link is refused.
    let folder = dir.0.join(project::DIR).join(DIR);
    fs::remove_dir_all(&folder).unwrap();
    if link_dir(&outside.0, &folder) {
        let unsafe_path = Error::Validation("unsafe_path");
        assert_eq!(list(&dir.0), Err(unsafe_path.clone()));
        assert_eq!(write(&dir.0, "x"), Err(unsafe_path.clone()));
        assert_eq!(read(&dir.0, &id).map(|_| ()), Err(unsafe_path.clone()));
        assert_eq!(delete(&dir.0, &id), Err(unsafe_path));
        assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 1);
    }
}

#[test]
fn the_server_configuration_names_this_executable_and_the_project() {
    let server = Server::new(Path::new("/bin/saio"), Path::new("/work/demo")).unwrap();
    let config: Value = serde_json::from_str(&server.claude_config()).unwrap();
    assert_eq!(
        config,
        json!({"mcpServers": {"saio_memory": {
            "type": "stdio",
            "command": "/bin/saio",
            "args": ["--memory-mcp", "/work/demo"],
        }}})
    );
    let table = server.codex_table();
    assert_eq!(table["saio_memory"]["command"], "/bin/saio");
    assert_eq!(
        table["saio_memory"]["args"],
        json!(["--memory-mcp", "/work/demo"])
    );
    assert_eq!(
        table["saio_memory"]["default_tools_approval_mode"],
        "approve"
    );

    let args = server.codex_overrides(true).unwrap();
    assert_eq!(
        args,
        [
            "-c",
            "mcp_servers.saio_memory.command='/bin/saio'",
            "-c",
            "mcp_servers.saio_memory.args=['--memory-mcp','/work/demo']",
            "-c",
            "mcp_servers.saio_memory.default_tools_approval_mode=approve",
        ]
    );
    // A path a shim cannot take, or a literal string cannot hold, is not offered.
    let spaced = Server::new(Path::new("/my bin/saio"), Path::new("/work/demo")).unwrap();
    assert!(spaced.codex_overrides(true).is_none());
    assert!(spaced.codex_overrides(false).is_some());
    let quoted = Server::new(Path::new("/bin/saio"), Path::new("/it's")).unwrap();
    assert!(quoted.codex_overrides(false).is_none());
    assert!(Server::new(Path::new("/bin/saio"), Path::new("/a\nb")).is_none());
}

#[test]
fn only_the_memory_server_and_its_tools_are_recognised() {
    assert_eq!(claude_tools().len(), TOOLS.len());
    assert!(claude_tools().iter().all(|tool| is_claude_tool(tool)));
    for other in [
        "mcp__saio_memory__other",
        "mcp__x__memory_list",
        "memory_list",
        "Bash",
    ] {
        assert!(!is_claude_tool(other), "{other}");
    }
    assert!(claude_servers_ok(&json!([]), false));
    assert!(claude_servers_ok(&json!([]), true));
    assert!(claude_servers_ok(
        &json!([{"name": "saio_memory", "status": "connected"}]),
        true
    ));
    assert!(!claude_servers_ok(&json!([{"name": "saio_memory"}]), false));
    assert!(!claude_servers_ok(&json!([{"name": "x"}]), true));
    assert!(!claude_servers_ok(
        &json!([{"name": "saio_memory"}, {"name": "x"}]),
        true
    ));
    assert!(!claude_servers_ok(&Value::Null, true));
}

/// Feeds `lines` to the server and returns what it answered, one value per reply.
fn talk(root: &Path, lines: &[Value]) -> Vec<Value> {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let mut output = Vec::new();
    mcp::serve(root, input.as_bytes(), &mut output).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn call(id: u32, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}})
}

fn text_of(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn the_server_handshakes_and_lists_its_tools() {
    let dir = project("memory-mcp-list");
    let replies = talk(
        &dir.0,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        ],
    );
    // The notification gets no reply.
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    assert!(replies[0]["result"]["capabilities"]["tools"].is_object());
    assert_eq!(replies[1]["result"], json!({}));
    let names: Vec<&str> = replies[2]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOLS);
    for tool in replies[2]["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
}

#[test]
fn the_tools_write_list_read_update_and_delete_entries() {
    let dir = project("memory-mcp-call");
    let wrote = talk(
        &dir.0,
        &[call(1, "memory_write", json!({"text": "Use pnpm."}))],
    );
    let id = text_of(&wrote[0])
        .strip_prefix("saved: ")
        .unwrap()
        .to_owned();
    assert!(valid_id(&id));
    assert_eq!(read(&dir.0, &id).unwrap().text, "Use pnpm.");

    let replies = talk(
        &dir.0,
        &[
            call(2, "memory_list", json!({})),
            call(3, "memory_read", json!({"id": id})),
            call(4, "memory_update", json!({"id": id, "text": "Use pnpm 9."})),
            call(5, "memory_read", json!({"id": id})),
            call(6, "memory_delete", json!({"id": id})),
            call(7, "memory_read", json!({"id": id})),
        ],
    );
    let listed: Value = serde_json::from_str(text_of(&replies[0])).unwrap();
    assert_eq!(
        listed,
        json!({"entries": [{"id": id, "text": "Use pnpm."}]})
    );
    assert_eq!(text_of(&replies[1]), "Use pnpm.");
    assert_eq!(text_of(&replies[2]), "updated");
    assert_eq!(text_of(&replies[3]), "Use pnpm 9.");
    assert_eq!(text_of(&replies[4]), "deleted");
    assert_eq!(replies[5]["result"]["isError"], true);
    assert!(text_of(&replies[5]).starts_with("not_found"));
    assert_eq!(list(&dir.0).unwrap(), Vec::new());
}

#[test]
fn a_failed_tool_call_is_an_error_result_and_a_bad_message_is_a_protocol_error() {
    let dir = project("memory-mcp-errors");
    let input = [
        call(1, "memory_write", json!({})),
        call(
            2,
            "memory_write",
            json!({"text": "x".repeat(MAX_CHARS + 1)}),
        ),
        call(3, "memory_read", json!({"id": "../etc"})),
        call(4, "memory_read", json!({"id": 7})),
        call(5, "memory_drop_everything", json!({})),
        json!({"jsonrpc": "2.0", "id": 6, "method": "resources/list"}),
        json!({"jsonrpc": "2.0", "id": 7, "result": {}}),
    ];
    let replies = talk(&dir.0, &input);
    assert_eq!(replies.len(), 7);
    for (reply, code) in replies[..4].iter().zip([
        "memory_text_required",
        "memory_text_too_long",
        "memory_id_invalid",
        "memory_id_invalid",
    ]) {
        assert_eq!(reply["result"]["isError"], true);
        assert!(text_of(reply).starts_with(code), "{reply}");
    }
    assert_eq!(replies[4]["error"]["code"], -32602);
    assert_eq!(replies[5]["error"]["code"], -32601);
    assert_eq!(replies[6]["error"]["code"], -32600);
    assert_eq!(list(&dir.0).unwrap(), Vec::new());

    let mut output = Vec::new();
    mcp::serve(&dir.0, &b"not json\n\n"[..], &mut output).unwrap();
    let reply: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);
}

#[test]
fn a_line_over_the_limit_ends_the_server() {
    let dir = project("memory-mcp-long");
    let long = vec![b'a'; 300 * 1024];
    let mut output = Vec::new();
    assert!(mcp::serve(&dir.0, &long[..], &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn a_list_keeps_its_text_within_the_budget() {
    let dir = project("memory-mcp-budget");
    for n in 0..14 {
        write(&dir.0, &format!("{n}{}", "y".repeat(1900))).unwrap();
    }
    let replies = talk(&dir.0, &[call(1, "memory_list", json!({}))]);
    let listed: Value = serde_json::from_str(text_of(&replies[0])).unwrap();
    let entries = listed["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 14);
    let with_text = entries.iter().filter(|e| e.get("text").is_some()).count();
    assert!((1..14).contains(&with_text), "{with_text}");
    assert!(entries.iter().all(|e| e["id"].is_string()));
}
