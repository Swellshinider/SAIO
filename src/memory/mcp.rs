//! The memory tools as a minimal MCP server (`saio --memory-mcp <project>`): JSON-RPC, one
//! message per line, over standard input and output. It handles `initialize`, `ping`,
//! `tools/list` and `tools/call` and opens no socket. A client starts it as a child process;
//! it ends when the client closes standard input. It reads and writes only the project's
//! `.saio/memory/` through the functions of `crate::memory`, and takes no project lock.

use std::io::{self, BufRead, Read, Write};
use std::path::Path;

use serde_json::{Value, json};

use super::{MAX_CHARS, TOOLS};
use crate::error::Error;

/// The protocol versions it speaks, newest first. It uses nothing that differs between them.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// The longest message line read. A request holds one entry of at most `MAX_CHARS` characters.
const MAX_LINE: usize = 256 * 1024;
/// The most entry text `memory_list` returns. Later entries come back as ids alone.
const LIST_TEXT: usize = 20_000;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const PARSE_ERROR: i64 = -32700;

/// Serves the project at `root` on this process's standard streams. Returns the exit code.
pub fn run(root: &Path) -> i32 {
    let input = io::stdin();
    match serve(root, input.lock(), io::stdout().lock()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Answers the messages of `input` until it ends.
pub fn serve(root: &Path, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut input)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        if line.len() > MAX_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let reply = match serde_json::from_slice::<Value>(&line) {
            Ok(message) => handle(root, &message),
            Err(_) => Some(failure(Value::Null, PARSE_ERROR, "parse error")),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The reply to one message. A notification, which has no id, gets none.
fn handle(root: &Path, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message["method"].as_str() else {
        return id.map(|id| failure(id, INVALID_REQUEST, "invalid request"));
    };
    let outcome = match method {
        "initialize" => Ok(initialize(&message["params"])),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call(root, &message["params"]),
        _ => Err((METHOD_NOT_FOUND, "method not found")),
    };
    let id = id?;
    Some(match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, text)) => failure(id, code, text),
    })
}

fn initialize(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    let version = PROTOCOLS
        .into_iter()
        .find(|known| *known == asked)
        .unwrap_or(PROTOCOLS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "saio-memory", "version": env!("CARGO_PKG_VERSION")},
    })
}

fn tools() -> Value {
    let schema = |properties: Value, required: &[&str]| {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    };
    let id = json!({"type": "string", "description": "The entry id from memory_list."});
    let text = json!({
        "type": "string",
        "description": format!("The note, at most {MAX_CHARS} characters."),
    });
    json!([
        {
            "name": TOOLS[0],
            "description": "List the project's memory entries with their ids, oldest first. \
                Read memory when the operator's earlier preferences or decisions may matter.",
            "inputSchema": schema(json!({}), &[]),
        },
        {
            "name": TOOLS[1],
            "description": "Read one memory entry by id.",
            "inputSchema": schema(json!({"id": id}), &["id"]),
        },
        {
            "name": TOOLS[2],
            "description": "Save one durable note for this project when the operator asks you \
                to remember something, or when the information is clearly durable and \
                important. One fact per entry. Secrets are redacted. Returns the new id.",
            "inputSchema": schema(json!({"text": text}), &["text"]),
        },
        {
            "name": TOOLS[3],
            "description": "Replace the text of an existing memory entry.",
            "inputSchema": schema(json!({"id": id, "text": text}), &["id", "text"]),
        },
        {
            "name": TOOLS[4],
            "description": "Delete a memory entry, for example when the operator asks you to \
                forget it.",
            "inputSchema": schema(json!({"id": id}), &["id"]),
        },
    ])
}

/// `tools/call`. A tool that fails is a result with `isError`, not a protocol error.
fn call(root: &Path, params: &Value) -> Result<Value, (i64, &'static str)> {
    let name = params["name"]
        .as_str()
        .ok_or((INVALID_PARAMS, "invalid params"))?;
    let argument = |key: &str| params["arguments"][key].as_str();
    let id = || argument("id").ok_or(Error::Validation("memory_id_invalid"));
    let text = || argument("text").ok_or(Error::Validation("memory_text_required"));
    let outcome = match name {
        "memory_list" => list(root),
        "memory_read" => id().and_then(|id| super::read(root, id)).map(|e| e.text),
        "memory_write" => text()
            .and_then(|text| super::write(root, text))
            .map(|id| format!("saved: {id}")),
        "memory_update" => id()
            .and_then(|id| text().and_then(|text| super::update(root, id, text)))
            .map(|()| "updated".to_owned()),
        "memory_delete" => id()
            .and_then(|id| super::delete(root, id))
            .map(|()| "deleted".to_owned()),
        _ => return Err((INVALID_PARAMS, "unknown tool")),
    };
    Ok(match outcome {
        Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
        Err(error) => json!({
            "content": [{"type": "text", "text": explain(&error)}],
            "isError": true,
        }),
    })
}

/// The entries as JSON text. Past `LIST_TEXT` characters an entry is an id alone, to be read
/// with `memory_read`.
fn list(root: &Path) -> Result<String, Error> {
    let mut left = LIST_TEXT;
    let entries: Vec<Value> = super::list(root)?
        .into_iter()
        .map(|entry| {
            let size = entry.text.chars().count();
            if size <= left {
                left -= size;
                json!({"id": entry.id, "text": entry.text})
            } else {
                json!({"id": entry.id})
            }
        })
        .collect();
    Ok(json!({"entries": entries}).to_string())
}

/// The error code, with what the agent needs to correct the call.
fn explain(error: &Error) -> String {
    let hint = match error.code() {
        "memory_id_invalid" => "the id is the one memory_list gives".to_owned(),
        "memory_text_required" => "give the text of the note".to_owned(),
        "memory_text_too_long" => format!("an entry holds at most {MAX_CHARS} characters"),
        "memory_full" => format!(
            "memory holds at most {} entries; update or delete one",
            super::MAX_ENTRIES
        ),
        "not_found" => "no entry has this id".to_owned(),
        _ => return error.code().to_owned(),
    };
    format!("{}: {hint}", error.code())
}
