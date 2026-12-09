//! The multi-project shell: integrated TitleBar, resizable/collapsible project sidebar,
//! global Command Palette, native OS folder picker, background Runner wake-up bridge,
//! and close guards.

#[cfg(not(test))]
use std::future::Future;
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex};
use std::task::Waker;
#[cfg(not(test))]
use std::task::{Context as TaskContext, Poll};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{
    Disableable, Icon, ResizableState, Selectable, Sizable, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{
    ApprovalAction, ApprovalStatus, GitJobAction, GitJobStatus, InstanceStatus, NodeStatus,
    Provider, RunStatus, Skill, SkillBudgetConfig, TaskStatus, ThreadApprovalStatus,
    ThreadItemKind, ThreadStatus,
};
use crate::project::{self, Registry, ThemePreference, Workspace};
use crate::run::logs;
use crate::run::thread::{ThreadNotice, ThreadSupervisor};
use crate::run::{Backend, Notice, Runner};
use crate::store::{SearchOptions, Store, ThreadSearchFilter};
use crate::theme::{self, Tone};
use crate::ui::command_palette::{self, PaletteAction};
use crate::ui::{self, Toasts};
use crate::update::{
    self, ApplyMode, ReleaseInfo, StagedUpdate, UpdateBackend, UpdateEvent, UpdateHandle,
    UpdateState, UpdateStorage,
};

actions!(
    saio,
    [
        OpenCommandPalette,
        ToggleSidebar,
        ToggleInspector,
        FindInThread,
        ToggleSidebarSearch,
        DismissOverlay,
        SubmitComposer
    ]
);

pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let (palette_key, sidebar_key, inspector_key, find_key, sidebar_search_key, submit_key) = (
        "cmd-k",
        "cmd-b",
        "cmd-\\",
        "cmd-f",
        "cmd-shift-f",
        "cmd-enter",
    );
    #[cfg(not(target_os = "macos"))]
    let (palette_key, sidebar_key, inspector_key, find_key, sidebar_search_key, submit_key) = (
        "ctrl-k",
        "ctrl-b",
        "ctrl-\\",
        "ctrl-f",
        "ctrl-shift-f",
        "ctrl-enter",
    );

    cx.bind_keys([
        KeyBinding::new(palette_key, OpenCommandPalette, None),
        KeyBinding::new(sidebar_key, ToggleSidebar, None),
        KeyBinding::new(inspector_key, ToggleInspector, None),
        KeyBinding::new(find_key, FindInThread, None),
        KeyBinding::new(sidebar_search_key, ToggleSidebarSearch, None),
        KeyBinding::new("escape", DismissOverlay, None),
        KeyBinding::new(submit_key, SubmitComposer, None),
    ]);
}

/// How the app makes the backend of a project from its folder. The real one runs Git and the
/// native clients, and tests hand in a fake, so no test starts a client.
pub type BackendFactory = Arc<dyn Fn(&Path) -> Arc<dyn Backend> + Send + Sync>;

/// Periodic poll intervals while work is active or shutting down. Zero polling when idle.
const LIVE_POLL: Duration = Duration::from_millis(500);
const FAST_POLL: Duration = Duration::from_millis(100);

/// Open sidebar default and bounds, plus icon rail width when folded.
const SIDEBAR_DEFAULT: f32 = 260.0;
const SIDEBAR_RANGE: std::ops::RangeInclusive<f32> = 200.0..=420.0;
const RAIL_WIDTH: f32 = 56.0;
const FOLD_THRESHOLD: f32 = 150.0;

/// Runs right-hand inspector default width and bounds.
pub(crate) const INSPECTOR_DEFAULT: f32 = 340.0;
pub(crate) const INSPECTOR_RANGE: std::ops::RangeInclusive<f32> = 280.0..=520.0;

/// How many recent runs each workspace shows inline before "See all", and page size when loading older.
const SIDEBAR_RUNS_PREVIEW: usize = 5;
const SIDEBAR_RUNS_PAGE: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GlobalView {
    #[default]
    Project,
    Inbox,
    Skills,
    Settings,
    ReleaseNotes,
}

