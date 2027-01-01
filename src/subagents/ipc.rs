//! File-based IPC between `saio --subagent-mcp` and `ThreadSupervisor`.
//!
//! All messages pass through `.saio/sessions/<parent_thread_id>/subagent_ipc/{req,res}/`
//! using `create_new` temporary files and same-directory renames, with strict symlink
//! rejection at every path component and a per-session 128-bit authentication token.
//! Zero network sockets or local ports are opened.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{valid_id, valid_token};
use crate::error::{Error, Result};
use crate::model::{ReasoningEffort, SubagentAccess, SubagentWorkspace};
use crate::project;

const IPC_DIR: &str = "subagent_ipc";
const REQ_DIR: &str = "req";
const RES_DIR: &str = "res";
/// Maximum IPC payload size read from disk (1 MiB).
const MAX_IPC_BYTES: u64 = 1024 * 1024;
/// Poll cadence while waiting for `ThreadSupervisor` to write a response file.
const POLL_INTERVAL: Duration = Duration::from_millis(40);
/// Maximum time a non-blocking RPC (`catalog`, `status`, `list`, `stop`, `spawn(bg)`) waits.
pub const QUICK_RPC_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct IpcRequest {
    pub request_id: String,
    pub token: String,
    pub op: IpcOp,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcOp {
    Catalog,
    Spawn {
        task: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: ReasoningEffort,
        #[serde(default)]
        access: SubagentAccess,
        #[serde(default)]
        workspace: SubagentWorkspace,
        #[serde(default)]
        background: bool,
        #[serde(default)]
        timeout_seconds: Option<u64>,
    },
    Wait {
        subagent_ids: Vec<String>,
        /// `"all"` (default) or `"any"`.
        #[serde(default)]
        wait_all: bool,
        #[serde(default)]
        timeout_seconds: Option<u64>,
    },
    Status {
        subagent_id: String,
    },
    List,
    Message {
        subagent_id: String,
        message: String,
        #[serde(default)]
        background: bool,
        #[serde(default)]
        timeout_seconds: Option<u64>,
    },
    Stop {
        subagent_id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct IpcResponse {
    pub request_id: String,
    pub ok: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
}

impl IpcResponse {
    pub fn ok(request_id: String, data: Value) -> Self {
        Self {
            request_id,
            ok: true,
            data,
            error_code: None,
            error_message: None,
        }
    }

    pub fn err(request_id: String, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            request_id,
            ok: false,
            data: Value::Null,
            error_code: Some(code.into()),
            error_message: Some(message.into()),
        }
    }
}

fn check_real_dir(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !crate::run::session::is_link_meta(&meta) => Ok(true),
        Ok(_) => Err(Error::Validation("unsafe_path")),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

fn ensure_real_dir(path: &Path) -> Result<()> {
    if check_real_dir(path)? {
        return Ok(());
    }
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    if check_real_dir(path)? {
        Ok(())
    } else {
        Err(Error::Validation("unsafe_path"))
    }
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !crate::run::session::is_link_meta(&m))
}

/// Returns the symlink-checked IPC root `.saio/sessions/<thread_id>/subagent_ipc`.
/// When `create` is true, creates missing directories safely.
pub fn ipc_dir(root: &Path, thread_id: &str, create: bool) -> Result<Option<PathBuf>> {
    if !valid_id(thread_id) {
        return Err(Error::Validation("unsafe_path"));
    }
    let saio = root.join(project::DIR);
    if !check_real_dir(&saio)? {
        return Err(Error::NotInitialized);
    }
    let sessions = saio.join("sessions");
    let thread_dir = sessions.join(thread_id);
    let ipc = thread_dir.join(IPC_DIR);
    let req = ipc.join(REQ_DIR);
    let res = ipc.join(RES_DIR);
    if create {
        ensure_real_dir(&sessions)?;
        ensure_real_dir(&thread_dir)?;
        ensure_real_dir(&ipc)?;
        ensure_real_dir(&req)?;
        ensure_real_dir(&res)?;
        Ok(Some(ipc))
    } else {
        if check_real_dir(&sessions)?
            && check_real_dir(&thread_dir)?
            && check_real_dir(&ipc)?
            && check_real_dir(&req)?
            && check_real_dir(&res)?
        {
            Ok(Some(ipc))
        } else {
            Ok(None)
        }
    }
}

/// Removes stale IPC files from previous session epochs and ensures `req/` and `res/` exist.
pub fn reset_ipc_dir(root: &Path, thread_id: &str) -> Result<PathBuf> {
    let dir = ipc_dir(root, thread_id, true)?.ok_or(Error::Validation("unsafe_path"))?;
    for sub in [REQ_DIR, RES_DIR] {
        let folder = dir.join(sub);
        if let Ok(entries) = fs::read_dir(&folder) {
            for entry in entries.flatten() {
                let path = entry.path();
                if is_plain_file(&path) {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
    Ok(dir)
}

pub fn new_request_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    format!("rq-{millis:011x}-{:08x}", random >> 32)
}

fn write_atomic_json<T: Serialize>(dir: &Path, file_stem: &str, payload: &T) -> Result<()> {
    if !valid_id(file_stem) {
        return Err(Error::Validation("unsafe_path"));
    }
    if !check_real_dir(dir)? {
        return Err(Error::Validation("unsafe_path"));
    }
    let bytes = serde_json::to_vec(payload)?;
    if bytes.len() as u64 > MAX_IPC_BYTES {
        return Err(Error::Validation("response_too_large"));
    }
    let target = dir.join(format!("{file_stem}.json"));
    let temp = dir.join(format!(".{file_stem}-{}.tmp", new_request_id()));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&temp, &target));
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err.into());
    }
    Ok(())
}

fn read_bounded_file(path: &Path) -> Option<Vec<u8>> {
    if !is_plain_file(path) {
        return None;
    }
    let mut buf = Vec::new();
    let n = File::open(path)
        .ok()?
        .take(MAX_IPC_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (n as u64 <= MAX_IPC_BYTES).then_some(buf)
}

/// Writes one IPC request from `saio --subagent-mcp` into `ipc_dir/req/`.
pub fn write_request(ipc: &Path, req: &IpcRequest) -> Result<()> {
    if !valid_token(&req.token) {
        return Err(Error::Validation("unsafe_path"));
    }
    write_atomic_json(&ipc.join(REQ_DIR), &req.request_id, req)
}

/// Reads and removes all pending valid request files in `ipc_dir/req/`, sorted by name.
/// Invalid or oversized files are removed so they never stall polling.
pub fn take_requests(ipc: &Path) -> Vec<IpcRequest> {
    let req_dir = ipc.join(REQ_DIR);
    if !check_real_dir(&req_dir).unwrap_or(false) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(&req_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".json")?;
            valid_id(stem).then(|| (name, entry.path()))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = Vec::new();
    for (_, path) in files {
        let bytes = read_bounded_file(&path);
        let _ = fs::remove_file(&path);
        if let Some(bytes) = bytes
            && let Ok(req) = serde_json::from_slice::<IpcRequest>(&bytes)
            && valid_id(&req.request_id)
            && valid_token(&req.token)
        {
            out.push(req);
        }
    }
    out
}

/// Writes one IPC response from `ThreadSupervisor` into `ipc_dir/res/`.
pub fn write_response(ipc: &Path, res: &IpcResponse) -> Result<()> {
    write_atomic_json(&ipc.join(RES_DIR), &res.request_id, res)
}

/// Writes `res`, falling back to a compact `response_too_large` error response if `res`
/// exceeds `MAX_IPC_BYTES`, so the waiting MCP client never hangs silently.
pub fn write_response_or_err(ipc: &Path, res: &IpcResponse) {
    if let Err(err) = write_response(ipc, res) {
        let fallback = IpcResponse::err(
            res.request_id.clone(),
            err.code(),
            "Subagent IPC response exceeded size limit; inspect individual subagents with subagent_status.",
        );
        let _ = write_response(ipc, &fallback);
    }
}

/// Polls `ipc_dir/res/<request_id>.json` until it appears, `timeout` expires, or `cancel` is set.
pub fn poll_response(
    ipc: &Path,
    request_id: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Option<IpcResponse> {
    if !valid_id(request_id) {
        return None;
    }
    let path = ipc.join(RES_DIR).join(format!("{request_id}.json"));
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(bytes) = read_bounded_file(&path) {
            let _ = fs::remove_file(&path);
            if let Ok(res) = serde_json::from_slice::<IpcResponse>(&bytes) {
                return Some(res);
            }
            return None;
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}
