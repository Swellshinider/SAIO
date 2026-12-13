//! A small scripted backend for tests outside the engine (the Runs screen and the app).
//! Agents succeed at once unless a node is scripted to fail, and Git answers from fields
//! and touches nothing on disk. `hold` makes Git's first question wait, as a slow repository
//! does. The engine has its own, richer fake in `tests.rs`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::session::{ApprovalReply, InteractiveSession, SessionEvent, SessionOpen, SessionTurn};
use super::{
    AgentFailure, AgentJob, AgentResult, Author, Backend, Changes, Failure, FileDiff, Merged,
    Notice, Repo, Runner, TestJob, TestResult, TreeSpec, Vcs,
};
use crate::model::*;
use crate::project::{self, Workspace, tests::Scratch};
use crate::providers;
use crate::store::Store;
use crate::store::tests::{agent_input, task_input};

pub const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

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
    /// Whether each session opened, in order, was given the project memory tool.
    pub memory: Mutex<Vec<bool>>,
    /// The backend cannot open sessions at all, as the real one today.
    pub unsupported: AtomicBool,
}

impl ScriptedSessions {
    pub fn push(&self, turn: ScriptedTurn) {
        self.turns.lock().unwrap().push_back(turn);
    }
}

struct FakeInteractiveSession {
    control: Arc<ScriptedSessions>,
    events: mpsc::Sender<SessionEvent>,
    active_turn: Option<u32>,
    pending_approval: Option<(String, String, String, ThreadUsage)>,
    confirm_interrupt: bool,
    complete_on_interrupt: bool,
    interrupted_tx: Option<mpsc::Sender<()>>,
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

#[derive(Default)]
pub struct Scripted {
    pub git: Arc<ScriptedGit>,
    /// Nodes whose agent fails with this code.
    pub failing: Mutex<HashMap<String, Failure>>,
    /// Per-node queued agent outcomes (used by UI tests that need questions or custom reports).
    pub scripted_agents: Mutex<HashMap<String, VecDeque<Result<AgentResult, AgentFailure>>>>,
    /// Agents run until this is cleared, or until the engine stops them.
    pub hold_agent: AtomicBool,
    /// Node ids in the order their agents started.
    pub launched: Mutex<Vec<String>>,
    /// Fake interactive thread sessions.
    pub sessions: Arc<ScriptedSessions>,
}

pub struct ScriptedGit {
    /// `inspect` waits while this is set. It is the question `prepare` asks first.
    pub hold: AtomicBool,
    /// `inspect` was called.
    pub entered: AtomicBool,
    pub repo: Mutex<Result<Repo, Failure>>,
    pub current_branch_result: Mutex<Result<Option<String>, Failure>>,
    pub branch_head_result: Mutex<Result<String, Failure>>,
    pub changes_result: Mutex<Result<Changes, Failure>>,
    pub file_diff_result: Mutex<Result<FileDiff, Failure>>,
    pub commit_message_result: Mutex<Result<bool, Failure>>,
    pub merge_into_base_result: Mutex<Result<Merged, Failure>>,
    pub git_calls: Mutex<Vec<String>>,
    pub commit_messages: Mutex<Vec<(Author, String)>>,
    pub remote_result: Mutex<Result<bool, Failure>>,
    pub push_result: Mutex<Result<(), Failure>>,
    pub pr_exists_result: Mutex<Result<bool, Failure>>,
    pub pr_result: Mutex<Result<(), Failure>>,
    pub discard_result: Mutex<Result<(), Failure>>,
    pub pull_requests: Mutex<Vec<(String, String, String)>>,
    pub hold_remote: AtomicBool,
    pub panic_remote: AtomicBool,
    /// `remove_worktrees` waits while this is set, as Git does when it is busy.
    pub hold_remove: AtomicBool,
    /// `inspect` panics while this is set.
    pub panic_inspect: AtomicBool,
    /// The runs whose worktrees were asked to be removed, in order.
    pub removed: Mutex<Vec<String>>,
    /// When set, worktrees are real folders (with a `.git` file) under
    /// `<root>/.saio/worktrees/<run>/<name>`, as `Git` makes them. Otherwise nothing is on disk.
    pub tree_root: Mutex<Option<PathBuf>>,
    /// Worktree-related calls in order: `worktree:<run>`, `resume:<run>:<some|none>`,
    /// `commit:<run>`, `delete_branch:<branch>`.
    pub log: Mutex<Vec<String>>,
    /// `commit` fails with this code while set.
    pub commit_error: Mutex<Option<Failure>>,
    /// `worktree` fails with this code while set.
    pub worktree_error: Mutex<Option<Failure>>,
    /// `resume_worktree` fails with this code while set.
    pub resume_error: Mutex<Option<Failure>>,
    /// `remove_worktrees` removes nothing and reports the folder still in use while set.
    pub remove_busy: AtomicBool,
}

impl ScriptedGit {
    fn note(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
    }

