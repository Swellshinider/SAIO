//! Runs: start a workflow on a task, follow it, and answer what it waits for.
//!
//! A screen only reads runs, events and approvals from the `Store`, and sends the
//! runner commands. The engine decides everything and stores it, so what this draws is
//! always what happened. Reads happen when the runner announces a change and about once
//! a second while a run is live, never every frame.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, RichText, Sense, Stroke, StrokeKind};

use super::{Ctx, widgets};
use crate::error::{Error, Result};
use crate::flow;
use crate::i18n::Locale;
use crate::model::*;
use crate::run::dynamic;
use crate::run::logs::{self, LogFile, Tail};
use crate::run::report::{self, Report, TestReport};
use crate::run::transcript::{self, Entry, Tool, ToolState};
use crate::run::{Command, MAX_LIMIT_EXTENSION, QuestionTarget, Runner};
use crate::store::Store;
use crate::theme::{self, Tone};

const LIST_WIDTH: f32 = 320.0;
/// The most workflows that cannot start whose reason is spelled out on the start form.
const MAX_HIDDEN_SHOWN: usize = 5;
/// How often a live run is read again.
const REFRESH: Duration = Duration::from_secs(1);
/// The most events and log lines drawn.
const MAX_EVENTS: usize = 500;
/// How long a read that failed waits before it is tried again.
const RETRY: Duration = Duration::from_secs(5);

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
    /// The part of the run's detail on screen.
    tab: Tab,
    /// The start dialog is open.
    start_open: bool,
    /// What the operator is typing as the answer to a question, by `<run>/<node>`.
    answers: HashMap<(String, String, QuestionTarget), String>,
    /// How much the operator is about to add to a stopped step's limit, by run and step.
    extend: HashMap<(String, String), u32>,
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
            tab: Tab::default(),
            start_open: false,
            answers: HashMap::new(),
            extend: HashMap::new(),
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

    /// The screen is shown again. What it lists (tasks, workflows and what they need) may
    /// have changed under other tabs, so it is read again.
    pub fn entered(&mut self) {
        self.stale = true;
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

    /// How many tasks and workflows the start form offers, for tests.
    #[cfg(test)]
    pub fn offered(&self) -> (usize, usize) {
        self.data.as_ref().map_or((0, 0), |d| {
            (
                d.tasks.iter().filter(|t| startable(t)).count(),
                d.flows.len(),
            )
        })
    }

    #[cfg(test)]
    pub fn has_problem(&self, code: &str) -> bool {
        self.problem.as_deref() == Some(format!("error.{code}").as_str())
    }
}

/// How many of the newest runs the history reads, and how many more "show older" adds.
const HISTORY: usize = 50;

/// Everything one read of the store gives.
struct Data {
    /// The newest runs, newest first, at most `State::limit`.
    runs: Vec<Run>,
    /// Every run document, and how many of all could not be read (damaged, or written by a
    /// newer SAIO). Those are left out and said so once.
    total: usize,
    skipped: usize,
    /// How many of `skipped` are among the runs read (the rest are events and approvals).
    skipped_runs: usize,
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
fn is_live(run: &Run) -> bool {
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
    let flow = match store.find::<WorkflowDefinition>(crate::store::FLOW, flow_id) {
        Ok(Some(flow)) => flow,
        Ok(None) => return Some(Refusal::plain("runs.refusal.flow_gone")),
        Err(_) => return Some(Refusal::plain("runs.refusal.unreadable")),
    };
    let agents = store.agents().ok()?;
    start_refusal(&flow, &agents)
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
fn lookup(locale: Locale, prefix: &str, code: &str) -> String {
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

fn run_tone(status: RunStatus) -> Tone {
    match status {
        RunStatus::Queued | RunStatus::Cancelled => Tone::Neutral,
        RunStatus::Running => Tone::Info,
        RunStatus::AwaitingApproval | RunStatus::Interrupted => Tone::Warning,
        RunStatus::Succeeded => Tone::Success,
        RunStatus::Failed => Tone::Danger,
    }
}

fn node_tone(status: NodeStatus) -> Tone {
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
            total: recent.total,
            skipped,
            skipped_runs: recent.skipped,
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

impl State {
    /// Reads the store when something changed, and about once a second while a run is live.
    /// A read that fails is said once and tried again every few seconds, not every frame.
    fn refresh(&mut self, ctx: &egui::Context, cx: &mut Ctx) {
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
                    }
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
        if live {
            ctx.request_repaint_after(REFRESH);
        } else if self.data.is_none() {
            ctx.request_repaint_after(RETRY);
        }
    }
}

// ---- Screen ----------------------------------------------------------------

/// What a frame asked for; applied once everything is drawn.
#[derive(Debug, PartialEq)]
pub enum Act {
    Select(String),
    Node(String),
    Log(LogFile),
    Start,
    /// Read more of the older runs.
    Older,
    Send(Command),
    AskCancel,
    KeepRun,
    Dismiss,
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
}

/// The tasks and workflows the start form offers, as (id, name).
type Options = Vec<(String, String)>;

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    state.refresh(ui.ctx(), cx);
    let data = state.data.take();
    let mut act = None;
    let starting = cx.runner.is_some_and(Runner::starting);
    ui.horizontal(|ui| {
        theme::heading(ui, cx.t("runs.title"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if data.is_some()
                && ui
                    .add(theme::primary_button(ui, cx.t("runs.start.button")))
                    .clicked()
            {
                state.start_open = true;
            }
            if starting {
                ui.add(egui::Label::new(cx.t("runs.starting")).truncate());
                ui.spinner();
            }
        });
    });
    ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
    if let Some(key) = state.problem.clone() {
        ui.horizontal(|ui| {
            let why = cx.locale.format(&key, &[("node", &state.problem_node)]);
            let text = cx.locale.format("runs.problem", &[("error", &why)]);
            theme::notice(ui, Tone::Danger, &text);
            if ui.add(theme::ghost_button(cx.t("runs.dismiss"))).clicked() {
                act = Some(Act::Dismiss);
            }
        });
        ui.add_space(8.0);
    }
    // Nothing could be read yet: the problem above says why, and the read is tried again.
    let Some(data) = data else {
        if let Some(act) = act {
            apply(state, cx, act);
        }
        return;
    };
    if data.skipped > 0 {
        let count = data.skipped.to_string();
        let text = cx.locale.format("runs.skipped", &[("count", &count)]);
        theme::notice(ui, Tone::Warning, &text);
        ui.add_space(8.0);
    }
    let (tasks, flows) = start_options(state, &data);
    if data.runs.is_empty() {
        theme::empty_state(
            ui,
            theme::icon::PLAY,
            cx.t("runs.empty.title"),
            cx.t("runs.empty.body"),
        );
    } else {
        egui::Panel::left("runs-list")
            .resizable(true)
            .default_size(LIST_WIDTH)
            .size_range(260.0..=480.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 16,
                ..Default::default()
            }))
            .show(ui, |ui| {
                if let Some(next) = list(&data, ui, cx) {
                    act = Some(next);
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: 16,
                ..Default::default()
            }))
            .show(ui, |ui| {
                if let Some(next) = detail(state, &data, ui, cx) {
                    act = Some(next);
                }
            });
    }
    if state.start_open
        && let Some(next) = start_dialog(state, &data, (&tasks, &flows), ui, cx)
    {
        act = Some(next);
    }
    state.data = Some(data);
    if let Some(act) = act {
        apply(state, cx, act);
        ui.ctx().request_repaint();
    }
}

