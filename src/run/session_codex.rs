//! Codex app-server interactive session adapter: one `codex app-server` process per
//! thread, spoken to in JSON-RPC over its standard streams. The thread runs with the approval
//! policy `untrusted`, so every command and file change comes back as an approval request and
//! the supervisor's gate decides each one, in every permission mode.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Failure;
use super::agent::{self, Client, Controls};
use super::session::{
    ApprovalReply, InteractiveSession, SessionEvent, SessionOpen, SessionTurn, default_redactor,
    sanitize_multiline,
};
use super::session_wire::{self, Launch, Wire};
use crate::model::{
    FileChangeKind, PermissionMode, ThreadApprovalAction, ThreadSessionRef, ThreadUsage,
    ToolItemState,
};

/// How long each handshake request may take.
const HANDSHAKE: Duration = Duration::from_secs(20);
/// The most of the client's closing error output a failed turn shows.
const DETAIL_CHARS: usize = 2000;
/// Thread items shown as tool calls.
const TOOL_ITEMS: [&str; 5] = [
    "commandExecution",
    "fileChange",
    "mcpToolCall",
    "webSearch",
    "dynamicToolCall",
];

/// Starts `codex app-server` and opens an ephemeral thread on it.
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
    // Every command and file change comes back as an approval request (`untrusted`), so outside
    // Auto a person sees each one: SAIO's gate applies the denied commands and paths as far as
    // text allows, and the operator catches the rest. Auto has no one to catch a disguised
    // command or a read of a denied path, so it keeps the client's refusal of both.
    let mut policy = config.policy.clone();
    if config.permission_mode != PermissionMode::Auto {
        policy.denied_commands.clear();
        policy.denied_paths.clear();
    }
    let controls = agent::controls(Client::Codex, &config.profile, &policy)
        .map_err(|_| "permission_not_enforceable")?;
    let mut args = vec![OsString::from("app-server")];
    for feature in agent::codex_off(&config.policy) {
        args.extend([OsString::from("--disable"), feature.into()]);
    }
    if launch.shim
        && !args
            .iter()
            .all(|a| a.to_str().is_some_and(agent::shim_safe))
    {
        return Err("client_unsafe");
    }
    // The client exits at once when its home folder is missing.
    if let Some((_, home)) = launch
        .env
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("CODEX_HOME"))
    {
        std::fs::create_dir_all(home).map_err(|_| "client_missing")?;
    }

    let (wire, output) = session_wire::spawn(&launch.program, &args, &config.workdir, &launch.env)?;
    let state = Arc::new(Mutex::new(State::new(&config.workdir)));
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
    let session = CodexSession { wire, state };
    // ponytail: the handshake blocks the supervisor thread for up to twice `HANDSHAKE`; move it
    // to a worker if a slow client start ever stalls other threads.
    let thread_id = session
        .handshake(&replies, &config, model, &controls)
        .ok_or("session_closed")?;
    {
        let mut state = lock(&session.state);
        state.thread_id = thread_id.clone();
        state.quiet = false;
    }
    let _ = events.send(SessionEvent::Started {
        session_ref: Some(ThreadSessionRef {
            provider: config.profile.model_policy.provider.clone(),
            session_id: thread_id,
            client_version: launch.version,
            resumable: false,
        }),
    });
    Ok(Box::new(session))
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

struct CodexSession {
    wire: Arc<Wire>,
    state: Arc<Mutex<State>>,
}

impl CodexSession {
    /// `initialize`, `initialized`, then `thread/start`: the new thread's id.
    fn handshake(
        &self,
        replies: &Receiver<Value>,
        config: &SessionOpen,
        model: &str,
        controls: &Controls,
    ) -> Option<String> {
        self.call(
            replies,
            "initialize",
            json!({"clientInfo": {"name": "saio", "version": env!("CARGO_PKG_VERSION")}}),
        )?;
        self.wire.send(&json!({"method": "initialized"})).ok()?;
        let read_only = config.permission_mode == PermissionMode::ReadOnly || !controls.write;
        let mut params = json!({
            "cwd": config.workdir.to_string_lossy(),
            "sandbox": if read_only { "read-only" } else { "workspace-write" },
            "approvalPolicy": "untrusted",
            // Every request to this client's person, never its own reviewer agent, whatever the
            // operator's Codex config says.
            "approvalsReviewer": "user",
            "ephemeral": true,
            "config": {
                // A web search asks no one, so it is only on when nothing needs asking.
                "web_search": if controls.web && config.permission_mode == PermissionMode::Auto { "live" } else { "disabled" },
                "sandbox_workspace_write": {
                    "writable_roots": config.profile.permissions.writable_roots,
                    "network_access": controls.web,
                    "exclude_slash_tmp": true,
                    "exclude_tmpdir_env_var": true,
                },
            },
        });
        if model != "default" {
            params["model"] = json!(model);
        }
        let started = self.call(replies, "thread/start", params)?;
        started["thread"]["id"]
            .as_str()
            .filter(|id| agent::safe_session(id))
            .map(str::to_owned)
    }

    /// Sends a request and waits for its result.
    fn call(&self, replies: &Receiver<Value>, method: &str, params: Value) -> Option<Value> {
        let (id, message) = lock(&self.state).request(method, params);
        self.wire.send(&message).ok()?;
        let until = Instant::now() + HANDSHAKE;
        loop {
            let reply = replies
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .ok()?;
            if reply["id"] == id {
                return reply.get("result").cloned();
            }
        }
    }
}

