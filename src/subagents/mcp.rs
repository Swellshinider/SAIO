//! The subagent tools as a local stdio MCP server:
//! `saio --subagent-mcp <project_root> <parent_thread_id> <session_token>`
//!
//! Speaks JSON-RPC 2.0 (one JSON line each way) over stdin/stdout and forwards tool calls
//! to the live `ThreadSupervisor` exclusively through atomic files in
//! `.saio/sessions/<parent_thread_id>/subagent_ipc/`. Opens no network socket.

use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use super::ipc::{
    IpcOp, IpcRequest, QUICK_RPC_TIMEOUT, ipc_dir, new_request_id, poll_response, write_request,
};
use super::{
    DEFAULT_WAIT_SECONDS, MAX_TASK_CHARS, MAX_TITLE_CHARS, MAX_WAIT_SECONDS, TOOLS, valid_id,
    valid_token,
};
use crate::model::{ReasoningEffort, SubagentAccess, SubagentWorkspace};

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_LINE: usize = 256 * 1024;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const PARSE_ERROR: i64 = -32700;

/// Serves subagent tools for `parent_thread_id` in `root` on stdin/stdout. Returns exit code.
pub fn run(root: &Path, thread_id: &str, token: &str) -> i32 {
    if !valid_id(thread_id) || !valid_token(token) {
        return 1;
    }
    let global_cancel = Arc::new(AtomicBool::new(false));
    let in_flight: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Arc::default();
    let reader_cancel = global_cancel.clone();
    let reader_in_flight = in_flight.clone();
    let (tx, rx) = mpsc::channel::<io::Result<Vec<u8>>>();

    // Read stdin on a dedicated thread so a parent crash/EOF cancels all in-flight waits
    // immediately instead of leaving orphaned MCP processes or threads.
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut input)
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => {
                    reader_cancel.store(true, Ordering::SeqCst);
                    for flag in reader_in_flight.lock().unwrap().values() {
                        flag.store(true, Ordering::SeqCst);
                    }
                    break;
                }
                Ok(_) if line.len() > MAX_LINE => {
                    reader_cancel.store(true, Ordering::SeqCst);
                    for flag in reader_in_flight.lock().unwrap().values() {
                        flag.store(true, Ordering::SeqCst);
                    }
                    let _ = tx.send(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "line too long",
                    )));
                    break;
                }
                Ok(_) => {
                    if tx.send(Ok(line.clone())).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    reader_cancel.store(true, Ordering::SeqCst);
                    for flag in reader_in_flight.lock().unwrap().values() {
                        flag.store(true, Ordering::SeqCst);
                    }
                    let _ = tx.send(Err(err));
                    break;
                }
            }
        }
    });

    let stdout = Arc::new(Mutex::new(io::stdout()));
    let write_reply = |out: &Arc<Mutex<io::Stdout>>, reply: &Value| -> bool {
        let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(guard, "{reply}").is_ok() && guard.flush().is_ok()
    };

    for msg in rx {
        let line = match msg {
            Ok(line) => line,
            Err(_) => return 1,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message = match serde_json::from_slice::<Value>(&line) {
            Ok(message) => message,
            Err(_) => {
                if !write_reply(&stdout, &failure(Value::Null, PARSE_ERROR, "parse error")) {
                    return 1;
                }
                continue;
            }
        };

        // Handle MCP cancellation notifications immediately without blocking.
        if message["method"].as_str() == Some("notifications/cancelled") {
            if let Some(req_id) = message["params"].get("requestId") {
                let key = req_id.to_string();
                if let Some(flag) = in_flight.lock().unwrap().get(&key) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            continue;
        }

        // Dispatch `tools/call` on a worker thread so parallel blocking waits run
        // concurrently and `ping` / `tools/list` / `notifications/cancelled` stay responsive.
        if message["method"].as_str() == Some("tools/call")
            && let Some(id) = message.get("id").cloned()
        {
            let key = id.to_string();
            let call_cancel = Arc::new(AtomicBool::new(global_cancel.load(Ordering::SeqCst)));
            in_flight
                .lock()
                .unwrap()
                .insert(key.clone(), call_cancel.clone());
            let root = root.to_path_buf();
            let thread_id = thread_id.to_owned();
            let token = token.to_owned();
            let params = message["params"].clone();
            let out = stdout.clone();
            let map = in_flight.clone();
            std::thread::spawn(move || {
                let outcome = call(&root, &thread_id, &token, &params, &call_cancel);
                map.lock().unwrap().remove(&key);
                let reply = match outcome {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err((code, text)) => failure(id, code, text),
                };
                let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
                let _ = writeln!(guard, "{reply}");
                let _ = guard.flush();
            });
            continue;
        }

        if let Some(reply) = handle(root, thread_id, token, &message, &global_cancel)
            && !write_reply(&stdout, &reply)
        {
            return 1;
        }
    }
    0
}

/// Synchronous loop used by unit tests (reads directly from `input` without cancelling on EOF).
#[cfg(test)]
pub fn serve(
    root: &Path,
    thread_id: &str,
    token: &str,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let cancel = AtomicBool::new(false);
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
            Ok(message) => handle(root, thread_id, token, &message, &cancel),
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

fn handle(
    root: &Path,
    thread_id: &str,
    token: &str,
    message: &Value,
    cancel: &AtomicBool,
) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message["method"].as_str() else {
        return id.map(|id| failure(id, INVALID_REQUEST, "invalid request"));
    };
    let outcome = match method {
        "initialize" => Ok(initialize(&message["params"])),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call(root, thread_id, token, &message["params"], cancel),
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
        "serverInfo": {"name": "saio-subagents", "version": env!("CARGO_PKG_VERSION")},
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
    json!([
        {
            "name": TOOLS[0],
            "description": "List available SAIO agent profiles and enabled providers/models \
                (with supported reasoning effort levels) that can be invoked as subagents.",
            "inputSchema": schema(json!({}), &[]),
        },
        {
            "name": TOOLS[1],
            "description": "Spawn a delegated subagent in its own isolated context window. \
                Choose a SAIO agent profile (`profile`) or a direct `provider`/`model` (or omit \
                both to inherit the parent's model). Use `background: false` (default) to wait \
                for completion, or `background: true` to run in parallel and return `subagent_id` \
                immediately.",
            "inputSchema": schema(
                json!({
                    "task": {
                        "type": "string",
                        "description": format!("Clear instructions for the subagent (max {MAX_TASK_CHARS} chars).")
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Short 2-5 word label shown in the UI (max {MAX_TITLE_CHARS} chars), e.g. 'Codebase Explorer'.")
                    },
                    "profile": {
                        "type": "string",
                        "description": "Optional SAIO AgentProfile id or exact name from subagent_catalog."
                    },
                    "provider": {
                        "type": "string",
                        "description": "Optional enabled provider id (e.g. 'claude-code', 'codex', 'antigravity', 'llama-cpp', 'lm-studio')."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model id from subagent_catalog. Omit to inherit the parent model."
                    },
                    "effort": {
                        "type": "string",
                        "enum": ["default", "low", "medium", "high", "xhigh", "max"],
                        "description": "Optional reasoning effort level."
                    },
                    "access": {
                        "type": "string",
                        "enum": ["read_only", "read_write"],
                        "description": "Subagent permission scope. Defaults to 'read_only'. Cannot exceed the parent conversation's permissions."
                    },
                    "workspace": {
                        "type": "string",
                        "enum": ["inherit", "worktree"],
                        "description": "'inherit' (default) shares the parent workspace; 'worktree' creates an isolated Git worktree for parallel write subagents."
                    },
                    "background": {
                        "type": "boolean",
                        "description": "false (default) blocks until completion; true returns immediately with subagent_id."
                    },
                    "timeout_seconds": {
                        "type": "integer",
                        "description": format!("Optional wait timeout in seconds for blocking calls (1..={MAX_WAIT_SECONDS}, default {DEFAULT_WAIT_SECONDS}).")
                    }
                }),
                &["task"],
            ),
        },
        {
            "name": TOOLS[2],
            "description": "Wait for one or more background subagents to finish ('all' or 'any') \
                and return their bounded, redacted results.",
            "inputSchema": schema(
                json!({
                    "subagent_ids": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "Subagent ids to wait for."
                    },
                    "wait_for": {
                        "type": "string",
                        "enum": ["all", "any"],
                        "description": "'all' (default) waits for every listed subagent; 'any' returns as soon as one finishes."
                    },
                    "timeout_seconds": {
                        "type": "integer",
                        "description": format!("Optional wait timeout in seconds (1..={MAX_WAIT_SECONDS}, default {DEFAULT_WAIT_SECONDS}).")
                    }
                }),
                &["subagent_ids"],
            ),
        },
        {
            "name": TOOLS[3],
            "description": "Check the current status, progress metrics, worktree branch, and \
                final summary (when finished) of one subagent.",
            "inputSchema": schema(
                json!({
                    "subagent_id": {"type": "string", "description": "The subagent id returned by subagent_spawn."}
                }),
                &["subagent_id"],
            ),
        },
        {
            "name": TOOLS[4],
            "description": "List all subagents spawned in this conversation with their status, \
                model, access, workspace, and summary.",
            "inputSchema": schema(json!({}), &[]),
        },
        {
            "name": TOOLS[5],
            "description": "Send a follow-up message to an existing finished subagent to \
                continue its work without repeating its context.",
            "inputSchema": schema(
                json!({
                    "subagent_id": {"type": "string", "description": "The subagent id to continue."},
                    "message": {
                        "type": "string",
                        "description": format!("Follow-up instructions (max {MAX_TASK_CHARS} chars).")
                    },
                    "background": {
                        "type": "boolean",
                        "description": "false (default) waits for the turn to complete; true returns immediately."
                    },
                    "timeout_seconds": {
                        "type": "integer",
                        "description": format!("Optional wait timeout in seconds for blocking calls (1..={MAX_WAIT_SECONDS}, default {DEFAULT_WAIT_SECONDS}).")
                    }
                }),
                &["subagent_id", "message"],
            ),
        },
        {
            "name": TOOLS[6],
            "description": "Stop a running subagent by id, or pass 'all' to stop every active \
                subagent of this conversation.",
            "inputSchema": schema(
                json!({
                    "subagent_id": {"type": "string", "description": "Subagent id to stop, or 'all'."}
                }),
                &["subagent_id"],
            ),
        },
    ])
}

fn tool_error(text: impl Into<String>) -> Value {
    json!({
        "content": [{"type": "text", "text": text.into()}],
        "isError": true,
    })
}

fn tool_ok(data: Value) -> Value {
    let text = match data {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
    };
    json!({"content": [{"type": "text", "text": text}]})
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_effort(raw: Option<&str>) -> Result<ReasoningEffort, &'static str> {
    match raw {
        None | Some("default") => Ok(ReasoningEffort::Default),
        Some(v) => ReasoningEffort::from_wire(v).ok_or("effort_invalid"),
    }
}

fn parse_access(raw: Option<&str>) -> Result<SubagentAccess, &'static str> {
    match raw {
        None | Some("read_only") => Ok(SubagentAccess::ReadOnly),
        Some("read_write") => Ok(SubagentAccess::ReadWrite),
        Some(_) => Err("invalid_access"),
    }
}

