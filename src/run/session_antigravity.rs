//! Antigravity conversations over `agy acp` (Agent Client Protocol, JSON-RPC 2.0 lines): one
//! process per thread, started on a configuration folder of SAIO's own with the `strict` tool
//! permission, so every tool comes back as `session/request_permission`. The supervisor's gate
//! decides each one. The only exception is a read inside the workspace that passes the gate's
//! path check, which is answered here.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Failure;
use super::agent::{self, Client, Controls, antigravity};
use super::process::normal;
use super::session::{
    ApprovalReply, InteractiveSession, SessionEvent, SessionOpen, SessionTurn, check_file_path,
    clean_absolute_lexical, default_redactor, has_unsafe_path_char, is_denied_path_clean,
    is_link_meta, sanitize_multiline,
};
use super::session_claude::url_authority;
use super::session_wire::{self, Launch, Wire};
use crate::model::{
    FileChangeKind, ReasoningEffort, ThreadApprovalAction, ThreadSessionRef, ThreadUsage,
    ToolItemState, ToolPolicy,
};

/// How long each handshake request may take. `agy` waits 15 s for its stored sign-in before it renews an expired one, inside `session/new`.
const HANDSHAKE: Duration = Duration::from_secs(60);
/// The most of the client's error output or message a failed turn shows.
const DETAIL_CHARS: usize = 2000;
/// The arguments the client's file tools name their target with.
const PATH_KEYS: [&str; 7] = [
    "Path",
    "TargetFile",
    "AbsolutePath",
    "FilePath",
    "DirectoryPath",
    "SearchDirectory",
    "SearchPath",
];

/// Starts `agy acp` and opens a session on it.
pub(super) fn open(
    launch: Launch,
    config: SessionOpen,
    events: Sender<SessionEvent>,
) -> Result<Box<dyn InteractiveSession>, Failure> {
    let model = config
        .model_override
        .as_deref()
        .unwrap_or(&config.profile.model_policy.model);
    if !agent::safe_model(model) {
        return Err("model_required");
    }
    // The client cannot hold these itself. Every tool asks, so SAIO's gate applies them.
    let mut policy = config.policy.clone();
    policy.denied_paths.clear();
    policy.denied_commands.clear();
    let mut controls = agent::controls(Client::Antigravity, &config.profile, &policy)
        .map_err(|_| "permission_not_enforceable")?;
    // As for Claude Code: the gate admits only the profile's plain Git actions when general
    // shell execution is off.
    let git = &config.profile.permissions.git;
    controls.shell |= (git.read && (git.commit || git.push)) || git.pull_request;
    if antigravity::repository_runs_code(&config.workdir) {
        return Err("agy_repo_config");
    }
    let args = prepare(
        &launch.files,
        launch.shim,
        &controls,
        config.permission_mode.is_read_only(),
        launch.memory.is_some(),
        launch.config_mcp.is_some(),
        launch.subagents.is_some(),
    )?;

    let (wire, output) = session_wire::spawn(&launch.program, &args, &config.workdir, &launch.env)?;
    let mut state = State::new(
        &config.workdir,
        config.policy.clone(),
        config.profile.permissions.filesystem.allowed_paths.clone(),
        controls.read,
    );
    if launch.memory.is_some() {
        state.memory_schemas = Some(mcp_schemas(&launch.files, crate::memory::SERVER)?);
    }
    if launch.config_mcp.is_some() {
        state.config_schemas = Some(mcp_schemas(&launch.files, crate::config_mcp::SERVER)?);
    }
    if launch.subagents.is_some() {
        state.subagents_schemas = Some(mcp_schemas(&launch.files, crate::subagents::SERVER)?);
    }
    let state = Arc::new(Mutex::new(state));
    let (responses, replies) = mpsc::channel();
    let (line_state, line_wire, line_events) = (state.clone(), wire.clone(), events.clone());
    let (end_state, end_events) = (state.clone(), events.clone());
    session_wire::read(
        output,
        wire.clone(),
        move |value| {
            let outs = lock(&line_state).on_message(&value);
            for out in outs {
                match out {
                    Out::Emit(event) => {
                        let _ = line_events.send(event);
                    }
                    Out::Send(message) => {
                        let _ = line_wire.send(&message);
                    }
                    Out::Response(response) => {
                        let _ = responses.send(response);
                    }
                    Out::Stop => line_wire.kill(),
                }
            }
        },
        move |code, tail| {
            let ended = lock(&end_state).on_end(code, &tail);
            for event in ended {
                let _ = end_events.send(event);
            }
        },
    );

    // Dropped on any failure below, which kills the client.
    let session = AntigravitySession { wire, state };
    let servers = acp_servers(
        launch.memory.as_ref(),
        launch.config_mcp.as_ref(),
        launch.subagents.as_ref(),
    );
    // ponytail: the handshake blocks the supervisor thread for up to three `HANDSHAKE`s; move
    // it to a worker if a slow client start ever stalls other threads.
    let session_id = handshake(
        |method, params| session.call(&replies, method, params),
        &config.workdir,
        model,
        config.effort,
        servers,
    )?;
    let step_outputs = step_outputs_dir(&launch.files, &session_id)?;
    {
        let mut state = lock(&session.state);
        state.session_id = session_id.clone();
        state.step_outputs = Some(step_outputs);
        state.quiet = false;
    }
    let _ = events.send(SessionEvent::Started {
        session_ref: Some(ThreadSessionRef {
            provider: config.profile.model_policy.provider.clone(),
            session_id,
            client_version: launch.version,
            resumable: false,
        }),
    });
    Ok(Box::new(session))
}

