//! Runs: what a conversation borrows to follow and control one, the start dialog and the
//! task automation settings.
//!
//! This only reads runs, events and approvals from the `Store`, and sends the runner
//! commands. The engine decides everything and stores it, so what is drawn is always what
//! happened. Reads happen when the runner announces a change and about once a second while
//! the focused run is live, never every frame.

mod attention;
pub(in crate::ui) mod automation;
mod chat;
mod conflict;
mod overview;
mod panes;
mod render;
mod rules;
mod start_dialog;
mod stream;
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
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab as UiTab, TabBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Ctx, markdown, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::error::{Error, Result};
use crate::flow;
use crate::i18n::Locale;
use crate::model::{Task, *};
use crate::run::dynamic;
use crate::run::logs::{self, LogFile, Tail};
use crate::run::report::{self, Report, TestReport};
use crate::run::transcript::{self, Entry, Tool, ToolState};
use crate::run::{Command, MAX_LIMIT_EXTENSION, RunTaskSource, Runner, StartRequest};
use crate::store::Store;
use crate::theme::{self, Tone};

use attention::*;
use overview::*;
use panes::*;
use render::*;
use rules::*;
use stream::*;
use view::*;
use words::*;

pub(crate) use chat::{
    activity, approvals, conflicts, inspector, render_conflict_confirm, step_actions, sync,
};
pub(crate) use render::copy_run_summary;
pub(crate) use rules::is_live;
pub use rules::{
    Refusal, can_cancel, can_decide, can_resume, check_flow_start, check_start, startable,
    startable_flows,
};
pub(crate) use start_dialog::render as render_start_dialog;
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

type ExtendKey = (String, String);

pub struct State {
    pub(crate) revisions: super::plan_revision::State,
    pub(crate) automation: automation::UiState,
    /// The Automations screen, which is told of every change this is told of.
    pub(crate) page: super::automations::State,
    data: Option<Data>,
    /// A change was announced, or the focused run must be read again.
    stale: bool,
    read_at: Option<Instant>,
    /// The focused run: the one the open conversation asked about.
    selected: Option<String>,
    /// The step whose log is shown. Without one, the step that needs attention.
    node: Option<String>,
    log_file: Option<LogFile>,
    task: Option<String>,
    flow: Option<String>,
    conflicts: conflict::UiState,
    /// The catalog key of the last refusal or failure, until it is dismissed.
    problem: Option<String>,
    /// The step the problem is about, for the `{node}` of its text.
    problem_node: String,
    /// The operator asked for a run that has not appeared yet, so its conversation opens.
    follow: bool,
    /// The last read failed, so it is not said again until one works.
    failed: bool,
    /// The run shown by the last read, to tell when the conversation moves to another.
    last_shown: Option<String>,
    /// Active tab inside the right-hand collapsible inspector.
    inspector_tab: InspectorTab,
    /// The start dialog is open.
    start_open: bool,
    /// What the start dialog offers, read when it opens and after a change.
    start: Option<start_dialog::Options>,
    /// How much the operator is about to add to a stopped step's limit, by run and step.
    extend: HashMap<ExtendKey, u32>,
    extend_inputs: HashMap<ExtendKey, (Entity<InputState>, [Subscription; 2])>,
    folds: HashMap<String, bool>,
    test_cache: HashMap<String, Arc<Option<TestReport>>>,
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
            page: super::automations::State::default(),
            data: None,
            stale: false,
            read_at: None,
            selected: None,
            node: None,
            log_file: None,
            task: None,
            flow: None,
            conflicts: conflict::UiState::default(),
            problem: None,
            problem_node: String::new(),
            follow: false,
            failed: false,
            last_shown: None,
            inspector_tab: InspectorTab::Overview,
            start_open: false,
            start: None,
            extend: HashMap::new(),
            extend_inputs: HashMap::new(),
            folds: HashMap::new(),
            test_cache: HashMap::new(),
            log_scroll: ScrollHandle::new(),
            new_output: None,
            retry_task: None,
        }
    }
}

impl State {
    /// The runner says a run changed: read it again. A run the operator asked for is no
    /// longer awaited.
    pub fn changed(&mut self) {
        self.follow = false;
        self.mark_stale();
    }

    /// Runs, the queue and what starts them are read again on the next render.
    pub fn mark_stale(&mut self) {
        self.stale = true;
        self.start = None;
        self.page.mark_stale();
    }

    /// A command or a start failed, so no run is coming for the start that was waiting.
    pub fn refused(&mut self) {
        self.follow = false;
    }

    /// Focuses a run.
    pub fn select_run(&mut self, run_id: String) {
        self.selected = Some(run_id);
        self.node = None;
        self.log_file = None;
        self.start_open = false;
        self.stale = true;
    }

    /// The focused run.
    #[cfg(test)]
    pub fn shown_run_id(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(Data::shown_id)
            .or(self.selected.as_deref())
    }

