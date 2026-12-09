//! Runs: start a workflow on a task, follow it, and answer what it waits for.
//!
//! A screen only reads runs, events and approvals from the `Store`, and sends the
//! runner commands. The engine decides everything and stores it, so what this draws is
//! always what happened. Reads happen when the runner announces a change and about once
//! a second while a run is live, never every frame.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    InputEvent, InputState, NumberInput, NumberInputEvent, StepAction, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab as UiTab, TabBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, ResizableState, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Ctx, markdown, widgets};
use crate::app::{INSPECTOR_RANGE, Mode, ProjectEntry, SaioApp};
use crate::error::{Error, Result};
use crate::flow;
use crate::i18n::Locale;
use crate::model::{Task, *};
use crate::run::dynamic;
use crate::run::logs::{self, LogFile, Tail};
use crate::run::report::{self, Report, TestReport};
use crate::run::transcript::{self, Entry, Tool, ToolState};
use crate::run::{Command, MAX_LIMIT_EXTENSION, QuestionTarget, Runner};
use crate::store::Store;
use crate::theme::{self, Tone};

/// The most workflows that cannot start whose reason is spelled out on the start form.
const MAX_HIDDEN_SHOWN: usize = 5;
/// How often a live run is read again.
const REFRESH: Duration = Duration::from_secs(1);
/// The most events drawn.
const MAX_EVENTS: usize = 500;
/// How long a read that failed waits before it is tried again.
const RETRY: Duration = Duration::from_secs(5);
/// How many of the newest runs the history reads, and how many more "show older" adds.
const HISTORY: usize = 50;
/// The most failing steps the header names. The steps table lists every one.
const FAILURE_NOTICES: usize = 3;
/// The tallest the text under an approval or question grows before it scrolls, so buttons stay in view.
const APPROVAL_HEIGHT: f32 = 320.0;
/// The most characters of a plan item's description drawn.
const SHOWN_DESCRIPTION: usize = 2000;
/// The most lines of a report that is not a plan drawn.
const SHOWN_RAW_LINES: usize = 120;
/// The most reports of one step drawn (a step with several instances has one each).
const SHOWN_REPORTS: usize = 8;
/// How much a limit is extended by, unless the operator types another number.
const EXTEND_BY: u32 = 50;
/// The most plan items listed for a fan-out, and the most characters of a title.
const SHOWN_ITEMS: usize = 8;
const SHOWN_TITLE: usize = 120;
/// Maximum number of parsed test reports kept in memory.
const MAX_TEST_CACHE: usize = 64;

type AnswerKey = (String, String, QuestionTarget);
type ExtendKey = (String, String);

pub struct State {
    data: Option<Data>,
    /// A change was announced, or the screen must read again.
    stale: bool,
    read_at: Option<Instant>,
    /// The run the operator picked. Without one, the newest.
    selected: Option<String>,
    /// The step whose log is shown. Without one, the step that needs attention.
    node: Option<String>,
    log_file: Option<LogFile>,
    task: Option<String>,
    flow: Option<String>,
    confirm_cancel: bool,
    /// The catalog key of the last refusal or failure, until it is dismissed.
    problem: Option<String>,
    /// The step the problem is about, for the `{node}` of its text.
    problem_node: String,
    /// Select the next run that appears: the operator just started it.
    follow: bool,
    /// How many of the newest runs the history reads.
    limit: usize,
    /// The last read failed, so it is not said again until one works.
    failed: bool,
    /// The run shown by the last read, to tell when the screen moves to another.
    last_shown: Option<String>,
    /// The part of the run's detail on screen (also synced with the right-hand inspector).
    tab: Tab,
    /// Active tab inside the right-hand collapsible inspector.
    inspector_tab: InspectorTab,
    /// The start dialog is open.
    start_open: bool,
    /// What the operator is typing as the answer to a question, by `<run>/<node>/<target>`.
    answers: HashMap<AnswerKey, String>,
    /// How much the operator is about to add to a stopped step's limit, by run and step.
    extend: HashMap<ExtendKey, u32>,
    /// GPUI entities & view state (lazy, never read by pure domain logic).
    split: Option<Entity<ResizableState>>,
    answer_inputs: HashMap<AnswerKey, (Entity<TextareaState>, Subscription)>,
    extend_inputs: HashMap<ExtendKey, (Entity<InputState>, [Subscription; 2])>,
    folds: HashMap<String, bool>,
    test_cache: HashMap<String, Arc<Option<TestReport>>>,
    chat_scroll: ScrollHandle,
    log_scroll: ScrollHandle,
    last_chat_len: usize,
    last_log_len: usize,
    retry_task: Option<gpui_kit::Task<()>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            data: None,
            stale: false,
            read_at: None,
            selected: None,
            node: None,
            log_file: None,
            task: None,
            flow: None,
            confirm_cancel: false,
            problem: None,
            problem_node: String::new(),
            follow: false,
            limit: HISTORY,
            failed: false,
            last_shown: None,
            tab: Tab::Agent,
            inspector_tab: InspectorTab::Overview,
            start_open: false,
            answers: HashMap::new(),
            extend: HashMap::new(),
            split: None,
            answer_inputs: HashMap::new(),
            extend_inputs: HashMap::new(),
            folds: HashMap::new(),
            test_cache: HashMap::new(),
            chat_scroll: ScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
            last_chat_len: 0,
            last_log_len: 0,
            retry_task: None,
        }
    }
}

impl State {
    /// The runner says a run changed. Read it again; a run the operator just started opens,
    /// and nothing the operator was doing to another run (a pending cancel, a chosen log)
    /// goes with it.
    pub fn changed(&mut self, run_id: &str) {
        self.stale = true;
        if self.follow {
            self.follow = false;
            self.selected = Some(run_id.to_owned());
            self.node = None;
            self.log_file = None;
            self.confirm_cancel = false;
        }
    }

    /// A command or a start failed, so no run is coming for the start that was waiting.
    pub fn refused(&mut self) {
        self.follow = false;
    }

    /// Opens a specific run selected from the sidebar or Inbox.
    pub fn select_run(&mut self, run_id: String) {
        self.selected = Some(run_id);
        self.node = None;
        self.log_file = None;
        self.confirm_cancel = false;
        self.start_open = false;
        self.stale = true;
    }

    /// The run ID currently shown by the Runs screen.
    #[cfg(test)]
    pub fn shown_run_id(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(Data::shown_id)
            .or(self.selected.as_deref())
    }

    /// Clears cached GPUI input entities so placeholders recreate in the new locale
    /// while preserving draft answer text in `self.answers`.
    pub fn invalidate_inputs(&mut self) {
        self.answer_inputs.clear();
    }

    #[cfg(test)]
    pub fn set_inspector_tab_for_test(&mut self, idx: usize) {
        self.inspector_tab = InspectorTab::from_index(idx);
    }

    #[cfg(test)]
    pub fn center_tab_is_agent(&self) -> bool {
        self.tab == Tab::Agent
    }

    #[cfg(test)]
    pub fn inspector_tab_index(&self) -> usize {
        self.inspector_tab.index()
    }

    /// The screen is shown again. What it lists (tasks, workflows and what they need) may
    /// have changed under other tabs, so it is read again.
    pub fn entered(&mut self) {
        self.stale = true;
    }

    /// Opens the Start Run dialog (also invoked from the global Command Palette).
    pub fn open_start_dialog(&mut self) {
        self.start_open = true;
        self.stale = true;
    }

    /// Closes the Start Run dialog or cancels pending cancel confirmation on Escape.
    pub fn dismiss_overlay(&mut self) -> bool {
        if self.start_open {
            self.start_open = false;
            true
        } else if self.confirm_cancel {
            self.confirm_cancel = false;
            true
        } else {
            false
        }
    }

    /// The next run to appear is the one the operator asked for, so it opens.
    pub fn follow_next(&mut self) {
        self.follow = true;
    }

    /// Something failed. It stays on screen until dismissed, because a toast is gone in seconds.
    pub fn problem(&mut self, code: &str) {
        self.problem = Some(format!("error.{code}"));
        self.problem_node.clear();
    }

    /// A start was refused before it was sent.
    fn refusal(&mut self, refusal: &Refusal) {
        self.problem = Some(refusal.key.clone());
        self.problem_node = refusal.node.clone();
        self.stale = true;
    }

    /// Reads the store when something changed, and about once a second while a run is live.
    /// A read that fails is said once and tried again every few seconds, not every frame.
    /// Returns the delay until the next scheduled refresh, if any.
    pub(crate) fn refresh(&mut self, cx: &mut Ctx) -> Option<Duration> {
        let live = self.data.as_ref().is_some_and(Data::live);
        let wait = match (&self.data, live) {
            (None, _) => Some(RETRY),
            (_, true) => Some(REFRESH),
            _ => None,
        };
        let due = match (self.read_at, wait) {
            (None, _) => true,
            (Some(at), Some(wait)) => at.elapsed() >= wait,
            (Some(_), None) => false,
        };
        if self.stale || due {
            self.stale = false;
            self.read_at = Some(Instant::now());
            match load(&cx.ws.store, cx.root, self) {
                Ok(data) => {
                    self.failed = false;
                    let shown = data.shown_id().map(str::to_owned);
                    if shown != self.last_shown {
                        // Another run is on screen: what was pending for the last one is not
                        // for this one.
                        self.confirm_cancel = false;
                        self.log_file = None;
                        self.node = None;
                        self.last_shown = shown;
                        self.last_chat_len = 0;
                        self.last_log_len = 0;
                    }
                    // Prune fold state for runs no longer in the loaded window.
                    self.folds.retain(|key, _| {
                        key.strip_prefix("run:")
                            .and_then(|rest| rest.split_once(':'))
                            .is_some_and(|(id, _)| {
                                data.shown_id() == Some(id) || data.runs.iter().any(|r| r.id == id)
                            })
                    });
                    self.data = Some(data);
                }
                Err(error) => {
                    if !self.failed {
                        cx.fail(&error);
                        self.problem(error.code());
                    }
                    self.failed = true;
                }
            }
        }
        let now_live = self.data.as_ref().is_some_and(Data::live);
        if now_live {
            Some(REFRESH)
        } else if self.data.is_none() {
            Some(RETRY)
        } else {
            None
        }
    }

    fn fold_open(&self, key: &str, default_open: bool) -> bool {
        self.folds.get(key).copied().unwrap_or(default_open)
    }

    fn toggle_fold(&mut self, key: String, default_open: bool) {
        let current = self.fold_open(&key, default_open);
        self.folds.insert(key, !current);
    }

    fn parsed_test_report(&mut self, raw: &str) -> Arc<Option<TestReport>> {
        if let Some(cached) = self.test_cache.get(raw) {
            return cached.clone();
        }
        if self.test_cache.len() >= MAX_TEST_CACHE {
            self.test_cache.clear();
        }
        let parsed = Arc::new(
            serde_json::from_str::<TestReport>(raw)
                .ok()
                .filter(|r| r.version == report::TEST),
        );
        self.test_cache.insert(raw.to_owned(), parsed.clone());
        parsed
    }

    #[cfg(test)]
    pub fn has_problem(&self, code: &str) -> bool {
        self.problem.as_deref() == Some(format!("error.{code}").as_str())
    }

    #[cfg(test)]
    pub fn set_start_choice(&mut self, task: String, flow: String) {
        self.task = Some(task);
        self.flow = Some(flow);
    }
}

/// Everything one read of the store gives.
struct Data {
    /// The newest runs, newest first, at most `State::limit`.
    runs: Vec<Run>,
    /// Every run document, and how many of all could not be read (damaged, or written by a
    /// newer SAIO). Those are left out and said so once.
    #[cfg(test)]
    total: usize,
    skipped: usize,
    tasks: Vec<Task>,
    /// Workflows that can start, and how many cannot.
    flows: Vec<WorkflowDefinition>,
    hidden_flows: usize,
    /// The first of the workflows that cannot start, with the reason, to say what to change.
    hidden_reasons: Vec<(String, Refusal)>,
    /// The run that owns the project, if any.
    active: Option<String>,
    /// The run shown: the picked one, else the newest.
    shown: Option<Run>,
    events: Vec<RunEvent>,
    approvals: Vec<Approval>,
    node: Option<String>,
    log: Log,
}

#[derive(Default)]
struct Log {
    files: Vec<LogFile>,
    shown: Option<LogFile>,
    tail: Option<Tail>,
    /// The chat the tail says, parsed when the log is read and not on every frame.
    chat: Vec<Entry>,
}

impl Data {
    fn run(&self) -> Option<&Run> {
        self.shown.as_ref()
    }

    fn shown_id(&self) -> Option<&str> {
        self.shown.as_ref().map(|run| run.id.as_str())
    }

    fn live(&self) -> bool {
        self.active.is_some()
    }
}

// ---- What the operator may do ------------------------------------------------

/// The engine acts on a run that is running or waiting. Queued and interrupted ones are not live.
pub(crate) fn is_live(run: &Run) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
}

pub fn can_cancel(run: &Run) -> bool {
    run.status.is_active() || run.status == RunStatus::Interrupted
}

/// Whether something else owns the project, so an interrupted run has to wait: another run
/// is active, or a start is preparing one that is not in the store yet.
pub fn other_active(active: Option<&str>, run: &Run, starting: bool) -> bool {
    starting || active.is_some_and(|id| id != run.id)
}

/// Another active run keeps the project, so an interrupted one waits.
pub fn can_resume(run: &Run, other_active: bool) -> bool {
    run.status == RunStatus::Interrupted && !other_active
}

pub fn can_decide(run: &Run, approval: &Approval) -> bool {
    is_live(run) && approval.status == ApprovalStatus::Pending
}

pub fn can_retry(run: &Run, node: &str) -> bool {
    is_live(run)
        && run
            .node(node)
            .is_some_and(|n| n.status == NodeStatus::Blocked)
}

/// Agents stopped at their limit can go on from the work that was kept.
pub fn can_extend(run: &Run, node: &str) -> bool {
    can_retry(run, node)
        && run.node(node).is_some_and(|n| {
            n.failure.as_deref() == Some("limit_exceeded")
                && n.agent_instances.iter().any(|a| a.stopped_at_limit)
        })
}

/// Only a node whose failure action is `await_decision` can be left out.
pub fn can_skip(run: &Run, node: &str) -> bool {
    can_retry(run, node)
        && run
            .flow_node(node)
            .is_some_and(|n| n.on_failure.action == FailureAction::AwaitDecision)
}

