use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::super::Failure;
use super::super::session::{ApprovalReply, InteractiveSession, SessionEvent, SessionTurn};
use crate::model::*;
/// Scripted turn behavior for fake interactive sessions in tests.
#[derive(Clone, Debug)]
pub enum ScriptedTurn {
    /// Streams text/reasoning/tools/files and completes immediately with `usage`.
    Reply {
        deltas: Vec<String>,
        reasoning: Vec<String>,
        tools: Vec<(
            String,
            String,
            String,
            String,
            Option<String>,
            ToolItemState,
        )>,
        files: Vec<(String, FileChangeKind, Option<String>)>,
        usage: ThreadUsage,
    },
    /// Holds the turn open until interrupted or released.
    Hold {
        /// If false, `interrupt()` returns `Err("interrupt_failed")` to test forced close + reconcile.
        confirm_interrupt: bool,
        initial_delta: Option<String>,
    },
    /// Requests one inline approval, then completes with `after_approve` or `after_deny`.
    RequestApproval {
        request_id: String,
        action: ThreadApprovalAction,
        description: String,
        after_approve: String,
        after_deny: String,
        usage: ThreadUsage,
    },
    /// Fails the turn immediately with `code`.
    Fail {
        code: Failure,
        detail: Option<String>,
        usage: Option<ThreadUsage>,
    },
    /// Emits partial stream + running tool + pending approval, then drops the session abruptly.
    CrashMidTurn {
        delta: String,
        request_id: String,
        action: ThreadApprovalAction,
    },
    /// Holds the turn open, then emits `TurnCompleted` when `interrupt()` arrives — simulating
    /// a client finishing the turn naturally right as the operator clicks Stop.
    CompleteOnInterrupt { initial_delta: Option<String> },
}

/// Shared control plane for fake interactive sessions on `Scripted`.
#[derive(Default)]
pub struct ScriptedSessions {
    /// If set, `open_session` returns `Err(code)`.
    pub open_error: Mutex<Option<Failure>>,
    /// If set, the next `send_turn` returns `Err(code)` once, before the turn is recorded.
    pub send_error: Mutex<Option<Failure>>,
    /// Queued turn scripts consumed in FIFO order; defaults to a simple echo reply when empty.
    pub turns: Mutex<VecDeque<ScriptedTurn>>,
    /// Observed approval replies sent by the supervisor.
    pub replies: Mutex<Vec<ApprovalReply>>,
    /// Observed turns sent to `InteractiveSession::send_turn`, in order.
    pub received_turns: Mutex<Vec<SessionTurn>>,
    /// Count of opened and shut-down sessions.
    pub opened: AtomicUsize,
    pub shut_down: AtomicUsize,
    /// When set, `FakeInteractiveSession::supports_mode_switch` allows `Ask` ↔ `Auto` reuse.
    pub supports_ask_auto_switch: AtomicBool,
    /// When set, `Hold` turns finish as soon as cleared.
    pub hold_turn: AtomicBool,
    /// `open_session` waits while this is set, as a client that is slow to start does.
    pub hold_open: AtomicBool,
    /// The folder of each session opened, in order.
    pub workdirs: Mutex<Vec<PathBuf>>,
    /// The permission mode of each session opened, in order.
    pub opened_modes: Mutex<Vec<PermissionMode>>,
    /// The profile ID of each session opened, in order.
    pub opened_profiles: Mutex<Vec<String>>,
    /// The `(provider, model, effort)` of each session opened, in order.
    pub opened_targets: Mutex<Vec<(String, String, ReasoningEffort)>>,
    /// Whether each session opened, in order, was given the project memory tool.
    pub memory: Mutex<Vec<bool>>,
    /// The `config_mcp` directory passed to each session opened, in order.
    pub config_mcp: Mutex<Vec<Option<PathBuf>>>,
    /// The `subagents` session token passed to each session opened, in order.
    pub subagents: Mutex<Vec<Option<String>>>,
    /// The backend cannot open sessions at all, as the real one today.
    pub unsupported: AtomicBool,
}