/// Makes a pick valid: the stored id if it is still in `options`, else the first.
pub(super) fn pick(current: &Option<String>, options: &[(String, String)]) -> usize {
    options
        .iter()
        .position(|(id, _)| Some(id) == current.as_ref())
        .unwrap_or(0)
}

/// What the start form offers. The picks are made valid every frame, so a start that comes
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

/// The start form, in a dialog the header's button opens. When a start cannot happen the
/// dialog says why and its button stays disabled.
fn start_dialog(
    state: &mut State,
    data: &Data,
    (tasks, flows): (&Options, &Options),
    ui: &egui::Ui,
    cx: &Ctx,
) -> Option<Act> {
    let modal_id = ui.make_persistent_id("runs-start");
    let starting = cx.runner.is_some_and(Runner::starting);
    let reason = if cx.runner.is_none() {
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
    let mut act = None;
    let mut close = false;
    let modal = egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
        ui.set_width(460.0);
        ui.label(theme::semibold(cx.t("runs.start.title"), 20.0));
        ui.add_space(4.0);
        for (label, id, options, current) in [
            ("runs.start.task", "run-task", tasks, &mut state.task),
            ("runs.start.workflow", "run-flow", flows, &mut state.flow),
        ] {
            if options.is_empty() {
                continue;
            }
            let mut index = pick(current, options);
            let shown: Vec<(usize, &str)> = options
                .iter()
                .enumerate()
                .map(|(i, (_, name))| (i, name.as_str()))
                .collect();
            widgets::select(ui, cx.t(label), id, &mut index, &shown);
            *current = Some(options[index].0.clone());
        }
        if starting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(cx.t("runs.starting"));
            });
        } else if let Some(reason) = reason {
            theme::notice(ui, Tone::Warning, cx.t(reason));
        }
        if data.hidden_flows > 0 {
            let count = data.hidden_flows.to_string();
            let text = cx.locale.format("runs.start.hidden", &[("count", &count)]);
            ui.label(theme::muted(ui, text));
            for (name, refusal) in &data.hidden_reasons {
                let why = refusal.text(cx.locale);
                let text = cx
                    .locale
                    .format("runs.start.hidden_why", &[("flow", name), ("why", &why)]);
                ui.label(theme::muted(ui, text));
            }
        }
        theme::dialog_actions(ui, |ui| {
            let start = ui.add_enabled(
                reason.is_none(),
                theme::primary_button(ui, cx.t("runs.start.button")),
            );
            if start.clicked() {
                act = Some(Act::Start);
            }
            if ui
                .add(theme::secondary_button(cx.t("common.cancel")))
                .clicked()
            {
                close = true;
            }
        });
    });
    if act.is_some() || close || modal.should_close() {
        state.start_open = false;
    }
    act
}

/// The height of a history row, so the list draws only the rows in view.
const ROW_HEIGHT: f32 = 108.0;
/// What a card adds around its content: two margins of 18 and two strokes of 1.
const CARD_CHROME: f32 = 38.0;

fn list(data: &Data, ui: &mut egui::Ui, cx: &Ctx) -> Option<Act> {
    let mut act = None;
    ui.label(theme::semibold(cx.t("runs.list.title"), 17.0));
    if data.total > data.runs.len() + data.skipped_runs {
        let text = cx.locale.format(
            "runs.list.count",
            &[
                ("shown", &data.runs.len().to_string()),
                ("total", &data.total.to_string()),
            ],
        );
        ui.label(theme::muted(ui, text));
        if ui
            .add(theme::secondary_button(cx.t("runs.list.older")))
            .clicked()
        {
            act = Some(Act::Older);
        }
    }
    ui.add_space(4.0);
    let shown = data.shown_id();
    egui::ScrollArea::vertical()
        .id_salt("run-list")
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, data.runs.len(), |ui, range| {
            for run in &data.runs[range] {
                let selected = shown == Some(run.id.as_str());
                if let Some(next) = row(ui, cx, run, selected) {
                    act = Some(next);
                }
            }
        });
    act
}

/// A clickable, focusable card of `ROW_HEIGHT`. Click or Enter opens the run.
fn row(ui: &mut egui::Ui, cx: &Ctx, run: &Run, selected: bool) -> Option<Act> {
    let id = ui.make_persistent_id(("run-row", &run.id));
    let status = lookup(cx.locale, "runs.status", status_key(run.status));
    let ((), response) = theme::selectable_card(ui, id, selected, Sense::click(), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 20.0;
        // The card's margin and stroke take the rest of the row.
        ui.set_height(ROW_HEIGHT - CARD_CHROME);
        let title = theme::semibold(run.task.title.clone(), 15.0);
        ui.add(egui::Label::new(title).truncate().selectable(false));
        theme::badge(ui, run_tone(run.status), &status);
        let meta = cx.locale.format(
            "runs.list.meta",
            &[
                ("workflow", &run.flow.name),
                ("cost", &money(run.totals.cost_usd)),
                ("started", &minute(&run.created_at)),
            ],
        );
        let meta = theme::muted(ui, meta);
        ui.add(egui::Label::new(meta).truncate().selectable(false));
    });
    let label = format!("{}, {status}", run.task.title);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
    if response.has_focus() {
        let stroke = Stroke::new(2.0, theme::palette(ui).primary);
        let radius = egui::CornerRadius::same(theme::CARD_RADIUS);
        ui.painter()
            .rect_stroke(response.rect, radius, stroke, StrokeKind::Inside);
    }
    response.clicked().then(|| Act::Select(run.id.clone()))
}

