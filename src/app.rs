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
    AgentProfile, AgentRole, ApprovalAction, ApprovalStatus, GitJobAction, GitJobStatus,
    NodeStatus, Provider, RunStatus, Skill, SkillBudgetConfig, TaskStatus, ThreadApprovalStatus,
    ThreadItemKind, ThreadStatus, WorkflowDefinition,
};
use crate::project::{self, Registry, ThemePreference, Workspace};
use crate::run::automation::{AutomationHandle, AutomationNotice};
use crate::run::logs;
use crate::run::thread::{ThreadLimits, ThreadNotice, ThreadSupervisor};
use crate::run::{Backend, Notice, Runner};
use crate::store::{SearchOptions, Store, ThreadSearchFilter};
use crate::theme::{self, Tone};
use crate::ui::command_palette::{self, PaletteAction};
use crate::ui::{self, Toasts};
use crate::update::{
    self, ApplyMode, ReleaseInfo, StagedUpdate, UpdateBackend, UpdateEvent, UpdateHandle,
    UpdateState, UpdateStorage,
};

mod body;
mod chrome;
mod commands;
#[cfg(all(target_os = "windows", not(test)))]
mod dialogs_windows;
mod lifecycle;
mod navigation;
mod placement;
mod project_entry;
mod projects;
mod rail;
mod runtime;
mod sidebar;
#[cfg(test)]
mod tests;

#[cfg(all(target_os = "windows", not(test)))]
use dialogs_windows::{pick_file_windows, pick_folder_windows, save_file_windows};

actions!(
    saio,
    [
        OpenCommandPalette,
        ToggleSidebar,
        ToggleInspector,
        FindInThread,
        ToggleSidebarSearch,
        DismissOverlay,
        SubmitComposer,
        UndoFlowEdit,
        RedoFlowEdit
    ]
);

/// The sidebar shortcut as shown to the user. `bind_keys` binds it.
pub(crate) const SIDEBAR_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘B"
} else {
    "Ctrl+B"
};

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

    #[cfg(target_os = "macos")]
    let (undo_key, redo_key, redo_shift_key) = ("cmd-z", "cmd-y", "cmd-shift-z");
    #[cfg(not(target_os = "macos"))]
    let (undo_key, redo_key, redo_shift_key) = ("ctrl-z", "ctrl-y", "ctrl-shift-z");

    cx.bind_keys([
        KeyBinding::new(palette_key, OpenCommandPalette, None),
        KeyBinding::new(sidebar_key, ToggleSidebar, None),
        KeyBinding::new(inspector_key, ToggleInspector, None),
        KeyBinding::new(find_key, FindInThread, None),
        KeyBinding::new(sidebar_search_key, ToggleSidebarSearch, None),
        KeyBinding::new("escape", DismissOverlay, None),
        KeyBinding::new(submit_key, SubmitComposer, None),
        // A focused text field takes these first, for its own text.
        KeyBinding::new(undo_key, UndoFlowEdit, None),
        KeyBinding::new(redo_shift_key, RedoFlowEdit, None),
        KeyBinding::new(redo_key, RedoFlowEdit, None),
    ]);
}

/// How the app makes the backend of a project from its folder. The real one runs Git and the
/// native clients, and tests hand in a fake, so no test starts a client.
pub type BackendFactory = Arc<dyn Fn(&Path) -> Arc<dyn Backend> + Send + Sync>;

/// Periodic poll intervals while work is active or shutting down. Zero polling when idle.
const LIVE_POLL: Duration = Duration::from_millis(500);
const COUNTDOWN_POLL: Duration = Duration::from_secs(1);
const FAST_POLL: Duration = Duration::from_millis(100);

/// Open sidebar default and bounds, plus icon rail width when folded.
const SIDEBAR_DEFAULT: f32 = 260.0;
const SIDEBAR_RANGE: std::ops::RangeInclusive<f32> = 200.0..=420.0;
const RAIL_WIDTH: f32 = 56.0;
const FOLD_THRESHOLD: f32 = 150.0;

/// Conversation inspector default width and bounds.
pub(crate) const INSPECTOR_DEFAULT: f32 = 340.0;
pub(crate) const INSPECTOR_RANGE: std::ops::RangeInclusive<f32> = 280.0..=520.0;

/// How many recent runs each workspace shows inline before "See all", and page size when loading older.
const SIDEBAR_RUNS_PREVIEW: usize = 5;
const SIDEBAR_RUNS_PAGE: usize = 20;

/// Touchpad pixels that count as one wheel notch of zoom.
const TOUCHPAD_STEP: f32 = 50.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GlobalView {
    #[default]
    Project,
    Inbox,
    AgentsHub,
    Workflows,
    Settings,
    ReleaseNotes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AgentsHubTab {
    #[default]
    Agents,
    Roles,
    Skills,
    Instructions,
}

#[cfg_attr(any(not(target_os = "windows"), test), allow(dead_code))]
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
    Archived,
}