impl InteractiveSession for CodexSession {
    fn send_turn(&mut self, turn: SessionTurn) -> Result<(), Failure> {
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
        let message = lock(&self.state).interrupt()?;
        message.map_or(Ok(()), |m| self.wire.send(&m))
    }

    fn shutdown(&mut self) {
        let declines = lock(&self.state).shutdown();
        for decline in declines {
            let _ = self.wire.send(&decline);
        }
        self.wire.kill();
    }
}

impl Drop for CodexSession {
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
}

#[derive(Default)]
struct Turn {
    number: u32,
    /// The client's id for the turn, once it says it.
    native: Option<String>,
    /// The `turn/start` request whose response names the turn.
    request: Option<u64>,
    /// Interrupt as soon as the turn's id is known.
    interrupt: bool,
    usage: ThreadUsage,
    /// Minted approval request id to the client's own request id (a number or a string).
    pending: HashMap<String, Value>,
    /// The changes of each file change item, which its approval request does not repeat.
    changes: HashMap<String, Vec<Value>>,
}

/// The session's protocol state, shared by the reader and the session's methods.
struct State {
    /// The workdir with forward slashes, to show changed paths relative to it.
    workdir: String,
    thread_id: String,
    next_id: u64,
    approvals: u64,
    turn: Option<Turn>,
    /// The thread's cumulative input and output tokens, as last reported.
    total: (u64, u64),
    /// Nothing is said when the client ends: not open yet, or shut down.
    quiet: bool,
}