/// Builds the ACP `session/new` `mcpServers` array combining built-in SAIO MCP servers.
fn acp_servers(
    memory: Option<&crate::memory::Server>,
    config_mcp: Option<&crate::config_mcp::Server>,
    subagents: Option<&crate::subagents::Server>,
) -> Value {
    let mut list = Vec::new();
    if let Some(server) = memory
        && let Some(entries) = server.acp_servers().as_array()
    {
        list.extend(entries.iter().cloned());
    }
    if let Some(server) = config_mcp {
        list.push(server.acp_server());
    }
    if let Some(server) = subagents {
        list.push(server.acp_server());
    }
    Value::Array(list)
}

/// Writes the client's configuration folder under `files` and returns its arguments.
fn prepare(
    files: &Path,
    shim: bool,
    controls: &Controls,
    read_only: bool,
    memory: bool,
    config_mcp: bool,
    subagents: bool,
) -> Result<Vec<OsString>, Failure> {
    std::fs::create_dir_all(files).map_err(|_| "storage")?;
    let home = std::path::absolute(files.join("agy")).map_err(|_| "storage")?;
    let mut allow = Vec::new();
    if memory {
        allow.push(format!("mcp({}/*)", crate::memory::SERVER));
    }
    if config_mcp {
        allow.push(format!("mcp({}/*)", crate::config_mcp::SERVER));
    }
    if subagents {
        allow.push(format!("mcp({}/*)", crate::subagents::SERVER));
    }
    let has_mcp = memory || config_mcp || subagents;
    let denied = antigravity::denied_tools(
        controls.read,
        controls.write && !read_only,
        controls.shell && !read_only,
        controls.web && !read_only,
        has_mcp,
    );
    antigravity::write_home(
        &home,
        &antigravity::settings("strict", &allow, &[]),
        Some(&antigravity::hooks(&denied)),
        None,
    )
    .map_err(|_| "storage")?;
    let mut arg = OsString::from("--gemini-dir=");
    arg.push(home);
    // A shim goes through `cmd.exe`: only plain arguments, or nothing runs.
    if shim && !arg.to_str().is_some_and(agent::shim_safe) {
        return Err("client_unsafe");
    }
    Ok(vec!["acp".into(), arg])
}

/// Where the client writes an MCP server's tool descriptions, which it reads before a call.
fn mcp_schemas(files: &Path, server: &str) -> Result<PathBuf, Failure> {
    let home = std::path::absolute(files.join("agy")).map_err(|_| "storage")?;
    Ok(home.join("antigravity-cli").join("mcp").join(server))
}

/// Where the client spills large tool outputs for `session_id`.
fn step_outputs_dir(files: &Path, session_id: &str) -> Result<PathBuf, Failure> {
    if !agent::safe_session(session_id) {
        return Err("session_closed");
    }
    let home = std::path::absolute(files.join("agy")).map_err(|_| "storage")?;
    Ok(home
        .join("antigravity-cli")
        .join("brain")
        .join(session_id)
        .join(".system_generated")
        .join("steps"))
}

/// `initialize`, `session/new`, then the model and optional effort: the new session's id.
/// `call` sends one request and returns its result.
fn handshake(
    mut call: impl FnMut(&str, Value) -> Result<Value, Failure>,
    workdir: &Path,
    model: &str,
    effort: ReasoningEffort,
    servers: Value,
) -> Result<String, Failure> {
    let init = call(
        "initialize",
        json!({"protocolVersion": 1, "clientCapabilities": {
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
        }}),
    )?;
    if init["protocolVersion"] != 1 {
        return Err("client_mismatch");
    }
    let started = call(
        "session/new",
        json!({"cwd": workdir.to_string_lossy(), "mcpServers": servers}),
    )?;
    // Another mode (accept-edits, plan) changes what asks.
    if started["modes"]["currentModeId"] != "default" {
        return Err("client_mismatch");
    }
    let id = started["sessionId"]
        .as_str()
        .filter(|id| agent::safe_session(id))
        .ok_or("session_closed")?;
    if model != "default" {
        call(
            "session/set_model",
            json!({"sessionId": id, "modelId": model}),
        )?;
    }
    if !super::models::has_effort_suffix(model)
        && let Some((config_id, value)) = effort_config_option(&started, effort)
    {
        call(
            "session/set_config_option",
            json!({"sessionId": id, "configId": config_id, "value": value}),
        )?;
    }
    Ok(id.to_owned())
}