fn detail(state: &mut State, data: &Data, ui: &mut egui::Ui, cx: &Ctx) -> Option<Act> {
    let Some(run) = data.run() else {
        theme::empty_state(
            ui,
            theme::icon::INFO,
            cx.t("runs.select.title"),
            cx.t("runs.select"),
        );
        return None;
    };
    let mut act = None;
    let starting = cx.runner.is_some_and(Runner::starting);
    let others = other_active(data.active.as_deref(), run, starting);
    header(state, ui, cx, run, others, &mut act);
    approvals(data, run, ui, cx, &mut act);
    questions(state, run, ui, cx, &mut act);
    interrupted_agents(run, ui, cx, &mut act);
    gap(ui);
    ui.horizontal(|ui| {
        for tab in Tab::ALL {
            ui.selectable_value(&mut state.tab, tab, cx.t(tab.key()));
        }
    });
    ui.add_space(4.0);
    match state.tab {
        Tab::Overview => overview(&mut state.extend, data, run, ui, cx, &mut act),
        Tab::Agent => agent(data, run, ui, cx, &mut act),
        Tab::Log => log(data, run, ui, cx, &mut act),
        Tab::Events => trail(data, ui, cx),
    }
    act
}

/// Starts a block of the detail with the page's gap above it.
fn gap(ui: &mut egui::Ui) {
    ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
}

fn header(
    state: &State,
    ui: &mut egui::Ui,
    cx: &Ctx,
    run: &Run,
    other_active: bool,
    act: &mut Option<Act>,
) {
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let asking = state.confirm_cancel && can_cancel(run);
        // A label that is cut short shows its full text on hover by itself.
        let identity = |ui: &mut egui::Ui| {
            let status = lookup(cx.locale, "runs.status", status_key(run.status));
            theme::badge(ui, run_tone(run.status), &status);
            let title = theme::semibold(run.task.title.clone(), 15.0);
            ui.add(egui::Label::new(title).truncate());
            ui.add(egui::Label::new(theme::muted(ui, &run.flow.name)).truncate());
        };
        if ui.available_width() < NARROW_HEADER {
            // No room for the buttons beside the title: they go on a row of their own.
            ui.horizontal(identity);
            if can_cancel(run) {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        header_buttons(ui, cx, run, other_active, asking, act);
                    })
                });
            }
        } else {
            // The buttons are laid out first, from the right, so a long title cannot push them
            // away.
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    header_buttons(ui, cx, run, other_active, asking, act);
                    ui.with_layout(Layout::left_to_right(Align::Center), identity);
                })
            });
        }
        if let Some(cause) = &run.cause {
            let text = cx.locale.format(
                "runs.meta.cause",
                &[("cause", &lookup(cx.locale, "runs.code", cause))],
            );
            theme::notice(ui, Tone::Danger, &text);
        }
        step_failures(ui, cx, run);
        let mut meta = vec![format!(
            "{}: {}",
            cx.t("runs.meta.started"),
            minute(&run.created_at)
        )];
        if let Some(at) = &run.finished_at {
            meta.push(format!("{}: {}", cx.t("runs.meta.finished"), minute(at)));
        }
        if !run.branch.is_empty() {
            meta.push(format!("{}: {}", cx.t("runs.meta.branch"), run.branch));
        }
        if !run.base_commit.is_empty() {
            let base: String = run.base_commit.chars().take(10).collect();
            meta.push(format!("{}: {base}", cx.t("runs.meta.base")));
        }
        // It wraps, so the branch and the base commit are always there to read.
        ui.add(egui::Label::new(theme::muted(ui, meta.join(" · "))).wrap());
        if asking {
            theme::notice(ui, Tone::Danger, cx.t("runs.cancel.confirm"));
        }
    });
}

/// The most failing steps the header names. The steps table lists every one.
const FAILURE_NOTICES: usize = 3;

/// One notice for each step that is blocked or failed, with its cause. A run that waits on a
/// blocked step has no cause of its own, so this is what names the step to look at.
fn step_failures(ui: &mut egui::Ui, cx: &Ctx, run: &Run) {
    let failing: Vec<(&NodeState, &String)> = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Blocked | NodeStatus::Failed))
        .filter_map(|n| n.failure.as_ref().map(|code| (n, code)))
        .collect();
    for (node, code) in failing.iter().take(FAILURE_NOTICES) {
        let text = cx.locale.format(
            "runs.failure.node",
            &[
                ("node", &logs::plain(&node.node_id)),
                ("cause", &lookup(cx.locale, "runs.code", code)),
            ],
        );
        theme::notice(ui, Tone::Danger, &text);
    }
    if failing.len() > FAILURE_NOTICES {
        let more = (failing.len() - FAILURE_NOTICES).to_string();
        let text = cx.locale.format("runs.failure.more", &[("count", &more)]);
        ui.label(theme::muted(ui, text));
    }
}

/// Under this width the header's buttons do not fit beside the title and go below it.
const NARROW_HEADER: f32 = 520.0;

/// The header's buttons, added from the right: Cancel and Resume, or the two that confirm.
fn header_buttons(
    ui: &mut egui::Ui,
    cx: &Ctx,
    run: &Run,
    other_active: bool,
    asking: bool,
    act: &mut Option<Act>,
) {
    if asking {
        if ui
            .add(theme::secondary_button(cx.t("runs.action.keep")))
            .clicked()
        {
            *act = Some(Act::KeepRun);
        }
        let confirm = theme::danger_button(ui, cx.t("runs.action.cancel_confirm"));
        if ui.add(confirm).clicked() {
            *act = Some(Act::Send(Command::Cancel(run.id.clone())));
        }
    } else if can_cancel(run) {
        if ui
            .add(theme::danger_button(ui, cx.t("runs.action.cancel")))
            .clicked()
        {
            *act = Some(Act::AskCancel);
        }
        if run.status == RunStatus::Interrupted {
            let resume = ui.add_enabled(
                can_resume(run, other_active),
                theme::primary_button(ui, cx.t("runs.action.resume")),
            );
            if resume.clicked() {
                *act = Some(Act::Send(Command::Resume(run.id.clone())));
            }
            if other_active {
                resume.on_disabled_hover_text(cx.t("runs.start.busy"));
            }
        }
    }
}