/// Why a start is refused: the catalog key of the reason, and the step it is about (the
/// `{node}` of the text, empty when it is about no step).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub key: String,
    pub node: String,
}

impl Refusal {
    fn plain(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            node: String::new(),
        }
    }

    /// The reason in the operator's language.
    pub fn text(&self, locale: Locale) -> String {
        locale.format(&self.key, &[("node", &self.node)])
    }
}

/// Why a workflow cannot start, before Git or any provider is asked. The rest is
/// decided by `run::prepare`, and its refusal is shown when the start is tried.
pub fn start_refusal(flow: &WorkflowDefinition, agents: &[AgentProfile]) -> Option<Refusal> {
    if flow::has_errors(&flow::validate(&FlowInput::from_definition(flow), agents)) {
        return Some(Refusal::plain("runs.refusal.flow_invalid"));
    }
    // The dynamic steps need what they read, which `run::prepare` checks the same way. The
    // message names the step and the rule, so the operator knows what to change.
    dynamic::check(&flow.nodes, agents)
        .err()
        .map(|refusal| Refusal {
            key: format!("runs.refusal.rule.{}", refusal.rule),
            node: refusal.node,
        })
}

/// Why `flow_id` cannot start right now, looking at the store without requiring a task yet.
pub fn check_flow_start(store: &Store, flow_id: &str) -> Option<Refusal> {
    let flow = match store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
        Ok(Some(flow)) => flow,
        Ok(None) => return Some(Refusal::plain("runs.refusal.flow_gone")),
        Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
    };
    let agents = store.agents().ok()?;
    start_refusal(&flow, &agents)
}

/// Why a run of `flow_id` on `task_id` cannot start now, as a catalog key, looking at the
/// project as it is at this moment. `None` when nothing stands in the way that can be seen
/// without Git: the rest is decided by `run::prepare`.
pub fn check_start(store: &Store, task_id: &str, flow_id: &str) -> Option<Refusal> {
    let task = match store.find::<Task>(crate::store::TASK, task_id) {
        Ok(Some(task)) => task,
        Ok(None) => return Some(Refusal::plain("runs.refusal.task_gone")),
        Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
    };
    if !startable(&task) {
        return Some(Refusal::plain("runs.task.done"));
    }
    check_flow_start(store, flow_id)
}

/// A task can take a new run unless it is done.
pub fn startable(task: &Task) -> bool {
    task.status != TaskStatus::Done
}

/// The workflows that can start, and for each one that cannot its name and the reason.
pub type Unstartable = Vec<(String, Refusal)>;

pub fn startable_flows(store: &Store) -> Result<(Vec<WorkflowDefinition>, Unstartable)> {
    let agents = store.agents()?;
    let mut ok = Vec::new();
    let mut no = Vec::new();
    for flow in store.flows()? {
        match start_refusal(&flow, &agents) {
            None => ok.push(flow),
            Some(refusal) => no.push((flow.name, refusal)),
        }
    }
    Ok((ok, no))
}

/// Picks an enabled agent profile to own a newly created workflow thread: first an enabled agent
/// referenced by `flow_id`, falling back to any enabled agent in the project.
pub(crate) fn preferred_thread_profile(store: &Store, flow_id: &str) -> Option<String> {
    let agents = store.agents().ok()?;
    let enabled: Vec<&AgentProfile> = agents.iter().filter(|a| a.enabled).collect();
    if enabled.is_empty() {
        return None;
    }
    if let Ok(Some(flow)) = store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
        for node in &flow.nodes {
            if let Some(pid) = node.profile_id.as_deref()
                && enabled.iter().any(|a| a.id == pid)
            {
                return Some(pid.to_owned());
            }
        }
    }
    enabled.first().map(|a| a.id.clone())
}

// ---- Words -----------------------------------------------------------------

fn status_key(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Running => "running",
        RunStatus::AwaitingApproval => "awaiting_approval",
        RunStatus::Interrupted => "interrupted",
        RunStatus::Succeeded => "succeeded",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
    }
}

fn node_status_key(status: NodeStatus) -> &'static str {
    match status {
        NodeStatus::Pending => "pending",
        NodeStatus::Ready => "ready",
        NodeStatus::Running => "running",
        NodeStatus::AwaitingApproval => "awaiting_approval",
        NodeStatus::AwaitingAnswer => "awaiting_answer",
        NodeStatus::AwaitingResume => "awaiting_resume",
        NodeStatus::Succeeded => "succeeded",
        NodeStatus::Failed => "failed",
        NodeStatus::Skipped => "skipped",
        NodeStatus::Blocked => "blocked",
    }
}

fn actor_key(actor: Actor) -> &'static str {
    match actor {
        Actor::Operator => "operator",
        Actor::Agent => "agent",
        Actor::System => "system",
    }
}

fn event_key(kind: EventKind) -> &'static str {
    match kind {
        EventKind::RunCreated => "run_created",
        EventKind::RunStarted => "run_started",
        EventKind::RunResumed => "run_resumed",
        EventKind::RunInterrupted => "run_interrupted",
        EventKind::AgentPaused => "agent_paused",
        EventKind::AgentResumed => "agent_resumed",
        EventKind::RunSucceeded => "run_succeeded",
        EventKind::RunFailed => "run_failed",
        EventKind::RunCancelled => "run_cancelled",
        EventKind::NodeStarted => "node_started",
        EventKind::NodeSucceeded => "node_succeeded",
        EventKind::NodeFailed => "node_failed",
        EventKind::NodeRetried => "node_retried",
        EventKind::NodeBlocked => "node_blocked",
        EventKind::NodeSkipped => "node_skipped",
        EventKind::Rework => "rework",
        EventKind::ApprovalRequested => "approval_requested",
        EventKind::ApprovalApproved => "approval_approved",
        EventKind::ApprovalRejected => "approval_rejected",
        EventKind::ApprovalExpired => "approval_expired",
        EventKind::ApprovalWithdrawn => "approval_withdrawn",
        EventKind::BudgetWarning => "budget_warning",
        EventKind::BudgetExceeded => "budget_exceeded",
        EventKind::Warning => "warning",
        EventKind::Drift => "drift",
        EventKind::Reconciled => "reconciled",
        EventKind::BranchPushed => "branch_pushed",
        EventKind::PullRequestOpened => "pull_request_opened",
        EventKind::QuestionAsked => "question_asked",
        EventKind::QuestionAnswered => "question_answered",
        EventKind::LimitExtended => "limit_extended",
        EventKind::QuestionDeclined => "question_declined",
    }
}

/// The translation of `<prefix>.<code>`, or the code itself for one this version does not
/// know, such as a code a newer SAIO wrote to the project.
pub(crate) fn lookup(locale: Locale, prefix: &str, code: &str) -> String {
    let key = format!("{prefix}.{code}");
    let text = locale.text(&key);
    if text == key {
        logs::plain(code)
    } else {
        text.to_owned()
    }
}

/// What an event's detail says: a code to translate, or a number the kind gives a meaning.
fn event_detail(locale: Locale, kind: EventKind, detail: &str) -> String {
    if detail.parse::<u32>().is_ok() {
        let key = match kind {
            EventKind::NodeRetried => "runs.note.attempt",
            EventKind::Rework => "runs.note.loop",
            EventKind::NodeFailed => "runs.note.command",
            EventKind::LimitExtended => "runs.note.extended",
            _ => return detail.to_owned(),
        };
        return locale.format(key, &[("n", detail)]);
    }
    match kind {
        EventKind::ApprovalRequested => lookup(locale, "runs.approval", detail),
        EventKind::NodeFailed
        | EventKind::NodeBlocked
        | EventKind::NodeSkipped
        | EventKind::RunFailed
        | EventKind::RunCancelled => lookup(locale, "runs.code", detail),
        _ => lookup(locale, "runs.note", detail),
    }
}

pub(crate) fn run_tone(status: RunStatus) -> Tone {
    match status {
        RunStatus::Queued | RunStatus::Cancelled => Tone::Neutral,
        RunStatus::Running => Tone::Info,
        RunStatus::AwaitingApproval | RunStatus::Interrupted => Tone::Warning,
        RunStatus::Succeeded => Tone::Success,
        RunStatus::Failed => Tone::Danger,
    }
}

pub(crate) fn status_label(locale: Locale, status: RunStatus) -> String {
    lookup(locale, "runs.status", status_key(status))
}

pub(crate) fn format_money(usd: f64) -> String {
    money(usd)
}

pub(crate) fn format_minute(iso: &str) -> String {
    minute(iso)
}

pub(crate) fn node_tone(status: NodeStatus) -> Tone {
    match status {
        NodeStatus::Pending | NodeStatus::Skipped => Tone::Neutral,
        NodeStatus::Ready | NodeStatus::Running => Tone::Info,
        NodeStatus::AwaitingApproval | NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume => {
            Tone::Warning
        }
        NodeStatus::Succeeded => Tone::Success,
        NodeStatus::Failed | NodeStatus::Blocked => Tone::Danger,
    }
}

/// `2026-05-01T12:30:45Z` as `2026-05-01 12:30`.
fn minute(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

/// `2026-05-01T12:30:45Z` as `12:30:45`.
fn clock(iso: &str) -> String {
    iso.get(11..19).unwrap_or(iso).to_owned()
}

fn money(usd: f64) -> String {
    format!("${usd:.2}")
}

fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

/// The cost a run may reach: the flow's own budget can only tighten the project's.
fn cost_limit(run: &Run) -> f64 {
    run.budget
        .max_cost_per_task
        .min(run.flow.settings.budget_usd)
}

/// A client other than Claude Code does not report its cost.
fn reports_cost(provider: &str) -> bool {
    provider == "claude-code"
}

fn cost_unreported(run: &Run) -> bool {
    run.flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Agent)
        .filter_map(|n| {
            run.profiles
                .iter()
                .find(|p| Some(&p.id) == n.profile_id.as_ref())
        })
        .any(|p| !reports_cost(&p.model_policy.provider))
}

/// The step to show a log for when the operator has not picked one: the one that is
/// running, else one that needs attention, else the last that finished.
fn default_node(run: &Run) -> Option<String> {
    let first = |status| run.nodes.iter().find(|n| n.status == status);
    first(NodeStatus::Running)
        .or_else(|| first(NodeStatus::Blocked))
        .or_else(|| first(NodeStatus::AwaitingApproval))
        .or_else(|| first(NodeStatus::AwaitingAnswer))
        .or_else(|| first(NodeStatus::AwaitingResume))
        .or_else(|| {
            run.nodes
                .iter()
                .rev()
                .find(|n| n.round > 0 || n.launched > 0)
        })
        .map(|n| n.node_id.clone())
}

// ---- Reading ---------------------------------------------------------------

fn load(store: &Store, root: &Path, state: &State) -> Result<Data> {
    let (mut data, hidden) = store.snapshot(|store| {
        let recent = store.recent_runs(state.limit)?;
        let active = store.active_run()?.map(|run| run.id);
        // The picked run may be older than the history reads, so it is read by its id.
        let picked = state.selected.as_ref().and_then(|id| {
            let listed = recent.runs.iter().find(|r| r.id == *id).cloned();
            listed.or_else(|| store.find::<Run>(crate::store::RUN, id).ok().flatten())
        });
        let shown = picked.or_else(|| recent.runs.first().cloned());
        let (mut skipped, mut events, mut approvals) = (recent.skipped, Vec::new(), Vec::new());
        if let Some(run) = &shown {
            let (found, bad) = store.events_lenient(&run.id)?;
            (events, skipped) = (found, skipped + bad);
            let (found, bad) = store.approvals_lenient(&run.id)?;
            (approvals, skipped) = (found, skipped + bad);
        }
        let (flows, hidden) = startable_flows(store)?;
        let data = Data {
            runs: recent.runs,
            #[cfg(test)]
            total: recent.total,
            skipped,
            tasks: store.tasks()?,
            flows,
            hidden_flows: 0,
            hidden_reasons: Vec::new(),
            active,
            shown,
            events,
            approvals,
            node: None,
            log: Log::default(),
        };
        Ok((data, hidden))
    })?;
    data.hidden_flows = hidden.len();
    data.hidden_reasons = hidden.into_iter().take(MAX_HIDDEN_SHOWN).collect();
    if let Some(run) = data.run() {
        let node = state
            .node
            .clone()
            .filter(|id| run.node(id).is_some())
            .or_else(|| default_node(run));
        let log = match &node {
            Some(node) => read_log(root, &run.id, node, state.log_file.as_ref()),
            None => Log::default(),
        };
        data.node = node;
        data.log = log;
    }
    Ok(data)
}

fn read_log(root: &Path, run_id: &str, node: &str, wanted: Option<&LogFile>) -> Log {
    let files = logs::files(root, run_id, node);
    let shown = wanted
        .filter(|f| files.contains(f))
        .or_else(|| files.last())
        .cloned();
    let tail = shown
        .as_ref()
        .and_then(|file| logs::tail(root, run_id, node, file));
    let chat = tail
        .as_ref()
        .map(|tail| transcript::parse(&tail.raw))
        .unwrap_or_default();
    Log {
        files,
        shown,
        tail,
        chat,
    }
}

// ---- Actions & tabs --------------------------------------------------------

/// What an interaction asked for; applied to state and dispatched to the runner.
#[derive(Debug, PartialEq)]
pub enum Act {
    #[cfg(test)]
    Select(String),
    Node(String),
    Log(LogFile),
    Start,
    /// Read more of the older runs.
    #[cfg(test)]
    Older,
    Send(Command),
    AskCancel,
    KeepRun,
    Dismiss,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InspectorTab {
    #[default]
    Overview,
    Log,
    Events,
}

impl InspectorTab {
    const ALL: [Self; 3] = [Self::Overview, Self::Log, Self::Events];

    fn key(self) -> &'static str {
        match self {
            Self::Overview => "runs.tab.overview",
            Self::Log => "runs.tab.log",
            Self::Events => "runs.tab.events",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Log => 1,
            Self::Events => 2,
        }
    }

    fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Self::Overview)
    }
}

/// The part of a run's detail that is shown under its header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Overview,
    Agent,
    Log,
    Events,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Overview, Tab::Agent, Tab::Log, Tab::Events];

    fn key(self) -> &'static str {
        match self {
            Tab::Overview => "runs.tab.overview",
            Tab::Agent => "runs.tab.agent",
            Tab::Log => "runs.tab.log",
            Tab::Events => "runs.tab.events",
        }
    }

    fn index(self) -> usize {
        match self {
            Tab::Overview => 0,
            Tab::Agent => 1,
            Tab::Log => 2,
            Tab::Events => 3,
        }
    }

    fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Tab::Overview)
    }
}