impl SidebarThreadFilter {
    pub(crate) const ALL: [Self; 4] = [Self::All, Self::Active, Self::Attention, Self::Archived];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::All => "nav.sidebar.filter.all",
            Self::Active => "nav.sidebar.filter.active",
            Self::Attention => "nav.sidebar.filter.attention",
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
    pub updated_at: String,
    pub attention_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidebarRun {
    pub id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    /// See `Run::is_blocked`.
    pub blocked: bool,
    pub created_at: String,
    pub cost_usd: f64,
    /// A client of the run reports no cost, so zero is not a price.
    pub cost_unreported: bool,
    pub attention_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StartErrorRecord {
    pub id: u64,
    pub flow_id: String,
    pub flow_name: String,
    pub refusal: ui::runs::Refusal,
    pub at: String,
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
    BlockedStep {
        node_id: String,
    },
    ThreadApproval {
        thread_id: String,
        preview: String,
    },
    RunStartFailed {
        id: u64,
        refusal: ui::runs::Refusal,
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
    Policies,
    Memory,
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
    /// `automation`, `runner` and `threads` are declared before `workspace` so an implicit drop
    /// always stops every worker before `.saio/lock` on `workspace` is released.
    pub automation: crate::error::Result<AutomationHandle>,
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
    pub policies: ui::policies::State,
    pub memory: ui::memory::State,
}

pub(crate) struct ProjectEntry {
    pub root: PathBuf,
    /// The workers of the open project. Declared before `mode` so all stop first while
    /// `.saio/lock` is still held: dropping them interrupts active runs and thread turns.
    pub automation: Option<AutomationHandle>,
    pub runner: Option<Runner>,
    pub threads: Option<ThreadSupervisor>,
    pub triggers: crate::run::triggers::TriggerEvaluator,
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
    /// Conversations and runs executing at the last refresh. One that waits on the
    /// operator does not count.
    pub working: usize,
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
    pub inbox_tasks: Vec<crate::model::Task>,
    pub sidebar_runs_limit: usize,
    /// Cached pending approvals and agent questions for Inbox.
    pub attention_items: Vec<AttentionItem>,
    /// Recent refused workflow run starts kept visible in Inbox until dismissed or resolved.
    pub start_errors: Vec<StartErrorRecord>,
    pub next_start_error_id: u64,
    /// Cached project `ToolPolicy` and revision counter so workflow validation never queries
    /// SQLite per frame.
    pub cached_tool_policy: Option<crate::model::ToolPolicy>,
    pub policy_gen: u64,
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
    pub(crate) release_notes_return_view: GlobalView,
    pub(crate) agents_hub_tab: AgentsHubTab,
    pub(crate) inbox: ui::inbox::State,
    pub(crate) agents_ui: ui::agents::State,
    pub(crate) roles_ui: ui::roles::State,
    pub(crate) skills_ui: ui::skills::State,
    pub(crate) instructions_ui: ui::instructions::State,
    pub(crate) workflows_ui: ui::workflows::State,
    pub(crate) backend: BackendFactory,
    /// The app-wide database that holds the provider settings.
    pub(crate) app_db: PathBuf,
    /// `None` when the app database could not be opened.
    pub(crate) app_store: Option<Store>,
    /// Provider checks still running. Providers belong to the app, not to a project.
    pub(crate) providers_ui: ui::providers::State,
    /// A conversation was working at the last tick.
    turns_running: bool,
    /// How much waited on the operator and how much was working at the last tick.
    seen_work: (usize, usize),
    /// The window to flag when something needs the operator, known after the first frame.
    window: Option<AnyWindowHandle>,
    #[cfg(test)]
    pub(crate) attention_requests: usize,
    /// The App Settings conversation limit fields, made on first render.
    pub(crate) conversation_inputs: Option<ui::app_settings::ConversationInputs>,
    /// The section App Settings shows.
    pub(crate) app_settings_section: ui::app_settings::Section,
    pub(crate) locale: Locale,
    pub(crate) registry: Registry,
    pub(crate) toasts: Toasts,
    title: String,
    pub(crate) quit: Quit,
    pub(crate) project_close: Option<PathBuf>,
    pub(crate) sidebar_open: bool,
    sidebar_width: f32,
    sidebar_resize: Option<Entity<ResizableState>>,
    /// Ctrl+wheel distance not yet worth a zoom step.
    zoom_scroll: f32,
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
    modal_focus: Option<FocusHandle>,
    focus_before_modal: Option<WeakFocusHandle>,
    pub(crate) updater: UpdateHandle,
    pub(crate) update_state: UpdateState,
    pub(crate) cached_release_notes: Option<ReleaseInfo>,
    pub(crate) update_button_hovered: bool,
    pub(crate) update_card_hovered: bool,
    pub(crate) update_popover_pinned: bool,
    pub(crate) update_popover_close_task: Option<Task<()>>,
    pending_update_apply: Option<StagedUpdate>,
    focus_handle: FocusHandle,
    /// Returns focus to the shell when the focused control goes away, so shortcuts keep working.
    focus_lost: Option<Subscription>,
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

fn matches_sidebar_filter(
    filter: SidebarThreadFilter,
    status: ThreadStatus,
    archived: bool,
    attention_count: usize,
) -> bool {
    match filter {
        SidebarThreadFilter::All => true,
        SidebarThreadFilter::Active => !archived && status.is_active(),
        SidebarThreadFilter::Attention => {
            !archived && (attention_count > 0 || status == ThreadStatus::AwaitingApproval)
        }
        SidebarThreadFilter::Archived => archived,
    }
}