fn parse_workspace(raw: Option<&str>) -> Result<SubagentWorkspace, &'static str> {
    match raw {
        None | Some("inherit") => Ok(SubagentWorkspace::Inherit),
        Some("worktree") => Ok(SubagentWorkspace::Worktree),
        Some(_) => Err("invalid_workspace"),
    }
}

fn clamp_timeout(raw: Option<u64>) -> u64 {
    raw.unwrap_or(DEFAULT_WAIT_SECONDS)
        .clamp(1, MAX_WAIT_SECONDS)
}

fn call(
    root: &Path,
    thread_id: &str,
    token: &str,
    params: &Value,
    cancel: &AtomicBool,
) -> Result<Value, (i64, &'static str)> {
    let name = params["name"]
        .as_str()
        .ok_or((INVALID_PARAMS, "invalid params"))?;
    let args = &params["arguments"];

    let (op, wait_timeout) = match name {
        "subagent_catalog" => (IpcOp::Catalog, QUICK_RPC_TIMEOUT),
        "subagent_list" => (IpcOp::List, QUICK_RPC_TIMEOUT),
        "subagent_status" => {
            let Some(id) = opt_str(args, "subagent_id") else {
                return Ok(tool_error("subagent_not_found: subagent_id is required"));
            };
            (IpcOp::Status { subagent_id: id }, QUICK_RPC_TIMEOUT)
        }
        "subagent_stop" => {
            let Some(id) = opt_str(args, "subagent_id") else {
                return Ok(tool_error("subagent_not_found: subagent_id is required"));
            };
            (IpcOp::Stop { subagent_id: id }, QUICK_RPC_TIMEOUT)
        }
        "subagent_spawn" => {
            let Some(task) = opt_str(args, "task") else {
                return Ok(tool_error("empty_message: task is required"));
            };
            if task.chars().count() > MAX_TASK_CHARS {
                return Ok(tool_error(format!(
                    "limits_invalid: task exceeds {MAX_TASK_CHARS} characters"
                )));
            }
            let effort = match parse_effort(opt_str(args, "effort").as_deref()) {
                Ok(e) => e,
                Err(code) => return Ok(tool_error(format!("{code}: invalid effort value"))),
            };
            let access = match parse_access(opt_str(args, "access").as_deref()) {
                Ok(a) => a,
                Err(code) => {
                    return Ok(tool_error(format!(
                        "{code}: access must be 'read_only' or 'read_write'"
                    )));
                }
            };
            let workspace = match parse_workspace(opt_str(args, "workspace").as_deref()) {
                Ok(w) => w,
                Err(code) => {
                    return Ok(tool_error(format!(
                        "{code}: workspace must be 'inherit' or 'worktree'"
                    )));
                }
            };
            let background = args
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let timeout_secs = args.get("timeout_seconds").and_then(Value::as_u64);
            let rpc_wait = if background {
                QUICK_RPC_TIMEOUT
            } else {
                // Allow a small cushion past the supervisor's own wait deadline so the
                // supervisor's structured timeout payload arrives cleanly.
                Duration::from_secs(clamp_timeout(timeout_secs) + 15)
            };
            (
                IpcOp::Spawn {
                    task,
                    title: opt_str(args, "title"),
                    profile: opt_str(args, "profile"),
                    provider: opt_str(args, "provider"),
                    model: opt_str(args, "model"),
                    effort,
                    access,
                    workspace,
                    background,
                    timeout_seconds: timeout_secs.map(|s| s.clamp(1, MAX_WAIT_SECONDS)),
                },
                rpc_wait,
            )
        }
        "subagent_wait" => {
            let ids: Vec<String> = args
                .get("subagent_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return Ok(tool_error(
                    "subagent_not_found: subagent_ids must be a non-empty array",
                ));
            }
            let wait_all = match opt_str(args, "wait_for").as_deref() {
                None | Some("all") => true,
                Some("any") => false,
                Some(_) => {
                    return Ok(tool_error("invalid_state: wait_for must be 'all' or 'any'"));
                }
            };
            let timeout_secs = args.get("timeout_seconds").and_then(Value::as_u64);
            let clamped = clamp_timeout(timeout_secs);
            (
                IpcOp::Wait {
                    subagent_ids: ids,
                    wait_all,
                    timeout_seconds: Some(clamped),
                },
                Duration::from_secs(clamped + 15),
            )
        }
        "subagent_message" => {
            let Some(subagent_id) = opt_str(args, "subagent_id") else {
                return Ok(tool_error("subagent_not_found: subagent_id is required"));
            };
            let Some(message) = opt_str(args, "message") else {
                return Ok(tool_error("empty_message: message is required"));
            };
            if message.chars().count() > MAX_TASK_CHARS {
                return Ok(tool_error(format!(
                    "limits_invalid: message exceeds {MAX_TASK_CHARS} characters"
                )));
            }
            let background = args
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let timeout_secs = args.get("timeout_seconds").and_then(Value::as_u64);
            let rpc_wait = if background {
                QUICK_RPC_TIMEOUT
            } else {
                Duration::from_secs(clamp_timeout(timeout_secs) + 15)
            };
            (
                IpcOp::Message {
                    subagent_id,
                    message,
                    background,
                    timeout_seconds: timeout_secs.map(|s| s.clamp(1, MAX_WAIT_SECONDS)),
                },
                rpc_wait,
            )
        }
        _ => return Err((INVALID_PARAMS, "unknown tool")),
    };

    let ipc = match ipc_dir(root, thread_id, false) {
        Ok(Some(dir)) => dir,
        Ok(None) => {
            return Ok(tool_error(
                "session_closed: parent SAIO session IPC directory is not active",
            ));
        }
        Err(err) => return Ok(tool_error(format!("{}: cannot access IPC", err.code()))),
    };

    let request_id = new_request_id();
    let req = IpcRequest {
        request_id: request_id.clone(),
        token: token.to_owned(),
        op,
    };
    if let Err(err) = write_request(&ipc, &req) {
        return Ok(tool_error(format!(
            "{}: failed to submit request",
            err.code()
        )));
    }

    match poll_response(&ipc, &request_id, wait_timeout, cancel) {
        Some(res) if res.ok => Ok(tool_ok(res.data)),
        Some(res) => {
            let code = res.error_code.unwrap_or_else(|| "invalid_state".into());
            let msg = res.error_message.unwrap_or_default();
            if msg.is_empty() {
                Ok(tool_error(code))
            } else {
                Ok(tool_error(format!("{code}: {msg}")))
            }
        }
        None => Ok(tool_error(
            "session_closed: timed out waiting for SAIO supervisor response",
        )),
    }
}