/// The tasks and workflows the start form offers, as (id, name).
type Options = Vec<(String, String)>;

/// Makes a pick valid: the stored id if it is still in `options`, else the first.
pub(super) fn pick(current: &Option<String>, options: &[(String, String)]) -> usize {
    options
        .iter()
        .position(|(id, _)| Some(id) == current.as_ref())
        .unwrap_or(0)
}

/// What the start form offers. The picks are kept valid on every render, so a start that comes
/// from the form always has a task and a workflow that still exist.
fn start_options(state: &mut State, data: &Data) -> (Options, Options) {
    let tasks: Options = data
        .tasks
        .iter()
        .filter(|t| startable(t))
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();
    let flows: Options = data
        .flows
        .iter()
        .map(|f| (f.id.clone(), f.name.clone()))
        .collect();
    for (current, options) in [(&mut state.task, &tasks), (&mut state.flow, &flows)] {
        if !options.is_empty() {
            *current = Some(options[pick(current, options)].0.clone());
        }
    }
    (tasks, flows)
}

// ---- Pure presentation helpers (single source of truth for UI & tests) -----

/// Whether a step left anything to read: plan items, or a report that is not blank.
fn has_output(state: &NodeState) -> bool {
    !state.items.is_empty() || state.reports.iter().any(|r| !r.trim().is_empty())
}

