//! Claude Code interactive session adapter: one `claude -p` process speaking
//! stream-json on standard input and output for the whole thread. Every tool that has an
//! effect asks over the wire (`can_use_tool`), so the supervisor's gate decides each one.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

use super::Failure;
use super::agent::{self, Client, Controls};
use super::session::{
    ApprovalReply, InteractiveSession, MAX_SUMMARY_CHARS, SessionEvent, SessionOpen, SessionTurn,
    default_redactor, sanitize_line, sanitize_multiline,
};
use super::session_wire::{self, Launch, Wire};
use crate::model::{
    FileChangeKind, PermissionMode, ThreadApprovalAction, ThreadSessionRef, ThreadUsage,
    ToolItemState,
};

const INIT_ID: &str = "saio-init";
const HANDSHAKE: Duration = Duration::from_secs(20);
/// Tools that only read. They are the only ones the settings file allows without asking.
const READ_TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];
/// Tools whose successful result is a changed file.
const WRITE_TOOLS: [&str; 4] = ["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// Starts Claude Code for one thread and waits for its handshake.
pub(super) fn open(
    launch: Launch,
    config: SessionOpen,
    events: Sender<SessionEvent>,
) -> Result<Box<dyn InteractiveSession>, Failure> {
    let model = config
        .model_override
        .as_deref()
        .unwrap_or(&config.profile.model_policy.model)
        .trim();
    if !agent::safe_model(model) {
        return Err("model_required");
    }
    let mut controls = agent::controls(Client::ClaudeCode, &config.profile, &config.policy)
        .map_err(|_| "permission_not_enforceable")?;
    let git = &config.profile.permissions.git;
    // Interactive Bash always asks the effect gate, which admits only the profile's
    // plain Git actions when general shell execution is off.
    controls.shell |= (git.read && (git.commit || git.push)) || git.pull_request;
    let tools = tools(&controls, config.permission_mode);
    if tools.is_empty() {
        return Err("permission_not_enforceable");
    }
    let settings = launch.files.join("claude-settings.json");
    let mcp = launch.files.join("claude-mcp.json");
    let user_config = config.profile.permissions.load_user_config;
    // Relative to the workdir, so a project path with a space still passes a shim.
    let relative = |path: &Path| relative_to(path, &config.workdir).replace('\\', "/");
    let args = args(
        model,
        &relative(&settings),
        &tools.join(","),
        user_config,
        launch.memory.as_ref().map(|_| relative(&mcp)).as_deref(),
    );
    // A shim goes through `cmd.exe`: only plain arguments, or nothing runs.
    if launch.shim && !args.iter().all(|arg| agent::shim_safe(arg)) {
        return Err("client_unsafe");
    }
    std::fs::create_dir_all(&launch.files)
        .and_then(|()| {
            let json = settings_json(&tools, &controls.deny, user_config, launch.memory.is_some());
            crate::project::replace_file(&settings, json.as_bytes())
        })
        .and_then(|()| {
            launch.memory.as_ref().map_or(Ok(()), |server| {
                crate::project::replace_file(&mcp, server.claude_config().as_bytes())
            })
        })
        .map_err(|_| "storage")?;

    let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
    let (wire, output) = session_wire::spawn(&launch.program, &args, &config.workdir, &launch.env)?;
    let mut state = State::new(
        config.workdir.clone(),
        config.profile.model_policy.provider.clone(),
        launch.version.clone(),
        tools,
    );
    state.user_config = user_config;
    state.memory = launch.memory.is_some();
    let state = Arc::new(Mutex::new(state));
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut ready = Some(ready_tx);
    let (line_state, line_wire, line_events) = (state.clone(), wire.clone(), events.clone());
    let end_state = state.clone();
    session_wire::read(
        output,
        wire.clone(),
        move |value| {
            if value["type"] == "control_response" && value["response"]["request_id"] == INIT_ID {
                if let Some(tx) = ready.take() {
                    let _ = tx.send(value["response"]["subtype"] == "success");
                }
                return;
            }
            let outs = lock(&line_state).on_line(&value);
            for out in outs {
                match out {
                    Out::Event(event) => {
                        let _ = line_events.send(event);
                    }
                    Out::Reply(reply) => {
                        let _ = line_wire.send(&reply);
                    }
                    Out::Stop => line_wire.kill(),
                }
            }
        },
        move |code, stderr| {
            for event in lock(&end_state).on_end(code, &stderr) {
                let _ = events.send(event);
            }
        },
    );

    // ponytail: this blocks the supervisor thread for up to `HANDSHAKE` while the client
    // starts; move the open to a worker if a slow start ever stalls other threads.
    let init = json!({"type": "control_request", "request_id": INIT_ID,
        "request": {"subtype": "initialize"}});
    if wire.send(&init).is_err() || ready_rx.recv_timeout(HANDSHAKE) != Ok(true) {
        wire.kill();
        return Err("session_closed");
    }
    lock(&state).closed = false;
    Ok(Box::new(ClaudeSession {
        wire,
        state,
        interrupts: 0,
    }))
}

/// The Claude Code tools for what the controls allow. Read-only mode keeps the readers only.
fn tools(controls: &Controls, mode: PermissionMode) -> Vec<&'static str> {
    let mut tools = Vec::new();
    if controls.read {
        tools.extend(READ_TOOLS);
    }
    if mode == PermissionMode::ReadOnly {
        return tools;
    }
    if controls.write {
        tools.extend(["Edit", "Write"]);
    }
    if controls.shell {
        tools.push("Bash");
    }
    if controls.web {
        tools.extend(["WebFetch", "WebSearch"]);
    }
    tools
}