    fn make_tree(&self, run_id: &str, name: &str) -> PathBuf {
        let Some(root) = self.tree_root.lock().unwrap().clone() else {
            return PathBuf::from("fake").join(run_id).join(name);
        };
        let dir = root.join(".saio").join("worktrees").join(run_id).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: fake\n").unwrap();
        dir
    }

    pub fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Default for ScriptedGit {
    fn default() -> Self {
        Self {
            hold: AtomicBool::new(false),
            entered: AtomicBool::new(false),
            hold_remove: AtomicBool::new(false),
            panic_inspect: AtomicBool::new(false),
            removed: Mutex::default(),
            tree_root: Mutex::default(),
            log: Mutex::default(),
            commit_error: Mutex::default(),
            worktree_error: Mutex::default(),
            resume_error: Mutex::default(),
            remove_busy: AtomicBool::new(false),
            repo: Mutex::new(Ok(Repo {
                head: BASE.into(),
                dirty: false,
            })),
            current_branch_result: Mutex::new(Ok(Some("main".into()))),
            branch_head_result: Mutex::new(Ok(BASE.into())),
            changes_result: Mutex::new(Ok(Changes {
                files: Vec::new(),
                truncated: false,
            })),
            file_diff_result: Mutex::new(Ok(FileDiff {
                path: String::new(),
                text: String::new(),
                truncated: false,
            })),
            commit_message_result: Mutex::new(Ok(true)),
            merge_into_base_result: Mutex::new(Ok(Merged::UpToDate)),
            git_calls: Mutex::default(),
            commit_messages: Mutex::default(),
            remote_result: Mutex::new(Ok(false)),
            push_result: Mutex::new(Ok(())),
            pr_exists_result: Mutex::new(Ok(false)),
            pr_result: Mutex::new(Ok(())),
            discard_result: Mutex::new(Ok(())),
            pull_requests: Mutex::default(),
            hold_remote: AtomicBool::new(false),
            panic_remote: AtomicBool::new(false),
        }
    }
}

impl Scripted {
    pub fn shared() -> Arc<Self> {
        Arc::default()
    }
}

impl Vcs for ScriptedGit {
    fn branch_head(&self, branch: &str) -> Result<String, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("branch_head:{branch}"));
        self.branch_head_result.lock().unwrap().clone()
    }
    fn inspect(&self) -> Result<Repo, Failure> {
        self.entered.store(true, Ordering::SeqCst);
        assert!(!self.panic_inspect.load(Ordering::SeqCst), "scripted panic");
        // A test that forgets to release does not hang the suite.
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.repo.lock().unwrap().clone()
    }

    fn gh_available(&self) -> bool {
        true
    }

    fn head(&self) -> Result<String, Failure> {
        Ok(BASE.into())
    }

    fn current_branch(&self) -> Result<Option<String>, Failure> {
        self.git_calls.lock().unwrap().push("current_branch".into());
        self.current_branch_result.lock().unwrap().clone()
    }

