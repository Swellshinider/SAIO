//! Runs: start a workflow on a task, follow it, and answer what it waits for.
//!
//! A screen only reads runs, events and approvals from the `Store`, and sends the
//! runner commands. The engine decides everything and stores it, so what this draws is
//! always what happened. Reads happen when the runner announces a change and about once
//! a second while a run is live, never every frame.

mod attention;
pub(in crate::ui) mod automation;
mod conflict;
mod overview;
mod panes;
mod queue;
mod render;
mod rules;
mod start_dialog;
mod stream;
mod triggers;
mod view;
mod words;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::InteractiveElementExt as _;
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

use super::confirm::{self, Confirm};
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
use crate::run::{
    Command, MAX_LIMIT_EXTENSION, QuestionTarget, RunTaskSource, Runner, StartRequest,
};
use crate::store::Store;
use crate::theme::{self, Tone};

use attention::*;
use overview::*;
use panes::*;
use render::*;
use rules::*;
use start_dialog::*;
use stream::*;
use view::*;
use words::*;

pub use render::render;
pub use rules::{
    Refusal, can_cancel, can_decide, can_resume, check_flow_start, check_start, other_active,
    startable, startable_flows,
};
pub(crate) use rules::{is_live, preferred_thread_profile};
pub(crate) use view::{
    ApprovalBlock, build_approval_subject, build_run_result, format_raw_report_lines,
    header_failure_notices,
};
pub(crate) use words::{format_minute, format_money, lookup, node_tone, run_badge, run_cost};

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
    pub(crate) revisions: super::plan_revision::State,
    pub(crate) automation: automation::UiState,
    triggers: triggers::TriggerUiState,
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
    conflicts: conflict::UiState,
    confirm_cancel_queued: Option<(String, String)>,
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
    /// Output to follow, set by a read: `true` when another log came on screen, `false`
    /// when the one on screen got new lines.
    new_output: Option<bool>,
    retry_task: Option<gpui_kit::Task<()>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            revisions: super::plan_revision::State::default(),
            automation: automation::UiState::default(),
            triggers: triggers::TriggerUiState::default(),
            data: None,
            stale: false,
            read_at: None,
            selected: None,
            node: None,
            log_file: None,
            task: None,
            flow: None,
            confirm_cancel: false,
            conflicts: conflict::UiState::default(),
            confirm_cancel_queued: None,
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
            new_output: None,
            retry_task: None,
        }
    }
}

impl State {
    /// Drops the inspector split so it takes its sizes again.
    pub(crate) fn reset_split(&mut self) {
        self.split = None;
    }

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

    /// Marks the Runs screen data stale so queue and run changes reload on the next render.
    pub fn mark_stale(&mut self) {
        self.stale = true;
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
        self.automation.invalidate_inputs();
    }

    /// The automation worker announced a status or log change; refresh cached automation state.
    pub fn automation_changed(&mut self) {
        self.automation.mark_stale();
    }

    #[cfg(test)]
    pub fn set_inspector_tab_for_test(&mut self, idx: usize) {
        self.inspector_tab = InspectorTab::from_index(idx);
    }

    #[cfg(test)]
    pub fn set_center_tab_for_test(&mut self, idx: usize) {
        self.tab = Tab::from_index(idx);
    }