#[allow(dead_code)]
enum SkillFileJob {
    Import(mpsc::Receiver<Option<PathBuf>>),
    Export {
        rx: mpsc::Receiver<Option<PathBuf>>,
        content: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Threads,
    Tasks,
    Runs,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SidebarScope {
    SelectedProject,
    #[default]
    AllProjects,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SidebarThreadFilter {
    #[default]
    All,
    Active,
    Attention,
    Guided,
    Archived,
}

impl SidebarThreadFilter {
    pub(crate) const ALL: [Self; 5] = [
        Self::All,
        Self::Active,
        Self::Attention,
        Self::Guided,
        Self::Archived,
    ];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::All => "nav.sidebar.filter.all",
            Self::Active => "nav.sidebar.filter.active",
            Self::Attention => "nav.sidebar.filter.attention",
            Self::Guided => "nav.sidebar.filter.guided",
            Self::Archived => "nav.sidebar.filter.archived",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidebarRecentsRow {
    pub project_root: PathBuf,
    pub project_name: String,
    pub id: String,
    pub title: String,
    pub profile_name: String,
    pub status: ThreadStatus,
    pub archived: bool,
    pub has_guide: bool,
    pub updated_at: String,
    pub attention_count: usize,
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct SidebarSearchCache {
    query: String,
    scope: SidebarScope,
    filter: SidebarThreadFilter,
    selected: Option<PathBuf>,
    revision: u64,
    rows: Vec<SidebarRecentsRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidebarThread {
    pub id: String,
    pub title: String,
    pub profile_name: String,
    pub status: ThreadStatus,
    pub archived: bool,
    pub has_guide: bool,
    pub updated_at: String,
    pub attention_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidebarRun {
    pub id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    pub created_at: String,
    pub cost_usd: f64,
    pub attention_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttentionKind {
    Approval {
        action: ApprovalAction,
        node_id: Option<String>,
    },
    Question {
        node_id: String,
        preview: String,
    },
    InterruptedAgent {
        node_id: String,
    },
    ThreadApproval {
        thread_id: String,
        preview: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AttentionItem {
    pub project_root: PathBuf,
    pub project_name: String,
    pub run_id: String,
    pub task_title: String,
    pub kind: AttentionKind,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Agents,
    Workflows,
    Policies,
}

/// What the operator answers when asked whether to close with a run active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Stay,
    Stop,
}

/// Closing the window while a run is active asks first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Quit {
    #[default]
    Idle,
    /// The close was held back and the operator is being asked.
    Asking,
    /// The operator chose to stop: runners are shutting down off the UI thread.
    Stopping,
    /// All runners stopped: the next close goes through.
    Leaving,
}

pub(crate) struct OpenedWorkspace {
    pub root: PathBuf,
    /// `runner` and `threads` are declared before `workspace` so an implicit drop always stops
    /// both workers before `.saio/lock` on `workspace` is released.
    pub runner: crate::error::Result<Runner>,
    pub threads: crate::error::Result<ThreadSupervisor>,
    pub workspace: Box<Workspace>,
}

pub(crate) enum OpenOutcome {
    /// Resolved to a canonical path that already belongs to another open entry.
    Duplicate(PathBuf),
    /// Resolved to a canonical path whose previous entry is still shutting down (`Mode::Closing`).
    Closing,
    /// The chosen path does not exist or is not a directory.
    InvalidPath(Error),
    /// Folder is initialized, locked, and its workers are spawned off the UI thread.
    Opened(Box<OpenedWorkspace>),
    /// Folder has no `.saio/` yet.
    Setup { root: PathBuf },
    /// Folder could not be opened (locked, damaged, unsafe link, etc.).
    Unavailable { root: PathBuf, error: Error },
    /// `project::create` failed from Setup; return to Setup with form state intact.
    CreateFailed { error: Error },
}

pub(crate) struct OpeningWorker {
    rx: mpsc::Receiver<OpenOutcome>,
    /// True when creating a new project from Setup (failure returns to `Mode::Setup`).
    creating: bool,
    /// True when retrying an existing `Mode::Unavailable` entry.
    retrying: bool,
    /// Signalled if the entry is closed or the app quits before the worker completes.
    cancelled: Arc<AtomicBool>,
}

pub(crate) enum Mode {
    /// The folder is being opened or initialized on a background thread.
    Opening(OpeningWorker),
    /// The folder has no project yet.
    Setup,
    Project(Box<Workspace>),
    Unavailable(Error),
    Closing(JoinHandle<()>),
}

#[derive(Default)]
pub(crate) struct Screens {
    pub threads: ui::threads::State,
    pub tasks: ui::tasks::State,
    pub runs: ui::runs::State,
    pub agents: ui::agents::State,
    pub workflows: ui::workflows::State,
    pub policies: ui::policies::State,
}

pub(crate) struct ProjectEntry {
    pub root: PathBuf,
    /// The workers of the open project. Declared before `mode` so both stop first while
    /// `.saio/lock` is still held: dropping them interrupts active runs and thread turns.
    pub runner: Option<Runner>,
    pub threads: Option<ThreadSupervisor>,
    pub mode: Mode,
    pub tab: Tab,
    pub settings_tab: SettingsTab,
    pub screens: Screens,
    pub setup: ui::setup::State,
    /// A run or thread turn was active at the last tick.
    pub live: bool,
    /// A workflow run was active or admitting at the last tick.
    pub run_live: bool,
    /// An interactive thread turn was active or admitting at the last tick.
    pub thread_live: bool,
    /// Pending approvals + unanswered agent questions across runs and threads.
    pub attention_count: usize,
    /// Pending approvals + unanswered agent questions for workflow runs.
    pub run_attention: usize,
    /// Pending approvals for interactive threads.
    pub thread_attention: usize,
    /// Cached recent threads for the sidebar and global Inbox (never queried per frame).
    pub sidebar_threads: Vec<SidebarThread>,
    pub sidebar_archived_threads: Vec<SidebarThread>,
    pub sidebar_total_threads: usize,
    pub sidebar_total_archived_threads: usize,
    pub sidebar_threads_expanded: bool,
    pub sidebar_threads_limit: usize,
    /// Cached recent runs for the sidebar and global Inbox (never queried per frame).
    pub sidebar_runs: Vec<SidebarRun>,
    pub sidebar_total_runs: usize,
    pub sidebar_open_tasks: usize,
    pub sidebar_runs_limit: usize,
    /// Cached pending approvals, agent questions and recoverable sessions for Inbox.
    pub attention_items: Vec<AttentionItem>,
    /// The previous pass saw preparation, a queued resume, or a thread turn admitting.
    admitting: bool,
    /// The runner and thread supervisor wake the foreground loop when they emit a notice.
    pub wired: bool,
    /// The tab rendered last, so entering Runs or Threads reloads its lists.
    drawn: Option<Tab>,
    pub expanded: bool,
}

/// Zero-dependency thread-safe signal that wakes GPUI's foreground event loop from any
/// worker thread (`Runner::on_notice` or background project shutdown).
pub(crate) struct WakeSignal {
    notified: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl WakeSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            notified: AtomicBool::new(false),
            waker: Mutex::new(None),
        })
    }

    pub(crate) fn notify(&self) {
        self.notified.store(true, Ordering::SeqCst);
        if let Some(waker) = self.waker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            waker.wake();
        }
    }

    #[cfg(not(test))]
    fn wait(self: &Arc<Self>) -> WaitWake {
        WaitWake {
            signal: self.clone(),
        }
    }
}

#[cfg(not(test))]
struct WaitWake {
    signal: Arc<WakeSignal>,
}

#[cfg(not(test))]
impl Future for WaitWake {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        if self.signal.notified.swap(false, Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *self.signal.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(cx.waker().clone());
        if self.signal.notified.swap(false, Ordering::SeqCst) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

pub struct SaioApp {
    pub(crate) projects: Vec<ProjectEntry>,
    pub(crate) selected: Option<PathBuf>,
    pub(crate) global_view: GlobalView,
    pub(crate) inbox: ui::inbox::State,
    pub(crate) skills_ui: ui::skills::State,
    pub(crate) backend: BackendFactory,
    /// The app-wide database that holds the provider settings.
    pub(crate) app_db: PathBuf,
    /// `None` when the app database could not be opened.
    pub(crate) app_store: Option<Store>,
    /// Provider checks still running. Providers belong to the app, not to a project.
    pub(crate) providers_ui: ui::providers::State,
    pub(crate) locale: Locale,
    pub(crate) registry: Registry,
    pub(crate) toasts: Toasts,
    title: String,
    pub(crate) quit: Quit,
    pub(crate) project_close: Option<PathBuf>,
    pub(crate) sidebar_open: bool,
    sidebar_width: f32,
    sidebar_resize: Option<Entity<ResizableState>>,
    pub(crate) recents_collapsed: bool,
    pub(crate) recents_expanded: bool,
    pub(crate) sidebar_scope: SidebarScope,
    pub(crate) sidebar_filter: SidebarThreadFilter,
    pub(crate) sidebar_search_open: bool,
    pub(crate) sidebar_search_query: String,
    sidebar_search_input: Option<(Entity<InputState>, Subscription)>,
    sidebar_search_cache: Option<SidebarSearchCache>,
    pub(crate) search_revision: u64,
    pub(crate) inspector_open: bool,
    pub(crate) inspector_width: f32,
    pub(crate) palette: command_palette::State,
    pub(crate) updater: UpdateHandle,
    pub(crate) update_state: UpdateState,
    pub(crate) cached_release_notes: Option<ReleaseInfo>,
    pub(crate) update_button_hovered: bool,
    pub(crate) update_card_hovered: bool,
    pub(crate) update_popover_pinned: bool,
    pending_update_apply: Option<StagedUpdate>,
    focus_handle: FocusHandle,
    wake: Arc<WakeSignal>,
    _wake_task: Task<()>,
    poll_task: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
    /// Validated recent projects (probed off the UI thread so slow/unreachable paths never block render).
    cached_recents: Option<Vec<project::Recent>>,
    recents_probe: Option<mpsc::Receiver<Vec<project::Recent>>>,
    /// Native folder picker state (guards duplicate dialogs; Windows delivers paths before COM teardown).
    picking_folder: bool,
    folder_pick: Option<mpsc::Receiver<Option<PathBuf>>>,
    skill_file_job: Option<SkillFileJob>,
    pending_activate: bool,
    /// Set by `Stopping -> Leaving` so the next `render` closes the active GPUI window.
    pending_window_close: bool,
    /// Recorded in tests to assert whether a window close was permitted or requested.
    #[cfg(test)]
    pub(crate) window_close_issued: bool,
}

impl ProjectEntry {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            runner: None,
            threads: None,
            mode: Mode::Setup,
            tab: Tab::Threads,
            settings_tab: SettingsTab::Agents,
            screens: Screens::default(),
            setup: ui::setup::State::default(),
            live: false,
            run_live: false,
            thread_live: false,
            attention_count: 0,
            run_attention: 0,
            thread_attention: 0,
            sidebar_threads: Vec::new(),
            sidebar_archived_threads: Vec::new(),
            sidebar_total_threads: 0,
            sidebar_total_archived_threads: 0,
            sidebar_threads_expanded: false,
            sidebar_threads_limit: SIDEBAR_RUNS_PAGE,
            sidebar_runs: Vec::new(),
            sidebar_total_runs: 0,
            sidebar_open_tasks: 0,
            sidebar_runs_limit: SIDEBAR_RUNS_PAGE,
            attention_items: Vec::new(),
            admitting: false,
            wired: false,
            drawn: None,
            expanded: false,
        }
    }

    pub(crate) fn name(&self) -> String {
        match &self.mode {
            Mode::Project(ws) => ws.info.name.clone(),
            _ => self.root.file_name().map_or_else(
                || self.root.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        }
    }

    pub(crate) fn status(&self, locale: Locale) -> Option<&str> {
        match &self.mode {
            Mode::Opening(worker) if worker.creating => Some(locale.text("nav.project_creating")),
            Mode::Opening(_) => Some(locale.text("nav.project_opening")),
            Mode::Setup => Some(locale.text("nav.project_loading")),
            Mode::Unavailable(Error::Locked) => Some(locale.text("nav.project_locked")),
            Mode::Unavailable(_) => Some(locale.text("nav.project_unavailable")),
            Mode::Closing(_) => Some(locale.text("nav.project_closing")),
            Mode::Project(_) if self.attention_count > 0 => {
                Some(locale.text("runs.status.awaiting_approval"))
            }
            Mode::Project(_) if self.live => Some(locale.text("runs.status.running")),
            Mode::Project(_) => None,
        }
    }

    /// A workflow run is active or preparing.
    pub(crate) fn run_in_progress(&self) -> bool {
        let (Some(runner), Mode::Project(ws)) = (&self.runner, &self.mode) else {
            return false;
        };
        runner.admitting() || ws.store.active_run().map_or(true, |run| run.is_some())
    }

    /// A thread turn is active, awaiting approval, or being admitted.
    pub(crate) fn thread_in_progress(&self) -> bool {
        let (Some(sup), Mode::Project(ws)) = (&self.threads, &self.mode) else {
            return false;
        };
        sup.busy() || ws.store.has_active_thread().unwrap_or(true)
    }

    /// Either a workflow run or an interactive thread turn is active (gates close confirmation).
    pub(crate) fn work_in_progress(&self) -> bool {
        self.run_in_progress() || self.thread_in_progress()
    }

    pub(crate) fn refresh_summary(&mut self, locale: Locale) {
        let Mode::Project(ws) = &self.mode else {
            self.live = false;
            self.run_live = false;
            self.thread_live = false;
            self.attention_count = 0;
            self.run_attention = 0;
            self.thread_attention = 0;
            self.sidebar_threads.clear();
            self.sidebar_archived_threads.clear();
            self.sidebar_total_threads = 0;
            self.sidebar_total_archived_threads = 0;
            self.sidebar_runs.clear();
            self.sidebar_total_runs = 0;
            self.sidebar_open_tasks = 0;
            self.attention_items.clear();
            return;
        };

        let project_root = self.root.clone();
        let project_name = ws.info.name.clone();
        let run_limit = self.sidebar_runs_limit;
        let thread_limit = self.sidebar_threads_limit;

        let snapshot = ws.store.snapshot(|store| {
            let recent = store.recent_runs(run_limit)?;
            let all_threads = store.recent_threads(usize::MAX, true)?;
            let active_threads = store.active_threads().unwrap_or_default();
            let mut thread_approvals = Vec::new();
            // Only a non-archived thread asking for an approval has a transcript worth reading here.
            let git_waiting = store.threads_with_pending_git_job().unwrap_or_default();
            let mut live_threads = Vec::new();
            let mut archived_threads = Vec::new();
            for th in all_threads.threads {
                if th.archived {
                    archived_threads.push(th);
                    continue;
                }
                if (th.status == ThreadStatus::AwaitingApproval || git_waiting.contains(&th.id))
                    && let Ok((items, _)) = store.thread_items_lenient(&th.id)
                {
                    for item in items {
                        let description = match item.kind {
                            ThreadItemKind::Approval {
                                status: ThreadApprovalStatus::Pending,
                                description,
                                ..
                            } => Some(description),
                            ThreadItemKind::GitJob {
                                status: GitJobStatus::Pending,
                                action,
                                branch,
                                ..
                            } => Some(locale.format(
                                match action {
                                    GitJobAction::Push => "threads.git.confirm_push",
                                    GitJobAction::PullRequest => "threads.git.confirm_pull_request",
                                },
                                &[("branch", &branch)],
                            )),
                            _ => None,
                        };
                        if let Some(description) = description {
                            thread_approvals.push((
                                th.id.clone(),
                                th.title.clone(),
                                description,
                                item.created_at,
                            ));
                        }
                    }
                }
                live_threads.push(th);
            }
            let total_live_threads = live_threads.len();
            let total_archived_threads = archived_threads.len();
            live_threads.truncate(thread_limit);
            archived_threads.truncate(thread_limit);
            let open_tasks = store
                .tasks()
                .map(|list| {
                    list.into_iter()
                        .filter(|t| t.status != TaskStatus::Done)
                        .count()
                })
                .unwrap_or(0);
            let active_res = store.active_run();
            let active_live = active_res.as_ref().map_or(true, Option::is_some);
            let active = active_res.ok().flatten();
            let active_approvals = match &active {
                Some(run) => store
                    .approvals_lenient(&run.id)
                    .map(|(list, _)| {
                        list.into_iter()
                            .filter(|a| a.status == ApprovalStatus::Pending)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            Ok((
                recent,
                live_threads,
                total_live_threads,
                archived_threads,
                total_archived_threads,
                active_threads,
                thread_approvals,
                open_tasks,
                active_live,
                active,
                active_approvals,
            ))
        });

        let Ok((
            recent,
            live_threads,
            total_live_threads,
            archived_threads,
            total_archived_threads,
            active_threads,
            thread_approvals,
            open_tasks,
            active_live,
            active,
            active_approvals,
        )) = snapshot
        else {
            self.run_live = self.run_in_progress();
            self.thread_live = self.thread_in_progress();
            self.live = self.run_live || self.thread_live;
            return;
        };

        let run_live = self.runner.as_ref().is_some_and(Runner::admitting) || active_live;
        let thread_live =
            self.threads.as_ref().is_some_and(ThreadSupervisor::busy) || !active_threads.is_empty();
        self.run_live = run_live;
        self.thread_live = thread_live;
        self.live = run_live || thread_live;
        self.sidebar_open_tasks = open_tasks;
        self.sidebar_total_runs = recent.total;
        self.sidebar_total_threads = total_live_threads;
        self.sidebar_total_archived_threads = total_archived_threads;

        let mut items = Vec::new();
        let mut active_attention = 0usize;
        let mut run_attention = 0usize;
        let mut thread_attention = 0usize;
        let active_id = active.as_ref().map(|r| r.id.clone());

        let mut thread_attn_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (tid, title, desc, at) in thread_approvals {
            active_attention += 1;
            thread_attention += 1;
            *thread_attn_counts.entry(tid.clone()).or_insert(0) += 1;
            let preview: String = logs::plain(&desc).chars().take(100).collect();
            items.push(AttentionItem {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                run_id: String::new(),
                task_title: title,
                kind: AttentionKind::ThreadApproval {
                    thread_id: tid,
                    preview,
                },
                at,
            });
        }

        if let Some(run) = &active {
            for ap in &active_approvals {
                active_attention += 1;
                run_attention += 1;
                items.push(AttentionItem {
                    project_root: project_root.clone(),
                    project_name: project_name.clone(),
                    run_id: run.id.clone(),
                    task_title: run.task.title.clone(),
                    kind: AttentionKind::Approval {
                        action: ap.action,
                        node_id: ap.node_id.clone(),
                    },
                    at: ap.requested_at.clone(),
                });
            }
            for node in &run.nodes {
                if node.status == NodeStatus::AwaitingAnswer {
                    for inst in &node.agent_instances {
                        if let Some(q) = inst.question.as_deref() {
                            active_attention += 1;
                            run_attention += 1;
                            let preview: String = logs::plain(q).chars().take(100).collect();
                            items.push(AttentionItem {
                                project_root: project_root.clone(),
                                project_name: project_name.clone(),
                                run_id: run.id.clone(),
                                task_title: run.task.title.clone(),
                                kind: AttentionKind::Question {
                                    node_id: node.node_id.clone(),
                                    preview,
                                },
                                at: run.updated_at.clone(),
                            });
                        }
                    }
                }
                if node
                    .agent_instances
                    .iter()
                    .any(|a| a.status == InstanceStatus::AwaitingResume)
                {
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: run.task.title.clone(),
                        kind: AttentionKind::InterruptedAgent {
                            node_id: node.node_id.clone(),
                        },
                        at: run.updated_at.clone(),
                    });
                }
            }
        }

        // Also surface recoverable interrupted runs in the Inbox.
        for run in &recent.runs {
            if run.status != RunStatus::Interrupted {
                continue;
            }
            for node in &run.nodes {
                if node
                    .agent_instances
                    .iter()
                    .any(|a| a.status == InstanceStatus::AwaitingResume)
                {
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: run.task.title.clone(),
                        kind: AttentionKind::InterruptedAgent {
                            node_id: node.node_id.clone(),
                        },
                        at: run.updated_at.clone(),
                    });
                }
            }
        }

        self.attention_count = active_attention;
        self.run_attention = run_attention;
        self.thread_attention = thread_attention;
        self.attention_items = items;
        self.sidebar_threads = live_threads
            .into_iter()
            .map(|th| {
                let attn = thread_attn_counts.get(&th.id).copied().unwrap_or(0);
                SidebarThread {
                    id: th.id,
                    title: th.title,
                    profile_name: th.profile_name,
                    status: th.status,
                    archived: th.archived,
                    has_guide: th.guide.is_some(),
                    updated_at: th.updated_at,
                    attention_count: attn,
                }
            })
            .collect();
        self.sidebar_archived_threads = archived_threads
            .into_iter()
            .map(|th| SidebarThread {
                id: th.id,
                title: th.title,
                profile_name: th.profile_name,
                status: th.status,
                archived: th.archived,
                has_guide: th.guide.is_some(),
                updated_at: th.updated_at,
                attention_count: 0,
            })
            .collect();
        self.sidebar_runs = recent
            .runs
            .into_iter()
            .map(|run| {
                let attn = if active_id.as_deref() == Some(run.id.as_str()) {
                    run_attention
                } else {
                    0
                };
                SidebarRun {
                    id: run.id,
                    task_title: run.task.title,
                    workflow_name: run.flow.name,
                    status: run.status,
                    created_at: run.created_at,
                    cost_usd: run.totals.cost_usd,
                    attention_count: attn,
                }
            })
            .collect();
    }

    fn wire(&mut self, wake: &Arc<WakeSignal>) {
        if !self.wired && (self.runner.is_some() || self.threads.is_some()) {
            if let Some(runner) = &self.runner {
                let wake = wake.clone();
                runner.on_notice(Arc::new(move || wake.notify()));
            }
            if let Some(threads) = &self.threads {
                let wake = wake.clone();
                threads.on_notice(Arc::new(move || wake.notify()));
            }
            self.wired = true;
        }
    }

    /// Takes what the runner and thread supervisor report; returns `(cadence, changed)`.
    fn tick(
        &mut self,
        wake: &Arc<WakeSignal>,
        locale: Locale,
        toasts: &mut Toasts,
    ) -> (Option<Duration>, bool) {
        self.wire(wake);
        let next_poll: Option<Duration> = None;
        let mut changed = false;
        let run_admitting = self.runner.as_ref().is_some_and(Runner::admitting);
        let thread_busy = self.threads.as_ref().is_some_and(ThreadSupervisor::busy);

        if let Some(runner) = &self.runner {
            for notice in runner.notices() {
                changed = true;
                match notice {
                    Notice::ThreadRunStarted { run_id, thread_id } => {
                        self.screens.runs.changed(&run_id);
                        self.screens.tasks.refresh();
                        self.screens.threads.on_thread_run_started(thread_id);
                    }
                    Notice::Changed(id) => {
                        self.screens.runs.changed(&id);
                        self.screens.tasks.refresh();
                        self.screens.threads.on_run_changed(&id);
                    }
                    Notice::Failed(error) => {
                        let text = ui::error_text(locale, &error);
                        toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                        self.screens.runs.problem(error.code());
                        self.screens.runs.refused();
                        self.screens.threads.on_run_failed();
                        if self.tab == Tab::Threads {
                            self.screens.threads.problem(error.code());
                        }
                    }
                }
            }
        }
        let notices = self
            .threads
            .as_ref()
            .map(|threads| threads.notices().collect::<Vec<_>>())
            .unwrap_or_default();
        for notice in notices {
            changed = true;
            self.thread_notice(notice, locale, toasts);
        }

        let admitting = run_admitting || thread_busy;
        let refreshed = self.admitting != admitting || changed;
        if refreshed {
            self.refresh_summary(locale);
        }
        self.admitting = admitting;
        let cadence = if admitting {
            Some(FAST_POLL)
        } else if self.live {
            Some(next_poll.map_or(LIVE_POLL, |p| p.min(LIVE_POLL)))
        } else {
            next_poll
        };
        (cadence, refreshed)
    }

    fn thread_notice(&mut self, notice: ThreadNotice, locale: Locale, toasts: &mut Toasts) {
        match notice {
            ThreadNotice::Created(id) => {
                self.screens.threads.on_thread_created(id);
                self.screens.tasks.refresh();
            }
            ThreadNotice::Changed(id) => {
                self.screens.threads.changed(&id);
            }
            ThreadNotice::Archived(id) => {
                self.screens.threads.on_thread_archived(&id);
                self.screens.tasks.refresh();
            }
            ThreadNotice::Changes { thread_id, changes } => {
                self.screens.threads.changes.on_changes(&thread_id, changes);
            }
            ThreadNotice::Diff { thread_id, diff } => {
                self.screens.threads.changes.on_diff(&thread_id, diff);
            }
            ThreadNotice::Files {
                thread_id,
                files,
                truncated,
            } => {
                self.screens
                    .threads
                    .on_files(thread_id.as_deref(), files, truncated);
            }
            ThreadNotice::Failed {
                thread_id,
                error,
                restore_text,
                restore_attachments,
            } => {
                let text = ui::error_text(locale, &error);
                toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                if let Some(id) = thread_id.as_deref() {
                    self.screens.threads.changes.failed(id, error.code());
                }
                if thread_id.as_deref() == self.screens.threads.shown_thread_id() {
                    self.screens.threads.problem(error.code());
                }
                if let Some(draft) = restore_text {
                    self.screens.threads.restore_failed_draft(
                        thread_id.as_deref(),
                        draft,
                        restore_attachments,
                    );
                } else if thread_id.is_none() {
                    self.screens.threads.on_start_failed();
                }
                if let Some(id) = thread_id {
                    self.screens.threads.changed(&id);
                }
            }
        }
    }

    fn stop(&mut self, wake: &Arc<WakeSignal>) {
        match &self.mode {
            Mode::Project(_) => {
                let Mode::Project(workspace) = std::mem::replace(&mut self.mode, Mode::Setup)
                else {
                    unreachable!()
                };
                let runner = self.runner.take();
                let threads = self.threads.take();
                if let Some(runner) = &runner {
                    runner.request_shutdown();
                }
                if let Some(threads) = &threads {
                    threads.request_shutdown();
                }
                self.live = false;
                self.run_live = false;
                self.thread_live = false;
                self.attention_count = 0;
                self.run_attention = 0;
                self.thread_attention = 0;
                self.sidebar_threads.clear();
                self.sidebar_archived_threads.clear();
                self.sidebar_runs.clear();
                self.attention_items.clear();
                let wake = wake.clone();
                self.mode = Mode::Closing(thread::spawn(move || {
                    drop(runner);
                    drop(threads);
                    drop(workspace);
                    wake.notify();
                }));
            }
            Mode::Opening(_) => {
                let Mode::Opening(worker) = std::mem::replace(&mut self.mode, Mode::Setup) else {
                    unreachable!()
                };
                worker.cancelled.store(true, Ordering::SeqCst);
                self.live = false;
                self.run_live = false;
                self.thread_live = false;
                self.attention_count = 0;
                self.run_attention = 0;
                self.thread_attention = 0;
                self.sidebar_threads.clear();
                self.sidebar_archived_threads.clear();
                self.sidebar_runs.clear();
                self.attention_items.clear();
                let wake = wake.clone();
                self.mode = Mode::Closing(thread::spawn(move || {
                    if let Ok(OpenOutcome::Opened(opened)) = worker.rx.recv() {
                        drop(opened);
                    }
                    wake.notify();
                }));
            }
            _ => {}
        }
    }
}

impl SaioApp {
    pub fn launch(
        requested: Option<PathBuf>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let desired = requested
            .clone()
            .or_else(|| registry.selected_project.clone());
        let roots = requested.map_or_else(|| registry.open_projects.clone(), |root| vec![root]);
        let mut app = Self::empty(locale, registry, backend, updater, app_db, cx);
        for root in roots {
            let root = project::canonical(&root).unwrap_or(root);
            if app.entry(&root).is_none() {
                app.add_entry(root);
            }
        }
        let selected = desired
            .map(|root| project::canonical(&root).unwrap_or(root))
            .filter(|root| app.entry(root).is_some())
            .or_else(|| app.projects.first().map(|entry| entry.root.clone()));
        if let Some(root) = selected {
            app.select(root);
        }
        let upgraded = app
            .registry
            .last_seen_version
            .as_deref()
            .is_some_and(|prev| update::is_newer_version(prev, update::CURRENT_VERSION));
        if app.registry.last_seen_version.as_deref() != Some(update::CURRENT_VERSION) {
            app.registry.last_seen_version = Some(update::CURRENT_VERSION.to_owned());
            app.registry.save();
        }
        if upgraded && app.registry.show_release_notes_after_update {
            app.global_view = GlobalView::ReleaseNotes;
        }
        if app.registry.check_updates_on_startup {
            app.updater.check();
            app.update_state = UpdateState::Checking;
        }
        app.ensure_recents_probe();
        app.schedule_poll_if_needed(cx);
        app
    }

    fn empty(
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater_backend: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut toasts = Toasts::default();
        let app_store = match Store::open_app(&app_db) {
            Ok(store) => Some(store),
            Err(error) => {
                toasts.push(ui::error_text(locale, &error), Tone::Danger);
                None
            }
        };
        let wake = WakeSignal::new();
        // In production, worker threads (`Runner::on_notice` and background shutdown) wake
        // GPUI's foreground loop immediately via this task. Under `#[gpui_kit::test]`, GPUI's
        // deterministic `TestScheduler` rejects cross-thread `Waker::wake()` calls from
        // external OS threads, so tests drive `tick` on the test thread via `pump_until`.
        #[cfg(not(test))]
        let wake_task = {
            let wait_signal = wake.clone();
            cx.spawn(async move |weak, cx| {
                loop {
                    wait_signal.wait().await;
                    let keep_going = weak
                        .update(cx, |app, cx| {
                            app.tick(cx);
                        })
                        .is_ok();
                    if !keep_going {
                        break;
                    }
                }
            })
        };
        #[cfg(test)]
        let wake_task = Task::ready(());
        let sidebar_width = registry
            .sidebar_width
            .filter(|w| SIDEBAR_RANGE.contains(w))
            .unwrap_or(SIDEBAR_DEFAULT);
        let inspector_width = registry
            .inspector_width
            .filter(|w| INSPECTOR_RANGE.contains(w))
            .unwrap_or(INSPECTOR_DEFAULT);

        let wake_for_updater = wake.clone();
        #[cfg(test)]
        let update_storage = app_db
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| UpdateStorage::in_dir(p.to_path_buf()))
            .unwrap_or_else(UpdateStorage::from_current_config);
        #[cfg(not(test))]
        let update_storage = UpdateStorage::from_current_config();
        let cached_release_notes = update_storage
            .notes_cache
            .as_deref()
            .and_then(update::load_cached_release_notes_from);
        let updater = UpdateHandle::with_storage(
            updater_backend,
            update_storage,
            Arc::new(move || wake_for_updater.notify()),
        );

        Self {
            sidebar_open: !registry.sidebar_collapsed,
            sidebar_width,
            sidebar_resize: None,
            recents_collapsed: registry.recents_collapsed,
            recents_expanded: false,
            sidebar_scope: SidebarScope::AllProjects,
            sidebar_filter: SidebarThreadFilter::All,
            sidebar_search_open: false,
            sidebar_search_query: String::new(),
            sidebar_search_input: None,
            sidebar_search_cache: None,
            search_revision: 0,
            inspector_open: !registry.inspector_collapsed,
            inspector_width,
            projects: Vec::new(),
            selected: None,
            global_view: GlobalView::Project,
            inbox: ui::inbox::State::default(),
            skills_ui: ui::skills::State::default(),
            backend,
            app_db,
            app_store,
            providers_ui: ui::providers::State::default(),
            locale,
            registry,
            toasts,
            title: String::new(),
            quit: Quit::Idle,
            project_close: None,
            palette: command_palette::State::default(),
            updater,
            update_state: UpdateState::Idle,
            cached_release_notes,
            update_button_hovered: false,
            update_card_hovered: false,
            update_popover_pinned: false,
            pending_update_apply: None,
            focus_handle: cx.focus_handle(),
            wake,
            _wake_task: wake_task,
            poll_task: None,
            subscriptions: Vec::new(),
            cached_recents: None,
            recents_probe: None,
            picking_folder: false,
            folder_pick: None,
            skill_file_job: None,
            pending_activate: false,
            pending_window_close: false,
            #[cfg(test)]
            window_close_issued: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_for_test_with_updater(
            root,
            workspace,
            locale,
            registry,
            backend,
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            app_db,
            cx,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test_with_updater(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut app = Self::empty(locale, registry, backend, updater, app_db, cx);
        app.projects.push(ProjectEntry::new(root.clone()));
        if let Some(workspace) = workspace {
            app.open(0, workspace);
        }
        app.select(root);
        app.ensure_recents_probe();
        app
    }

    pub fn hold_subscription(&mut self, sub: Subscription) {
        self.subscriptions.push(sub);
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    fn close_guard_active(&self) -> bool {
        self.quit != Quit::Idle || self.project_close.is_some()
    }

    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_active() {
            return;
        }
        self.ensure_recents_probe();
        self.schedule_poll_if_needed(cx);
        self.palette.open(self.locale, window, cx);
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.close();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn on_system_appearance_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.registry.theme == ThemePreference::System {
            theme::apply(ThemePreference::System, Some(window), cx);
            cx.notify();
        }
    }

    pub(crate) fn locale(&self) -> Locale {
        self.locale
    }

    pub(crate) fn notify_wake(&self) {
        self.wake.notify();
    }

    pub(crate) fn entry(&self, root: &Path) -> Option<&ProjectEntry> {
        self.projects
            .iter()
            .find(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
    }

    pub(crate) fn entry_index(&self, root: &Path) -> Option<usize> {
        self.projects
            .iter()
            .position(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
    }

    pub(crate) fn current(&self) -> Option<&ProjectEntry> {
        self.entry(self.selected.as_ref()?)
    }

    pub(crate) fn current_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.entry_index(selected)
    }

    pub(crate) fn select(&mut self, root: PathBuf) {
        if let Some(entry) = self
            .projects
            .iter_mut()
            .find(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
            && self.selected.as_ref() != Some(&root)
        {
            entry.drawn = None;
            entry.expanded = true;
            self.selected = Some(root);
            self.save_session();
        }
    }

    pub(crate) fn save_session(&mut self) {
        self.registry.open_projects = self
            .projects
            .iter()
            .filter(|entry| {
                !matches!(entry.mode, Mode::Closing(_))
                    && !matches!(&entry.mode, Mode::Opening(w) if !w.creating && !w.retrying)
            })
            .map(|entry| entry.root.clone())
            .collect();
        self.registry.selected_project = self
            .selected
            .as_ref()
            .filter(|root| self.registry.open_projects.contains(root))
            .cloned();
        self.registry.save();
    }

    fn add_entry(&mut self, root: PathBuf) {
        self.projects.push(ProjectEntry::new(root));
        self.load_entry(self.projects.len() - 1);
    }

    #[cfg(test)]
    pub(crate) fn add_project(&mut self, root: PathBuf) {
        if self.entry(&root).is_none() {
            self.add_entry(root.clone());
        }
        self.select(root);
    }

    #[cfg(test)]
    pub(crate) fn retry(&mut self, index: usize) {
        if index >= self.projects.len()
            || !matches!(self.projects[index].mode, Mode::Unavailable(_))
        {
            return;
        }
        let old = &self.projects[index].root;
        if let Ok(root) = project::canonical(old)
            && old != &root
        {
            if let Some(entry) = self.entry(&root) {
                if !matches!(entry.mode, Mode::Closing(_)) {
                    self.projects.remove(index);
                    self.select(root);
                }
                return;
            }
            self.projects[index].root = root.clone();
            self.selected = Some(root);
        }
        self.load_entry(index);
        self.save_session();
    }

    fn load_entry(&mut self, index: usize) {
        match project::open(&self.projects[index].root) {
            Ok(workspace) => self.open(index, workspace),
            Err(Error::NotInitialized) => self.projects[index].mode = Mode::Setup,
            Err(error) => self.projects[index].mode = Mode::Unavailable(error),
        }
    }

    pub(crate) fn open(&mut self, index: usize, workspace: Workspace) {
        let root = self.projects[index].root.clone();
        let db = project::db_path(&root);
        let backend = (self.backend)(&root);
        let runner = Runner::spawn(&db, &self.app_db, backend.clone());
        let threads = ThreadSupervisor::spawn(&db, &self.app_db, &root, backend);
        self.attach_opened(index, workspace, runner, threads);
        self.bump_search_revision();
    }

    fn attach_opened(
        &mut self,
        index: usize,
        workspace: Workspace,
        runner: crate::error::Result<Runner>,
        threads: crate::error::Result<ThreadSupervisor>,
    ) {
        let entry = &mut self.projects[index];
        if let Ok(now) = workspace.store.now() {
            self.registry.touch(&workspace.info, &now);
            self.cached_recents = None;
            self.recents_probe = None;
        }
        match runner {
            Ok(runner) => entry.runner = Some(runner),
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        match threads {
            Ok(threads) => entry.threads = Some(threads),
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        entry.mode = Mode::Project(Box::new(workspace));
        entry.setup = ui::setup::State::default();
        entry.wired = false;
        entry.wire(&self.wake);
        entry.refresh_summary(self.locale);
    }

    /// Opens a folder on a background thread so canonicalization, lock acquisition,
    /// SQLite WAL open, and `Runner::spawn` never block the GPUI UI thread.
    pub(crate) fn start_open_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            return;
        }
        self.global_view = GlobalView::Project;
        if let Some(existing) = self
            .projects
            .iter()
            .find(|entry| entry.root == path && !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
        {
            self.select(existing);
            cx.notify();
            return;
        }
        if self
            .projects
            .iter()
            .any(|entry| entry.root == path && matches!(entry.mode, Mode::Closing(_)))
        {
            self.toasts
                .push(self.locale.text("nav.project_closing"), Tone::Warning);
            cx.notify();
            return;
        }

        let existing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let closing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let worker = self.spawn_open_worker(path.clone(), existing_roots, closing_roots, false);
        let mut entry = ProjectEntry::new(path.clone());
        entry.mode = Mode::Opening(worker);
        entry.expanded = true;
        self.projects.push(entry);
        self.selected = Some(path);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    /// Retries an unavailable project on a background thread without touching already-open entries.
    pub(crate) fn start_retry_project(&mut self, index: usize, cx: &mut Context<Self>) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving)
            || index >= self.projects.len()
            || !matches!(self.projects[index].mode, Mode::Unavailable(_))
        {
            return;
        }
        let path = self.projects[index].root.clone();
        let existing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .enumerate()
            .filter(|(i, entry)| *i != index && !matches!(entry.mode, Mode::Closing(_)))
            .map(|(_, entry)| entry.root.clone())
            .collect();
        let closing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let worker = self.spawn_open_worker(path, existing_roots, closing_roots, true);
        self.projects[index].mode = Mode::Opening(worker);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    /// Initializes a new project from Setup on a background thread (including optional copy-from,
    /// default seeding, and `Runner::spawn`) so clicking Create never freezes the UI.
    pub(crate) fn start_create_project(
        &mut self,
        root: PathBuf,
        request: project::CreateRequest,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            return;
        }
        let Some(index) = self.entry_index(&root) else {
            return;
        };
        if !matches!(self.projects[index].mode, Mode::Setup) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let backend = self.backend.clone();
        let app_db = self.app_db.clone();
        let wake = self.wake.clone();
        let wake_fail = self.wake.clone();
        let create_root = root.clone();
        if thread::Builder::new()
            .name("saio-project-create".into())
            .spawn(move || {
                let outcome = match project::create(&create_root, request) {
                    Ok(workspace) => {
                        if stop.load(Ordering::SeqCst) {
                            drop(workspace);
                            return;
                        }
                        let db = project::db_path(&create_root);
                        let b = (backend)(&create_root);
                        let runner = Runner::spawn(&db, &app_db, b.clone());
                        let threads = ThreadSupervisor::spawn(&db, &app_db, &create_root, b);
                        OpenOutcome::Opened(Box::new(OpenedWorkspace {
                            root: create_root,
                            runner,
                            threads,
                            workspace: Box::new(workspace),
                        }))
                    }
                    Err(error) => OpenOutcome::CreateFailed { error },
                };
                let _ = tx.send(outcome);
                wake.notify();
            })
            .is_err()
        {
            wake_fail.notify();
        }
        self.projects[index].mode = Mode::Opening(OpeningWorker {
            rx,
            creating: true,
            retrying: false,
            cancelled,
        });
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    fn spawn_open_worker(
        &self,
        path: PathBuf,
        existing_roots: Vec<PathBuf>,
        closing_roots: Vec<PathBuf>,
        retrying: bool,
    ) -> OpeningWorker {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let backend = self.backend.clone();
        let app_db = self.app_db.clone();
        let wake = self.wake.clone();
        let wake_fail = self.wake.clone();
        if thread::Builder::new()
            .name("saio-project-open".into())
            .spawn(move || {
                let outcome = match project::canonical(&path) {
                    Err(error) => OpenOutcome::InvalidPath(error),
                    Ok(canon) => {
                        if stop.load(Ordering::SeqCst) {
                            return;
                        }
                        if closing_roots.iter().any(|closing| closing == &canon) {
                            OpenOutcome::Closing
                        } else if existing_roots.iter().any(|existing| existing == &canon) {
                            OpenOutcome::Duplicate(canon)
                        } else {
                            match project::open(&canon) {
                                Ok(workspace) => {
                                    if stop.load(Ordering::SeqCst) {
                                        drop(workspace);
                                        return;
                                    }
                                    let db = project::db_path(&canon);
                                    let b = (backend)(&canon);
                                    let runner = Runner::spawn(&db, &app_db, b.clone());
                                    let threads = ThreadSupervisor::spawn(&db, &app_db, &canon, b);
                                    OpenOutcome::Opened(Box::new(OpenedWorkspace {
                                        root: canon,
                                        runner,
                                        threads,
                                        workspace: Box::new(workspace),
                                    }))
                                }
                                Err(Error::NotInitialized) => OpenOutcome::Setup { root: canon },
                                Err(error) => OpenOutcome::Unavailable { root: canon, error },
                            }
                        }
                    }
                };
                let _ = tx.send(outcome);
                wake.notify();
            })
            .is_err()
        {
            wake_fail.notify();
        }
        OpeningWorker {
            rx,
            creating: false,
            retrying,
            cancelled,
        }
    }

    pub(crate) fn ensure_recents_probe(&mut self) {
        if self.cached_recents.is_some() || self.recents_probe.is_some() {
            return;
        }
        if self.registry.projects.is_empty() {
            self.cached_recents = Some(Vec::new());
            return;
        }
        #[cfg(test)]
        {
            let valid = self
                .registry
                .projects
                .iter()
                .filter(|r| project::is_initialized(Path::new(&r.path)))
                .cloned()
                .collect();
            self.cached_recents = Some(valid);
        }
        #[cfg(not(test))]
        {
            let projects = self.registry.projects.clone();
            let wake = self.wake.clone();
            let (tx, rx) = mpsc::channel();
            if thread::Builder::new()
                .name("saio-recents-probe".into())
                .spawn(move || {
                    let valid: Vec<project::Recent> = projects
                        .into_iter()
                        .filter(|r| project::is_initialized(Path::new(&r.path)))
                        .collect();
                    let _ = tx.send(valid);
                    wake.notify();
                })
                .is_ok()
            {
                self.recents_probe = Some(rx);
            } else {
                self.cached_recents = Some(Vec::new());
            }
        }
    }

    pub(crate) fn recents_loaded(&self) -> bool {
        self.cached_recents.is_some()
    }

    pub(crate) fn valid_recents(&self) -> &[project::Recent] {
        self.cached_recents.as_deref().unwrap_or(&[])
    }

    fn poll_recents_probe(&mut self) {
        let Some(rx) = &self.recents_probe else {
            return;
        };
        match rx.try_recv() {
            Ok(valid) => {
                self.cached_recents = Some(valid);
                self.recents_probe = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.cached_recents = Some(Vec::new());
                self.recents_probe = None;
            }
        }
    }

    fn poll_folder_pick(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.skill_file_job {
            let outcome = match job {
                SkillFileJob::Import(rx) => match rx.try_recv() {
                    Ok(picked) => Some(Ok(picked)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(())),
                },
                SkillFileJob::Export { rx, .. } => match rx.try_recv() {
                    Ok(picked) => Some(Ok(picked)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(())),
                },
            };
            if let Some(outcome) = outcome {
                let job = self.skill_file_job.take();
                if self.quit == Quit::Idle
                    && let Ok(Some(path)) = outcome
                {
                    self.pending_activate = true;
                    match job {
                        Some(SkillFileJob::Import(_)) => self.finish_import_skill_file(&path, cx),
                        Some(SkillFileJob::Export { content, .. }) => {
                            self.finish_export_skill_file(&path, &content, cx);
                        }
                        None => {}
                    }
                }
            }
        }
        let Some(rx) = &self.folder_pick else {
            return;
        };
        match rx.try_recv() {
            Ok(picked) => {
                self.folder_pick = None;
                self.picking_folder = false;
                if self.quit == Quit::Idle {
                    self.pending_activate = true;
                    if let Some(path) = picked {
                        self.start_open_project(path, cx);
                    }
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.folder_pick = None;
                self.picking_folder = false;
            }
        }
    }

    fn restore_selection_after_remove(&mut self) {
        self.selected = None;
        if let Some(root) = self
            .projects
            .iter()
            .find(|entry| !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
        {
            self.select(root);
        }
    }

    fn select_or_restore(&mut self, root: PathBuf) {
        self.selected = None;
        self.select(root);
        if self.selected.is_none() {
            self.restore_selection_after_remove();
        }
    }

    fn poll_opening_projects(&mut self) {
        let mut i = 0;
        while i < self.projects.len() {
            let received = match &self.projects[i].mode {
                Mode::Opening(worker) => match worker.rx.try_recv() {
                    Ok(outcome) => Some((Ok(outcome), worker.creating, worker.retrying)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some((Err(()), worker.creating, worker.retrying))
                    }
                },
                _ => None,
            };
            let Some((result, creating, retrying)) = received else {
                i += 1;
                continue;
            };

            let old_root = self.projects[i].root.clone();
            let was_selected = self.selected.as_ref() == Some(&old_root);

            match result {
                Ok(OpenOutcome::Opened(opened)) => {
                    let OpenedWorkspace {
                        root,
                        runner,
                        threads,
                        workspace,
                    } = *opened;
                    let other_idx = self.projects.iter().enumerate().position(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if let Some(other) = other_idx {
                        if matches!(self.projects[other].mode, Mode::Unavailable(_)) {
                            // Prefer the live opened workspace over a stale/racing Unavailable entry.
                            let other_selected = self.selected.as_ref() == Some(&root);
                            self.projects.remove(other);
                            if other < i {
                                i -= 1;
                            }
                            self.projects[i].root = root.clone();
                            self.projects[i].expanded = was_selected || other_selected;
                            if was_selected || other_selected {
                                self.selected = Some(root);
                            }
                            self.attach_opened(i, *workspace, runner, threads);
                            self.bump_search_revision();
                            self.save_session();
                            i += 1;
                            continue;
                        }
                        let wake = self.wake.clone();
                        thread::spawn(move || {
                            drop(runner);
                            drop(threads);
                            drop(workspace);
                            wake.notify();
                        });
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].expanded = was_selected;
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.attach_opened(i, *workspace, runner, threads);
                    self.bump_search_revision();
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::Setup { root }) => {
                    let duplicate_elsewhere = self.projects.iter().enumerate().any(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if duplicate_elsewhere {
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].mode = Mode::Setup;
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.ensure_recents_probe();
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::Unavailable { root, error }) => {
                    let duplicate_elsewhere = self.projects.iter().enumerate().any(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if duplicate_elsewhere {
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].mode = Mode::Unavailable(error);
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::CreateFailed { error }) => {
                    self.projects[i].mode = Mode::Setup;
                    self.toasts
                        .push(ui::error_text(self.locale, &error), Tone::Danger);
                    i += 1;
                }
                Ok(OpenOutcome::Duplicate(canon)) => {
                    self.projects.remove(i);
                    if was_selected {
                        self.select_or_restore(canon);
                    }
                }
                Ok(OpenOutcome::Closing) => {
                    if retrying {
                        self.projects[i].mode = Mode::Unavailable(Error::Locked);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                    }
                    self.toasts
                        .push(self.locale.text("nav.project_closing"), Tone::Warning);
                }
                Ok(OpenOutcome::InvalidPath(error)) => {
                    self.cached_recents = None;
                    self.recents_probe = None;
                    if retrying {
                        self.projects[i].mode = Mode::Unavailable(error);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                    }
                }
                Err(()) => {
                    let error = Error::Validation("invalid_state");
                    if creating {
                        self.projects[i].mode = Mode::Setup;
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                        i += 1;
                    } else if retrying {
                        self.projects[i].mode = Mode::Unavailable(error);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                    }
                }
            }
        }
    }

    pub(crate) fn refresh_project_summary(&mut self, root: &Path) {
        if let Some(index) = self.entry_index(root) {
            self.projects[index].refresh_summary(self.locale);
        }
    }

    pub(crate) fn open_inbox(&mut self, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Inbox;
        cx.notify();
    }

    pub(crate) fn open_skills(&mut self, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Skills;
        cx.notify();
    }

    pub(crate) fn open_app_settings(&mut self, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Settings;
        cx.notify();
    }

    /// Selects the project and shows one of its screens (Tasks, Runs or Settings).
    pub(crate) fn open_project_tab(&mut self, root: PathBuf, tab: Tab, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = tab;
        }
        cx.notify();
    }

    pub(crate) fn open_new_thread(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.open_new();
        }
        cx.notify();
    }

    pub(crate) fn open_new_workflow(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.open_new_workflow();
        }
        cx.notify();
    }

    pub(crate) fn open_thread(&mut self, root: PathBuf, thread_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.select_thread(thread_id);
        }
        cx.notify();
    }

    pub(crate) fn open_thread_from_task(
        &mut self,
        root: PathBuf,
        task: crate::model::Task,
        cx: &mut Context<Self>,
    ) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        let locale = self.locale;
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx]
                .screens
                .threads
                .open_from_task(&task, locale);
        }
        cx.notify();
    }

    pub(crate) fn open_task(&mut self, root: PathBuf, task_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Tasks;
            self.projects[idx].screens.tasks.select_task(task_id);
        }
        cx.notify();
    }

    pub(crate) fn open_threads_following_run(&mut self, root: &Path) {
        self.global_view = GlobalView::Project;
        if let Some(index) = self.entry_index(root) {
            self.projects[index].screens.runs.follow_next();
            self.projects[index]
                .screens
                .threads
                .follow_next_thread_run();
            self.projects[index].tab = Tab::Threads;
            self.wake.notify();
        }
    }

    pub(crate) fn open_run(&mut self, root: PathBuf, run_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Runs;
            self.projects[idx].screens.runs.select_run(run_id);
        }
        cx.notify();
    }

    pub(crate) fn open_active_run(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            if let Some(AttentionKind::ThreadApproval { thread_id, .. }) = self.projects[idx]
                .attention_items
                .first()
                .map(|item| item.kind.clone())
            {
                self.projects[idx].tab = Tab::Threads;
                self.projects[idx].screens.threads.select_thread(thread_id);
                cx.notify();
                return;
            }
            let target_run = self.projects[idx]
                .attention_items
                .iter()
                .find(|item| !item.run_id.is_empty())
                .map(|item| item.run_id.clone())
                .or_else(|| {
                    self.projects[idx]
                        .sidebar_runs
                        .iter()
                        .find(|r| r.status.is_active())
                        .map(|r| r.id.clone())
                })
                .or_else(|| {
                    let Mode::Project(ws) = &self.projects[idx].mode else {
                        return None;
                    };
                    ws.store.active_run().ok().flatten().map(|r| r.id)
                });
            if target_run.is_none()
                && let Some(active_th) = self.projects[idx]
                    .sidebar_threads
                    .iter()
                    .find(|t| t.status.is_active())
                    .map(|t| t.id.clone())
            {
                self.projects[idx].tab = Tab::Threads;
                self.projects[idx].screens.threads.select_thread(active_th);
                cx.notify();
                return;
            }
            self.projects[idx].tab = Tab::Runs;
            if let Some(run_id) = target_run {
                self.projects[idx].screens.runs.select_run(run_id);
            } else {
                self.projects[idx].screens.runs.entered();
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn complete_setup(
        &mut self,
        root: &Path,
        workspace: Workspace,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.entry_index(root) {
            self.open(index, workspace);
            self.save_session();
            self.schedule_poll_if_needed(cx);
            cx.notify();
        }
    }

    pub(crate) fn open_runs_following(&mut self, root: &Path) {
        self.global_view = GlobalView::Project;
        if let Some(index) = self.entry_index(root) {
            self.projects[index].screens.runs.follow_next();
            self.projects[index].tab = Tab::Runs;
            self.wake.notify();
        }
    }

    pub fn window_title(&self) -> String {
        match self.current() {
            Some(ProjectEntry {
                mode: Mode::Project(ws),
                ..
            }) => self
                .locale
                .format("app.window_title", &[("name", &ws.info.name)]),
            _ => "SAIO".into(),
        }
    }

    pub(crate) fn work_in_progress(&self) -> bool {
        self.projects.iter().any(ProjectEntry::work_in_progress)
    }

    pub(crate) fn fleet_summary(&self) -> (usize, usize) {
        let mut running = 0;
        let mut attention = 0;
        for entry in &self.projects {
            if entry.live {
                running += 1;
            }
            attention += entry.attention_count;
        }
        (running, attention)
    }

    /// Processes runner notices, provider checks, background project opens/closes,
    /// folder picker results, recent probes, and close-guard transitions.
    /// Runs even when the window is minimized or hidden.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        self.poll_folder_pick(cx);
        self.poll_recents_probe();
        self.poll_opening_projects();
        self.projects
            .retain(|entry| !matches!(&entry.mode, Mode::Closing(worker) if worker.is_finished()));

        let mut soonest: Option<Duration> = None;
        if self.poll_updates() {
            soonest = Some(FAST_POLL);
        }
        if self.poll_providers() {
            soonest = Some(FAST_POLL);
        }
        let mut any_changed = false;
        for entry in &mut self.projects {
            let (cadence, refreshed) = entry.tick(&self.wake, self.locale, &mut self.toasts);
            if let Some(cadence) = cadence {
                soonest = Some(soonest.map_or(cadence, |cur| cur.min(cadence)));
            }
            if refreshed {
                any_changed = true;
            }
        }
        if any_changed {
            self.bump_search_revision();
        }
        if self.recents_probe.is_some()
            || self
                .projects
                .iter()
                .any(|entry| matches!(entry.mode, Mode::Opening(_) | Mode::Closing(_)))
        {
            soonest = Some(soonest.map_or(FAST_POLL, |cur| cur.min(FAST_POLL)));
        } else if self.folder_pick.is_some() || self.skill_file_job.is_some() {
            soonest = Some(soonest.map_or(LIVE_POLL, |cur| cur.min(LIVE_POLL)));
        }

        // Check if active work ended while the close guard was asking.
        match self.quit {
            Quit::Asking if !self.work_in_progress() => {
                self.leave();
                soonest = Some(FAST_POLL);
            }
            Quit::Stopping if self.projects.is_empty() => {
                let leaving = self.finalize_leaving();
                #[cfg(not(test))]
                if leaving {
                    cx.quit();
                }
                #[cfg(test)]
                let _ = leaving;
            }
            _ => {}
        }

        if let Some(root) = self.project_close.clone()
            && self
                .entry(&root)
                .is_some_and(|entry| !entry.work_in_progress())
        {
            self.close_project(root);
            soonest = Some(FAST_POLL);
        }

        self.schedule_poll(soonest, cx);
        cx.notify();
    }

    fn poll_updates(&mut self) -> bool {
        for UpdateEvent::State(next) in self.updater.drain() {
            if let Some(release) = next.release() {
                self.cached_release_notes = Some(release.clone());
            }
            if let UpdateState::Failed { code, .. } = &next
                && self.update_state.shows_titlebar_button()
            {
                self.toasts
                    .push(self.locale.text(&format!("error.{code}")), Tone::Danger);
            }
            self.update_state = next;
        }
        self.update_state.is_busy()
    }

    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_state.is_busy() {
            return;
        }
        self.update_state = UpdateState::Checking;
        self.updater.check();
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    pub(crate) fn download_update(&mut self, release: ReleaseInfo, cx: &mut Context<Self>) {
        if self.update_state.is_busy() {
            return;
        }
        self.update_state = UpdateState::Downloading {
            release: release.clone(),
            downloaded: 0,
            total: None,
        };
        self.updater.download(release);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    pub(crate) fn open_release_notes(&mut self, cx: &mut Context<Self>) {
        self.dismiss_update_popover();
        self.global_view = GlobalView::ReleaseNotes;
        cx.notify();
    }

    pub(crate) fn dismiss_update_popover(&mut self) {
        self.update_button_hovered = false;
        self.update_card_hovered = false;
        self.update_popover_pinned = false;
    }

    pub(crate) fn set_check_updates_on_startup(&mut self, enabled: bool) {
        self.registry.check_updates_on_startup = enabled;
        self.registry.save();
    }

    pub(crate) fn set_show_release_notes_after_update(&mut self, enabled: bool) {
        self.registry.show_release_notes_after_update = enabled;
        self.registry.save();
    }

    pub(crate) fn request_restart_to_update(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.update_state.staged().cloned() else {
            return;
        };
        if matches!(staged.apply_mode, ApplyMode::ManualInstall { .. }) {
            self.open_release_notes(cx);
            return;
        }
        self.dismiss_update_popover();
        self.pending_update_apply = Some(staged);
        if self.request_window_close(cx) {
            #[cfg(not(test))]
            cx.quit();
        }
    }

    /// Finalizes `Quit::Leaving`, applying any staged update once all project locks are released.
    fn finalize_leaving(&mut self) -> bool {
        if let Some(staged) = self.pending_update_apply.take()
            && let Err(err) = self.updater.apply_staged(&staged)
        {
            self.quit = Quit::Idle;
            self.pending_window_close = false;
            self.toasts.push(
                self.locale.text(&format!("error.{}", err.code)),
                Tone::Danger,
            );
            return false;
        }
        self.quit = Quit::Leaving;
        self.pending_window_close = true;
        #[cfg(test)]
        {
            self.window_close_issued = true;
        }
        true
    }

    /// Stores finished provider checks, so a result is kept even when the operator has left
    /// the screen. Returns `true` while any check is still pending.
    fn poll_providers(&mut self) -> bool {
        let Some(store) = &self.app_store else {
            return false;
        };
        let done = self.providers_ui.poll(store);
        if !done.is_empty() {
            self.providers_changed();
        }
        for result in done {
            if let Err(error) = result {
                self.toasts
                    .push(ui::error_text(self.locale, &error), Tone::Danger);
            }
        }
        self.providers_ui.has_pending()
    }

    /// The app-wide providers.
    pub(crate) fn providers(&self) -> crate::error::Result<Vec<Provider>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("invalid_state"))?
            .providers()
    }

    /// The app-wide global agent skills.
    pub(crate) fn skills(&self) -> crate::error::Result<Vec<Skill>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .skills_lenient()
            .map(|(list, _)| list)
    }

    /// The soft token budget configuration for global skill visualization.
    pub(crate) fn skill_budget(&self) -> SkillBudgetConfig {
        self.app_store
            .as_ref()
            .and_then(|store| store.skill_budget().ok())
            .unwrap_or_default()
    }

    /// Opens a native file dialog to import a `SKILL.md` file into the Skills import screen.
    pub(crate) fn prompt_import_skill_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_active() || self.skill_file_job.is_some() {
            return;
        }
        let prompt = self.locale.text("skills.import_choose_file").to_owned();
        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = pick_file_windows(prompt, self.wake.clone()) {
                self.skill_file_job = Some(SkillFileJob::Import(rx));
                self.schedule_poll_if_needed(cx);
            }
            cx.notify();
        }
        #[cfg(any(not(target_os = "windows"), test))]
        {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(prompt.into()),
            });
            cx.spawn_in(window, async move |weak, cx| {
                let picked = receiver
                    .await
                    .ok()
                    .and_then(|res| res.ok())
                    .flatten()
                    .and_then(|paths| paths.into_iter().next());
                let _ = weak.update(cx, |app, cx| {
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.finish_import_skill_file(&path, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn finish_import_skill_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        match crate::skills::load_skill_file(path) {
            Ok(_) => {
                if let Ok(raw) = std::fs::read_to_string(path) {
                    let fname = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
                    self.skills_ui.set_imported_file(fname, raw);
                    self.global_view = GlobalView::Skills;
                }
            }
            Err(err) => {
                self.toasts
                    .push(ui::error_text(self.locale, &err), Tone::Danger);
            }
        }
        cx.notify();
    }

    /// Opens a native save dialog to export `skill` as a `SKILL.md` file.
    pub(crate) fn prompt_export_skill_file(
        &mut self,
        skill: &Skill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_guard_active() || self.skill_file_job.is_some() {
            return;
        }
        let content = crate::skills::export_skill_markdown(skill);
        let default_name = format!("{}.md", skill.id);
        let prompt = self.locale.text("skills.export_md").to_owned();
        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = save_file_windows(prompt, default_name, self.wake.clone()) {
                self.skill_file_job = Some(SkillFileJob::Export { rx, content });
                self.schedule_poll_if_needed(cx);
            }
            cx.notify();
        }
        #[cfg(any(not(target_os = "windows"), test))]
        {
            let start_dir = self
                .selected
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            let receiver = cx.prompt_for_new_path(&start_dir, Some(&default_name));
            let _ = prompt;
            cx.spawn_in(window, async move |weak, cx| {
                let picked = receiver.await.ok().and_then(|res| res.ok()).flatten();
                let _ = weak.update(cx, |app, cx| {
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.finish_export_skill_file(&path, &content, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn finish_export_skill_file(&mut self, path: &Path, content: &str, cx: &mut Context<Self>) {
        match std::fs::write(path, content) {
            Ok(()) => {
                self.toasts
                    .push(self.locale.text("skills.exported_md"), Tone::Success);
            }
            Err(_) => {
                self.toasts.push(self.locale.text("error.io"), Tone::Danger);
            }
        }
        cx.notify();
    }

    /// A provider was toggled or checked: every project reloads what it cached of them.
    pub(crate) fn providers_changed(&mut self) {
        for entry in &mut self.projects {
            entry.screens.threads.providers_changed();
        }
    }

    pub(crate) fn schedule_poll_if_needed(&mut self, cx: &mut Context<Self>) {
        let cadence = if self.recents_probe.is_some()
            || self.update_state.is_busy()
            || self.providers_ui.has_pending()
            || self.projects.iter().any(|e| {
                e.admitting
                    || e.threads.as_ref().is_some_and(ThreadSupervisor::busy)
                    || matches!(e.mode, Mode::Opening(_) | Mode::Closing(_))
            }) {
            Some(FAST_POLL)
        } else if self.folder_pick.is_some()
            || self.skill_file_job.is_some()
            || self.projects.iter().any(|e| e.live)
        {
            Some(LIVE_POLL)
        } else {
            None
        };
        self.schedule_poll(cadence, cx);
    }

    fn schedule_poll(&mut self, cadence: Option<Duration>, cx: &mut Context<Self>) {
        let Some(delay) = cadence else {
            self.poll_task = None;
            return;
        };
        let bg = cx.background_executor().clone();
        self.poll_task = Some(cx.spawn(async move |weak, cx| {
            bg.timer(delay).await;
            let _ = weak.update(cx, |app, cx| app.tick(cx));
        }));
    }

    /// Invoked by `Window::on_window_should_close`. Returns `true` only when safe to close.
    pub fn handle_window_close_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.request_window_close(cx) {
            self.pending_window_close = false;
            window.remove_window();
            cx.quit();
            return true;
        }
        window.focus(&self.focus_handle, cx);
        false
    }

    /// Test-friendly / windowless close request handler (mirrors minimized/hidden window passes).
    pub(crate) fn request_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.quit == Quit::Leaving {
            return true;
        }
        if self.quit == Quit::Idle {
            self.project_close = None;
            self.palette.close();
            if self.work_in_progress() {
                self.quit = Quit::Asking;
            } else {
                self.leave();
            }
        }
        self.tick(cx);
        self.quit == Quit::Leaving
    }

    pub(crate) fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if let Some(root) = self.project_close.take() {
            if answer == Answer::Stop {
                self.close_project(root);
            }
            self.tick(cx);
            return;
        }
        match answer {
            Answer::Stay => {
                self.quit = Quit::Idle;
                self.pending_update_apply = None;
            }
            Answer::Stop => self.leave(),
        }
        self.tick(cx);
    }

    pub(crate) fn leave(&mut self) {
        self.save_session();
        self.quit = Quit::Stopping;
        for entry in &mut self.projects {
            entry.stop(&self.wake);
        }
        self.projects
            .retain(|entry| matches!(entry.mode, Mode::Closing(_)));
        if self.projects.is_empty() {
            self.finalize_leaving();
        }
    }

    pub(crate) fn request_project_close(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self
            .entry(&root)
            .is_some_and(ProjectEntry::work_in_progress)
        {
            self.project_close = Some(root);
        } else {
            self.close_project(root);
        }
        self.tick(cx);
    }

    pub(crate) fn close_project(&mut self, root: PathBuf) {
        self.project_close = None;
        self.bump_search_revision();
        if let Some(index) = self.entry_index(&root) {
            match self.projects[index].mode {
                Mode::Project(_) | Mode::Opening(_) => self.projects[index].stop(&self.wake),
                Mode::Closing(_) => return,
                _ => {
                    self.projects.remove(index);
                }
            }
        }
        if self.selected.as_ref() == Some(&root) {
            self.selected = None;
            if let Some(entry) = self
                .projects
                .iter()
                .find(|entry| !matches!(entry.mode, Mode::Closing(_)))
            {
                self.select(entry.root.clone());
                return;
            }
        }
        self.save_session();
    }

    /// Triggers the OS native directory picker without blocking the UI.
    ///
    /// On Windows, runs `IFileOpenDialog` on a dedicated STA thread without cross-thread
    /// owner attachment and delivers the selected path before releasing COM objects and
    /// calling `CoUninitialize()`, avoiding multi-second Windows Shell teardown stalls.
    pub(crate) fn prompt_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_active() || self.picking_folder {
            return;
        }
        let prompt = self.locale.text("nav.choose_folder").to_owned();
        self.picking_folder = true;

        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = pick_folder_windows(prompt, self.wake.clone()) {
                self.folder_pick = Some(rx);
                self.schedule_poll_if_needed(cx);
            } else {
                self.picking_folder = false;
            }
            cx.notify();
        }

        #[cfg(any(not(target_os = "windows"), test))]
        {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(prompt.into()),
            });
            cx.spawn_in(window, async move |weak, cx| {
                let picked = receiver
                    .await
                    .ok()
                    .and_then(|res| res.ok())
                    .flatten()
                    .and_then(|paths| paths.into_iter().next());
                let _ = weak.update(cx, |app, cx| {
                    app.picking_folder = false;
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.start_open_project(path, cx);
                    } else {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.palette.invalidate_input();
        self.sidebar_search_input = None;
        self.inbox.invalidate_inputs();
        for entry in &mut self.projects {
            entry.screens.threads.invalidate_inputs();
            entry.refresh_summary(locale);
            entry.screens.runs.invalidate_inputs();
        }
        self.bump_search_revision();
        self.registry.locale = Some(locale.code().to_owned());
        self.registry.save();
    }

    pub(crate) fn set_theme(
        &mut self,
        preference: ThemePreference,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.registry.theme = preference;
        self.registry.save();
        theme::apply(preference, window, cx);
        cx.notify();
    }

    pub(crate) fn set_sidebar_open(&mut self, open: bool) {
        if self.sidebar_open != open {
            self.sidebar_open = open;
            self.registry.sidebar_collapsed = !open;
            self.registry.save();
        }
    }

    pub(crate) fn set_recents_collapsed(&mut self, collapsed: bool) {
        if self.recents_collapsed != collapsed {
            self.recents_collapsed = collapsed;
            self.registry.recents_collapsed = collapsed;
            self.registry.save();
        }
    }

    pub(crate) fn bump_search_revision(&mut self) {
        self.search_revision = self.search_revision.wrapping_add(1);
        self.sidebar_search_cache = None;
        self.inbox.invalidate_cache();
    }

    pub(crate) fn open_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.sidebar_search_open = true;
        let input = self.ensure_sidebar_search_input(window, cx);
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn close_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_search_open = false;
        self.sidebar_search_query.clear();
        self.sidebar_search_cache = None;
        if let Some((input, _)) = &self.sidebar_search_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn ensure_sidebar_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.sidebar_search_input {
            return input.clone();
        }
        let placeholder = self
            .locale
            .text("nav.sidebar.search_placeholder")
            .to_owned();
        let initial = self.sidebar_search_query.clone();
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(placeholder);
            if !initial.is_empty() {
                st.set_value(initial, window, cx);
            }
            st
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |app, input, event: &InputEvent, _window, cx| {
                if let InputEvent::Change = event {
                    let q = input.read(cx).value().to_string();
                    if app.sidebar_search_query != q {
                        app.sidebar_search_query = q;
                        app.sidebar_search_cache = None;
                        cx.notify();
                    }
                }
            },
        );
        self.sidebar_search_input = Some((input.clone(), sub));
        input
    }

    pub(crate) fn sidebar_has_active_filter(&self) -> bool {
        self.sidebar_scope != SidebarScope::AllProjects
            || self.sidebar_filter != SidebarThreadFilter::All
    }

    /// Collects sidebar Recents rows according to scope, status filter, and optional inline search
    /// query. Search queries are cached by `(query, scope, filter, selected, search_revision)` so
    /// rendering never queries SQLite per frame.
    pub(crate) fn collect_sidebar_recents(&mut self) -> (Vec<SidebarRecentsRow>, usize, usize) {
        let query = self.sidebar_search_query.trim().to_owned();
        let scope = self.sidebar_scope;
        let filter = self.sidebar_filter;
        let selected = self.selected.clone();

        if !query.is_empty() {
            let cache_valid = self.sidebar_search_cache.as_ref().is_some_and(|c| {
                c.query == query
                    && c.scope == scope
                    && c.filter == filter
                    && c.selected == selected
                    && c.revision == self.search_revision
            });
            if !cache_valid {
                let mut rows = Vec::new();
                let thread_filter = match filter {
                    SidebarThreadFilter::All => ThreadSearchFilter::All,
                    SidebarThreadFilter::Active => ThreadSearchFilter::RunningOnly,
                    SidebarThreadFilter::Attention => ThreadSearchFilter::AttentionOnly,
                    SidebarThreadFilter::Guided => ThreadSearchFilter::GuidedOnly,
                    SidebarThreadFilter::Archived => ThreadSearchFilter::ArchivedOnly,
                };
                let opts = SearchOptions {
                    thread_filter,
                    include_messages: true,
                    limit_per_kind: 25,
                };
                for entry in &self.projects {
                    if scope == SidebarScope::SelectedProject
                        && selected.as_ref() != Some(&entry.root)
                    {
                        continue;
                    }
                    let Mode::Project(ws) = &entry.mode else {
                        continue;
                    };
                    let Ok(res) = ws.store.search_project(&query, &opts) else {
                        continue;
                    };
                    let project_name = entry.name();
                    for hit in res.threads {
                        let attn = entry
                            .sidebar_threads
                            .iter()
                            .find(|t| t.id == hit.id)
                            .map_or(0, |t| t.attention_count);
                        if !matches_sidebar_filter(
                            filter,
                            hit.status,
                            hit.archived,
                            hit.has_guide,
                            attn,
                        ) {
                            continue;
                        }
                        rows.push(SidebarRecentsRow {
                            project_root: entry.root.clone(),
                            project_name: project_name.clone(),
                            id: hit.id,
                            title: hit.title,
                            profile_name: hit.profile_name,
                            status: hit.status,
                            archived: hit.archived,
                            has_guide: hit.has_guide,
                            updated_at: hit.updated_at,
                            attention_count: attn,
                            snippet: hit.snippet,
                        });
                    }
                }
                rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                self.sidebar_search_cache = Some(SidebarSearchCache {
                    query,
                    scope,
                    filter,
                    selected,
                    revision: self.search_revision,
                    rows,
                });
            }
            let rows = self
                .sidebar_search_cache
                .as_ref()
                .map(|c| c.rows.clone())
                .unwrap_or_default();
            let count = rows.len();
            return (rows, count, count);
        }

        let mut rows = Vec::new();
        let mut total_available = 0usize;
        let mut total_loaded = 0usize;
        for entry in &self.projects {
            if scope == SidebarScope::SelectedProject && selected.as_ref() != Some(&entry.root) {
                continue;
            }
            if !matches!(entry.mode, Mode::Project(_)) {
                continue;
            }
            let project_name = entry.name();
            let (source, entry_total) = if filter == SidebarThreadFilter::Archived {
                (
                    &entry.sidebar_archived_threads,
                    entry.sidebar_total_archived_threads,
                )
            } else {
                (&entry.sidebar_threads, entry.sidebar_total_threads)
            };
            total_available += entry_total;
            total_loaded += source.len();
            for th in source {
                if !matches_sidebar_filter(
                    filter,
                    th.status,
                    th.archived,
                    th.has_guide,
                    th.attention_count,
                ) {
                    continue;
                }
                rows.push(SidebarRecentsRow {
                    project_root: entry.root.clone(),
                    project_name: project_name.clone(),
                    id: th.id.clone(),
                    title: th.title.clone(),
                    profile_name: th.profile_name.clone(),
                    status: th.status,
                    archived: th.archived,
                    has_guide: th.has_guide,
                    updated_at: th.updated_at.clone(),
                    attention_count: th.attention_count,
                    snippet: None,
                });
            }
        }
        rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        (rows, total_available, total_loaded)
    }

    pub(crate) fn set_inspector_open(&mut self, open: bool) {
        if self.inspector_open != open {
            self.inspector_open = open;
            self.registry.inspector_collapsed = !open;
            self.registry.save();
        }
    }

    pub(crate) fn remember_inspector_width(&mut self, width: f32) {
        let stored = self.registry.inspector_width.unwrap_or(INSPECTOR_DEFAULT);
        if (width - stored).abs() >= 1.0 && INSPECTOR_RANGE.contains(&width) {
            self.inspector_width = width;
            self.registry.inspector_width = Some(width);
            self.registry.save();
        } else if INSPECTOR_RANGE.contains(&width) {
            self.inspector_width = width;
        }
    }

    /// Persists a settled sidebar width when inside `SIDEBAR_RANGE` and not squeezed by a narrow window.
    pub(crate) fn remember_sidebar_width(&mut self, width: f32, room: f32) {
        let stored = self.registry.sidebar_width.unwrap_or(SIDEBAR_DEFAULT);
        let squeezed = width < stored && width >= room - 1.0;
        if (width - stored).abs() >= 1.0 && SIDEBAR_RANGE.contains(&width) && !squeezed {
            self.sidebar_width = width;
            self.registry.sidebar_width = Some(width);
            self.registry.save();
        } else if SIDEBAR_RANGE.contains(&width) && !squeezed {
            self.sidebar_width = width;
        }
    }

    pub(crate) fn palette_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        let items = command_palette::resolve_items(self);
        if let Some(item) = items.get(self.palette.selected.min(items.len().saturating_sub(1))) {
            let action = item.action.clone();
            self.execute_palette_action(action, window, cx);
        }
    }

    pub(crate) fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette.close();
        window.focus(&self.focus_handle, cx);
        match action {
            PaletteAction::JumpAttention(root) => {
                self.open_active_run(root, cx);
                return;
            }
            PaletteAction::OpenInbox => {
                self.global_view = GlobalView::Inbox;
            }
            PaletteAction::OpenSkills => {
                self.global_view = GlobalView::Skills;
                self.skills_ui.open_list();
            }
            PaletteAction::NewSkill => {
                self.global_view = GlobalView::Skills;
                self.skills_ui.open_new();
            }
            PaletteAction::ImportSkill => {
                self.global_view = GlobalView::Skills;
                self.skills_ui.open_import();
            }
            PaletteAction::OpenSkill(id) => {
                self.global_view = GlobalView::Skills;
                self.skills_ui.open_detail(id);
            }
            PaletteAction::OpenAppSettings => {
                self.global_view = GlobalView::Settings;
            }
            PaletteAction::GoTab(tab, stab) => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = tab;
                    self.projects[idx].settings_tab = stab;
                    if tab == Tab::Threads {
                        self.projects[idx].screens.threads.open_new();
                    }
                }
            }
            PaletteAction::OpenThread(root, thread_id) => {
                self.open_thread(root, thread_id, cx);
                return;
            }
            PaletteAction::OpenTask(root, task_id) => {
                self.open_task(root, task_id, cx);
                return;
            }
            PaletteAction::OpenRun(root, run_id) => {
                self.open_run(root, run_id, cx);
                return;
            }
            PaletteAction::SelectProject(root) => {
                self.global_view = GlobalView::Project;
                self.select(root);
            }
            PaletteAction::OpenRecent(root) => {
                self.start_open_project(root, cx);
                return;
            }
            PaletteAction::AddProject => self.prompt_add_project(window, cx),
            PaletteAction::NewTask => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Tasks;
                    self.projects[idx].screens.tasks.open_new();
                }
            }
            PaletteAction::StartRun => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Runs;
                    self.projects[idx].screens.runs.open_start_dialog();
                }
            }
            PaletteAction::NewAgent => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Settings;
                    self.projects[idx].settings_tab = SettingsTab::Agents;
                    if matches!(self.projects[idx].mode, Mode::Project(_)) {
                        let providers = self.providers().unwrap_or_default();
                        self.projects[idx].screens.agents.open_new(&providers);
                    }
                }
            }
            PaletteAction::NewWorkflow => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Settings;
                    self.projects[idx].settings_tab = SettingsTab::Workflows;
                    self.projects[idx].screens.workflows.open_new();
                }
            }
            PaletteAction::ToggleSidebar => {
                self.set_sidebar_open(!self.sidebar_open);
            }
            PaletteAction::ToggleSidebarSearch => {
                self.open_sidebar_search(window, cx);
                return;
            }
            PaletteAction::ToggleInspector => {
                self.set_inspector_open(!self.inspector_open);
            }
            PaletteAction::SetTheme(pref) => {
                self.set_theme(pref, Some(window), cx);
                return;
            }
            PaletteAction::SetLocale(locale) => self.set_locale(locale),
            PaletteAction::CheckForUpdates => {
                self.check_for_updates(cx);
                return;
            }
            PaletteAction::OpenReleaseNotes => {
                self.open_release_notes(cx);
                return;
            }
        }
        cx.notify();
    }

    // ---- Rendering ---------------------------------------------------------

    fn render_title_bar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let (running, attention) = self.fleet_summary();
        let attention_root = self
            .projects
            .iter()
            .find(|e| e.attention_count > 0)
            .or_else(|| self.projects.iter().find(|e| e.live))
            .map(|e| e.root.clone());

        let mut crumb = Breadcrumb::new().child(BreadcrumbItem::new("SAIO"));
        if self.global_view == GlobalView::Inbox {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.inbox").to_owned()));
        } else if self.global_view == GlobalView::Skills {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.skills").to_owned()));
        } else if self.global_view == GlobalView::Settings {
            crumb = crumb.child(BreadcrumbItem::new(locale.text("nav.settings").to_owned()));
        } else if self.global_view == GlobalView::ReleaseNotes {
            crumb = crumb.child(BreadcrumbItem::new(
                locale.text("update.release_notes").to_owned(),
            ));
        } else if let Some(entry) = self.current() {
            crumb = crumb.child(BreadcrumbItem::new(entry.name()));
            if matches!(entry.mode, Mode::Project(_)) {
                let area = match (entry.tab, entry.settings_tab) {
                    (Tab::Threads, _) => {
                        if entry.screens.threads.shown_thread_id().is_some() {
                            locale.text("nav.threads")
                        } else {
                            locale.text("nav.new_thread")
                        }
                    }
                    (Tab::Tasks, _) => locale.text("nav.tasks"),
                    (Tab::Runs, _) => locale.text("runs.title"),
                    (Tab::Settings, SettingsTab::Agents) => locale.text("settings.agents"),
                    (Tab::Settings, SettingsTab::Workflows) => locale.text("settings.workflows"),
                    (Tab::Settings, SettingsTab::Policies) => locale.text("settings.policies"),
                };
                crumb = crumb.child(BreadcrumbItem::new(area.to_owned()));
            }
        }

        let toggle_icon = if self.sidebar_open {
            theme::icon::SIDEBAR_CLOSE
        } else {
            theme::icon::SIDEBAR_OPEN
        };
        let toggle_tip = locale.text(if self.sidebar_open {
            "nav.collapse"
        } else {
            "nav.expand"
        });

        let shortcut_label = if cfg!(target_os = "macos") {
            "⌘K"
        } else {
            "Ctrl+K"
        };

        TitleBar::new()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .pr(px(8.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                Button::new("titlebar-sidebar-toggle")
                                    .debug_selector(|| "titlebar-sidebar-toggle".into())
                                    .ghost()
                                    .xsmall()
                                    .icon(toggle_icon)
                                    .tooltip(toggle_tip.to_owned())
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.set_sidebar_open(!app.sidebar_open);
                                        cx.notify();
                                    })),
                            )
                            .child(crumb),
                    )
                    .child(
                        h_flex()
                            .id("titlebar-command-trigger")
                            .debug_selector(|| "titlebar-command-trigger".into())
                            .occlude()
                            .flex_1()
                            .min_w(px(140.0))
                            .max_w(px(280.0))
                            .h(px(24.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .border_1()
                            .border_color(s.border)
                            .hover(|st| st.bg(s.hover).border_color(s.border_strong))
                            .cursor_pointer()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_palette(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(s.muted)
                                            .truncate()
                                            .child(locale.text("nav.palette.trigger").to_owned()),
                                    ),
                            )
                            .child(Kbd::label(shortcut_label)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .when(running > 0 || attention > 0, |row| {
                                let tone = if attention > 0 {
                                    Tone::Warning
                                } else {
                                    Tone::Info
                                };
                                let label = if attention > 0 {
                                    locale.format(
                                        "nav.fleet_attention",
                                        &[("count", &attention.to_string())],
                                    )
                                } else {
                                    locale.format(
                                        "nav.fleet_running",
                                        &[("count", &running.to_string())],
                                    )
                                };
                                row.child(
                                    div()
                                        .id("titlebar-fleet-pill")
                                        .debug_selector(|| "titlebar-fleet-pill".into())
                                        .occlude()
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(root) = attention_root.clone() {
                                                app.open_active_run(root, cx);
                                            }
                                        }))
                                        .child(theme::badge(tone, label, cx)),
                                )
                            })
                            .when_some(self.render_titlebar_update_button(cx), |row, btn| {
                                row.child(btn)
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar_expanded(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_input = if self.sidebar_search_open {
            Some(self.ensure_sidebar_search_input(window, cx))
        } else {
            None
        };
        let (recents_rows, recents_total, recents_loaded) = self.collect_sidebar_recents();

        let s = theme::surfaces(cx);
        let locale = self.locale;
        let selected_root = self.selected.clone();
        let in_inbox = self.global_view == GlobalView::Inbox;
        let in_skills = self.global_view == GlobalView::Skills;
        let in_global = self.global_view != GlobalView::Project;
        let skills_badge = self.skills().ok().and_then(|list| {
            let enabled: Vec<&Skill> = list.iter().filter(|sk| sk.enabled).collect();
            if enabled.is_empty() {
                None
            } else {
                let global_tok = crate::skills::resolve_for_role(&list, None).total_tokens;
                if global_tok > 0 {
                    Some(format!("{} tok", crate::skills::format_tokens(global_tok)))
                } else {
                    Some(enabled.len().to_string())
                }
            }
        });
        let app_handle = cx.entity().clone();
        let (fleet_running, fleet_attention) = self.fleet_summary();
        let scope = self.sidebar_scope;
        let filter = self.sidebar_filter;
        let has_active_filter = self.sidebar_has_active_filter();
        let search_open = self.sidebar_search_open;
        let search_query = self.sidebar_search_query.trim().to_owned();
        let searching = !search_query.is_empty();
        let recents_collapsed = self.recents_collapsed && !searching;
        let recents_expanded = self.recents_expanded || searching;

        let active_open_root = self
            .current()
            .filter(|e| matches!(e.mode, Mode::Project(_)))
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|e| matches!(e.mode, Mode::Project(_)))
            })
            .map(|e| e.root.clone());

        let new_thread_active = !in_global
            && self.current().is_some_and(|e| {
                matches!(e.mode, Mode::Project(_))
                    && e.tab == Tab::Threads
                    && e.screens.threads.shown_thread_id().is_none()
            });

        // 0. Codex/Claude-style top header: wordmark on left, Filter + Search buttons on right.
        let filter_handle = app_handle.clone();
        let filter_btn = div()
            .relative()
            .child(
                Button::new("sidebar-filter-btn")
                    .debug_selector(|| "sidebar-filter-btn".into())
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::POLICY)
                    .tooltip(locale.text("nav.sidebar.filter").to_owned())
                    .when(has_active_filter, |b| b.bg(s.active_row).text_color(s.text))
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.label(locale.text("nav.sidebar.scope").to_owned());
                        for (sc, key) in [
                            (SidebarScope::AllProjects, "nav.sidebar.scope.all"),
                            (SidebarScope::SelectedProject, "nav.sidebar.scope.selected"),
                        ] {
                            let h = filter_handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(locale.text(key).to_owned())
                                    .checked(scope == sc)
                                    .on_click(move |_, _, cx| {
                                        h.update(cx, |app, cx| {
                                            app.sidebar_scope = sc;
                                            app.sidebar_search_cache = None;
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        menu = menu.separator();
                        menu = menu.label(locale.text("nav.sidebar.status").to_owned());
                        for flt in SidebarThreadFilter::ALL {
                            let h = filter_handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(locale.text(flt.key()).to_owned())
                                    .checked(filter == flt)
                                    .on_click(move |_, _, cx| {
                                        h.update(cx, |app, cx| {
                                            app.sidebar_filter = flt;
                                            app.sidebar_search_cache = None;
                                            if flt != SidebarThreadFilter::All {
                                                app.set_recents_collapsed(false);
                                            }
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        if has_active_filter {
                            let h = filter_handle.clone();
                            menu = menu.separator().item(
                                PopupMenuItem::new(
                                    locale.text("nav.sidebar.filter.reset").to_owned(),
                                )
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        app.sidebar_scope = SidebarScope::AllProjects;
                                        app.sidebar_filter = SidebarThreadFilter::All;
                                        app.sidebar_search_cache = None;
                                        cx.notify();
                                    });
                                }),
                            );
                        }
                        menu
                    }),
            )
            .when(has_active_filter, |wrap| {
                wrap.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .right(px(3.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(s.accent),
                )
            });

        let header = h_flex()
            .w_full()
            .px(px(14.0))
            .pt(px(10.0))
            .pb(px(4.0))
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child("SAIO"),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(filter_btn)
                    .child(
                        Button::new("sidebar-search-btn")
                            .debug_selector(|| "sidebar-search-btn".into())
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::SEARCH)
                            .tooltip(locale.text("nav.sidebar.search").to_owned())
                            .when(search_open || searching, |b| {
                                b.bg(s.active_row).text_color(s.text)
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                if app.sidebar_search_open {
                                    app.close_sidebar_search(window, cx);
                                } else {
                                    app.open_sidebar_search(window, cx);
                                }
                            })),
                    ),
            );

        // Optional inline search input right below the sidebar header.
        let search_bar = search_input.map(|input| {
            h_flex()
                .id("sidebar-search-bar")
                .w_full()
                .px(px(10.0))
                .pb(px(6.0))
                .child(
                    h_flex()
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border_strong)
                        .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&input)
                                    .xsmall()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                        )
                        .when(!search_query.is_empty(), |row| {
                            row.child(
                                Button::new("sidebar-search-clear")
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.sidebar_search_query.clear();
                                        app.sidebar_search_cache = None;
                                        if let Some((inp, _)) = &app.sidebar_search_input {
                                            inp.update(cx, |st, cx| {
                                                st.set_value("", window, cx);
                                                st.focus(window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
        });

        // 1. Top global navigation: New conversation + Add project + Inbox.
        let top_nav = v_flex()
            .w_full()
            .px(px(8.0))
            .pt(px(4.0))
            .pb(px(8.0))
            .gap(px(2.0))
            .child({
                let target_root = active_open_root.clone();
                let enabled = target_root.is_some();
                h_flex()
                    .id("sidebar-new-thread")
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .gap(px(8.0))
                    .bg(if new_thread_active {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .when(enabled, |row| {
                        row.cursor_pointer()
                            .hover(|st| {
                                st.bg(if new_thread_active {
                                    s.active_row
                                } else {
                                    s.hover
                                })
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(root) = target_root.clone() {
                                    app.open_new_thread(root, cx);
                                }
                            }))
                    })
                    .child(
                        Icon::new(theme::icon::PLUS)
                            .xsmall()
                            .text_color(if !enabled {
                                s.muted
                            } else if new_thread_active {
                                s.text
                            } else {
                                s.secondary
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(if new_thread_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if !enabled {
                                s.muted
                            } else if new_thread_active {
                                s.text
                            } else {
                                s.secondary
                            })
                            .truncate()
                            .child(locale.text("nav.new_thread").to_owned()),
                    )
            })
            .child(
                h_flex()
                    .id("sidebar-add-project")
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.prompt_add_project(window, cx);
                    }))
                    .child(
                        Icon::new(theme::icon::FOLDER_OPEN)
                            .xsmall()
                            .text_color(s.secondary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(s.secondary)
                            .truncate()
                            .child(locale.text("nav.add_project").to_owned()),
                    ),
            )
            .child(
                h_flex()
                    .id("sidebar-inbox")
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(if in_inbox {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(if in_inbox { s.active_row } else { s.hover }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_inbox(cx);
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::new(theme::icon::INBOX)
                                    .xsmall()
                                    .text_color(if in_inbox { s.text } else { s.secondary }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(if in_inbox {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if in_inbox { s.text } else { s.secondary })
                                    .truncate()
                                    .child(locale.text("nav.inbox").to_owned()),
                            ),
                    )
                    .when(fleet_attention > 0, |row| {
                        row.child(theme::tone_chip(
                            Tone::Warning,
                            fleet_attention.to_string(),
                            cx,
                        ))
                    })
                    .when(fleet_attention == 0 && fleet_running > 0, |row| {
                        row.child(theme::status_dot(Tone::Success, cx))
                    }),
            )
            .child(
                h_flex()
                    .id("sidebar-skills")
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(if in_skills {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(if in_skills { s.active_row } else { s.hover }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_skills(cx);
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::new(theme::icon::SKILLS)
                                    .xsmall()
                                    .text_color(if in_skills { s.text } else { s.secondary }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(if in_skills {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if in_skills { s.text } else { s.secondary })
                                    .truncate()
                                    .child(locale.text("nav.skills").to_owned()),
                            ),
                    )
                    .when_some(skills_badge, |row, label| {
                        row.child(theme::mono_chip(label, cx))
                    }),
            );

        // 2. Scrollable Claude/Codex middle area: expandable Projects + collapsible Recents.
        let query_lower = search_query.to_lowercase();
        let mut projects_list = v_flex().w_full().gap(px(4.0));
        for (idx, entry) in self.projects.iter().enumerate() {
            let root = entry.root.clone();
            let name = entry.name();
            let is_selected = !in_global && selected_root.as_ref() == Some(&root);
            let is_project = matches!(entry.mode, Mode::Project(_));
            let is_opening = matches!(entry.mode, Mode::Opening(_));
            let is_closing = matches!(entry.mode, Mode::Closing(_));
            let status = entry.status(locale).map(str::to_owned);
            let expanded = entry.expanded;
            let live = entry.live;
            let attention = entry.attention_count;
            let tab = entry.tab;
            let shown_thread = entry.screens.threads.shown_thread_id().map(str::to_owned);

            let (proj_threads, proj_total, proj_loaded): (Vec<SidebarRecentsRow>, usize, usize) =
                if !is_project {
                    (Vec::new(), 0, 0)
                } else if searching {
                    let matching: Vec<SidebarRecentsRow> = recents_rows
                        .iter()
                        .filter(|r| r.project_root == root)
                        .cloned()
                        .collect();
                    let n = matching.len();
                    (matching, n, n)
                } else {
                    let (src, total) = if filter == SidebarThreadFilter::Archived {
                        (
                            &entry.sidebar_archived_threads,
                            entry.sidebar_total_archived_threads,
                        )
                    } else {
                        (&entry.sidebar_threads, entry.sidebar_total_threads)
                    };
                    let loaded = src.len();
                    let rows = src
                        .iter()
                        .filter(|th| {
                            matches_sidebar_filter(
                                filter,
                                th.status,
                                th.archived,
                                th.has_guide,
                                th.attention_count,
                            )
                        })
                        .map(|th| SidebarRecentsRow {
                            project_root: root.clone(),
                            project_name: name.clone(),
                            id: th.id.clone(),
                            title: th.title.clone(),
                            profile_name: th.profile_name.clone(),
                            status: th.status,
                            archived: th.archived,
                            has_guide: th.has_guide,
                            updated_at: th.updated_at.clone(),
                            attention_count: th.attention_count,
                            snippet: None,
                        })
                        .collect();
                    (rows, total, loaded)
                };

            if searching && !name.to_lowercase().contains(&query_lower) && proj_threads.is_empty() {
                continue;
            }

            let show_project_chats =
                is_project && (expanded || (searching && !proj_threads.is_empty()));
            let proj_threads_expanded = entry.sidebar_threads_expanded || searching;

            let root_toggle = root.clone();
            let root_select = root.clone();
            let root_new = root.clone();
            let root_new_btn = root.clone();
            let root_close = root.clone();
            let root_menu = root.clone();
            let menu_handle = app_handle.clone();
            let menu_labels = [
                (
                    Tab::Tasks,
                    theme::icon::CHECK_CIRCLE,
                    locale.text("nav.tasks"),
                ),
                (Tab::Runs, theme::icon::PLAY, locale.text("runs.title")),
                (
                    Tab::Settings,
                    theme::icon::SETTINGS,
                    locale.text("nav.project_settings"),
                ),
            ];
            let new_thread_label = locale.text("nav.new_thread").to_owned();
            let close_project_label = locale.text("nav.close_project").to_owned();

            let mut block = v_flex().w_full().gap(px(2.0)).child(
                h_flex()
                    .id(("project-row", idx))
                    .w_full()
                    .h(px(30.0))
                    .px(px(6.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .bg(if is_selected {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(if is_selected { s.active_row } else { s.hover }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .items_center()
                            .gap(px(4.0))
                            .when(is_project, |row| {
                                let chevron = if show_project_chats {
                                    theme::icon::CHEVRON_DOWN
                                } else {
                                    theme::icon::CHEVRON_RIGHT
                                };
                                row.child(
                                    div()
                                        .id(("project-expand", idx))
                                        .debug_selector(|| format!("project-expand-{idx}"))
                                        .size(px(20.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|st| st.bg(s.elevated))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(i) = app.entry_index(&root_toggle) {
                                                app.projects[i].expanded =
                                                    !app.projects[i].expanded;
                                                cx.notify();
                                            }
                                        }))
                                        .child(Icon::new(chevron).xsmall().text_color(s.muted)),
                                )
                            })
                            .child(
                                h_flex()
                                    .id(("project-select", idx))
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if !is_closing {
                                            app.global_view = GlobalView::Project;
                                            if app.selected.as_ref() == Some(&root_select) {
                                                if let Some(i) = app.entry_index(&root_select) {
                                                    app.projects[i].expanded =
                                                        !app.projects[i].expanded;
                                                }
                                            } else {
                                                app.select(root_select.clone());
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    .child(if is_opening {
                                        Spinner::new().xsmall().into_any_element()
                                    } else {
                                        Icon::new(if show_project_chats {
                                            theme::icon::FOLDER_OPEN
                                        } else {
                                            theme::icon::FOLDER
                                        })
                                        .xsmall()
                                        .text_color(if is_selected { s.text } else { s.muted })
                                        .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_weight(if is_selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if is_closing {
                                                s.muted
                                            } else if is_selected {
                                                s.text
                                            } else {
                                                s.secondary
                                            })
                                            .truncate()
                                            .child(name),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .when(!show_project_chats && attention > 0, |row| {
                                row.child(theme::status_dot(Tone::Warning, cx))
                            })
                            .when(!show_project_chats && attention == 0 && live, |row| {
                                row.child(theme::status_dot(Tone::Info, cx))
                            })
                            .when(is_project && show_project_chats, |row| {
                                row.child(
                                    Button::new(("project-new-thread", idx))
                                        .ghost()
                                        .xsmall()
                                        .icon(theme::icon::PLUS)
                                        .tooltip(locale.text("nav.new_thread").to_owned())
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.open_new_thread(root_new_btn.clone(), cx);
                                        })),
                                )
                            })
                            .when(is_project, |row| {
                                let r_new = root_new.clone();
                                let r_close = root_close.clone();
                                row.child(
                                    Button::new(("project-menu", idx))
                                        .debug_selector(|| format!("project-menu-{idx}"))
                                        .ghost()
                                        .xsmall()
                                        .icon(theme::icon::MORE)
                                        .tooltip(locale.text("nav.project_menu").to_owned())
                                        .dropdown_menu(move |mut menu, _, _| {
                                            // Keep Tasks / Runs / Project settings as items 1-3.
                                            for (tab, icon, label) in &menu_labels {
                                                let (handle, root, tab) =
                                                    (menu_handle.clone(), root_menu.clone(), *tab);
                                                menu = menu.item(
                                                    PopupMenuItem::new(label.to_owned())
                                                        .icon(icon.clone())
                                                        .on_click(move |_, window, cx| {
                                                            handle.update(cx, |app, cx| {
                                                                app.open_project_tab(
                                                                    root.clone(),
                                                                    tab,
                                                                    cx,
                                                                );
                                                                let focus = app.focus_handle();
                                                                window.focus(&focus, cx);
                                                            });
                                                        }),
                                                );
                                            }
                                            let h_new = menu_handle.clone();
                                            let rn = r_new.clone();
                                            let h_close = menu_handle.clone();
                                            let rc = r_close.clone();
                                            menu.separator()
                                                .item(
                                                    PopupMenuItem::new(new_thread_label.clone())
                                                        .icon(theme::icon::PLUS)
                                                        .on_click(move |_, window, cx| {
                                                            h_new.update(cx, |app, cx| {
                                                                app.open_new_thread(rn.clone(), cx);
                                                                let focus = app.focus_handle();
                                                                window.focus(&focus, cx);
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(close_project_label.clone())
                                                        .icon(theme::icon::CLOSE)
                                                        .on_click(move |_, _, cx| {
                                                            h_close.update(cx, |app, cx| {
                                                                app.request_project_close(
                                                                    rc.clone(),
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                        }),
                                )
                            })
                            .when(!is_project, |row| {
                                row.child(
                                    Button::new(("project-close", idx))
                                        .ghost()
                                        .xsmall()
                                        .icon(theme::icon::CLOSE)
                                        .tooltip(locale.text("nav.close_project").to_owned())
                                        .disabled(is_closing)
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.request_project_close(root_close.clone(), cx);
                                        })),
                                )
                            }),
                    ),
            );

            if let Some(status) = status
                && !is_project
            {
                block = block.child(
                    div()
                        .pl(px(30.0))
                        .pb(px(2.0))
                        .text_xs()
                        .text_color(s.muted)
                        .child(status),
                );
            }

            if show_project_chats {
                let mut chats = v_flex().w_full().pl(px(14.0)).gap(px(2.0));
                let visible_count = if proj_threads_expanded {
                    proj_threads.len()
                } else {
                    proj_threads.len().min(SIDEBAR_RUNS_PREVIEW)
                };

                if proj_threads.is_empty() {
                    let empty_key = if searching || has_active_filter {
                        "nav.sidebar.no_matches"
                    } else {
                        "nav.sidebar.empty_recents"
                    };
                    chats = chats.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text(empty_key).to_owned()),
                    );
                } else {
                    for (t_idx, th) in proj_threads.iter().take(visible_count).enumerate() {
                        let th_active = is_selected
                            && tab == Tab::Threads
                            && shown_thread.as_deref() == Some(th.id.as_str());
                        let tone = ui::threads::thread_tone(th.status);
                        let indicator: AnyElement = if th.status == ThreadStatus::Running {
                            Spinner::new().xsmall().into_any_element()
                        } else {
                            theme::status_dot(tone, cx).into_any_element()
                        };
                        let title = if th.title.is_empty() {
                            locale.text("threads.untitled").to_owned()
                        } else {
                            th.title.clone()
                        };
                        let r_open = root.clone();
                        let tid = th.id.clone();
                        let sub = th.snippet.clone().or_else(|| {
                            th.archived
                                .then(|| locale.text("threads.status.archived").to_owned())
                        });

                        chats = chats.child(
                            h_flex()
                                .id(SharedString::from(format!("sidebar-thread-{idx}-{t_idx}")))
                                .w_full()
                                .min_h(px(28.0))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .bg(if th_active {
                                    s.active_row
                                } else {
                                    hsla(0.0, 0.0, 0.0, 0.0)
                                })
                                .hover(|st| st.bg(if th_active { s.active_row } else { s.hover }))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.open_thread(r_open.clone(), tid.clone(), cx);
                                }))
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_start()
                                        .gap(px(8.0))
                                        .child(div().pt(px(4.0)).child(indicator))
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap(px(1.0))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(if th_active {
                                                            FontWeight::MEDIUM
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if th_active {
                                                            s.text
                                                        } else {
                                                            s.secondary
                                                        })
                                                        .truncate()
                                                        .child(title),
                                                )
                                                .when_some(sub, |col, text| {
                                                    col.child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(s.muted)
                                                            .truncate()
                                                            .child(text),
                                                    )
                                                }),
                                        ),
                                )
                                .when(th.attention_count > 0, |row| {
                                    row.child(theme::tone_chip(
                                        Tone::Warning,
                                        th.attention_count.to_string(),
                                        cx,
                                    ))
                                }),
                        );
                    }
                }

                if !searching && proj_threads.len() > SIDEBAR_RUNS_PREVIEW {
                    let r_more = root.clone();
                    let toggle_label = if proj_threads_expanded {
                        locale.text("nav.show_less").to_owned()
                    } else {
                        locale.format(
                            "nav.see_all",
                            &[("count", &proj_total.max(proj_threads.len()).to_string())],
                        )
                    };
                    chats = chats.child(
                        div()
                            .id(("sidebar-threads-toggle", idx))
                            .w_full()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(|st| st.bg(s.hover))
                            .text_xs()
                            .text_color(s.muted)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_more) {
                                    app.projects[i].sidebar_threads_expanded =
                                        !app.projects[i].sidebar_threads_expanded;
                                    cx.notify();
                                }
                            }))
                            .child(toggle_label),
                    );
                }

                if !searching && proj_total > proj_loaded {
                    let r_older = root.clone();
                    chats = chats.child(
                        div()
                            .id(("sidebar-threads-older", idx))
                            .w_full()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(|st| st.bg(s.hover))
                            .text_xs()
                            .text_color(s.muted)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_older) {
                                    app.projects[i].sidebar_threads_limit += SIDEBAR_RUNS_PAGE;
                                    app.projects[i].refresh_summary(app.locale);
                                    app.bump_search_revision();
                                    cx.notify();
                                }
                            }))
                            .child(locale.text("nav.show_older_threads").to_owned()),
                    );
                }

                block = block.child(chats);
            }

            projects_list = projects_list.child(block);
        }

        // Recents section header (matching `Recents >   •` in the reference screenshot).
        let recents_has_attention = recents_rows
            .iter()
            .any(|r| r.attention_count > 0 || r.status == ThreadStatus::AwaitingApproval);
        let recents_has_running = recents_rows
            .iter()
            .any(|r| r.status == ThreadStatus::Running);
        let recents_chevron = if recents_collapsed {
            theme::icon::CHEVRON_RIGHT
        } else {
            theme::icon::CHEVRON_DOWN
        };

        let recents_header = h_flex()
            .id("sidebar-recents-toggle")
            .debug_selector(|| "sidebar-recents-toggle".into())
            .w_full()
            .px(px(10.0))
            .pt(px(14.0))
            .pb(px(6.0))
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(|app, _, _, cx| {
                app.set_recents_collapsed(!app.recents_collapsed);
                cx.notify();
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.muted)
                            .child(locale.text("nav.recents").to_owned()),
                    )
                    .child(Icon::new(recents_chevron).xsmall().text_color(s.muted)),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_shrink_0()
                    .when(recents_has_attention, |row| {
                        row.child(theme::status_dot(Tone::Warning, cx))
                    })
                    .when(!recents_has_attention && recents_has_running, |row| {
                        row.child(theme::status_dot(Tone::Info, cx))
                    }),
            );

        let mut recents_body = v_flex().w_full().gap(px(2.0));
        if !recents_collapsed {
            let visible_count = if recents_expanded {
                recents_rows.len()
            } else {
                recents_rows.len().min(SIDEBAR_RUNS_PREVIEW)
            };
            let show_project_tag = scope == SidebarScope::AllProjects || searching;

            if recents_rows.is_empty() {
                let empty_key = if searching || has_active_filter {
                    "nav.sidebar.no_matches"
                } else {
                    "nav.sidebar.empty_recents"
                };
                recents_body = recents_body.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text(empty_key).to_owned()),
                );
            } else {
                for (r_idx, row) in recents_rows.iter().take(visible_count).enumerate() {
                    let th_active = !in_global
                        && selected_root.as_ref() == Some(&row.project_root)
                        && self.entry(&row.project_root).is_some_and(|e| {
                            e.tab == Tab::Threads
                                && e.screens.threads.shown_thread_id() == Some(row.id.as_str())
                        });
                    let tone = ui::threads::thread_tone(row.status);
                    let indicator: AnyElement = if row.status == ThreadStatus::Running {
                        Spinner::new().xsmall().into_any_element()
                    } else {
                        theme::status_dot(tone, cx).into_any_element()
                    };
                    let title = if row.title.is_empty() {
                        locale.text("threads.untitled").to_owned()
                    } else {
                        row.title.clone()
                    };
                    let r_open = row.project_root.clone();
                    let tid = row.id.clone();
                    let secondary = match (&row.snippet, show_project_tag, row.archived) {
                        (Some(snippet), true, _) => {
                            Some(format!("{} · {snippet}", row.project_name))
                        }
                        (Some(snippet), false, _) => Some(snippet.clone()),
                        (None, true, true) => Some(format!(
                            "{} · {}",
                            row.project_name,
                            locale.text("threads.status.archived")
                        )),
                        (None, true, false) => Some(row.project_name.clone()),
                        (None, false, true) => {
                            Some(locale.text("threads.status.archived").to_owned())
                        }
                        (None, false, false) => None,
                    };

                    recents_body = recents_body.child(
                        h_flex()
                            .id(("sidebar-recent-thread", r_idx))
                            .w_full()
                            .min_h(px(28.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .bg(if th_active {
                                s.active_row
                            } else {
                                hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .hover(|st| st.bg(if th_active { s.active_row } else { s.hover }))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.open_thread(r_open.clone(), tid.clone(), cx);
                            }))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_start()
                                    .gap(px(8.0))
                                    .child(div().pt(px(4.0)).child(indicator))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(if th_active {
                                                        FontWeight::MEDIUM
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(if th_active {
                                                        s.text
                                                    } else {
                                                        s.secondary
                                                    })
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .when_some(secondary, |col, sub| {
                                                col.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(s.muted)
                                                        .truncate()
                                                        .child(sub),
                                                )
                                            }),
                                    ),
                            )
                            .when(row.attention_count > 0, |r| {
                                r.child(theme::tone_chip(
                                    Tone::Warning,
                                    row.attention_count.to_string(),
                                    cx,
                                ))
                            }),
                    );
                }

                if !searching && recents_rows.len() > SIDEBAR_RUNS_PREVIEW {
                    let toggle_label = if recents_expanded {
                        locale.text("nav.show_less").to_owned()
                    } else {
                        locale.format(
                            "nav.see_all",
                            &[("count", &recents_total.max(recents_rows.len()).to_string())],
                        )
                    };
                    recents_body = recents_body.child(
                        div()
                            .id("sidebar-recents-more")
                            .w_full()
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(|st| st.bg(s.hover))
                            .text_xs()
                            .text_color(s.muted)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.recents_expanded = !app.recents_expanded;
                                cx.notify();
                            }))
                            .child(toggle_label),
                    );
                }
            }

            if !searching && recents_total > recents_loaded {
                recents_body = recents_body.child(
                    div()
                        .id("sidebar-recents-older")
                        .debug_selector(|| "sidebar-recents-older".into())
                        .w_full()
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .text_xs()
                        .text_color(s.muted)
                        .on_click(cx.listener(|app, _, _, cx| {
                            let loc = app.locale;
                            let sel = app.selected.clone();
                            let sc = app.sidebar_scope;
                            for entry in &mut app.projects {
                                if sc == SidebarScope::SelectedProject
                                    && sel.as_ref() != Some(&entry.root)
                                {
                                    continue;
                                }
                                entry.sidebar_threads_limit += SIDEBAR_RUNS_PAGE;
                                entry.refresh_summary(loc);
                            }
                            app.bump_search_revision();
                            cx.notify();
                        }))
                        .child(locale.text("nav.show_older_threads").to_owned()),
                );
            }
        }

        // 3. Pinned bottom footer: App Settings.
        let settings_active = self.global_view == GlobalView::Settings;

        let footer = v_flex()
            .w_full()
            .border_t_1()
            .border_color(s.border)
            .p(px(8.0))
            .gap(px(2.0))
            .child(
                h_flex()
                    .id("sidebar-settings")
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(if settings_active {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| {
                        st.bg(if settings_active {
                            s.active_row
                        } else {
                            s.hover
                        })
                    })
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_app_settings(cx);
                    }))
                    .child(
                        Icon::new(theme::icon::SETTINGS)
                            .xsmall()
                            .text_color(if settings_active { s.text } else { s.muted }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(if settings_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if settings_active { s.text } else { s.secondary })
                            .truncate()
                            .child(locale.text("nav.settings").to_owned()),
                    ),
            );

        let projects_header = div()
            .w_full()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(s.muted)
            .child(locale.text("nav.projects").to_owned());

        v_flex()
            .size_full()
            .bg(s.sidebar)
            .border_r_1()
            .border_color(s.border)
            .child(header)
            .when_some(search_bar, |col, bar| col.child(bar))
            .child(top_nav)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(8.0))
                    .pb(px(12.0))
                    .child(
                        v_flex()
                            .w_full()
                            .child(projects_header)
                            .child(projects_list)
                            .child(recents_header)
                            .child(recents_body),
                    ),
            )
            .child(footer)
            .into_any_element()
    }

    fn render_sidebar_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let in_inbox = self.global_view == GlobalView::Inbox;
        let in_skills = self.global_view == GlobalView::Skills;
        let in_global = self.global_view != GlobalView::Project;
        let (fleet_running, fleet_attention) = self.fleet_summary();
        let current = self.current();
        let current_name = current.map(ProjectEntry::name);
        let current_status = current.and_then(|e| e.status(locale)).map(str::to_owned);
        let current_open = current.is_some_and(|e| matches!(e.mode, Mode::Project(_)));
        let initial = current_name
            .as_deref()
            .and_then(|name| name.trim().chars().next())
            .map(|c| c.to_uppercase().next().unwrap_or(c).to_string());
        let project_tip = match (&current_name, &current_status) {
            (Some(name), Some(status)) => format!("{name} · {status}"),
            (Some(name), None) => format!("{name} · {}", locale.text("nav.workspaces")),
            (None, _) => locale.text("nav.workspaces").to_owned(),
        };

        let projects_snapshot: Vec<(PathBuf, String, Option<String>, bool, bool)> = self
            .projects
            .iter()
            .map(|e| {
                (
                    e.root.clone(),
                    e.name(),
                    e.status(locale).map(str::to_owned),
                    self.selected.as_ref() == Some(&e.root),
                    !matches!(e.mode, Mode::Closing(_)),
                )
            })
            .collect();
        let app_handle = cx.entity().clone();
        let empty_label = locale.text("nav.empty_projects").to_owned();

        let project_trigger = match initial {
            Some(letter) => Button::new("rail-project-menu")
                .ghost()
                .w(px(32.0))
                .h(px(32.0))
                .px_0()
                .overflow_hidden()
                .rounded(px(8.0))
                .bg(if current_open {
                    s.active_row
                } else {
                    s.elevated
                })
                .border_1()
                .border_color(s.border_strong)
                .text_color(if current_open { s.text } else { s.secondary })
                .font_weight(FontWeight::SEMIBOLD)
                .label(letter)
                .tooltip(project_tip),
            None => Button::new("rail-project-menu")
                .ghost()
                .icon(theme::icon::FOLDER)
                .tooltip(project_tip),
        };

        let divider = || div().my(px(4.0)).w(px(24.0)).h(px(1.0)).bg(s.border);

        let inbox_btn = div()
            .relative()
            .child(
                Button::new("rail-inbox")
                    .ghost()
                    .icon(theme::icon::INBOX)
                    .tooltip(locale.text("nav.inbox").to_owned())
                    .selected(in_inbox)
                    .when(in_inbox, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_inbox(cx);
                    })),
            )
            .when(fleet_attention > 0 || fleet_running > 0, |wrap| {
                let tone = if fleet_attention > 0 {
                    Tone::Warning
                } else {
                    Tone::Success
                };
                wrap.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .child(theme::status_dot(tone, cx)),
                )
            });

        let mut rail = v_flex()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(s.sidebar)
            .border_r_1()
            .border_color(s.border)
            .py(px(10.0))
            .items_center()
            .gap(px(4.0))
            .child(inbox_btn)
            .child(
                Button::new("rail-skills")
                    .ghost()
                    .icon(theme::icon::SKILLS)
                    .tooltip(locale.text("nav.skills").to_owned())
                    .selected(in_skills)
                    .when(in_skills, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.open_skills(cx);
                    })),
            )
            .child(
                Button::new("rail-search")
                    .ghost()
                    .icon(theme::icon::SEARCH)
                    .tooltip(locale.text("nav.sidebar.search").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.open_sidebar_search(window, cx);
                    })),
            )
            .child(divider())
            .child(project_trigger.dropdown_menu(move |mut menu, _, _| {
                if projects_snapshot.is_empty() {
                    return menu.label(empty_label.clone());
                }
                for (root, name, status, selected, enabled) in &projects_snapshot {
                    let label = match status {
                        Some(st) => format!("{name} · {st}"),
                        None => name.clone(),
                    };
                    let handle = app_handle.clone();
                    let root = root.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(*selected)
                            .disabled(!enabled)
                            .on_click(move |_, window, cx| {
                                handle.update(cx, |app, cx| {
                                    app.global_view = GlobalView::Project;
                                    app.select(root.clone());
                                    let focus = app.focus_handle();
                                    window.focus(&focus, cx);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            }))
            .child(
                Button::new("rail-add-project")
                    .ghost()
                    .icon(theme::icon::PLUS)
                    .tooltip(locale.text("nav.add_project").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.prompt_add_project(window, cx);
                    })),
            );

        if let Some(entry) = self
            .current()
            .filter(|e| matches!(e.mode, Mode::Project(_)))
        {
            let root = entry.root.clone();
            let tab = entry.tab;
            let run_live = entry.run_live;
            let run_attention = entry.run_attention;
            let thread_live = entry.thread_live;
            let thread_attention = entry.thread_attention;

            rail = rail.child(divider());
            for (item_tab, icon, key, item_live, item_attention) in [
                (
                    Tab::Threads,
                    theme::icon::PLUS,
                    "nav.new_thread",
                    thread_live,
                    thread_attention,
                ),
                (Tab::Tasks, theme::icon::CHECK_CIRCLE, "nav.tasks", false, 0),
                (
                    Tab::Runs,
                    theme::icon::PLAY,
                    "runs.title",
                    run_live,
                    run_attention,
                ),
            ] {
                let selected = !in_global && tab == item_tab;
                let mut tip = locale.text(key).to_owned();
                if item_attention > 0 {
                    tip = format!("{tip}: {}", locale.text("runs.status.awaiting_approval"));
                } else if item_live {
                    tip = format!("{tip}: {}", locale.text("runs.status.running"));
                }
                let root = root.clone();
                let id = SharedString::from(format!("rail-{item_tab:?}"));
                let btn = Button::new(id)
                    .ghost()
                    .icon(icon)
                    .tooltip(tip)
                    .selected(selected)
                    .when(selected, |b| b.bg(s.active_row).text_color(s.text))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.global_view = GlobalView::Project;
                        if let Some(i) = app.entry_index(&root) {
                            app.projects[i].tab = item_tab;
                            if item_tab == Tab::Threads {
                                app.projects[i].screens.threads.open_new();
                            }
                            cx.notify();
                        }
                    }));

                rail = rail.child(div().relative().child(btn).when(
                    item_attention > 0 || item_live,
                    |wrap| {
                        let tone = if item_attention > 0 {
                            Tone::Warning
                        } else {
                            Tone::Success
                        };
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .child(theme::status_dot(tone, cx)),
                        )
                    },
                ));
            }
        }

        let settings_selected = self.global_view == GlobalView::Settings;
        rail = rail.child(div().flex_1()).child(
            Button::new("rail-settings")
                .ghost()
                .icon(theme::icon::SETTINGS)
                .tooltip(locale.text("nav.settings").to_owned())
                .selected(settings_selected)
                .when(settings_selected, |b| b.bg(s.active_row).text_color(s.text))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_app_settings(cx);
                })),
        );

        rail.into_any_element()
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_recents_probe();
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let recents: Vec<(PathBuf, String)> = self
            .valid_recents()
            .iter()
            .map(|r| (PathBuf::from(&r.path), r.name.clone()))
            .take(5)
            .collect();

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(32.0))
            .child(
                v_flex()
                    .w(px(500.0))
                    .max_w(px(520.0))
                    .gap(px(20.0))
                    .child(theme::empty_state(
                        theme::icon::FOLDER_OPEN,
                        locale.text("nav.welcome_title").to_owned(),
                        locale.text("nav.welcome_body").to_owned(),
                        Some(
                            Button::new("welcome-add-project")
                                .primary()
                                .icon(theme::icon::PLUS)
                                .label(locale.text("nav.add_project").to_owned())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.prompt_add_project(window, cx);
                                }))
                                .into_any_element(),
                        ),
                        cx,
                    ))
                    .when(!recents.is_empty(), |col| {
                        let mut rows = v_flex()
                            .w_full()
                            .rounded(px(theme::CARD_RADIUS))
                            .bg(s.surface)
                            .border_1()
                            .border_color(s.border)
                            .overflow_hidden();
                        for (idx, (path, name)) in recents.into_iter().enumerate() {
                            let display = path.display().to_string();
                            rows = rows.child(
                                h_flex()
                                    .id(("welcome-recent", idx))
                                    .w_full()
                                    .px(px(14.0))
                                    .py(px(12.0))
                                    .when(idx > 0, |el| el.border_t_1().border_color(s.border))
                                    .hover(|st| st.bg(s.hover))
                                    .cursor_pointer()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.start_open_project(path.clone(), cx);
                                    }))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                Icon::new(theme::icon::FOLDER)
                                                    .small()
                                                    .text_color(s.muted),
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(s.text)
                                                            .truncate()
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(s.muted)
                                                            .truncate()
                                                            .child(display),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        Icon::new(theme::icon::CHEVRON_RIGHT)
                                            .xsmall()
                                            .text_color(s.muted),
                                    ),
                            );
                        }
                        col.child(
                            v_flex()
                                .w_full()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.muted)
                                        .child(locale.text("nav.recent_projects").to_owned()),
                                )
                                .child(rows),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.global_view == GlobalView::Inbox {
            return ui::inbox::render(self, window, cx);
        }
        if self.global_view == GlobalView::Skills {
            return ui::skills::render(self, window, cx);
        }
        if self.global_view == GlobalView::Settings {
            return ui::app_settings::render(self, cx);
        }
        if self.global_view == GlobalView::ReleaseNotes {
            return ui::release_notes::render(self, cx);
        }
        let Some(index) = self.current_index() else {
            return self.render_welcome(cx);
        };
        let s = theme::surfaces(cx);
        let locale = self.locale;

        match &self.projects[index].mode {
            Mode::Opening(worker) => {
                let label = locale.text(if worker.creating {
                    "nav.project_creating"
                } else {
                    "nav.project_opening"
                });
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(label.to_owned()),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Setup => return ui::setup::render(self, index, window, cx),
            Mode::Unavailable(error) => {
                let name = self.projects[index].name();
                let path = self.projects[index].root.display().to_string();
                let root = self.projects[index].root.clone();
                let err_text = ui::error_text(locale, error);
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .p(px(32.0))
                    .child(
                        theme::card(cx)
                            .w(px(500.0))
                            .max_w(px(540.0))
                            .gap(px(14.0))
                            .child(
                                v_flex()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(18.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(s.text)
                                            .child(name),
                                    )
                                    .child(theme::mono_chip(path, cx)),
                            )
                            .child(theme::notice(Tone::Danger, err_text, cx))
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child({
                                        let root_remove = root.clone();
                                        Button::new("unavailable-remove")
                                            .secondary()
                                            .label(locale.text("nav.remove_project").to_owned())
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.request_project_close(root_remove.clone(), cx);
                                            }))
                                    })
                                    .child({
                                        let root_retry = root.clone();
                                        Button::new("unavailable-retry")
                                            .primary()
                                            .icon(theme::icon::REFRESH)
                                            .label(locale.text("nav.retry_project").to_owned())
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(idx) = app.entry_index(&root_retry) {
                                                    app.start_retry_project(idx, cx);
                                                }
                                            }))
                                    }),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Closing(_) => {
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(locale.text("nav.project_closing").to_owned()),
                            ),
                    )
                    .into_any_element();
            }
            Mode::Project(_) => {}
        }

        let tab = self.projects[index].tab;
        if self.projects[index].drawn != Some(tab) {
            if tab == Tab::Runs {
                self.projects[index].screens.runs.entered();
            } else if tab == Tab::Threads {
                self.projects[index].screens.threads.refresh();
            }
            self.projects[index].drawn = Some(tab);
        }

        match tab {
            Tab::Threads => ui::threads::render(self, index, window, cx),
            Tab::Tasks => ui::tasks::render(self, index, window, cx),
            Tab::Runs => ui::runs::render(self, index, window, cx),
            Tab::Settings => ui::settings::render(self, index, window, cx),
        }
    }

    /// VS Code-style accent `Update` button in the right-hand title bar cluster.
    fn render_titlebar_update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.update_state.shows_titlebar_button() {
            return None;
        }
        let s = theme::surfaces(cx);
        let locale = self.locale;
        let label = match &self.update_state {
            UpdateState::Downloading {
                downloaded, total, ..
            } => {
                if let Some(pct) = total
                    .filter(|t| *t > 0)
                    .map(|t| ((*downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as u8)
                {
                    format!("{pct}%")
                } else {
                    locale.text("update.button_updating").to_owned()
                }
            }
            UpdateState::Verifying(_) => locale.text("update.button_updating").to_owned(),
            _ => locale.text("update.button").to_owned(),
        };

        Some(
            div()
                .id("titlebar-update-btn")
                .debug_selector(|| "titlebar-update-btn".into())
                .occlude()
                .h(px(22.0))
                .px(px(10.0))
                .rounded(px(4.0))
                .bg(s.accent)
                .hover(|st| st.opacity(0.9))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xFFFFFF))
                .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                    if app.update_button_hovered != *hovered {
                        app.update_button_hovered = *hovered;
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|app, _, _, cx| match app.update_state.clone() {
                    UpdateState::Available(release) => {
                        app.download_update(release, cx);
                    }
                    UpdateState::ReadyToRestart(_) => {
                        app.request_restart_to_update(cx);
                    }
                    UpdateState::ManualInstallRequired(_) => {
                        app.open_release_notes(cx);
                    }
                    _ => {
                        app.update_popover_pinned = !app.update_popover_pinned;
                        cx.notify();
                    }
                }))
                .child(label)
                .into_any_element(),
        )
    }

    /// Floating VS Code-style update hover card positioned directly below the title bar button.
    fn render_update_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open =
            self.update_button_hovered || self.update_card_hovered || self.update_popover_pinned;
        if !open || !self.update_state.shows_titlebar_button() {
            return None;
        }
        let release = self.update_state.release()?;
        let s = theme::surfaces(cx);
        let locale = self.locale;

        let heading = match &self.update_state {
            UpdateState::Available(_) => locale.text("update.available_title"),
            UpdateState::Downloading { .. } => locale.text("update.downloading_title"),
            UpdateState::Verifying(_) => locale.text("update.verifying"),
            UpdateState::ReadyToRestart(_) => locale.text("update.restart_title"),
            UpdateState::ManualInstallRequired(_) => locale.text("update.manual_install_title"),
            _ => locale.text("update.available_title"),
        };

        let current_line = locale.format(
            "update.current_version",
            &[("version", &update::current_version_label())],
        );
        let latest_line = locale.format(
            "update.latest_version",
            &[("version", &release.display_version())],
        );
        let released_line = if release.published_at.is_empty() {
            None
        } else {
            let formatted = update::format_release_date(&release.published_at, locale);
            Some(locale.format("update.released_on", &[("date", &formatted)]))
        };

        let progress_ratio = match &self.update_state {
            UpdateState::Downloading {
                downloaded,
                total: Some(total),
                ..
            } if *total > 0 => Some((*downloaded as f32 / *total as f32).clamp(0.0, 1.0)),
            _ => None,
        };

        let primary_action = match &self.update_state {
            UpdateState::Available(info) => {
                let rel = info.clone();
                Some(
                    Button::new("update-popover-download")
                        .debug_selector(|| "update-popover-download".into())
                        .primary()
                        .small()
                        .label(locale.text("update.download").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.download_update(rel.clone(), cx);
                        })),
                )
            }
            UpdateState::ReadyToRestart(_) => Some(
                Button::new("update-popover-restart")
                    .debug_selector(|| "update-popover-restart".into())
                    .primary()
                    .small()
                    .label(locale.text("update.restart_now").to_owned())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.request_restart_to_update(cx);
                    })),
            ),
            UpdateState::ManualInstallRequired(staged) => {
                let cmd = match &staged.apply_mode {
                    ApplyMode::ManualInstall { command_hint } => command_hint.clone(),
                    _ => staged.artifact_path.display().to_string(),
                };
                Some(
                    Button::new("update-popover-copy-cmd")
                        .debug_selector(|| "update-popover-copy-cmd".into())
                        .primary()
                        .small()
                        .icon(theme::icon::COPY)
                        .label(locale.text("update.copy_command").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                            app.toasts
                                .push(app.locale.text("common.copied"), Tone::Success);
                            app.dismiss_update_popover();
                            cx.notify();
                        })),
                )
            }
            _ => None,
        };

        // Top-right container with an invisible 8px top hover bridge overlapping the title bar
        // so moving the cursor from the `Update` pill into the card never drops hover.
        Some(
            div()
                .id("update-popover-wrapper")
                .debug_selector(|| "update-popover-wrapper".into())
                .absolute()
                .top(px(28.0))
                .right(px(12.0))
                .pt(px(8.0))
                .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                    if app.update_card_hovered != *hovered {
                        app.update_card_hovered = *hovered;
                        cx.notify();
                    }
                }))
                .child(
                    v_flex()
                        .id("update-popover-card")
                        .debug_selector(|| "update-popover-card".into())
                        .occlude()
                        .w(px(340.0))
                        .p(px(16.0))
                        .gap(px(14.0))
                        .rounded(px(10.0))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border_strong)
                        .shadow_xl()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading.to_owned()),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(14.0))
                                .child(ui::release_notes::brand_emblem(44.0, cx))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .child("SAIO"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(current_line),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(latest_line),
                                        )
                                        .when_some(released_line, |col, line| {
                                            col.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(s.muted)
                                                    .truncate()
                                                    .child(line),
                                            )
                                        }),
                                ),
                        )
                        .when_some(progress_ratio, |card, ratio| {
                            card.child(
                                div()
                                    .w_full()
                                    .h(px(4.0))
                                    .rounded_full()
                                    .bg(s.border)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded_full()
                                            .bg(s.accent),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .pt(px(2.0))
                                .child(
                                    Button::new("update-popover-release-notes")
                                        .debug_selector(|| "update-popover-release-notes".into())
                                        .secondary()
                                        .small()
                                        .label(locale.text("update.release_notes").to_owned())
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            app.open_release_notes(cx);
                                        })),
                                )
                                .when_some(primary_action, |row, btn| row.child(btn)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_close_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let project = self
            .project_close
            .as_ref()
            .and_then(|root| self.entry(root));
        let asking = match self.quit {
            Quit::Asking => true,
            Quit::Idle if project.is_some() => true,
            Quit::Stopping => false,
            Quit::Idle | Quit::Leaving => return None,
        };
        let s = theme::surfaces(cx);
        let overlay_bg = cx.theme().overlay;

        let card = if asking {
            let (title, body, action) = if let Some(entry) = project {
                (
                    self.locale
                        .format("nav.close_project_title", &[("name", &entry.name())]),
                    "nav.close_project_body",
                    "nav.stop_project",
                )
            } else {
                (
                    self.locale.text("nav.close_window_title").to_owned(),
                    "nav.close_window_body",
                    "nav.stop_window",
                )
            };
            theme::card(cx)
                .w(px(460.0))
                .gap(px(14.0))
                .shadow_xl()
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(self.locale.text(body).to_owned()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(s.border)
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("close-guard-stay")
                                .secondary()
                                .label(self.locale.text("runs.close.stay").to_owned())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.answer(Answer::Stay, cx);
                                })),
                        )
                        .child(
                            Button::new("close-guard-stop")
                                .danger()
                                .label(self.locale.text(action).to_owned())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.answer(Answer::Stop, cx);
                                })),
                        ),
                )
        } else {
            theme::card(cx).w(px(420.0)).shadow_xl().child(
                h_flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(Spinner::new().small())
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.text)
                            .child(self.locale.text("nav.window_closing").to_owned()),
                    ),
            )
        };

        Some(
            div()
                .id("close-guard-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(overlay_bg)
                .flex()
                .items_center()
                .justify_center()
                .when(asking, |backdrop| {
                    backdrop.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, _, _, cx| {
                            app.answer(Answer::Stay, cx);
                        }),
                    )
                })
                .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }
}