/// What waits for the operator, in the warning tone so it is not missed.
fn approvals(data: &Data, run: &Run, ui: &mut egui::Ui, cx: &Ctx, act: &mut Option<Act>) {
    let pending: Vec<&Approval> = data
        .approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .collect();
    let p = theme::palette(ui);
    for approval in pending {
        gap(ui);
        egui::Frame::new()
            .fill(p.warning_bg)
            .stroke(Stroke::new(1.0, p.warning.gamma_multiply(0.5)))
            .corner_radius(egui::CornerRadius::same(theme::CARD_RADIUS))
            .inner_margin(egui::Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = theme::labeled(theme::icon::WARNING, cx.t("runs.approvals.title"));
                ui.label(theme::semibold(title, 15.0).color(p.warning));
                let action = lookup(cx.locale, "runs.approval", approval.action.key());
                let text = match &approval.node_id {
                    Some(node) => cx.locale.format(
                        "runs.approvals.for_node",
                        &[("action", &action), ("node", node)],
                    ),
                    None => action,
                };
                ui.label(theme::semibold(text, 17.0));
                // The muted color is too faint on the warning fill.
                if let Some(branch) = &approval.branch {
                    let text = cx
                        .locale
                        .format("runs.approvals.branch", &[("branch", branch)]);
                    ui.label(RichText::new(text).color(p.secondary));
                }
                if let Some(at) = &approval.expires_at {
                    let text = cx
                        .locale
                        .format("runs.approvals.expires", &[("at", &minute(at))]);
                    ui.label(RichText::new(text).color(p.secondary));
                }
                approval_subject(ui, cx, run, approval);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let allowed = can_decide(run, approval);
                    let approve = ui.add_enabled(
                        allowed,
                        theme::primary_button(ui, cx.t("runs.action.approve")),
                    );
                    if approve.clicked() {
                        *act = Some(Act::Send(Command::Approve(approval.id.clone())));
                    }
                    let reject = ui.add_enabled(
                        allowed,
                        theme::danger_button(ui, cx.t("runs.action.reject")),
                    );
                    if reject.clicked() {
                        *act = Some(Act::Send(Command::Reject(approval.id.clone())));
                    }
                });
            });
    }
}

/// What an agent asked, in the warning tone like an approval, with a box for the answer. The
/// question is the agent's text: drawn as a plain label, cleaned and bounded, never as Markdown.
fn interrupted_agents(run: &Run, ui: &mut egui::Ui, cx: &Ctx, act: &mut Option<Act>) {
    let live = is_live(run);
    if !live && run.status != RunStatus::Interrupted {
        return;
    }
    for node in &run.nodes {
        let mut paused = node
            .agent_instances
            .iter()
            .enumerate()
            .filter(|(_, agent)| agent.status == InstanceStatus::AwaitingResume)
            .peekable();
        if paused.peek().is_none() {
            continue;
        }
        gap(ui);
        theme::subheading(ui, cx.t("runs.resume.title"));
        ui.label(&node.node_id);
        for (index, agent) in paused {
            ui.horizontal_wrapped(|ui| {
                ui.label(cx.locale.format(
                    "runs.resume.agent",
                    &[("instance", &(index + 1).to_string())],
                ));
                if agent.session.is_some() {
                    if ui
                        .add_enabled(
                            live,
                            theme::primary_button(ui, cx.t("runs.action.resume_agent")),
                        )
                        .clicked()
                    {
                        *act = Some(Act::Send(Command::ResumeAgent {
                            run: run.id.clone(),
                            node: node.node_id.clone(),
                            instance: index as u32,
                            dispatch: agent.dispatch,
                        }));
                    }
                } else if let Some(code) = &agent.resume_failure {
                    ui.label(lookup(cx.locale, "runs.code", code));
                } else {
                    ui.label(cx.t("runs.resume.unavailable"));
                }
            });
        }
        if live
            && node.can_restart_interrupted()
            && ui
                .add(theme::secondary_button(cx.t("runs.action.restart_step")))
                .clicked()
        {
            *act = Some(Act::Send(Command::Retry {
                run: run.id.clone(),
                node: node.node_id.clone(),
            }));
        }
    }
}

fn questions(state: &mut State, run: &Run, ui: &mut egui::Ui, cx: &Ctx, act: &mut Option<Act>) {
    let p = theme::palette(ui);
    let asking = run
        .nodes
        .iter()
        .filter(|node| node.status == NodeStatus::AwaitingAnswer)
        .flat_map(|node| {
            node.agent_instances
                .iter()
                .enumerate()
                .filter_map(move |(index, instance)| {
                    let target = QuestionTarget {
                        instance: index as u32,
                        round: node.round,
                        question: instance.question_id,
                    };
                    instance
                        .question
                        .as_deref()
                        .map(|question| (node, target, question))
                })
        });
    state.answers.retain(|(run_id, node, target), _| {
        run_id != &run.id
            || asking
                .clone()
                .any(|(pending, current, _)| &pending.node_id == node && current == *target)
    });
    for (node, target, question) in asking {
        gap(ui);
        egui::Frame::new()
            .fill(p.warning_bg)
            .stroke(Stroke::new(1.0, p.warning.gamma_multiply(0.5)))
            .corner_radius(egui::CornerRadius::same(theme::CARD_RADIUS))
            .inner_margin(egui::Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = theme::labeled(theme::icon::WARNING, cx.t("runs.questions.title"));
                ui.label(theme::semibold(title, 15.0).color(p.warning));
                let instance = (target.instance + 1).to_string();
                let text = cx.locale.format(
                    "runs.questions.for_instance",
                    &[("node", &node.node_id), ("instance", &instance)],
                );
                ui.label(RichText::new(text).color(p.secondary));
                egui::ScrollArea::vertical()
                    .id_salt(("question", &node.node_id, target))
                    .max_height(APPROVAL_HEIGHT)
                    .show(ui, |ui| {
                        // A line at a time: `plain` turns a line break into a space.
                        for line in question.lines() {
                            let text = RichText::new(logs::plain(line)).size(15.0);
                            ui.add(egui::Label::new(text).wrap());
                        }
                    });
                ui.add_space(4.0);
                let draft = state
                    .answers
                    .entry((run.id.clone(), node.node_id.clone(), target))
                    .or_default();
                widgets::text_area(ui, cx.t("runs.questions.answer"), draft, 3);
                let too_long = draft.trim().chars().count() > report::MAX_ANSWER;
                if too_long {
                    let max = report::MAX_ANSWER.to_string();
                    let text = cx
                        .locale
                        .format("runs.questions.too_long", &[("max", &max)]);
                    ui.label(RichText::new(text).color(p.danger));
                }
                let ready = is_live(run) && !draft.trim().is_empty() && !too_long;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(ready, theme::primary_button(ui, cx.t("runs.action.answer")))
                        .clicked()
                    {
                        *act = Some(Act::Send(Command::Answer {
                            run: run.id.clone(),
                            node: node.node_id.clone(),
                            target,
                            text: draft.trim().to_owned(),
                        }));
                    }
                    if ui
                        .add_enabled(is_live(run), egui::Button::new(cx.t("runs.action.decline")))
                        .clicked()
                    {
                        *act = Some(Act::Send(Command::Decline {
                            run: run.id.clone(),
                            node: node.node_id.clone(),
                            target,
                        }));
                    }
                });
            });
    }
}

/// The tallest the text under an approval grows before it scrolls, so the buttons stay in view.
const APPROVAL_HEIGHT: f32 = 320.0;
/// The most characters of a plan item's description drawn.
const SHOWN_DESCRIPTION: usize = 2000;
/// The most lines of a report that is not a plan drawn.
const SHOWN_RAW_LINES: usize = 120;
/// The most reports of one step drawn (a step with several instances has one each).
const SHOWN_REPORTS: usize = 8;