/// Finds a `thought_level` / `reasoning_effort` config option advertised by `session/new`
/// whose values match `effort`. Returns `None` when `effort` is `Default` or unsupported.
fn effort_config_option(started: &Value, effort: ReasoningEffort) -> Option<(String, String)> {
    let target = effort.codex_value()?;
    let options = started["configOptions"].as_array()?;
    let opt = options.iter().find(|o| {
        o["category"].as_str() == Some("thought_level")
            || matches!(
                o["id"].as_str(),
                Some("thought_level" | "reasoning_effort" | "effort")
            )
    })?;
    let config_id = opt["id"].as_str()?.to_owned();
    let matched = if let Some(choices) = opt["options"].as_array() {
        choices
            .iter()
            .filter_map(|c| c["value"].as_str().or_else(|| c["id"].as_str()))
            .find(|v| v.eq_ignore_ascii_case(target))
            .map(str::to_owned)?
    } else {
        target.to_owned()
    };
    Some((config_id, matched))
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

struct AntigravitySession {
    wire: Arc<Wire>,
    state: Arc<Mutex<State>>,
}

impl AntigravitySession {
    /// Sends a request and waits for its result. A refusal, such as not being signed in, or
    /// no answer in time is `session_closed`.
    fn call(
        &self,
        replies: &Receiver<Value>,
        method: &str,
        params: Value,
    ) -> Result<Value, Failure> {
        let (id, message) = lock(&self.state).request(method, params);
        self.wire.send(&message)?;
        let until = Instant::now() + HANDSHAKE;
        loop {
            let reply = replies
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .map_err(|_| "session_closed")?;
            if reply["id"] == id {
                return reply.get("result").cloned().ok_or("session_closed");
            }
        }
    }
}

impl InteractiveSession for AntigravitySession {
    fn send_turn(&mut self, turn: SessionTurn) -> Result<(), Failure> {
        // A command of an earlier turn, or the operator, can have added one since the start.
        if antigravity::repository_runs_code(&lock(&self.state).workdir) {
            return Err("agy_repo_config");
        }
        let message = lock(&self.state).start_turn(&turn)?;
        self.wire
            .send(&message)
            .inspect_err(|_| lock(&self.state).turn = None)
    }

    fn respond_approval(&mut self, reply: ApprovalReply) -> Result<(), Failure> {
        let message = lock(&self.state).respond(&reply);
        message.map_or(Ok(()), |m| self.wire.send(&m))
    }

    fn interrupt(&mut self) -> Result<(), Failure> {
        let messages = lock(&self.state).interrupt();
        messages.iter().try_for_each(|m| self.wire.send(m))
    }

    fn shutdown(&mut self) {
        let cancels = lock(&self.state).shutdown();
        for cancel in cancels {
            let _ = self.wire.send(&cancel);
        }
        self.wire.kill();
    }
}

impl Drop for AntigravitySession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What handling one client message asks for.
#[derive(Debug)]
enum Out {
    Emit(SessionEvent),
    Send(Value),
    /// A response to one of the handshake requests.
    Response(Value),
    Stop,
}

/// A permission request waiting for the supervisor: the client's id and its one-time options.
struct Pending {
    id: Value,
    allow: Option<String>,
    reject: Option<String>,
}

/// One tool call of the turn.
struct Call {
    kind: String,
    edit: bool,
    paths: Vec<String>,
    /// Its one file did not exist when the call was first seen.
    created: bool,
    done: bool,
}

#[derive(Default)]
struct Turn {
    number: u32,
    /// The `session/prompt` request whose response ends the turn.
    request: u64,
    cancelling: bool,
    usage: ThreadUsage,
    pending: HashMap<String, Pending>,
    calls: HashMap<String, Call>,
}

/// The session's protocol state, shared by the reader and the session's methods.
struct State {
    workdir: PathBuf,
    /// The project's policy with its denied paths, for reads answered here.
    policy: ToolPolicy,
    allowed_paths: Vec<String>,
    /// The profile may read.
    read: bool,
    /// With project memory on, the folder of its tool descriptions.
    memory_schemas: Option<PathBuf>,
    /// With SAIO config MCP on, the folder of its tool descriptions.
    config_schemas: Option<PathBuf>,
    /// With SAIO subagents MCP on, the folder of its tool descriptions.
    subagents_schemas: Option<PathBuf>,
    /// The active session's spilled tool-output folder under its `--gemini-dir`.
    step_outputs: Option<PathBuf>,
    session_id: String,
    next_id: u64,
    approvals: u64,
    turn: Option<Turn>,
    /// Nothing is said when the client ends: not open yet, or shut down.
    quiet: bool,
}

impl State {
    fn new(workdir: &Path, policy: ToolPolicy, allowed_paths: Vec<String>, read: bool) -> Self {
        Self {
            workdir: workdir.to_path_buf(),
            policy,
            allowed_paths,
            read,
            memory_schemas: None,
            config_schemas: None,
            subagents_schemas: None,
            step_outputs: None,
            session_id: String::new(),
            next_id: 1,
            approvals: 0,
            turn: None,
            quiet: true,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> (u64, Value) {
        let id = self.next_id;
        self.next_id += 1;
        (
            id,
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
    }

    fn start_turn(&mut self, turn: &SessionTurn) -> Result<Value, Failure> {
        if self.turn.is_some() {
            return Err("invalid_state");
        }
        let params = json!({
            "sessionId": self.session_id,
            "prompt": [{"type": "text", "text": turn.text}],
        });
        let (id, message) = self.request("session/prompt", params);
        self.turn = Some(Turn {
            number: turn.turn,
            request: id,
            ..Turn::default()
        });
        Ok(message)
    }

    /// The reply to a pending approval, or `None` when it is unknown or of another turn.
    fn respond(&mut self, reply: &ApprovalReply) -> Option<Value> {
        let turn = self.turn.as_mut().filter(|t| t.number == reply.turn)?;
        let pending = turn.pending.remove(&reply.request_id)?;
        let option = match (reply.approved, &pending.allow) {
            (true, Some(allow)) => Some(allow),
            _ => pending.reject.as_ref(),
        };
        Some(outcome(&pending.id, option.map(String::as_str)))
    }

    /// The `session/cancel` notification and the answers to what is pending. Nothing without a
    /// turn: it just ended, and its end is already on the way to the supervisor.
    fn interrupt(&mut self) -> Vec<Value> {
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        turn.cancelling = true;
        let mut messages = vec![json!({"jsonrpc": "2.0", "method": "session/cancel",
            "params": {"sessionId": self.session_id}})];
        messages.extend(turn.pending.drain().map(|(_, p)| outcome(&p.id, None)));
        messages
    }

    /// Cancels every pending approval and silences the end of the client.
    fn shutdown(&mut self) -> Vec<Value> {
        self.quiet = true;
        self.turn
            .as_mut()
            .map(|t| {
                t.pending
                    .drain()
                    .map(|(_, p)| outcome(&p.id, None))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn on_end(&mut self, code: Option<i32>, tail: &str) -> Vec<SessionEvent> {
        if self.quiet {
            return Vec::new();
        }
        self.quiet = true;
        let Some(turn) = self.turn.take() else {
            return vec![SessionEvent::SessionClosed {
                reason: (code != Some(0)).then_some("session_closed"),
            }];
        };
        let detail = clean(tail.trim());
        vec![
            SessionEvent::TurnFailed {
                turn: turn.number,
                code: "session_closed",
                detail: (!detail.is_empty()).then_some(detail),
                usage: Some(turn.usage),
            },
            SessionEvent::SessionClosed {
                reason: Some("session_closed"),
            },
        ]
    }

    fn on_message(&mut self, message: &Value) -> Vec<Out> {
        let params = &message["params"];
        match (message["method"].as_str(), message.get("id")) {
            (Some(method), Some(id)) => self.on_request(method, id.clone(), params),
            (Some("session/update"), None) if params["sessionId"] == *self.session_id => {
                self.on_update(&params["update"])
            }
            (None, Some(_)) => self.on_response(message),
            _ => Vec::new(),
        }
    }

    /// The response to `session/prompt` ends the turn.
    fn on_response(&mut self, response: &Value) -> Vec<Out> {
        let ends = |turn: &mut Turn| response["id"].as_u64() == Some(turn.request);
        let Some(mut turn) = self.turn.take_if(ends) else {
            return vec![Out::Response(response.clone())];
        };
        let result = &response["result"];
        if let Some(usage) = usage(&result["usage"]) {
            turn.usage = usage;
        }
        let number = turn.number;
        let mut outs: Vec<Out> = turn
            .pending
            .values()
            .map(|p| Out::Send(outcome(&p.id, None)))
            .collect();
        if turn.usage.total_tokens > 0 {
            outs.push(Out::Emit(SessionEvent::UsageUpdated {
                turn: number,
                usage: turn.usage.clone(),
            }));
        }
        let usage = Some(ThreadUsage {
            turns: 1,
            ..turn.usage
        });
        outs.push(Out::Emit(match result["stopReason"].as_str() {
            Some("end_turn") => SessionEvent::TurnCompleted {
                turn: number,
                usage,
            },
            Some("cancelled") => SessionEvent::TurnInterrupted {
                turn: number,
                usage,
            },
            reason => SessionEvent::TurnFailed {
                turn: number,
                code: "turn_failed",
                detail: response["error"]["message"].as_str().or(reason).map(clean),
                usage,
            },
        }));
        outs
    }

    fn on_update(&mut self, update: &Value) -> Vec<Out> {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        // A mode other than the one checked at the start changes what asks.
        if kind == "current_mode_update" && update["currentModeId"] != "default" {
            return self.mismatch();
        }
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        let number = turn.number;
        let text = || {
            update["content"]["text"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        match kind {
            "agent_message_chunk" => text()
                .map(|text| Out::Emit(SessionEvent::TextDelta { turn: number, text }))
                .into_iter()
                .collect(),
            "agent_thought_chunk" => text()
                .map(|text| Out::Emit(SessionEvent::ReasoningDelta { turn: number, text }))
                .into_iter()
                .collect(),
            "tool_call" | "tool_call_update" => self.on_tool(update),
            // A cancelled prompt's response has no usage, so the running figure is kept.
            "usage_update" => {
                if let Some(usage) = usage(&update["_meta"]["antigravity"]["turnUsage"]) {
                    turn.usage = usage;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn mismatch(&mut self) -> Vec<Out> {
        if std::mem::replace(&mut self.quiet, true) {
            return vec![Out::Stop];
        }
        self.turn = None;
        vec![
            Out::Emit(SessionEvent::SessionClosed {
                reason: Some("client_mismatch"),
            }),
            Out::Stop,
        ]
    }

    /// Starts a tool item when the call is first seen, and ends it on a final status.
    fn on_tool(&mut self, tool: &Value) -> Vec<Out> {
        let Some(id) = tool["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        let paths = paths(tool);
        let summary = self.summary(tool, &paths);
        let status = tool["status"].as_str().unwrap_or_default();
        let ended = matches!(status, "completed" | "failed");
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        let number = turn.number;
        let mut outs = Vec::new();
        if !turn.calls.contains_key(id) {
            let name = tool["name"].as_str().unwrap_or("tool");
            let created =
                !ended && matches!(paths.as_slice(), [path] if !self.workdir.join(path).exists());
            turn.calls.insert(
                id.to_owned(),
                Call {
                    kind: String::new(),
                    edit: antigravity::WRITE.contains(&name),
                    paths: Vec::new(),
                    created,
                    done: false,
                },
            );
            outs.push(Out::Emit(SessionEvent::ToolStarted {
                turn: number,
                call_id: id.to_owned(),
                name: name.to_owned(),
                summary,
                input: input(tool).to_string(),
            }));
        }
        let Some(call) = turn.calls.get_mut(id).filter(|call| !call.done) else {
            return outs;
        };
        if let Some(kind) = tool["kind"].as_str() {
            call.kind = kind.to_owned();
            call.edit |= matches!(kind, "edit" | "delete" | "move");
        }
        if !paths.is_empty() {
            call.paths = paths;
        }
        if !ended {
            return outs;
        }
        call.done = true;
        let content = tool["content"].as_array().map_or(&[][..], Vec::as_slice);
        let text: Vec<&str> = content
            .iter()
            .filter_map(|c| c["content"]["text"].as_str())
            .collect();
        let output = if text.is_empty() {
            tool["rawOutput"].as_str().map(str::to_owned)
        } else {
            Some(text.join("\n"))
        };
        outs.push(Out::Emit(SessionEvent::ToolUpdated {
            turn: number,
            call_id: id.to_owned(),
            output,
            state: if status == "completed" {
                ToolItemState::Done
            } else {
                ToolItemState::Failed
            },
        }));
        if status != "completed" || !call.edit {
            return outs;
        }
        let kind = match (call.kind.as_str(), call.created) {
            ("delete", _) => FileChangeKind::Deleted,
            (_, true) => FileChangeKind::Created,
            _ => FileChangeKind::Modified,
        };
        let mut changes: Vec<(String, Option<String>)> = content
            .iter()
            .filter(|c| c["type"] == "diff")
            .filter_map(|c| Some((native(c["path"].as_str()?).to_owned(), diff(c))))
            .collect();
        if changes.is_empty() {
            changes = call.paths.iter().map(|p| (p.clone(), None)).collect();
        }
        for (path, diff) in changes {
            outs.push(Out::Emit(SessionEvent::FileChanged {
                turn: number,
                path: self.relative(&path),
                kind,
                diff,
            }));
        }
        outs
    }

    fn on_request(&mut self, method: &str, id: Value, params: &Value) -> Vec<Out> {
        if method != "session/request_permission" {
            return vec![Out::Send(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "unsupported"}}))];
        }
        let option = |kind: &str| {
            params["options"]
                .as_array()?
                .iter()
                .find(|o| o["kind"] == kind)?["optionId"]
                .as_str()
                .map(str::to_owned)
        };
        let pending = Pending {
            id,
            allow: option("allow_once"),
            reject: option("reject_once"),
        };
        let reject = |p: &Pending| vec![Out::Send(outcome(&p.id, p.reject.as_deref()))];
        if params["sessionId"] != *self.session_id {
            return reject(&pending);
        }
        match self.turn.as_ref() {
            None => return reject(&pending),
            Some(turn) if turn.cancelling => {
                return vec![Out::Send(outcome(&pending.id, None))];
            }
            Some(_) => {}
        }
        let tool = &params["toolCall"];
        let paths = paths(tool);
        let summary = self.summary(tool, &paths);
        let mut outs = self.on_tool(tool);
        let name = tool["name"].as_str().unwrap_or_default();
        let args = input(tool);
        let text = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
        let opaque = |tool: &str| ThreadApprovalAction::ToolCall {
            // Not a name an operator's custom tool can have, so no assigned tool lets it through.
            tool: format!("antigravity:{tool}"),
            summary: summary.clone(),
        };
        // No path is a path the gate refuses. Several are one call no file rule can judge.
        let one_file = |action: fn(String) -> ThreadApprovalAction| match paths.as_slice() {
            [] => action(String::new()),
            [path] => action(path.clone()),
            _ => opaque(name),
        };
        // Not even the operator is asked: the client would run what such a file says.
        if (tool["kind"] == "delete" || antigravity::WRITE.contains(&name))
            && paths
                .iter()
                .any(|p| antigravity::writes_configuration(&self.relative(p)))
        {
            outs.extend(reject(&pending));
            return outs;
        }
        // A command runs in the workspace: another folder's code is code nobody looked at.
        let cwd = text("Cwd");
        if !cwd.is_empty() && !self.runs_inside(&cwd) {
            outs.extend(reject(&pending));
            return outs;
        }
        let non_mutating_kind = !matches!(
            tool["kind"].as_str(),
            Some("edit" | "delete" | "move" | "execute")
        );
        // Built-in SAIO MCP servers (`saio_memory` / `saio_config`) run without asking, as on
        // the other clients: the client reads a tool's description in its own folder, then calls
        // the tool.
        let allowed_mcp = |schemas: Option<&Path>, server: &str| {
            schemas.is_some_and(|schemas| {
                (name == "call_mcp_tool" && args["ServerName"] == server)
                    || (antigravity::READ.contains(&name)
                        && non_mutating_kind
                        && !paths.is_empty()
                        && paths.iter().all(|p| describes_a_tool(p, schemas)))
            })
        };
        // Large tool outputs spill under the active session's
        // `antigravity-cli/brain/<session_id>/.system_generated/steps/<step>/output.txt`;
        // read-only file inspection of those outputs runs without asking.
        let allowed_step_output = self.step_outputs.as_deref().is_some_and(|steps_dir| {
            matches!(name, "read_file" | "view_file" | "grep_search")
                && non_mutating_kind
                && !paths.is_empty()
                && paths.iter().all(|p| is_step_output(p, steps_dir))
        });
        if allowed_mcp(self.memory_schemas.as_deref(), crate::memory::SERVER)
            || allowed_mcp(self.config_schemas.as_deref(), crate::config_mcp::SERVER)
            || allowed_mcp(self.subagents_schemas.as_deref(), crate::subagents::SERVER)
            || allowed_step_output
        {
            let allow = pending.allow.as_deref().or(pending.reject.as_deref());
            outs.push(Out::Send(outcome(&pending.id, allow)));
            return outs;
        }
        let action = if tool["kind"] == "delete" {
            one_file(|path| ThreadApprovalAction::DeleteFile { path })
        } else if antigravity::WRITE.contains(&name) {
            one_file(|path| ThreadApprovalAction::WriteFile { path })
        } else if antigravity::READ.contains(&name) {
            // Refused here rather than asked: an escalation default of allow must not open a
            // denied path.
            if !self.read || paths.is_empty() || !paths.iter().all(|p| self.may_read(p)) {
                outs.extend(reject(&pending));
                return outs;
            }
            // A search of a folder reads files the path check never sees, denied ones too.
            if name != "grep_search" || paths.iter().all(|p| self.workdir.join(p).is_file()) {
                let allow = pending.allow.as_deref().or(pending.reject.as_deref());
                outs.push(Out::Send(outcome(&pending.id, allow)));
                return outs;
            }
            opaque(name)
        } else {
            match name {
                "run_command" => ThreadApprovalAction::ExecCommand {
                    command: text("CommandLine"),
                },
                "search_web" => ThreadApprovalAction::NetworkAccess {
                    host: "web-search".into(),
                },
                // The whole authority is kept: the gate refuses what it cannot parse.
                "read_url_content" => ThreadApprovalAction::NetworkAccess {
                    host: url_authority(&text("Url")),
                },
                _ => opaque(if name.is_empty() { "tool" } else { name }),
            }
        };
        self.approvals += 1;
        let request_id = format!("agy-{}", self.approvals);
        let Some(turn) = self.turn.as_mut() else {
            return outs;
        };
        turn.pending.insert(request_id.clone(), pending);
        outs.push(Out::Emit(SessionEvent::ApprovalRequested {
            turn: turn.number,
            request_id,
            action,
            description: summary,
        }));
        outs
    }

    /// Whether the gate's path check lets `path` be read. The workspace folder itself passes.
    fn may_read(&self, path: &str) -> bool {
        // The client takes absolute paths: it, not this check, would expand a URI or `~`. On
        // Windows a `:` past the drive names a stream (`.env::$DATA`) no rule matches.
        let stream = cfg!(windows) && path.get(2..).is_some_and(|rest| rest.contains(':'));
        // No `..`: a link before it would lead somewhere the lexical form does not show.
        if !Path::new(path).is_absolute() || stream || path.contains("..") {
            return false;
        }
        // The rules hold for the name as given and for the file the system would open, which
        // resolves short names, links and a workspace reached through a link.
        let denied = &self.policy.denied_paths;
        let given = clean_absolute_lexical(&path.replace('\\', "/"));
        if is_denied_path_clean(&given, denied)
            || is_denied_path_clean(&self.relative(path), denied)
        {
            return false;
        }
        let real = normal(Path::new(path));
        let Ok(inside) = real.strip_prefix(normal(&self.workdir)) else {
            return false;
        };
        let inside = inside.to_string_lossy().replace('\\', "/");
        inside.is_empty()
            || check_file_path(&inside, &self.workdir, &self.policy, &self.allowed_paths).is_ok()
    }

    /// Whether a command's folder is in the workspace.
    fn runs_inside(&self, folder: &str) -> bool {
        !folder.contains("..")
            && normal(&self.workdir.join(native(folder))).starts_with(normal(&self.workdir))
    }

    /// The command, files, URL or query of a call, else the client's title for it.
    fn summary(&self, tool: &Value, paths: &[String]) -> String {
        let args = input(tool);
        if let Some(command) = args["CommandLine"].as_str() {
            let folder = args["Cwd"].as_str().map(|d| self.relative(native(d)));
            return match folder.filter(|folder| !folder.is_empty()) {
                Some(folder) => format!("{command} (in {folder})"),
                None => command.to_owned(),
            };
        }
        if !paths.is_empty() {
            let shown: Vec<String> = paths.iter().map(|p| self.relative(p)).collect();
            return shown.join(", ");
        }
        if let Some(target) = args["Url"].as_str().or_else(|| args["query"].as_str()) {
            return target.to_owned();
        }
        // Anything else is shown with its arguments: the operator approves what they hold.
        let title = tool["title"].as_str().unwrap_or_default();
        match args.as_object() {
            Some(map) if !map.is_empty() => format!("{title} {args}").trim().to_owned(),
            _ => title.to_owned(),
        }
    }

    /// `path` relative to the workdir with forward slashes when it is inside, else as given.
    fn relative(&self, path: &str) -> String {
        Path::new(path).strip_prefix(&self.workdir).map_or_else(
            |_| path.to_owned(),
            |rel| rel.to_string_lossy().replace('\\', "/"),
        )
    }
}

/// The answer to a permission request: the chosen option, or cancelled without one.
fn outcome(id: &Value, option: Option<&str>) -> Value {
    let outcome = option.map_or_else(
        || json!({"outcome": "cancelled"}),
        |option| json!({"outcome": "selected", "optionId": option}),
    );
    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
}

/// The arguments of a tool call.
fn input(tool: &Value) -> &Value {
    if tool["rawInput"].is_null() {
        &tool["args"]
    } else {
        &tool["rawInput"]
    }
}

/// Validates an absolute regular file path from the client before canonicalization:
/// normalizes `/C:/...`, rejects unsafe characters, Windows Alternate Data Streams, `..`
/// traversal, non-regular files, symlinks/reparse points, and UNC paths unless `allow_unc` is set
/// (when the expected `launch.files` root itself resides on a UNC share).
fn safe_absolute_file(path: &str, allow_unc: bool) -> Option<&Path> {
    let raw = native(path);
    if raw.is_empty() || raw.ends_with(['/', '\\']) || has_unsafe_path_char(raw) {
        return None;
    }
    let slashed = raw.replace('\\', "/");
    let is_unc = if slashed.starts_with("//") {
        if !allow_unc || super::session::clean_unc_lexical(&slashed).is_none() {
            return None;
        }
        true
    } else {
        false
    };
    #[cfg(windows)]
    {
        if is_unc {
            if raw.contains(':') {
                return None;
            }
        } else {
            let bytes = raw.as_bytes();
            let valid_drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\');
            if !valid_drive || bytes[2..].contains(&b':') {
                return None;
            }
        }
    }
    #[cfg(not(windows))]
    let _ = is_unc;
    let target = Path::new(raw);
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || slashed.split('/').any(|seg| seg.trim() == "..")
    {
        return None;
    }
    let meta = fs::symlink_metadata(target).ok()?;
    if !meta.is_file() || is_link_meta(&meta) {
        return None;
    }
    Some(target)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link_meta(&m))
}

/// Verifies `is_real_dir` on `start` and each named ancestor walking upward through
/// `expected_up`, plus the owning directory immediately above the suffix (`launch.files`).
/// Never checks OS ancestors above `launch.files` (e.g. macOS `/var -> /private/var`).
fn walk_real_ancestors<'a>(start: &'a Path, expected_up: &[&OsStr]) -> Option<&'a Path> {
    let mut cur = start;
    for expected in expected_up {
        if cur.file_name() != Some(*expected) || !is_real_dir(cur) {
            return None;
        }
        cur = cur.parent()?;
    }
    is_real_dir(cur).then_some(cur)
}

fn clean_root_key(path: &Path) -> String {
    let stripped = crate::project::strip_windows_verbatim(path);
    let slashed = stripped.to_string_lossy().replace('\\', "/");
    let trimmed = slashed.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// True when `candidate` names the same `launch.files` root as `expected` (or its canonical path).
fn matches_root(candidate: &Path, expected: &Path, canon_expected: &Path) -> bool {
    let key = clean_root_key(candidate);
    key == clean_root_key(expected) || key == clean_root_key(canon_expected)
}

/// True when `path` is `base` followed by the exact normal components in `parts`.
fn has_exact_rel(path: &Path, base: &Path, parts: &[&OsStr]) -> bool {
    let Ok(rel) = path.strip_prefix(base) else {
        return false;
    };
    let mut comps = rel.components();
    for expected in parts {
        match comps.next() {
            Some(Component::Normal(actual)) if actual == *expected => {}
            _ => return false,
        }
    }
    comps.next().is_none()
}

/// Whether `path` is a regular `.json` description directly inside `schemas`, with every
/// SAIO-owned ancestor under `launch.files` and the client path's suffix free of symlinks.
fn describes_a_tool(path: &str, schemas: &Path) -> bool {
    let Some(server) = schemas.file_name() else {
        return false;
    };
    let expected = [
        server,
        OsStr::new("mcp"),
        OsStr::new("antigravity-cli"),
        OsStr::new("agy"),
    ];
    let Some(launch_files) = walk_real_ancestors(schemas, &expected) else {
        return false;
    };
    let allow_unc = super::session::clean_unc_lexical(&clean_root_key(launch_files)).is_some();
    let Some(target) = safe_absolute_file(path, allow_unc) else {
        return false;
    };
    let valid_json = |p: &Path| {
        p.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.len() > 5 && n.ends_with(".json"))
    };
    if !valid_json(target) {
        return false;
    }
    let Some(target_dir) = target.parent() else {
        return false;
    };
    let Some(target_files) = walk_real_ancestors(target_dir, &expected) else {
        return false;
    };
    let (Ok(canon_files), Ok(canon_schemas), Ok(canon_target)) = (
        fs::canonicalize(launch_files),
        fs::canonicalize(schemas),
        fs::canonicalize(target),
    ) else {
        return false;
    };
    matches_root(target_files, launch_files, &canon_files)
        && has_exact_rel(
            &canon_schemas,
            &canon_files,
            &[
                OsStr::new("agy"),
                OsStr::new("antigravity-cli"),
                OsStr::new("mcp"),
                server,
            ],
        )
        && canon_target.parent() == Some(canon_schemas.as_path())
        && valid_json(&canon_target)
}

/// Whether `path` is a regular `output.txt` inside a numeric step subfolder of `steps_dir`,
/// with every SAIO-owned ancestor under `launch.files` and the client path's suffix free of
/// symlinks or traversal.
fn is_step_output(path: &str, steps_dir: &Path) -> bool {
    let Some(session_id) = steps_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
    else {
        return false;
    };
    if !session_id.to_str().is_some_and(agent::safe_session) {
        return false;
    }
    let expected = [
        OsStr::new("steps"),
        OsStr::new(".system_generated"),
        session_id,
        OsStr::new("brain"),
        OsStr::new("antigravity-cli"),
        OsStr::new("agy"),
    ];
    let Some(launch_files) = walk_real_ancestors(steps_dir, &expected) else {
        return false;
    };
    let allow_unc = super::session::clean_unc_lexical(&clean_root_key(launch_files)).is_some();
    let Some(target) = safe_absolute_file(path, allow_unc) else {
        return false;
    };
    if target.file_name() != Some(OsStr::new("output.txt")) {
        return false;
    }
    let Some(step_dir) = target.parent() else {
        return false;
    };
    let is_step_num = |s: &OsStr| {
        s.to_str()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if !step_dir.file_name().is_some_and(is_step_num) || !is_real_dir(step_dir) {
        return false;
    }
    let Some(target_steps) = step_dir.parent() else {
        return false;
    };
    let Some(target_files) = walk_real_ancestors(target_steps, &expected) else {
        return false;
    };
    let (Ok(canon_files), Ok(canon_steps), Ok(canon_target)) = (
        fs::canonicalize(launch_files),
        fs::canonicalize(steps_dir),
        fs::canonicalize(target),
    ) else {
        return false;
    };
    if !matches_root(target_files, launch_files, &canon_files)
        || !has_exact_rel(
            &canon_steps,
            &canon_files,
            &[
                OsStr::new("agy"),
                OsStr::new("antigravity-cli"),
                OsStr::new("brain"),
                session_id,
                OsStr::new(".system_generated"),
                OsStr::new("steps"),
            ],
        )
    {
        return false;
    }
    let Ok(rel) = canon_target.strip_prefix(&canon_steps) else {
        return false;
    };
    let mut comps = rel.components();
    match (comps.next(), comps.next(), comps.next()) {
        (Some(Component::Normal(step)), Some(Component::Normal(file)), None) => {
            is_step_num(step) && file == OsStr::new("output.txt")
        }
        _ => false,
    }
}

/// The client writes some paths as `/C:/...`.
fn native(path: &str) -> &str {
    match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

/// Every distinct file a call names, so a second one hidden beside the first is seen.
fn paths(tool: &Value) -> Vec<String> {
    let arguments = [&tool["rawInput"], &tool["args"]]
        .into_iter()
        .flat_map(|input| PATH_KEYS.iter().map(move |key| &input[*key]));
    let listed = ["locations", "content"]
        .into_iter()
        .flat_map(|key| tool[key].as_array().into_iter().flatten())
        .map(|entry| &entry["path"]);
    let key = |path: &str| {
        let slashed = path.replace('\\', "/");
        if cfg!(windows) {
            slashed.to_ascii_lowercase()
        } else {
            slashed
        }
    };
    let mut found: Vec<String> = Vec::new();
    for path in arguments.chain(listed).filter_map(Value::as_str) {
        let path = native(path);
        if !path.is_empty() && !found.iter().any(|seen| key(seen) == key(path)) {
            found.push(path.to_owned());
        }
    }
    found
}

/// A diff block as removed then added lines.
fn diff(block: &Value) -> Option<String> {
    let lines = |key: &str, sign: char| {
        block[key]
            .as_str()
            .into_iter()
            .flat_map(str::lines)
            .map(move |line| format!("{sign}{line}\n"))
    };
    let text: String = lines("oldText", '-').chain(lines("newText", '+')).collect();
    (!text.is_empty()).then_some(text)
}

/// The tokens of a turn. Cache reads are left out, as for Claude Code.
fn usage(value: &Value) -> Option<ThreadUsage> {
    let n = |key: &str| value[key].as_u64().unwrap_or(0);
    let input = n("inputTokens").saturating_add(n("cachedWriteTokens"));
    let output = n("outputTokens").saturating_add(n("thoughtTokens"));
    value["inputTokens"].is_u64().then(|| ThreadUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input.saturating_add(output),
        ..ThreadUsage::default()
    })
}

fn clean(text: &str) -> String {
    sanitize_multiline(&default_redactor(), text, DETAIL_CHARS)
}

#[cfg(test)]
mod tests;