    fn changes(&self, dir: &Path, base: &str) -> Result<Changes, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("changes:{}:{base}", dir.display()));
        self.changes_result.lock().unwrap().clone()
    }

    fn file_diff(&self, dir: &Path, base: &str, path: &str) -> Result<FileDiff, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("file_diff:{}:{base}:{path}", dir.display()));
        self.file_diff_result.lock().unwrap().clone()
    }

    fn commit_message(&self, dir: &Path, author: &Author, message: &str) -> Result<bool, Failure> {
        self.commit_messages
            .lock()
            .unwrap()
            .push((author.clone(), message.to_owned()));
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("commit_message:{}", dir.display()));
        *self.commit_message_result.lock().unwrap()
    }

    fn merge_into_base(
        &self,
        dir: &Path,
        branch: &str,
        base_branch: &str,
    ) -> Result<Merged, Failure> {
        self.git_calls.lock().unwrap().push(format!(
            "merge_into_base:{}:{branch}:{base_branch}",
            dir.display()
        ));
        self.merge_into_base_result.lock().unwrap().clone()
    }

    fn worktree(&self, spec: &TreeSpec) -> Result<PathBuf, Failure> {
        self.note(format!("worktree:{}", spec.run_id));
        if let Some(code) = *self.worktree_error.lock().unwrap() {
            return Err(code);
        }
        Ok(self.make_tree(&spec.run_id, &spec.name))
    }

    fn checkpoint_worktree(&self, _: &Path) -> Result<String, Failure> {
        Ok("gitdir: fake".into())
    }

    fn resume_worktree(
        &self,
        spec: &TreeSpec,
        checkpoint: Option<&str>,
    ) -> Result<PathBuf, Failure> {
        let given = if checkpoint.is_some() { "some" } else { "none" };
        self.note(format!("resume:{}:{given}", spec.run_id));
        if let Some(code) = *self.resume_error.lock().unwrap() {
            return Err(code);
        }
        Ok(self.make_tree(&spec.run_id, &spec.name))
    }

    fn commit(&self, dir: &Path, _: &Author, _: &str) -> Result<(), Failure> {
        let run = dir.parent().and_then(|p| p.file_name()).unwrap_or_default();
        self.note(format!("commit:{}", run.to_string_lossy()));
        match *self.commit_error.lock().unwrap() {
            Some(code) => Err(code),
            None => Ok(()),
        }
    }

    fn delete_branch(&self, branch: &str, force: bool) -> Result<(), Failure> {
        self.note(format!(
            "delete_branch:{branch}{}",
            if force { ":force" } else { "" }
        ));
        Ok(())
    }

    fn discard(&self, dir: &Path) -> Result<(), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("discard:{}", dir.display()));
        *self.discard_result.lock().unwrap()
    }

    fn remote_has(&self, branch: &str) -> Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("remote_has:{branch}"));
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_remote.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            !self.panic_remote.load(Ordering::SeqCst),
            "scripted remote panic"
        );
        *self.remote_result.lock().unwrap()
    }

    fn push(&self, branch: &str, force: bool) -> Result<(), Failure> {
        let forced = if force { ":force" } else { "" };
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("push:{branch}{forced}"));
        *self.push_result.lock().unwrap()
    }

    fn pull_request_exists(&self, branch: &str) -> Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("pull_request_exists:{branch}"));
        *self.pr_exists_result.lock().unwrap()
    }

    fn open_pull_request(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("open_pull_request:{branch}"));
        self.note(format!("pull_request_base:{base}"));
        self.pull_requests
            .lock()
            .unwrap()
            .push((branch.into(), title.into(), body.into()));
        *self.pr_result.lock().unwrap()
    }

    // Threads never merge a pull request: only a workflow step does.
    fn pull_request_merged(&self, _: &str) -> Result<bool, Failure> {
        Ok(false)
    }

    fn merge_pull_request(&self, _: &str, _: MergeMethod) -> Result<(), Failure> {
        Err("pr_merge_failed")
    }

    fn remove_worktrees(&self, run_id: &str, _: &dyn Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_remove.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.removed.lock().unwrap().push(run_id.to_owned());
        if self.remove_busy.load(Ordering::SeqCst) {
            return false;
        }
        if let Some(root) = self.tree_root.lock().unwrap().clone() {
            let _ = std::fs::remove_dir_all(root.join(".saio").join("worktrees").join(run_id));
        }
        true
    }
}