    /// Clears cached GPUI input entities so placeholders recreate in the new locale.
    pub fn invalidate_inputs(&mut self) {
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
    pub fn inspector_tab_index(&self) -> usize {
        self.inspector_tab.index()
    }

    /// The Automations screen is shown again. What it lists (tasks, workflows and what they
    /// need) may have changed under other tabs, so it is read again.
    pub fn entered(&mut self) {
        self.mark_stale();
        self.automation.mark_stale();
    }

    /// Opens the Start Run dialog (also invoked from the global Command Palette).
    pub fn open_start_dialog(&mut self) {
        self.start_open = true;
        self.start = None;
    }

    /// Closes the dialog or question over the Automations screen, on Escape. Its forms are
    /// left through `automations::leave`.
    pub fn dismiss_overlay(&mut self) -> bool {
        if self.start_open {
            self.start_open = false;
            true
        } else {
            self.conflicts.confirm.take().is_some() || self.page.dismiss()
        }
    }

    /// A start the operator asked for has not appeared yet.
    pub fn following(&self) -> bool {
        self.follow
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

    /// The last problem as text, until it is dismissed.
    pub(crate) fn problem_text(&self, locale: Locale) -> Option<String> {
        let why = locale.format(self.problem.as_ref()?, &[("node", &self.problem_node)]);
        Some(locale.format("runs.problem", &[("error", &why)]))
    }

    pub(crate) fn dismiss_problem(&mut self) {
        self.problem = None;
    }

    /// A start was refused before it was sent.
    fn refusal(&mut self, refusal: &Refusal) {
        self.problem = Some(refusal.key.clone());
        self.problem_node = refusal.node.clone();
        self.mark_stale();
    }

    /// Reads the focused run when something changed, and about once a second while it is live.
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
            match load(&cx.ws.store, cx.root, self) {
                Ok(data) => {
                    self.failed = false;
                    let shown = data.shown_id().map(str::to_owned);
                    if shown != self.last_shown {
                        // A conflict question names its run, which a conversation may show
                        // without it being the focused one.
                        if self.conflicts.confirm.as_ref().map(|c| &c.0) != shown.as_ref() {
                            self.conflicts.confirm = None;
                        }
                        self.log_file = None;
                        self.node = None;
                        self.last_shown = shown;
                    }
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

/// Everything one read of the focused run gives.
struct Data {
    /// Events and approvals that could not be read (damaged, or written by a newer SAIO).
    skipped: usize,
    shown: Option<Run>,
    events: Vec<RunEvent>,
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
        self.run().is_some_and(is_live)
    }
}

// ---- Reading ---------------------------------------------------------------

fn load(store: &Store, root: &Path, state: &State) -> Result<Data> {
    let mut data = store.snapshot(|store| {
        let shown = state
            .selected
            .as_ref()
            .and_then(|id| store.find::<Run>(crate::store::RUN, id).ok().flatten());
        let (mut skipped, mut events) = (0, Vec::new());
        if let Some(run) = &shown {
            let (found, bad) = store.events_lenient(&run.id)?;
            (events, skipped) = (found, skipped + bad);
            // Only counted: the card reads the approvals it draws.
            skipped += store.approvals_lenient(&run.id)?.1;
        }
        Ok(Data {
            skipped,
            shown,
            events,
            node: None,
            log: Log::default(),
        })
    })?;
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
    Node(String),
    Log(LogFile),
    Start,
    Send(Command),
    /// Confirm the retry, or the skip, of a step stopped on a conflict: (run, step, skip).
    AskDrop(String, String, bool),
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

/// Makes a pick valid: the stored id if it is still in `options`, else the first.
pub(super) fn pick(current: &Option<String>, options: &[(String, String)]) -> usize {
    options
        .iter()
        .position(|(id, _)| Some(id) == current.as_ref())
        .unwrap_or(0)
}

// ---- Actions application ---------------------------------------------------

/// Applies what an interaction asked for. Commands go to the runner, which answers with notices.
pub fn apply(state: &mut State, cx: &mut Ctx, act: Act) {
    match act {
        Act::Node(id) => {
            state.node = Some(id);
            state.log_file = None;
            state.stale = true;
        }
        Act::Log(file) => {
            state.log_file = Some(file);
            state.stale = true;
        }
        Act::AskDrop(run, node, skip) => state.conflicts.confirm = Some((run, node, skip)),
        Act::Send(command) => {
            state.mark_stale();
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
                state.mark_stale();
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
                    state.mark_stale();
                }
            }
        }
    }
}

pub(crate) fn send(app: &mut SaioApp, root: &Path, command: Command, cx: &mut Context<SaioApp>) {
    dispatch_act(app, root, Act::Send(command), cx);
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
    let sent = matches!(act, Act::Send(_));
    // Picking a step in a conversation's Run tab also opens that card's activity.
    if matches!(act, Act::Node(_))
        && let Some(data) = &screens.runs.data
        && let Some(run_id) = data.shown_id()
    {
        screens.threads.open_activity(run_id);
    }
    apply(&mut screens.runs, &mut ctx, act);
    if sent {
        screens.threads.on_run_changed("");
        app.schedule_poll_if_needed(cx);
    }
    cx.notify();
}

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