/// What is being approved, so Approve and Reject are not asked blind. A gate or a node that
/// waits shows what the steps before it produced, a pull request its title, and the budget what
/// was spent. Plans and reports are an agent's text: they are drawn as plain labels, cleaned and
/// bounded, and never read as Markdown, a link or a command.
fn approval_subject(ui: &mut egui::Ui, cx: &Ctx, run: &Run, approval: &Approval) {
    let p = theme::palette(ui);
    let line = |ui: &mut egui::Ui, text: String| {
        ui.add(egui::Label::new(RichText::new(text).color(p.secondary)).wrap());
    };
    match approval.action {
        ApprovalAction::OpenPullRequest => {
            let title = logs::plain(&run.task.title);
            line(
                ui,
                cx.locale
                    .format("runs.approvals.pr_title", &[("title", &title)]),
            );
        }
        ApprovalAction::Budget => {}
        ApprovalAction::Gate | ApprovalAction::StartNode => {
            let Some(node) = approval
                .node_id
                .as_ref()
                .and_then(|id| run.flow.nodes.iter().find(|n| n.id == *id))
            else {
                return;
            };
            if approval.action == ApprovalAction::StartNode {
                let kind = lookup(cx.locale, "workflows.kind", node.kind.key());
                let agent = node
                    .profile_id
                    .as_ref()
                    .and_then(|id| run.profiles.iter().find(|p| p.id == *id))
                    .map_or(String::new(), |p| format!(" ({})", logs::plain(&p.name)));
                line(
                    ui,
                    cx.locale.format(
                        "runs.approvals.step",
                        &[("kind", &format!("{kind}{agent}"))],
                    ),
                );
            }
            let id = egui::Id::unique(("approval-subject", &approval.id));
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(APPROVAL_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut drawn = false;
                    for state in sources(run, &node.depends_on) {
                        drawn |= produced(ui, cx, state, id);
                    }
                    // A step with nothing before it has nothing to show, which is not a fault.
                    if !drawn && !node.depends_on.is_empty() {
                        ui.label(theme::muted(ui, cx.t("runs.approvals.no_output")));
                    }
                });
        }
        ApprovalAction::Push => {}
    }
    if matches!(
        approval.action,
        ApprovalAction::Budget | ApprovalAction::OpenPullRequest | ApprovalAction::Push
    ) {
        let text = cx.locale.format(
            "runs.approvals.budget_used",
            &[
                ("used", &money(run.totals.cost_usd)),
                ("limit", &money(cost_limit(run))),
            ],
        );
        line(ui, text);
    }
}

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

/// What one step produced, for the operator to read: its plan items, or its reports. `false`
/// when it produced nothing to show.
fn produced(ui: &mut egui::Ui, cx: &Ctx, state: &NodeState, id: egui::Id) -> bool {
    let id = id.with(&state.node_id);
    if !state.items.is_empty() {
        let items: Vec<(&str, &str, &[String])> = state
            .items
            .iter()
            .map(|i| (i.title.as_str(), i.description.as_str(), i.paths.as_slice()))
            .collect();
        plan_items(ui, cx, state, None, &items, id);
        return true;
    }
    let reports: Vec<&String> = state
        .reports
        .iter()
        .filter(|r| !r.trim().is_empty())
        .collect();
    for (n, text) in reports.iter().take(SHOWN_REPORTS).enumerate() {
        let id = id.with(("report", n));
        if let Ok(Report::Plan(plan)) = report::validate(report::PLAN, text) {
            let items: Vec<(&str, &str, &[String])> = plan
                .items
                .iter()
                .map(|i| (i.title.as_str(), i.description.as_str(), i.paths.as_slice()))
                .collect();
            plan_items(ui, cx, state, Some(&plan.summary), &items, id);
            continue;
        }
        ui.label(theme::semibold(logs::plain(&state.node_id), 14.0));
        egui::CollapsingHeader::new(cx.t("runs.approvals.raw"))
            .id_salt(id)
            .default_open(false)
            .show(ui, |ui| {
                // Built only while the fold is open.
                let pretty = serde_json::from_str::<serde_json::Value>(text)
                    .and_then(|v| serde_json::to_string_pretty(&v))
                    .unwrap_or_else(|_| text.to_string());
                for line in pretty.lines().take(SHOWN_RAW_LINES) {
                    ui.add(
                        egui::Label::new(RichText::new(logs::plain(line)).monospace().small())
                            .wrap(),
                    );
                }
                if pretty.lines().count() > SHOWN_RAW_LINES {
                    ui.label(theme::muted(ui, cx.t("runs.approvals.report_cut")));
                }
            });
    }
    if reports.len() > SHOWN_REPORTS {
        let count = (reports.len() - SHOWN_REPORTS).to_string();
        let text = cx
            .locale
            .format("runs.approvals.more_reports", &[("count", &count)]);
        ui.label(theme::muted(ui, text));
    }
    !reports.is_empty()
}

/// A plan item's description as plain text, cut at `SHOWN_DESCRIPTION` characters, and whether
/// it was cut.
fn bounded_description(text: &str) -> (String, bool) {
    let head: String = text.chars().take(SHOWN_DESCRIPTION).collect();
    let lines: Vec<String> = head.lines().map(logs::plain).collect();
    (lines.join("\n"), text.chars().count() > SHOWN_DESCRIPTION)
}

/// A plan: its summary and one fold for each item, with its title, description and paths.
fn plan_items(
    ui: &mut egui::Ui,
    cx: &Ctx,
    state: &NodeState,
    summary: Option<&str>,
    items: &[(&str, &str, &[String])],
    id: egui::Id,
) {
    let node = logs::plain(&state.node_id);
    ui.label(theme::semibold(
        cx.locale.format("runs.approvals.plan", &[("node", &node)]),
        14.0,
    ));
    if let Some(summary) = summary {
        ui.add(egui::Label::new(logs::plain(summary)).wrap());
    }
    for (n, (title, description, paths)) in items.iter().take(MAX_PLAN_ITEMS).enumerate() {
        // A fold's title does not wrap, so a long one is cut.
        let title: String = format!("{}. {}", n + 1, logs::plain(title))
            .chars()
            .take(SHOWN_TITLE)
            .collect();
        egui::CollapsingHeader::new(title)
            .id_salt(id.with(n))
            .default_open(true)
            .show(ui, |ui| {
                let (text, cut) = bounded_description(description);
                ui.add(egui::Label::new(text).wrap());
                if cut {
                    let max = SHOWN_DESCRIPTION.to_string();
                    let note = cx.locale.format("runs.text.cut", &[("count", &max)]);
                    ui.label(theme::muted(ui, note));
                }
                if !paths.is_empty() {
                    let list: Vec<String> = paths.iter().map(|p| logs::plain(p)).collect();
                    let text = cx
                        .locale
                        .format("runs.approvals.item_paths", &[("paths", &list.join(", "))]);
                    ui.add(egui::Label::new(RichText::new(text).monospace().small()).wrap());
                }
            });
    }
    if items.len() > MAX_PLAN_ITEMS {
        let count = (items.len() - MAX_PLAN_ITEMS).to_string();
        let text = cx
            .locale
            .format("runs.approvals.more_items", &[("count", &count)]);
        ui.label(theme::muted(ui, text));
    }
}

