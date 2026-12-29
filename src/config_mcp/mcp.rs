//! Minimal stdio JSON-RPC 2.0 MCP server (`saio --config-mcp <config_dir> <project_root>`).
//! Handles `initialize`, `ping`, `tools/list`, and `tools/call` over standard input and output,
//! opening no network socket and refusing symlinked configuration or database paths.

use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::project;
use crate::store::Store;

use super::{tools_app, tools_project, tools_workflows};

/// Protocol versions supported, newest first.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Maximum JSON-RPC line length accepted (1 MiB, large enough for full workflow definitions).
const MAX_LINE: usize = 1024 * 1024;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const PARSE_ERROR: i64 = -32700;

/// Paths shared across every tool invocation in one MCP server process.
pub(super) struct Context<'a> {
    pub config_dir: &'a Path,
    pub project_root: &'a Path,
}

impl<'a> Context<'a> {
    /// Opens `<config_dir>/saio.db` via `Store::open_app`, refusing symlinks.
    pub fn open_app_store(&self) -> Result<Store> {
        refuse_symlink(self.config_dir)?;
        let db = self.config_dir.join("saio.db");
        refuse_db_symlinks(self.config_dir)?;
        Store::open_app(&db)
    }

    /// Opens `<project_root>/.saio/saio.db` via `Store::open`, refusing symlinks.
    pub fn open_project_store(&self) -> Result<Store> {
        let saio_dir = self.project_root.join(project::DIR);
        refuse_symlink(&saio_dir)?;
        refuse_db_symlinks(&saio_dir)?;
        let db = saio_dir.join("saio.db");
        if !db.is_file() {
            return Err(Error::NotInitialized);
        }
        Store::open(&db)
    }
}

fn refuse_symlink(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(Error::Validation("unsafe_path"));
    }
    Ok(())
}

fn refuse_db_symlinks(dir: &Path) -> Result<()> {
    for name in ["saio.db", "saio.db-wal", "saio.db-shm"] {
        refuse_symlink(&dir.join(name))?;
    }
    Ok(())
}

/// Serves `config_dir` and `project_root` on standard streams. Returns the process exit code.
pub fn run(config_dir: &Path, project_root: &Path) -> i32 {
    let input = io::stdin();
    match serve(config_dir, project_root, input.lock(), io::stdout().lock()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Reads newline-delimited JSON-RPC 2.0 messages from `input` and writes replies to `output`.
pub fn serve<R: BufRead, W: Write>(
    config_dir: &Path,
    project_root: &Path,
    mut input: R,
    mut output: W,
) -> io::Result<()> {
    let ctx = Context {
        config_dir,
        project_root,
    };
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
            Ok(message) => handle(&ctx, &message),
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

fn handle(ctx: &Context<'_>, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message["method"].as_str() else {
        return id.map(|id| failure(id, INVALID_REQUEST, "invalid request"));
    };
    let outcome = match method {
        "initialize" => Ok(initialize(&message["params"])),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call(ctx, &message["params"]),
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
        "serverInfo": {"name": "saio-config", "version": env!("CARGO_PKG_VERSION")},
    })
}

pub(super) fn tools() -> Vec<Value> {
    let mut list = Vec::new();
    list.extend(tools_app::definitions());
    list.extend(tools_workflows::definitions());
    list.extend(tools_project::definitions());
    list
}

fn call(ctx: &Context<'_>, params: &Value) -> std::result::Result<Value, (i64, &'static str)> {
    let name = params["name"]
        .as_str()
        .ok_or((INVALID_PARAMS, "invalid params"))?;
    let args = params
        .get("arguments")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));

    let dispatched = tools_app::call(ctx, name, &args)
        .or_else(|| tools_workflows::call(ctx, name, &args))
        .or_else(|| tools_project::call(ctx, name, &args));

    let Some(outcome) = dispatched else {
        return Err((INVALID_PARAMS, "unknown tool"));
    };

    Ok(match outcome {
        Ok(value) => {
            let text = match value {
                Value::String(s) => s,
                other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
            };
            json!({"content": [{"type": "text", "text": text}]})
        }
        Err(error) => json!({
            "content": [{"type": "text", "text": explain(&error)}],
            "isError": true,
        }),
    })
}

fn explain(error: &Error) -> String {
    match error {
        Error::NotFound => "not_found: requested record does not exist".to_owned(),
        Error::NotInitialized => "not_initialized: project directory is not initialized".to_owned(),
        Error::Locked => "locked: project is locked by another process".to_owned(),
        Error::AlreadyInitialized => {
            "already_initialized: project is already initialized".to_owned()
        }
        Error::Validation(code) => format!("{code}: validation failed"),
        Error::Storage(detail) => format!("storage: {detail}"),
    }
}

/// Shared JSON Schema builder for tool `inputSchema` objects.
pub(super) fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

pub(super) fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

pub(super) fn req_str<'a>(args: &'a Value, key: &str, err: &'static str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or(Error::Validation(err))
}

pub(super) fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

pub(super) fn opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

pub(super) fn opt_u32(args: &Value, key: &str) -> Result<Option<u32>> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    val.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .map(Some)
        .ok_or(Error::Validation("limits_invalid"))
}

pub(super) fn opt_u64(args: &Value, key: &str) -> Result<Option<u64>> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    val.as_u64()
        .map(Some)
        .ok_or(Error::Validation("limits_invalid"))
}

pub(super) fn opt_f64(args: &Value, key: &str) -> Result<Option<f64>> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    val.as_f64()
        .map(Some)
        .ok_or(Error::Validation("budget_invalid"))
}

pub(super) fn opt_str_vec(args: &Value, key: &str) -> Result<Option<Vec<String>>> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    let arr = val.as_array().ok_or(Error::Validation("policy_invalid"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(
            item.as_str()
                .ok_or(Error::Validation("policy_invalid"))?
                .to_owned(),
        );
    }
    Ok(Some(out))
}

pub(super) fn parse_json_field<T: serde::de::DeserializeOwned>(
    args: &Value,
    key: &str,
    err: &'static str,
) -> Result<Option<T>> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value(val.clone())
        .map(Some)
        .map_err(|_| Error::Validation(err))
}