impl Backend for Scripted {
    fn vcs(&self) -> &dyn Vcs {
        self.git.as_ref()
    }

    fn vcs_with_policy(&self, _: &ToolPolicy) -> Arc<dyn Vcs> {
        self.git.clone()
    }

    fn run_agent(&self, job: &AgentJob) -> Result<AgentResult, AgentFailure> {
        self.launched.lock().unwrap().push(job.node_id.clone());
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_agent.load(Ordering::SeqCst) && Instant::now() < until {
            if job.cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(outcome) = self
            .scripted_agents
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front)
        {
            return outcome;
        }
        if let Some(code) = self.failing.lock().unwrap().get(&job.node_id) {
            return Err((*code).into());
        }
        Ok(AgentResult {
            cost_usd: Some(0.25),
            tokens: Some(100),
            ..AgentResult::default()
        })
    }

    fn run_tests(&self, _: &TestJob) -> Result<TestResult, Failure> {
        Ok(TestResult {
            passed: true,
            report: None,
        })
    }

    fn sessions_supported(&self) -> bool {
        !self.sessions.unsupported.load(Ordering::SeqCst)
    }

    fn open_session(
        &self,
        config: SessionOpen,
        events: mpsc::Sender<SessionEvent>,
    ) -> Result<Box<dyn InteractiveSession>, Failure> {
        let until = Instant::now() + Duration::from_secs(30);
        while self.sessions.hold_open.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(code) = *self.sessions.open_error.lock().unwrap() {
            return Err(code);
        }
        self.sessions
            .workdirs
            .lock()
            .unwrap()
            .push(config.workdir.clone());
        self.sessions.memory.lock().unwrap().push(config.memory);
        let n = self.sessions.opened.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = events.send(SessionEvent::Started {
            session_ref: Some(ThreadSessionRef {
                provider: config.profile.model_policy.provider.clone(),
                session_id: format!("fake-sess-{n}"),
                client_version: Some("fake-1.0".into()),
                resumable: false,
            }),
        });
        Ok(Box::new(FakeInteractiveSession {
            control: self.sessions.clone(),
            events,
            active_turn: None,
            pending_approval: None,
            confirm_interrupt: true,
            complete_on_interrupt: false,
            interrupted_tx: None,
        }))
    }
}

/// Both native clients enabled and checked, as the app database holds them after a check.
pub fn ready_providers() -> Vec<Provider> {
    providers::catalog()
        .into_iter()
        .map(|mut p| {
            if p.kind == ProviderKind::NativeClient {
                p.enabled = true;
                p.status = ProviderStatus::Available;
                p.version = Some("1".into());
            }
            p
        })
        .collect()
}

/// An app database for `dir`'s tests, outside the real config directory, with both native
/// clients ready.
pub fn ready_app_db(dir: &Scratch) -> PathBuf {
    ready_app_db_at(&dir.0)
}

/// `ready_app_db` for a test project folder that is not at hand as a `Scratch`.
pub fn ready_app_db_at(root: &Path) -> PathBuf {
    let path = project::tests::app_db_beside(root);
    let store = Store::open_app(&path).unwrap();
    for p in ready_providers() {
        store.set_provider_enabled(&p.id, p.enabled).unwrap();
        store.record_check(&p.id, p.status, p.version).unwrap();
    }
    path
}

/// A project with an enabled client, a task, and a flow of the given nodes.
pub struct Seed {
    pub dir: Scratch,
    /// The app database, with the native clients ready.
    pub app_db: PathBuf,
    pub ws: Workspace,
    pub task: String,
    pub flow: String,
    pub profile: String,
}