/// The steps whose output stands for what `deps` produced: a dependency that produced something,
/// or else the steps behind it, the way the prompt of a step reads its ancestors.
fn sources<'a>(run: &'a Run, deps: &[String]) -> Vec<&'a NodeState> {
    fn walk<'a>(
        run: &'a Run,
        deps: &[String],
        seen: &mut Vec<String>,
        out: &mut Vec<&'a NodeState>,
    ) {
        for dep in deps {
            if seen.contains(dep) {
                continue;
            }
            seen.push(dep.clone());
            match run.node(dep) {
                Some(state) if has_output(state) => out.push(state),
                _ => {
                    if let Some(node) = run.flow.nodes.iter().find(|n| n.id == *dep) {
                        walk(run, &node.depends_on, seen, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(run, deps, &mut Vec::new(), &mut out);
    out
}

/// A plan item's description as plain text, cut at `SHOWN_DESCRIPTION` characters, and whether
/// it was cut.
fn bounded_description(text: &str) -> (String, bool) {
    let head: String = text.chars().take(SHOWN_DESCRIPTION).collect();
    let lines: Vec<String> = head.lines().map(logs::plain).collect();
    (lines.join("\n"), text.chars().count() > SHOWN_DESCRIPTION)
}

/// Clean plain-text header notices for up to `FAILURE_NOTICES` failing/blocked steps, plus an
/// optional overflow note.
pub(crate) fn header_failure_notices(locale: Locale, run: &Run) -> (Vec<String>, Option<String>) {
    let failing: Vec<(&NodeState, &String)> = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Blocked | NodeStatus::Failed))
        .filter_map(|n| n.failure.as_ref().map(|code| (n, code)))
        .collect();
    let notices = failing
        .iter()
        .take(FAILURE_NOTICES)
        .map(|(node, code)| {
            locale.format(
                "runs.failure.node",
                &[
                    ("node", &logs::plain(&node.node_id)),
                    ("cause", &lookup(locale, "runs.code", code)),
                ],
            )
        })
        .collect();
    let more = (failing.len() > FAILURE_NOTICES).then(|| {
        let count = (failing.len() - FAILURE_NOTICES).to_string();
        locale.format("runs.failure.more", &[("count", &count)])
    });
    (notices, more)
}

fn header_meta_text(locale: Locale, run: &Run) -> String {
    let mut meta = vec![format!(
        "{}: {}",
        locale.text("runs.meta.started"),
        minute(&run.created_at)
    )];
    if let Some(at) = &run.finished_at {
        meta.push(format!(
            "{}: {}",
            locale.text("runs.meta.finished"),
            minute(at)
        ));
    }
    if !run.branch.is_empty() {
        meta.push(format!(
            "{}: {}",
            locale.text("runs.meta.branch"),
            run.branch
        ));
    }
    if !run.base_commit.is_empty() {
        let base: String = run.base_commit.chars().take(10).collect();
        meta.push(format!("{}: {base}", locale.text("runs.meta.base")));
    }
    meta.join(" · ")
}

pub(crate) struct PlanItemView {
    pub(crate) fold_key: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) cut_note: Option<String>,
    pub(crate) paths_line: Option<String>,
}

pub(crate) enum ApprovalBlock {
    Plan {
        heading: String,
        summary: Option<String>,
        items: Vec<PlanItemView>,
        more_items: Option<String>,
    },
    RawReport {
        node_heading: String,
        fold_key: String,
        raw_label: String,
        raw_text: String,
    },
    MoreReports(String),
}

pub(crate) struct ApprovalSubjectView {
    pub(crate) pr_title: Option<String>,
    pub(crate) step_line: Option<String>,
    pub(crate) blocks: Vec<ApprovalBlock>,
    pub(crate) no_output: Option<String>,
    pub(crate) budget_used: Option<String>,
}

fn build_plan_block(
    locale: Locale,
    node_id: &str,
    summary: Option<&str>,
    items: &[(&str, &str, &[String])],
    key_prefix: &str,
) -> ApprovalBlock {
    let clean_node = logs::plain(node_id);
    let heading = locale.format("runs.approvals.plan", &[("node", &clean_node)]);
    let summary = summary.map(logs::plain);
    let max_desc = SHOWN_DESCRIPTION.to_string();
    let built_items = items
        .iter()
        .take(MAX_PLAN_ITEMS)
        .enumerate()
        .map(|(n, (title, description, paths))| {
            let clean_title: String = format!("{}. {}", n + 1, logs::plain(title))
                .chars()
                .take(SHOWN_TITLE)
                .collect();
            let (desc, cut) = bounded_description(description);
            let cut_note = cut.then(|| locale.format("runs.text.cut", &[("count", &max_desc)]));
            let paths_line = (!paths.is_empty()).then(|| {
                let list: Vec<String> = paths.iter().map(|p| logs::plain(p)).collect();
                locale.format("runs.approvals.item_paths", &[("paths", &list.join(", "))])
            });
            PlanItemView {
                fold_key: format!("{key_prefix}:item:{n}"),
                title: clean_title,
                description: desc,
                cut_note,
                paths_line,
            }
        })
        .collect();
    let more_items = (items.len() > MAX_PLAN_ITEMS).then(|| {
        let count = (items.len() - MAX_PLAN_ITEMS).to_string();
        locale.format("runs.approvals.more_items", &[("count", &count)])
    });
    ApprovalBlock::Plan {
        heading,
        summary,
        items: built_items,
        more_items,
    }
}

pub(crate) fn build_approval_subject(
    locale: Locale,
    run: &Run,
    approval: &Approval,
) -> ApprovalSubjectView {
    let mut view = ApprovalSubjectView {
        pr_title: None,
        step_line: None,
        blocks: Vec::new(),
        no_output: None,
        budget_used: None,
    };

    match approval.action {
        ApprovalAction::OpenPullRequest => {
            let title = logs::plain(&run.task.title);
            view.pr_title = Some(locale.format("runs.approvals.pr_title", &[("title", &title)]));
        }
        ApprovalAction::Budget | ApprovalAction::Push => {}
        ApprovalAction::Gate | ApprovalAction::StartNode => {
            if let Some(node) = approval
                .node_id
                .as_ref()
                .and_then(|id| run.flow.nodes.iter().find(|n| n.id == *id))
            {
                if approval.action == ApprovalAction::StartNode {
                    let kind = lookup(locale, "workflows.kind", node.kind.key());
                    let agent = node
                        .profile_id
                        .as_ref()
                        .and_then(|id| run.profiles.iter().find(|p| p.id == *id))
                        .map_or(String::new(), |p| format!(" ({})", logs::plain(&p.name)));
                    view.step_line = Some(locale.format(
                        "runs.approvals.step",
                        &[("kind", &format!("{kind}{agent}"))],
                    ));
                }
                let mut drawn = false;
                for src in sources(run, &node.depends_on) {
                    let base = format!("run:{}:ap:{}:{}", run.id, approval.id, src.node_id);
                    if !src.items.is_empty() {
                        let items: Vec<(&str, &str, &[String])> = src
                            .items
                            .iter()
                            .map(|i| (i.title.as_str(), i.description.as_str(), i.paths.as_slice()))
                            .collect();
                        view.blocks.push(build_plan_block(
                            locale,
                            &src.node_id,
                            None,
                            &items,
                            &base,
                        ));
                        drawn = true;
                        continue;
                    }
                    let reports: Vec<&String> = src
                        .reports
                        .iter()
                        .filter(|r| !r.trim().is_empty())
                        .collect();
                    for (n, text) in reports.iter().take(SHOWN_REPORTS).enumerate() {
                        let rep_key = format!("{base}:rep:{n}");
                        if let Ok(Report::Plan(plan)) = report::validate(report::PLAN, text) {
                            let items: Vec<(&str, &str, &[String])> = plan
                                .items
                                .iter()
                                .map(|i| {
                                    (i.title.as_str(), i.description.as_str(), i.paths.as_slice())
                                })
                                .collect();
                            view.blocks.push(build_plan_block(
                                locale,
                                &src.node_id,
                                Some(&plan.summary),
                                &items,
                                &rep_key,
                            ));
                        } else {
                            view.blocks.push(ApprovalBlock::RawReport {
                                node_heading: logs::plain(&src.node_id),
                                fold_key: rep_key,
                                raw_label: locale.text("runs.approvals.raw").to_owned(),
                                raw_text: (*text).clone(),
                            });
                        }
                    }
                    if reports.len() > SHOWN_REPORTS {
                        let count = (reports.len() - SHOWN_REPORTS).to_string();
                        view.blocks.push(ApprovalBlock::MoreReports(
                            locale.format("runs.approvals.more_reports", &[("count", &count)]),
                        ));
                    }
                    if !reports.is_empty() {
                        drawn = true;
                    }
                }
                if !drawn && !node.depends_on.is_empty() {
                    view.no_output = Some(locale.text("runs.approvals.no_output").to_owned());
                }
            }
        }
    }

    if matches!(
        approval.action,
        ApprovalAction::Budget | ApprovalAction::OpenPullRequest | ApprovalAction::Push
    ) {
        view.budget_used = Some(locale.format(
            "runs.approvals.budget_used",
            &[
                ("used", &money(run.totals.cost_usd)),
                ("limit", &money(cost_limit(run))),
            ],
        ));
    }

    view
}

struct DynamicStepView {
    node_id: String,
    decision: Option<String>,
    items_header: Option<String>,
    items: Vec<String>,
    more_items: Option<String>,
    skipped: Option<String>,
}

fn build_dynamic_steps(locale: Locale, run: &Run) -> Vec<DynamicStepView> {
    let shown =
        |text: &str, max: usize| -> String { logs::plain(text).chars().take(max).collect() };
    run.nodes
        .iter()
        .filter(|n| n.decision.is_some() || !n.items.is_empty() || n.skip_reason.is_some())
        .map(|node| {
            let decision = node.decision.as_ref().map(|d| {
                let choice = shown(&d.choice, SHOWN_TITLE);
                match d.count {
                    Some(count) => locale.format(
                        "runs.dynamic.decision_count",
                        &[("choice", &choice), ("count", &count.to_string())],
                    ),
                    None => locale.format("runs.dynamic.decision", &[("choice", &choice)]),
                }
            });
            let (items_header, items, more_items) = if node.items.is_empty() {
                (None, Vec::new(), None)
            } else {
                let count = node.items.len().to_string();
                let header = locale.format("runs.dynamic.items", &[("count", &count)]);
                let listed = node
                    .items
                    .iter()
                    .take(SHOWN_ITEMS)
                    .enumerate()
                    .map(|(n, item)| format!("{}. {}", n + 1, shown(&item.title, SHOWN_TITLE)))
                    .collect();
                let more = node.items.len().saturating_sub(SHOWN_ITEMS);
                let more_line = (more > 0).then(|| {
                    let count = more.to_string();
                    locale.format("runs.dynamic.more", &[("count", &count)])
                });
                (Some(header), listed, more_line)
            };
            let skipped = node.skip_reason.as_ref().map(|reason| {
                let reason = lookup(locale, "runs.code", reason);
                locale.format("runs.dynamic.skipped", &[("reason", &reason)])
            });
            DynamicStepView {
                node_id: node.node_id.clone(),
                decision,
                items_header,
                items,
                more_items,
                skipped,
            }
        })
        .collect()
}

fn test_step_finished(node: &NodeState) -> bool {
    matches!(
        node.status,
        NodeStatus::Succeeded | NodeStatus::Failed | NodeStatus::Blocked
    )
}

pub(crate) fn format_raw_report_lines(raw: &str) -> (Vec<String>, bool) {
    let pretty = serde_json::from_str::<serde_json::Value>(raw)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| raw.to_owned());
    let total = pretty.lines().count();
    let lines = pretty
        .lines()
        .take(SHOWN_RAW_LINES)
        .map(logs::plain)
        .collect();
    (lines, total > SHOWN_RAW_LINES)
}

// ---- Actions application ---------------------------------------------------

/// Applies what an interaction asked for. Commands go to the runner, which answers with notices.
pub fn apply(state: &mut State, cx: &mut Ctx, act: Act) {
    match act {
        #[cfg(test)]
        Act::Select(id) => {
            state.selected = Some(id);
            state.node = None;
            state.log_file = None;
            state.confirm_cancel = false;
            state.stale = true;
        }
        Act::Node(id) => {
            // Picking a step is asking what its agent is doing.
            state.tab = Tab::Agent;
            state.node = Some(id);
            state.log_file = None;
            state.stale = true;
        }
        Act::Log(file) => {
            state.log_file = Some(file);
            state.stale = true;
        }
        Act::Dismiss => state.problem = None,
        #[cfg(test)]
        Act::Older => {
            state.limit += HISTORY;
            state.stale = true;
        }
        Act::AskCancel => state.confirm_cancel = true,
        Act::KeepRun => state.confirm_cancel = false,
        Act::Send(command) => {
            state.confirm_cancel = false;
            state.stale = true;
            match cx.runner {
                Some(runner) => runner.send(command),
                None => cx.fail(&Error::Validation("invalid_state")),
            }
        }
        Act::Start => {
            let (Some(task), Some(flow)) = (state.task.clone(), state.flow.clone()) else {
                return;
            };
            // What the form shows may be older than the project: look again at the click.
            if let Some(reason) = check_start(&cx.ws.store, &task, &flow) {
                cx.toasts.push(reason.text(cx.locale), Tone::Danger);
                state.refusal(&reason);
                return;
            }
            let started = match cx.runner {
                Some(runner) => runner.start(&task, &flow),
                None => Err(Error::Validation("invalid_state")),
            };
            match started {
                Ok(()) => {
                    state.problem = None;
                    state.follow = true;
                }
                Err(error) => {
                    cx.fail(&error);
                    state.problem(error.code());
                    state.stale = true;
                }
            }
        }
    }
}

fn dispatch_act(app: &mut SaioApp, root: &Path, act: Act, cx: &mut Context<SaioApp>) {
    let Some(idx) = app.entry_index(root) else {
        return;
    };
    let locale = app.locale;
    let toasts = &mut app.toasts;
    let entry = &mut app.projects[idx];
    let ProjectEntry {
        root: project_root,
        runner,
        mode,
        screens,
        ..
    } = entry;
    let Mode::Project(ws) = mode else {
        return;
    };
    let mut ctx = Ctx {
        ws,
        locale,
        toasts,
        root: project_root,
        runner: runner.as_ref(),
    };
    apply(&mut screens.runs, &mut ctx, act);
    cx.notify();
}

// ---- GPUI Screen -----------------------------------------------------------

/// Ensures GPUI inputs (question textareas, limit extend steppers, resizable split) stay in
/// sync with the current run snapshot without recreating them on every render.
fn sync_entities(app: &mut SaioApp, index: usize, window: &mut Window, cx: &mut Context<SaioApp>) {
    let root = app.projects[index].root.clone();

    if app.projects[index].screens.runs.split.is_none() {
        app.projects[index].screens.runs.split = Some(cx.new(|_| ResizableState::default()));
    }

    let Some(run) = app.projects[index]
        .screens
        .runs
        .data
        .as_ref()
        .and_then(Data::run)
        .cloned()
    else {
        return;
    };

    // Prune drafts & textarea entities for answered or gone questions on this run.
    let run_id_for_q = run.id.clone();
    let active_questions: Vec<AnswerKey> = run
        .nodes
        .iter()
        .filter(|node| node.status == NodeStatus::AwaitingAnswer)
        .flat_map(|node| {
            let run_id = run_id_for_q.clone();
            let node_id = node.node_id.clone();
            let round = node.round;
            node.agent_instances
                .iter()
                .enumerate()
                .filter_map(move |(i, inst)| {
                    inst.question.as_ref()?;
                    Some((
                        run_id.clone(),
                        node_id.clone(),
                        QuestionTarget {
                            instance: i as u32,
                            round,
                            question: inst.question_id,
                        },
                    ))
                })
        })
        .collect();

    {
        let runs = &mut app.projects[index].screens.runs;
        runs.answers
            .retain(|k, _| k.0 != run.id || active_questions.contains(k));
        runs.answer_inputs
            .retain(|k, _| k.0 == run.id && active_questions.contains(k));
    }

    for key in active_questions {
        let exists = app.projects[index]
            .screens
            .runs
            .answer_inputs
            .contains_key(&key);
        if exists {
            continue;
        }
        let initial = app.projects[index]
            .screens
            .runs
            .answers
            .entry(key.clone())
            .or_default()
            .clone();
        let placeholder = app.locale.text("runs.questions.answer").to_owned();
        let entity = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let root_sub = root.to_path_buf();
        let key_sub = key.clone();
        let sub = cx.subscribe(&entity, move |app, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let text = input.read(cx).value().to_string();
                if let Some(idx) = app.entry_index(&root_sub) {
                    app.projects[idx]
                        .screens
                        .runs
                        .answers
                        .insert(key_sub.clone(), text);
                    cx.notify();
                }
            }
        });
        let runs = &mut app.projects[index].screens.runs;
        runs.answer_inputs.insert(key, (entity, sub));
    }

    // Sync limit-extension NumberInputs for blocked limit_exceeded nodes.
    let active_extends: Vec<ExtendKey> = run
        .nodes
        .iter()
        .filter(|node| can_extend(&run, &node.node_id))
        .map(|node| (run.id.clone(), node.node_id.clone()))
        .collect();

    app.projects[index]
        .screens
        .runs
        .extend_inputs
        .retain(|k, _| active_extends.contains(k));

    for key in active_extends {
        let exists = app.projects[index]
            .screens
            .runs
            .extend_inputs
            .contains_key(&key);
        if exists {
            continue;
        }
        let val = *app.projects[index]
            .screens
            .runs
            .extend
            .entry(key.clone())
            .or_insert(EXTEND_BY);
        let entity = cx.new(|cx| InputState::new(window, cx).default_value(val.to_string()));
        let root_change = root.to_path_buf();
        let key_change = key.clone();
        let sub_change = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let raw = input.read(cx).value().to_string();
                    if let Ok(parsed) = raw.trim().parse::<u32>() {
                        let clamped = parsed.clamp(1, MAX_LIMIT_EXTENSION);
                        if let Some(idx) = app.entry_index(&root_change) {
                            app.projects[idx]
                                .screens
                                .runs
                                .extend
                                .insert(key_change.clone(), clamped);
                            cx.notify();
                        }
                    }
                }
                InputEvent::Blur => {
                    if let Some(idx) = app.entry_index(&root_change) {
                        let stored = *app.projects[idx]
                            .screens
                            .runs
                            .extend
                            .entry(key_change.clone())
                            .or_insert(EXTEND_BY);
                        let raw = input.read(cx).value().to_string();
                        let next = raw
                            .trim()
                            .parse::<u32>()
                            .map(|v| v.clamp(1, MAX_LIMIT_EXTENSION))
                            .unwrap_or(stored);
                        app.projects[idx]
                            .screens
                            .runs
                            .extend
                            .insert(key_change.clone(), next);
                        let canonical = next.to_string();
                        if raw != canonical {
                            input.update(cx, |state, cx| {
                                state.set_value(canonical, window, cx);
                            });
                        }
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        let root_step = root.to_path_buf();
        let key_step = key.clone();
        let sub_step = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = event;
                let Some(idx) = app.entry_index(&root_step) else {
                    return;
                };
                let current = *app.projects[idx]
                    .screens
                    .runs
                    .extend
                    .entry(key_step.clone())
                    .or_insert(EXTEND_BY);
                let next = match action {
                    StepAction::Increment => current.saturating_add(10).min(MAX_LIMIT_EXTENSION),
                    StepAction::Decrement => current.saturating_sub(10).max(1),
                };
                app.projects[idx]
                    .screens
                    .runs
                    .extend
                    .insert(key_step.clone(), next);
                input.update(cx, |state, cx| {
                    state.set_value(next.to_string(), window, cx);
                });
                cx.notify();
            },
        );
        let runs = &mut app.projects[index].screens.runs;
        runs.extend_inputs
            .insert(key, (entity, [sub_change, sub_step]));
    }

    // Auto-scroll live transcript/log to the bottom when new output arrives.
    let runs = &mut app.projects[index].screens.runs;
    if let Some(data) = &runs.data {
        let running = data
            .node
            .as_deref()
            .and_then(|n| run.node(n))
            .is_some_and(|n| n.status == NodeStatus::Running);
        let chat_len = data.log.chat.len();
        if running && chat_len > runs.last_chat_len {
            runs.chat_scroll.scroll_to_bottom();
        }
        runs.last_chat_len = chat_len;

        let log_len = data.log.tail.as_ref().map_or(0, |t| t.lines.len());
        if running && log_len > runs.last_log_len {
            runs.log_scroll.scroll_to_bottom();
        }
        runs.last_log_len = log_len;
    }
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();

    // Refresh store snapshot if stale or due.
    let next_wait = {
        let toasts = &mut app.toasts;
        let entry = &mut app.projects[index];
        let ProjectEntry {
            root: project_root,
            runner,
            mode,
            screens,
            ..
        } = entry;
        match mode {
            Mode::Project(ws) => {
                let mut ctx = Ctx {
                    ws,
                    locale,
                    toasts,
                    root: project_root,
                    runner: runner.as_ref(),
                };
                screens.runs.refresh(&mut ctx)
            }
            _ => None,
        }
    };

    // If initial load failed (`data.is_none()`), schedule a one-shot retry timer.
    let needs_retry_timer = app.projects[index].screens.runs.data.is_none();
    if needs_retry_timer && app.projects[index].screens.runs.retry_task.is_none() {
        let wait = next_wait.unwrap_or(RETRY);
        let root_retry = root.to_path_buf();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(idx) = app.entry_index(&root_retry) {
                    app.projects[idx].screens.runs.retry_task = None;
                    cx.notify();
                }
            });
        });
        app.projects[index].screens.runs.retry_task = Some(task);
    } else if !needs_retry_timer {
        app.projects[index].screens.runs.retry_task = None;
    }

    // Keep start-form task/workflow picks valid on every render.
    let start_opts = {
        let runs = &mut app.projects[index].screens.runs;
        let data = runs.data.take();
        let opts = data.as_ref().map(|d| start_options(runs, d));
        runs.data = data;
        opts
    };

    sync_entities(app, index, window, cx);

    let starting = app.projects[index]
        .runner
        .as_ref()
        .is_some_and(Runner::starting);
    let has_runner = app.projects[index].runner.is_some();
    let has_data = app.projects[index].screens.runs.data.is_some();
    let start_open = app.projects[index].screens.runs.start_open;
    let problem = app.projects[index].screens.runs.problem.clone();
    let problem_node = app.projects[index].screens.runs.problem_node.clone();
    let s = theme::surfaces(cx);

    let mut page = v_flex().relative().size_full().bg(s.canvas);

    if !has_data {
        if let Some(key) = problem {
            page = page.child(render_problem_banner(
                &key,
                &problem_node,
                &root,
                locale,
                cx,
            ));
        }
        return page.into_any_element();
    }

    let (skipped, runs_empty, run_opt) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (data.skipped, data.runs.is_empty(), data.run().cloned())
    };

    if let Some(run) = run_opt.filter(|_| !runs_empty) {
        let (active_id, confirm_cancel, tab, inspector_tab) = {
            let runs = &app.projects[index].screens.runs;
            (
                runs.data.as_ref().and_then(|d| d.active.clone()),
                runs.confirm_cancel,
                runs.tab,
                runs.inspector_tab,
            )
        };
        let others = other_active(active_id.as_deref(), &run, starting);
        let inspector_open = app.inspector_open;

        let top_bar = render_run_top_bar(
            &run,
            confirm_cancel,
            others,
            starting,
            inspector_open,
            &root,
            locale,
            cx,
        );

        let stream_pane = render_stream_column(
            app,
            index,
            &run,
            &root,
            locale,
            problem.as_deref(),
            &problem_node,
            skipped,
            confirm_cancel,
            inspector_open,
            tab,
            cx,
        );

        let workspace: AnyElement = if inspector_open {
            let split_state = app.projects[index]
                .screens
                .runs
                .split
                .clone()
                .expect("split initialized in sync_entities");
            let inspector_pane =
                render_inspector_pane(app, index, &run, &root, locale, inspector_tab, cx);
            let initial_inspector_width = app.inspector_width;
            let app_handle = cx.entity().clone();
            h_resizable("runs-inspector-split")
                .with_state(&split_state)
                .on_resize(move |state, _window, cx| {
                    let st = state.read(cx);
                    if !st.is_resizing()
                        && let Some(right) = st.sizes().get(1)
                    {
                        let width: f32 = (*right).into();
                        app_handle.update(cx, |app, cx| {
                            app.remember_inspector_width(width);
                            cx.notify();
                        });
                    }
                })
                .child(resizable_panel().child(stream_pane))
                .child(
                    resizable_panel()
                        .size(px(initial_inspector_width))
                        .size_range(px(*INSPECTOR_RANGE.start())..px(*INSPECTOR_RANGE.end()))
                        .child(inspector_pane),
                )
                .into_any_element()
        } else {
            stream_pane
        };

        page = page
            .child(top_bar)
            .child(div().flex_1().min_h_0().w_full().child(workspace));
    } else {
        let root_home = root.to_path_buf();
        let cta = has_runner.then(|| {
            Button::new("runs-empty-start")
                .primary()
                .small()
                .icon(theme::icon::PLAY)
                .label(locale.text("runs.start.button").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.open_new_workflow(root_home.clone(), cx);
                }))
                .into_any_element()
        });
        if let Some(key) = problem {
            page = page.child(render_problem_banner(
                &key,
                &problem_node,
                &root,
                locale,
                cx,
            ));
        }
        if skipped > 0 {
            let count = skipped.to_string();
            let text = locale.format("runs.skipped", &[("count", &count)]);
            page = page.child(div().px(px(28.0)).pt(px(12.0)).child(theme::notice(
                Tone::Warning,
                text,
                cx,
            )));
        }
        page = page.child(v_flex().flex_1().items_center().justify_center().child(
            theme::empty_state(
                theme::icon::PLAY,
                locale.text("runs.empty.title").to_owned(),
                locale.text("runs.empty.body").to_owned(),
                cta,
                cx,
            ),
        ));
    }

    if start_open && let Some((tasks, flows)) = start_opts {
        let modal = render_start_dialog(
            app, index, &root, locale, starting, has_runner, &tasks, &flows, cx,
        );
        page = page.child(modal);
    }

    page.into_any_element()
}