fn overview(
    extend: &mut HashMap<(String, String), u32>,
    data: &Data,
    run: &Run,
    ui: &mut egui::Ui,
    cx: &Ctx,
    act: &mut Option<Act>,
) {
    egui::ScrollArea::vertical()
        .id_salt("run-overview")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            totals(ui, cx, run);
            nodes(extend, data, run, ui, cx, act);
            dynamic_steps(run, ui, cx);
        });
}

fn totals(ui: &mut egui::Ui, cx: &Ctx, run: &Run) {
    let (totals, budget) = (&run.totals, &run.budget);
    let of = |used: String, limit: String| {
        cx.locale
            .format("runs.totals.of", &[("used", &used), ("limit", &limit)])
    };
    let rows = [
        (
            cx.t("runs.totals.cost"),
            of(money(totals.cost_usd), money(cost_limit(run))),
        ),
        (
            cx.t("runs.totals.tokens"),
            of(
                totals.tokens.to_string(),
                budget.max_total_tokens.to_string(),
            ),
        ),
        (
            cx.t("runs.totals.agent_runs"),
            of(
                totals.agent_runs.to_string(),
                budget.max_agent_runs.to_string(),
            ),
        ),
        (
            cx.t("runs.totals.runtime"),
            of(
                duration(totals.runtime_seconds),
                duration(u64::from(budget.max_runtime_minutes) * 60),
            ),
        ),
    ];
    theme::section(ui, cx.t("runs.totals.title"), None, |ui| {
        theme::kv_grid(ui, "run-totals", &rows);
        if cost_unreported(run) {
            ui.label(theme::muted(ui, cx.t("runs.totals.unreported")));
        }
    });
}

/// How much a limit is extended by, unless the operator types another number.
const EXTEND_BY: u32 = 50;

fn nodes(
    extend: &mut HashMap<(String, String), u32>,
    data: &Data,
    run: &Run,
    ui: &mut egui::Ui,
    cx: &Ctx,
    act: &mut Option<Act>,
) {
    theme::section(ui, cx.t("runs.nodes.title"), None, |ui| {
        egui::Grid::new("run-nodes")
            .num_columns(7)
            .striped(true)
            .spacing([20.0, 10.0])
            .show(ui, |ui| {
                for key in [
                    "runs.nodes.node",
                    "runs.nodes.kind",
                    "runs.nodes.status",
                    "runs.nodes.attempts",
                    "runs.nodes.instances",
                    "runs.nodes.failure",
                    "runs.nodes.actions",
                ] {
                    ui.label(theme::semibold(cx.t(key), 14.0));
                }
                ui.end_row();
                for node in &run.nodes {
                    let flow_node = run.flow_node(&node.node_id);
                    let picked = data.node.as_deref() == Some(node.node_id.as_str());
                    if ui.selectable_label(picked, &node.node_id).clicked() {
                        *act = Some(Act::Node(node.node_id.clone()));
                    }
                    let kind = flow_node.map_or("", |n| n.kind.key());
                    ui.label(lookup(cx.locale, "workflows.kind", kind));
                    theme::badge(
                        ui,
                        node_tone(node.status),
                        &lookup(cx.locale, "runs.node_status", node_status_key(node.status)),
                    );
                    let retries = flow_node
                        .filter(|n| n.on_failure.action == FailureAction::Retry)
                        .map(|n| n.on_failure.max_retries);
                    ui.label(match retries {
                        Some(max) => cx.locale.format(
                            "runs.nodes.attempts_of",
                            &[
                                ("used", &node.attempts.to_string()),
                                ("max", &max.to_string()),
                            ],
                        ),
                        None => node.attempts.to_string(),
                    });
                    ui.label(if node.instances > 0 {
                        format!("{}/{}", node.finished, node.instances)
                    } else {
                        "-".to_owned()
                    });
                    match &node.failure {
                        Some(code) => {
                            let text = lookup(cx.locale, "runs.code", code);
                            ui.add(egui::Label::new(&text).truncate())
                                .on_hover_text(text);
                        }
                        None => {
                            ui.label("-");
                        }
                    }
                    ui.horizontal(|ui| {
                        if can_extend(run, &node.node_id) {
                            let key = (run.id.clone(), node.node_id.clone());
                            let by = extend.entry(key).or_insert(EXTEND_BY);
                            ui.add(egui::DragValue::new(by).range(1..=MAX_LIMIT_EXTENSION));
                            let hint = cx
                                .locale
                                .format("runs.action.extend_hint", &[("n", &by.to_string())]);
                            if ui
                                .add(theme::ghost_button(cx.t("runs.action.extend")))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                *act = Some(Act::Send(Command::ExtendLimit {
                                    run: run.id.clone(),
                                    node: node.node_id.clone(),
                                    by: *by,
                                }));
                            }
                        }
                        if can_retry(run, &node.node_id)
                            && theme::icon_button(
                                ui,
                                theme::icon::ARROW_CLOCKWISE,
                                cx.t("runs.action.retry"),
                                true,
                            )
                            .clicked()
                        {
                            *act = Some(Act::Send(Command::Retry {
                                run: run.id.clone(),
                                node: node.node_id.clone(),
                            }));
                        }
                        if can_skip(run, &node.node_id)
                            && ui
                                .add(theme::ghost_button(cx.t("runs.action.skip")))
                                .clicked()
                        {
                            *act = Some(Act::Send(Command::Skip {
                                run: run.id.clone(),
                                node: node.node_id.clone(),
                            }));
                        }
                    });
                    ui.end_row();
                }
            });
    });
}

/// The most plan items listed for a fan-out, and the most characters of a title.
const SHOWN_ITEMS: usize = 8;
const SHOWN_TITLE: usize = 120;