/// The settings file. Only the readers are allowed outright: everything else reaches
/// `can_use_tool`, also in Auto mode, so SAIO's gate decides. No `defaultMode`, unless the
/// operator's own settings are loaded: then SAIO's file sets the mode it checks for. The
/// memory tools are allowed too, in every mode: they only reach the project's memory.
fn settings_json(tools: &[&str], deny: &[String], user_config: bool, memory: bool) -> String {
    let mut allow: Vec<String> = tools
        .iter()
        .filter(|t| READ_TOOLS.contains(t))
        .map(|t| (*t).to_owned())
        .collect();
    if memory {
        allow.extend(crate::memory::claude_tools());
    }
    let ask: Vec<&str> = tools.iter().copied().filter(|t| *t == "Bash").collect();
    let mut permissions = json!({"allow": allow, "deny": deny, "ask": ask});
    if user_config {
        permissions["defaultMode"] = json!("default");
    }
    json!({ "permissions": permissions }).to_string()
}

/// `mcp` is the memory tool's configuration file, relative to the workdir.
fn args(
    model: &str,
    settings: &str,
    tools: &str,
    user_config: bool,
    mcp: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<&str> = vec![
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
    ];
    // Without the operator's configuration, no settings but SAIO's. The empty value is
    // spelled so it is one plain argument.
    if user_config {
        args.push("--setting-sources=user");
    } else {
        args.extend([
            "--restricted",
            "--setting-sources=",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ]);
    }
    args.extend([
        "--no-session-persistence",
        "--model",
        model,
        "--settings",
        settings,
    ]);
    // The option takes several values, so a flag follows it.
    if let Some(mcp) = mcp {
        args.extend(["--mcp-config", mcp]);
    }
    args.extend(["--tools", tools]);
    args.into_iter().map(str::to_owned).collect()
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a line from the client leads to.
#[derive(Debug)]
enum Out {
    Event(SessionEvent),
    Reply(Value),
    Stop,
}

/// A permission request waiting for the operator.
struct Pending {
    turn: u32,
    input: Value,
}

/// Everything the adapter knows about the conversation, without the process.
struct State {
    workdir: PathBuf,
    provider: String,
    version: Option<String>,
    tools: Vec<&'static str>,
    /// The operator's own configuration is loaded, so MCP servers and their tools may be there.
    user_config: bool,
    /// The memory tool's server and tools are expected.
    memory: bool,
    started: bool,
    turn: Option<u32>,
    interrupting: bool,
    pending: HashMap<String, Pending>,
    /// File paths of the write calls of this turn, by call id.
    writes: HashMap<String, String>,
    /// The client's cost so far, which it reports as a running total.
    total_cost: f64,
    /// The end of the process is not reported: before the handshake, after shutdown or a
    /// mismatch.
    closed: bool,
}

impl State {
    fn new(
        workdir: PathBuf,
        provider: String,
        version: Option<String>,
        tools: Vec<&'static str>,
    ) -> Self {
        Self {
            workdir,
            provider,
            version,
            tools,
            user_config: false,
            memory: false,
            started: false,
            turn: None,
            interrupting: false,
            pending: HashMap::new(),
            writes: HashMap::new(),
            total_cost: 0.0,
            closed: true,
        }
    }

    fn on_line(&mut self, v: &Value) -> Vec<Out> {
        match v["type"].as_str().unwrap_or("") {
            "system" if v["subtype"] == "init" => self.on_init(v),
            "stream_event" => self.on_stream(&v["event"]),
            "assistant" => self.on_assistant(v),
            "user" => self.on_user(v),
            "control_request" => self.on_request(v),
            "control_cancel_request" => {
                if let Some(id) = v["request_id"].as_str() {
                    self.pending.remove(id);
                }
                Vec::new()
            }
            "result" => self.on_result(v),
            _ => Vec::new(),
        }
    }

    /// Sent at the start of every turn. The client must run with exactly what was asked.
    fn on_init(&mut self, v: &Value) -> Vec<Out> {
        let tools_ok = v["tools"].as_array().is_some_and(|tools| {
            tools.iter().all(|t| {
                t.as_str().is_some_and(|t| {
                    self.tools.contains(&t)
                        || (self.memory && crate::memory::is_claude_tool(t))
                        || (self.user_config && t.starts_with("mcp__"))
                })
            })
        });
        let mcp_ok =
            self.user_config || crate::memory::claude_servers_ok(&v["mcp_servers"], self.memory);
        if !tools_ok || !mcp_ok || v["permissionMode"] != "default" {
            self.closed = true;
            return vec![
                Out::Event(SessionEvent::SessionClosed {
                    reason: Some("client_mismatch"),
                }),
                Out::Stop,
            ];
        }
        if std::mem::replace(&mut self.started, true) {
            return Vec::new();
        }
        vec![Out::Event(SessionEvent::Started {
            session_ref: Some(ThreadSessionRef {
                provider: self.provider.clone(),
                session_id: v["session_id"]
                    .as_str()
                    .filter(|id| agent::safe_session(id))
                    .unwrap_or_default()
                    .to_owned(),
                client_version: self.version.clone(),
                resumable: false,
            }),
        })]
    }

    fn on_stream(&mut self, event: &Value) -> Vec<Out> {
        let (Some(turn), true) = (self.turn, event["type"] == "content_block_delta") else {
            return Vec::new();
        };
        let delta = &event["delta"];
        let event = match (
            delta["type"].as_str(),
            delta["text"].as_str(),
            delta["thinking"].as_str(),
        ) {
            (Some("text_delta"), Some(text), _) if !text.is_empty() => SessionEvent::TextDelta {
                turn,
                text: text.to_owned(),
            },
            (Some("thinking_delta"), _, Some(text)) if !text.is_empty() => {
                SessionEvent::ReasoningDelta {
                    turn,
                    text: text.to_owned(),
                }
            }
            _ => return Vec::new(),
        };
        vec![Out::Event(event)]
    }

    /// Full assistant blocks. Text and thinking were streamed already; tool calls start here.
    fn on_assistant(&mut self, v: &Value) -> Vec<Out> {
        let Some(turn) = self.turn else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for block in blocks(v, "tool_use") {
            let call_id = block["id"].as_str().unwrap_or_default().to_owned();
            let name = block["name"].as_str().unwrap_or_default().to_owned();
            let input = &block["input"];
            if WRITE_TOOLS.contains(&name.as_str())
                && let Some(path) = edit_path(input)
            {
                self.writes.insert(call_id.clone(), path.to_owned());
            }
            out.push(Out::Event(SessionEvent::ToolStarted {
                turn,
                call_id,
                name,
                summary: summary(input),
                input: input.to_string(),
            }));
        }
        out
    }

    /// Tool results come back as user messages.
    fn on_user(&mut self, v: &Value) -> Vec<Out> {
        let Some(turn) = self.turn else {
            return Vec::new();
        };
        let detail = &v["tool_use_result"];
        let mut out = Vec::new();
        for block in blocks(v, "tool_result") {
            let call_id = block["tool_use_id"].as_str().unwrap_or_default().to_owned();
            let failed = block["is_error"] == true;
            let text = result_text(&block["content"]);
            let write = self.writes.remove(&call_id);
            out.push(Out::Event(SessionEvent::ToolUpdated {
                turn,
                call_id,
                output: Some(text).filter(|t| !t.is_empty()),
                state: if failed {
                    ToolItemState::Failed
                } else {
                    ToolItemState::Done
                },
            }));
            if let (Some(path), false, true) = (write, failed, detail.is_object()) {
                let path = detail["filePath"].as_str().unwrap_or(&path);
                out.push(Out::Event(SessionEvent::FileChanged {
                    turn,
                    path: self.relative(path),
                    kind: if detail["type"] == "create" {
                        FileChangeKind::Created
                    } else {
                        FileChangeKind::Modified
                    },
                    diff: None,
                }));
            }
        }
        out
    }

    /// Permission requests become approvals. Anything else the client asks is refused.
    fn on_request(&mut self, v: &Value) -> Vec<Out> {
        let Some(id) = v["request_id"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        let request = &v["request"];
        if request["subtype"] != "can_use_tool" {
            return vec![Out::Reply(json!({"type": "control_response", "response": {
                "subtype": "error", "request_id": id, "error": "unsupported"}}))];
        }
        let Some(turn) = self.turn else {
            return vec![Out::Reply(deny(id, "approval_stale"))];
        };
        let tool = request["tool_name"].as_str().unwrap_or_default();
        let input = request["input"].clone();
        let description = request["description"]
            .as_str()
            .map_or_else(|| summary(&input), str::to_owned);
        let action = action(tool, &input);
        self.pending.insert(id.to_owned(), Pending { turn, input });
        vec![Out::Event(SessionEvent::ApprovalRequested {
            turn,
            request_id: id.to_owned(),
            action,
            description,
        })]
    }

    fn on_result(&mut self, v: &Value) -> Vec<Out> {
        let Some(turn) = self.turn.take() else {
            return Vec::new();
        };
        self.pending.clear();
        self.writes.clear();
        let usage = Some(self.usage(v));
        let subtype = v["subtype"].as_str().unwrap_or_default();
        let event = if std::mem::take(&mut self.interrupting) {
            SessionEvent::TurnInterrupted { turn, usage }
        } else if v["is_error"] == true || subtype.starts_with("error") {
            let errors: Vec<&str> = v["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let message = if errors.is_empty() {
                v["result"].as_str().unwrap_or_default().to_owned()
            } else {
                errors.join("; ")
            };
            let text = if subtype.is_empty() || subtype == "success" {
                message
            } else if message.is_empty() {
                subtype.to_owned()
            } else {
                format!("{subtype}: {message}")
            };
            let detail = sanitize_line(&default_redactor(), &text, MAX_SUMMARY_CHARS * 2);
            SessionEvent::TurnFailed {
                turn,
                code: "turn_failed",
                detail: Some(detail).filter(|d| !d.is_empty()),
                usage,
            }
        } else {
            SessionEvent::TurnCompleted { turn, usage }
        };
        vec![Out::Event(event)]
    }

    /// The usage of one turn. Tokens are per turn; the cost is per turn when the client
    /// says so, else the step in its running total.
    fn usage(&mut self, v: &Value) -> ThreadUsage {
        let n = |key: &str| v["usage"][key].as_u64().unwrap_or(0);
        let input = n("input_tokens").saturating_add(n("cache_creation_input_tokens"));
        let output = n("output_tokens");
        let total = v["total_cost_usd"].as_f64();
        let cost = v["model_usage_since_last_result"]
            .as_object()
            .map(|models| models.values().filter_map(|m| m["costUSD"].as_f64()).sum())
            .or_else(|| total.map(|t| t - self.total_cost))
            .filter(|c: &f64| c.is_finite() && *c >= 0.0);
        if let Some(total) = total {
            self.total_cost = total;
        }
        ThreadUsage {
            turns: 1,
            input_tokens: input,
            output_tokens: output,
            total_tokens: input.saturating_add(output),
            cost_usd: cost,
            runtime_seconds: v["duration_ms"].as_u64().unwrap_or(0) / 1000,
        }
    }

    /// The answer to a pending request, or nothing when it is unknown, stale or of another turn.
    fn reply(&mut self, reply: &ApprovalReply) -> Option<Value> {
        if self.pending.get(&reply.request_id)?.turn != reply.turn {
            return None;
        }
        let pending = self.pending.remove(&reply.request_id)?;
        Some(if reply.approved {
            control_response(
                &reply.request_id,
                json!({"behavior": "allow", "updatedInput": pending.input}),
            )
        } else {
            deny(&reply.request_id, reply.reason.unwrap_or("denied"))
        })
    }

    /// Closes the conversation: the denials of every pending request.
    fn close(&mut self) -> Vec<Value> {
        self.closed = true;
        self.turn = None;
        self.pending
            .drain()
            .map(|(id, _)| deny(&id, "session_closed"))
            .collect()
    }

    /// The process ended. Reported only when nothing closed it on purpose.
    fn on_end(&mut self, code: Option<i32>, stderr: &str) -> Vec<SessionEvent> {
        if std::mem::replace(&mut self.closed, true) {
            return Vec::new();
        }
        self.pending.clear();
        let Some(turn) = self.turn.take() else {
            return vec![SessionEvent::SessionClosed {
                reason: (code != Some(0)).then_some("session_closed"),
            }];
        };
        let detail = sanitize_multiline(&default_redactor(), stderr.trim(), 2000);
        vec![
            SessionEvent::TurnFailed {
                turn,
                code: "session_closed",
                detail: Some(detail).filter(|d| !d.is_empty()),
                usage: None,
            },
            SessionEvent::SessionClosed {
                reason: Some("session_closed"),
            },
        ]
    }

    /// `path` relative to the working directory when it is inside it.
    fn relative(&self, path: &str) -> String {
        Path::new(path).strip_prefix(&self.workdir).map_or_else(
            |_| path.to_owned(),
            |rel| rel.to_string_lossy().replace('\\', "/"),
        )
    }
}

struct ClaudeSession {
    wire: Arc<Wire>,
    state: Arc<Mutex<State>>,
    interrupts: u64,
}

// The state lock is never held while writing to the client: a full pipe would otherwise
// stop the reader, which needs the lock, and so the client too.
impl InteractiveSession for ClaudeSession {
    fn send_turn(&mut self, turn: SessionTurn) -> Result<(), Failure> {
        {
            let mut state = lock(&self.state);
            if state.closed {
                return Err("session_closed");
            }
            if state.turn.is_some() {
                return Err("invalid_state");
            }
            state.turn = Some(turn.turn);
            state.interrupting = false;
        }
        let message = json!({"type": "user", "message": {"role": "user",
            "content": [{"type": "text", "text": turn.text}]}});
        self.wire.send(&message).inspect_err(|_| {
            lock(&self.state).turn = None;
        })
    }

    fn respond_approval(&mut self, reply: ApprovalReply) -> Result<(), Failure> {
        let answer = lock(&self.state).reply(&reply);
        answer.map_or(Ok(()), |answer| self.wire.send(&answer))
    }

    fn interrupt(&mut self) -> Result<(), Failure> {
        {
            let mut state = lock(&self.state);
            if state.closed {
                return Err("invalid_state");
            }
            // The turn just ended: its end is already on the way to the supervisor.
            if state.turn.is_none() {
                return Ok(());
            }
            state.interrupting = true;
        }
        self.interrupts += 1;
        self.wire.send(&json!({"type": "control_request",
            "request_id": format!("saio-interrupt-{}", self.interrupts),
            "request": {"subtype": "interrupt"}}))
    }

    fn shutdown(&mut self) {
        let denials = lock(&self.state).close();
        for denial in denials {
            let _ = self.wire.send(&denial);
        }
        self.wire.kill();
    }

    fn supports_mode_switch(&self, from: PermissionMode, to: PermissionMode) -> bool {
        claude_supports_mode_switch(from, to)
    }
}

/// Claude Code starts with the same tool list and settings file for `Ask` and `Auto`, while
/// `ThreadSupervisor` enforces `permission_mode` on every `can_use_tool` request. Transitions
/// involving `ReadOnly` change the allowed tool list and must restart the client process.
fn claude_supports_mode_switch(from: PermissionMode, to: PermissionMode) -> bool {
    matches!(
        (from, to),
        (PermissionMode::Ask, PermissionMode::Auto) | (PermissionMode::Auto, PermissionMode::Ask)
    )
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        lock(&self.state).closed = true;
        self.wire.kill();
    }
}

fn control_response(id: &str, response: Value) -> Value {
    json!({"type": "control_response",
        "response": {"subtype": "success", "request_id": id, "response": response}})
}

fn deny(id: &str, reason: &str) -> Value {
    control_response(
        id,
        json!({"behavior": "deny", "message": format!("Denied by SAIO ({reason}).")}),
    )
}

/// The content blocks of a message of one type.
fn blocks<'a>(v: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |b| b["type"] == kind)
}