pub fn seeded(label: &str, nodes: impl FnOnce(&str) -> Vec<FlowNode>) -> Seed {
    let dir = Scratch::new(label);
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    let app_db = ready_app_db(&dir);
    let mut input = agent_input("Worker", "worker");
    input.limits.max_instances = 2;
    let profile = ws.store.create_agent(input).unwrap().id;
    let task = ws.store.create_task(task_input("Do it")).unwrap();
    let flow = ws
        .store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: nodes(&profile),
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    Seed {
        dir,
        app_db,
        ws,
        task: task.id,
        flow: flow.id,
        profile,
    }
}

/// One agent node, `a`.
pub fn one_agent(profile: &str) -> Vec<FlowNode> {
    let mut node = FlowNode::new("a", NodeKind::Agent);
    node.profile_id = Some(profile.into());
    vec![node]
}

/// Waits for the runner to report a failure and returns its code. A notice reaches `notices`
/// through the runner's forwarding thread, so it is waited for, not assumed once a start ended.
pub fn failure(runner: &Runner) -> &'static str {
    let mut code = None;
    wait("a failure notice", || {
        for notice in runner.notices() {
            if let Notice::Failed(error) = notice {
                code = Some(error.code());
            }
        }
        code.is_some()
    });
    code.unwrap_or_default()
}

/// Waits for the runner to report that a run changed.
pub fn changed(runner: &Runner) {
    let mut seen = false;
    wait("a change notice", || {
        seen |= runner
            .notices()
            .any(|notice| matches!(notice, Notice::Changed(_)));
        seen
    });
}