/// What the dynamic steps decided: a fan-out's plan items, a decision's choice and count, and
/// a step left out because it was not chosen. The text is what an agent wrote, so it is shown
/// as plain text, cut short.
fn dynamic_steps(run: &Run, ui: &mut egui::Ui, cx: &Ctx) {
    let shown =
        |text: &str, max: usize| -> String { logs::plain(text).chars().take(max).collect() };
    let steps: Vec<&NodeState> = run
        .nodes
        .iter()
        .filter(|n| n.decision.is_some() || !n.items.is_empty() || n.skip_reason.is_some())
        .collect();
    if steps.is_empty() {
        return;
    }
    theme::section(ui, cx.t("runs.dynamic.title"), None, |ui| {
        for node in steps {
            ui.label(theme::semibold(node.node_id.clone(), 15.0));
            if let Some(decision) = &node.decision {
                let choice = shown(&decision.choice, SHOWN_TITLE);
                ui.label(match decision.count {
                    Some(count) => cx.locale.format(
                        "runs.dynamic.decision_count",
                        &[("choice", &choice), ("count", &count.to_string())],
                    ),
                    None => cx
                        .locale
                        .format("runs.dynamic.decision", &[("choice", &choice)]),
                });
            }
            if !node.items.is_empty() {
                let count = node.items.len().to_string();
                ui.label(cx.locale.format("runs.dynamic.items", &[("count", &count)]));
                for (n, item) in node.items.iter().take(SHOWN_ITEMS).enumerate() {
                    ui.label(format!("{}. {}", n + 1, shown(&item.title, SHOWN_TITLE)));
                }
                let more = node.items.len().saturating_sub(SHOWN_ITEMS);
                if more > 0 {
                    let more = more.to_string();
                    let text = cx.locale.format("runs.dynamic.more", &[("count", &more)]);
                    ui.label(theme::muted(ui, &text));
                }
            }
            if let Some(reason) = &node.skip_reason {
                let reason = lookup(cx.locale, "runs.code", reason);
                let text = cx
                    .locale
                    .format("runs.dynamic.skipped", &[("reason", &reason)]);
                ui.label(text);
            }
            ui.add_space(6.0);
        }
    });
}

/// The step's name, the chooser of its logs and the notices that come before any line. `None`
/// when one of them said there is nothing to show.
fn log_head<'a>(
    data: &'a Data,
    run: &Run,
    ui: &mut egui::Ui,
    cx: &Ctx,
    act: &mut Option<Act>,
) -> Option<&'a Tail> {
    let Some(node) = &data.node else {
        theme::empty_state(
            ui,
            theme::icon::INFO,
            cx.t("runs.log.title"),
            cx.t("runs.log.choose"),
        );
        return None;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(node).monospace());
        if data.log.files.len() > 1 {
            let key = |file: &LogFile| format!("{}-{}", file.round, file.instance);
            let options: Vec<(String, String)> = data
                .log
                .files
                .iter()
                .map(|file| {
                    let name = cx.locale.format(
                        "runs.log.file",
                        &[
                            ("instance", &file.instance.to_string()),
                            ("round", &file.round.to_string()),
                        ],
                    );
                    (key(file), name)
                })
                .collect();
            let shown = data.log.shown.as_ref().map(key).unwrap_or_default();
            let mut picked = shown.clone();
            widgets::pick_id(ui, "run-log-file", &mut picked, &options, "");
            if picked != shown
                && let Some(file) = data.log.files.iter().find(|f| key(f) == picked)
            {
                *act = Some(Act::Log(file.clone()));
            }
        }
    });
    // The cause comes before any line, and a step that left no log still says why it stopped.
    let state = run.node(node);
    let mut explained = false;
    if let Some(code) = state.and_then(|n| n.failure.as_ref()) {
        theme::notice(ui, Tone::Danger, &lookup(cx.locale, "runs.code", code));
        explained = true;
    }
    if let Some(state) = state
        && run
            .flow
            .nodes
            .iter()
            .any(|n| n.id == *node && n.kind == NodeKind::TestPipeline)
    {
        explained |= test_results(ui, cx, state);
    }
    let Some(tail) = &data.log.tail else {
        if data.log.files.is_empty() && explained {
            return None;
        }
        let key = if data.log.files.is_empty() {
            "runs.log.empty"
        } else {
            "runs.log.unreadable"
        };
        ui.label(theme::muted(ui, cx.t(key)));
        return None;
    };
    if tail.cut {
        ui.label(theme::muted(ui, cx.t("runs.log.cut")));
    }
    Some(tail)
}

/// What a test step ran: each command with its exit code and the end of its output. SAIO runs
/// the commands itself and keeps no log of them, so this is where a failure can be read. The
/// output is a program's, so it is plain text. The failed command is open. `false` when nothing
/// was drawn: the step has not finished, so there is nothing to say yet.
fn test_results(ui: &mut egui::Ui, cx: &Ctx, node: &NodeState) -> bool {
    let Some(text) = node.reports.first() else {
        return none_recorded(ui, cx, node);
    };
    // Parsed once for as long as the text is the same, not on every frame.
    let key = egui::Id::unique(("run-test-report", text));
    let cached = ui
        .ctx()
        .data(|d| d.get_temp::<std::sync::Arc<Option<TestReport>>>(key));
    let report = cached.unwrap_or_else(|| {
        let parsed = serde_json::from_str::<TestReport>(text)
            .ok()
            .filter(|r| r.version == report::TEST);
        let parsed = std::sync::Arc::new(parsed);
        ui.ctx().data_mut(|d| d.insert_temp(key, parsed.clone()));
        parsed
    });
    let Some(report) = report.as_ref() else {
        return none_recorded(ui, cx, node);
    };
    ui.label(theme::semibold(cx.t("runs.tests.title"), 15.0));
    for (n, result) in report.results.iter().enumerate() {
        let code = result
            .exit_code
            .map_or("-".to_owned(), |code| code.to_string());
        let head = cx.locale.format(
            "runs.tests.command",
            &[("command", &logs::plain(&result.command)), ("code", &code)],
        );
        let (tone, key) = if result.passed {
            (Tone::Success, "runs.tests.passed")
        } else {
            (Tone::Danger, "runs.tests.failed")
        };
        let id = egui::Id::unique(("run-test", &node.node_id, node.round, n));
        egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            !result.passed,
        )
        .show_header(ui, |ui| {
            theme::badge(ui, tone, cx.t(key));
            ui.add(egui::Label::new(RichText::new(head).monospace().small()).truncate());
        })
        .body(|ui| {
            for line in result.output.lines() {
                ui.add(
                    egui::Label::new(RichText::new(logs::plain(line)).monospace().small()).wrap(),
                );
            }
        });
    }
    if report.not_run > 0 {
        let count = report.not_run.to_string();
        let text = cx.locale.format("runs.tests.not_run", &[("count", &count)]);
        ui.label(theme::muted(ui, text));
    }
    true
}