fn render_problem_banner(
    key: &str,
    problem_node: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let why = locale.format(key, &[("node", problem_node)]);
    let text = locale.format("runs.problem", &[("error", &why)]);
    let root_dismiss = root.to_path_buf();
    h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(theme::notice(Tone::Danger, text, cx)),
        )
        .child(
            Button::new("runs-dismiss-problem")
                .ghost()
                .small()
                .label(locale.text("runs.dismiss").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_dismiss, Act::Dismiss, cx);
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_run_top_bar(
    run: &Run,
    confirm_cancel: bool,
    other_active: bool,
    starting: bool,
    inspector_open: bool,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let asking = confirm_cancel && can_cancel(run);
    let status = lookup(locale, "runs.status", status_key(run.status));
    let tone = run_tone(run.status);
    let finished_steps = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Succeeded | NodeStatus::Skipped))
        .count();
    let total_steps = run.nodes.len();
    let compact_stats = format!(
        "{} · {finished_steps}/{total_steps}",
        money(run.totals.cost_usd)
    );

    let identity = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(10.0))
        .child(theme::badge(tone, status, cx))
        .child(
            div()
                .min_w_0()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .truncate()
                .child(run.task.title.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(s.muted)
                .truncate()
                .child(run.flow.name.clone()),
        )
        .when(!run.branch.is_empty(), |row| {
            row.child(theme::mono_chip(run.branch.clone(), cx))
        });

    let mut actions = h_flex().flex_shrink_0().items_center().gap(px(6.0)).child(
        div()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.muted)
            .pr(px(4.0))
            .child(compact_stats),
    );

    if starting {
        actions = actions.child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded_full()
                .bg(s.accent_soft)
                .child(Spinner::new().xsmall())
                .child(
                    div()
                        .text_xs()
                        .text_color(s.accent)
                        .child(locale.text("runs.starting").to_owned()),
                ),
        );
    }

    if asking {
        let root_keep = root.to_path_buf();
        let root_confirm = root.to_path_buf();
        let run_id = run.id.clone();
        actions = actions
            .child(
                Button::new("runs-keep")
                    .outline()
                    .xsmall()
                    .label(locale.text("runs.action.keep").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(app, &root_keep, Act::KeepRun, cx);
                    })),
            )
            .child(
                Button::new("runs-cancel-confirm")
                    .danger()
                    .xsmall()
                    .label(locale.text("runs.action.cancel_confirm").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_confirm,
                            Act::Send(Command::Cancel(run_id.clone())),
                            cx,
                        );
                    })),
            );
    } else if can_cancel(run) {
        if run.status == RunStatus::Interrupted {
            let root_resume = root.to_path_buf();
            let run_id = run.id.clone();
            let allowed = can_resume(run, other_active);
            let mut resume_btn = Button::new("runs-resume")
                .primary()
                .xsmall()
                .disabled(!allowed)
                .label(locale.text("runs.action.resume").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(
                        app,
                        &root_resume,
                        Act::Send(Command::Resume(run_id.clone())),
                        cx,
                    );
                }));
            if other_active {
                resume_btn = resume_btn.tooltip(locale.text("runs.start.busy").to_owned());
            }
            actions = actions.child(resume_btn);
        }
        let root_ask = root.to_path_buf();
        actions = actions.child(
            Button::new("runs-cancel")
                .ghost()
                .xsmall()
                .label(locale.text("runs.action.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_ask, Act::AskCancel, cx);
                })),
        );
    }

    let root_new = root.to_path_buf();
    let inspector_icon = if inspector_open {
        theme::icon::INSPECTOR_CLOSE
    } else {
        theme::icon::INSPECTOR_OPEN
    };
    let inspector_tip = locale.text(if inspector_open {
        "runs.inspector.hide"
    } else {
        "runs.inspector.show"
    });

    actions = actions
        .child(
            Button::new("runs-new-btn")
                .ghost()
                .xsmall()
                .icon(theme::icon::PLUS)
                .tooltip(locale.text("nav.new_thread").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.open_new_workflow(root_new.clone(), cx);
                })),
        )
        .child(
            Button::new("runs-inspector-toggle")
                .ghost()
                .xsmall()
                .icon(inspector_icon)
                .tooltip(inspector_tip.to_owned())
                .selected(inspector_open)
                .when(inspector_open, |b| b.bg(s.active_row).text_color(s.text))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.set_inspector_open(!app.inspector_open);
                    cx.notify();
                })),
        );

    h_flex()
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .px(px(20.0))
        .border_b_1()
        .border_color(s.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(identity)
        .child(actions)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_stream_column(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    problem: Option<&str>,
    problem_node: &str,
    skipped: usize,
    confirm_cancel: bool,
    inspector_open: bool,
    tab: Tab,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let asking = confirm_cancel && can_cancel(run);

    let (active_node, files, shown_file) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.files.clone(),
            data.log.shown.clone(),
        )
    };

    let mut step_pills = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(4.0))
        .overflow_x_scrollbar();

    for node in &run.nodes {
        let selected = active_node.as_deref() == Some(node.node_id.as_str());
        let tone = node_tone(node.status);
        let r_pick = root.to_path_buf();
        let nid = node.node_id.clone();
        let indicator: AnyElement = if node.status == NodeStatus::Running {
            Spinner::new().xsmall().into_any_element()
        } else {
            theme::status_dot(tone, cx).into_any_element()
        };
        step_pills = step_pills.child(
            h_flex()
                .id(SharedString::from(format!("stream-step-{}", node.node_id)))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .flex_shrink_0()
                .bg(if selected {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &r_pick, Act::Node(nid.clone()), cx);
                }))
                .child(indicator)
                .child(
                    div()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { s.text } else { s.secondary })
                        .child(node.node_id.clone()),
                ),
        );
    }

    let mut sub_controls = h_flex().flex_shrink_0().items_center().gap(px(6.0));
    if files.len() > 1 {
        let current_label = shown_file
            .as_ref()
            .map(|f| {
                locale.format(
                    "runs.log.file",
                    &[
                        ("instance", &f.instance.to_string()),
                        ("round", &f.round.to_string()),
                    ],
                )
            })
            .unwrap_or_default();
        let files_menu = files.clone();
        let shown_menu = shown_file.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        sub_controls = sub_controls.child(
            Button::new("runs-stream-file-picker")
                .ghost()
                .xsmall()
                .dropdown_caret(true)
                .label(current_label)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for file in &files_menu {
                        let name = locale.format(
                            "runs.log.file",
                            &[
                                ("instance", &file.instance.to_string()),
                                ("round", &file.round.to_string()),
                            ],
                        );
                        let checked = shown_menu.as_ref() == Some(file);
                        let picked = file.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(
                            move |_, _, cx| {
                                view_item.update(cx, |app, cx| {
                                    dispatch_act(app, &root_item, Act::Log(picked.clone()), cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        );
    }

    if !inspector_open {
        let root_tab = root.to_path_buf();
        sub_controls = sub_controls.child(
            TabBar::new("runs-center-tabs")
                .segmented()
                .xsmall()
                .selected_index(tab.index())
                .on_click(cx.listener(move |app, selected: &usize, _, cx| {
                    if let Some(idx) = app.entry_index(&root_tab) {
                        let picked = Tab::from_index(*selected);
                        app.projects[idx].screens.runs.tab = picked;
                        match picked {
                            Tab::Overview => {
                                app.projects[idx].screens.runs.inspector_tab =
                                    InspectorTab::Overview;
                            }
                            Tab::Log => {
                                app.projects[idx].screens.runs.inspector_tab = InspectorTab::Log;
                            }
                            Tab::Events => {
                                app.projects[idx].screens.runs.inspector_tab = InspectorTab::Events;
                            }
                            Tab::Agent => {}
                        }
                        cx.notify();
                    }
                }))
                .children(
                    Tab::ALL
                        .iter()
                        .map(|t| UiTab::new().label(locale.text(t.key()).to_owned())),
                ),
        );
    }

    let step_bar = h_flex()
        .w_full()
        .px(px(20.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(s.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(step_pills)
        .child(sub_controls);

    let center_mode = if inspector_open { Tab::Agent } else { tab };

    let approval_cards = render_approvals(app, index, run, root, locale, cx);
    let resume_cards = render_interrupted_agents(run, root, locale, cx);
    let question_dock = render_questions(app, index, run, root, locale, cx);

    let mut column = v_flex()
        .w_full()
        .max_w(px(theme::STREAM_MAX_WIDTH))
        .gap(px(16.0));

    if let Some(key) = problem {
        column = column.child(render_problem_banner(key, problem_node, root, locale, cx));
    }
    if skipped > 0 {
        let count = skipped.to_string();
        let text = locale.format("runs.skipped", &[("count", &count)]);
        column = column.child(theme::notice(Tone::Warning, text, cx));
    }
    if asking {
        column = column.child(theme::notice(
            Tone::Danger,
            locale.text("runs.cancel.confirm").to_owned(),
            cx,
        ));
    }
    if let Some(cause) = &run.cause {
        let text = locale.format(
            "runs.meta.cause",
            &[("cause", &lookup(locale, "runs.code", cause))],
        );
        column = column.child(theme::notice(Tone::Danger, text, cx));
    }
    let (failures, more_failures) = header_failure_notices(locale, run);
    for notice in failures {
        column = column.child(theme::notice(Tone::Danger, notice, cx));
    }
    if let Some(more) = more_failures {
        column = column.child(div().text_xs().text_color(s.muted).child(more));
    }

    for card in approval_cards {
        column = column.child(card);
    }
    for card in resume_cards {
        column = column.child(card);
    }

    let primary_body = match center_mode {
        Tab::Agent => render_agent_stream(app, index, run, root, locale, cx),
        Tab::Overview => render_overview(app, index, run, root, locale, cx),
        Tab::Log => render_log_tab(app, index, run, root, locale, cx),
        Tab::Events => render_events_tab(app, index, locale, cx),
    };
    column = column.child(primary_body);

    let scroll = app.projects[index].screens.runs.chat_scroll.clone();
    let stream_scroll = div()
        .id("runs-chat-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(&scroll)
        .overflow_y_scrollbar()
        .child(
            v_flex()
                .w_full()
                .items_center()
                .px(px(28.0))
                .py(px(20.0))
                .child(column)
                .child(div().h(px(16.0))),
        );

    let bottom_dock: Option<AnyElement> = if !question_dock.is_empty() {
        let mut dock_col = v_flex()
            .w_full()
            .max_w(px(theme::STREAM_MAX_WIDTH))
            .gap(px(10.0));
        for card in question_dock {
            dock_col = dock_col.child(card);
        }
        Some(
            v_flex()
                .w_full()
                .max_h(px(320.0))
                .overflow_y_scrollbar()
                .flex_shrink_0()
                .items_center()
                .border_t_1()
                .border_color(s.border)
                .bg(s.canvas)
                .px(px(28.0))
                .py(px(12.0))
                .child(dock_col)
                .into_any_element(),
        )
    } else if matches!(
        run.status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
    ) {
        let r_another = root.to_path_buf();
        Some(
            h_flex()
                .w_full()
                .flex_shrink_0()
                .px(px(24.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(header_meta_text(locale, run)),
                )
                .child(
                    Button::new("runs-start-another")
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::PLUS)
                        .label(locale.text("runs.stream.start_another").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_new_workflow(r_another.clone(), cx);
                        })),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.canvas)
        .child(step_bar)
        .child(stream_scroll)
        .when_some(bottom_dock, |col, dock| col.child(dock))
        .into_any_element()
}

fn render_inspector_pane(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    active_tab: InspectorTab,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let root_tab = root.to_path_buf();

    let tab_bar = TabBar::new("runs-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(active_tab.index())
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(idx) = app.entry_index(&root_tab) {
                app.projects[idx].screens.runs.inspector_tab = InspectorTab::from_index(*selected);
                cx.notify();
            }
        }))
        .children(
            InspectorTab::ALL
                .iter()
                .map(|t| UiTab::new().label(locale.text(t.key()).to_owned())),
        );

    let body = match active_tab {
        InspectorTab::Overview => render_overview(app, index, run, root, locale, cx),
        InspectorTab::Log => render_log_tab(app, index, run, root, locale, cx),
        InspectorTab::Events => render_events_tab(app, index, locale, cx),
    };

    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .child(
            h_flex()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .border_b_1()
                .border_color(s.border)
                .items_center()
                .child(tab_bar),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .p(px(14.0))
                .child(body),
        )
        .into_any_element()
}

fn render_approvals(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    let pending: Vec<Approval> = data
        .approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .cloned()
        .collect();
    if pending.is_empty() {
        return Vec::new();
    }

    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let mut cards = Vec::with_capacity(pending.len());

    for approval in pending {
        let action = lookup(locale, "runs.approval", approval.action.key());
        let heading = match &approval.node_id {
            Some(node) => locale.format(
                "runs.approvals.for_node",
                &[("action", &action), ("node", node)],
            ),
            None => action,
        };
        let subject = build_approval_subject(locale, run, &approval);

        let mut card = v_flex()
            .w_full()
            .p(px(16.0))
            .gap(px(10.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(Icon::new(theme::icon::WARNING).small().text_color(warn.fg))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(warn.fg)
                            .child(locale.text("runs.approvals.title").to_owned()),
                    ),
            )
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child(heading),
            );

        if let Some(branch) = &approval.branch {
            let text = locale.format("runs.approvals.branch", &[("branch", branch)]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(at) = &approval.expires_at {
            let text = locale.format("runs.approvals.expires", &[("at", &minute(at))]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(pr_title) = subject.pr_title {
            card = card.child(div().text_sm().text_color(s.secondary).child(pr_title));
        }
        if let Some(step_line) = subject.step_line {
            card = card.child(div().text_sm().text_color(s.secondary).child(step_line));
        }

        if !subject.blocks.is_empty() || subject.no_output.is_some() {
            let mut scroll_body = v_flex().w_full().gap(px(8.0)).p(px(10.0));
            for block in subject.blocks {
                match block {
                    ApprovalBlock::Plan {
                        heading,
                        summary,
                        items,
                        more_items,
                    } => {
                        scroll_body = scroll_body.child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        );
                        if let Some(summary) = summary {
                            scroll_body = scroll_body
                                .child(div().text_sm().text_color(s.secondary).child(summary));
                        }
                        for item in items {
                            let open = app.projects[index]
                                .screens
                                .runs
                                .fold_open(&item.fold_key, true);
                            let root_fold = root.to_path_buf();
                            let key_fold = item.fold_key.clone();
                            let mut fold = v_flex()
                                .w_full()
                                .rounded(px(theme::WIDGET_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .p(px(8.0))
                                .gap(px(6.0))
                                .child(
                                    h_flex()
                                        .id(ElementId::Name(
                                            format!("fold-{}", item.fold_key).into(),
                                        ))
                                        .items_center()
                                        .gap(px(6.0))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(idx) = app.entry_index(&root_fold) {
                                                app.projects[idx]
                                                    .screens
                                                    .runs
                                                    .toggle_fold(key_fold.clone(), true);
                                                cx.notify();
                                            }
                                        }))
                                        .child(
                                            Icon::new(if open {
                                                theme::icon::CHEVRON_DOWN
                                            } else {
                                                theme::icon::CHEVRON_RIGHT
                                            })
                                            .xsmall()
                                            .text_color(s.muted),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(s.text)
                                                .truncate()
                                                .child(item.title),
                                        ),
                                );
                            if open {
                                fold = fold.child(
                                    div()
                                        .pl(px(18.0))
                                        .text_xs()
                                        .text_color(s.secondary)
                                        .child(item.description),
                                );
                                if let Some(note) = item.cut_note {
                                    fold = fold.child(
                                        div()
                                            .pl(px(18.0))
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(note),
                                    );
                                }
                                if let Some(paths_line) = item.paths_line {
                                    fold = fold.child(
                                        div()
                                            .pl(px(18.0))
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(paths_line),
                                    );
                                }
                            }
                            scroll_body = scroll_body.child(fold);
                        }
                        if let Some(more) = more_items {
                            scroll_body =
                                scroll_body.child(div().text_xs().text_color(s.muted).child(more));
                        }
                    }
                    ApprovalBlock::RawReport {
                        node_heading,
                        fold_key,
                        raw_label,
                        raw_text,
                    } => {
                        // Folded by default: raw JSON is neither parsed nor drawn until opened.
                        let open = app.projects[index].screens.runs.fold_open(&fold_key, false);
                        let root_fold = root.to_path_buf();
                        let key_fold = fold_key.clone();
                        let mut fold = v_flex()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(node_heading),
                            )
                            .child(
                                h_flex()
                                    .id(ElementId::Name(format!("raw-{fold_key}").into()))
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(idx) = app.entry_index(&root_fold) {
                                            app.projects[idx]
                                                .screens
                                                .runs
                                                .toggle_fold(key_fold.clone(), false);
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        Icon::new(if open {
                                            theme::icon::CHEVRON_DOWN
                                        } else {
                                            theme::icon::CHEVRON_RIGHT
                                        })
                                        .xsmall()
                                        .text_color(s.muted),
                                    )
                                    .child(
                                        div().text_xs().text_color(s.secondary).child(raw_label),
                                    ),
                            );
                        if open {
                            let (lines, cut) = format_raw_report_lines(&raw_text);
                            let mut box_el = v_flex()
                                .w_full()
                                .p(px(8.0))
                                .rounded(px(theme::WIDGET_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.secondary)
                                .gap(px(2.0));
                            for line in lines {
                                box_el = box_el.child(div().child(line));
                            }
                            if cut {
                                box_el =
                                    box_el.child(div().text_color(s.muted).child(
                                        locale.text("runs.approvals.report_cut").to_owned(),
                                    ));
                            }
                            fold = fold.child(box_el);
                        }
                        scroll_body = scroll_body.child(fold);
                    }
                    ApprovalBlock::MoreReports(text) => {
                        scroll_body =
                            scroll_body.child(div().text_xs().text_color(s.muted).child(text));
                    }
                }
            }
            if let Some(no_output) = subject.no_output {
                scroll_body =
                    scroll_body.child(div().text_xs().text_color(s.muted).child(no_output));
            }
            card = card.child(
                div()
                    .w_full()
                    .max_h(px(APPROVAL_HEIGHT))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .overflow_y_scrollbar()
                    .child(scroll_body),
            );
        }

        if let Some(budget_used) = subject.budget_used {
            card = card.child(div().text_xs().text_color(s.secondary).child(budget_used));
        }

        // Approve & Reject buttons always come AFTER the subject preview.
        let allowed = can_decide(run, &approval);
        let root_ok = root.to_path_buf();
        let root_no = root.to_path_buf();
        let ap_ok = approval.id.clone();
        let ap_no = approval.id.clone();

        card = card.child(
            h_flex()
                .pt(px(4.0))
                .gap(px(8.0))
                .child(
                    Button::new(ElementId::Name(format!("approve-{}", approval.id).into()))
                        .primary()
                        .small()
                        .disabled(!allowed)
                        .label(locale.text("runs.action.approve").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            dispatch_act(
                                app,
                                &root_ok,
                                Act::Send(Command::Approve(ap_ok.clone())),
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(ElementId::Name(format!("reject-{}", approval.id).into()))
                        .danger()
                        .small()
                        .disabled(!allowed)
                        .label(locale.text("runs.action.reject").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            dispatch_act(
                                app,
                                &root_no,
                                Act::Send(Command::Reject(ap_no.clone())),
                                cx,
                            );
                        })),
                ),
        );

        cards.push(card.into_any_element());
    }

    cards
}

/// What an agent asked, in the warning tone like an approval, with a box for the answer. The
/// question is the agent's text: drawn as plain labels, cleaned and bounded, never as Markdown.
fn render_questions(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let runs = &app.projects[index].screens.runs;
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let danger = theme::tone_colors(Tone::Danger, cx);
    let mut cards = Vec::new();

    for node in run
        .nodes
        .iter()
        .filter(|node| node.status == NodeStatus::AwaitingAnswer)
    {
        for (i, instance) in node.agent_instances.iter().enumerate() {
            let Some(question) = instance.question.as_deref() else {
                continue;
            };
            let target = QuestionTarget {
                instance: i as u32,
                round: node.round,
                question: instance.question_id,
            };
            let key = (run.id.clone(), node.node_id.clone(), target);
            let draft = runs.answers.get(&key).cloned().unwrap_or_default();
            let too_long = draft.trim().chars().count() > report::MAX_ANSWER;
            let ready = is_live(run) && !draft.trim().is_empty() && !too_long;

            let inst_num = (target.instance + 1).to_string();
            let for_instance = locale.format(
                "runs.questions.for_instance",
                &[("node", &node.node_id), ("instance", &inst_num)],
            );

            // A line at a time: `plain` turns a line break into a space.
            let mut q_lines = v_flex().w_full().gap(px(4.0)).p(px(10.0));
            for line in question.lines() {
                q_lines =
                    q_lines.child(div().text_sm().text_color(s.text).child(logs::plain(line)));
            }

            let mut card = theme::composer_card(cx)
                .border_color(warn.border)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(theme::status_dot(Tone::Warning, cx))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(warn.fg)
                                        .child(locale.text("runs.questions.title").to_owned()),
                                ),
                        )
                        .child(div().text_xs().text_color(s.muted).child(for_instance)),
                )
                .child(
                    div()
                        .w_full()
                        .max_h(px(200.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .overflow_y_scrollbar()
                        .child(q_lines),
                );

            if let Some((input_entity, _)) = runs.answer_inputs.get(&key) {
                card = card.child(Textarea::new(input_entity));
            }

            if too_long {
                let max = report::MAX_ANSWER.to_string();
                let text = locale.format("runs.questions.too_long", &[("max", &max)]);
                card = card.child(div().text_xs().text_color(danger.fg).child(text));
            }

            let root_ans = root.to_path_buf();
            let root_dec = root.to_path_buf();
            let run_id_ans = run.id.clone();
            let run_id_dec = run.id.clone();
            let node_id_ans = node.node_id.clone();
            let node_id_dec = node.node_id.clone();
            let key_ans = key.clone();

            card = card.child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        Button::new(ElementId::Name(
                            format!(
                                "answer-{}-{}-{}",
                                node.node_id, target.instance, target.question
                            )
                            .into(),
                        ))
                        .primary()
                        .small()
                        .disabled(!ready)
                        .label(locale.text("runs.action.answer").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let text = app
                                .entry_index(&root_ans)
                                .and_then(|idx| {
                                    app.projects[idx].screens.runs.answers.get(&key_ans)
                                })
                                .map(|s| s.trim().to_owned())
                                .unwrap_or_default();
                            if text.is_empty() || text.chars().count() > report::MAX_ANSWER {
                                return;
                            }
                            dispatch_act(
                                app,
                                &root_ans,
                                Act::Send(Command::Answer {
                                    run: run_id_ans.clone(),
                                    node: node_id_ans.clone(),
                                    target,
                                    text,
                                }),
                                cx,
                            );
                        })),
                    )
                    .child(
                        Button::new(ElementId::Name(
                            format!(
                                "decline-{}-{}-{}",
                                node.node_id, target.instance, target.question
                            )
                            .into(),
                        ))
                        .outline()
                        .small()
                        .disabled(!is_live(run))
                        .label(locale.text("runs.action.decline").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            dispatch_act(
                                app,
                                &root_dec,
                                Act::Send(Command::Decline {
                                    run: run_id_dec.clone(),
                                    node: node_id_dec.clone(),
                                    target,
                                }),
                                cx,
                            );
                        })),
                    ),
            );

            cards.push(card.into_any_element());
        }
    }

    cards
}

fn render_interrupted_agents(
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let live = is_live(run);
    if !live && run.status != RunStatus::Interrupted {
        return Vec::new();
    }
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let mut cards = Vec::new();

    for node in &run.nodes {
        let paused: Vec<(usize, &AgentInstance)> = node
            .agent_instances
            .iter()
            .enumerate()
            .filter(|(_, agent)| agent.status == InstanceStatus::AwaitingResume)
            .collect();
        if paused.is_empty() {
            continue;
        }
        let mut card = v_flex()
            .w_full()
            .p(px(16.0))
            .gap(px(8.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Icon::new(theme::icon::WARNING).small().text_color(warn.fg))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(warn.fg)
                            .child(locale.text("runs.resume.title").to_owned()),
                    )
                    .child(theme::mono_chip(node.node_id.clone(), cx)),
            );

        for (index, agent) in paused {
            let label = locale.format(
                "runs.resume.agent",
                &[("instance", &(index + 1).to_string())],
            );
            let mut row = h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(div().text_sm().text_color(s.text).child(label));
            if agent.session.is_some() {
                let root_res = root.to_path_buf();
                let run_id = run.id.clone();
                let node_id = node.node_id.clone();
                let dispatch = agent.dispatch;
                row = row.child(
                    Button::new(ElementId::Name(
                        format!("resume-agent-{}-{index}", node.node_id).into(),
                    ))
                    .primary()
                    .xsmall()
                    .disabled(!live)
                    .label(locale.text("runs.action.resume_agent").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_res,
                            Act::Send(Command::ResumeAgent {
                                run: run_id.clone(),
                                node: node_id.clone(),
                                instance: index as u32,
                                dispatch,
                            }),
                            cx,
                        );
                    })),
                );
            } else if let Some(code) = &agent.resume_failure {
                row = row.child(div().text_xs().text_color(s.secondary).child(lookup(
                    locale,
                    "runs.code",
                    code,
                )));
            } else {
                row = row.child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(locale.text("runs.resume.unavailable").to_owned()),
                );
            }
            card = card.child(row);
        }

        if live && node.can_restart_interrupted() {
            let root_rst = root.to_path_buf();
            let run_id = run.id.clone();
            let node_id = node.node_id.clone();
            card = card.child(
                h_flex().child(
                    Button::new(ElementId::Name(
                        format!("restart-step-{}", node.node_id).into(),
                    ))
                    .outline()
                    .small()
                    .label(locale.text("runs.action.restart_step").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_rst,
                            Act::Send(Command::Retry {
                                run: run_id.clone(),
                                node: node_id.clone(),
                            }),
                            cx,
                        );
                    })),
                ),
            );
        }

        cards.push(card.into_any_element());
    }

    cards
}