/// Waits for `done` to hold, never longer than ten seconds.
pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    #[test]
    fn thread_records_only_a_safe_base_branch_when_its_tree_is_first_made() {
        use crate::run::thread::{ThreadCommand, ThreadSupervisor};

        for branch in [Some("feature/base"), None, Some("-unsafe")] {
            let seed = seeded("thread-base-branch", one_agent);
            let fake = Scripted::shared();
            *fake.git.current_branch_result.lock().unwrap() = Ok(branch.map(str::to_owned));
            let thread = seed
                .ws
                .store
                .create_thread(ThreadCreate {
                    profile_id: seed.profile.clone(),
                    title: None,
                    model_override: None,
                    location: ExecutionLocation::Worktree,
                    task_id: None,
                    skill_overrides: Default::default(),
                    instruction_overrides: Default::default(),
                })
                .unwrap();
            let supervisor = ThreadSupervisor::spawn(
                &project::db_path(&seed.dir.0),
                &seed.app_db,
                &seed.dir.0,
                fake.clone(),
            )
            .unwrap();
            for turn in 1..=2 {
                supervisor.send(ThreadCommand::SendMessage {
                    thread_id: thread.id.clone(),
                    text: "Hello".into(),
                    attachments: Vec::new(),
                });
                wait("thread turn settles", || {
                    let saved = seed.ws.store.thread(&thread.id).unwrap();
                    saved.active_turn == turn && saved.status == ThreadStatus::Idle
                });
                assert_eq!(
                    seed.ws
                        .store
                        .thread(&thread.id)
                        .unwrap()
                        .base_branch
                        .as_deref(),
                    branch.filter(|b| crate::run::git::is_safe_branch(b))
                );
                *fake.git.current_branch_result.lock().unwrap() = Ok(Some("another".into()));
            }
            assert_eq!(
                fake.git.git_calls.lock().unwrap().as_slice(),
                &["current_branch"]
            );
        }
    }

    #[test]
    fn thread_git_actions_use_scripted_results_and_record_calls() {
        let git = ScriptedGit::default();
        let dir = Path::new("fake");
        let author = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        *git.current_branch_result.lock().unwrap() = Ok(None);
        *git.changes_result.lock().unwrap() = Err("git_failed");
        *git.file_diff_result.lock().unwrap() = Err("worktree_failed");
        *git.commit_message_result.lock().unwrap() = Ok(false);
        *git.merge_into_base_result.lock().unwrap() = Err("merge_base_dirty");

        assert_eq!(git.current_branch(), Ok(None));
        assert_eq!(git.changes(dir, BASE), Err("git_failed"));
        assert_eq!(git.file_diff(dir, BASE, "a.txt"), Err("worktree_failed"));
        assert_eq!(git.commit_message(dir, &author, "Title\n\nBody"), Ok(false));
        assert_eq!(
            git.merge_into_base(dir, "saio/th/th", "main"),
            Err("merge_base_dirty")
        );
        assert_eq!(
            git.git_calls.lock().unwrap().as_slice(),
            &[
                "current_branch".to_owned(),
                format!("changes:fake:{BASE}"),
                format!("file_diff:fake:{BASE}:a.txt"),
                "commit_message:fake".into(),
                "merge_into_base:fake:saio/th/th:main".into(),
            ]
        );
        assert!(git.calls().is_empty());
    }

    #[test]
    fn a_start_does_not_wait_for_git_and_a_second_one_is_refused() {
        let seed = seeded("start-async", one_agent);
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        let store = &seed.ws.store;

        // Git is held, and the call still returns at once.
        runner.start(&seed.task, &seed.flow).unwrap();
        assert!(runner.starting());
        assert!(runner.admitting());
        wait("git was asked", || fake.git.entered.load(Ordering::SeqCst));
        assert_eq!(
            runner.start(&seed.task, &seed.flow),
            Err(Error::Validation("run_active"))
        );
        assert!(store.runs().unwrap().is_empty(), "nothing exists yet");

        fake.git.hold.store(false, Ordering::SeqCst);
        wait("the run to succeed", || {
            store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Succeeded)
        });
        wait("the start to end", || !runner.starting());
        changed(&runner);
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
        assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::InProgress);
    }

    #[test]
    fn a_refused_start_reports_its_code_and_creates_nothing() {
        let seed = seeded("start-refused", one_agent);
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        assert_eq!(failure(&runner), "not_a_git_repo");
        wait("the start to end", || !runner.starting());
        assert!(seed.ws.store.runs().unwrap().is_empty());
        // The flag is clear, so the operator can try again.
        assert!(runner.start(&seed.task, &seed.flow).is_ok());
        wait("the second start to end", || !runner.starting());
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;
    use crate::run::{Command, Engine, Msg};
    use crate::store::Store;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    fn close_while_held(runner: Runner, held: &AtomicBool) {
        let closing = runner.closing.clone();
        let (done, finished) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            drop(runner);
            let _ = done.send(());
        });
        wait("shutdown to start", || closing.load(Ordering::SeqCst));
        let early = finished.recv_timeout(Duration::from_millis(100));
        held.store(false, Ordering::SeqCst);
        worker.join().unwrap();
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    }

    fn codes(runner: &Runner) -> Vec<&'static str> {
        runner
            .notices()
            .filter_map(|n| match n {
                Notice::Failed(error) => Some(error.code()),
                Notice::Changed(_) | Notice::ThreadRunStarted { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_start_that_panics_still_reports_and_clears_its_flag() {
        let seed = seeded("start-panic", one_agent);
        let fake = Scripted::shared();
        fake.git.panic_inspect.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        assert_eq!(failure(&runner), "invalid_state");
        wait("the start to end", || !runner.starting());
        assert!(seed.ws.store.runs().unwrap().is_empty());

        // The operator can try again.
        fake.git.panic_inspect.store(false, Ordering::SeqCst);
        runner.start(&seed.task, &seed.flow).unwrap();
        wait("the run to succeed", || {
            seed.ws
                .store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Succeeded)
        });
    }

    #[test]
    fn a_start_that_ends_while_the_runner_closes_leaves_its_run_interrupted() {
        let seed = seeded("start-closing", one_agent);
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        wait("git was asked", || fake.git.entered.load(Ordering::SeqCst));
        close_while_held(runner, &fake.git.hold);
        wait("the run to be interrupted", || {
            seed.ws
                .store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Interrupted)
        });
        assert!(seed.ws.store.active_run().unwrap().is_none());
        assert!(fake.launched.lock().unwrap().is_empty(), "it never began");
    }

    #[test]
    fn a_resume_waiting_to_write_counts_as_admitting() {
        let seed = seeded("resume-admitting", one_agent);
        let fake = Scripted::shared();
        let store = &seed.ws.store;
        let run = crate::run::prepare(store, fake.git.as_ref(), &seed.task, &seed.flow).unwrap();
        store.interrupt_runs().unwrap();
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();

        store.begin().unwrap();
        runner.send(Command::Resume(run.id.clone()));
        let admitting = runner.admitting();
        store.rollback().unwrap();
        assert!(admitting);
        assert!(!runner.starting());

        wait("resume to admit the run", || !runner.admitting());
        wait("the run to finish", || {
            store.run(&run.id).unwrap().status == RunStatus::Succeeded
        });
    }

    #[test]
    fn a_queued_begin_does_not_launch_when_the_runner_is_closing() {
        let seed = seeded("begin-closing", one_agent);
        let fake = Scripted::shared();
        let store = &seed.ws.store;
        let run = crate::run::prepare(store, fake.git.as_ref(), &seed.task, &seed.flow).unwrap();
        let (tx, rx) = mpsc::channel();
        let (notices, _) = mpsc::channel();
        let engine_store = Store::open(&project::db_path(&seed.dir.0)).unwrap();
        let engine = Engine::new(engine_store, fake, tx.clone(), notices);

        tx.send(Msg::Command(Command::Begin(run.id.clone())))
            .unwrap();
        tx.send(Msg::Command(Command::Shutdown)).unwrap();
        engine.run_loop(rx, Arc::new(AtomicBool::new(true)));

        assert_eq!(store.run(&run.id).unwrap().status, RunStatus::Interrupted);
        assert!(
            store
                .events(&run.id)
                .unwrap()
                .iter()
                .all(|event| event.kind != EventKind::RunStarted)
        );
    }

    #[test]
    fn a_run_left_queued_by_a_closed_app_is_interrupted_when_the_project_opens() {
        let Seed {
            dir,
            ws,
            task,
            flow,
            ..
        } = seeded("queued-reopen", one_agent);
        // What a close in the instant between a start and its begin leaves behind.
        let run = crate::run::prepare(&ws.store, &ScriptedGit::default(), &task, &flow).unwrap();
        assert_eq!(ws.store.run(&run.id).unwrap().status, RunStatus::Queued);
        drop(ws);
        let reopened = project::tests::open_when_free(&dir.0);
        assert_eq!(
            reopened.store.run(&run.id).unwrap().status,
            RunStatus::Interrupted
        );
        assert!(reopened.store.active_run().unwrap().is_none());
    }

    #[test]
    fn the_worktrees_an_interrupted_run_left_are_removed_when_the_project_opens_again() {
        let seed = seeded("sweep", one_agent);
        let store = &seed.ws.store;
        let fake = Scripted::shared();
        let left = crate::run::prepare(store, fake.git.as_ref(), &seed.task, &seed.flow).unwrap();
        store.interrupt_runs().unwrap();
        let mut done = store.run(&left.id).unwrap();
        done.id = "run-finished".into();
        done.status = RunStatus::Succeeded;
        store.save_run(&done).unwrap();

        fake.git.hold_remove.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        close_while_held(runner, &fake.git.hold_remove);
        // Only the interrupted run is swept: a finished run's leftovers are not a recovery.
        assert_eq!(*fake.git.removed.lock().unwrap(), vec![left.id.clone()]);
    }

    #[test]
    fn the_waker_is_called_for_every_notice() {
        let seed = seeded("waker", one_agent);
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        runner.on_notice(Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }));

        runner.start(&seed.task, &seed.flow).unwrap();
        wait("the refusal's wake-up", || {
            count.load(Ordering::SeqCst) == 1
        });
        assert_eq!(codes(&runner), ["not_a_git_repo"]);
        // A command the engine answers is a notice too, with nothing else going on.
        runner.send(Command::Cancel("run-nope".into()));
        wait("the command's wake-up", || {
            count.load(Ordering::SeqCst) == 2
        });
        assert_eq!(codes(&runner), ["not_found"]);
    }
}