/// A finished test step with no readable report says so. One that has not finished says nothing.
fn none_recorded(ui: &mut egui::Ui, cx: &Ctx, node: &NodeState) -> bool {
    let finished = matches!(
        node.status,
        NodeStatus::Succeeded | NodeStatus::Failed | NodeStatus::Blocked
    );
    if finished {
        ui.label(theme::muted(ui, cx.t("runs.tests.none")));
    }
    finished
}

fn log(data: &Data, run: &Run, ui: &mut egui::Ui, cx: &Ctx, act: &mut Option<Act>) {
    let Some(tail) = log_head(data, run, ui, cx, act) else {
        return;
    };
    if tail.lines.is_empty() {
        ui.label(theme::muted(ui, cx.t("runs.log.empty")));
        return;
    }
    egui::Frame::new()
        .fill(theme::palette(ui).raised)
        .corner_radius(egui::CornerRadius::same(theme::WIDGET_RADIUS))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("run-log")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for line in &tail.lines {
                        ui.add(egui::Label::new(RichText::new(line).monospace().small()).wrap());
                    }
                });
        });
}

/// The conversation of the step: what the agent said and thought, and one row for each tool
/// call. Thinking and tool calls are folded, and the view follows the end while the step runs.
fn agent(data: &Data, run: &Run, ui: &mut egui::Ui, cx: &Ctx, act: &mut Option<Act>) {
    let Some(tail) = log_head(data, run, ui, cx, act) else {
        return;
    };
    if data.log.chat.is_empty() {
        let key = if tail.lines.is_empty() {
            "runs.log.empty"
        } else {
            "runs.chat.empty"
        };
        ui.label(theme::muted(ui, cx.t(key)));
        return;
    }
    let node = data.node.as_deref().unwrap_or_default();
    let running = run
        .node(node)
        .is_some_and(|n| n.status == NodeStatus::Running);
    let (round, instance) = data
        .log
        .shown
        .as_ref()
        .map_or((0, 0), |f| (f.round, f.instance));
    let base = egui::Id::unique(("run-chat", &run.id, node, round, instance));
    let last = data.log.chat.len() - 1;
    egui::Frame::new()
        .fill(theme::palette(ui).raised)
        .corner_radius(egui::CornerRadius::same(theme::WIDGET_RADIUS))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("run-chat")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (i, entry) in data.log.chat.iter().enumerate() {
                        chat_entry(ui, cx, entry, base.with(i), running && i == last);
                        ui.add_space(6.0);
                    }
                    if running {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                });
        });
}

fn chat_entry(ui: &mut egui::Ui, cx: &Ctx, entry: &Entry, id: egui::Id, live: bool) {
    match entry {
        Entry::Text(text) => {
            ui.add(egui::Label::new(text).wrap());
        }
        Entry::Thinking(text) => {
            let key = if live {
                "runs.chat.thinking_live"
            } else {
                "runs.chat.thinking"
            };
            egui::CollapsingHeader::new(theme::muted(ui, cx.t(key)))
                .id_salt(id)
                .default_open(false)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(theme::muted(ui, text)).wrap());
                });
        }
        Entry::Tool(tool) => tool_row(ui, cx, tool, id),
        Entry::Started { model } => {
            let mut text = cx.t("runs.chat.started").to_owned();
            if !model.is_empty() {
                text = format!("{text} · {model}");
            }
            ui.label(theme::muted(ui, text));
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
            let mut text = cx.t(key).to_owned();
            if let Some(turns) = turns {
                let turns = cx
                    .locale
                    .format("runs.chat.turns", &[("n", &turns.to_string())]);
                text = format!("{text} · {turns}");
            }
            if let Some(cost) = cost {
                text = format!("{text} · ${cost:.2}");
            }
            ui.label(theme::muted(ui, text));
            if let Some(message) = message {
                theme::notice(ui, Tone::Danger, message);
            }
        }
        Entry::Raw(text) => {
            ui.add(egui::Label::new(RichText::new(text).monospace().small()).wrap());
        }
        Entry::Full => {
            ui.label(theme::muted(ui, cx.t("runs.chat.full")));
        }
        Entry::Cut => {
            ui.label(theme::muted(ui, cx.t("runs.chat.cut")));
        }
    }
}

/// One tool call: its state as a word and a color, its name and what it works on, and the
/// input and output behind a fold.
fn tool_row(ui: &mut egui::Ui, cx: &Ctx, tool: &Tool, id: egui::Id) {
    let (tone, key) = match tool.state {
        ToolState::Running => (Tone::Info, "runs.chat.running"),
        ToolState::Done => (Tone::Success, "runs.chat.done"),
        ToolState::Failed => (Tone::Danger, "runs.chat.tool_failed"),
    };
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
        .show_header(ui, |ui| {
            theme::badge(ui, tone, cx.t(key));
            ui.label(theme::semibold(&tool.name, 13.0));
            if !tool.summary.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&tool.summary).monospace().small()).truncate(),
                );
            }
        })
        .body(|ui| {
            chat_block(ui, cx.t("runs.chat.input"), &tool.input);
            if let Some(output) = &tool.output {
                chat_block(ui, cx.t("runs.chat.output"), output);
            }
        });
}

fn chat_block(ui: &mut egui::Ui, title: &str, text: &str) {
    ui.label(theme::muted(ui, title));
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).monospace().small()).wrap());
    });
}

fn trail(data: &Data, ui: &mut egui::Ui, cx: &Ctx) {
    if data.events.is_empty() {
        theme::empty_state(
            ui,
            theme::icon::INFO,
            cx.t("runs.events.title"),
            cx.t("runs.events.none"),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("run-events-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::section(ui, "", None, |ui| {
                egui::Grid::new("run-events")
                    .num_columns(5)
                    .striped(true)
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        for key in [
                            "runs.events.time",
                            "runs.events.actor",
                            "runs.events.event",
                            "runs.events.node",
                            "runs.events.detail",
                        ] {
                            ui.label(theme::semibold(cx.t(key), 14.0));
                        }
                        ui.end_row();
                        for event in data.events.iter().rev().take(MAX_EVENTS) {
                            ui.label(RichText::new(clock(&event.at)).monospace());
                            ui.label(lookup(cx.locale, "runs.actor", actor_key(event.actor)));
                            ui.label(lookup(cx.locale, "runs.event", event_key(event.kind)));
                            ui.label(event.node_id.as_deref().unwrap_or("-"));
                            ui.label(match &event.detail {
                                Some(detail) => event_detail(cx.locale, event.kind, detail),
                                None => "-".to_owned(),
                            });
                            ui.end_row();
                        }
                    });
            });
        });
}

/// Applies what a frame asked for. Commands go to the runner, which answers with notices.
pub fn apply(state: &mut State, cx: &mut Ctx, act: Act) {
    match act {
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

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