impl Render for SaioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_window_close && self.quit == Quit::Leaving {
            self.pending_window_close = false;
            window.remove_window();
            cx.quit();
        }
        if std::mem::take(&mut self.pending_activate) {
            window.activate_window();
            window.focus(&self.focus_handle, cx);
        }

        let title = self.window_title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        self.toasts.flush(window, cx);

        let s = theme::surfaces(cx);
        let resize_state = self
            .sidebar_resize
            .get_or_insert_with(|| cx.new(|_| ResizableState::default()))
            .clone();

        let title_bar = self.render_title_bar(window, cx);

        let main_area: AnyElement = if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            div().flex_1().bg(s.canvas).into_any_element()
        } else {
            let body = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(s.canvas)
                .child(self.render_body(window, cx));

            if self.sidebar_open {
                let sidebar = self.render_sidebar_expanded(window, cx);
                let initial_width = self.sidebar_width;
                let viewport_width: f32 = window.viewport_size().width.into();
                let app_handle = cx.entity().clone();
                h_resizable("saio-shell-split")
                    .with_state(&resize_state)
                    .on_resize(move |state, _window, cx| {
                        let st = state.read(cx);
                        if !st.is_resizing()
                            && let Some(first) = st.sizes().first()
                        {
                            let width: f32 = (*first).into();
                            app_handle.update(cx, |app, cx| {
                                if width < FOLD_THRESHOLD {
                                    app.set_sidebar_open(false);
                                } else {
                                    app.remember_sidebar_width(width, viewport_width);
                                }
                                cx.notify();
                            });
                        }
                    })
                    .child(
                        resizable_panel()
                            .size(px(initial_width))
                            .size_range(px(*SIDEBAR_RANGE.start())..px(*SIDEBAR_RANGE.end()))
                            .child(sidebar),
                    )
                    .child(resizable_panel().child(body))
                    .into_any_element()
            } else {
                let rail = self.render_sidebar_rail(cx);
                h_flex()
                    .size_full()
                    .child(rail)
                    .child(body)
                    .into_any_element()
            }
        };

        let update_popover = self.render_update_popover(cx);
        let palette_overlay = command_palette::render(self, window, cx);
        let close_overlay = self.render_close_overlay(cx);

        v_flex()
            .id("saio-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(s.canvas)
            .text_color(s.text)
            .on_action(cx.listener(|app, _: &OpenCommandPalette, window, cx| {
                if app.close_guard_active() {
                    return;
                }
                if app.palette.open {
                    app.close_palette(window, cx);
                } else {
                    app.open_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebar, _, cx| {
                if app.close_guard_active() {
                    return;
                }
                app.set_sidebar_open(!app.sidebar_open);
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &ToggleInspector, _, cx| {
                if app.close_guard_active() {
                    return;
                }
                app.set_inspector_open(!app.inspector_open);
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebarSearch, window, cx| {
                if app.close_guard_active() {
                    return;
                }
                if app.sidebar_open && app.sidebar_search_open {
                    app.close_sidebar_search(window, cx);
                } else {
                    app.open_sidebar_search(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &FindInThread, window, cx| {
                if app.close_guard_active() {
                    return;
                }
                if app.global_view == GlobalView::Project
                    && let Some(root) = app.selected.clone()
                    && let Some(idx) = app.entry_index(&root)
                    && app.projects[idx].tab == Tab::Threads
                    && app.projects[idx]
                        .screens
                        .threads
                        .shown_thread_id()
                        .is_some()
                {
                    ui::threads::toggle_thread_search(app, idx, window, cx);
                } else {
                    app.open_sidebar_search(window, cx);
                }
            }))
            .on_action(cx.listener(|app, _: &DismissOverlay, window, cx| {
                if app.palette.open {
                    app.close_palette(window, cx);
                } else if app.update_popover_pinned
                    || app.update_button_hovered
                    || app.update_card_hovered
                {
                    app.dismiss_update_popover();
                    cx.notify();
                } else if app.quit == Quit::Asking || app.project_close.is_some() {
                    app.answer(Answer::Stay, cx);
                    window.focus(&app.focus_handle, cx);
                } else if app.sidebar_search_open {
                    app.close_sidebar_search(window, cx);
                } else if app.global_view == GlobalView::Project
                    && let Some(root) = app.selected.clone()
                    && let Some(idx) = app.entry_index(&root)
                {
                    let tab = app.projects[idx].tab;
                    let settings_tab = app.projects[idx].settings_tab;
                    let was_file_picker =
                        tab == Tab::Threads && app.projects[idx].screens.threads.file_picker_open();
                    let handled = match tab {
                        Tab::Threads => app.projects[idx].screens.threads.dismiss_overlay(),
                        Tab::Tasks => app.projects[idx].screens.tasks.dismiss_overlay(),
                        Tab::Runs => app.projects[idx].screens.runs.dismiss_overlay(),
                        Tab::Settings if settings_tab == SettingsTab::Workflows => {
                            app.projects[idx].screens.workflows.dismiss_overlay()
                        }
                        Tab::Settings => false,
                    };
                    if handled {
                        if was_file_picker {
                            ui::threads::focus_active_composer(app, idx, window, cx);
                        } else {
                            window.focus(&app.focus_handle, cx);
                        }
                        cx.notify();
                    }
                }
            }))
            .child(title_bar)
            .child(div().flex_1().min_h_0().w_full().child(main_area))
            .when_some(update_popover, |root, overlay| root.child(overlay))
            .when_some(palette_overlay, |root, overlay| root.child(overlay))
            .when_some(close_overlay, |root, overlay| root.child(overlay))
    }
}

fn matches_sidebar_filter(
    filter: SidebarThreadFilter,
    status: ThreadStatus,
    archived: bool,
    has_guide: bool,
    attention_count: usize,
) -> bool {
    match filter {
        SidebarThreadFilter::All => true,
        SidebarThreadFilter::Active => !archived && status.is_active(),
        SidebarThreadFilter::Attention => {
            !archived && (attention_count > 0 || status == ThreadStatus::AwaitingApproval)
        }
        SidebarThreadFilter::Guided => !archived && has_guide,
        SidebarThreadFilter::Archived => archived,
    }
}

/// Shows Windows' native folder picker (`IFileOpenDialog`) on a dedicated STA thread without
/// cross-thread owner attachment, and sends the picked path before releasing COM objects or
/// calling `CoUninitialize()` so Shell namespace teardown never stalls project import.
#[cfg(all(target_os = "windows", not(test)))]
fn pick_folder_windows(
    prompt: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-folder-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }

            let dialog: Option<IFileOpenDialog> =
                unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };

            let (picked, item_guard) = unsafe {
                let options =
                    FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };

            let _ = tx.send(picked);
            wake.notify();

            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}

#[cfg(all(target_os = "windows", not(test)))]
fn pick_file_windows(
    prompt: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-file-open-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }
            let dialog: Option<IFileOpenDialog> =
                unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };
            let (picked, item_guard) = unsafe {
                let options =
                    FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };
            let _ = tx.send(picked);
            wake.notify();
            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}

#[cfg(all(target_os = "windows", not(test)))]
fn save_file_windows(
    prompt: String,
    default_name: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-file-save-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }
            let dialog: Option<IFileSaveDialog> =
                unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };
            let (picked, item_guard) = unsafe {
                let options = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_OVERWRITEPROMPT;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    let _ = dialog.SetFileName(&HSTRING::from(default_name.as_str()));
                    let _ = dialog.SetDefaultExtension(&HSTRING::from("md"));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };
            let _ = tx.send(picked);
            wake.notify();
            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use crate::project::{self, CreateRequest, tests::Scratch};
    use crate::run::Command;
    use crate::run::fake::{Scripted, Seed, seeded, wait};
    use crate::ui::Ctx;
    use crate::ui::runs::testkit::{flow_nodes, seed_runs};
    use core::prelude::v1::test;
    use gpui_kit::TestAppContext;
    use std::sync::atomic::Ordering;

    fn factory(fake: &Arc<Scripted>) -> BackendFactory {
        let fake = fake.clone();
        Arc::new(move |_| fake.clone())
    }

    fn init_test_app(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            bind_keys(cx);
        });
    }

    fn app_on(
        label: &str,
        fake: &Arc<Scripted>,
        cx: &mut TestAppContext,
    ) -> (Scratch, Entity<SaioApp>, String, String) {
        let Seed {
            dir,
            ws,
            task,
            flow,
            ..
        } = seeded(label, |profile| {
            let mut a = FlowNode::new("a", NodeKind::Agent);
            a.profile_id = Some(profile.into());
            let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
            gate.depends_on = vec!["a".into()];
            let mut b = FlowNode::new("b", NodeKind::Agent);
            b.profile_id = Some(profile.into());
            b.depends_on = vec!["gate".into()];
            vec![a, gate, b]
        });
        let root = dir.0.clone();
        let f = factory(fake);
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                Registry::default(),
                f,
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        (dir, app, task, flow)
    }

    fn first_run(app: &SaioApp) -> Option<Run> {
        let Mode::Project(ws) = &app.current()?.mode else {
            return None;
        };
        ws.store.runs().ok()?.into_iter().next()
    }

    fn act(app: &Entity<SaioApp>, action: ui::runs::Act, cx: &mut TestAppContext) {
        app.update(cx, |app, cx| {
            let idx = app.current_index().expect("project selected");
            let ProjectEntry {
                root,
                runner,
                mode: Mode::Project(ws),
                screens,
                ..
            } = &mut app.projects[idx]
            else {
                panic!("no open project");
            };
            let mut ctx = Ctx {
                ws,
                locale: app.locale,
                toasts: &mut app.toasts,
                root,
                runner: runner.as_ref(),
            };
            ui::runs::apply(&mut screens.runs, &mut ctx, action);
            app.tick(cx);
        });
    }

    fn pump_until(
        app: &Entity<SaioApp>,
        cx: &mut TestAppContext,
        what: &str,
        done: impl Fn(&SaioApp) -> bool,
    ) {
        wait(what, || {
            app.update(cx, |app, cx| app.tick(cx));
            cx.run_until_parked();
            app.read_with(cx, |app, _| done(app))
        });
    }

    #[gpui_kit::test]
    fn restores_the_saved_list_and_selection_but_an_explicit_path_opens_alone(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let config = Scratch::new("session-registry");
        let file = config.0.join("recent.json");
        let first = Scratch::new("session-first");
        let second = Scratch::new("session-second");
        let a = project::canonical(&first.0).unwrap();
        let b = project::canonical(&second.0).unwrap();
        std::fs::write(&file, r#"{"projects":[],"locale":"es"}"#).unwrap();

        let app = cx.new(|cx| {
            SaioApp::launch(
                None,
                Locale::Spanish,
                Registry::load_from(&file).saving_to(file.clone()),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                config.app_db(),
                cx,
            )
        });
        app.update(cx, |app, _| {
            assert!(app.projects.is_empty());
            app.add_project(a.clone());
            app.add_project(b.clone());
            app.add_project(a.clone());
            assert_eq!(app.projects.len(), 2);
            app.leave();
        });
        let saved = Registry::load_from(&file);
        assert_eq!(saved.open_projects, [a.clone(), b.clone()]);
        assert_eq!(saved.selected_project.as_ref(), Some(&a));

        let restored = cx.new(|cx| {
            SaioApp::launch(
                None,
                Locale::Spanish,
                saved.clone(),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                config.app_db(),
                cx,
            )
        });
        restored.read_with(cx, |app, _| {
            assert_eq!(app.selected, Some(a));
            assert_eq!(app.projects.len(), 2);
        });

        let explicit = cx.new(|cx| {
            SaioApp::launch(
                Some(b.clone()),
                Locale::Spanish,
                saved,
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                config.app_db(),
                cx,
            )
        });
        explicit.read_with(cx, |app, _| {
            assert_eq!(app.selected, Some(b));
            assert_eq!(app.projects.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_locked_entry_starts_no_runner_and_can_be_retried(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("lock-retry", flow_nodes);
        let root = project::canonical(&seed.dir.0).unwrap();
        let app = cx.new(|cx| {
            SaioApp::launch(
                Some(root.clone()),
                Locale::English,
                Registry::default(),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                seed.app_db.clone(),
                cx,
            )
        });
        app.read_with(cx, |app, _| {
            let locked = app.entry(&root).unwrap();
            assert!(matches!(locked.mode, Mode::Unavailable(Error::Locked)));
            assert!(locked.runner.is_none());
        });
        drop(seed.ws);
        app.update(cx, |app, cx| {
            app.retry(0);
            assert!(app.entry(&root).unwrap().runner.is_some());
            assert_eq!(app.registry.projects.len(), 1);
            app.request_project_close(root.clone(), cx);
        });
        pump_until(&app, cx, "the lock to be released", |app| {
            app.projects.iter().all(|e| e.root != root)
        });
        app.read_with(cx, |app, _| {
            assert!(app.registry.open_projects.is_empty());
            assert_eq!(app.registry.projects.len(), 1);
        });
        assert!(project::open(&root).is_ok());
    }

    #[gpui_kit::test]
    fn sidebar_width_and_collapse_respect_bounds_and_squeeze(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let (_dir, app, ..) = app_on("sidebar-save", &fake, cx);
        let config = Scratch::new("sidebar-config");
        let file = config.0.join("recent.json");

        app.update(cx, |app, _| {
            app.registry = Registry::default().saving_to(file.clone());
            assert!(!file.exists());
            app.remember_sidebar_width(340.0, 1200.0);
            assert_eq!(app.registry.sidebar_width, Some(340.0));
            assert_eq!(Registry::load_from(&file).sidebar_width, Some(340.0));

            // Below range ignored.
            app.remember_sidebar_width(150.0, 1200.0);
            assert_eq!(app.registry.sidebar_width, Some(340.0));

            // Squeezed by narrow window ignored.
            app.remember_sidebar_width(300.0, 300.0);
            assert_eq!(app.registry.sidebar_width, Some(340.0));

            // Same width with room is accepted.
            app.remember_sidebar_width(300.0, 1200.0);
            assert_eq!(app.registry.sidebar_width, Some(300.0));

            // Folding is persisted.
            app.set_sidebar_open(false);
            assert!(Registry::load_from(&file).sidebar_collapsed);
        });
    }

    #[gpui_kit::test]
    fn setup_creates_and_opens_the_project(cx: &mut TestAppContext) {
        init_test_app(cx);
        let dir = Scratch::new("setup");
        let fake = Scripted::shared();
        let root = dir.0.clone();
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                None,
                Locale::PortugueseBrazil,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        app.read_with(cx, |app, _| {
            assert_eq!(app.window_title(), "SAIO");
            assert!(app.projects[0].runner.is_none());
        });
        let workspace = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
                defaults: false,
            },
        )
        .unwrap();
        app.update(cx, |app, cx| {
            app.complete_setup(&root, workspace, cx);
            assert_eq!(app.window_title(), "Demo · SAIO");
            assert_eq!(app.registry.projects[0].name, "Demo");
            assert!(app.projects[0].runner.is_some());
        });
    }

    #[gpui_kit::test]
    fn a_run_goes_through_an_approval_to_success(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let (_dir, app, task, flow) = app_on("flow", &fake, cx);
        app.update(cx, |app, _| {
            app.projects[0].tab = Tab::Runs;
            app.projects[0]
                .screens
                .runs
                .set_start_choice(task.clone(), flow.clone());
        });
        act(&app, ui::runs::Act::Start, cx);
        pump_until(&app, cx, "the run to wait at its gate", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
                && app.projects[0].attention_count == 1
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);

        let approval_id = app.read_with(cx, |app, _| {
            let run = first_run(app).unwrap();
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            let approval = ws
                .store
                .approvals(&run.id)
                .unwrap()
                .into_iter()
                .find(|a| a.status == ApprovalStatus::Pending)
                .expect("the gate asks");
            assert!(ui::runs::can_decide(&run, &approval));
            assert_eq!(app.projects[0].attention_count, 1);
            approval.id
        });

        act(&app, ui::runs::Act::Send(Command::Approve(approval_id)), cx);
        pump_until(&app, cx, "the run to succeed", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
        });
        pump_until(&app, cx, "the app to see the end", |app| {
            !app.projects[0].live
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a", "b"]);
        app.read_with(cx, |app, _| {
            assert!(app.toasts.is_empty());
            assert_eq!(app.projects[0].attention_count, 0);
        });
    }

    #[gpui_kit::test]
    fn closing_with_a_run_asks_and_stopping_interrupts_it(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (dir, app, task, flow) = app_on("close-active", &fake, cx);
        app.update(cx, |app, _| {
            app.projects[0].screens.runs.set_start_choice(task, flow);
        });
        act(&app, ui::runs::Act::Start, cx);
        pump_until(&app, cx, "the run to be running", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Running)
        });

        // Close is held back and asks.
        app.update(cx, |app, cx| {
            assert!(!app.request_window_close(cx));
            assert_eq!(app.quit, Quit::Asking);
            // Staying keeps everything running.
            app.answer(Answer::Stay, cx);
            assert_eq!(app.quit, Quit::Idle);
            assert!(app.projects[0].runner.is_some());
            // Asking again then stopping interrupts the run off the UI thread.
            assert!(!app.request_window_close(cx));
            assert_eq!(app.quit, Quit::Asking);
            app.answer(Answer::Stop, cx);
            assert_eq!(app.quit, Quit::Stopping);
            assert!(app.projects[0].runner.is_none());
        });
        pump_until(&app, cx, "the window to be allowed to close", |app| {
            app.quit == Quit::Leaving
        });
        let reopened = project::open(&dir.0).unwrap();
        assert_eq!(
            reopened.store.runs().unwrap()[0].status,
            RunStatus::Interrupted
        );
    }

    #[gpui_kit::test]
    fn thread_changes_notices_route_and_idle_git_jobs_need_attention(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("changes-routing", flow_nodes);
        let thread = seed
            .ws
            .store
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: Some("Git approval".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        seed.ws
            .store
            .save_thread_item(&ThreadItem {
                id: "pending-git".into(),
                thread_id: thread.id.clone(),
                turn: 0,
                seq: 1,
                created_at: thread.created_at.clone(),
                kind: ThreadItemKind::GitJob {
                    request_id: "git-1".into(),
                    action: GitJobAction::Push,
                    branch: "saio/thread/thread".into(),
                    head: "head-1".into(),
                    status: GitJobStatus::Pending,
                    decided_at: None,
                    detail: None,
                },
            })
            .unwrap();
        let root = seed.dir.0.clone();
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        app.update(cx, |app, _| {
            let entry = &mut app.projects[0];
            entry.screens.threads.select_thread(thread.id.clone());
            // The badge includes idle threads outside the sidebar preview, too.
            entry.sidebar_threads_limit = 0;
            entry.refresh_summary(Locale::English);
            assert_eq!(entry.thread_attention, 1);
            assert_eq!(entry.attention_count, 1);
            assert!(entry.sidebar_threads.is_empty());
            assert!(matches!(&entry.attention_items[0].kind, AttentionKind::ThreadApproval { thread_id, preview }
                if thread_id == &thread.id && preview.contains("Push")));
            let changes = crate::run::Changes {
                files: vec![crate::run::ChangedFile { path: "src/plain.rs".into(), kind: FileChangeKind::Modified, additions: 2, deletions: 1 }], truncated: true,
            };
            entry.thread_notice(ThreadNotice::Changes { thread_id: thread.id.clone(), changes: changes.clone() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.cached_for_test(&thread.id), Some(&changes));
            let diff = crate::run::FileDiff { path: "src/plain.rs".into(), text: "@@ -1 +1 @@\n-old\n+<plain text>".into(), truncated: true };
            entry.thread_notice(ThreadNotice::Diff { thread_id: thread.id.clone(), diff: diff.clone() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.diff_for_test(&thread.id, &diff.path), Some(&diff));
            entry.thread_notice(ThreadNotice::Failed { thread_id: Some(thread.id.clone()), error: Error::Validation("merge_base_dirty"), restore_text: None, restore_attachments: Vec::new() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.feedback_for_test(&thread.id), Some("error.merge_base_dirty"));
            assert_eq!(app.toasts.len(), 1);
            assert_eq!(app.fleet_summary().1, 1);
            assert_eq!(ui::inbox::collect_attention(app).len(), 1);
        });
    }

    #[gpui_kit::test]
    fn every_screen_renders_headless_in_all_locales_and_both_themes(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("render-all", flow_nodes);
        seed_runs(&seed.ws.store, &seed.task, &seed.flow);
        let root = seed.dir.0.clone();
        let f = factory(&fake);

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });

        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                for (tab, stab) in [
                    (Tab::Threads, SettingsTab::Agents),
                    (Tab::Tasks, SettingsTab::Agents),
                    (Tab::Runs, SettingsTab::Agents),
                    (Tab::Settings, SettingsTab::Agents),
                    (Tab::Settings, SettingsTab::Workflows),
                    (Tab::Settings, SettingsTab::Policies),
                ] {
                    for open in [true, false] {
                        visual_cx.update(|window, cx| {
                            app.update(cx, |app, cx| {
                                app.global_view = GlobalView::Project;
                                app.set_theme(pref, Some(window), cx);
                                app.locale = locale;
                                app.sidebar_open = open;
                                app.inspector_open = open;
                                app.projects[0].tab = tab;
                                app.projects[0].settings_tab = stab;
                                cx.notify();
                            });
                        });
                        visual_cx.run_until_parked();
                    }
                }
                // Also render the global Inbox view across all locales, themes, and filter tabs.
                for filter in ui::inbox::Filter::ALL {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.set_theme(pref, Some(window), cx);
                            app.locale = locale;
                            app.global_view = GlobalView::Inbox;
                            app.inbox.filter = filter;
                            cx.notify();
                        });
                    });
                    visual_cx.run_until_parked();
                }
            }
        }
        app.read_with(visual_cx, |app, _| {
            assert!(app.toasts.is_empty());
        });

        // Also render the welcome state (zero open projects) with sidebar open and collapsed.
        let (_empty_window, empty_visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::launch(
                    None,
                    Locale::English,
                    Registry::default(),
                    factory(&fake),
                    Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                    seed.app_db.clone(),
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let empty_app = _empty_window.read_with(empty_visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for open in [true, false] {
                empty_visual_cx.update(|window, cx| {
                    empty_app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.sidebar_open = open;
                        cx.notify();
                    });
                });
                empty_visual_cx.run_until_parked();
            }
        }
    }

    #[gpui_kit::test]
    fn command_palette_opens_with_shortcut_navigates_and_reopens_cleanly(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("palette-shortcut", flow_nodes);
        let root = seed.dir.0.clone();
        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));

        #[cfg(target_os = "macos")]
        let palette_shortcut = "cmd-k";
        #[cfg(not(target_os = "macos"))]
        let palette_shortcut = "ctrl-k";

        // Opening via Ctrl+K / Cmd+K must not re-entrantly borrow `SaioApp`.
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            assert!(app.palette.open);
            assert_eq!(app.palette.selected, 0);
        });

        // Arrow keys must navigate results even while the palette Input holds focus.
        visual_cx.simulate_keystrokes("down");
        visual_cx.run_until_parked();
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.palette.selected, 1);
        });
        visual_cx.simulate_keystrokes("up");
        visual_cx.run_until_parked();
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.palette.selected, 0);
        });

        // Type a non-empty query, then click a non-interactive spot on the card: focus must stay
        // usable for Escape and not become orphaned.
        visual_cx.simulate_keystrokes("t o g g l e");
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.palette.query, "toggle");
        });
        let card = visual_cx
            .debug_bounds("command-palette-card")
            .expect("palette card is rendered");
        let card_header_edge = point(card.right() - px(12.0), card.top() + px(12.0));
        visual_cx.simulate_mouse_down(card_header_edge, MouseButton::Left, Modifiers::default());
        visual_cx.simulate_mouse_up(card_header_edge, MouseButton::Left, Modifiers::default());
        visual_cx.run_until_parked();
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));

        // Escape dismisses the palette and restores root focus so shortcuts keep working.
        visual_cx.simulate_keystrokes("escape");
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            assert!(!app.palette.open);
        });

        // Reopening clears the cached `InputState` query (`set_value` + `focus`), and pressing
        // Enter runs the matching action exactly once (no double-Enter).
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            assert!(app.palette.open);
            assert!(app.palette.query.is_empty());
        });
        let before_sidebar = app.read_with(visual_cx, |app, _| app.sidebar_open);
        visual_cx.simulate_keystrokes("t o g g l e");
        visual_cx.run_until_parked();
        visual_cx.simulate_keystrokes("enter");
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            assert!(!app.palette.open);
            assert_eq!(app.sidebar_open, !before_sidebar);
        });

        // Clicking the backdrop closes the palette and restores root focus so Ctrl+K reopens.
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));
        let backdrop = visual_cx
            .debug_bounds("command-palette-backdrop")
            .expect("palette backdrop is rendered");
        let outside = point(backdrop.left() + px(8.0), backdrop.top() + px(8.0));
        visual_cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
        visual_cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

        // Ctrl+K toggles open and closed again.
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

        // While the close guard is active, Ctrl+K must never open the palette behind it, and
        // Escape must dismiss the close guard.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.quit = Quit::Asking;
                app.open_palette(window, cx);
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
        visual_cx.simulate_keystrokes("escape");
        visual_cx.run_until_parked();
        assert_eq!(app.read_with(visual_cx, |app, _| app.quit), Quit::Idle);
    }

    #[gpui_kit::test]
    fn titlebar_controls_handle_clicks_and_restore_shortcut_focus(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("titlebar-clicks", flow_nodes);
        let root = seed.dir.0.clone();
        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));

        let click_with_drift = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
            let drift = point(at.x + px(1.0), at.y);
            vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
            vcx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };

        // Sidebar collapse/expand button in TitleBar must toggle sidebar_open both ways.
        let toggle_at = visual_cx
            .debug_bounds("titlebar-sidebar-toggle")
            .expect("sidebar toggle is rendered")
            .center();
        assert!(app.read_with(visual_cx, |app, _| app.sidebar_open));
        click_with_drift(visual_cx, toggle_at);
        assert!(!app.read_with(visual_cx, |app, _| app.sidebar_open));

        let toggle_at = visual_cx
            .debug_bounds("titlebar-sidebar-toggle")
            .expect("sidebar toggle stays rendered when folded")
            .center();
        click_with_drift(visual_cx, toggle_at);
        assert!(app.read_with(visual_cx, |app, _| app.sidebar_open));

        // TitleBar Command Palette search trigger must open the palette cleanly.
        let search_at = visual_cx
            .debug_bounds("titlebar-command-trigger")
            .expect("command trigger is rendered")
            .center();
        click_with_drift(visual_cx, search_at);
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));

        // Dismiss the palette. Theme and language live in App Settings, not in the title bar.
        visual_cx.simulate_keystrokes("escape");
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));
        assert!(visual_cx.debug_bounds("titlebar-theme").is_none());
        assert!(visual_cx.debug_bounds("titlebar-locale").is_none());

        visual_cx.update(|_, cx| app.update(cx, |app, cx| app.open_app_settings(cx)));
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            app.read_with(visual_cx, |app, _| app.registry.theme),
            ThemePreference::System
        );
        let dark_at = visual_cx
            .debug_bounds("app-theme-dark")
            .expect("theme control is rendered in App Settings")
            .center();
        click_with_drift(visual_cx, dark_at);
        assert_eq!(
            app.read_with(visual_cx, |app, _| app.registry.theme),
            ThemePreference::Dark
        );

        // No manual refocus: Ctrl+B / Cmd+B must work immediately after using a settings control.
        #[cfg(target_os = "macos")]
        let (palette_shortcut, sidebar_shortcut) = ("cmd-k", "cmd-b");
        #[cfg(not(target_os = "macos"))]
        let (palette_shortcut, sidebar_shortcut) = ("ctrl-k", "ctrl-b");
        let before = app.read_with(visual_cx, |app, _| app.sidebar_open);
        visual_cx.simulate_keystrokes(sidebar_shortcut);
        visual_cx.run_until_parked();
        assert_eq!(app.read_with(visual_cx, |app, _| app.sidebar_open), !before);

        // The language control switches locale and invalidates the palette input.
        let locale_at = visual_cx
            .debug_bounds("app-locale-pt-BR")
            .expect("language control is rendered in App Settings")
            .center();
        click_with_drift(visual_cx, locale_at);
        assert_eq!(
            app.read_with(visual_cx, |app, _| app.locale),
            Locale::PortugueseBrazil
        );
        visual_cx.simulate_keystrokes(palette_shortcut);
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(app.read_with(visual_cx, |app, _| app.palette.open));
        visual_cx.simulate_keystrokes("escape");
        visual_cx.run_until_parked();
        assert!(!app.read_with(visual_cx, |app, _| app.palette.open));

        // TitleBar fleet status pill must jump directly to Runs when attention is pending.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].tab = Tab::Tasks;
                app.projects[0].live = true;
                app.projects[0].attention_count = 1;
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        let fleet_at = visual_cx
            .debug_bounds("titlebar-fleet-pill")
            .expect("fleet pill is rendered when attention > 0")
            .center();
        click_with_drift(visual_cx, fleet_at);
        assert_eq!(
            app.read_with(visual_cx, |app, _| app.projects[0].tab),
            Tab::Runs
        );
    }

    #[gpui_kit::test]
    fn app_settings_render_and_project_menu_opens_tasks_runs_and_settings(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("app-settings", flow_nodes);
        let root = seed.dir.0.clone();
        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let click = |vcx: &mut VisualTestContext, name: &'static str| {
            let at = vcx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("{name} is rendered"))
                .center();
            vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            draw(vcx);
        };

        // The global Settings view renders in every locale and theme without a project screen.
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.locale = locale;
                        app.open_app_settings(cx);
                    });
                });
                draw(visual_cx);
                assert_eq!(
                    app.read_with(visual_cx, |app, _| app.global_view),
                    GlobalView::Settings
                );
                assert!(visual_cx.debug_bounds("app-theme-dark").is_some());
                assert!(visual_cx.debug_bounds("app-locale-es").is_some());
            }
        }
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.locale = Locale::English;
                cx.notify();
            })
        });

        // The `⋯` menu on the project row selects the project and opens its screens.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].expanded = true;
                app.open_inbox(cx);
            })
        });
        draw(visual_cx);
        for (presses, tab) in [(2, Tab::Runs), (1, Tab::Tasks), (3, Tab::Settings)] {
            click(visual_cx, "project-menu-0");
            for _ in 0..presses {
                visual_cx.simulate_keystrokes("down");
            }
            visual_cx.simulate_keystrokes("enter");
            draw(visual_cx);
            app.read_with(visual_cx, |app, _| {
                assert_eq!(app.global_view, GlobalView::Project);
                assert_eq!(app.projects[0].tab, tab);
            });
            visual_cx.update(|_, cx| app.update(cx, |app, cx| app.open_app_settings(cx)));
            draw(visual_cx);
        }
    }

    #[gpui_kit::test]
    fn command_palette_builds_items_and_dispatches_actions(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("palette", flow_nodes);
        let root = seed.dir.0.clone();
        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        let before_toasts = visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let items = command_palette::build_items(app);
                assert!(items.iter().any(|i| i.action == PaletteAction::NewTask));
                assert!(items.iter().any(|i| i.action == PaletteAction::StartRun));
                assert!(
                    items
                        .iter()
                        .any(|i| i.action == PaletteAction::OpenAppSettings)
                );
                assert!(
                    items
                        .iter()
                        .any(|i| i.action == PaletteAction::SetTheme(ThemePreference::Light))
                );
                assert!(
                    items
                        .iter()
                        .any(|i| i.action == PaletteAction::SetLocale(Locale::Spanish))
                );

                app.execute_palette_action(PaletteAction::OpenAppSettings, window, cx);
                assert_eq!(app.global_view, GlobalView::Settings);

                let was_open = app.sidebar_open;
                app.execute_palette_action(PaletteAction::ToggleSidebar, window, cx);
                assert_eq!(app.sidebar_open, !was_open);

                app.execute_palette_action(
                    PaletteAction::SetTheme(ThemePreference::Light),
                    window,
                    cx,
                );
                assert_eq!(app.registry.theme, ThemePreference::Light);
                assert!(!cx.theme().is_dark());

                app.execute_palette_action(PaletteAction::SetLocale(Locale::Spanish), window, cx);
                assert_eq!(app.locale, Locale::Spanish);

                app.execute_palette_action(PaletteAction::StartRun, window, cx);
                assert_eq!(app.projects[0].tab, Tab::Runs);
                assert!(app.projects[0].screens.runs.dismiss_overlay());

                // Confirming while palette is already closed is a strict no-op (prevents double Enter).
                app.projects[0].tab = Tab::Tasks;
                assert!(!app.palette.open);
                app.palette_confirm(window, cx);
                assert_eq!(app.projects[0].tab, Tab::Tasks);

                // Opening a missing recent project runs asynchronously and surfaces an error toast.
                let before_toasts = app.toasts.len();
                app.execute_palette_action(
                    PaletteAction::OpenRecent(PathBuf::from("/nonexistent-saio-path-42")),
                    window,
                    cx,
                );
                assert_eq!(app.projects.len(), 2);
                assert!(matches!(app.projects[1].mode, Mode::Opening(_)));
                before_toasts
            })
        });
        wait("missing recent project async open to settle", || {
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.tick(cx);
                    app.projects.len() == 1 && app.toasts.len() > before_toasts
                })
            })
        });
    }

    #[gpui_kit::test]
    fn retry_ignores_already_open_project_and_never_drops_its_lock(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let (dir, app, _task, _flow) = app_on("retry-guard", &fake, cx);

        app.update(cx, |app, _| {
            assert!(matches!(app.projects[0].mode, Mode::Project(_)));
            assert!(app.projects[0].runner.is_some());
            // A stale retry against an open project (or out-of-bounds index) must be a no-op.
            app.retry(0);
            app.retry(99);
            assert!(matches!(app.projects[0].mode, Mode::Project(_)));
            assert!(app.projects[0].runner.is_some());
        });

        // The exclusive lock is still held by the open workspace.
        assert!(matches!(project::open(&dir.0), Err(Error::Locked)));
    }

    #[gpui_kit::test]
    fn sidebar_summary_inbox_aggregation_and_open_run_work_across_projects(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed_a = seeded("inbox-a", flow_nodes);
        seed_runs(&seed_a.ws.store, &seed_a.task, &seed_a.flow);
        let seed_b = seeded("inbox-b", flow_nodes);
        let root_a = project::canonical(&seed_a.dir.0).unwrap();
        let root_b = project::canonical(&seed_b.dir.0).unwrap();

        let app = cx.new(|cx| {
            let mut app = SaioApp::new_for_test(
                root_a.clone(),
                Some(seed_a.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&root_a),
                cx,
            );
            app.projects.push(ProjectEntry::new(root_b.clone()));
            app.open(1, seed_b.ws);
            app
        });

        app.update(cx, |app, cx| {
            assert!(!app.projects[0].sidebar_runs.is_empty());
            assert_eq!(app.projects[0].sidebar_total_runs, 7);
            assert_eq!(app.projects[0].sidebar_open_tasks, 1);
            assert!(app.projects[1].sidebar_runs.is_empty());
            assert_eq!(app.projects[1].sidebar_open_tasks, 1);

            // Global Inbox collects runs across open projects and filters by active status.
            let all_runs = ui::inbox::collect_runs(app, ui::inbox::Filter::All);
            assert_eq!(all_runs.len(), 7);
            let active_runs = ui::inbox::collect_runs(app, ui::inbox::Filter::Active);
            assert_eq!(active_runs.len(), 3);

            // Clicking Inbox then jumping straight to a run selects both project and run.
            app.open_inbox(cx);
            assert_eq!(app.global_view, GlobalView::Inbox);

            app.open_run(root_a.clone(), "run-seed2".into(), cx);
            assert_eq!(app.global_view, GlobalView::Project);
            assert_eq!(app.selected.as_ref(), Some(&root_a));
            assert_eq!(app.projects[0].tab, Tab::Runs);
            assert_eq!(
                app.projects[0].screens.runs.shown_run_id(),
                Some("run-seed2")
            );

            // Inspector toggle and width bounds persist in Registry.
            let config = Scratch::new("inspector-config");
            let file = config.0.join("recent.json");
            app.registry = Registry::default().saving_to(file.clone());
            assert!(app.inspector_open);
            app.set_inspector_open(false);
            assert!(!app.inspector_open);
            assert!(Registry::load_from(&file).inspector_collapsed);
            app.remember_inspector_width(380.0);
            assert_eq!(Registry::load_from(&file).inspector_width, Some(380.0));
            app.remember_inspector_width(100.0);
            assert_eq!(Registry::load_from(&file).inspector_width, Some(380.0));
        });
    }

    #[gpui_kit::test]
    fn home_composer_creates_task_and_starts_run_and_blocks_without_stray_tasks(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let (dir, app, existing_task, _flow) = app_on("home-composer", &fake, cx);
        let root = dir.0.clone();

        // Empty prompt is refused without creating a task.
        app.update(cx, |app, cx| {
            let started = ui::threads::launch_from_composer(app, &root, None, cx);
            assert!(!started);
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            assert_eq!(ws.store.tasks().unwrap().len(), 1);
        });

        // Selecting an existing task starts a run into a linked thread without creating a duplicate task.
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .load_task(existing_task.clone());
            let started = ui::threads::launch_from_composer(app, &root, None, cx);
            assert!(started);
            assert_eq!(app.projects[0].tab, Tab::Threads);
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            assert_eq!(ws.store.tasks().unwrap().len(), 1);
        });
        pump_until(
            &app,
            cx,
            "the run started from home to pause at gate and open in a thread",
            |app| {
                first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
                    && app.projects[0].screens.threads.shown_thread_id().is_some()
            },
        );
        app.read_with(cx, |app, _| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            let tid = app.projects[0]
                .screens
                .threads
                .shown_thread_id()
                .expect("linked thread selected");
            let thread = ws.store.thread(tid).unwrap();
            assert_eq!(thread.task_id.as_deref(), Some(existing_task.as_str()));
            let (items, _) = ws.store.thread_items_lenient(tid).unwrap();
            let run = first_run(app).unwrap();
            assert_eq!(
                items.first().map(|i| &i.kind),
                Some(&ThreadItemKind::RunCard { run_id: run.id })
            );
        });

        // While a run is active, launching again is refused before creating a stray task or thread.
        app.update(cx, |app, cx| {
            let (tasks_before, threads_before) = match &app.projects[0].mode {
                Mode::Project(ws) => (
                    ws.store.tasks().unwrap().len(),
                    ws.store.recent_threads(10, true).unwrap().total,
                ),
                _ => panic!(),
            };
            let started = ui::threads::launch_from_composer(app, &root, None, cx);
            assert!(!started);
            let (tasks_after, threads_after) = match &app.projects[0].mode {
                Mode::Project(ws) => (
                    ws.store.tasks().unwrap().len(),
                    ws.store.recent_threads(10, true).unwrap().total,
                ),
                _ => panic!(),
            };
            assert_eq!(tasks_before, tasks_after);
            assert_eq!(threads_before, threads_after);
        });
    }

    #[gpui_kit::test]
    fn async_open_create_duplicate_folder_pick_and_close_while_opening(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("async-existing", flow_nodes);
        let existing_root = project::canonical(&seed.dir.0).unwrap();
        drop(seed.ws);

        let fresh = Scratch::new("async-fresh");
        let fresh_root = project::canonical(&fresh.0).unwrap();

        let app = cx.new(|cx| {
            SaioApp::empty(
                Locale::English,
                Registry::default(),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                seed.app_db.clone(),
                cx,
            )
        });

        // 1. Folder picker delivery from Inbox switches to Project and opens a new folder into Setup.
        app.update(cx, |app, cx| {
            app.open_inbox(cx);
            assert_eq!(app.global_view, GlobalView::Inbox);
            let (tx, rx) = mpsc::channel();
            app.picking_folder = true;
            app.folder_pick = Some(rx);
            tx.send(Some(fresh.0.clone())).unwrap();
            app.tick(cx);
            assert!(!app.picking_folder);
            assert!(app.pending_activate);
            assert_eq!(app.global_view, GlobalView::Project);
            assert_eq!(app.projects.len(), 1);
            assert!(matches!(app.projects[0].mode, Mode::Opening(_)));
        });
        pump_until(&app, cx, "fresh folder to settle into Setup", |app| {
            app.projects.len() == 1 && matches!(app.projects[0].mode, Mode::Setup)
        });

        // 2. Creating from Setup runs asynchronously and opens the project with a Runner.
        app.update(cx, |app, cx| {
            app.start_create_project(
                fresh_root.clone(),
                CreateRequest {
                    name: "LealFinance".into(),
                    description: String::new(),
                    copy: None,
                    defaults: true,
                },
                cx,
            );
            assert!(matches!(
                app.projects[0].mode,
                Mode::Opening(ref w) if w.creating
            ));
        });
        pump_until(&app, cx, "async project creation to open", |app| {
            matches!(app.projects[0].mode, Mode::Project(_)) && app.projects[0].runner.is_some()
        });
        assert!(matches!(project::open(&fresh_root), Err(Error::Locked)));

        // 3. Opening an already-initialized project via uncanonicalized path resolves cleanly,
        //    and opening a duplicate keeps the single open entry and its lock intact.
        let uncanon = existing_root.join(".");
        app.update(cx, |app, cx| {
            app.start_open_project(uncanon.clone(), cx);
            assert_eq!(app.projects.len(), 2);
            assert!(matches!(app.projects[1].mode, Mode::Opening(_)));
        });
        pump_until(&app, cx, "existing project to open asynchronously", |app| {
            app.projects.len() == 2 && matches!(app.projects[1].mode, Mode::Project(_))
        });
        app.update(cx, |app, cx| {
            app.start_open_project(uncanon, cx);
        });
        pump_until(&app, cx, "duplicate async open to collapse", |app| {
            app.projects.len() == 2
                && app.selected.as_ref() == Some(&existing_root)
                && matches!(app.projects[1].mode, Mode::Project(_))
        });
        assert!(matches!(project::open(&existing_root), Err(Error::Locked)));

        // 4. Closing an entry while it is still Mode::Opening waits for cleanup and releases lock.
        let closing_dir = seeded("async-close-mid-open", flow_nodes);
        let closing_root = project::canonical(&closing_dir.dir.0).unwrap();
        drop(closing_dir.ws);

        app.update(cx, |app, cx| {
            let (tx, rx) = mpsc::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let mut entry = ProjectEntry::new(closing_root.clone());
            entry.mode = Mode::Opening(OpeningWorker {
                rx,
                creating: false,
                retrying: false,
                cancelled: cancelled.clone(),
            });
            app.projects.push(entry);
            app.close_project(closing_root.clone());
            assert!(cancelled.load(Ordering::SeqCst));
            assert!(matches!(
                app.projects.last().unwrap().mode,
                Mode::Closing(_)
            ));
            // Deliver an already-opened workspace after close was requested; Closing must drop it.
            let ws = project::open(&closing_root).unwrap();
            let b = (app.backend)(&closing_root);
            let db = project::db_path(&closing_root);
            let runner = Runner::spawn(&db, &app.app_db, b.clone());
            let threads = ThreadSupervisor::spawn(&db, &app.app_db, &closing_root, b);
            tx.send(OpenOutcome::Opened(Box::new(OpenedWorkspace {
                root: closing_root.clone(),
                workspace: Box::new(ws),
                runner,
                threads,
            })))
            .unwrap();
            app.schedule_poll_if_needed(cx);
        });
        pump_until(
            &app,
            cx,
            "closing-while-opening worker to release lock",
            |app| app.projects.iter().all(|e| e.root != closing_root),
        );
        // Lock was cleanly released by the background closer, so reopening succeeds.
        assert!(project::open(&closing_root).is_ok());
    }

    #[gpui_kit::test]
    fn lifecycle_guards_cover_quit_closing_duplicate_active_run_and_stale_flow(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();

        // 1. Folder pick delivered during Quit::Stopping is ignored and does not block exit.
        let fresh = Scratch::new("quit-pick-guard");
        let app = cx.new(|cx| {
            SaioApp::empty(
                Locale::English,
                Registry::default(),
                factory(&fake),
                Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                fresh.app_db(),
                cx,
            )
        });
        app.update(cx, |app, cx| {
            let (tx, rx) = mpsc::channel();
            app.picking_folder = true;
            app.folder_pick = Some(rx);
            app.quit = Quit::Stopping;
            tx.send(Some(fresh.0.clone())).unwrap();
            app.tick(cx);
            assert!(!app.picking_folder);
            assert!(app.projects.is_empty());
            assert_eq!(app.quit, Quit::Leaving);
        });

        // 2. Reopening a root that is still Mode::Closing shows a toast and does not add a duplicate.
        let closing_seed = seeded("reopen-while-closing", flow_nodes);
        let closing_root = project::canonical(&closing_seed.dir.0).unwrap();
        let app2 = cx.new(|cx| {
            SaioApp::new_for_test(
                closing_root.clone(),
                Some(closing_seed.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&closing_root),
                cx,
            )
        });
        app2.update(cx, |app, cx| {
            let (tx, rx) = mpsc::channel::<()>();
            let handle = thread::spawn(move || {
                let _ = rx.recv();
            });
            app.projects[0].runner = None;
            app.projects[0].mode = Mode::Closing(handle);
            let before_toasts = app.toasts.len();
            app.start_open_project(closing_root.clone(), cx);
            assert_eq!(app.projects.len(), 1);
            assert!(matches!(app.projects[0].mode, Mode::Closing(_)));
            assert_eq!(app.toasts.len(), before_toasts + 1);
            // Release and join the closing worker so the test exits cleanly.
            let _ = tx.send(());
            if let Mode::Closing(h) = std::mem::replace(&mut app.projects[0].mode, Mode::Setup) {
                let _ = h.join();
            }
            app.projects.clear();
        });

        // 3. Concurrent open landing when an Unavailable entry exists at the same root replaces
        //    the Unavailable entry with the live Workspace + Runner, and Duplicate restores selection.
        let seed_a = seeded("dup-replace-a", flow_nodes);
        let seed_b = seeded("dup-replace-b", flow_nodes);
        let root_a = project::canonical(&seed_a.dir.0).unwrap();
        let root_b = project::canonical(&seed_b.dir.0).unwrap();
        drop(seed_b.ws);

        let app3 = cx.new(|cx| {
            let mut app = SaioApp::new_for_test(
                root_a.clone(),
                Some(seed_a.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&root_a),
                cx,
            );
            // Existing Unavailable entry for root_b alongside an Opening entry for root_b.
            let mut unavail = ProjectEntry::new(root_b.clone());
            unavail.mode = Mode::Unavailable(Error::Locked);
            app.projects.push(unavail);

            let (tx, rx) = mpsc::channel();
            let mut opening = ProjectEntry::new(root_b.clone());
            opening.mode = Mode::Opening(OpeningWorker {
                rx,
                creating: false,
                retrying: false,
                cancelled: Arc::new(AtomicBool::new(false)),
            });
            app.projects.push(opening);
            let ws_b = project::open(&root_b).unwrap();
            let b = (app.backend)(&root_b);
            let db_b = project::db_path(&root_b);
            let runner_b = Runner::spawn(&db_b, &app.app_db, b.clone());
            let threads_b = ThreadSupervisor::spawn(&db_b, &app.app_db, &root_b, b);
            tx.send(OpenOutcome::Opened(Box::new(OpenedWorkspace {
                root: root_b.clone(),
                runner: runner_b,
                threads: threads_b,
                workspace: Box::new(ws_b),
            })))
            .unwrap();

            // Also deliver a Duplicate outcome for a selected ghost root whose target was closed.
            let (dup_tx, dup_rx) = mpsc::channel();
            let ghost_root = PathBuf::from("/nonexistent-ghost-dup");
            let mut ghost = ProjectEntry::new(ghost_root.clone());
            ghost.mode = Mode::Opening(OpeningWorker {
                rx: dup_rx,
                creating: false,
                retrying: false,
                cancelled: Arc::new(AtomicBool::new(false)),
            });
            app.projects.push(ghost);
            app.selected = Some(ghost_root.clone());
            dup_tx.send(OpenOutcome::Duplicate(ghost_root)).unwrap();
            app
        });
        app3.update(cx, |app, cx| {
            app.tick(cx);
            assert_eq!(app.projects.len(), 2);
            assert!(matches!(app.entry(&root_b).unwrap().mode, Mode::Project(_)));
            assert!(app.entry(&root_b).unwrap().runner.is_some());
            assert!(app.selected.is_some());
            assert!(app.current().is_some());
        });
        assert!(matches!(project::open(&root_b), Err(Error::Locked)));

        // 4. open_active_run selects the active run even when Runs previously viewed an older run.
        let seed_runs_dir = seeded("active-run-jump", flow_nodes);
        seed_runs(
            &seed_runs_dir.ws.store,
            &seed_runs_dir.task,
            &seed_runs_dir.flow,
        );
        let root_r = project::canonical(&seed_runs_dir.dir.0).unwrap();
        let app4 = cx.new(|cx| {
            SaioApp::new_for_test(
                root_r.clone(),
                Some(seed_runs_dir.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                crate::run::fake::ready_app_db_at(&root_r),
                cx,
            )
        });
        app4.update(cx, |app, cx| {
            app.open_run(root_r.clone(), "run-seed4".into(), cx);
            assert_eq!(
                app.projects[0].screens.runs.shown_run_id(),
                Some("run-seed4")
            );
            app.projects[0].tab = Tab::Threads;
            app.open_active_run(root_r.clone(), cx);
            assert_eq!(app.projects[0].tab, Tab::Runs);
            assert_ne!(
                app.projects[0].screens.runs.shown_run_id(),
                Some("run-seed4")
            );
        });

        // 5. Workflow composer refuses a stale cached workflow (deleted from store after caching)
        //    before creating an orphan task.
        let (stale_dir, app5, _task, stale_flow) = app_on("home-stale-flow", &fake, cx);
        let stale_root = stale_dir.0.clone();
        app5.update(cx, |app, cx| {
            // Prime Threads' cached_flows with the existing workflow, then delete it from the store.
            assert!(!ui::threads::launch_from_composer(
                app,
                &stale_root,
                None,
                cx
            ));
            if let Mode::Project(ws) = &app.projects[0].mode {
                ws.store.remove(crate::store::FLOW, &stale_flow).unwrap();
            }
            app.projects[0]
                .screens
                .threads
                .set_prompt_for_test("Brand new task that must not leak");
            let before = match &app.projects[0].mode {
                Mode::Project(ws) => ws.store.tasks().unwrap().len(),
                _ => panic!(),
            };
            let started = ui::threads::launch_from_composer(app, &stale_root, None, cx);
            assert!(!started);
            let after = match &app.projects[0].mode {
                Mode::Project(ws) => ws.store.tasks().unwrap().len(),
                _ => panic!(),
            };
            assert_eq!(before, after);
        });
    }

    #[gpui_kit::test]
    fn runs_inspector_tabs_stay_decoupled_and_test_results_render_in_both_panes(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("inspector-test-results", |profile| {
            let mut a = FlowNode::new("a", NodeKind::Agent);
            a.profile_id = Some(profile.into());
            let mut t = FlowNode::new("tests", NodeKind::TestPipeline);
            t.depends_on = vec!["a".into()];
            t.config.commands = vec!["cargo test".into()];
            vec![a, t]
        });
        let mut run = crate::run::prepare(
            &seed.ws.store,
            &crate::run::fake::ScriptedGit::default(),
            &seed.task,
            &seed.flow,
        )
        .unwrap();
        run.id = "run-tests-1".into();
        run.status = RunStatus::Failed;
        run.nodes[0].status = NodeStatus::Succeeded;
        run.nodes[1].status = NodeStatus::Failed;
        let report = crate::run::report::TestReport::new(
            vec![crate::run::report::CommandResult {
                command: "cargo test".into(),
                exit_code: Some(1),
                passed: false,
                output: "1 failed".into(),
            }],
            0,
        );
        run.nodes[1].reports = vec![serde_json::to_string(&report).unwrap()];
        seed.ws.store.save_run(&run).unwrap();

        let root = seed.dir.0.clone();
        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    f,
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        // Switch inspector to Log while center stream stays on Agent; both panes render the
        // TestPipeline results card without colliding ElementIds.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_open = true;
                app.projects[0].tab = Tab::Runs;
                app.projects[0]
                    .screens
                    .runs
                    .select_run("run-tests-1".into());
                app.projects[0].screens.runs.set_inspector_tab_for_test(1);
                assert!(app.projects[0].screens.runs.center_tab_is_agent());
                assert_eq!(app.projects[0].screens.runs.inspector_tab_index(), 1);
                app.set_theme(ThemePreference::Dark, Some(window), cx);
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));

        // Collapsing the inspector preserves center tab == Agent (does not switch center to Log).
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.inspector_open = false;
                assert!(app.projects[0].screens.runs.center_tab_is_agent());
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui_kit::test]
    fn threads_end_to_end_inbox_fleet_concurrent_projects_and_close_guards(
        cx: &mut TestAppContext,
    ) {
        use crate::model::{
            ExecutionLocation, PermissionMode, ThreadApprovalAction, ThreadStatus, ThreadUsage,
        };
        use crate::run::fake::ScriptedTurn;

        init_test_app(cx);
        let fake = Scripted::shared();
        let seed_a = seeded("threads-e2e-a", flow_nodes);
        let seed_b = seeded("threads-e2e-b", flow_nodes);
        // Make project A's worker writable so Ask prompts for a file write.
        let mut edit_a = crate::model::AgentInput::from_profile(
            &seed_a.ws.store.agent(&seed_a.profile).unwrap(),
        );
        edit_a.permissions.filesystem.write = true;
        seed_a
            .ws
            .store
            .update_agent(&seed_a.profile, edit_a)
            .unwrap();

        let root_a = project::canonical(&seed_a.dir.0).unwrap();
        let root_b = project::canonical(&seed_b.dir.0).unwrap();

        fake.sessions.push(ScriptedTurn::RequestApproval {
            request_id: "req-e2e".into(),
            action: ThreadApprovalAction::WriteFile {
                path: "src/lib.rs".into(),
            },
            description: "Modify src/lib.rs".into(),
            after_approve: "Done updating src/lib.rs.".into(),
            after_deny: "Skipped.".into(),
            usage: ThreadUsage {
                total_tokens: 75,
                cost_usd: Some(0.03),
                runtime_seconds: 1,
                ..ThreadUsage::default()
            },
        });
        fake.sessions.hold_turn.store(true, Ordering::SeqCst);
        fake.sessions.push(ScriptedTurn::Hold {
            confirm_interrupt: true,
            initial_delta: Some("Running in project B...".into()),
        });

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            theme::apply(ThemePreference::Dark, Some(window), cx);
            let app = cx.new(|cx| {
                let mut app = SaioApp::new_for_test(
                    root_a.clone(),
                    Some(seed_a.ws),
                    Locale::English,
                    Registry::default(),
                    factory(&fake),
                    crate::run::fake::ready_app_db_at(&root_a),
                    cx,
                );
                app.projects.push(ProjectEntry::new(root_b.clone()));
                app.open(1, seed_b.ws);
                app
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        // 1. Send a new thread turn in Project A (pauses at Ask approval) and concurrently
        //    start a running turn in Project B.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .screens
                    .threads
                    .set_permission_mode_for_test(PermissionMode::Ask);
                app.projects[0]
                    .screens
                    .threads
                    .set_location_for_test(ExecutionLocation::Worktree);
                app.projects[0]
                    .screens
                    .threads
                    .set_prompt_for_test("Update lib.rs safely");
                assert!(ui::threads::send_new_thread(app, &root_a, Some(window), cx));
            })
        });
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.projects[1]
                    .screens
                    .threads
                    .set_prompt_for_test("Analyze project B");
                assert!(ui::threads::send_new_thread(app, &root_b, Some(window), cx));
            })
        });

        pump_until(
            &app,
            visual_cx,
            "project A awaits approval and project B runs concurrently",
            |app| {
                let a_wait = app.projects[0]
                    .sidebar_threads
                    .iter()
                    .any(|t| t.status == ThreadStatus::AwaitingApproval);
                let b_run = app.projects[1]
                    .sidebar_threads
                    .iter()
                    .any(|t| t.status == ThreadStatus::Running);
                a_wait && b_run
            },
        );
        let thread_a = app.read_with(visual_cx, |app, _| {
            app.projects[0].sidebar_threads[0].id.clone()
        });
        let thread_b = app.read_with(visual_cx, |app, _| {
            app.projects[1].sidebar_threads[0].id.clone()
        });

        // Verify per-kind liveness: active threads do NOT mark `run_live`, so workflow launch
        // remains enabled, and reply drafts stay isolated per thread.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                assert!(app.projects[0].thread_live);
                assert!(!app.projects[0].run_live);
                assert_eq!(app.projects[0].thread_attention, 1);
                assert_eq!(app.projects[0].run_attention, 0);
                assert!(app.projects[1].thread_live);
                assert!(!app.projects[1].run_live);
                assert_eq!(
                    app.projects[0].screens.threads.shown_thread_id(),
                    Some(thread_a.as_str())
                );
                assert_eq!(
                    app.projects[1].screens.threads.shown_thread_id(),
                    Some(thread_b.as_str())
                );
                app.projects[0]
                    .screens
                    .threads
                    .set_reply_draft_for_test("draft for A");
                app.projects[0]
                    .screens
                    .threads
                    .select_thread("other-thread".into());
                assert_eq!(app.projects[0].screens.threads.current_reply_draft(), "");
                app.projects[0]
                    .screens
                    .threads
                    .select_thread(thread_a.clone());
                assert_eq!(
                    app.projects[0].screens.threads.current_reply_draft(),
                    "draft for A"
                );
            });
        });

        // 2. Fleet summary and Inbox surface the pending thread approval and both active projects.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let (running, attention) = app.fleet_summary();
                assert_eq!(running, 2);
                assert_eq!(attention, 1);
                let inbox_attn = ui::inbox::collect_attention(app);
                assert!(inbox_attn.iter().any(|item| matches!(
                    &item.kind,
                    AttentionKind::ThreadApproval { thread_id, .. } if thread_id == &thread_a
                )));
                // Clicking Fleet Status / active attention jumps straight to Project A's thread.
                app.open_inbox(cx);
                app.open_active_run(root_a.clone(), cx);
                assert_eq!(app.global_view, GlobalView::Project);
                assert_eq!(app.projects[0].tab, Tab::Threads);
                assert_eq!(
                    app.projects[0].screens.threads.shown_thread_id(),
                    Some(thread_a.as_str())
                );
            });
        });

        // 3. Render active thread + Inbox across all locales & themes with Inspector open/closed.
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                for inspector in [true, false] {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.set_theme(pref, Some(window), cx);
                            app.set_locale(locale);
                            app.inspector_open = inspector;
                            app.global_view = GlobalView::Project;
                            app.projects[0].tab = Tab::Threads;
                            cx.notify();
                        });
                    });
                    visual_cx.run_until_parked();
                    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                }
            }
        }
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.open_inbox(cx);
            });
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));

        // 4. Close guards block both project close and window close while turns are active.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.request_project_close(root_a.clone(), cx);
                assert_eq!(app.project_close, Some(root_a.clone()));
                app.answer(Answer::Stay, cx);
                assert_eq!(app.project_close, None);

                assert!(!app.request_window_close(cx));
                assert_eq!(app.quit, Quit::Asking);
                app.answer(Answer::Stay, cx);
                assert_eq!(app.quit, Quit::Idle);
            });
        });

        // 5. Approving Project A's request completes its turn; releasing Project B completes B.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].threads.as_ref().unwrap().send(
                    crate::run::thread::ThreadCommand::Approve {
                        thread_id: thread_a.clone(),
                        request_id: "req-e2e".into(),
                    },
                );
                app.schedule_poll_if_needed(cx);
            });
        });
        fake.sessions.hold_turn.store(false, Ordering::SeqCst);
        pump_until(&app, visual_cx, "both threads return to Idle", |app| {
            let a_idle = app.projects[0]
                .sidebar_threads
                .iter()
                .any(|t| t.id == thread_a && t.status == ThreadStatus::Idle);
            let b_idle = app.projects[1]
                .sidebar_threads
                .iter()
                .any(|t| t.id == thread_b && t.status == ThreadStatus::Idle);
            a_idle && b_idle
        });
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                assert!(!app.work_in_progress());
            });
        });
    }

    #[gpui_kit::test]
    fn phase4_task_to_thread_and_live_run_card_syncs_with_runs(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("phase4-sync", |profile| {
            let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
            gate.depends_on = vec![];
            let mut ask_node = FlowNode::new("worker", NodeKind::Agent);
            ask_node.profile_id = Some(profile.into());
            ask_node.depends_on = vec!["gate".into()];
            vec![gate, ask_node]
        });
        // Enable `can_ask` on the worker profile and enrich the task with description & criteria.
        let mut worker_profile = seed.ws.store.agent(&seed.profile).unwrap();
        let mut p_in = AgentInput::from_profile(&worker_profile);
        p_in.permissions.can_ask = true;
        worker_profile = seed
            .ws
            .store
            .update_agent(&worker_profile.id, p_in)
            .unwrap();
        let enriched = seed
            .ws
            .store
            .update_task(
                &seed.task,
                TaskInput {
                    title: "Sync approvals and questions".into(),
                    description: "Verify thread RunCard stays synced with Runs.".into(),
                    acceptance_criteria: vec![
                        "Pre-fill editable task prompt".into(),
                        "Sync approvals and answers".into(),
                    ],
                    priority: crate::model::Priority::High,
                    labels: vec!["phase4".into()],
                },
            )
            .unwrap();
        let root = seed.dir.0.clone();
        let flow_id = seed.flow.clone();
        let task_id = enriched.id.clone();

        // Script worker node: first invocation asks a question, second succeeds after answer.
        fake.scripted_agents.lock().unwrap().insert(
            "worker".into(),
            std::collections::VecDeque::from(vec![
                Ok(crate::run::AgentResult {
                    question: Some("Which branch target should we use?".into()),
                    session: Some("sess-q1".into()),
                    ..Default::default()
                }),
                Ok(crate::run::AgentResult::default()),
            ]),
        );

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            theme::apply(ThemePreference::Dark, Some(window), cx);
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    factory(&fake),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        // 1. Start Thread from task: pre-fills editable prompt with title, description & criteria,
        //    links task_id, and editing the prompt before sending leaves the stored Task intact.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.open_thread_from_task(root.clone(), enriched.clone(), cx);
                assert_eq!(app.projects[0].tab, Tab::Threads);
                assert_eq!(
                    app.projects[0].screens.threads.selected_task_for_test(),
                    Some(task_id.as_str())
                );
                let prefill = app.projects[0].screens.threads.prompt_for_test();
                assert!(prefill.contains("Sync approvals and questions"));
                assert!(prefill.contains("Verify thread RunCard stays synced with Runs."));
                assert!(prefill.contains("- Pre-fill editable task prompt"));
                assert!(prefill.contains("- Sync approvals and answers"));

                // Operator edits the prompt before sending while keeping the linked task.
                let edited = format!("{prefill}\n\nExtra operator note");
                app.projects[0].screens.threads.edit_prompt_for_test(edited);
                assert_eq!(
                    app.projects[0].screens.threads.selected_task_for_test(),
                    Some(task_id.as_str())
                );
                assert!(ui::threads::send_new_thread(app, &root, None, cx));
            });
        });

        pump_until(
            &app,
            visual_cx,
            "initial linked chat turn completes",
            |app| {
                app.projects[0]
                    .sidebar_threads
                    .first()
                    .is_some_and(|t| t.status == ThreadStatus::Idle)
            },
        );

        let thread_id = app.read_with(visual_cx, |app, _| {
            let tid = app.projects[0]
                .screens
                .threads
                .shown_thread_id()
                .expect("created thread selected")
                .to_owned();
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            let thread = ws.store.thread(&tid).unwrap();
            assert_eq!(thread.task_id.as_deref(), Some(task_id.as_str()));
            assert_eq!(thread.profile_id, worker_profile.id);
            assert_eq!(ws.store.tasks().unwrap().len(), 1);
            tid
        });

        // 2. Launch workflow from inside the open thread: reuses its linked task (no duplicate),
        //    embeds a live RunCard, and syncs with Runs.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert!(ui::threads::launch_workflow_in_thread(
                    app, &root, &thread_id, &flow_id, None, cx
                ));
            });
        });

        pump_until(&app, visual_cx, "run pauses at approval gate", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
                && app.projects[0]
                    .sidebar_runs
                    .iter()
                    .any(|r| r.status == RunStatus::AwaitingApproval)
        });

        // Draw thread view across locales & themes while approval is pending on the RunCard.
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.set_locale(locale);
                        app.projects[0].tab = Tab::Threads;
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        }

        let (run_id, approval_id) = app.read_with(visual_cx, |app, _| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            assert_eq!(ws.store.tasks().unwrap().len(), 1);
            let (items, _) = ws.store.thread_items_lenient(&thread_id).unwrap();
            let run = first_run(app).unwrap();
            assert!(items.iter().any(|i| {
                matches!(&i.kind, ThreadItemKind::RunCard { run_id } if run_id == &run.id)
            }));
            let (cached_run, cached_approvals) = app.projects[0]
                .screens
                .threads
                .cached_run_for_test(&run.id)
                .expect("RunCard loaded live run snapshot");
            assert_eq!(cached_run.status, RunStatus::AwaitingApproval);
            let ap = cached_approvals
                .iter()
                .find(|a| a.status == ApprovalStatus::Pending)
                .expect("pending approval visible on RunCard");
            // Same run is visible on Runs screen too.
            assert!(app.projects[0].sidebar_runs.iter().any(|r| r.id == run.id));
            (run.id, ap.id.clone())
        });

        // 3. Approve the gate directly from the thread's RunCard -> advances to agent question.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                ui::run_card::decide_approval_for_test(app, &root, &run_id, &approval_id, true, cx);
            });
        });

        pump_until(
            &app,
            visual_cx,
            "worker node asks operator question",
            |app| {
                first_run(app).is_some_and(|r| {
                    r.node("worker")
                        .is_some_and(|n| n.status == NodeStatus::AwaitingAnswer)
                }) && app.projects[0]
                    .attention_items
                    .iter()
                    .any(|a| matches!(a.kind, AttentionKind::Question { .. }))
            },
        );

        // Draw thread view with the inline agent question rendered on the RunCard.
        visual_cx.update(|_, cx| app.update(cx, |app, cx| app.tick(cx)));
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));

        let target = app.read_with(visual_cx, |app, _| {
            let (cached_run, cached_approvals) = app.projects[0]
                .screens
                .threads
                .cached_run_for_test(&run_id)
                .unwrap();
            assert!(
                cached_approvals
                    .iter()
                    .all(|a| a.status != ApprovalStatus::Pending)
            );
            let node = cached_run.node("worker").unwrap();
            assert_eq!(node.status, NodeStatus::AwaitingAnswer);
            crate::run::QuestionTarget {
                instance: 0,
                round: node.round,
                question: node.agent_instances[0].question_id,
            }
        });

        // 4. Answer the agent question directly from the RunCard -> run succeeds in both views.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                ui::run_card::answer_question_for_test(
                    app,
                    &root,
                    &run_id,
                    "worker",
                    target,
                    "Target main".into(),
                    cx,
                );
            });
        });

        pump_until(&app, visual_cx, "run succeeds after inline answer", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
                && app.projects[0]
                    .sidebar_runs
                    .iter()
                    .any(|r| r.status == RunStatus::Succeeded)
        });

        visual_cx.update(|_, cx| app.update(cx, |app, cx| app.tick(cx)));
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        app.read_with(visual_cx, |app, _| {
            let (cached_run, _) = app.projects[0]
                .screens
                .threads
                .cached_run_for_test(&run_id)
                .unwrap();
            assert_eq!(cached_run.status, RunStatus::Succeeded);
            // Jumping to Runs selects that exact same run.
            assert!(
                app.projects[0]
                    .sidebar_runs
                    .iter()
                    .any(|r| { r.id == run_id && r.status == RunStatus::Succeeded })
            );
        });
    }

    #[gpui_kit::test]
    fn queued_messages_render_across_states_locales_themes_and_respect_close_guard(
        cx: &mut TestAppContext,
    ) {
        use crate::model::{ExecutionLocation, PermissionMode, ThreadStatus};
        use crate::run::fake::ScriptedTurn;
        use crate::run::thread::ThreadCommand;

        init_test_app(cx);
        let fake = Scripted::shared();
        let seed = seeded("queued-ui", flow_nodes);
        let root = project::canonical(&seed.dir.0).unwrap();

        fake.sessions.hold_turn.store(true, Ordering::SeqCst);
        fake.sessions.push(ScriptedTurn::Hold {
            confirm_interrupt: true,
            initial_delta: Some("Thinking…".into()),
        });

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            theme::apply(ThemePreference::Dark, Some(window), cx);
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    factory(&fake),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });

        // Start a held turn on a Worktree thread.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .screens
                    .threads
                    .set_permission_mode_for_test(PermissionMode::Ask);
                app.projects[0]
                    .screens
                    .threads
                    .set_location_for_test(ExecutionLocation::Worktree);
                app.projects[0]
                    .screens
                    .threads
                    .set_prompt_for_test("Start working");
                assert!(ui::threads::send_new_thread(app, &root, Some(window), cx));
            });
        });

        pump_until(&app, visual_cx, "thread turn is running", |app| {
            app.projects[0]
                .sidebar_threads
                .first()
                .is_some_and(|t| t.status == ThreadStatus::Running)
        });
        let thread_id = app.read_with(visual_cx, |app, _| {
            app.projects[0].sidebar_threads[0].id.clone()
        });

        // Queue all MAX_QUEUED_MESSAGES (10) follow-up messages while active to exercise bounded
        // scrolling, full-queue state, and tight debug stack budgets; verify close guard is engaged.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .screens
                    .threads
                    .select_thread(thread_id.clone());
                for idx in 1..=crate::model::MAX_QUEUED_MESSAGES {
                    app.projects[0]
                        .screens
                        .threads
                        .set_reply_draft_for_test(format!(
                            "Queued follow-up {idx} with_a_long_unbreakable_identifier_token_0123456789abcdef"
                        ));
                    assert!(ui::threads::queue_reply(app, &root, true, Some(window), cx));
                }
            });
        });
        pump_until(&app, visual_cx, "10 queued messages persisted", |app| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                return false;
            };
            ws.store
                .thread(&thread_id)
                .is_ok_and(|th| th.queued_messages.len() == crate::model::MAX_QUEUED_MESSAGES)
        });
        app.read_with(visual_cx, |app, _| {
            assert!(app.projects[0].thread_in_progress());
        });

        // Render active queue (full 10 items) + inline edit across all locales and both themes.
        let first_qid = app.read_with(visual_cx, |app, _| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                unreachable!()
            };
            ws.store.thread(&thread_id).unwrap().queued_messages[0]
                .id
                .clone()
        });
        for pref in [ThemePreference::Dark, ThemePreference::Light] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    theme::apply(pref, Some(window), cx);
                    app.update(cx, |app, cx| {
                        app.locale = locale;
                        app.projects[0].screens.threads.invalidate_inputs();
                        app.projects[0].screens.threads.start_queue_edit_for_test(
                            thread_id.clone(),
                            first_qid.clone(),
                            "Edited inline",
                        );
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        }

        // Real Escape keystroke dismisses the inline queue editor and restores root focus.
        visual_cx.simulate_keystrokes("escape");
        visual_cx.run_until_parked();
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                assert!(!app.projects[0].screens.threads.dismiss_overlay());
            });
        });

        // Stop the turn: queue pauses (all 10 items preserved), and close guard MUST NOT fire.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .threads
                    .as_ref()
                    .unwrap()
                    .send(ThreadCommand::Stop {
                        thread_id: thread_id.clone(),
                    });
                app.schedule_poll_if_needed(cx);
            });
        });
        pump_until(
            &app,
            visual_cx,
            "thread interrupted with paused queue",
            |app| {
                let Mode::Project(ws) = &app.projects[0].mode else {
                    return false;
                };
                ws.store.thread(&thread_id).is_ok_and(|th| {
                    th.status == ThreadStatus::Interrupted
                        && th.queued_messages.len() == crate::model::MAX_QUEUED_MESSAGES
                }) && !app.projects[0].thread_in_progress()
            },
        );

        // Render paused queue state (both normal and BudgetExceeded) cleanly.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].screens.threads.changed(&thread_id);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                if let Mode::Project(ws) = &app.projects[0].mode {
                    let mut th = ws.store.thread(&thread_id).unwrap();
                    th.status = ThreadStatus::BudgetExceeded;
                    th.budget.exhausted = Some(crate::model::BudgetDimension::Turns);
                    ws.store.save_thread(&th).unwrap();
                }
                app.projects[0].screens.threads.changed(&thread_id);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
    }

    #[gpui_kit::test]
    fn sidebar_recents_search_filter_palette_inbox_and_thread_search_work_end_to_end(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let seed_a = seeded("alpha-proj", flow_nodes);
        let seed_b = seeded("beta-proj", flow_nodes);
        let root_a = seed_a.dir.0.clone();
        let root_b = seed_b.dir.0.clone();
        let reg_file = seed_a.dir.0.join("registry.json");

        let agent_a = seed_a.ws.store.agents().unwrap()[0].id.clone();
        let agent_b = seed_b.ws.store.agents().unwrap()[0].id.clone();
        let task_a = seed_a
            .ws
            .store
            .create_task(crate::model::TaskInput {
                title: "Refactor checkout pipeline".into(),
                description: "Handle coupon validation safely".into(),
                acceptance_criteria: vec!["Zero regressions".into()],
                priority: crate::model::Priority::High,
                labels: vec!["checkout".into()],
            })
            .unwrap();
        let th_a_active = seed_a
            .ws
            .store
            .create_thread(crate::model::ThreadCreate {
                profile_id: agent_a.clone(),
                title: Some("Alpha active chat".into()),
                model_override: None,
                permission_mode: None,
                location: crate::model::ExecutionLocation::Local,
                task_id: Some(task_a.id.clone()),
                skill_overrides: Default::default(),
            })
            .unwrap();
        seed_a
            .ws
            .store
            .save_thread_item(&crate::model::ThreadItem {
                id: "ti-alpha-1".into(),
                thread_id: th_a_active.id.clone(),
                turn: 1,
                seq: 1,
                created_at: seed_a.ws.store.now().unwrap(),
                kind: ThreadItemKind::AgentMessage {
                    text: "Verified nebula_marker in payment service".into(),
                    streaming: false,
                },
            })
            .unwrap();
        let th_a_archived = seed_a
            .ws
            .store
            .create_thread(crate::model::ThreadCreate {
                profile_id: agent_a,
                title: Some("Alpha old archive".into()),
                model_override: None,
                permission_mode: None,
                location: crate::model::ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        seed_a.ws.store.archive_thread(&th_a_archived.id).unwrap();

        let th_b = seed_b
            .ws
            .store
            .create_thread(crate::model::ThreadCreate {
                profile_id: agent_b,
                title: Some("Beta cross-project chat".into()),
                model_override: None,
                permission_mode: None,
                location: crate::model::ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();

        let f = factory(&fake);
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = SaioApp::new_for_test(
                    root_a.clone(),
                    Some(seed_a.ws),
                    Locale::English,
                    Registry::default().saving_to(reg_file.clone()),
                    f,
                    seed_a.dir.app_db(),
                    cx,
                );
                app.projects.push(ProjectEntry::new(root_b.clone()));
                app.open(1, seed_b.ws);
                app.select(root_a.clone());
                app
            });
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let click = |vcx: &mut VisualTestContext, name: &'static str| {
            let at = vcx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("{name} is rendered"))
                .center();
            vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            draw(vcx);
        };
        draw(visual_cx);

        // 1. Sidebar Recents defaults to AllProjects (excluding archived).
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let (all_rows, _, _) = app.collect_sidebar_recents();
                assert_eq!(all_rows.len(), 2);

                // Narrowing scope to SelectedProject shows only the selected project's live conversations.
                app.sidebar_scope = SidebarScope::SelectedProject;
                let (rows, _, _) = app.collect_sidebar_recents();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].id, th_a_active.id);

                // Filtering by Archived shows the archived thread.
                app.sidebar_scope = SidebarScope::SelectedProject;
                app.sidebar_filter = SidebarThreadFilter::Archived;
                let (arch_rows, _, _) = app.collect_sidebar_recents();
                assert_eq!(arch_rows.len(), 1);
                assert_eq!(arch_rows[0].id, th_a_archived.id);

                // Inline sidebar search finds message body content with a snippet.
                app.sidebar_filter = SidebarThreadFilter::All;
                app.sidebar_search_query = "nebula_marker".into();
                app.sidebar_search_cache = None;
                let (hits, _, _) = app.collect_sidebar_recents();
                assert_eq!(hits.len(), 1);
                assert_eq!(hits[0].id, th_a_active.id);
                assert!(
                    hits[0]
                        .snippet
                        .as_deref()
                        .unwrap()
                        .contains("nebula_marker")
                );
                app.sidebar_search_query.clear();
                app.sidebar_search_cache = None;
            });
        });

        // 2. Project expand/collapse toggles independently (keeping other projects collapsed)
        // and collapsing Recents persists to Registry.
        app.read_with(visual_cx, |app, _| {
            assert!(app.projects[0].expanded);
            assert!(!app.projects[1].expanded);
        });
        assert!(visual_cx.debug_bounds("project-expand-1").is_some());
        click(visual_cx, "project-expand-1");
        app.read_with(visual_cx, |app, _| {
            assert!(app.projects[0].expanded);
            assert!(app.projects[1].expanded);
        });
        click(visual_cx, "project-expand-1");
        app.read_with(visual_cx, |app, _| {
            assert!(!app.projects[1].expanded);
        });

        assert!(visual_cx.debug_bounds("sidebar-recents-toggle").is_some());
        click(visual_cx, "sidebar-recents-toggle");
        draw(visual_cx);
        app.read_with(visual_cx, |app, _| {
            assert!(app.recents_collapsed);
        });
        assert!(Registry::load_from(&reg_file).recents_collapsed);

        // 2b. Older-page pagination remains visible when filtered page is empty and more rows exist.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.set_recents_collapsed(false);
                app.sidebar_filter = SidebarThreadFilter::Guided;
                app.projects[0].sidebar_total_threads = 25;
                cx.notify();
            });
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("sidebar-recents-older").is_some());
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.sidebar_filter = SidebarThreadFilter::All;
                app.projects[0].refresh_summary(app.locale);
                cx.notify();
            });
        });
        draw(visual_cx);

        // 3. Global Command Palette finds conversations (including archived + cross-project) and tasks.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_palette(window, cx);
                app.palette.query = "coupon".into();
                let task_items = command_palette::resolve_items(app);
                assert!(task_items.iter().any(|i| {
                    i.action == PaletteAction::OpenTask(root_a.clone(), task_a.id.clone())
                }));
                app.execute_palette_action(
                    PaletteAction::OpenTask(root_a.clone(), task_a.id.clone()),
                    window,
                    cx,
                );
                assert_eq!(app.projects[0].tab, Tab::Tasks);

                app.open_palette(window, cx);
                app.palette.query = "cross-project".into();
                let th_items = command_palette::resolve_items(app);
                assert!(th_items.iter().any(|i| {
                    i.action == PaletteAction::OpenThread(root_b.clone(), th_b.id.clone())
                }));
                app.execute_palette_action(
                    PaletteAction::OpenThread(root_b.clone(), th_b.id.clone()),
                    window,
                    cx,
                );
                assert_eq!(app.selected.as_ref(), Some(&root_b));
                assert_eq!(
                    app.projects[1].screens.threads.shown_thread_id(),
                    Some(th_b.id.as_str())
                );
            });
        });

        // 4. Inbox Archived filter renders cleanly and lists archived threads.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.inbox.filter = ui::inbox::Filter::Archived;
                app.open_inbox(cx);
                let archived = ui::inbox::collect_threads(app, ui::inbox::Filter::Archived);
                assert_eq!(archived.len(), 1);
                assert_eq!(archived[0].thread_id, th_a_archived.id);
            });
        });
        draw(visual_cx);

        // 5. Open thread -> toggle in-conversation search, match count, dismiss on Escape,
        // and open archived thread -> restore via ThreadCommand::Unarchive.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.open_thread(root_a.clone(), th_a_active.id.clone(), cx);
            });
        });
        draw(visual_cx);
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                ui::threads::toggle_thread_search(app, 0, window, cx);
            });
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("thread-search-bar").is_some());
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let Mode::Project(ws) = &app.projects[0].mode else {
                    unreachable!();
                };
                let (items, _) = ws.store.thread_items_lenient(&th_a_active.id).unwrap();
                assert_eq!(
                    ui::threads::matching_item_indices(&items, "nebula_marker"),
                    vec![0]
                );
                assert!(app.projects[0].screens.threads.dismiss_overlay());
            });
        });

        // Prime an Archived sidebar search cache before restoring, then verify restore invalidates it.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                app.sidebar_filter = SidebarThreadFilter::Archived;
                app.sidebar_search_query = "archive".into();
                let (before_rows, _, _) = app.collect_sidebar_recents();
                assert_eq!(before_rows.len(), 1);
            });
        });
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.open_thread(root_a.clone(), th_a_archived.id.clone(), cx);
            });
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("thread-restore-archived").is_some());
        click(visual_cx, "thread-restore-archived");
        pump_until(&app, visual_cx, "archived thread restored", |app| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                return false;
            };
            ws.store
                .thread(&th_a_archived.id)
                .is_ok_and(|th| !th.archived && th.status == ThreadStatus::Idle)
        });
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let (after_rows, _, _) = app.collect_sidebar_recents();
                assert!(
                    after_rows.is_empty(),
                    "restoring must invalidate archived search cache"
                );
            });
        });
    }

    #[gpui_kit::test]
    fn auto_update_startup_check_hover_card_release_notes_and_apply(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let config = Scratch::new("auto-update-flow");
        let reg_file = config.0.join("recent.json");
        let release = update::ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            commit_sha: Some("b26542a".into()),
            published_at: "2026-12-09T12:00:00Z".into(),
            notes_markdown: "## Release highlights\n- Faster builds\n- Safe Markdown".into(),
            release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
            assets: vec![
                update::ReleaseAsset {
                    name: "saio-9.9.9-x86_64-setup.exe".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio-9.9.9-x86_64-setup.exe".into(),
                    size: 16,
                },
                update::ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
        };
        let updater = Arc::new(update::FakeUpdateBackend::with_available_release(
            release,
            b"verified-setup-exe".to_vec(),
        ));
        let updater_ref = updater.clone();

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::launch(
                    None,
                    Locale::English,
                    Registry::default().saving_to(reg_file.clone()),
                    factory(&fake),
                    updater,
                    config.app_db(),
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let click = |vcx: &mut VisualTestContext, selector: &'static str| {
            let bounds = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("expected debug selector `{selector}`"));
            let at = bounds.center();
            vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            draw(vcx);
        };

        pump_until(&app, visual_cx, "update available", |app| {
            matches!(app.update_state, UpdateState::Available(_))
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("titlebar-update-btn").is_some());
        assert!(visual_cx.debug_bounds("update-popover-card").is_none());

        // Hover over Update button -> VS Code-style hover card appears with Release Notes button.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.update_button_hovered = true;
                cx.notify();
            });
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("update-popover-card").is_some());
        assert!(
            visual_cx
                .debug_bounds("update-popover-release-notes")
                .is_some()
        );

        // Click Release Notes -> opens GlobalView::ReleaseNotes and dismisses popover.
        click(visual_cx, "update-popover-release-notes");
        draw(visual_cx);
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.global_view, GlobalView::ReleaseNotes);
            assert!(!app.update_button_hovered);
        });
        assert!(visual_cx.debug_bounds("release-notes-download").is_some());

        // Download & verify staged update.
        click(visual_cx, "release-notes-download");
        pump_until(&app, visual_cx, "update ready to restart", |app| {
            matches!(app.update_state, UpdateState::ReadyToRestart(_))
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("release-notes-restart").is_some());

        // Render App Settings -> Updates across all locales & both themes.
        for locale in Locale::ALL {
            for pref in [ThemePreference::Light, ThemePreference::Dark] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_locale(locale);
                        app.set_theme(pref, Some(window), cx);
                        app.global_view = GlobalView::Settings;
                        cx.notify();
                    });
                });
                draw(visual_cx);
                assert!(visual_cx.debug_bounds("app-updates-check-now").is_some());
                assert!(visual_cx.debug_bounds("app-updates-restart").is_some());
            }
        }

        // Toggle preferences and verify persistence.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                app.set_check_updates_on_startup(false);
                app.set_show_release_notes_after_update(false);
            });
        });
        let saved = Registry::load_from(&reg_file);
        assert!(!saved.check_updates_on_startup);
        assert!(!saved.show_release_notes_after_update);

        // Restart to update applies the staged update once locks are clear.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.request_restart_to_update(cx);
            });
        });
        app.read_with(visual_cx, |app, _| {
            assert_eq!(app.quit, Quit::Leaving);
        });
        assert_eq!(updater_ref.applied.lock().unwrap().len(), 1);
    }

    #[gpui_kit::test]
    fn auto_update_skips_startup_check_when_disabled_and_opens_notes_after_upgrade(
        cx: &mut TestAppContext,
    ) {
        init_test_app(cx);
        let fake = Scripted::shared();
        let config = Scratch::new("auto-update-post-upgrade");
        let reg_file = config.0.join("recent.json");
        let mut reg = Registry::default().saving_to(reg_file.clone());
        reg.check_updates_on_startup = false;
        reg.show_release_notes_after_update = true;
        reg.last_seen_version = Some("0.0.1".into());

        let updater = Arc::new(update::FakeUpdateBackend::idle_up_to_date());
        let updater_ref = updater.clone();

        let app = cx.new(|cx| {
            SaioApp::launch(
                None,
                Locale::English,
                reg,
                factory(&fake),
                updater,
                config.app_db(),
                cx,
            )
        });

        app.read_with(cx, |app, _| {
            assert_eq!(app.global_view, GlobalView::ReleaseNotes);
            assert_eq!(app.update_state, UpdateState::Idle);
            assert_eq!(
                app.registry.last_seen_version.as_deref(),
                Some(update::CURRENT_VERSION)
            );
        });
        assert_eq!(
            updater_ref.checks.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        let persisted = Registry::load_from(&reg_file);
        assert_eq!(
            persisted.last_seen_version.as_deref(),
            Some(update::CURRENT_VERSION)
        );
    }

    #[gpui_kit::test]
    fn auto_update_restart_respects_close_guard_when_run_active(cx: &mut TestAppContext) {
        init_test_app(cx);
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let seed = seeded("update-close-guard", flow_nodes);
        let root = project::canonical(&seed.dir.0).unwrap();
        let updater = Arc::new(update::FakeUpdateBackend::idle_up_to_date());
        let updater_ref = updater.clone();

        let app = cx.new(|cx| {
            SaioApp::new_for_test_with_updater(
                root,
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                updater,
                seed.app_db.clone(),
                cx,
            )
        });

        app.update(cx, |app, cx| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                unreachable!();
            };
            let task = ws.store.tasks().unwrap()[0].id.clone();
            let flow = ws.store.flows().unwrap()[0].id.clone();
            app.projects[0]
                .runner
                .as_ref()
                .unwrap()
                .start(&task, &flow)
                .unwrap();
            app.tick(cx);
        });
        pump_until(&app, cx, "run active", |app| app.work_in_progress());

        app.update(cx, |app, cx| {
            app.update_state = UpdateState::ReadyToRestart(StagedUpdate {
                release: update::ReleaseInfo {
                    version: "9.9.9".into(),
                    tag: "v9.9.9".into(),
                    commit_sha: None,
                    published_at: "2026-12-09T00:00:00Z".into(),
                    notes_markdown: String::new(),
                    release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
                    assets: Vec::new(),
                },
                artifact_path: seed.dir.0.join("fake-setup.exe"),
                sha256: "0".repeat(64),
                apply_mode: ApplyMode::LaunchInstaller,
            });
            app.request_restart_to_update(cx);
            assert_eq!(app.quit, Quit::Asking);
        });
        assert!(updater_ref.applied.lock().unwrap().is_empty());

        app.update(cx, |app, cx| {
            app.answer(Answer::Stay, cx);
            assert_eq!(app.quit, Quit::Idle);
            assert!(app.pending_update_apply.is_none());
        });
        assert!(updater_ref.applied.lock().unwrap().is_empty());

        fake.hold_agent.store(false, Ordering::SeqCst);
        app.update(cx, |app, _| app.leave());
        pump_until(&app, cx, "shutdown finishes", |app| {
            app.quit == Quit::Leaving
        });
        // Stay cancelled the pending update apply, so normal quit must not launch it.
        assert!(updater_ref.applied.lock().unwrap().is_empty());
    }
}