fn edit_path(input: &Value) -> Option<&str> {
    input["file_path"]
        .as_str()
        .or_else(|| input["notebook_path"].as_str())
}

/// What a permission request asks to do, for SAIO's gate.
fn action(tool: &str, input: &Value) -> ThreadApprovalAction {
    let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
    match tool {
        _ if WRITE_TOOLS.contains(&tool) => ThreadApprovalAction::WriteFile {
            path: edit_path(input).unwrap_or_default().to_owned(),
        },
        "Bash" => ThreadApprovalAction::ExecCommand {
            command: text("command"),
        },
        // The whole authority is kept: the gate refuses user info or anything it cannot parse.
        "WebFetch" => ThreadApprovalAction::NetworkAccess {
            host: url_authority(&text("url")),
        },
        "WebSearch" => ThreadApprovalAction::NetworkAccess {
            host: "web-search".into(),
        },
        _ => ThreadApprovalAction::ToolCall {
            tool: tool.to_owned(),
            summary: summary(input),
        },
    }
}

pub(super) fn url_authority(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// A one-line summary of a tool's input: its command, path, pattern, URL or query.
fn summary(input: &Value) -> String {
    [
        "command",
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
        "query",
    ]
    .iter()
    .find_map(|key| input[*key].as_str())
    .and_then(|text| text.lines().next())
    .unwrap_or_default()
    .chars()
    .take(MAX_SUMMARY_CHARS)
    .collect()
}

/// A tool result is a string or a list of blocks with text.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `path` as seen from `dir`, both absolute: `..` up to what they share, then down.
fn relative_to(path: &Path, dir: &Path) -> String {
    let path: Vec<_> = path.components().collect();
    let dir: Vec<_> = dir.components().collect();
    let shared = path.iter().zip(&dir).take_while(|(a, b)| a == b).count();
    let mut rel = PathBuf::new();
    for _ in shared..dir.len() {
        rel.push("..");
    }
    rel.extend(&path[shared..]);
    rel.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        let mut state = State::new(
            PathBuf::from("/work"),
            "claude-code".into(),
            Some("2.1.332 (Claude Code)".into()),
            vec!["Read", "Grep", "Glob", "Edit", "Write", "Bash"],
        );
        state.closed = false;
        state
    }

    fn line(state: &mut State, text: &str) -> Vec<Out> {
        state.on_line(&serde_json::from_str(text).unwrap())
    }

    fn events(outs: Vec<Out>) -> Vec<SessionEvent> {
        outs.into_iter()
            .map(|out| match out {
                Out::Event(event) => event,
                other => panic!("expected an event, got {other:?}"),
            })
            .collect()
    }

    const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s-1","tools":["Bash","Edit","Glob","Grep","Read","Write"],"mcp_servers":[],"permissionMode":"default"}"#;

    fn controls(read: bool, write: bool, shell: bool, web: bool) -> Controls {
        Controls {
            read,
            write,
            shell,
            web,
            allow: vec!["Bash".into(), "WebFetch".into()],
            deny: vec!["Bash(git push)".into()],
            codex_off: Vec::new(),
        }
    }

    #[test]
    fn tools_follow_controls_and_read_only_mode() {
        let all = controls(true, true, true, true);
        assert_eq!(
            tools(&all, PermissionMode::Auto),
            [
                "Read",
                "Grep",
                "Glob",
                "Edit",
                "Write",
                "Bash",
                "WebFetch",
                "WebSearch"
            ]
        );
        assert_eq!(tools(&all, PermissionMode::ReadOnly), READ_TOOLS);
        assert!(
            tools(
                &controls(false, true, true, false),
                PermissionMode::ReadOnly
            )
            .is_empty()
        );
    }

    #[test]
    fn settings_allow_only_readers_and_ask_for_bash() {
        let all = controls(true, true, true, true);
        let tools = tools(&all, PermissionMode::Auto);
        let settings: Value =
            serde_json::from_str(&settings_json(&tools, &all.deny, false, false)).unwrap();
        assert_eq!(
            settings,
            json!({"permissions": {"allow": ["Read", "Grep", "Glob"],
                "deny": ["Bash(git push)"], "ask": ["Bash"]}})
        );
        let readers: Value =
            serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, false)).unwrap();
        assert_eq!(readers["permissions"]["ask"], json!([]));
        // With the operator's settings loaded, SAIO's file still sets the mode it checks for.
        let user: Value =
            serde_json::from_str(&settings_json(&READ_TOOLS, &[], true, false)).unwrap();
        assert_eq!(user["permissions"]["defaultMode"], "default");
    }

    #[test]
    fn the_settings_file_is_named_from_the_workdir() {
        let root = Path::new("/my project");
        let settings = root.join(".saio/sessions/th-1/claude-settings.json");
        let rel = |dir: &Path| relative_to(&settings, dir).replace('\\', "/");
        assert_eq!(
            rel(&root.join(".saio/worktrees/th-1/th-1")),
            "../../../sessions/th-1/claude-settings.json"
        );
        assert_eq!(rel(root), ".saio/sessions/th-1/claude-settings.json");
    }

    #[test]
    fn args_are_plain_and_one_per_flag() {
        let args = args(
            "claude-haiku-4-5",
            "C:/p/.saio/sessions/t1/claude-settings.json",
            "Read,Grep,Glob",
            false,
            None,
        );
        assert!(args.iter().all(|arg| agent::shim_safe(arg)));
        for flag in [
            "--restricted",
            "--include-partial-messages",
            "--no-session-persistence",
            "--setting-sources=",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ] {
            assert!(args.iter().any(|a| a == flag), "{flag}");
        }
        let at = args
            .iter()
            .position(|a| a == "--permission-prompt-tool")
            .unwrap();
        assert_eq!(args[at + 1], "stdio");
        // The operator's own configuration: their settings, MCP servers and commands load.
        let user = super::args("m", "s.json", "Read", true, None);
        assert!(user.iter().all(|arg| agent::shim_safe(arg)));
        assert!(user.iter().any(|a| a == "--setting-sources=user"));
        assert!(user.iter().any(|a| a == "--settings"));
        for gone in [
            "--restricted",
            "--setting-sources=",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ] {
            assert!(!user.iter().any(|a| a == gone), "{gone}");
        }
    }

    #[test]
    fn init_starts_once_and_rejects_other_tools() {
        let mut s = state();
        let first = events(line(&mut s, INIT));
        assert!(
            matches!(&first[..], [SessionEvent::Started { session_ref: Some(r) }]
            if r.session_id == "s-1" && r.provider == "claude-code" && !r.resumable
                && r.client_version.as_deref() == Some("2.1.332 (Claude Code)"))
        );
        assert!(line(&mut s, INIT).is_empty());

        for bad in [
            INIT.replace(r#""Write"]"#, r#""Write","WebFetch"]"#),
            INIT.replace(r#""mcp_servers":[]"#, r#""mcp_servers":[{"name":"x"}]"#),
            INIT.replace(r#""default""#, r#""bypassPermissions""#),
        ] {
            let mut s = state();
            let outs = line(&mut s, &bad);
            assert!(
                matches!(
                    &outs[..],
                    [
                        Out::Event(SessionEvent::SessionClosed {
                            reason: Some("client_mismatch")
                        }),
                        Out::Stop
                    ]
                ),
                "{bad}"
            );
            assert!(s.on_end(Some(1), "").is_empty());
        }
        // With the operator's configuration, their MCP servers and tools are expected.
        let mut s = state();
        s.user_config = true;
        let mcp = INIT
            .replace(r#""mcp_servers":[]"#, r#""mcp_servers":[{"name":"x"}]"#)
            .replace(r#""Write"]"#, r#""Write","mcp__x__y"]"#);
        assert!(matches!(
            &events(line(&mut s, &mcp))[..],
            [SessionEvent::Started { .. }]
        ));
    }

    #[test]
    fn the_memory_server_and_tools_are_accepted_and_nothing_else_is() {
        let with = |servers: &str, extra: &str| {
            INIT.replace(
                r#""mcp_servers":[]"#,
                &format!(r#""mcp_servers":{servers}"#),
            )
            .replace(r#""Write"]"#, &format!(r#""Write"{extra}]"#))
        };
        let memory = with(
            r#"[{"name":"saio_memory","status":"connected"}]"#,
            r#","mcp__saio_memory__memory_list","mcp__saio_memory__memory_write""#,
        );
        let started = |init: &str, on: bool| {
            let mut s = state();
            s.memory = on;
            matches!(
                &line(&mut s, init)[..],
                [Out::Event(SessionEvent::Started { .. })]
            )
        };
        assert!(started(&memory, true));
        // Off, the same start-up is refused.
        assert!(!started(&memory, false));
        // On, any other server or tool is still refused.
        let other_server = with(r#"[{"name":"saio_memory"},{"name":"x"}]"#, "");
        let other_tool = with(r#"[{"name":"saio_memory"}]"#, r#","mcp__x__memory_list""#);
        let other_memory_tool = with(
            r#"[{"name":"saio_memory"}]"#,
            r#","mcp__saio_memory__shell""#,
        );
        for bad in [other_server, other_tool, other_memory_tool] {
            assert!(!started(&bad, true), "{bad}");
        }
    }

    #[test]
    fn memory_adds_its_configuration_and_permissions_only_when_on() {
        let plain = args("m", "s.json", "Read", false, None);
        assert!(!plain.iter().any(|a| a == "--mcp-config"));
        let on = args("m", "s.json", "Read", false, Some("../mcp.json"));
        assert!(on.iter().all(|arg| agent::shim_safe(arg)));
        let at = on.iter().position(|a| a == "--mcp-config").unwrap();
        assert_eq!(on[at + 1], "../mcp.json");
        // The option takes several values, so a flag follows it, and the others stay as they were.
        assert!(on[at + 2].starts_with("--"));
        assert!(on.iter().any(|a| a == "--strict-mcp-config"));
        let mut without = on.clone();
        without.drain(at..at + 2);
        assert_eq!(without, plain);

        let off: Value =
            serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, false)).unwrap();
        let allowed: Value =
            serde_json::from_str(&settings_json(&READ_TOOLS, &[], false, true)).unwrap();
        let allow = |v: &Value| -> Vec<String> {
            v["permissions"]["allow"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(allow(&off), ["Read", "Grep", "Glob"]);
        let mut expected: Vec<String> = ["Read", "Grep", "Glob"].map(String::from).into();
        expected.extend(crate::memory::claude_tools());
        assert_eq!(allow(&allowed), expected);
    }
    #[test]
    fn streams_text_reasoning_tools_and_files() {
        let mut s = state();
        // Nothing is reported outside a turn.
        assert!(line(&mut s, r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"x"}}}"#).is_empty());
        s.turn = Some(3);
        let got = events(line(
            &mut s,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}}"#,
        ));
        assert!(matches!(&got[..], [SessionEvent::TextDelta { turn: 3, text }] if text == "Hi"));
        let got = events(line(
            &mut s,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}}"#,
        ));
        assert!(
            matches!(&got[..], [SessionEvent::ReasoningDelta { turn: 3, text }] if text == "hm")
        );
        // Full text blocks were streamed already.
        assert!(
            line(
                &mut s,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#
            )
            .is_empty()
        );

        let got = events(line(
            &mut s,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"/work/src/a.txt","content":"hi"}}]}}"#,
        ));
        assert!(
            matches!(&got[..], [SessionEvent::ToolStarted { turn: 3, call_id, name, summary, input }]
            if call_id == "t1" && name == "Write" && summary == "/work/src/a.txt"
                && serde_json::from_str::<Value>(input).unwrap()
                    == json!({"file_path": "/work/src/a.txt", "content": "hi"}))
        );
        let got = events(line(
            &mut s,
            r#"{"type":"user","message":{"content":[{"tool_use_id":"t1","type":"tool_result","content":"File created"}]},"tool_use_result":{"type":"create","filePath":"/work/src/a.txt"}}"#,
        ));
        assert!(matches!(&got[..], [
            SessionEvent::ToolUpdated { turn: 3, call_id, output: Some(out), state: ToolItemState::Done },
            SessionEvent::FileChanged { turn: 3, path, kind: FileChangeKind::Created, diff: None },
        ] if call_id == "t1" && out == "File created" && path == "src/a.txt"));

        // An edit outside the workdir keeps its path; a failed one changes nothing.
        line(
            &mut s,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"/elsewhere/b.rs"}}]}}"#,
        );
        let got = events(line(
            &mut s,
            r#"{"type":"user","message":{"content":[{"tool_use_id":"t2","type":"tool_result","content":"ok"}]},"tool_use_result":{"filePath":"/elsewhere/b.rs"}}"#,
        ));
        assert!(
            matches!(&got[1], SessionEvent::FileChanged { path, kind: FileChangeKind::Modified, .. }
            if path == "/elsewhere/b.rs")
        );
        line(
            &mut s,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"/work/c.rs"}}]}}"#,
        );
        let got = events(line(
            &mut s,
            r#"{"type":"user","message":{"content":[{"tool_use_id":"t3","type":"tool_result","is_error":true,"content":[{"type":"text","text":"no"},{"type":"text","text":"match"}]}]},"tool_use_result":"Error"}"#,
        ));
        assert!(
            matches!(&got[..], [SessionEvent::ToolUpdated { output: Some(out), state: ToolItemState::Failed, .. }]
            if out == "no\nmatch")
        );

        // Lines SAIO does not use.
        for other in [
            r#"{"type":"rate_limit_event"}"#,
            r#"{"type":"system","subtype":"status"}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"saio-interrupt-1"}}"#,
        ] {
            assert!(line(&mut s, other).is_empty());
        }
    }

    #[test]
    fn approvals_map_actions_and_answer_once() {
        let mut s = state();
        let ask = |tool: &str, input: &str| {
            format!(
                r#"{{"type":"control_request","request_id":"r-{tool}","request":{{"subtype":"can_use_tool","tool_name":"{tool}","input":{input},"description":"d"}}}}"#
            )
        };
        // Outside a turn the client is told no at once.
        let outs = line(&mut s, &ask("Bash", r#"{"command":"ls"}"#));
        assert!(
            matches!(&outs[..], [Out::Reply(r)] if r["response"]["response"]["behavior"] == "deny")
        );

        s.turn = Some(2);
        let cases = [
            (
                "Write",
                r#"{"file_path":"/work/a"}"#,
                ThreadApprovalAction::WriteFile {
                    path: "/work/a".into(),
                },
            ),
            (
                "NotebookEdit",
                r#"{"notebook_path":"/work/n.ipynb"}"#,
                ThreadApprovalAction::WriteFile {
                    path: "/work/n.ipynb".into(),
                },
            ),
            (
                "Bash",
                r#"{"command":"cargo test"}"#,
                ThreadApprovalAction::ExecCommand {
                    command: "cargo test".into(),
                },
            ),
            (
                "WebFetch",
                r#"{"url":"https://u@docs.rs:443/x?y"}"#,
                ThreadApprovalAction::NetworkAccess {
                    host: "u@docs.rs:443".into(),
                },
            ),
            (
                "WebSearch",
                r#"{"query":"q"}"#,
                ThreadApprovalAction::NetworkAccess {
                    host: "web-search".into(),
                },
            ),
            (
                "Task",
                r#"{"prompt":"p","path":"x"}"#,
                ThreadApprovalAction::ToolCall {
                    tool: "Task".into(),
                    summary: "x".into(),
                },
            ),
        ];
        for (tool, input, want) in cases {
            let got = events(line(&mut s, &ask(tool, input)));
            assert!(
                matches!(&got[..], [SessionEvent::ApprovalRequested { turn: 2, request_id, action, description }]
                if *request_id == format!("r-{tool}") && *action == want && description == "d"),
                "{tool}"
            );
        }

        let reply = |id: &str, turn, approved| ApprovalReply {
            request_id: id.into(),
            turn,
            approved,
            reason: Some("policy_denied"),
        };
        assert!(s.reply(&reply("r-unknown", 2, true)).is_none());
        assert!(s.reply(&reply("r-Write", 1, true)).is_none(), "wrong turn");
        let allow = s.reply(&reply("r-Write", 2, true)).unwrap();
        assert_eq!(allow["response"]["request_id"], "r-Write");
        assert_eq!(
            allow["response"]["response"],
            json!({"behavior": "allow", "updatedInput": {"file_path": "/work/a"}})
        );
        assert!(
            s.reply(&reply("r-Write", 2, true)).is_none(),
            "answered once"
        );
        let no = s.reply(&reply("r-Bash", 2, false)).unwrap();
        assert_eq!(no["response"]["response"]["behavior"], "deny");
        assert!(
            no["response"]["response"]["message"]
                .as_str()
                .unwrap()
                .contains("policy_denied")
        );
        assert!(
            no["response"]["response"]
                .get("updatedPermissions")
                .is_none()
        );

        // The client withdrew one; shutdown denies the rest and silences the end.
        line(
            &mut s,
            r#"{"type":"control_cancel_request","request_id":"r-Task"}"#,
        );
        let mut denied: Vec<String> = s
            .close()
            .iter()
            .map(|d| d["response"]["request_id"].as_str().unwrap().to_owned())
            .collect();
        denied.sort();
        assert_eq!(denied, ["r-NotebookEdit", "r-WebFetch", "r-WebSearch"]);
        assert!(s.close().is_empty());
        assert!(s.on_end(Some(1), "boom").is_empty());

        // Other control requests are refused so the client does not wait.
        let outs = line(
            &mut state(),
            r#"{"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback"}}"#,
        );
        assert!(matches!(&outs[..], [Out::Reply(r)] if r["response"]["subtype"] == "error"));
    }

    #[test]
    fn results_carry_per_turn_usage_and_outcome() {
        let mut s = state();
        s.turn = Some(1);
        let got = events(line(
            &mut s,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":13402,"total_cost_usd":0.0339,"usage":{"input_tokens":18,"cache_creation_input_tokens":15000,"cache_read_input_tokens":14378,"output_tokens":493}}"#,
        ));
        let [
            SessionEvent::TurnCompleted {
                turn: 1,
                usage: Some(u),
            },
        ] = &got[..]
        else {
            panic!("{got:?}");
        };
        assert_eq!(
            (
                u.turns,
                u.input_tokens,
                u.output_tokens,
                u.total_tokens,
                u.runtime_seconds
            ),
            (1, 15018, 493, 15511, 13)
        );
        assert!((u.cost_usd.unwrap() - 0.0339).abs() < 1e-9);
        assert!(s.turn.is_none());

        // Interrupted: per-turn cost from the client, the next turn works.
        s.turn = Some(2);
        s.interrupting = true;
        let got = events(line(
            &mut s,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":4060,"total_cost_usd":0.04,"usage":{"input_tokens":10,"output_tokens":838},"model_usage_since_last_result":{"m":{"costUSD":0.00605}}}"#,
        ));
        assert!(
            matches!(&got[..], [SessionEvent::TurnInterrupted { turn: 2, usage: Some(u) }]
            if (u.cost_usd.unwrap() - 0.00605).abs() < 1e-9 && u.total_tokens == 848)
        );
        assert!(!s.interrupting);

        // Failed: the cost is the step in the running total.
        s.turn = Some(3);
        let got = events(line(
            &mut s,
            r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"total_cost_usd":0.05,"errors":["over budget"],"usage":{}}"#,
        ));
        assert!(
            matches!(&got[..], [SessionEvent::TurnFailed { turn: 3, code: "turn_failed", detail: Some(d), usage: Some(u) }]
            if d == "error_max_budget_usd: over budget" && (u.cost_usd.unwrap() - 0.01).abs() < 1e-9)
        );

        // A result outside a turn is ignored.
        assert!(line(&mut s, r#"{"type":"result","subtype":"success"}"#).is_empty());
    }

    #[test]
    fn a_success_subtype_does_not_hide_a_client_error() {
        for (errors, result, expected) in [
            (json!([]), json!("Not logged in"), Some("Not logged in")),
            (
                json!(["request failed"]),
                json!("fallback"),
                Some("request failed"),
            ),
            (json!([]), Value::Null, None),
        ] {
            let mut s = state();
            s.turn = Some(1);
            let got = events(s.on_line(&json!({
                "type": "result", "subtype": "success", "is_error": true,
                "errors": errors, "result": result,
            })));
            assert!(
                matches!(&got[..], [SessionEvent::TurnFailed {
                turn: 1, code: "turn_failed", detail, usage: Some(_),
            }] if detail.as_deref() == expected),
                "{got:?}"
            );
            assert!(s.turn.is_none());
        }
    }

    #[test]
    fn result_error_details_are_sanitized_redacted_and_bounded() {
        let mut s = state();
        s.turn = Some(1);
        let got = events(s.on_line(&json!({
            "type": "result", "subtype": "success", "is_error": true,
            "result": format!("\u{1b}[31mFailure\u{1b}[0m password=qa-canary-value {}", "x".repeat(MAX_SUMMARY_CHARS * 3)),
        })));
        let [
            SessionEvent::TurnFailed {
                detail: Some(detail),
                ..
            },
        ] = &got[..]
        else {
            panic!("{got:?}");
        };
        assert!(detail.starts_with("Failure password=[redacted] "));
        assert!(!detail.contains("qa-canary-value"));
        assert!(!detail.contains('\u{1b}'));
        assert_eq!(detail.chars().count(), MAX_SUMMARY_CHARS * 2);
    }

    #[test]
    fn end_of_process_fails_the_active_turn() {
        let mut s = state();
        s.turn = Some(4);
        let got = s.on_end(None, "  fatal: crashed\n");
        assert!(matches!(&got[..], [
            SessionEvent::TurnFailed { turn: 4, code: "session_closed", detail: Some(d), usage: None },
            SessionEvent::SessionClosed { reason: Some("session_closed") },
        ] if d == "fatal: crashed"));
        assert!(s.on_end(None, "").is_empty(), "reported once");

        let mut idle = state();
        assert!(matches!(
            &idle.on_end(Some(0), "")[..],
            [SessionEvent::SessionClosed { reason: None }]
        ));
        let mut crashed = state();
        assert!(matches!(
            &crashed.on_end(Some(3), "")[..],
            [SessionEvent::SessionClosed {
                reason: Some("session_closed")
            }]
        ));
        // Before the handshake nothing is reported: `open` returns the error.
        let mut fresh = state();
        fresh.closed = true;
        assert!(fresh.on_end(Some(1), "").is_empty());
    }

    #[test]
    fn url_authority_keeps_what_the_gate_must_judge() {
        assert_eq!(url_authority("https://docs.rs/x"), "docs.rs");
        assert_eq!(url_authority("http://[::1]:8080?q"), "[::1]:8080");
        assert_eq!(url_authority("docs.rs#a"), "docs.rs");
    }

    #[test]
    fn supports_mode_switch_only_allows_ask_and_auto_transitions() {
        let all = controls(true, true, true, true);
        assert_eq!(
            tools(&all, PermissionMode::Ask),
            tools(&all, PermissionMode::Auto)
        );
        assert_ne!(
            tools(&all, PermissionMode::ReadOnly),
            tools(&all, PermissionMode::Ask)
        );

        assert!(claude_supports_mode_switch(
            PermissionMode::Ask,
            PermissionMode::Auto
        ));
        assert!(claude_supports_mode_switch(
            PermissionMode::Auto,
            PermissionMode::Ask
        ));
        for (from, to) in [
            (PermissionMode::ReadOnly, PermissionMode::Ask),
            (PermissionMode::ReadOnly, PermissionMode::Auto),
            (PermissionMode::Ask, PermissionMode::ReadOnly),
            (PermissionMode::Auto, PermissionMode::ReadOnly),
            (PermissionMode::ReadOnly, PermissionMode::ReadOnly),
            (PermissionMode::Ask, PermissionMode::Ask),
            (PermissionMode::Auto, PermissionMode::Auto),
        ] {
            assert!(
                !claude_supports_mode_switch(from, to),
                "unexpected mode switch allowed: {from:?} -> {to:?}"
            );
        }
    }
}