    #[cfg(test)]
    pub fn select_node_for_test(&mut self, node: &str) {
        self.node = Some(node.to_owned());
        self.stale = true;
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
        self.automation.mark_stale();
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
        } else if self.conflicts.confirm.take().is_some() {
            true
        } else if self.confirm_cancel {
            self.confirm_cancel = false;
            true
        } else {
            self.confirm_cancel_queued.take().is_some()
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
        self.automation.refresh(&cx.ws.store, cx.app_store);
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
            match load(&cx.ws.store, cx.app_store, cx.root, self) {
                Ok(data) => {
                    self.failed = false;
                    let shown = data.shown_id().map(str::to_owned);
                    if shown != self.last_shown {
                        // Another run is on screen: what was pending for the last one is not
                        // for this one.
                        self.confirm_cancel = false;
                        self.conflicts.confirm = None;
                        self.log_file = None;
                        self.node = None;
                        self.last_shown = shown;
                    }
                    // Prune fold state for runs no longer in the loaded window.
                    self.folds.retain(|key, _| {
                        key.strip_prefix("run:")
                            .and_then(|rest| rest.split_once(':'))
                            .is_some_and(|(id, _)| {
                                data.shown_id() == Some(id) || data.runs.iter().any(|r| r.id == id)
                            })
                    });
                    let same_log = self.data.as_ref().is_some_and(|old| {
                        old.shown_id() == data.shown_id()
                            && old.node == data.node
                            && old.log.shown == data.log.shown
                    });
                    let old_tail = self.data.as_ref().and_then(|old| old.log.tail.as_ref());
                    let new_tail = data.log.tail.as_ref();
                    if !same_log || old_tail.map(|t| &t.lines) != new_tail.map(|t| &t.lines) {
                        self.new_output = Some(!same_log);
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
    /// The oldest run that owns a slot, if any.
    active: Option<String>,
    /// All active runs in the project.
    active_runs: Vec<String>,
    /// Persisted queue entries waiting for project/workflow concurrency slots.
    queue: Vec<RunQueueEntry>,
    queue_state: QueueState,
    /// Project's configured concurrent run limit.
    max_concurrent_runs: u32,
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

// ---- Reading ---------------------------------------------------------------

fn load(store: &Store, app_store: Option<&Store>, root: &Path, state: &State) -> Result<Data> {
    let (flows, hidden) = match app_store {
        Some(app_store) => startable_flows(app_store)?,
        None => (Vec::new(), Vec::new()),
    };
    let mut data = store.snapshot(|store| {
        let recent = store.recent_runs(state.limit)?;
        let active_list = store.active_runs()?;
        let active = active_list.first().map(|run| run.id.clone());
        let active_runs: Vec<String> = active_list.iter().map(|run| run.id.clone()).collect();
        let queue = store.run_queue().unwrap_or_default();
        let queue_state = store.queue_state().unwrap_or_default();
        let max_concurrent_runs = store.budget().map(|b| b.max_concurrent_runs).unwrap_or(1);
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
        Ok(Data {
            runs: recent.runs,
            #[cfg(test)]
            total: recent.total,
            skipped,
            tasks: store.tasks()?,
            flows,
            hidden_flows: 0,
            hidden_reasons: Vec::new(),
            active,
            active_runs,
            queue,
            queue_state,
            max_concurrent_runs,
            shown,
            events,
            approvals,
            node: None,
            log: Log::default(),
        })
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
    /// Confirm the retry, or the skip, of a step stopped on a conflict: (run, step, skip).
    AskDrop(String, String, bool),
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
    match &state.task {
        None => {
            state.task = tasks.first().map(|(id, _)| id.clone());
        }
        Some(current) if !current.is_empty() && !tasks.iter().any(|(id, _)| id == current) => {
            state.task = tasks.first().map(|(id, _)| id.clone());
        }
        Some(_) => {}
    }
    if !flows.is_empty() {
        state.flow = Some(flows[pick(&state.flow, &flows)].0.clone());
    }
    (tasks, flows)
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
        Act::AskDrop(run, node, skip) => state.conflicts.confirm = Some((run, node, skip)),
        Act::Send(command) => {
            state.confirm_cancel = false;
            state.stale = true;
            match cx.runner {
                Some(runner) => runner.send(command),
                None => cx.fail(&Error::Validation("invalid_state")),
            }
        }
        Act::Start => {
            let Some(flow) = state.flow.clone() else {
                return;
            };
            let task = state.task.clone().filter(|t| !t.is_empty());
            let Some(app_store) = cx.app_store else {
                let err = Error::Validation("app_db_unavailable");
                cx.fail(&err);
                state.problem(err.code());
                state.stale = true;
                return;
            };
            // What the form shows may be older than the project: look again at the click.
            let refusal = match &task {
                Some(task_id) => check_start(&cx.ws.store, app_store, task_id, &flow),
                None => check_flow_start(app_store, &flow),
            };
            if let Some(reason) = refusal {
                cx.toasts.push(reason.text(cx.locale), Tone::Danger);
                state.refusal(&reason);
                return;
            }
            let req = StartRequest {
                flow_id: flow,
                flow_version: None,
                task: match task {
                    Some(task_id) => RunTaskSource::Existing(task_id),
                    None => RunTaskSource::None {
                        inputs: Default::default(),
                        trigger: RunTriggerMeta::default(),
                    },
                },
                thread_target: None,
                queue_if_full: true,
                from_queue_id: None,
            };
            let started = match cx.runner {
                Some(runner) => runner.start_request(req),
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

/// Asks before cancelling the run on screen or deleting a trigger.
pub(crate) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if let Some(dialog) = triggers::render_delete_confirm(app, index, cx) {
        return Some(dialog);
    }
    if let Some(dialog) = conflict::render_confirm(app, index, cx) {
        return Some(dialog);
    }
    let state = &app.projects[index].screens.runs;
    if let Some((qid, label)) = state.confirm_cancel_queued.clone() {
        let locale = app.locale;
        let root = app.projects[index].root.clone();
        let r_close = root.clone();
        let ask = Confirm {
            id: "runs-queue-cancel",
            title: locale.text("runs.queue.cancel_title").to_owned(),
            prompt: locale.text("runs.queue.cancel_body").to_owned(),
            subject: Some(label),
            extra: None,
            back: locale.text("runs.action.keep").to_owned(),
            accept: locale.text("runs.action.cancel_confirm").to_owned(),
            blocked: false,
        };
        return Some(confirm::dialog(
            ask,
            move |app| {
                if let Some(i) = app.entry_index(&r_close) {
                    app.projects[i].screens.runs.confirm_cancel_queued = None;
                }
            },
            move |app, cx| {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i].screens.runs.confirm_cancel_queued = None;
                }
                dispatch_act(
                    app,
                    &root,
                    Act::Send(Command::CancelQueued(qid.clone())),
                    cx,
                );
            },
            cx,
        ));
    }
    if !state.confirm_cancel {
        return None;
    }
    let run = state.data.as_ref()?.run().filter(|run| can_cancel(run))?;
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let run_id = run.id.clone();
    let ask = Confirm {
        id: "runs-cancel",
        title: locale.text("runs.action.cancel").to_owned(),
        prompt: locale.text("runs.cancel.confirm").to_owned(),
        subject: Some(run.display_title()),
        extra: None,
        back: locale.text("runs.action.keep").to_owned(),
        accept: locale.text("runs.action.cancel_confirm").to_owned(),
        blocked: false,
    };
    let r_close = root.clone();
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&r_close) {
                app.projects[i].screens.runs.confirm_cancel = false;
            }
        },
        move |app, cx| {
            let command = Command::Cancel(run_id.clone());
            dispatch_act(app, &root, Act::Send(command), cx);
        },
        cx,
    ))
}

fn dispatch_act(app: &mut SaioApp, root: &Path, act: Act, cx: &mut Context<SaioApp>) {
    let Some(idx) = app.entry_index(root) else {
        return;
    };
    let locale = app.locale;
    let app_store = app.app_store.as_ref();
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
        app_store,
        locale,
        toasts,
        root: project_root,
        runner: runner.as_ref(),
    };
    apply(&mut screens.runs, &mut ctx, act);
    cx.notify();
}

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
