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
    let mcp_doc = mcp_config_json(
        launch.memory.as_ref(),
        launch.config_mcp.as_ref(),
        launch.subagents.as_ref(),
    );
    // Relative to the workdir, so a project path with a space still passes a shim.
    let relative = |path: &Path| relative_to(path, &config.workdir).replace('\\', "/");
    let args = args(
        model,
        config.effort.claude_value(),
        &relative(&settings),
        &tools.join(","),
        user_config,
        mcp_doc.as_ref().map(|_| relative(&mcp)).as_deref(),
    );
    // A shim goes through `cmd.exe`: only plain arguments, or nothing runs.
    if launch.shim && !args.iter().all(|arg| agent::shim_safe(arg)) {
        return Err("client_unsafe");
    }
    std::fs::create_dir_all(&launch.files)
        .and_then(|()| {
            let json = settings_json(
                &tools,
                &controls.deny,
                user_config,
                launch.memory.is_some(),
                launch.config_mcp.is_some(),
                launch.subagents.is_some(),
            );
            crate::project::replace_file(&settings, json.as_bytes())
        })
        .and_then(|()| {
            mcp_doc.as_deref().map_or(Ok(()), |doc| {
                crate::project::replace_file(&mcp, doc.as_bytes())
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
    state.config_mcp = launch.config_mcp.is_some();
    state.subagents = launch.subagents.is_some();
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

/// The Claude Code tools for what the controls allow. Read-only and Plan modes keep the readers only.
fn tools(controls: &Controls, mode: PermissionMode) -> Vec<&'static str> {
    let mut tools = Vec::new();
    if controls.read {
        tools.extend(READ_TOOLS);
    }
    if mode.is_read_only() {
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

/// Combines `saio_memory`, `saio_config` and `saio_subagents` into one `--mcp-config` JSON document.
fn mcp_config_json(
    memory: Option<&crate::memory::Server>,
    config_mcp: Option<&crate::config_mcp::Server>,
    subagents: Option<&crate::subagents::Server>,
) -> Option<String> {
    let mut servers = serde_json::Map::new();
    if let Some(server) = memory
        && let Ok(doc) = serde_json::from_str::<Value>(&server.claude_config())
        && let Some(entry) = doc["mcpServers"].get(crate::memory::SERVER)
    {
        servers.insert(crate::memory::SERVER.to_owned(), entry.clone());
    }
    if let Some(server) = config_mcp {
        servers.insert(crate::config_mcp::SERVER.to_owned(), server.claude_entry());
    }
    if let Some(server) = subagents {
        servers.insert(crate::subagents::SERVER.to_owned(), server.claude_entry());
    }
    (!servers.is_empty()).then(|| json!({"mcpServers": servers}).to_string())
}

/// Whether `mcp_servers` in Claude Code's init message contains only the servers SAIO configured.
fn claude_servers_ok(servers: &Value, memory: bool, config_mcp: bool, subagents: bool) -> bool {
    servers.as_array().is_some_and(|list| {
        list.iter().all(|s| {
            (memory && s["name"] == crate::memory::SERVER)
                || (config_mcp && s["name"] == crate::config_mcp::SERVER)
                || (subagents && s["name"] == crate::subagents::SERVER)
        })
    })
}

/// The settings file. Only the readers are allowed outright: everything else reaches
/// `can_use_tool`, also in Auto mode, so SAIO's gate decides. No `defaultMode`, unless the
/// operator's own settings are loaded: then SAIO's file sets the mode it checks for. The
/// built-in MCP tools are allowed too when their respective servers are active.
fn settings_json(
    tools: &[&str],
    deny: &[String],
    user_config: bool,
    memory: bool,
    config_mcp: bool,
    subagents: bool,
) -> String {
    let mut allow: Vec<String> = tools
        .iter()
        .filter(|t| READ_TOOLS.contains(t))
        .map(|t| (*t).to_owned())
        .collect();
    if memory {
        allow.extend(crate::memory::claude_tools());
    }
    if config_mcp {
        allow.extend(crate::config_mcp::claude_tools());
    }
    if subagents {
        allow.extend(crate::subagents::claude_tools());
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
    effort: Option<&str>,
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
    if let Some(effort) = effort {
        args.extend(["--effort", effort]);
    }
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
    /// The SAIO configuration MCP server and tools are expected.
    config_mcp: bool,
    /// The SAIO subagents MCP server and tools are expected.
    subagents: bool,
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
            config_mcp: false,
            subagents: false,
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
                        || (self.config_mcp && crate::config_mcp::is_claude_tool(t))
                        || (self.subagents && crate::subagents::is_claude_tool(t))
                        || (self.user_config && t.starts_with("mcp__"))
                })
            })
        });
        let mcp_ok = self.user_config
            || claude_servers_ok(
                &v["mcp_servers"],
                self.memory,
                self.config_mcp,
                self.subagents,
            );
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
        // Built-in SAIO MCP tools are allowed by SAIO's settings file, but if user config or a
        // client build still sends `can_use_tool` for one of them, allow it directly (matching
        // Codex and Antigravity).
        if (self.memory && crate::memory::is_claude_tool(tool))
            || (self.config_mcp && crate::config_mcp::is_claude_tool(tool))
            || (self.subagents && crate::subagents::is_claude_tool(tool))
        {
            return vec![Out::Reply(control_response(
                id,
                json!({"behavior": "allow", "updatedInput": input}),
            ))];
        }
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
/// involving `ReadOnly` or `Plan` change the allowed tool list and must restart the client process.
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
mod tests;