impl ScriptedSessions {
    pub fn push(&self, turn: ScriptedTurn) {
        self.turns.lock().unwrap().push_back(turn);
    }

    pub fn config_mcp(&self) -> Vec<Option<PathBuf>> {
        self.config_mcp.lock().unwrap().clone()
    }
}

pub(super) struct FakeInteractiveSession {
    pub(super) control: Arc<ScriptedSessions>,
    pub(super) events: mpsc::Sender<SessionEvent>,
    pub(super) active_turn: Option<u32>,
    pub(super) pending_approval: Option<(String, String, String, ThreadUsage)>,
    pub(super) confirm_interrupt: bool,
    pub(super) complete_on_interrupt: bool,
    pub(super) interrupted_tx: Option<mpsc::Sender<()>>,
}

impl InteractiveSession for FakeInteractiveSession {
    fn send_turn(&mut self, turn: SessionTurn) -> Result<(), Failure> {
        if let Some(code) = self.control.send_error.lock().unwrap().take() {
            return Err(code);
        }
        self.control
            .received_turns
            .lock()
            .unwrap()
            .push(turn.clone());
        self.active_turn = Some(turn.turn);
        self.complete_on_interrupt = false;
        let script = self
            .control
            .turns
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ScriptedTurn::Reply {
                deltas: vec![format!("Echo: {}", turn.text)],
                reasoning: vec![],
                tools: vec![],
                files: vec![],
                usage: ThreadUsage {
                    turns: 0,
                    input_tokens: 10,
                    output_tokens: 20,
                    total_tokens: 30,
                    cost_usd: Some(0.01),
                    runtime_seconds: 1,
                },
            });
        match script {
            ScriptedTurn::Reply {
                deltas,
                reasoning,
                tools,
                files,
                usage,
            } => {
                for r in reasoning {
                    let _ = self.events.send(SessionEvent::ReasoningDelta {
                        turn: turn.turn,
                        text: r,
                    });
                }
                for (call_id, name, summary, input, output, state) in tools {
                    let _ = self.events.send(SessionEvent::ToolStarted {
                        turn: turn.turn,
                        call_id: call_id.clone(),
                        name,
                        summary,
                        input,
                    });
                    let _ = self.events.send(SessionEvent::ToolUpdated {
                        turn: turn.turn,
                        call_id,
                        output,
                        state,
                    });
                }
                for (path, kind, diff) in files {
                    let _ = self.events.send(SessionEvent::FileChanged {
                        turn: turn.turn,
                        path,
                        kind,
                        diff,
                    });
                }
                for delta in deltas {
                    let _ = self.events.send(SessionEvent::TextDelta {
                        turn: turn.turn,
                        text: delta,
                    });
                }
                let _ = self.events.send(SessionEvent::TurnCompleted {
                    turn: turn.turn,
                    usage: Some(usage),
                });
                self.active_turn = None;
            }
            ScriptedTurn::Hold {
                confirm_interrupt,
                initial_delta,
            } => {
                self.confirm_interrupt = confirm_interrupt;
                if let Some(delta) = initial_delta {
                    let _ = self.events.send(SessionEvent::TextDelta {
                        turn: turn.turn,
                        text: delta,
                    });
                }
                let (tx, rx) = mpsc::channel();
                self.interrupted_tx = Some(tx);
                let events = self.events.clone();
                let control = self.control.clone();
                let turn_no = turn.turn;
                std::thread::spawn(move || {
                    let until = Instant::now() + Duration::from_secs(30);
                    while control.hold_turn.load(Ordering::SeqCst) && Instant::now() < until {
                        if rx.recv_timeout(Duration::from_millis(5)).is_ok() {
                            return;
                        }
                    }
                    if rx.try_recv().is_err() {
                        let _ = events.send(SessionEvent::TurnCompleted {
                            turn: turn_no,
                            usage: Some(ThreadUsage {
                                total_tokens: 15,
                                cost_usd: Some(0.01),
                                ..ThreadUsage::default()
                            }),
                        });
                    }
                });
            }
            ScriptedTurn::RequestApproval {
                request_id,
                action,
                description,
                after_approve,
                after_deny,
                usage,
            } => {
                self.confirm_interrupt = true;
                self.pending_approval =
                    Some((request_id.clone(), after_approve, after_deny, usage));
                let _ = self.events.send(SessionEvent::ApprovalRequested {
                    turn: turn.turn,
                    request_id,
                    action,
                    description,
                });
            }
            ScriptedTurn::Fail {
                code,
                detail,
                usage,
            } => {
                let _ = self.events.send(SessionEvent::TurnFailed {
                    turn: turn.turn,
                    code,
                    detail,
                    usage,
                });
                self.active_turn = None;
            }
            ScriptedTurn::CrashMidTurn {
                delta,
                request_id,
                action,
            } => {
                let _ = self.events.send(SessionEvent::TextDelta {
                    turn: turn.turn,
                    text: delta,
                });
                let _ = self.events.send(SessionEvent::ToolStarted {
                    turn: turn.turn,
                    call_id: "call-crash".into(),
                    name: "Bash".into(),
                    summary: "cargo test".into(),
                    input: "cargo test".into(),
                });
                let _ = self.events.send(SessionEvent::ApprovalRequested {
                    turn: turn.turn,
                    request_id,
                    action,
                    description: "Pending when session dies".into(),
                });
                let _ = self.events.send(SessionEvent::SessionClosed {
                    reason: Some("session_closed"),
                });
                self.active_turn = None;
            }
            ScriptedTurn::CompleteOnInterrupt { initial_delta } => {
                self.confirm_interrupt = true;
                self.complete_on_interrupt = true;
                if let Some(delta) = initial_delta {
                    let _ = self.events.send(SessionEvent::TextDelta {
                        turn: turn.turn,
                        text: delta,
                    });
                }
            }
        }
        Ok(())
    }

    fn respond_approval(&mut self, reply: ApprovalReply) -> Result<(), Failure> {
        self.control.replies.lock().unwrap().push(reply.clone());
        if let Some((req_id, after_approve, after_deny, usage)) = self.pending_approval.take()
            && req_id == reply.request_id
        {
            let text = if reply.approved {
                after_approve
            } else {
                after_deny
            };
            if !text.is_empty() {
                let _ = self.events.send(SessionEvent::TextDelta {
                    turn: reply.turn,
                    text,
                });
            }
            let _ = self.events.send(SessionEvent::TurnCompleted {
                turn: reply.turn,
                usage: Some(usage),
            });
            self.active_turn = None;
        }
        Ok(())
    }

    fn interrupt(&mut self) -> Result<(), Failure> {
        if let Some(tx) = self.interrupted_tx.take() {
            let _ = tx.send(());
        }
        if !self.confirm_interrupt {
            return Err("invalid_state");
        }
        if let Some(turn) = self.active_turn.take() {
            let event = if self.complete_on_interrupt {
                self.complete_on_interrupt = false;
                SessionEvent::TurnCompleted {
                    turn,
                    usage: Some(ThreadUsage {
                        total_tokens: 12,
                        cost_usd: Some(0.01),
                        ..ThreadUsage::default()
                    }),
                }
            } else {
                SessionEvent::TurnInterrupted {
                    turn,
                    usage: Some(ThreadUsage {
                        total_tokens: 5,
                        cost_usd: None,
                        runtime_seconds: 1,
                        ..ThreadUsage::default()
                    }),
                }
            };
            let _ = self.events.send(event);
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        if let Some(tx) = self.interrupted_tx.take() {
            let _ = tx.send(());
        }
        self.control.shut_down.fetch_add(1, Ordering::SeqCst);
    }

    fn supports_mode_switch(&self, from: PermissionMode, to: PermissionMode) -> bool {
        self.control.supports_ask_auto_switch.load(Ordering::SeqCst)
            && matches!(
                (from, to),
                (PermissionMode::Ask, PermissionMode::Auto)
                    | (PermissionMode::Auto, PermissionMode::Ask)
            )
    }
}