impl State {
    fn new(workdir: &Path) -> Self {
        let slashed = workdir.to_string_lossy().replace('\\', "/");
        let slashed = slashed.strip_prefix("//?/").unwrap_or(&slashed);
        Self {
            workdir: slashed.trim_end_matches('/').to_owned(),
            thread_id: String::new(),
            next_id: 1,
            approvals: 0,
            turn: None,
            total: (0, 0),
            quiet: true,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> (u64, Value) {
        let id = self.next_id;
        self.next_id += 1;
        (id, json!({"id": id, "method": method, "params": params}))
    }

    fn start_turn(&mut self, turn: &SessionTurn) -> Result<Value, Failure> {
        if self.turn.is_some() {
            return Err("invalid_state");
        }
        let params = json!({
            "threadId": self.thread_id,
            "input": [{"type": "text", "text": turn.text}],
            "approvalPolicy": "untrusted",
            "approvalsReviewer": "user",
        });
        let (id, message) = self.request("turn/start", params);
        self.turn = Some(Turn {
            number: turn.turn,
            request: Some(id),
            ..Turn::default()
        });
        Ok(message)
    }

    /// The reply to a pending approval, or `None` when it is unknown or of another turn.
    fn respond(&mut self, reply: &ApprovalReply) -> Option<Value> {
        let turn = self.turn.as_mut().filter(|t| t.number == reply.turn)?;
        let id = turn.pending.remove(&reply.request_id)?;
        Some(decision(&id, reply.approved))
    }

    /// The `turn/interrupt` request, or `None` while the turn's id is not known yet.
    fn interrupt(&mut self) -> Result<Option<Value>, Failure> {
        // No turn: it just ended, and its end is already on the way to the supervisor.
        let Some(turn) = self.turn.as_mut() else {
            return Ok(None);
        };
        let Some(native) = turn.native.clone() else {
            turn.interrupt = true;
            return Ok(None);
        };
        let params = json!({"threadId": self.thread_id, "turnId": native});
        Ok(Some(self.request("turn/interrupt", params).1))
    }

    /// Declines every pending approval and silences the end of the client.
    fn shutdown(&mut self) -> Vec<Value> {
        self.quiet = true;
        self.turn
            .as_mut()
            .map(|t| {
                t.pending
                    .drain()
                    .map(|(_, id)| decision(&id, false))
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
        let tail = tail.trim();
        let start = tail
            .char_indices()
            .rev()
            .nth(DETAIL_CHARS - 1)
            .map_or(0, |(at, _)| at);
        let detail = sanitize_multiline(&default_redactor(), &tail[start..], DETAIL_CHARS);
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
            (Some(method), None) => self.on_notification(method, params),
            (None, Some(_)) => self.on_response(message),
            (None, None) => Vec::new(),
        }
    }

    fn on_response(&mut self, response: &Value) -> Vec<Out> {
        let Some(turn) = self.turn.as_mut() else {
            return vec![Out::Response(response.clone())];
        };
        if turn.request.is_none() || response["id"].as_u64() != turn.request {
            return vec![Out::Response(response.clone())];
        }
        if let Some(error) = response.get("error") {
            let detail = error["message"].as_str().map(clean);
            return self.finish(|turn, usage| SessionEvent::TurnFailed {
                turn,
                code: "turn_failed",
                detail,
                usage,
            });
        }
        if turn.request.is_none() || response["id"].as_u64() != turn.request {
            return vec![Out::Response(response.clone())];
        }
        turn.request = None;
        if turn.native.is_none() {
            turn.native = response["result"]["turn"]["id"].as_str().map(str::to_owned);
        }
        self.interrupt_if_wanted()
    }

    fn interrupt_if_wanted(&mut self) -> Vec<Out> {
        let Some(turn) = self
            .turn
            .as_mut()
            .filter(|t| t.interrupt && t.native.is_some())
        else {
            return Vec::new();
        };
        turn.interrupt = false;
        self.interrupt()
            .ok()
            .flatten()
            .map(Out::Send)
            .into_iter()
            .collect()
    }

    /// Ends the active turn with `event`, declining whatever the client still waits on.
    fn finish(&mut self, event: impl FnOnce(u32, Option<ThreadUsage>) -> SessionEvent) -> Vec<Out> {
        let Some(turn) = self.turn.take() else {
            return Vec::new();
        };
        let mut outs: Vec<Out> = turn
            .pending
            .values()
            .map(|id| Out::Send(decision(id, false)))
            .collect();
        let usage = ThreadUsage {
            turns: 1,
            ..turn.usage
        };
        outs.push(Out::Emit(event(turn.number, Some(usage))));
        outs
    }

    fn on_notification(&mut self, method: &str, params: &Value) -> Vec<Out> {
        if method == "thread/tokenUsage/updated" {
            return self.on_usage(params);
        }
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        let turn_id = match method {
            "turn/started" | "turn/completed" => params["turn"]["id"].as_str(),
            _ => params["turnId"].as_str(),
        };
        let Some(turn_id) = turn_id else {
            return Vec::new();
        };
        if method == "turn/started" && turn.native.is_none() {
            turn.native = Some(turn_id.to_owned());
            return self.interrupt_if_wanted();
        }
        if turn.native.as_deref() != Some(turn_id) {
            return Vec::new();
        }
        let number = turn.number;
        let delta = || {
            params["delta"]
                .as_str()
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
        };
        match method {
            "item/agentMessage/delta" => delta()
                .map(|text| Out::Emit(SessionEvent::TextDelta { turn: number, text }))
                .into_iter()
                .collect(),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => delta()
                .map(|text| Out::Emit(SessionEvent::ReasoningDelta { turn: number, text }))
                .into_iter()
                .collect(),
            "item/started" => self.item_started(&params["item"]),
            "item/completed" => self.item_completed(&params["item"]),
            "turn/completed" => match params["turn"]["status"].as_str() {
                Some("completed") => {
                    self.finish(|turn, usage| SessionEvent::TurnCompleted { turn, usage })
                }
                Some("interrupted") => {
                    self.finish(|turn, usage| SessionEvent::TurnInterrupted { turn, usage })
                }
                _ => {
                    let detail = params["turn"]["error"]["message"].as_str().map(clean);
                    self.finish(|turn, usage| SessionEvent::TurnFailed {
                        turn,
                        code: "turn_failed",
                        detail,
                        usage,
                    })
                }
            },
            _ => Vec::new(),
        }
    }

    /// Usage from the thread's running total: `last` repeats around an interrupt.
    fn on_usage(&mut self, params: &Value) -> Vec<Out> {
        let total = &params["tokenUsage"]["total"];
        let (Some(input), Some(output)) = (
            total["inputTokens"].as_u64(),
            total["outputTokens"].as_u64(),
        ) else {
            return Vec::new();
        };
        let delta_in = input.saturating_sub(self.total.0);
        let delta_out = output.saturating_sub(self.total.1);
        self.total = (input.max(self.total.0), output.max(self.total.1));
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        if delta_in + delta_out == 0 {
            return Vec::new();
        }
        let usage = ThreadUsage {
            input_tokens: delta_in,
            output_tokens: delta_out,
            total_tokens: delta_in + delta_out,
            ..ThreadUsage::default()
        };
        turn.usage.input_tokens += delta_in;
        turn.usage.output_tokens += delta_out;
        turn.usage.total_tokens += delta_in + delta_out;
        vec![Out::Emit(SessionEvent::UsageUpdated {
            turn: turn.number,
            usage,
        })]
    }

    fn item_started(&mut self, item: &Value) -> Vec<Out> {
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        let (Some(id), Some(kind)) = (item["id"].as_str(), item["type"].as_str()) else {
            return Vec::new();
        };
        let (name, summary, input) = match kind {
            "commandExecution" => {
                let command = text("command");
                ("command", unwrap_command(&command), command)
            }
            "fileChange" => {
                let changes = item["changes"].as_array().cloned().unwrap_or_default();
                let paths = self.paths(&changes);
                if let Some(turn) = self.turn.as_mut() {
                    turn.changes.insert(id.to_owned(), changes);
                }
                ("apply_patch", paths.clone(), paths)
            }
            "mcpToolCall" => (
                "mcp",
                format!("{}/{}", text("server"), text("tool")),
                item["arguments"].to_string(),
            ),
            "webSearch" => ("web_search", text("query"), text("query")),
            "dynamicToolCall" => ("tool", text("tool"), item["arguments"].to_string()),
            _ => return Vec::new(),
        };
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        vec![Out::Emit(SessionEvent::ToolStarted {
            turn: turn.number,
            call_id: id.to_owned(),
            name: name.to_owned(),
            summary,
            input,
        })]
    }

    fn item_completed(&mut self, item: &Value) -> Vec<Out> {
        let (Some(id), Some(kind)) = (item["id"].as_str(), item["type"].as_str()) else {
            return Vec::new();
        };
        if !TOOL_ITEMS.contains(&kind) {
            return Vec::new();
        }
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        let number = turn.number;
        let cached = turn.changes.remove(id);
        let done = matches!(item["status"].as_str(), Some("completed") | None)
            && matches!(item["exitCode"].as_i64(), Some(0) | None)
            && item["success"].as_bool() != Some(false);
        let mut outs = vec![Out::Emit(SessionEvent::ToolUpdated {
            turn: number,
            call_id: id.to_owned(),
            output: item["aggregatedOutput"].as_str().map(str::to_owned),
            state: if done {
                ToolItemState::Done
            } else {
                ToolItemState::Failed
            },
        })];
        if kind == "fileChange" && done {
            let changes = item["changes"]
                .as_array()
                .cloned()
                .or(cached)
                .unwrap_or_default();
            outs.extend(changes.iter().map(|change| {
                Out::Emit(SessionEvent::FileChanged {
                    turn: number,
                    path: self.relative(change["path"].as_str().unwrap_or_default()),
                    kind: match change["kind"]["type"].as_str() {
                        Some("add") => FileChangeKind::Created,
                        Some("delete") => FileChangeKind::Deleted,
                        _ => FileChangeKind::Modified,
                    },
                    diff: change["diff"].as_str().map(str::to_owned),
                })
            }));
        }
        outs
    }

    fn on_request(&mut self, method: &str, id: Value, params: &Value) -> Vec<Out> {
        let result = match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                return self.on_approval(method, id, params);
            }
            "applyPatchApproval" | "execCommandApproval" => json!({"decision": "denied"}),
            "mcpServer/elicitation/request" => json!({"action": "decline"}),
            "item/tool/call" => json!({"contentItems": [], "success": false}),
            _ => {
                return vec![Out::Send(json!({
                    "id": id,
                    "error": {"code": -32601, "message": "unsupported"},
                }))];
            }
        };
        vec![Out::Send(json!({"id": id, "result": result}))]
    }

    fn on_approval(&mut self, method: &str, id: Value, params: &Value) -> Vec<Out> {
        let Some(turn) = self
            .turn
            .as_ref()
            .filter(|t| t.native.is_some() && t.native.as_deref() == params["turnId"].as_str())
        else {
            return vec![Out::Send(decision(&id, false))];
        };
        // Input to a running terminal (`writeStdin`) is text no rule can judge, so it is one opaque
        // tool call the operator (or the policy's escalation default) settles.
        let command_kind = params["kind"].as_str().unwrap_or("command");
        let (action, summary) = if method == "item/commandExecution/requestApproval"
            && command_kind != "command"
        {
            let input = params["command"].as_str().unwrap_or_default().to_owned();
            (
                ThreadApprovalAction::ToolCall {
                    tool: "codex:write_stdin".into(),
                    summary: input.clone(),
                },
                input,
            )
        } else if method == "item/commandExecution/requestApproval" {
            match params["networkApprovalContext"]["host"]
                .as_str()
                .filter(|host| !host.is_empty())
            {
                Some(host) => (
                    ThreadApprovalAction::NetworkAccess {
                        host: host.to_owned(),
                    },
                    format!("Network access to {host}"),
                ),
                None => {
                    let command = unwrap_command(params["command"].as_str().unwrap_or_default());
                    (
                        ThreadApprovalAction::ExecCommand {
                            command: command.clone(),
                        },
                        command,
                    )
                }
            }
        } else {
            let changes = params["itemId"]
                .as_str()
                .and_then(|item| turn.changes.get(item))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let grant_root = params["grantRoot"].as_str().filter(|root| !root.is_empty());
            let action = self.file_action(changes, grant_root);
            (action, self.paths(changes))
        };
        let description = params["reason"]
            .as_str()
            .filter(|reason| !reason.trim().is_empty())
            .map_or(summary, str::to_owned);
        self.approvals += 1;
        let request_id = format!("codex-{}", self.approvals);
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        turn.pending.insert(request_id.clone(), id);
        vec![Out::Emit(SessionEvent::ApprovalRequested {
            turn: turn.number,
            request_id,
            action,
            description,
        })]
    }

    /// A patch of one plain change is that change. Anything else is one opaque tool call.
    fn file_action(&self, changes: &[Value], grant_root: Option<&str>) -> ThreadApprovalAction {
        if let ([change], None) = (changes, grant_root) {
            let path = change["path"].as_str().unwrap_or_default().to_owned();
            match (
                change["kind"]["type"].as_str(),
                change["kind"]["move_path"].is_null(),
            ) {
                (Some("add" | "update"), true) => return ThreadApprovalAction::WriteFile { path },
                (Some("delete"), _) => return ThreadApprovalAction::DeleteFile { path },
                _ => {}
            }
        }
        // ponytail: one action per request, so a multi-file patch, a move or a root grant is
        // one tool call that asks, or in Auto follows the policy's escalation default; split it
        // per path if that gets noisy.
        let mut summary = self.paths(changes);
        if let Some(root) = grant_root {
            summary = format!("{summary} (writes under {root})");
        }
        ThreadApprovalAction::ToolCall {
            // Not a name an operator's custom tool can have, so no assigned tool lets it through.
            tool: "codex:apply_patch".into(),
            summary,
        }
    }

    fn paths(&self, changes: &[Value]) -> String {
        changes
            .iter()
            .map(|c| self.relative(c["path"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `path` relative to the workdir with forward slashes when it is inside, else as given.
    fn relative(&self, path: &str) -> String {
        let slashed = path.replace('\\', "/");
        let base = &self.workdir;
        match slashed.get(..base.len()) {
            Some(head)
                if !base.is_empty()
                    && head.eq_ignore_ascii_case(base)
                    && slashed[base.len()..].starts_with('/') =>
            {
                slashed[base.len() + 1..].to_owned()
            }
            _ => path.to_owned(),
        }
    }
}

fn decision(id: &Value, approved: bool) -> Value {
    let decision = if approved { "accept" } else { "decline" };
    json!({"id": id, "result": {"decision": decision}})
}

fn clean(text: &str) -> String {
    sanitize_multiline(&default_redactor(), text, DETAIL_CHARS)
}

/// The command inside the client's own shell wrapper, or `command` unchanged (which the gate
/// then denies as a shell wrapper).
fn unwrap_command(command: &str) -> String {
    inner_command(command.trim()).unwrap_or_else(|| command.to_owned())
}

/// `"<path>\pwsh.exe" -Command '<inner>'`, `powershell[.exe]` with `-Command`/`-c`, or
/// `bash`/`sh`/`zsh` with `-lc`/`-c`, followed by one quoted argument that spans the rest.
fn inner_command(command: &str) -> Option<String> {
    let (program, rest) = match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => command.split_once(char::is_whitespace)?,
    };
    let (flag, arg) = rest.trim_start().split_once(char::is_whitespace)?;
    let arg = arg.trim_start();
    let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let powershell = match (name.strip_suffix(".exe").unwrap_or(&name), flag) {
        ("pwsh" | "powershell", "-Command" | "-c") => true,
        ("bash" | "sh" | "zsh", "-lc" | "-c") => false,
        _ => return None,
    };
    let quote = arg.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let inner = arg.strip_prefix(quote)?.strip_suffix(quote)?;
    // PowerShell also reads typographic quotes as quotes.
    if powershell && inner.contains(|c| ('\u{2018}'..='\u{201E}').contains(&c)) {
        return None;
    }
    match (quote, powershell) {
        ('\'', true) => {
            // `''` is a quote; a lone one would end the argument.
            let mut out = String::with_capacity(inner.len());
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '\'' && chars.next() != Some('\'') {
                    return None;
                }
                out.push(c);
            }
            Some(out)
        }
        ('\'', false) => (!inner.contains('\'')).then(|| inner.to_owned()),
        (_, true) => (!inner.contains('"')).then(|| inner.to_owned()),
        (_, false) => (!inner.contains(['"', '\\'])).then(|| inner.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURN: &str = "turn-1";

    fn fresh() -> State {
        let mut state = State::new(Path::new(r"C:\work"));
        state.thread_id = "thread-1".into();
        state.quiet = false;
        state
    }

    /// A state with turn 3 started and named `TURN` by the client.
    fn in_turn() -> State {
        let mut state = fresh();
        let start = state
            .start_turn(&SessionTurn {
                turn: 3,
                text: "hi".into(),
                permission_mode: PermissionMode::Ask,
                model_override: None,
            })
            .unwrap();
        assert_eq!(start["method"], "turn/start");
        assert_eq!(start["params"]["threadId"], "thread-1");
        assert_eq!(start["params"]["input"][0]["text"], "hi");
        let outs = state.on_message(
            &json!({"id": start["id"], "result": {"turn": {"id": TURN, "status": "inProgress"}}}),
        );
        assert!(outs.is_empty());
        state
    }

    fn feed(state: &mut State, message: Value) -> Vec<Out> {
        state.on_message(&message)
    }

    fn note(method: &str, params: Value) -> Value {
        let mut params = params;
        params["threadId"] = json!("thread-1");
        params["turnId"] = json!(TURN);
        json!({"method": method, "params": params})
    }

    fn emitted(outs: Vec<Out>) -> Vec<SessionEvent> {
        outs.into_iter()
            .filter_map(|out| match out {
                Out::Emit(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    fn sent(outs: Vec<Out>) -> Vec<Value> {
        outs.into_iter()
            .filter_map(|out| match out {
                Out::Send(value) => Some(value),
                _ => None,
            })
            .collect()
    }

    fn approval(state: &mut State, message: Value) -> (String, ThreadApprovalAction, String) {
        match emitted(feed(state, message)).as_slice() {
            [
                SessionEvent::ApprovalRequested {
                    turn: 3,
                    request_id,
                    action,
                    description,
                },
            ] => (request_id.clone(), action.clone(), description.clone()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unwraps_only_the_exact_shell_wrapper_forms() {
        let cases = [
            (
                r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command 'git status'"#,
                "git status",
            ),
            (
                r#"powershell.exe -c 'Get-Content ''a b.txt'''"#,
                "Get-Content 'a b.txt'",
            ),
            (
                r#""C:\pwsh.exe" -Command "Get-Content -Raw 'C:\x.md'""#,
                r"Get-Content -Raw 'C:\x.md'",
            ),
            ("/bin/bash -lc 'ls -la'", "ls -la"),
            (r#"sh -c "echo hi""#, "echo hi"),
            ("zsh -c 'cargo test'", "cargo test"),
        ];
        for (wrapped, inner) in cases {
            assert_eq!(unwrap_command(wrapped), inner, "{wrapped}");
        }
        let unchanged = [
            "git status",
            "cmd /c 'git push'",
            "pwsh -NoProfile -Command 'git push'",
            "pwsh -Command 'git status' ; git push",
            "pwsh -Command 'a' 'b'",
            "pwsh -Command 'it's'",
            "pwsh -Command 'git status\u{2019}; git push; \u{2018}'",
            "bash -lc 'a'\\''b'",
            r#"bash -c "echo \"x\"""#,
            r#"bash -c "a\\b""#,
            "bash -c '",
            "fish -c 'ls'",
        ];
        for command in unchanged {
            assert_eq!(unwrap_command(command), command, "{command}");
        }
    }

    #[test]
    fn streams_a_turn_and_counts_usage_from_the_running_total() {
        let mut state = in_turn();
        let events = emitted(feed(
            &mut state,
            note(
                "item/agentMessage/delta",
                json!({"itemId": "m", "delta": "Hel"}),
            ),
        ));
        assert!(
            matches!(&events[..], [SessionEvent::TextDelta { turn: 3, text }] if text == "Hel")
        );
        let events = emitted(feed(
            &mut state,
            note(
                "item/reasoning/summaryTextDelta",
                json!({"itemId": "r", "delta": "hm"}),
            ),
        ));
        assert!(
            matches!(&events[..], [SessionEvent::ReasoningDelta { turn: 3, text }] if text == "hm")
        );
        // Another turn's notification is ignored.
        let mut other = note("item/agentMessage/delta", json!({"delta": "x"}));
        other["params"]["turnId"] = json!("turn-0");
        assert!(feed(&mut state, other).is_empty());

        let usage = |input: u64, output: u64| {
            note(
                "thread/tokenUsage/updated",
                json!({"tokenUsage": {
                    "total": {"inputTokens": input, "outputTokens": output, "totalTokens": input + output},
                    "last": {"inputTokens": 1, "outputTokens": 1},
                }}),
            )
        };
        let events = emitted(feed(&mut state, usage(100, 10)));
        assert!(matches!(
            &events[..],
            [SessionEvent::UsageUpdated { turn: 3, usage }]
                if usage.input_tokens == 100 && usage.output_tokens == 10 && usage.total_tokens == 110
        ));
        assert!(
            feed(&mut state, usage(100, 10)).is_empty(),
            "a repeat is not usage"
        );
        let events = emitted(feed(&mut state, usage(150, 20)));
        assert!(matches!(
            &events[..],
            [SessionEvent::UsageUpdated { usage, .. }] if usage.total_tokens == 60
        ));

        let done = json!({"method": "turn/completed", "params": {"threadId": "thread-1",
            "turn": {"id": TURN, "status": "completed", "error": null}}});
        let events = emitted(feed(&mut state, done.clone()));
        assert!(matches!(
            &events[..],
            [SessionEvent::TurnCompleted { turn: 3, usage: Some(usage) }]
                if usage.turns == 1 && usage.input_tokens == 150 && usage.output_tokens == 20
                    && usage.total_tokens == 170 && usage.cost_usd.is_none()
        ));
        assert!(state.turn.is_none());
        assert!(feed(&mut state, done).is_empty());
        // Usage between turns moves the total without being charged to anyone.
        assert!(feed(&mut state, usage(160, 20)).is_empty());
        assert_eq!(state.total, (160, 20));
    }

    #[test]
    fn a_command_goes_through_one_time_approval_and_reports_its_result() {
        let mut state = in_turn();
        let command = r#""C:\pwsh.exe" -Command 'git status'"#;
        let events = emitted(feed(
            &mut state,
            note(
                "item/started",
                json!({"item": {"type": "commandExecution", "id": "exec-1", "command": command, "status": "inProgress"}}),
            ),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::ToolStarted { turn: 3, call_id, name, summary, input }]
                if call_id == "exec-1" && name == "command" && summary == "git status" && input == command
        ));
        let mut request = note(
            "item/commandExecution/requestApproval",
            json!({"itemId": "exec-1", "command": command}),
        );
        request["id"] = json!(0);
        let (request_id, action, description) = approval(&mut state, request);
        assert_eq!(
            action,
            ThreadApprovalAction::ExecCommand {
                command: "git status".into()
            }
        );
        assert_eq!(description, "git status");

        let stale = ApprovalReply {
            request_id: request_id.clone(),
            turn: 2,
            approved: true,
            reason: None,
        };
        assert_eq!(
            state.respond(&stale),
            None,
            "another turn's reply is ignored"
        );
        let reply = ApprovalReply { turn: 3, ..stale };
        assert_eq!(
            state.respond(&reply),
            Some(json!({"id": 0, "result": {"decision": "accept"}}))
        );
        assert_eq!(state.respond(&reply), None, "an approval is used once");

        let events = emitted(feed(
            &mut state,
            note(
                "item/completed",
                json!({"item": {"type": "commandExecution", "id": "exec-1", "status": "completed",
                    "exitCode": 0, "aggregatedOutput": "clean"}}),
            ),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::ToolUpdated { call_id, output: Some(out), state: ToolItemState::Done, .. }]
                if call_id == "exec-1" && out == "clean"
        ));
        for item in [
            json!({"type": "commandExecution", "id": "e2", "status": "declined", "exitCode": null}),
            json!({"type": "commandExecution", "id": "e3", "status": "completed", "exitCode": 1}),
        ] {
            let events = emitted(feed(
                &mut state,
                note("item/completed", json!({"item": item})),
            ));
            assert!(matches!(
                &events[..],
                [SessionEvent::ToolUpdated {
                    state: ToolItemState::Failed,
                    ..
                }]
            ));
        }
    }

    #[test]
    fn a_network_approval_asks_for_its_host() {
        let mut state = in_turn();
        let mut request = note(
            "item/commandExecution/requestApproval",
            json!({"itemId": "e", "command": "curl x", "networkApprovalContext": {"host": "example.com", "protocol": "https"}}),
        );
        request["id"] = json!("n1");
        let (id, action, _) = approval(&mut state, request);
        assert_eq!(
            action,
            ThreadApprovalAction::NetworkAccess {
                host: "example.com".into()
            }
        );
        let reply = ApprovalReply {
            request_id: id,
            turn: 3,
            approved: false,
            reason: Some("network_denied"),
        };
        assert_eq!(
            state.respond(&reply),
            Some(json!({"id": "n1", "result": {"decision": "decline"}}))
        );
    }

    #[test]
    fn a_file_change_is_approved_from_its_cached_changes_and_reported() {
        let mut state = in_turn();
        let change = |path: &str, kind: Value| json!({"path": path, "kind": kind, "diff": "hi\n"});
        let one = vec![change(r"C:\Work\a.txt", json!({"type": "add"}))];
        let events = emitted(feed(
            &mut state,
            note(
                "item/started",
                json!({"item": {"type": "fileChange", "id": "p1", "changes": one, "status": "inProgress"}}),
            ),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::ToolStarted { name, summary, .. }] if name == "apply_patch" && summary == "a.txt"
        ));
        let mut request = note(
            "item/fileChange/requestApproval",
            json!({"itemId": "p1", "reason": null, "grantRoot": null}),
        );
        request["id"] = json!(2);
        let (_, action, description) = approval(&mut state, request.clone());
        assert_eq!(
            action,
            ThreadApprovalAction::WriteFile {
                path: r"C:\Work\a.txt".into()
            }
        );
        assert_eq!(description, "a.txt");
        let events = emitted(feed(
            &mut state,
            note(
                "item/completed",
                json!({"item": {"type": "fileChange", "id": "p1", "changes": one, "status": "completed"}}),
            ),
        ));
        assert!(matches!(
            &events[..],
            [
                SessionEvent::ToolUpdated { state: ToolItemState::Done, .. },
                SessionEvent::FileChanged { path, kind: FileChangeKind::Created, diff: Some(diff), .. },
            ] if path == "a.txt" && diff == "hi\n"
        ));

        let cases = [
            (
                vec![change(r"C:\work\gone.txt", json!({"type": "delete"}))],
                ThreadApprovalAction::DeleteFile {
                    path: r"C:\work\gone.txt".into(),
                },
            ),
            (
                vec![
                    change(r"C:\work\a.txt", json!({"type": "update"})),
                    change("/elsewhere/b.txt", json!({"type": "add"})),
                ],
                ThreadApprovalAction::ToolCall {
                    tool: "codex:apply_patch".into(),
                    summary: "a.txt, /elsewhere/b.txt".into(),
                },
            ),
            (
                vec![change(
                    r"C:\work\a.txt",
                    json!({"type": "update", "move_path": r"C:\work\b.txt"}),
                )],
                ThreadApprovalAction::ToolCall {
                    tool: "codex:apply_patch".into(),
                    summary: "a.txt".into(),
                },
            ),
        ];
        for (n, (changes, expected)) in cases.into_iter().enumerate() {
            let item = format!("p{}", n + 2);
            feed(
                &mut state,
                note(
                    "item/started",
                    json!({"item": {"type": "fileChange", "id": item, "changes": changes}}),
                ),
            );
            let mut request = note("item/fileChange/requestApproval", json!({"itemId": item}));
            request["id"] = json!(10 + n);
            assert_eq!(approval(&mut state, request).1, expected);
        }
        // A patch the adapter never saw is opaque.
        let mut unknown = note("item/fileChange/requestApproval", json!({"itemId": "nope"}));
        unknown["id"] = json!(20);
        assert!(matches!(
            approval(&mut state, unknown).1,
            ThreadApprovalAction::ToolCall { .. }
        ));
        feed(
            &mut state,
            note(
                "item/started",
                json!({"item": {"type": "fileChange", "id": "g", "changes": [change(r"C:\work\a.txt", json!({"type": "add"}))]}}),
            ),
        );
        let mut grant = note(
            "item/fileChange/requestApproval",
            json!({"itemId": "g", "grantRoot": r"C:\"}),
        );
        grant["id"] = json!(21);
        assert_eq!(
            approval(&mut state, grant).1,
            ThreadApprovalAction::ToolCall {
                tool: "codex:apply_patch".into(),
                summary: r"a.txt (writes under C:\)".into(),
            },
            "a root grant asks with the root it writes under"
        );
        // Input to a terminal that is already running asks as one opaque tool call.
        let mut stdin = note(
            "item/commandExecution/requestApproval",
            json!({"itemId": "x", "kind": "writeStdin", "command": "print(1)"}),
        );
        stdin["id"] = json!(22);
        let (request_id, action, description) = approval(&mut state, stdin);
        assert_eq!(
            action,
            ThreadApprovalAction::ToolCall {
                tool: "codex:write_stdin".into(),
                summary: "print(1)".into(),
            }
        );
        assert_eq!(description, "print(1)");
        assert_eq!(
            state.respond(&ApprovalReply {
                request_id,
                turn: 3,
                approved: true,
                reason: None,
            }),
            Some(json!({"id": 22, "result": {"decision": "accept"}}))
        );
    }

    #[test]
    fn other_server_requests_are_refused_without_an_event() {
        let mut state = in_turn();
        let cases = [
            (
                "applyPatchApproval",
                json!({"result": {"decision": "denied"}}),
            ),
            (
                "execCommandApproval",
                json!({"result": {"decision": "denied"}}),
            ),
            (
                "mcpServer/elicitation/request",
                json!({"result": {"action": "decline"}}),
            ),
            (
                "item/tool/call",
                json!({"result": {"contentItems": [], "success": false}}),
            ),
            (
                "item/permissions/requestApproval",
                json!({"error": {"code": -32601, "message": "unsupported"}}),
            ),
            (
                "item/tool/requestUserInput",
                json!({"error": {"code": -32601, "message": "unsupported"}}),
            ),
        ];
        for (method, reply) in cases {
            let mut request = note(method, json!({}));
            request["id"] = json!(7);
            let mut expected = reply;
            expected["id"] = json!(7);
            match feed(&mut state, request).as_slice() {
                [Out::Send(value)] => assert_eq!(value, &expected, "{method}"),
                other => panic!("{method}: {other:?}"),
            }
        }
        // An approval outside the active turn is declined at once.
        let mut late = note(
            "item/commandExecution/requestApproval",
            json!({"command": "git status"}),
        );
        late["id"] = json!(8);
        late["params"]["turnId"] = json!("turn-0");
        match feed(&mut state, late).as_slice() {
            [Out::Send(value)] => {
                assert_eq!(value, &json!({"id": 8, "result": {"decision": "decline"}}))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn interrupt_waits_for_the_turn_id_and_ends_the_turn() {
        let mut state = fresh();
        assert_eq!(state.interrupt(), Ok(None));
        let turn = SessionTurn {
            turn: 1,
            text: "go".into(),
            permission_mode: PermissionMode::Auto,
            model_override: None,
        };
        let start = state.start_turn(&turn).unwrap();
        assert_eq!(state.start_turn(&turn), Err("invalid_state"));
        assert_eq!(state.interrupt(), Ok(None));
        let sent = sent(feed(
            &mut state,
            json!({"id": start["id"], "result": {"turn": {"id": TURN}}}),
        ));
        assert!(
            matches!(&sent[..], [v] if v["method"] == "turn/interrupt" && v["params"]["turnId"] == TURN && v["params"]["threadId"] == "thread-1")
        );
        // The interrupt's own response is not the turn's end.
        assert!(emitted(feed(&mut state, json!({"id": sent[0]["id"], "result": {}}))).is_empty());
        let events = emitted(feed(
            &mut state,
            json!({"method": "turn/completed", "params": {"turn": {"id": TURN, "status": "interrupted"}}}),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::TurnInterrupted { turn: 1, .. }]
        ));
        assert!(state.turn.is_none());
    }

    #[test]
    fn failures_end_the_turn_with_a_clean_detail() {
        let mut state = fresh();
        let start = state
            .start_turn(&SessionTurn {
                turn: 1,
                text: "go".into(),
                permission_mode: PermissionMode::Ask,
                model_override: None,
            })
            .unwrap();
        let events = emitted(feed(
            &mut state,
            json!({"id": start["id"], "error": {"code": -32600, "message": "bad\u{202e} input"}}),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::TurnFailed { turn: 1, code: "turn_failed", detail: Some(d), .. }] if d == "bad input"
        ));
        assert!(state.turn.is_none());

        let mut state = in_turn();
        let events = emitted(feed(
            &mut state,
            json!({"method": "turn/completed", "params": {"turn": {"id": TURN, "status": "failed",
                "error": {"message": "usage limit"}}}}),
        ));
        assert!(matches!(
            &events[..],
            [SessionEvent::TurnFailed { turn: 3, code: "turn_failed", detail: Some(d), .. }] if d == "usage limit"
        ));
    }

    #[test]
    fn the_end_of_the_client_closes_the_session_unless_shut_down() {
        let mut state = in_turn();
        let events = state.on_end(Some(1), "boom\n");
        assert!(matches!(
            &events[..],
            [
                SessionEvent::TurnFailed { turn: 3, code: "session_closed", detail: Some(d), .. },
                SessionEvent::SessionClosed { reason: Some("session_closed") },
            ] if d == "boom"
        ));
        assert!(state.on_end(Some(1), "again").is_empty());

        let mut idle = fresh();
        assert!(matches!(
            &idle.on_end(Some(0), "")[..],
            [SessionEvent::SessionClosed { reason: None }]
        ));
        let mut crashed = fresh();
        assert!(matches!(
            &crashed.on_end(None, "")[..],
            [SessionEvent::SessionClosed {
                reason: Some("session_closed")
            }]
        ));

        // Shutting down declines what is pending and silences the end.
        let mut state = in_turn();
        let mut request = note(
            "item/commandExecution/requestApproval",
            json!({"command": "cargo test"}),
        );
        request["id"] = json!(5);
        approval(&mut state, request);
        assert_eq!(
            state.shutdown(),
            vec![json!({"id": 5, "result": {"decision": "decline"}})]
        );
        assert!(state.shutdown().is_empty());
        assert!(state.on_end(Some(1), "x").is_empty());
        // Not open yet: quiet too.
        assert!(State::new(Path::new("/w")).on_end(Some(1), "x").is_empty());
    }

    #[test]
    fn handshake_responses_go_to_the_waiting_caller() {
        let mut state = State::new(Path::new("/w"));
        let (id, message) = state.request("initialize", json!({}));
        assert_eq!(message["id"], id);
        let reply = json!({"id": id, "result": {"userAgent": "x"}});
        assert!(matches!(&feed(&mut state, reply.clone())[..], [Out::Response(v)] if *v == reply));
        assert_eq!(state.request("thread/start", json!({})).0, id + 1);
    }
}