// ---- Tab 1: Overview -------------------------------------------------------

fn pct(used: f64, limit: f64) -> f32 {
    if limit <= 0.0 {
        return 0.0;
    }
    ((used / limit) * 100.0).clamp(0.0, 100.0) as f32
}

fn bar_color(percent: f32, cx: &App) -> Hsla {
    if percent >= 100.0 {
        theme::tone_colors(Tone::Danger, cx).fg
    } else if percent >= 80.0 {
        theme::tone_colors(Tone::Warning, cx).fg
    } else {
        theme::surfaces(cx).accent
    }
}

fn render_overview(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    let s = theme::surfaces(cx);
    let runs_state = &app.projects[index].screens.runs;

    // 1. Steps list (compact vertical rows built to fit both the right inspector and full center).
    let mut steps_list = v_flex()
        .w_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .overflow_hidden();

    for (row_idx, node) in run.nodes.iter().enumerate() {
        let flow_node = run.flow_node(&node.node_id);
        let picked = data.node.as_deref() == Some(node.node_id.as_str());
        let kind = lookup(
            locale,
            "workflows.kind",
            flow_node.map_or("", |n| n.kind.key()),
        );
        let status_label = lookup(locale, "runs.node_status", node_status_key(node.status));
        let retries = flow_node
            .filter(|n| n.on_failure.action == FailureAction::Retry)
            .map(|n| n.on_failure.max_retries);
        let attempts = match retries {
            Some(max) => locale.format(
                "runs.nodes.attempts_of",
                &[
                    ("used", &node.attempts.to_string()),
                    ("max", &max.to_string()),
                ],
            ),
            None => node.attempts.to_string(),
        };
        let mut meta_parts = vec![kind];
        if node.attempts > 0 || retries.is_some() {
            meta_parts.push(format!(
                "{}: {attempts}",
                locale.text("runs.nodes.attempts")
            ));
        }
        if node.instances > 0 {
            meta_parts.push(format!(
                "{}: {}/{}",
                locale.text("runs.nodes.instances"),
                node.finished,
                node.instances
            ));
        }
        let failure_text = node
            .failure
            .as_deref()
            .map(|code| lookup(locale, "runs.code", code));

        let root_pick = root.to_path_buf();
        let node_id_pick = node.node_id.clone();

        let has_actions = can_extend(run, &node.node_id)
            || can_retry(run, &node.node_id)
            || can_skip(run, &node.node_id);
        let mut actions_row = h_flex().w_full().flex_wrap().items_center().gap(px(6.0));

        if can_extend(run, &node.node_id) {
            let ext_key = (run.id.clone(), node.node_id.clone());
            let by = runs_state
                .extend
                .get(&ext_key)
                .copied()
                .unwrap_or(EXTEND_BY);
            if let Some((input_entity, _)) = runs_state.extend_inputs.get(&ext_key) {
                actions_row = actions_row.child(
                    div()
                        .w(px(72.0))
                        .child(NumberInput::new(input_entity).xsmall()),
                );
            }
            let hint = locale.format("runs.action.extend_hint", &[("n", &by.to_string())]);
            let root_ext = root.to_path_buf();
            let run_id_ext = run.id.clone();
            let node_id_ext = node.node_id.clone();
            actions_row = actions_row.child(
                Button::new(ElementId::Name(format!("extend-{}", node.node_id).into()))
                    .secondary()
                    .xsmall()
                    .tooltip(hint)
                    .label(locale.text("runs.action.extend").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let amount = app
                            .entry_index(&root_ext)
                            .and_then(|idx| {
                                app.projects[idx]
                                    .screens
                                    .runs
                                    .extend
                                    .get(&(run_id_ext.clone(), node_id_ext.clone()))
                                    .copied()
                            })
                            .unwrap_or(EXTEND_BY)
                            .clamp(1, MAX_LIMIT_EXTENSION);
                        dispatch_act(
                            app,
                            &root_ext,
                            Act::Send(Command::ExtendLimit {
                                run: run_id_ext.clone(),
                                node: node_id_ext.clone(),
                                by: amount,
                            }),
                            cx,
                        );
                    })),
            );
        }

        if can_retry(run, &node.node_id) {
            let root_retry = root.to_path_buf();
            let run_id_retry = run.id.clone();
            let node_id_retry = node.node_id.clone();
            actions_row = actions_row.child(
                Button::new(ElementId::Name(format!("retry-{}", node.node_id).into()))
                    .secondary()
                    .xsmall()
                    .icon(theme::icon::REFRESH)
                    .label(locale.text("runs.action.retry").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_retry,
                            Act::Send(Command::Retry {
                                run: run_id_retry.clone(),
                                node: node_id_retry.clone(),
                            }),
                            cx,
                        );
                    })),
            );
        }

        if can_skip(run, &node.node_id) {
            let root_skip = root.to_path_buf();
            let run_id_skip = run.id.clone();
            let node_id_skip = node.node_id.clone();
            actions_row = actions_row.child(
                Button::new(ElementId::Name(format!("skip-{}", node.node_id).into()))
                    .ghost()
                    .xsmall()
                    .label(locale.text("runs.action.skip").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_skip,
                            Act::Send(Command::Skip {
                                run: run_id_skip.clone(),
                                node: node_id_skip.clone(),
                            }),
                            cx,
                        );
                    })),
            );
        }

        let indicator: AnyElement = if node.status == NodeStatus::Running {
            Spinner::new().xsmall().into_any_element()
        } else {
            theme::status_dot(node_tone(node.status), cx).into_any_element()
        };

        steps_list = steps_list.child(
            v_flex()
                .id(ElementId::Name(
                    format!("pick-node-{}", node.node_id).into(),
                ))
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .gap(px(4.0))
                .when(row_idx > 0, |el| el.border_t_1().border_color(s.border))
                .bg(if picked { s.active_row } else { s.surface })
                .hover(|st| st.bg(if picked { s.active_row } else { s.hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    dispatch_act(app, &root_pick, Act::Node(node_id_pick.clone()), cx);
                }))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(indicator)
                                .child(
                                    div()
                                        .min_w_0()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(node.node_id.clone()),
                                ),
                        )
                        .child(theme::tone_chip(node_tone(node.status), status_label, cx)),
                )
                .child(
                    div()
                        .pl(px(16.0))
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(meta_parts.join(" · ")),
                )
                .when_some(failure_text, |col, fail| {
                    col.child(
                        div()
                            .pl(px(16.0))
                            .text_xs()
                            .text_color(theme::tone_colors(Tone::Danger, cx).fg)
                            .child(fail),
                    )
                })
                .when(has_actions, |col| {
                    col.child(div().pl(px(16.0)).pt(px(4.0)).child(actions_row))
                }),
        );
    }

    let steps_section = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("runs.nodes.title").to_owned()),
        )
        .child(steps_list);

    // 2. Dynamic steps summary.
    let dyn_steps = build_dynamic_steps(locale, run);
    let dyn_section = (!dyn_steps.is_empty()).then(|| {
        let mut body = v_flex().w_full().gap(px(8.0));
        for step in dyn_steps {
            let mut block = v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(4.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(step.node_id),
                );
            if let Some(dec) = step.decision {
                block = block.child(div().text_xs().text_color(s.secondary).child(dec));
            }
            if let Some(header) = step.items_header {
                block = block.child(div().text_xs().text_color(s.secondary).child(header));
                for item in step.items {
                    block =
                        block.child(div().pl(px(10.0)).text_xs().text_color(s.text).child(item));
                }
                if let Some(more) = step.more_items {
                    block =
                        block.child(div().pl(px(10.0)).text_xs().text_color(s.muted).child(more));
                }
            }
            if let Some(skipped) = step.skipped {
                block = block.child(div().text_xs().text_color(s.muted).child(skipped));
            }
            body = body.child(block);
        }
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(s.muted)
                    .child(locale.text("runs.dynamic.title").to_owned()),
            )
            .child(body)
    });

    // 3. Totals & budget progress bars (compact 2-column grid for the inspector).
    let (totals, budget) = (&run.totals, &run.budget);
    let of = |used: String, limit: String| {
        locale.format("runs.totals.of", &[("used", &used), ("limit", &limit)])
    };
    let limit_usd = cost_limit(run);
    let runtime_limit = u64::from(budget.max_runtime_minutes) * 60;
    let metrics = [
        (
            "cost",
            locale.text("runs.totals.cost"),
            of(money(totals.cost_usd), money(limit_usd)),
            pct(totals.cost_usd, limit_usd),
        ),
        (
            "tokens",
            locale.text("runs.totals.tokens"),
            of(
                totals.tokens.to_string(),
                budget.max_total_tokens.to_string(),
            ),
            pct(totals.tokens as f64, budget.max_total_tokens as f64),
        ),
        (
            "agent-runs",
            locale.text("runs.totals.agent_runs"),
            of(
                totals.agent_runs.to_string(),
                budget.max_agent_runs.to_string(),
            ),
            pct(totals.agent_runs as f64, budget.max_agent_runs as f64),
        ),
        (
            "runtime",
            locale.text("runs.totals.runtime"),
            of(duration(totals.runtime_seconds), duration(runtime_limit)),
            pct(totals.runtime_seconds as f64, runtime_limit as f64),
        ),
    ];

    let metric_card = |id: &str, label: &str, value: String, percent: f32| {
        v_flex()
            .flex_1()
            .min_w(px(120.0))
            .p(px(10.0))
            .gap(px(6.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .truncate()
                    .child(value),
            )
            .child(
                Progress::new(ElementId::Name(format!("metric-{id}").into()))
                    .value(percent)
                    .color(bar_color(percent, cx)),
            )
    };

    let totals_section = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("runs.totals.title").to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(8.0))
                        .child(metric_card(
                            metrics[0].0,
                            metrics[0].1,
                            metrics[0].2.clone(),
                            metrics[0].3,
                        ))
                        .child(metric_card(
                            metrics[1].0,
                            metrics[1].1,
                            metrics[1].2.clone(),
                            metrics[1].3,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(8.0))
                        .child(metric_card(
                            metrics[2].0,
                            metrics[2].1,
                            metrics[2].2.clone(),
                            metrics[2].3,
                        ))
                        .child(metric_card(
                            metrics[3].0,
                            metrics[3].1,
                            metrics[3].2.clone(),
                            metrics[3].3,
                        )),
                ),
        )
        .when(cost_unreported(run), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("runs.totals.unreported").to_owned()),
            )
        });

    v_flex()
        .w_full()
        .gap(px(18.0))
        .pb(px(16.0))
        .child(steps_section)
        .when_some(dyn_section, |this, sec| this.child(sec))
        .child(totals_section)
        .into_any_element()
}

// ---- Shared log/transcript header & test results ---------------------------

struct LogHeadResult {
    header: AnyElement,
    has_tail: bool,
}

fn render_log_head(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> LogHeadResult {
    let s = theme::surfaces(cx);
    let (node_opt, files, shown_file, has_tail, tail_cut) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.files.clone(),
            data.log.shown.clone(),
            data.log.tail.is_some(),
            data.log.tail.as_ref().is_some_and(|t| t.cut),
        )
    };

    let Some(node) = node_opt else {
        return LogHeadResult {
            header: div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(theme::empty_state(
                    theme::icon::INFO,
                    locale.text("runs.log.title").to_owned(),
                    locale.text("runs.log.choose").to_owned(),
                    None,
                    cx,
                ))
                .into_any_element(),
            has_tail: false,
        };
    };

    let mut head = v_flex().w_full().gap(px(8.0));

    let mut top_row = h_flex()
        .w_full()
        .items_center()
        .gap(px(10.0))
        .child(theme::mono_chip(node.clone(), cx));

    if files.len() > 1 {
        let current_label = shown_file
            .as_ref()
            .map(|f| {
                locale.format(
                    "runs.log.file",
                    &[
                        ("instance", &f.instance.to_string()),
                        ("round", &f.round.to_string()),
                    ],
                )
            })
            .unwrap_or_default();
        let files_menu = files.clone();
        let shown_menu = shown_file.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        top_row = top_row.child(
            Button::new("runs-log-file-picker")
                .outline()
                .xsmall()
                .dropdown_caret(true)
                .label(current_label)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for file in &files_menu {
                        let name = locale.format(
                            "runs.log.file",
                            &[
                                ("instance", &file.instance.to_string()),
                                ("round", &file.round.to_string()),
                            ],
                        );
                        let checked = shown_menu.as_ref() == Some(file);
                        let picked = file.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(
                            move |_, _, cx| {
                                view_item.update(cx, |app, cx| {
                                    dispatch_act(app, &root_item, Act::Log(picked.clone()), cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        );
    }

    head = head.child(top_row);

    // Failure cause comes before any line, so a step with no log still says why it stopped.
    let node_state = run.node(&node);
    let mut explained = false;
    if let Some(code) = node_state.and_then(|n| n.failure.as_ref()) {
        head = head.child(theme::notice(
            Tone::Danger,
            lookup(locale, "runs.code", code),
            cx,
        ));
        explained = true;
    }

    if let Some(state) = node_state
        && run
            .flow
            .nodes
            .iter()
            .any(|n| n.id == node && n.kind == NodeKind::TestPipeline)
        && let Some(test_el) =
            render_test_results(app, index, &run.id, state, root, "inspector", cx)
    {
        head = head.child(test_el);
        explained = true;
    }

    if !has_tail {
        if !(files.is_empty() && explained) {
            let key = if files.is_empty() {
                "runs.log.empty"
            } else {
                "runs.log.unreadable"
            };
            head = head.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text(key).to_owned()),
            );
        }
        return LogHeadResult {
            header: head.into_any_element(),
            has_tail: false,
        };
    }

    if tail_cut {
        head = head.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.log.cut").to_owned()),
        );
    }

    LogHeadResult {
        header: head.into_any_element(),
        has_tail: true,
    }
}

fn render_test_results(
    app: &mut SaioApp,
    index: usize,
    run_id: &str,
    node: &NodeState,
    root: &Path,
    scope: &str,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let Some(raw) = node.reports.first() else {
        return test_step_finished(node).then(|| {
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.tests.none").to_owned())
                .into_any_element()
        });
    };

    let parsed = app.projects[index].screens.runs.parsed_test_report(raw);
    let Some(report) = parsed.as_ref() else {
        return test_step_finished(node).then(|| {
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.tests.none").to_owned())
                .into_any_element()
        });
    };

    let mut box_el = v_flex()
        .w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("runs.tests.title").to_owned()),
        );

    for (n, result) in report.results.iter().enumerate() {
        let code = result.exit_code.map_or("-".to_owned(), |c| c.to_string());
        let head_text = locale.format(
            "runs.tests.command",
            &[("command", &logs::plain(&result.command)), ("code", &code)],
        );
        let (tone, key) = if result.passed {
            (Tone::Success, "runs.tests.passed")
        } else {
            (Tone::Danger, "runs.tests.failed")
        };
        let fold_key = format!("run:{run_id}:test:{}:{}:{n}", node.node_id, node.round);
        let default_open = !result.passed;
        let open = app.projects[index]
            .screens
            .runs
            .fold_open(&fold_key, default_open);
        let root_fold = root.to_path_buf();
        let key_fold = fold_key.clone();

        let mut cmd_card = v_flex()
            .w_full()
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .p(px(8.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .id(ElementId::Name(format!("cmd-{scope}-{fold_key}").into()))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_fold) {
                            app.projects[idx]
                                .screens
                                .runs
                                .toggle_fold(key_fold.clone(), default_open);
                            cx.notify();
                        }
                    }))
                    .child(
                        Icon::new(if open {
                            theme::icon::CHEVRON_DOWN
                        } else {
                            theme::icon::CHEVRON_RIGHT
                        })
                        .xsmall()
                        .text_color(s.muted),
                    )
                    .child(theme::badge(tone, locale.text(key).to_owned(), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(s.text)
                            .truncate()
                            .child(head_text),
                    ),
            );

        if open {
            let mut out = v_flex()
                .w_full()
                .pl(px(18.0))
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(s.secondary)
                .gap(px(2.0));
            for line in result.output.lines() {
                out = out.child(div().child(logs::plain(line)));
            }
            cmd_card = cmd_card.child(out);
        }
        box_el = box_el.child(cmd_card);
    }

    if report.not_run > 0 {
        let count = report.not_run.to_string();
        let text = locale.format("runs.tests.not_run", &[("count", &count)]);
        box_el = box_el.child(div().text_xs().text_color(s.muted).child(text));
    }

    Some(box_el.into_any_element())
}

// ---- Center Stream: Agent transcript (Antigravity editorial layout) --------

fn render_agent_stream(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let (node_opt, has_tail, tail_cut, files_empty) = {
        let data = app.projects[index].screens.runs.data.as_ref().unwrap();
        (
            data.node.clone(),
            data.log.tail.is_some(),
            data.log.tail.as_ref().is_some_and(|t| t.cut),
            data.log.files.is_empty(),
        )
    };

    let Some(node) = node_opt else {
        return theme::empty_state(
            theme::icon::INFO,
            locale.text("runs.log.title").to_owned(),
            locale.text("runs.log.choose").to_owned(),
            None,
            cx,
        )
        .into_any_element();
    };

    let mut feed = v_flex().w_full().gap(px(12.0));
    let node_state = run.node(&node);
    let running = node_state.is_some_and(|n| n.status == NodeStatus::Running);

    let mut explained = false;
    if let Some(code) = node_state.and_then(|n| n.failure.as_ref()) {
        feed = feed.child(theme::notice(
            Tone::Danger,
            lookup(locale, "runs.code", code),
            cx,
        ));
        explained = true;
    }

    if let Some(state) = node_state
        && run
            .flow
            .nodes
            .iter()
            .any(|n| n.id == node && n.kind == NodeKind::TestPipeline)
        && let Some(test_el) = render_test_results(app, index, &run.id, state, root, "stream", cx)
    {
        feed = feed.child(test_el);
        explained = true;
    }

    if !has_tail {
        if !(files_empty && explained) {
            let key = if running {
                "runs.stream.no_activity"
            } else if files_empty {
                "runs.log.empty"
            } else {
                "runs.log.unreadable"
            };
            feed = feed.child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(12.0))
                    .when(running, |row| row.child(Spinner::new().xsmall()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.muted)
                            .child(locale.text(key).to_owned()),
                    ),
            );
        }
        return feed.into_any_element();
    }

    if tail_cut {
        feed = feed.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.log.cut").to_owned()),
        );
    }

    let runs = &app.projects[index].screens.runs;
    let data = runs.data.as_ref().unwrap();

    if data.log.chat.is_empty() {
        let tail_empty = data.log.tail.as_ref().is_none_or(|t| t.lines.is_empty());
        let key = if running {
            "runs.stream.no_activity"
        } else if tail_empty {
            "runs.log.empty"
        } else {
            "runs.chat.empty"
        };
        return feed
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(12.0))
                    .when(running, |row| row.child(Spinner::new().xsmall()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.muted)
                            .child(locale.text(key).to_owned()),
                    ),
            )
            .into_any_element();
    }

    let (round, instance) = data
        .log
        .shown
        .as_ref()
        .map_or((0, 0), |f| (f.round, f.instance));
    let last = data.log.chat.len().saturating_sub(1);

    for (i, entry) in data.log.chat.iter().enumerate() {
        let key = format!("run:{}:chat:{node}:{round}:{instance}:{i}", run.id);
        let live = running && i == last;
        feed = feed.child(render_chat_entry(runs, entry, &key, live, root, locale, cx));
    }
    if running {
        feed = feed.child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(Spinner::new().xsmall()),
        );
    }

    feed.into_any_element()
}

fn render_chat_entry(
    runs: &State,
    entry: &Entry,
    fold_key: &str,
    live: bool,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    match entry {
        Entry::Text(text) => div()
            .w_full()
            .min_w_0()
            .child(markdown::render(
                &format!("run-text-{fold_key}"),
                text,
                false,
                locale,
                cx,
            ))
            .into_any_element(),
        Entry::Thinking(text) => {
            let key = if live {
                "runs.chat.thinking_live"
            } else {
                "runs.chat.thinking"
            };
            let open = runs.fold_open(fold_key, false);
            let root_fold = root.to_path_buf();
            let key_fold = fold_key.to_owned();
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .id(ElementId::Name(format!("think-{fold_key}").into()))
                        .items_center()
                        .gap(px(6.0))
                        .py(px(2.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(idx) = app.entry_index(&root_fold) {
                                app.projects[idx]
                                    .screens
                                    .runs
                                    .toggle_fold(key_fold.clone(), false);
                                cx.notify();
                            }
                        }))
                        .child(
                            Icon::new(if open {
                                theme::icon::CHEVRON_DOWN
                            } else {
                                theme::icon::CHEVRON_RIGHT
                            })
                            .xsmall()
                            .text_color(s.muted),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.muted)
                                .child(locale.text(key).to_owned()),
                        ),
                )
                .when(open, |this| {
                    this.child(
                        div()
                            .ml(px(6.0))
                            .pl(px(14.0))
                            .border_l_2()
                            .border_color(s.border)
                            .child(markdown::render(
                                &format!("run-think-{fold_key}"),
                                text,
                                true,
                                locale,
                                cx,
                            )),
                    )
                })
                .into_any_element()
        }
        Entry::Tool(tool) => render_tool_row(runs, tool, fold_key, root, locale, cx),
        Entry::Started { model } => {
            let mut text = locale.text("runs.chat.started").to_owned();
            if !model.is_empty() {
                text = format!("{text} · {model}");
            }
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .py(px(4.0))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(s.muted)
                        .child(text),
                )
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .into_any_element()
        }
        Entry::Finished {
            failed,
            turns,
            cost,
            message,
        } => {
            let key = if *failed {
                "runs.chat.failed"
            } else {
                "runs.chat.finished"
            };
            let mut text = locale.text(key).to_owned();
            if let Some(turns) = turns {
                let t = locale.format("runs.chat.turns", &[("n", &turns.to_string())]);
                text = format!("{text} · {t}");
            }
            if let Some(cost) = cost {
                text = format!("{text} · ${cost:.2}");
            }
            v_flex()
                .w_full()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.0))
                        .child(theme::status_dot(
                            if *failed { Tone::Danger } else { Tone::Success },
                            cx,
                        ))
                        .child(div().text_xs().text_color(s.muted).child(text)),
                )
                .when_some(message.as_ref(), |this, msg| {
                    this.child(theme::notice(Tone::Danger, msg.clone(), cx))
                })
                .into_any_element()
        }
        Entry::Raw(text) => div()
            .w_full()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.secondary)
            .child(text.clone())
            .into_any_element(),
        Entry::Full => div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("runs.chat.full").to_owned())
            .into_any_element(),
        Entry::Cut => div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("runs.chat.cut").to_owned())
            .into_any_element(),
    }
}

fn render_tool_row(
    runs: &State,
    tool: &Tool,
    fold_key: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let tone = match tool.state {
        ToolState::Running => Tone::Info,
        ToolState::Done => Tone::Success,
        ToolState::Failed => Tone::Danger,
    };
    let indicator: AnyElement = if tool.state == ToolState::Running {
        Spinner::new().xsmall().into_any_element()
    } else {
        theme::status_dot(tone, cx).into_any_element()
    };
    let open = runs.fold_open(fold_key, false);
    let root_fold = root.to_path_buf();
    let key_fold = fold_key.to_owned();

    v_flex()
        .w_full()
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .id(ElementId::Name(format!("tool-{fold_key}").into()))
                .w_full()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(idx) = app.entry_index(&root_fold) {
                        app.projects[idx]
                            .screens
                            .runs
                            .toggle_fold(key_fold.clone(), false);
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(if open {
                        theme::icon::CHEVRON_DOWN
                    } else {
                        theme::icon::CHEVRON_RIGHT
                    })
                    .xsmall()
                    .text_color(s.muted),
                )
                .child(indicator)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.text)
                        .child(tool.name.clone()),
                )
                .when(!tool.summary.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(s.muted)
                            .truncate()
                            .child(tool.summary.clone()),
                    )
                }),
        )
        .when(open, |this| {
            this.child(render_chat_block(
                locale.text("runs.chat.input"),
                &tool.input,
                cx,
            ))
            .when_some(tool.output.as_ref(), |this, output| {
                this.child(render_chat_block(
                    locale.text("runs.chat.output"),
                    output,
                    cx,
                ))
            })
        })
        .into_any_element()
}

fn render_chat_block(title: &str, text: &str, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(div().text_xs().text_color(s.muted).child(title.to_owned()))
        .child(
            div()
                .w_full()
                .p(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.elevated)
                .border_1()
                .border_color(s.border)
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(s.secondary)
                .child(text.to_owned()),
        )
        .into_any_element()
}

// ---- Inspector / Focus Tab: Raw log ----------------------------------------

fn render_log_tab(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let head = render_log_head(app, index, run, root, locale, cx);
    if !head.has_tail {
        return v_flex().w_full().child(head.header).into_any_element();
    }

    let s = theme::surfaces(cx);
    let runs = &app.projects[index].screens.runs;
    let lines = runs
        .data
        .as_ref()
        .and_then(|d| d.log.tail.as_ref())
        .map(|t| t.lines.as_slice())
        .unwrap_or(&[]);

    if lines.is_empty() {
        return v_flex()
            .w_full()
            .gap(px(8.0))
            .child(head.header)
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("runs.log.empty").to_owned()),
            )
            .into_any_element();
    }

    let mut content = v_flex()
        .w_full()
        .gap(px(2.0))
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(s.secondary);
    for line in lines {
        content = content.child(div().w_full().child(line.clone()));
    }

    let scroll = runs.log_scroll.clone();
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(head.header)
        .child(
            div()
                .w_full()
                .max_h(px(640.0))
                .p(px(12.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.canvas)
                .border_1()
                .border_color(s.border)
                .child(
                    div()
                        .id("runs-log-scroll")
                        .w_full()
                        .max_h(px(600.0))
                        .track_scroll(&scroll)
                        .overflow_y_scrollbar()
                        .child(content),
                ),
        )
        .into_any_element()
}

// ---- Inspector / Focus Tab: Events timeline --------------------------------

fn render_events_tab(app: &SaioApp, index: usize, locale: Locale, cx: &App) -> AnyElement {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    if data.events.is_empty() {
        return theme::empty_state(
            theme::icon::INFO,
            locale.text("runs.events.title").to_owned(),
            locale.text("runs.events.none").to_owned(),
            None,
            cx,
        )
        .into_any_element();
    }

    let s = theme::surfaces(cx);
    let mut timeline = v_flex()
        .w_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .overflow_hidden();

    for (row_idx, event) in data.events.iter().rev().take(MAX_EVENTS).enumerate() {
        let detail = event
            .detail
            .as_deref()
            .map(|d| event_detail(locale, event.kind, d));
        let actor_label = lookup(locale, "runs.actor", actor_key(event.actor));
        let event_label = lookup(locale, "runs.event", event_key(event.kind));
        let mut meta = vec![actor_label];
        if let Some(node) = event.node_id.as_deref() {
            meta.push(node.to_owned());
        }
        if let Some(d) = detail {
            meta.push(d);
        }

        timeline = timeline.child(
            v_flex()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(2.0))
                .when(row_idx > 0, |el| el.border_t_1().border_color(s.border))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .truncate()
                                .child(event_label),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.muted)
                                .child(clock(&event.at)),
                        ),
                )
                .child(div().text_xs().text_color(s.muted).child(meta.join(" · "))),
        );
    }

    v_flex()
        .w_full()
        .pb(px(16.0))
        .child(timeline)
        .into_any_element()
}

// ---- Start Run modal -------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_start_dialog(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    starting: bool,
    has_runner: bool,
    tasks: &Options,
    flows: &Options,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let runs = &app.projects[index].screens.runs;
    let data = runs.data.as_ref().unwrap();
    let s = theme::surfaces(cx);

    let reason = if !has_runner {
        Some("runs.start.unavailable")
    } else if starting || data.live() {
        Some("runs.start.busy")
    } else if tasks.is_empty() {
        Some("runs.start.no_tasks")
    } else if flows.is_empty() {
        Some("runs.start.no_flows")
    } else {
        None
    };

    let mut card = theme::card(cx)
        .id("runs-start-modal-card")
        .w(px(480.0))
        .max_w(px(520.0))
        .gap(px(14.0))
        .shadow_xl()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(s.text)
                .child(locale.text("runs.start.title").to_owned()),
        );

    if !tasks.is_empty() {
        let idx = pick(&runs.task, tasks);
        let current_name = tasks[idx].1.clone();
        let current_id = tasks[idx].0.clone();
        let opts = tasks.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        card = card.child(widgets::field(
            locale.text("runs.start.task").to_owned(),
            None,
            Button::new("runs-start-task-select")
                .outline()
                .small()
                .w_full()
                .dropdown_caret(true)
                .label(current_name)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for (id, name) in &opts {
                        let checked = *id == current_id;
                        let picked = id.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                                move |_, _, cx| {
                                    view_item.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&root_item) {
                                            app.projects[i].screens.runs.task =
                                                Some(picked.clone());
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    menu
                }),
            cx,
        ));
    }

    if !flows.is_empty() {
        let idx = pick(&runs.flow, flows);
        let current_name = flows[idx].1.clone();
        let current_id = flows[idx].0.clone();
        let opts = flows.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        card = card.child(widgets::field(
            locale.text("runs.start.workflow").to_owned(),
            None,
            Button::new("runs-start-flow-select")
                .outline()
                .small()
                .w_full()
                .dropdown_caret(true)
                .label(current_name)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for (id, name) in &opts {
                        let checked = *id == current_id;
                        let picked = id.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                                move |_, _, cx| {
                                    view_item.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&root_item) {
                                            app.projects[i].screens.runs.flow =
                                                Some(picked.clone());
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    menu
                }),
            cx,
        ));
    }

    if starting {
        card = card.child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(Spinner::new().xsmall())
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(locale.text("runs.starting").to_owned()),
                ),
        );
    } else if let Some(reason_key) = reason {
        card = card.child(theme::notice(
            Tone::Warning,
            locale.text(reason_key).to_owned(),
            cx,
        ));
    }

    if data.hidden_flows > 0 {
        let count = data.hidden_flows.to_string();
        let mut hidden_box = v_flex().w_full().gap(px(4.0)).child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.format("runs.start.hidden", &[("count", &count)])),
        );
        for (name, refusal) in &data.hidden_reasons {
            let why = refusal.text(locale);
            let text = locale.format("runs.start.hidden_why", &[("flow", name), ("why", &why)]);
            hidden_box = hidden_box.child(div().text_xs().text_color(s.muted).child(text));
        }
        card = card.child(hidden_box);
    }

    let root_cancel = root.to_path_buf();
    let root_bg = root.to_path_buf();
    let root_go = root.to_path_buf();
    card = card.child(
        h_flex()
            .w_full()
            .justify_end()
            .gap(px(8.0))
            .pt(px(4.0))
            .child(
                Button::new("runs-start-cancel")
                    .outline()
                    .small()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_cancel) {
                            app.projects[idx].screens.runs.start_open = false;
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("runs-start-submit")
                    .primary()
                    .small()
                    .disabled(reason.is_some())
                    .label(locale.text("runs.start.button").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_go) {
                            app.projects[idx].screens.runs.start_open = false;
                        }
                        dispatch_act(app, &root_go, Act::Start, cx);
                    })),
            ),
    );

    div()
        .id("runs-start-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().overlay)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(idx) = app.entry_index(&root_bg) {
                    app.projects[idx].screens.runs.start_open = false;
                    cx.notify();
                }
            }),
        )
        .child(card)
        .into_any_element()
}

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
