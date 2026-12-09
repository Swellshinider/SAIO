//! Threads & Chat: unified New Thread launcher (interactive chat OR quick workflow launch)
//! and multi-turn conversation stream with inline approvals, collapsible reasoning/tool/diff
//! rows, budget progress bars, and a collapsible right-hand Inspector.
//!
//! Agent messages and reasoning summaries render with SAIO's safe Markdown subset (`ui::markdown`,
//! ADR-0019: no HTML, no image loads, no clickable links, strict parser bounds). Tool I/O, diffs,
//! approvals, and errors stay strictly plain text per ADR-0015 and ADR-0016.

use std::collections::HashMap;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Enter as InputEnter, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea,
    TextareaState,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab as UiTab, TabBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, ResizableState, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{changes, error_text, markdown, run_card, runs};
use crate::app::{INSPECTOR_RANGE, Mode, ProjectEntry, SaioApp, SettingsTab, SubmitComposer, Tab};
use crate::i18n::Locale;
use crate::model::{Priority, Task, *};
use crate::providers;
use crate::run::file_context;
use crate::run::guide::guided_stages;
use crate::run::session::MAX_OPERATOR_MESSAGE_CHARS;
use crate::run::thread::{GuideAction, ThreadCommand};
use crate::run::{RunTaskSource, RunThreadTarget, Runner};
use crate::theme::{self, Tone};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerMode {
    #[default]
    Chat,
    Workflow,
    /// A chat that follows a guided workflow's stages.
    Guided,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerMode {
    /// Driven by an inline `@query` token inside the composer textarea.
    InlineMention { start: usize },
    /// Opened explicitly from the composer toolbar Attach file button.
    Manual,
}

#[derive(Default)]
struct FilePickerState {
    open: bool,
    mode: Option<PickerMode>,
    /// `(thread_id, profile_id)` whose file list is currently cached.
    loaded_for: Option<(Option<String>, Option<String>)>,
    /// `(thread_id, profile_id)` of the most recently requested `ListFiles`.
    pending_key: Option<(Option<String>, Option<String>)>,
    loading: bool,
    files: Vec<String>,
    truncated: bool,
    query: String,
    selected: usize,
    /// Prevents immediately re-opening an inline `@` mention dismissed with Escape.
    dismissed_mention: Option<(Option<String>, usize)>,
    search_input: Option<(Entity<InputState>, Subscription)>,
}

impl FilePickerState {
    fn move_selection(&mut self, delta: isize, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(count - 1) as isize;
        self.selected = (current + delta).rem_euclid(count as isize) as usize;
    }

    fn close(&mut self, current_target: Option<String>, remember_dismissed: bool) {
        if remember_dismissed && let Some(PickerMode::InlineMention { start }) = self.mode {
            self.dismissed_mention = Some((current_target, start));
        }
        self.open = false;
        self.mode = None;
        self.query.clear();
        self.selected = 0;
        self.search_input = None;
    }
}

const FILE_PICKER_VISIBLE_LIMIT: usize = 40;
/// Show a gentle character count badge when the draft exceeds 80% of the operator message cap.
const CHAR_HINT_THRESHOLD: usize = (MAX_OPERATOR_MESSAGE_CHARS * 4) / 5;

pub struct State {
    pub(crate) changes: changes::State,
    /// `None` renders the centered New Thread launcher; `Some(id)` opens that thread's stream.
    selected: Option<String>,
    composer_mode: ComposerMode,
    /// Draft text in the New Thread / Workflow launcher composer.
    prompt: String,
    /// Attached workspace file paths for the New Thread launcher (Chat / Guided).
    prompt_attachments: Vec<String>,
    selected_profile: Option<String>,
    model_override: Option<String>,
    permission_mode: Option<PermissionMode>,
    location: ExecutionLocation,
    /// `None` creates a new task from `prompt`; `Some(id)` runs an existing task (Workflow mode).
    selected_task: Option<String>,
    selected_flow: Option<String>,
    /// The guided workflow picked in Guided mode.
    selected_guide: Option<String>,
    /// Per-conversation global skill overrides for a brand-new thread before turn 1.
    draft_skill_overrides: ThreadSkillOverrides,
    /// Per-thread draft text in the active thread's bottom reply dock.
    reply_drafts: HashMap<String, String>,
    /// Per-thread attached workspace file paths in the active thread's bottom reply dock.
    reply_attachments: HashMap<String, Vec<String>>,
    /// State for the inline `@file` autocomplete and manual file picker popover.
    file_picker: FilePickerState,
    /// Prevents duplicate `StartThread` dispatches while the worker is opening the session.
    pending_start: bool,
    /// Inline title editing state for the active thread header.
    editing_title: bool,
    title_draft: String,
    /// Inline find-in-conversation search bar state (`Ctrl+F` / header button).
    search_open: bool,
    search_query: String,
    search_active_match: usize,
    search_scroll_pending: bool,
    /// Inline editor state for a queued follow-up message `(thread_id, message_id)`.
    editing_queue: Option<(String, String)>,
    queue_edit_draft: String,
    confirm_archive: bool,
    /// Dismissible error key from the thread supervisor or runner.
    problem: Option<String>,
    /// Collapsible disclosure state for reasoning, tool calls, diffs, and inline run previews.
    pub(crate) folds: HashMap<String, bool>,
    /// Cached store snapshots (reloaded on `stale`, never queried per frame).
    stale: bool,
    cached_agents: Option<Vec<AgentProfile>>,
    cached_policy: Option<ToolPolicy>,
    cached_providers: Option<Vec<Provider>>,
    cached_tasks: Option<Vec<Task>>,
    cached_flows: Option<(Vec<WorkflowDefinition>, usize)>,
    /// `(id, name)` of the workflows a conversation can follow (`guided_stages` accepts them).
    cached_guided: Option<Vec<(String, String)>>,
    /// Ordered stage title preview per guided workflow ID (`Plan → Approve plan → Build → Review`).
    cached_guided_previews: HashMap<String, String>,
    cached_thread: Option<(Thread, Vec<ThreadItem>, usize)>,
    /// Live `(Run, Vec<Approval>)` snapshots for every `RunCard` item in `cached_thread`.
    pub(crate) cached_runs: HashMap<String, (Run, Vec<Approval>)>,
    /// Active run ID in this project (for `can_resume` checks on interrupted inline run cards).
    pub(crate) cached_active_run: Option<String>,
    /// Draft answers for inline agent questions inside embedded `RunCard`s.
    pub(crate) run_answers: HashMap<run_card::AnswerKey, String>,
    /// Lazy GPUI textarea entities for inline agent questions inside embedded `RunCard`s.
    pub(crate) run_answer_inputs:
        HashMap<run_card::AnswerKey, (Entity<TextareaState>, Subscription)>,
    /// Inline cancel confirmation state for a specific `run_id` inside a `RunCard`.
    pub(crate) confirm_cancel_run: Option<String>,
    /// Select the newly created thread when `Notice::ThreadRunStarted` arrives.
    follow_thread_run: bool,
    /// Draft text saved before launching a workflow so async `prepare` failures restore it.
    pending_workflow_draft: Option<(Option<String>, String)>,
    /// Lazy GPUI entities & subscriptions.
    prompt_input: Option<(Entity<TextareaState>, Subscription)>,
    reply_input: Option<(Entity<TextareaState>, Subscription)>,
    title_input: Option<(Entity<InputState>, Subscription)>,
    search_input: Option<(Entity<InputState>, Subscription)>,
    queue_edit_input: Option<(Entity<TextareaState>, Subscription)>,
    split: Option<Entity<ResizableState>>,
    scroll: ScrollHandle,
    last_item_count: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            changes: changes::State::default(),
            selected: None,
            composer_mode: ComposerMode::Chat,
            prompt: String::new(),
            prompt_attachments: Vec::new(),
            selected_profile: None,
            model_override: None,
            permission_mode: None,
            location: ExecutionLocation::Worktree,
            selected_task: None,
            selected_flow: None,
            selected_guide: None,
            draft_skill_overrides: ThreadSkillOverrides::default(),
            reply_drafts: HashMap::new(),
            reply_attachments: HashMap::new(),
            file_picker: FilePickerState::default(),
            pending_start: false,
            editing_title: false,
            title_draft: String::new(),
            search_open: false,
            search_query: String::new(),
            search_active_match: 0,
            search_scroll_pending: false,
            editing_queue: None,
            queue_edit_draft: String::new(),
            confirm_archive: false,
            problem: None,
            folds: HashMap::new(),
            stale: true,
            cached_agents: None,
            cached_policy: None,
            cached_providers: None,
            cached_tasks: None,
            cached_flows: None,
            cached_guided: None,
            cached_guided_previews: HashMap::new(),
            cached_thread: None,
            cached_runs: HashMap::new(),
            cached_active_run: None,
            run_answers: HashMap::new(),
            run_answer_inputs: HashMap::new(),
            confirm_cancel_run: None,
            follow_thread_run: false,
            pending_workflow_draft: None,
            prompt_input: None,
            reply_input: None,
            title_input: None,
            search_input: None,
            queue_edit_input: None,
            split: None,
            scroll: ScrollHandle::new(),
            last_item_count: 0,
        }
    }
}

impl State {
    /// A provider changed: the next frame reloads them.
    pub fn providers_changed(&mut self) {
        self.cached_providers = None;
    }

    pub fn refresh(&mut self) {
        self.stale = true;
        self.cached_agents = None;
        self.cached_policy = None;
        self.cached_providers = None;
        self.cached_tasks = None;
        self.cached_flows = None;
        self.cached_guided = None;
        self.cached_guided_previews.clear();
        self.cached_thread = None;
        self.cached_runs.clear();
        self.cached_active_run = None;
        self.file_picker.loaded_for = None;
    }

    pub fn open_new(&mut self) {
        self.changes.clear_view();
        self.selected = None;
        self.composer_mode = ComposerMode::Chat;
        self.selected_task = None;
        self.draft_skill_overrides.clear();
        self.editing_title = false;
        self.search_open = false;
        self.search_query.clear();
        self.search_active_match = 0;
        self.search_scroll_pending = false;
        self.search_input = None;
        self.editing_queue = None;
        self.queue_edit_draft.clear();
        self.queue_edit_input = None;
        self.confirm_archive = false;
        self.confirm_cancel_run = None;
        self.problem = None;
        self.pending_start = false;
        self.prompt_input = None;
        self.file_picker.close(None, false);
        self.file_picker.loaded_for = None;
        self.file_picker.dismissed_mention = None;
        self.refresh();
    }

    pub fn open_new_workflow(&mut self) {
        self.open_new();
        self.composer_mode = ComposerMode::Workflow;
        self.prompt_input = None;
    }

    /// Opens the New Thread composer in Chat mode pre-filled with an existing task's title,
    /// description, and acceptance criteria so the operator can edit before sending.
    pub fn open_from_task(&mut self, task: &Task, locale: Locale) {
        self.open_new();
        self.composer_mode = ComposerMode::Chat;
        self.selected_task = Some(task.id.clone());
        self.prompt = format_task_prompt(task, locale);
        self.prompt_input = None;
    }

    pub fn follow_next_thread_run(&mut self) {
        self.follow_thread_run = true;
    }

    pub fn select_thread(&mut self, thread_id: String) {
        if self.selected.as_deref() != Some(thread_id.as_str()) {
            self.changes.clear_view();
            self.selected = Some(thread_id);
            self.editing_title = false;
            self.search_open = false;
            self.search_query.clear();
            self.search_active_match = 0;
            self.search_scroll_pending = false;
            self.search_input = None;
            self.editing_queue = None;
            self.queue_edit_draft.clear();
            self.confirm_archive = false;
            self.confirm_cancel_run = None;
            self.problem = None;
            self.last_item_count = 0;
            self.reply_input = None;
            self.title_input = None;
            self.queue_edit_input = None;
            self.run_answer_inputs.clear();
            self.file_picker.close(self.selected.clone(), false);
            self.file_picker.loaded_for = None;
            self.file_picker.dismissed_mention = None;
        }
        self.cached_thread = None;
        self.cached_agents = None;
        self.cached_policy = None;
        self.cached_runs.clear();
        self.stale = true;
    }

    pub fn on_thread_created(&mut self, thread_id: String) {
        self.pending_start = false;
        self.prompt.clear();
        self.prompt_attachments.clear();
        self.selected_task = None;
        self.prompt_input = None;
        self.file_picker.close(None, false);
        self.select_thread(thread_id);
    }

    /// Called when `Runner` emits `Notice::ThreadRunStarted { run_id, thread_id }`.
    pub fn on_thread_run_started(&mut self, thread_id: String) {
        self.pending_workflow_draft = None;
        if self.follow_thread_run {
            self.follow_thread_run = false;
            self.prompt.clear();
            self.selected_task = None;
            self.prompt_input = None;
            self.select_thread(thread_id);
        } else if self.selected.as_deref() == Some(thread_id.as_str()) {
            self.cached_thread = None;
            self.cached_runs.clear();
            self.cached_tasks = None;
            self.stale = true;
            self.scroll.scroll_to_bottom();
        } else {
            self.cached_tasks = None;
            self.stale = true;
        }
    }

    /// Targeted refresh when a workflow run changes so inline `RunCard`s stay in sync with Runs.
    /// Keeps the last rendered `cached_runs` in place until `ensure_data` swaps in the fresh
    /// snapshot, avoiding blank frames between `Notice::Changed` and the next draw.
    /// Preserves any open cancel confirmation across ordinary runtime ticks; `reconcile_cancel_confirm`
    /// clears it once the run is no longer cancellable.
    pub fn on_run_changed(&mut self, _run_id: &str) {
        self.stale = true;
        self.cached_active_run = None;
        self.cached_tasks = None;
        self.cached_flows = None;
    }

    /// Drops an open inline cancel confirmation once the target run is no longer cancellable
    /// (or is no longer part of the currently displayed thread).
    pub(crate) fn reconcile_cancel_confirm(&mut self) {
        if let Some(confirm_id) = self.confirm_cancel_run.as_deref()
            && !self
                .cached_runs
                .get(confirm_id)
                .is_some_and(|(run, _)| runs::can_cancel(run))
        {
            self.confirm_cancel_run = None;
        }
    }

    /// Closes an open inline queued-message editor once that message has been dispatched or removed.
    pub(crate) fn reconcile_queue_edit(&mut self) {
        let Some((edit_tid, edit_mid)) = self.editing_queue.as_ref() else {
            return;
        };
        let still_present = self.cached_thread.as_ref().is_some_and(|(thread, _, _)| {
            thread.id == *edit_tid
                && !thread.archived
                && thread.queued_messages.iter().any(|m| m.id == *edit_mid)
        });
        if !still_present {
            self.editing_queue = None;
            self.queue_edit_draft.clear();
            self.queue_edit_input = None;
        }
    }

    /// Called when `Runner` emits `Notice::Failed` so pending thread navigation and drafts recover.
    pub fn on_run_failed(&mut self) {
        self.follow_thread_run = false;
        if let Some((thread_id, draft)) = self.pending_workflow_draft.take() {
            self.restore_failed_draft(thread_id.as_deref(), draft, Vec::new());
        }
        self.refresh();
    }

    pub fn on_thread_archived(&mut self, thread_id: &str) {
        self.changes.archive(thread_id);
        self.reply_drafts.remove(thread_id);
        self.reply_attachments.remove(thread_id);
        if self.selected.as_deref() == Some(thread_id) {
            self.open_new();
        } else {
            self.refresh();
        }
    }

    pub fn on_start_failed(&mut self) {
        self.pending_start = false;
    }

    pub fn on_files(&mut self, thread_id: Option<&str>, files: Vec<String>, truncated: bool) {
        if self.selected.as_deref() == thread_id {
            let key = self
                .file_picker
                .pending_key
                .take()
                .filter(|(tid, _)| tid.as_deref() == thread_id)
                .unwrap_or_else(|| (thread_id.map(str::to_owned), self.selected_profile.clone()));
            self.file_picker.loaded_for = Some(key);
            self.file_picker.loading = false;
            self.file_picker.files = files;
            self.file_picker.truncated = truncated;
            self.file_picker.selected = 0;
        }
    }

    pub fn file_picker_open(&self) -> bool {
        self.file_picker.open
    }

    pub fn restore_failed_draft(
        &mut self,
        thread_id: Option<&str>,
        text: String,
        attachments: Vec<String>,
    ) {
        match thread_id {
            None => {
                self.pending_start = false;
                if self.prompt.trim().is_empty() {
                    self.prompt = text;
                    self.prompt_input = None;
                }
                if self.prompt_attachments.is_empty() && !attachments.is_empty() {
                    self.prompt_attachments = attachments;
                }
            }
            Some(id) => {
                let entry = self.reply_drafts.entry(id.to_owned()).or_default();
                if entry.trim().is_empty() {
                    *entry = text;
                    if self.selected.as_deref() == Some(id) {
                        self.reply_input = None;
                    }
                }
                if !attachments.is_empty() {
                    let att_entry = self.reply_attachments.entry(id.to_owned()).or_default();
                    if att_entry.is_empty() {
                        *att_entry = attachments;
                    }
                }
            }
        }
    }

    pub(crate) fn current_attachments(&self) -> &[String] {
        match self.selected.as_deref() {
            None => &self.prompt_attachments,
            Some(id) => self.reply_attachments.get(id).map_or(&[], Vec::as_slice),
        }
    }

    fn current_attachments_mut(&mut self) -> &mut Vec<String> {
        match self.selected.clone() {
            None => &mut self.prompt_attachments,
            Some(id) => self.reply_attachments.entry(id).or_default(),
        }
    }

    pub(crate) fn add_attachment(&mut self, path: String) -> bool {
        let normalized = path.trim().replace('\\', "/");
        let normalized = normalized
            .strip_prefix("./")
            .unwrap_or(&normalized)
            .to_owned();
        if normalized.is_empty() {
            return false;
        }
        let list = self.current_attachments_mut();
        let dup = list.iter().any(|existing| {
            if cfg!(windows) {
                existing.eq_ignore_ascii_case(&normalized)
            } else {
                existing == &normalized
            }
        });
        if dup {
            return true;
        }
        if list.len() >= MAX_ATTACHED_FILES {
            return false;
        }
        list.push(normalized);
        true
    }

    pub(crate) fn remove_attachment(&mut self, path: &str) {
        let list = self.current_attachments_mut();
        list.retain(|p| p != path);
    }

    fn filtered_picker_files(&self) -> Vec<String> {
        file_context::filter_files(
            &self.file_picker.files,
            &self.file_picker.query,
            self.current_attachments(),
            FILE_PICKER_VISIBLE_LIMIT,
        )
    }

    pub(crate) fn current_reply_draft(&self) -> &str {
        self.selected
            .as_deref()
            .and_then(|id| self.reply_drafts.get(id))
            .map_or("", String::as_str)
    }

    pub(crate) fn changes_data(&self) -> Option<(&Thread, &[ThreadItem])> {
        self.cached_thread
            .as_ref()
            .map(|(thread, items, _)| (thread, items.as_slice()))
    }

    pub fn shown_thread_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn changed(&mut self, thread_id: &str) {
        self.changes.changed(thread_id);
        if self.selected.as_deref() == Some(thread_id) {
            self.cached_thread = None;
            self.file_picker.loaded_for = None;
            self.stale = true;
        }
    }

    pub fn problem(&mut self, code: &str) {
        self.problem = Some(format!("error.{code}"));
    }

    pub fn load_task(&mut self, task_id: String) {
        self.selected_task = Some(task_id);
        self.composer_mode = ComposerMode::Workflow;
        self.prompt_input = None;
    }

    pub fn invalidate_inputs(&mut self) {
        self.changes.invalidate_input();
        self.prompt_input = None;
        self.reply_input = None;
        self.title_input = None;
        self.search_input = None;
        self.queue_edit_input = None;
        self.file_picker.search_input = None;
        self.run_answer_inputs.clear();
    }

    pub fn dismiss_overlay(&mut self) -> bool {
        if self.file_picker.open {
            let target = self.selected.clone();
            self.file_picker.close(target, true);
            true
        } else if self.changes.dismiss_overlay() || self.confirm_cancel_run.take().is_some() {
            true
        } else if self.editing_queue.is_some() {
            self.editing_queue = None;
            self.queue_edit_draft.clear();
            self.queue_edit_input = None;
            true
        } else if self.search_open {
            self.search_open = false;
            self.search_query.clear();
            self.search_active_match = 0;
            self.search_scroll_pending = false;
            self.search_input = None;
            true
        } else if self.editing_title {
            self.editing_title = false;
            self.title_input = None;
            true
        } else if self.confirm_archive {
            self.confirm_archive = false;
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn prompt_for_test(&self) -> &str {
        &self.prompt
    }

    #[cfg(test)]
    pub(crate) fn selected_task_for_test(&self) -> Option<&str> {
        self.selected_task.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn cached_run_for_test(&self, run_id: &str) -> Option<(&Run, &[Approval])> {
        self.cached_runs.get(run_id).map(|(r, a)| (r, a.as_slice()))
    }

    #[cfg(test)]
    pub(crate) fn start_queue_edit_for_test(
        &mut self,
        thread_id: impl Into<String>,
        message_id: impl Into<String>,
        text: impl Into<String>,
    ) {
        self.editing_queue = Some((thread_id.into(), message_id.into()));
        self.queue_edit_draft = text.into();
        self.queue_edit_input = None;
    }

    #[cfg(test)]
    pub(crate) fn set_thread_for_test(&mut self, thread: Thread, items: Vec<ThreadItem>) {
        self.selected = Some(thread.id.clone());
        self.cached_thread = Some((thread, items, 0));
        self.stale = false;
    }

    #[cfg(test)]
    pub fn set_prompt_for_test(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
        self.selected_task = None;
    }

    #[cfg(test)]
    pub fn edit_prompt_for_test(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
    }

    #[cfg(test)]
    pub fn set_location_for_test(&mut self, location: ExecutionLocation) {
        self.location = location;
    }

    #[cfg(test)]
    pub fn set_reply_draft_for_test(&mut self, text: impl Into<String>) {
        if let Some(id) = self.selected.clone() {
            self.reply_drafts.insert(id, text.into());
        }
    }

    #[cfg(test)]
    pub fn set_permission_mode_for_test(&mut self, mode: PermissionMode) {
        self.permission_mode = Some(mode);
    }
}

pub fn thread_tone(status: ThreadStatus) -> Tone {
    match status {
        ThreadStatus::Idle => Tone::Neutral,
        ThreadStatus::Running => Tone::Info,
        ThreadStatus::AwaitingApproval => Tone::Warning,
        ThreadStatus::Interrupted => Tone::Warning,
        ThreadStatus::BudgetExceeded => Tone::Danger,
        ThreadStatus::Archived => Tone::Neutral,
    }
}

pub fn status_label(locale: Locale, status: ThreadStatus) -> String {
    locale
        .text(&format!("threads.status.{}", status.key()))
        .to_owned()
}

/// Splits a free-form prompt into `(title, description)`: first non-empty trimmed line is the
/// task title, and the remaining text (trimmed) becomes its description.
pub(crate) fn parse_prompt(raw: &str) -> Option<(String, String)> {
    let mut lines = raw.lines();
    let title = lines.find_map(|line| {
        let trimmed = line.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })?;
    let rest: Vec<&str> = lines.collect();
    let description = rest.join("\n").trim().to_owned();
    Some((title, description))
}

/// Formats an existing task's title, description, and acceptance criteria into an editable
/// plain-text prompt for the New Thread Chat composer.
pub(crate) fn format_task_prompt(task: &Task, locale: Locale) -> String {
    let mut parts = Vec::new();
    let title = task.title.trim();
    if !title.is_empty() {
        parts.push(title.to_owned());
    }
    let desc = task.description.trim();
    if !desc.is_empty() {
        parts.push(desc.to_owned());
    }
    let criteria: Vec<String> = task
        .acceptance_criteria
        .iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .map(|c| format!("- {c}"))
        .collect();
    if !criteria.is_empty() {
        let heading = locale.text("tasks.form.criteria");
        parts.push(format!("{heading}:\n{}", criteria.join("\n")));
    }
    parts.join("\n\n")
}

/// Formats a profile's active capabilities (Read, Write, Shell, Network, and enabled custom
/// tools) as a concise localized summary for the Thread Inspector.
pub(crate) fn format_profile_capabilities(
    profile: &AgentProfile,
    policy: Option<&ToolPolicy>,
    locale: Locale,
) -> String {
    let p = &profile.permissions;
    let mut parts: Vec<String> = Vec::new();
    if p.filesystem.read {
        parts.push(locale.text("agents.read").to_owned());
    }
    if p.filesystem.write {
        parts.push(locale.text("agents.write").to_owned());
    }
    if p.shell_execute {
        parts.push(locale.text("agents.shell").to_owned());
    }
    if p.network != NetworkMode::Disabled {
        parts.push(locale.text("agents.network").to_owned());
    }
    let tool_count = match policy {
        Some(pol) => assigned(p, pol).count(),
        None => p.tools.len(),
    };
    if tool_count > 0 {
        parts.push(locale.format(
            "threads.capabilities.tools",
            &[("count", &tool_count.to_string())],
        ));
    }
    if parts.is_empty() {
        locale.text("common.none").to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Whether the Chat launcher composer should show the subtle hint explaining that shell
/// commands are disabled on the selected agent profile.
pub(crate) fn should_show_shell_disabled_hint(
    profile: Option<&AgentProfile>,
    effective_mode: PermissionMode,
) -> bool {
    profile
        .is_some_and(|p| effective_mode != PermissionMode::ReadOnly && !p.permissions.shell_execute)
}

/// Default disclosure state for a `ToolCall` row when the operator has not explicitly toggled it.
pub(crate) fn tool_call_default_expanded(state: ToolItemState) -> bool {
    state == ToolItemState::Failed
}

/// Current disclosure state for a `ToolCall` row, honoring an explicit fold toggle or falling
/// back to `tool_call_default_expanded`.
pub(crate) fn tool_call_expanded(
    folds: &HashMap<String, bool>,
    item_id: &str,
    state: ToolItemState,
) -> bool {
    folds
        .get(item_id)
        .copied()
        .unwrap_or_else(|| tool_call_default_expanded(state))
}

/// Toggles a `ToolCall` row's disclosure state from its current value (or default if unseen).
pub(crate) fn toggle_tool_call_fold(
    folds: &mut HashMap<String, bool>,
    item_id: &str,
    state: ToolItemState,
) {
    let default = tool_call_default_expanded(state);
    let entry = folds.entry(item_id.to_owned()).or_insert(default);
    *entry = !*entry;
}

pub(crate) fn ensure_data(app: &mut SaioApp, index: usize) {
    let state = &app.projects[index].screens.threads;
    let needs_agents = state.cached_agents.is_none();
    let needs_policy = state.cached_policy.is_none();
    let needs_providers = state.cached_providers.is_none();
    let needs_tasks = state.cached_tasks.is_none();
    let needs_flows = state.cached_flows.is_none();
    let needs_guided = state.cached_guided.is_none();
    let selected = state.selected.clone();
    let needs_thread = selected.is_some() && (state.stale || state.cached_thread.is_none());

    if !needs_agents
        && !needs_policy
        && !needs_providers
        && !needs_tasks
        && !needs_flows
        && !needs_guided
        && !needs_thread
    {
        return;
    }

    let providers = needs_providers.then(|| app.providers().unwrap_or_default());
    let fetched = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return;
        };
        let agents = needs_agents.then(|| ws.store.agents().unwrap_or_default());
        let policy = needs_policy.then(|| ws.store.tool_policy().unwrap_or_default());
        let tasks = needs_tasks.then(|| ws.store.tasks().unwrap_or_default());
        let flows = needs_flows.then(|| {
            runs::startable_flows(&ws.store)
                .map(|(ok, hidden)| (ok, hidden.len()))
                .unwrap_or_default()
        });
        let guided = needs_guided.then(|| {
            let agents = ws.store.agents().unwrap_or_default();
            let mut options = Vec::new();
            let mut previews = HashMap::new();
            for f in ws.store.flows().unwrap_or_default() {
                if let Ok(stages) = guided_stages(&f, &agents) {
                    let preview = stages
                        .iter()
                        .map(|st| st.title.as_str())
                        .collect::<Vec<_>>()
                        .join(" → ");
                    previews.insert(f.id.clone(), preview);
                    options.push((f.id, f.name));
                }
            }
            (options, previews)
        });
        let thread = if needs_thread {
            selected.as_deref().and_then(|id| {
                ws.store
                    .snapshot(|store| {
                        let thread = store.thread(id)?;
                        let (items, skipped) = store.thread_items_lenient(id)?;
                        let mut runs_map = HashMap::new();
                        for item in &items {
                            if let ThreadItemKind::RunCard { run_id } = &item.kind
                                && !runs_map.contains_key(run_id)
                                && let Ok(Some(run)) = store.find::<Run>(crate::store::RUN, run_id)
                            {
                                let (approvals, _) =
                                    store.approvals_lenient(run_id).unwrap_or_default();
                                runs_map.insert(run_id.clone(), (run, approvals));
                            }
                        }
                        let active_run = store.active_run().ok().flatten().map(|r| r.id);
                        Ok((thread, items, skipped, runs_map, active_run))
                    })
                    .ok()
            })
        } else {
            None
        };
        (agents, policy, providers, tasks, flows, thread, guided)
    };

    let state = &mut app.projects[index].screens.threads;
    if let Some(agents) = fetched.0 {
        state.cached_agents = Some(agents);
    }
    if let Some(policy) = fetched.1 {
        state.cached_policy = Some(policy);
    }
    if let Some(providers) = fetched.2 {
        state.cached_providers = Some(providers);
    }
    if let Some(tasks) = fetched.3 {
        state.cached_tasks = Some(tasks);
    }
    if let Some(flows) = fetched.4 {
        state.cached_flows = Some(flows);
    }
    if let Some((guided, previews)) = fetched.6 {
        state.cached_guided = Some(guided);
        state.cached_guided_previews = previews;
    }
    if needs_thread {
        if let Some((thread, items, skipped, runs_map, active_run)) = fetched.5 {
            let count = items.len();
            if thread.status.is_active() && count > state.last_item_count {
                state.scroll.scroll_to_bottom();
            }
            state.last_item_count = count;
            state.cached_thread = Some((thread, items, skipped));
            state.cached_runs = runs_map;
            state.cached_active_run = active_run;
            state.reconcile_cancel_confirm();
            state.reconcile_queue_edit();
        } else {
            state.selected = None;
            state.cached_thread = None;
            state.cached_runs.clear();
            state.cached_active_run = None;
            state.reconcile_cancel_confirm();
            state.reconcile_queue_edit();
        }
    }
    state.stale = false;
}

fn ensure_prompt_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.threads.prompt_input.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let placeholder_key = match app.projects[index].screens.threads.composer_mode {
        ComposerMode::Chat => "threads.composer.placeholder",
        ComposerMode::Workflow => "threads.workflow.placeholder",
        ComposerMode::Guided => "threads.guide.placeholder",
    };
    let placeholder = app.locale.text(placeholder_key).to_owned();
    let initial = app.projects[index].screens.threads.prompt.clone();
    let entity = cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(3)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe(&entity, move |app, input, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change)
            && let Some(i) = app.entry_index(&root)
        {
            let value = input.read(cx).value().to_string();
            app.projects[i].screens.threads.prompt = value.clone();
            if app.projects[i].screens.threads.composer_mode != ComposerMode::Workflow {
                sync_inline_mention(app, i, &value, cx);
            }
            cx.notify();
        }
    });
    app.projects[index].screens.threads.prompt_input = Some((entity, sub));
}

fn ensure_reply_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.threads.reply_input.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let placeholder = app.locale.text("threads.reply.placeholder").to_owned();
    let initial = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .to_owned();
    let entity = cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(2)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe(&entity, move |app, input, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change)
            && let Some(i) = app.entry_index(&root)
            && let Some(tid) = app.projects[i].screens.threads.selected.clone()
        {
            let value = input.read(cx).value().to_string();
            app.projects[i]
                .screens
                .threads
                .reply_drafts
                .insert(tid, value.clone());
            sync_inline_mention(app, i, &value, cx);
            cx.notify();
        }
    });
    app.projects[index].screens.threads.reply_input = Some((entity, sub));
}

fn ensure_file_picker_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let picker = &app.projects[index].screens.threads.file_picker;
    if !picker.open || picker.mode != Some(PickerMode::Manual) {
        app.projects[index].screens.threads.file_picker.search_input = None;
        return;
    }
    if picker.search_input.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let placeholder = app
        .locale
        .text("threads.files.search_placeholder")
        .to_owned();
    let initial = picker.query.clone();
    let entity = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe_in(
        &entity,
        window,
        move |app, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i].screens.threads.file_picker.query =
                        input.read(cx).value().to_string();
                    app.projects[i].screens.threads.file_picker.selected = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                confirm_selected_file(app, &root, Some(window), cx);
            }
            _ => {}
        },
    );
    entity.update(cx, |state, cx| state.focus(window, cx));
    app.projects[index].screens.threads.file_picker.search_input = Some((entity, sub));
}

fn request_workspace_files(
    app: &mut SaioApp,
    index: usize,
    force: bool,
    cx: &mut Context<SaioApp>,
) {
    let target = app.projects[index].screens.threads.selected.clone();
    let profile_id = if target.is_some() {
        app.projects[index]
            .screens
            .threads
            .cached_thread
            .as_ref()
            .map(|(th, _, _)| th.profile_id.clone())
    } else {
        resolved_profile(&app.projects[index].screens.threads).map(|p| p.id)
    };
    let key = (target.clone(), profile_id.clone());
    if !force
        && app.projects[index]
            .screens
            .threads
            .file_picker
            .loaded_for
            .as_ref()
            == Some(&key)
    {
        return;
    }
    if let Some(sup) = &app.projects[index].threads {
        sup.send(ThreadCommand::ListFiles {
            thread_id: target,
            profile_id,
        });
        app.projects[index].screens.threads.file_picker.pending_key = Some(key);
        app.projects[index].screens.threads.file_picker.loading = true;
        app.schedule_poll_if_needed(cx);
    }
}

fn sync_inline_mention(app: &mut SaioApp, index: usize, text: &str, cx: &mut Context<SaioApp>) {
    let target = app.projects[index].screens.threads.selected.clone();
    if let Some((start, query)) = file_context::active_mention(text) {
        if app.projects[index]
            .screens
            .threads
            .file_picker
            .dismissed_mention
            .as_ref()
            == Some(&(target.clone(), start))
        {
            return;
        }
        let picker = &mut app.projects[index].screens.threads.file_picker;
        picker.dismissed_mention = None;
        picker.open = true;
        picker.mode = Some(PickerMode::InlineMention { start });
        picker.query = query.to_owned();
        picker.selected = 0;
        picker.search_input = None;
        request_workspace_files(app, index, false, cx);
    } else {
        let picker = &mut app.projects[index].screens.threads.file_picker;
        picker.dismissed_mention = None;
        if picker.open && matches!(picker.mode, Some(PickerMode::InlineMention { .. })) {
            picker.close(target, false);
        }
    }
}

fn open_manual_file_picker(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let Some(index) = app.entry_index(root) else {
        return;
    };
    let target = app.projects[index].screens.threads.selected.clone();
    let already_manual = app.projects[index].screens.threads.file_picker.open
        && app.projects[index].screens.threads.file_picker.mode == Some(PickerMode::Manual);
    if already_manual {
        app.projects[index]
            .screens
            .threads
            .file_picker
            .close(target, false);
        cx.notify();
        return;
    }
    let picker = &mut app.projects[index].screens.threads.file_picker;
    picker.open = true;
    picker.mode = Some(PickerMode::Manual);
    picker.query.clear();
    picker.selected = 0;
    picker.search_input = None;
    request_workspace_files(app, index, false, cx);
    cx.notify();
}

pub(crate) fn focus_active_composer(
    app: &SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let state = &app.projects[index].screens.threads;
    if state.selected.is_some() {
        if let Some((input, _)) = &state.reply_input {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
    } else if let Some((input, _)) = &state.prompt_input {
        input.update(cx, |s, cx| s.focus(window, cx));
    }
}

fn pick_file_from_picker(
    app: &mut SaioApp,
    root: &Path,
    path: String,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) {
    let Some(index) = app.entry_index(root) else {
        return;
    };
    let mode = app.projects[index].screens.threads.file_picker.mode;
    let target = app.projects[index].screens.threads.selected.clone();
    if !app.projects[index]
        .screens
        .threads
        .add_attachment(path.clone())
    {
        let max_str = MAX_ATTACHED_FILES.to_string();
        app.toasts.push(
            app.locale
                .format("threads.files.limit_tip", &[("max", max_str.as_str())]),
            Tone::Warning,
        );
        app.projects[index]
            .screens
            .threads
            .file_picker
            .close(target, false);
        if let Some(window) = window {
            focus_active_composer(app, index, window, cx);
        }
        cx.notify();
        return;
    }

    if let Some(PickerMode::InlineMention { start }) = mode {
        match target.clone() {
            None => {
                let updated = file_context::replace_mention(
                    &app.projects[index].screens.threads.prompt,
                    start,
                    &path,
                );
                app.projects[index].screens.threads.prompt = updated.clone();
                if let (Some(window), Some(input)) = (
                    window,
                    app.projects[index]
                        .screens
                        .threads
                        .prompt_input
                        .as_ref()
                        .map(|(e, _)| e.clone()),
                ) {
                    input.update(cx, |st, cx| {
                        st.set_value(updated, window, cx);
                        st.focus(window, cx);
                    });
                }
            }
            Some(tid) => {
                let current = app.projects[index]
                    .screens
                    .threads
                    .reply_drafts
                    .get(&tid)
                    .cloned()
                    .unwrap_or_default();
                let updated = file_context::replace_mention(&current, start, &path);
                app.projects[index]
                    .screens
                    .threads
                    .reply_drafts
                    .insert(tid, updated.clone());
                if let (Some(window), Some(input)) = (
                    window,
                    app.projects[index]
                        .screens
                        .threads
                        .reply_input
                        .as_ref()
                        .map(|(e, _)| e.clone()),
                ) {
                    input.update(cx, |st, cx| {
                        st.set_value(updated, window, cx);
                        st.focus(window, cx);
                    });
                }
            }
        }
    } else if let Some(window) = window {
        focus_active_composer(app, index, window, cx);
    }

    app.projects[index]
        .screens
        .threads
        .file_picker
        .close(target, false);
    cx.notify();
}

fn confirm_selected_file(
    app: &mut SaioApp,
    root: &Path,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    if !app.projects[index].screens.threads.file_picker.open {
        return false;
    }
    let filtered = app.projects[index].screens.threads.filtered_picker_files();
    let idx = app.projects[index]
        .screens
        .threads
        .file_picker
        .selected
        .min(filtered.len().saturating_sub(1));
    let Some(path) = filtered.get(idx).cloned() else {
        return false;
    };
    pick_file_from_picker(app, root, path, window, cx);
    true
}

fn is_primary_enter(event: &KeyDownEvent) -> bool {
    let k = &event.keystroke;
    k.key == "enter"
        && !k.modifiers.shift
        && !k.modifiers.alt
        && if cfg!(target_os = "macos") {
            k.modifiers.platform
        } else {
            k.modifiers.control
        }
}

fn primary_enter_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘↵"
    } else {
        "Ctrl+↵"
    }
}

fn ensure_title_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if !app.projects[index].screens.threads.editing_title {
        app.projects[index].screens.threads.title_input = None;
        return;
    }
    if app.projects[index].screens.threads.title_input.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let initial = app.projects[index].screens.threads.title_draft.clone();
    let entity = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let sub = cx.subscribe_in(
        &entity,
        window,
        move |app, input, ev: &InputEvent, _window, cx| match ev {
            InputEvent::Change => {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i].screens.threads.title_draft =
                        input.read(cx).value().to_string();
                }
            }
            InputEvent::PressEnter { .. } => {
                commit_title_edit(app, &root, cx);
            }
            _ => {}
        },
    );
    app.projects[index].screens.threads.title_input = Some((entity, sub));
}

fn ensure_queue_edit_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.threads.editing_queue.is_none() {
        app.projects[index].screens.threads.queue_edit_input = None;
        return;
    }
    if app.projects[index]
        .screens
        .threads
        .queue_edit_input
        .is_some()
    {
        return;
    }
    let root = app.projects[index].root.clone();
    let placeholder = app.locale.text("threads.queue.edit_placeholder").to_owned();
    let initial = app.projects[index].screens.threads.queue_edit_draft.clone();
    let entity = cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(2)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe(&entity, move |app, input, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change)
            && let Some(i) = app.entry_index(&root)
        {
            app.projects[i].screens.threads.queue_edit_draft = input.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.projects[index].screens.threads.queue_edit_input = Some((entity, sub));
}

fn ensure_split(app: &mut SaioApp, index: usize, cx: &mut Context<SaioApp>) {
    if app.projects[index].screens.threads.split.is_none() {
        app.projects[index].screens.threads.split = Some(cx.new(|_| ResizableState::default()));
    }
}

/// Picks the active profile for a new thread (selected or first enabled profile).
fn resolved_profile(state: &State) -> Option<AgentProfile> {
    let agents = state.cached_agents.as_deref().unwrap_or(&[]);
    let enabled: Vec<&AgentProfile> = agents.iter().filter(|a| a.enabled).collect();
    if enabled.is_empty() {
        return None;
    }
    state
        .selected_profile
        .as_deref()
        .and_then(|id| enabled.iter().find(|a| a.id == id).copied())
        .or_else(|| enabled.first().copied())
        .cloned()
}

/// Checks whether a profile's provider is ready to run interactively.
fn profile_block_reason(
    profile: &AgentProfile,
    providers_list: &[Provider],
    locale: Locale,
) -> Option<String> {
    providers::not_ready(providers_list, &profile.model_policy.provider)
        .map(|code| locale.text(&format!("error.{code}")).to_owned())
}

/// Dispatches a new thread creation + first turn to the project's `ThreadSupervisor`.
///
/// The worker opens the interactive session before persisting the thread row so an
/// unsupported backend or startup failure never leaves an empty orphan thread behind.
pub(crate) fn send_new_thread(
    app: &mut SaioApp,
    root: &Path,
    _window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    if app.projects[index].screens.threads.pending_start {
        return false;
    }
    ensure_data(app, index);

    let prompt = app.projects[index].screens.threads.prompt.trim().to_owned();
    let guided = app.projects[index].screens.threads.composer_mode == ComposerMode::Guided;
    if prompt.is_empty() && !guided {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return false;
    }
    let guide_flow = if guided {
        let state = &app.projects[index].screens.threads;
        let options = state.cached_guided.clone().unwrap_or_default();
        let picked = options.get(runs::pick(&state.selected_guide, &options));
        let Some((flow_id, _)) = picked else {
            app.toasts
                .push(app.locale.text("threads.guide.no_flows"), Tone::Warning);
            cx.notify();
            return false;
        };
        Some(flow_id.clone())
    } else {
        None
    };

    let Some(profile) = resolved_profile(&app.projects[index].screens.threads) else {
        app.toasts
            .push(app.locale.text("threads.composer.no_agents"), Tone::Danger);
        cx.notify();
        return false;
    };
    if let Some(reason) = profile_block_reason(
        &profile,
        app.projects[index]
            .screens
            .threads
            .cached_providers
            .as_deref()
            .unwrap_or(&[]),
        app.locale,
    ) {
        app.toasts.push(reason, Tone::Danger);
        cx.notify();
        return false;
    }
    if app.projects[index].threads.is_none() {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }

    let model_override = app.projects[index].screens.threads.model_override.clone();
    let permission_mode = app.projects[index]
        .screens
        .threads
        .permission_mode
        .unwrap_or_else(|| PermissionMode::default_for(&profile));
    let location = app.projects[index].screens.threads.location;
    let task_id = app.projects[index]
        .screens
        .threads
        .selected_task
        .clone()
        .filter(|id| {
            app.projects[index]
                .screens
                .threads
                .cached_tasks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .any(|t| &t.id == id)
        });

    let attachments = app.projects[index]
        .screens
        .threads
        .prompt_attachments
        .clone();
    let skill_overrides = app.projects[index]
        .screens
        .threads
        .draft_skill_overrides
        .clone();
    if let Some(supervisor) = &app.projects[index].threads {
        let input = ThreadCreate {
            profile_id: profile.id,
            title: None,
            model_override,
            permission_mode: Some(permission_mode),
            location,
            task_id,
            skill_overrides,
        };
        supervisor.send(match guide_flow {
            Some(flow_id) => ThreadCommand::StartGuided {
                input,
                flow_id,
                text: prompt,
                attachments,
            },
            None => ThreadCommand::StartThread {
                input,
                text: prompt,
                attachments,
            },
        });
    }

    app.projects[index]
        .screens
        .threads
        .prompt_attachments
        .clear();
    app.projects[index]
        .screens
        .threads
        .file_picker
        .close(None, false);
    app.projects[index].screens.threads.pending_start = true;
    app.projects[index].screens.threads.problem = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

/// Sends a follow-up message in the currently selected thread.
pub(crate) fn send_reply(
    app: &mut SaioApp,
    root: &Path,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    let Some(thread_id) = app.projects[index].screens.threads.selected.clone() else {
        return false;
    };
    let text = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .trim()
        .to_owned();
    if text.is_empty() {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return false;
    }
    let attachments = app.projects[index]
        .screens
        .threads
        .reply_attachments
        .remove(&thread_id)
        .unwrap_or_default();
    let Some(supervisor) = &app.projects[index].threads else {
        if !attachments.is_empty() {
            app.projects[index]
                .screens
                .threads
                .reply_attachments
                .insert(thread_id, attachments);
        }
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    };
    supervisor.send(ThreadCommand::SendMessage {
        thread_id: thread_id.clone(),
        text,
        attachments,
    });
    app.projects[index]
        .screens
        .threads
        .reply_drafts
        .remove(&thread_id);
    app.projects[index]
        .screens
        .threads
        .file_picker
        .close(Some(thread_id), false);
    if let (Some(window), Some(input)) = (
        window,
        app.projects[index]
            .screens
            .threads
            .reply_input
            .as_ref()
            .map(|(e, _)| e.clone()),
    ) {
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }
    app.projects[index].screens.threads.problem = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

/// Starts following a guided workflow in the open conversation; the draft is an optional message.
fn start_guide_in_thread(
    app: &mut SaioApp,
    root: &Path,
    flow_id: &str,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) {
    let Some(index) = app.entry_index(root) else {
        return;
    };
    let Some(thread_id) = app.projects[index].screens.threads.selected.clone() else {
        return;
    };
    let text = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .trim()
        .to_owned();
    let attachments = app.projects[index]
        .screens
        .threads
        .reply_attachments
        .remove(&thread_id)
        .unwrap_or_default();
    let Some(supervisor) = &app.projects[index].threads else {
        if !attachments.is_empty() {
            app.projects[index]
                .screens
                .threads
                .reply_attachments
                .insert(thread_id, attachments);
        }
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return;
    };
    supervisor.send(ThreadCommand::Guide {
        thread_id: thread_id.clone(),
        action: GuideAction::Start {
            flow_id: flow_id.to_owned(),
            text,
            attachments,
        },
    });
    app.projects[index]
        .screens
        .threads
        .reply_drafts
        .remove(&thread_id);
    app.projects[index]
        .screens
        .threads
        .file_picker
        .close(Some(thread_id), false);
    if let (Some(window), Some(input)) = (
        window,
        app.projects[index]
            .screens
            .threads
            .reply_input
            .as_ref()
            .map(|(e, _)| e.clone()),
    ) {
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }
    app.projects[index].screens.threads.problem = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
}

/// Queues a follow-up message on the currently selected thread.
pub(crate) fn queue_reply(
    app: &mut SaioApp,
    root: &Path,
    auto_send_if_idle: bool,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    let Some(thread_id) = app.projects[index].screens.threads.selected.clone() else {
        return false;
    };
    let text = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .trim()
        .to_owned();
    if text.is_empty() {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return false;
    }
    let attachments = app.projects[index]
        .screens
        .threads
        .reply_attachments
        .remove(&thread_id)
        .unwrap_or_default();
    let Some(supervisor) = &app.projects[index].threads else {
        if !attachments.is_empty() {
            app.projects[index]
                .screens
                .threads
                .reply_attachments
                .insert(thread_id, attachments);
        }
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    };
    supervisor.send(ThreadCommand::QueueMessage {
        thread_id: thread_id.clone(),
        text,
        attachments,
        auto_send_if_idle,
    });
    app.projects[index]
        .screens
        .threads
        .reply_drafts
        .remove(&thread_id);
    app.projects[index]
        .screens
        .threads
        .file_picker
        .close(Some(thread_id), false);
    if let (Some(window), Some(input)) = (
        window,
        app.projects[index]
            .screens
            .threads
            .reply_input
            .as_ref()
            .map(|(e, _)| e.clone()),
    ) {
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }
    app.projects[index].screens.threads.problem = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

fn commit_queue_edit(
    app: &mut SaioApp,
    root: &Path,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let Some(index) = app.entry_index(root) else {
        return;
    };
    let Some((thread_id, message_id)) = app.projects[index].screens.threads.editing_queue.clone()
    else {
        return;
    };
    let text = app.projects[index]
        .screens
        .threads
        .queue_edit_draft
        .trim()
        .to_owned();
    if text.is_empty() {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return;
    }
    let Some(supervisor) = &app.projects[index].threads else {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return;
    };
    supervisor.send(ThreadCommand::UpdateQueuedMessage {
        thread_id,
        message_id,
        text,
    });
    app.projects[index].screens.threads.editing_queue = None;
    app.projects[index].screens.threads.queue_edit_draft.clear();
    app.projects[index].screens.threads.queue_edit_input = None;
    let focus = app.focus_handle();
    window.focus(&focus, cx);
    app.schedule_poll_if_needed(cx);
    cx.notify();
}

/// Launches a workflow run from the unified New Thread launcher (Workflow mode): atomically
/// creates a task (or uses the selected task), starts the workflow, and creates a linked thread
/// embedding a live `RunCard` synced with Runs (falling back to Runs only if the project has no
/// enabled agent profile at all).
pub(crate) fn launch_from_composer(
    app: &mut SaioApp,
    root: &Path,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    ensure_data(app, index);

    let flow_id = {
        let state = &app.projects[index].screens.threads;
        let flows: Vec<(String, String)> = state
            .cached_flows
            .as_ref()
            .map(|(list, _)| {
                list.iter()
                    .map(|f| (f.id.clone(), f.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if flows.is_empty() {
            app.toasts
                .push(app.locale.text("runs.start.no_flows"), Tone::Danger);
            cx.notify();
            return false;
        }
        let picked = runs::pick(&state.selected_flow, &flows);
        flows[picked].0.clone()
    };

    if app.projects[index].runner.is_none() {
        app.toasts
            .push(app.locale.text("runs.start.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }
    if app.projects[index].run_in_progress() {
        app.toasts
            .push(app.locale.text("runs.start.busy"), Tone::Danger);
        cx.notify();
        return false;
    }

    let selected_task = app.projects[index].screens.threads.selected_task.clone();
    let prompt_text = app.projects[index].screens.threads.prompt.clone();
    let location = app.projects[index].screens.threads.location;

    let (task_source, saved_draft) = match selected_task {
        Some(id) => (RunTaskSource::Existing(id), None),
        None => {
            let Some((title, description)) = parse_prompt(&prompt_text) else {
                app.toasts.push(
                    app.locale.text("threads.workflow.empty_prompt"),
                    Tone::Warning,
                );
                cx.notify();
                return false;
            };
            (
                RunTaskSource::Create(TaskInput {
                    title,
                    description,
                    acceptance_criteria: Vec::new(),
                    priority: Priority::Medium,
                    labels: Vec::new(),
                }),
                Some((None, prompt_text.clone())),
            )
        }
    };

    let (target, start_outcome) = {
        let ProjectEntry {
            mode: Mode::Project(ws),
            runner,
            ..
        } = &app.projects[index]
        else {
            return false;
        };
        let refusal = match &task_source {
            RunTaskSource::Existing(id) => runs::check_start(&ws.store, id, &flow_id),
            RunTaskSource::Create(_) => runs::check_flow_start(&ws.store, &flow_id),
        };
        if let Some(reason) = refusal {
            (None, Err(reason.text(app.locale)))
        } else if let Some(runner) = runner {
            let target = runs::preferred_thread_profile(&ws.store, &flow_id).map(|profile_id| {
                RunThreadTarget::New {
                    profile_id,
                    title: None,
                    location,
                }
            });
            let opens_thread = target.is_some();
            let res = runner
                .start_for_thread(task_source, &flow_id, target)
                .map_err(|err| error_text(app.locale, &err));
            (Some(opens_thread), res)
        } else {
            (
                None,
                Err(app.locale.text("runs.start.unavailable").to_owned()),
            )
        }
    };

    match start_outcome {
        Ok(()) => {
            app.projects[index].screens.threads.prompt.clear();
            app.projects[index].screens.threads.selected_task = None;
            app.projects[index].screens.threads.pending_workflow_draft = saved_draft;
            app.projects[index].screens.threads.problem = None;
            app.projects[index].screens.threads.refresh();
            app.projects[index].screens.tasks.refresh();
            if let (Some(window), Some(input)) = (
                window,
                app.projects[index]
                    .screens
                    .threads
                    .prompt_input
                    .as_ref()
                    .map(|(e, _)| e.clone()),
            ) {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            app.refresh_project_summary(root);
            if target == Some(true) {
                app.open_threads_following_run(root);
            } else {
                app.open_runs_following(root);
            }
            app.schedule_poll_if_needed(cx);
            cx.notify();
            true
        }
        Err(message) => {
            app.projects[index].screens.threads.refresh();
            app.projects[index].screens.tasks.refresh();
            app.refresh_project_summary(root);
            app.toasts.push(message, Tone::Danger);
            cx.notify();
            false
        }
    }
}

/// Launches a workflow run from inside an open thread's bottom composer: reuses the thread's
/// linked task (or atomically creates one from the reply draft / thread title) and embeds a live
/// `RunCard` directly into that thread's stream.
pub(crate) fn launch_workflow_in_thread(
    app: &mut SaioApp,
    root: &Path,
    thread_id: &str,
    flow_id: &str,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    ensure_data(app, index);

    if app.projects[index].runner.is_none() {
        app.toasts
            .push(app.locale.text("runs.start.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }
    if app.projects[index].run_in_progress() {
        app.toasts
            .push(app.locale.text("runs.start.busy"), Tone::Danger);
        cx.notify();
        return false;
    }

    let draft = app.projects[index]
        .screens
        .threads
        .reply_drafts
        .get(thread_id)
        .cloned()
        .unwrap_or_default();

    let (task_source, used_draft, refusal) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return false;
        };
        let thread = match ws.store.thread(thread_id) {
            Ok(th) => th,
            Err(err) => {
                app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                cx.notify();
                return false;
            }
        };
        if thread.archived {
            app.toasts
                .push(app.locale.text("error.thread_archived"), Tone::Danger);
            cx.notify();
            return false;
        }
        if thread.status.is_active() {
            app.toasts
                .push(app.locale.text("error.thread_active"), Tone::Warning);
            cx.notify();
            return false;
        }
        let linked = thread.task_id.as_deref().and_then(|tid| {
            ws.store
                .find::<Task>(crate::store::TASK, tid)
                .ok()
                .flatten()
        });
        match linked {
            Some(task) => {
                let refusal = runs::check_start(&ws.store, &task.id, flow_id);
                (RunTaskSource::Existing(task.id), false, refusal)
            }
            None => {
                let parsed = parse_prompt(&draft).or_else(|| {
                    let title = thread.title.trim();
                    (!title.is_empty()).then(|| (title.to_owned(), String::new()))
                });
                let Some((title, description)) = parsed else {
                    app.toasts.push(
                        app.locale.text("threads.workflow.empty_prompt"),
                        Tone::Warning,
                    );
                    cx.notify();
                    return false;
                };
                let used_draft = parse_prompt(&draft).is_some();
                let refusal = runs::check_flow_start(&ws.store, flow_id);
                (
                    RunTaskSource::Create(TaskInput {
                        title,
                        description,
                        acceptance_criteria: Vec::new(),
                        priority: Priority::Medium,
                        labels: Vec::new(),
                    }),
                    used_draft,
                    refusal,
                )
            }
        }
    };

    if let Some(reason) = refusal {
        app.toasts.push(reason.text(app.locale), Tone::Danger);
        app.projects[index].screens.threads.refresh();
        cx.notify();
        return false;
    }

    let started = match &app.projects[index].runner {
        Some(runner) => runner
            .start_for_thread(
                task_source,
                flow_id,
                Some(RunThreadTarget::Existing {
                    thread_id: thread_id.to_owned(),
                }),
            )
            .map_err(|err| error_text(app.locale, &err)),
        None => Err(app.locale.text("runs.start.unavailable").to_owned()),
    };

    match started {
        Ok(()) => {
            if used_draft {
                app.projects[index]
                    .screens
                    .threads
                    .reply_drafts
                    .remove(thread_id);
                app.projects[index].screens.threads.pending_workflow_draft =
                    Some((Some(thread_id.to_owned()), draft));
                if let (Some(window), Some(input)) = (
                    window,
                    app.projects[index]
                        .screens
                        .threads
                        .reply_input
                        .as_ref()
                        .map(|(e, _)| e.clone()),
                ) {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                }
            } else {
                app.projects[index].screens.threads.pending_workflow_draft = None;
            }
            app.projects[index].screens.threads.problem = None;
            app.schedule_poll_if_needed(cx);
            cx.notify();
            true
        }
        Err(message) => {
            app.toasts.push(message, Tone::Danger);
            cx.notify();
            false
        }
    }
}

fn commit_title_edit(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let Some(index) = app.entry_index(root) else {
        return;
    };
    let Some(thread_id) = app.projects[index].screens.threads.selected.clone() else {
        return;
    };
    let draft = app.projects[index].screens.threads.title_draft.clone();
    if draft.trim().is_empty() {
        app.toasts
            .push(app.locale.text("error.title_required"), Tone::Warning);
        cx.notify();
        return;
    }
    let Some(supervisor) = &app.projects[index].threads else {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return;
    };
    supervisor.send(ThreadCommand::Rename {
        thread_id,
        title: draft,
    });
    app.projects[index].screens.threads.editing_title = false;
    app.projects[index].screens.threads.title_input = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_data(app, index);

    if app.projects[index].screens.threads.selected.is_some() {
        ensure_reply_input(app, index, window, cx);
        ensure_file_picker_input(app, index, window, cx);
        ensure_title_input(app, index, window, cx);
        ensure_queue_edit_input(app, index, window, cx);
        ensure_split(app, index, cx);
        run_card::sync_question_inputs(app, index, window, cx);
        render_thread_view(app, index, window, cx)
    } else {
        ensure_prompt_input(app, index, window, cx);
        ensure_file_picker_input(app, index, window, cx);
        render_new_thread_launcher(app, index, window, cx)
    }
}

// ---- New Thread / Quick Workflow Launcher ----------------------------------

fn render_new_thread_launcher(
    app: &mut SaioApp,
    index: usize,
    _window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let project_name = app.projects[index].name();
    let project_path = root.display().to_string();
    let mode = app.projects[index].screens.threads.composer_mode;

    let mode_switch = h_flex()
        .items_center()
        .gap(px(4.0))
        .p(px(3.0))
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .children(
            [
                (ComposerMode::Chat, "threads.mode.chat", theme::icon::ROBOT),
                (
                    ComposerMode::Workflow,
                    "threads.mode.workflow",
                    theme::icon::WORKFLOW,
                ),
                (
                    ComposerMode::Guided,
                    "threads.mode.guided",
                    theme::icon::CHECK_CIRCLE,
                ),
            ]
            .into_iter()
            .map(|(m, key, icon)| {
                let active = mode == m;
                let r = root.clone();
                h_flex()
                    .id(SharedString::from(format!("threads-composer-mode-{m:?}")))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .gap(px(6.0))
                    .items_center()
                    .cursor_pointer()
                    .bg(if active {
                        s.surface
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .when(active, |el| el.border_1().border_color(s.border_strong))
                    .hover(|st| st.bg(if active { s.surface } else { s.hover }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r)
                            && app.projects[i].screens.threads.composer_mode != m
                        {
                            app.projects[i].screens.threads.composer_mode = m;
                            app.projects[i].screens.threads.prompt_input = None;
                            if m == ComposerMode::Workflow {
                                app.projects[i]
                                    .screens
                                    .threads
                                    .file_picker
                                    .close(None, false);
                            }
                            cx.notify();
                        }
                    }))
                    .child(Icon::new(icon).xsmall().text_color(if active {
                        s.text
                    } else {
                        s.muted
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { s.text } else { s.secondary })
                            .child(locale.text(key).to_owned()),
                    )
            }),
        );

    let composer_card = match mode {
        ComposerMode::Chat | ComposerMode::Guided => {
            render_chat_launcher_composer(app, index, mode == ComposerMode::Guided, cx)
        }
        ComposerMode::Workflow => render_workflow_launcher_composer(app, index, cx),
    };

    let local_warning = (mode != ComposerMode::Workflow).then(|| {
        match app.projects[index].screens.threads.location {
            ExecutionLocation::Local => theme::notice(
                Tone::Warning,
                locale.text("threads.location.local_warning").to_owned(),
                cx,
            ),
            ExecutionLocation::Worktree => theme::notice(
                Tone::Info,
                locale.text("threads.location.worktree_note").to_owned(),
                cx,
            ),
        }
    });

    let recent_threads = app.projects[index].sidebar_threads.clone();
    let recent_runs = app.projects[index].sidebar_runs.clone();
    let startable_tasks: Vec<Task> = app.projects[index]
        .screens
        .threads
        .cached_tasks
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|t| runs::startable(t))
        .cloned()
        .collect();

    let threads_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("threads.recent").to_owned()),
        )
        .when(recent_threads.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.none_yet").to_owned()),
            )
        })
        .children(
            recent_threads
                .into_iter()
                .take(4)
                .enumerate()
                .map(|(idx, th)| {
                    let r_open = root.clone();
                    let tid = th.id.clone();
                    let tone = thread_tone(th.status);
                    let indicator: AnyElement = if th.status == ThreadStatus::Running {
                        Spinner::new().xsmall().into_any_element()
                    } else {
                        theme::status_dot(tone, cx).into_any_element()
                    };
                    let title = if th.title.is_empty() {
                        locale.text("threads.untitled").to_owned()
                    } else {
                        th.title
                    };
                    h_flex()
                        .id(("launcher-recent-thread", idx))
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .hover(|st| st.bg(s.hover))
                        .cursor_pointer()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_thread(r_open.clone(), tid.clone(), cx);
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(indicator)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .flex_shrink_0()
                                .child(th.profile_name),
                        )
                }),
        );

    let r_board = root.clone();
    let tasks_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.muted)
                        .child(locale.text("threads.open_tasks").to_owned()),
                )
                .child(
                    Button::new("threads-view-board")
                        .ghost()
                        .xsmall()
                        .label(locale.text("threads.view_board").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_board) {
                                app.projects[i].tab = Tab::Tasks;
                                cx.notify();
                            }
                        })),
                ),
        )
        .when(startable_tasks.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.no_open_tasks").to_owned()),
            )
        })
        .children(
            startable_tasks
                .into_iter()
                .take(4)
                .enumerate()
                .map(|(idx, task)| {
                    let r_pick = root.clone();
                    let task_click = task.clone();
                    let dot_tone = match task.status {
                        TaskStatus::Open => Tone::Neutral,
                        TaskStatus::InProgress => Tone::Info,
                        TaskStatus::Blocked => Tone::Danger,
                        TaskStatus::Done => Tone::Success,
                    };
                    h_flex()
                        .id(("launcher-open-task", idx))
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .hover(|st| st.bg(s.hover))
                        .cursor_pointer()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let locale = app.locale;
                            if let Some(i) = app.entry_index(&r_pick) {
                                if app.projects[i].screens.threads.composer_mode
                                    != ComposerMode::Workflow
                                {
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .open_from_task(&task_click, locale);
                                } else {
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .load_task(task_click.id.clone());
                                }
                                cx.notify();
                            }
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(theme::status_dot(dot_tone, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(task.title),
                                ),
                        )
                        .child(Icon::new(theme::icon::PLUS).xsmall().text_color(s.muted))
                }),
        );

    let runs_col = (!recent_runs.is_empty()).then(|| {
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(s.muted)
                    .child(locale.text("threads.recent_runs").to_owned()),
            )
            .child(
                h_flex().w_full().flex_wrap().gap(px(8.0)).children(
                    recent_runs
                        .into_iter()
                        .take(4)
                        .enumerate()
                        .map(|(idx, run)| {
                            let r_run = root.clone();
                            let rid = run.id.clone();
                            let tone = runs::run_tone(run.status);
                            h_flex()
                                .id(("launcher-recent-run", idx))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(theme::WIDGET_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .hover(|st| st.bg(s.hover))
                                .cursor_pointer()
                                .items_center()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.open_run(r_run.clone(), rid.clone(), cx);
                                }))
                                .child(theme::status_dot(tone, cx))
                                .child(div().text_xs().text_color(s.text).child(run.task_title))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(s.muted)
                                        .child(runs::format_money(run.cost_usd)),
                                )
                        }),
                ),
            )
    });

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .items_center()
        .px(px(32.0))
        .py(px(44.0))
        .child(
            v_flex()
                .w_full()
                .max_w(px(760.0))
                .gap(px(18.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            v_flex()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(24.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(project_name),
                                )
                                .child(h_flex().child(theme::mono_chip(project_path, cx))),
                        )
                        .child(mode_switch),
                )
                .child(composer_card)
                .when_some(local_warning, |col, warn| col.child(warn))
                .child(
                    div().pt(px(8.0)).child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(px(20.0))
                            .child(threads_col)
                            .child(tasks_col),
                    ),
                )
                .when_some(runs_col, |col, r| col.child(r)),
        )
        .child(div().h(px(24.0)))
        .into_any_element()
}

fn render_chat_launcher_composer(
    app: &mut SaioApp,
    index: usize,
    guided: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();

    let agents: Vec<AgentProfile> = app.projects[index]
        .screens
        .threads
        .cached_agents
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|a| a.enabled)
        .cloned()
        .collect();
    let providers_list = app.projects[index]
        .screens
        .threads
        .cached_providers
        .clone()
        .unwrap_or_default();
    let picked = resolved_profile(&app.projects[index].screens.threads);
    if let Some(ref p) = picked {
        app.projects[index].screens.threads.selected_profile = Some(p.id.clone());
    }
    let effective_mode = app.projects[index]
        .screens
        .threads
        .permission_mode
        .unwrap_or_else(|| {
            picked
                .as_ref()
                .map_or(PermissionMode::Ask, PermissionMode::default_for)
        });
    let location = app.projects[index].screens.threads.location;
    let model_override = app.projects[index].screens.threads.model_override.clone();
    let prompt_ready = !app.projects[index].screens.threads.prompt.trim().is_empty();
    let pending_start = app.projects[index].screens.threads.pending_start;
    let has_supervisor = app.projects[index].threads.is_some();
    let guide_options = app.projects[index]
        .screens
        .threads
        .cached_guided
        .clone()
        .unwrap_or_default();
    let guide_idx = runs::pick(
        &app.projects[index].screens.threads.selected_guide,
        &guide_options,
    );
    let picked_guide = guide_options.get(guide_idx).cloned();
    if let Some((id, _)) = &picked_guide {
        app.projects[index].screens.threads.selected_guide = Some(id.clone());
    }

    let blocked_tip: Option<String> = if !has_supervisor {
        Some(locale.text("threads.unavailable").to_owned())
    } else if pending_start {
        Some(locale.text("threads.status.running").to_owned())
    } else if let Some(ref p) = picked {
        if let Some(why) = profile_block_reason(p, &providers_list, locale) {
            Some(why)
        } else if guided && picked_guide.is_none() {
            Some(locale.text("threads.guide.no_flows").to_owned())
        } else if !prompt_ready && !guided {
            Some(locale.text("error.empty_message").to_owned())
        } else {
            None
        }
    } else {
        Some(locale.text("threads.composer.no_agents").to_owned())
    };

    // Profile selector dropdown
    let profile_label = picked
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| locale.text("threads.composer.agent").to_owned());
    let current_pid = picked.as_ref().map(|p| p.id.clone());
    let app_for_agent = cx.entity().clone();
    let root_for_agent = root.clone();
    let agent_items: Vec<(String, String, PermissionMode)> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone(), PermissionMode::default_for(a)))
        .collect();
    let none_label = locale.text("common.none").to_owned();

    let agent_selector = Button::new("thread-composer-agent")
        .ghost()
        .xsmall()
        .icon(theme::icon::ROBOT)
        .label(profile_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if agent_items.is_empty() {
                return menu.label(none_label.clone());
            }
            for (aid, name, default_mode) in &agent_items {
                let h = app_for_agent.clone();
                let r = root_for_agent.clone();
                let id = aid.clone();
                let dm = *default_mode;
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(current_pid.as_deref() == Some(aid.as_str()))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.selected_profile =
                                        Some(id.clone());
                                    app.projects[i].screens.threads.model_override = None;
                                    app.projects[i].screens.threads.permission_mode = Some(dm);
                                    app.projects[i].screens.threads.file_picker.loaded_for = None;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Model override selector
    let provider_id = picked
        .as_ref()
        .map(|p| p.model_policy.provider.clone())
        .unwrap_or_default();
    let default_model_name = picked
        .as_ref()
        .map(|p| p.model_policy.model.clone())
        .unwrap_or_default();
    let model_label = model_override.clone().unwrap_or_else(|| {
        if default_model_name.is_empty() {
            locale.text("threads.composer.model_default").to_owned()
        } else {
            default_model_name.clone()
        }
    });
    let catalog_models: Vec<String> = providers::models_for(&provider_id)
        .into_iter()
        .map(|m| m.name.to_owned())
        .collect();
    let app_for_model = cx.entity().clone();
    let root_for_model = root.clone();
    let current_override = model_override.clone();
    let default_item_label = locale.format(
        "threads.composer.model_profile",
        &[("model", &default_model_name)],
    );

    let model_selector = Button::new("thread-composer-model")
        .ghost()
        .xsmall()
        .icon(theme::icon::PROVIDER)
        .label(model_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            let h = app_for_model.clone();
            let r = root_for_model.clone();
            menu = menu.item(
                PopupMenuItem::new(default_item_label.clone())
                    .checked(current_override.is_none())
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.threads.model_override = None;
                                cx.notify();
                            }
                        });
                    }),
            );
            for model in &catalog_models {
                let h = app_for_model.clone();
                let r = root_for_model.clone();
                let m = model.clone();
                menu = menu.item(
                    PopupMenuItem::new(model.clone())
                        .checked(current_override.as_deref() == Some(model.as_str()))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.model_override =
                                        Some(m.clone());
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Permission mode selector
    let perm_label = locale
        .text(&format!("threads.permission.{}", effective_mode.key()))
        .to_owned();
    let app_for_perm = cx.entity().clone();
    let root_for_perm = root.clone();
    let perm_selector = Button::new("thread-composer-perm")
        .ghost()
        .xsmall()
        .icon(theme::icon::POLICY)
        .label(perm_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for pm in PermissionMode::ALL {
                let h = app_for_perm.clone();
                let r = root_for_perm.clone();
                let label = locale
                    .text(&format!("threads.permission.{}", pm.key()))
                    .to_owned();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(effective_mode == pm)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.permission_mode = Some(pm);
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Location selector (Worktree default, Local explicit)
    let loc_label = locale
        .text(&format!("threads.location.{}", location.key()))
        .to_owned();
    let app_for_loc = cx.entity().clone();
    let root_for_loc = root.clone();
    let loc_selector = Button::new("thread-composer-location")
        .ghost()
        .xsmall()
        .icon(theme::icon::FOLDER)
        .label(loc_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for loc in ExecutionLocation::ALL {
                let h = app_for_loc.clone();
                let r = root_for_loc.clone();
                let label = locale
                    .text(&format!("threads.location.{}", loc.key()))
                    .to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(location == loc).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.threads.location = loc;
                                cx.notify();
                            }
                        });
                    },
                ));
            }
            menu
        });

    // Guided mode: which workflow the conversation follows.
    let guide_selector = guided.then(|| {
        let app_for_guide = cx.entity().clone();
        let root_for_guide = root.clone();
        let current = picked_guide.as_ref().map(|(id, _)| id.clone());
        let label = picked_guide.as_ref().map_or_else(
            || locale.text("threads.guide.pick").to_owned(),
            |(_, n)| n.clone(),
        );
        let options = guide_options.clone();
        Button::new("thread-composer-guide")
            .debug_selector(|| "thread-composer-guide".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::WORKFLOW)
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in &options {
                    let h = app_for_guide.clone();
                    let r = root_for_guide.clone();
                    let pick = id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(current.as_deref() == Some(id.as_str()))
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i].screens.threads.selected_guide =
                                            Some(pick.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    });
    let guide_stage_preview = guided
        .then(|| {
            picked_guide.as_ref().and_then(|(id, _)| {
                app.projects[index]
                    .screens
                    .threads
                    .cached_guided_previews
                    .get(id)
                    .cloned()
            })
        })
        .flatten()
        .filter(|p| !p.is_empty())
        .map(|preview| {
            h_flex()
                .w_full()
                .px(px(4.0))
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(theme::icon::WORKFLOW)
                        .xsmall()
                        .text_color(s.muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(preview),
                )
        });
    let guide_empty_hint = (guided && guide_options.is_empty()).then(|| {
        theme::notice(
            Tone::Info,
            locale.text("threads.guide.no_flows").to_owned(),
            cx,
        )
    });

    let root_send = root.clone();
    let mut send_button = Button::new("thread-composer-send")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .label(locale.text("threads.send").to_owned())
        .disabled(blocked_tip.is_some())
        .on_click(cx.listener(move |app, _, window, cx| {
            send_new_thread(app, &root_send, Some(window), cx);
        }));
    if let Some(tip) = blocked_tip {
        send_button = send_button.tooltip(tip);
    }

    let linked_task_obj = app.projects[index]
        .screens
        .threads
        .selected_task
        .as_ref()
        .and_then(|id| {
            app.projects[index]
                .screens
                .threads
                .cached_tasks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|t| &t.id == id)
                .cloned()
        });
    let linked_banner = linked_task_obj.map(|task| {
        let r_unlink = root.clone();
        let dot_tone = match task.status {
            TaskStatus::Open => Tone::Neutral,
            TaskStatus::InProgress => Tone::Info,
            TaskStatus::Blocked => Tone::Danger,
            TaskStatus::Done => Tone::Success,
        };
        h_flex()
            .w_full()
            .px(px(14.0))
            .py(px(8.0))
            .bg(s.elevated)
            .border_b_1()
            .border_color(s.border)
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .child(theme::status_dot(dot_tone, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .flex_shrink_0()
                            .child(locale.text("threads.linked_task").to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .truncate()
                            .child(task.title),
                    ),
            )
            .child(
                Button::new("thread-chat-unlink-task")
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::CLOSE)
                    .tooltip(locale.text("threads.linked_task.unlink").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_unlink) {
                            app.projects[i].screens.threads.selected_task = None;
                            cx.notify();
                        }
                    })),
            )
    });

    let prompt_input = app.projects[index]
        .screens
        .threads
        .prompt_input
        .as_ref()
        .map(|(e, _)| e.clone());
    let prompt_len = app.projects[index].screens.threads.prompt.chars().count();
    let attach_btn = render_attach_button(
        app,
        index,
        "thread-composer-attach",
        pending_start || !has_supervisor,
        cx,
    );
    let attachments_bar = render_composer_attachments(app, index, cx);
    let file_picker_popover = render_file_picker_popover(app, index, cx);
    let skills_selector = picked
        .as_ref()
        .map(|prof| render_new_skills_selector(app, index, prof, cx));
    let char_hint = render_char_limit_hint(prompt_len, locale, cx);

    let shell_disabled_hint = should_show_shell_disabled_hint(picked.as_ref(), effective_mode)
        .then(|| {
            h_flex()
                .w_full()
                .px(px(4.0))
                .items_start()
                .gap(px(6.0))
                .child(
                    div()
                        .pt(px(2.0))
                        .flex_shrink_0()
                        .child(Icon::new(theme::icon::INFO).xsmall().text_color(s.muted)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.muted)
                        .child(
                            locale
                                .text("threads.composer.shell_disabled_hint")
                                .to_owned(),
                        ),
                )
        });

    let r_down = root.clone();
    let r_up = root.clone();
    let r_enter = root.clone();
    let r_tab = root.clone();
    let r_submit = root.clone();
    let r_key = root.clone();

    v_flex()
        .w_full()
        .gap(px(8.0))
        .capture_action(cx.listener(move |app, _: &MoveDown, _, cx| {
            if let Some(i) = app.entry_index(&r_down)
                && app.projects[i].screens.threads.file_picker.open
            {
                let count = app.projects[i]
                    .screens
                    .threads
                    .filtered_picker_files()
                    .len();
                app.projects[i]
                    .screens
                    .threads
                    .file_picker
                    .move_selection(1, count);
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .capture_action(cx.listener(move |app, _: &MoveUp, _, cx| {
            if let Some(i) = app.entry_index(&r_up)
                && app.projects[i].screens.threads.file_picker.open
            {
                let count = app.projects[i]
                    .screens
                    .threads
                    .filtered_picker_files()
                    .len();
                app.projects[i]
                    .screens
                    .threads
                    .file_picker
                    .move_selection(-1, count);
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .capture_action(cx.listener(move |app, _: &InputEnter, window, cx| {
            if let Some(i) = app.entry_index(&r_enter)
                && app.projects[i].screens.threads.file_picker.open
                && confirm_selected_file(app, &r_enter, Some(window), cx)
            {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(move |app, _: &IndentInline, window, cx| {
            if let Some(i) = app.entry_index(&r_tab)
                && app.projects[i].screens.threads.file_picker.open
                && confirm_selected_file(app, &r_tab, Some(window), cx)
            {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
            if let Some(i) = app.entry_index(&r_submit)
                && !app.projects[i].screens.threads.file_picker.open
            {
                send_new_thread(app, &r_submit, Some(window), cx);
                cx.stop_propagation();
            }
        }))
        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            let Some(i) = app.entry_index(&r_key) else {
                return;
            };
            if app.projects[i].screens.threads.file_picker.open {
                let count = app.projects[i]
                    .screens
                    .threads
                    .filtered_picker_files()
                    .len();
                let unmodified = !event.keystroke.modifiers.modified();
                match event.keystroke.key.as_str() {
                    "down" if unmodified => {
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(1, count);
                        window.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "up" if unmodified => {
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(-1, count);
                        window.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "enter" | "tab"
                        if unmodified && confirm_selected_file(app, &r_key, Some(window), cx) =>
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            } else if is_primary_enter(event) {
                send_new_thread(app, &r_key, Some(window), cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        }))
        .when_some(file_picker_popover, |col, pop| col.child(pop))
        .child(
            theme::composer_card(cx)
                .overflow_hidden()
                .when_some(linked_banner, |card, banner| card.child(banner))
                .when_some(attachments_bar, |card, bar| card.child(bar))
                .child(
                    div()
                        .w_full()
                        .px(px(14.0))
                        .pt(px(12.0))
                        .pb(px(4.0))
                        .when_some(prompt_input, |el, input| {
                            el.child(
                                Textarea::new(&input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(96.0)),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(s.border)
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(4.0))
                                .min_w_0()
                                .child(attach_btn)
                                .child(agent_selector)
                                .child(model_selector)
                                .child(perm_selector)
                                .child(loc_selector)
                                .children(skills_selector)
                                .children(guide_selector),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .when_some(char_hint, |row, hint| row.child(hint))
                                .child(Kbd::label(primary_enter_label()))
                                .child(send_button),
                        ),
                ),
        )
        .when_some(guide_stage_preview, |col, preview| col.child(preview))
        .when_some(guide_empty_hint, |col, hint| col.child(hint))
        .when_some(shell_disabled_hint, |col, hint| col.child(hint))
        .into_any_element()
}

fn render_workflow_launcher_composer(
    app: &mut SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let live = app.projects[index].run_live;
    let starting = app.projects[index]
        .runner
        .as_ref()
        .is_some_and(Runner::starting);
    let has_runner = app.projects[index].runner.is_some();
    let busy = live || starting;

    let tasks = app.projects[index]
        .screens
        .threads
        .cached_tasks
        .clone()
        .unwrap_or_default();
    let (flows, hidden_flows) = app.projects[index]
        .screens
        .threads
        .cached_flows
        .clone()
        .unwrap_or_default();
    let startable_tasks: Vec<Task> = tasks
        .iter()
        .filter(|t| runs::startable(t))
        .cloned()
        .collect();
    let flow_options: Vec<(String, String)> = flows
        .iter()
        .map(|f| (f.id.clone(), f.name.clone()))
        .collect();

    let selected_task_obj = app.projects[index]
        .screens
        .threads
        .selected_task
        .as_ref()
        .and_then(|id| startable_tasks.iter().find(|t| &t.id == id).cloned());
    if selected_task_obj.is_none() {
        app.projects[index].screens.threads.selected_task = None;
    }

    let flow_idx = runs::pick(
        &app.projects[index].screens.threads.selected_flow,
        &flow_options,
    );
    let picked_flow = flow_options.get(flow_idx).cloned();
    if let Some((ref id, _)) = picked_flow {
        app.projects[index].screens.threads.selected_flow = Some(id.clone());
    }

    let prompt_ready = selected_task_obj.is_some()
        || parse_prompt(&app.projects[index].screens.threads.prompt).is_some();

    let blocked_tip: Option<String> = if !has_runner {
        Some(locale.text("runs.start.unavailable").to_owned())
    } else if busy {
        Some(locale.text("runs.start.busy").to_owned())
    } else if picked_flow.is_none() {
        Some(locale.text("runs.start.no_flows").to_owned())
    } else if !prompt_ready {
        Some(locale.text("threads.workflow.empty_prompt").to_owned())
    } else {
        None
    };

    let task_pill_label = selected_task_obj
        .as_ref()
        .map(|t| t.title.clone())
        .unwrap_or_else(|| locale.text("threads.workflow.new_task").to_owned());
    let task_menu_items: Vec<(String, String)> = startable_tasks
        .iter()
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();
    let current_task_id = selected_task_obj.as_ref().map(|t| t.id.clone());
    let app_for_task = cx.entity().clone();
    let root_for_task = root.clone();
    let new_task_label = locale.text("threads.workflow.new_task").to_owned();

    let task_selector = Button::new("thread-workflow-task")
        .ghost()
        .xsmall()
        .icon(theme::icon::CHECK_CIRCLE)
        .label(task_pill_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            let h = app_for_task.clone();
            let r = root_for_task.clone();
            menu = menu.item(
                PopupMenuItem::new(new_task_label.clone())
                    .checked(current_task_id.is_none())
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.threads.selected_task = None;
                                cx.notify();
                            }
                        });
                    }),
            );
            for (tid, title) in &task_menu_items {
                let h = app_for_task.clone();
                let r = root_for_task.clone();
                let id = tid.clone();
                menu = menu.item(
                    PopupMenuItem::new(title.clone())
                        .checked(current_task_id.as_deref() == Some(tid.as_str()))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.selected_task =
                                        Some(id.clone());
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let flow_pill_label = picked_flow
        .as_ref()
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| locale.text("threads.workflow.label").to_owned());
    let current_flow_id = picked_flow.as_ref().map(|(id, _)| id.clone());
    let app_for_flow = cx.entity().clone();
    let root_for_flow = root.clone();
    let flow_menu_items = flow_options.clone();
    let no_flows_label = locale.text("common.none").to_owned();

    let flow_selector = Button::new("thread-workflow-flow")
        .ghost()
        .xsmall()
        .icon(theme::icon::WORKFLOW)
        .label(flow_pill_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if flow_menu_items.is_empty() {
                return menu.label(no_flows_label.clone());
            }
            for (fid, name) in &flow_menu_items {
                let h = app_for_flow.clone();
                let r = root_for_flow.clone();
                let id = fid.clone();
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(current_flow_id.as_deref() == Some(fid.as_str()))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.selected_flow =
                                        Some(id.clone());
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let root_launch = root.clone();
    let mut run_button = Button::new("thread-workflow-start")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .label(locale.text("threads.workflow.start").to_owned())
        .disabled(blocked_tip.is_some())
        .on_click(cx.listener(move |app, _, window, cx| {
            launch_from_composer(app, &root_launch, Some(window), cx);
        }));
    if let Some(tip) = blocked_tip {
        run_button = run_button.tooltip(tip);
    }

    let prompt_input = app.projects[index]
        .screens
        .threads
        .prompt_input
        .as_ref()
        .map(|(e, _)| e.clone());

    let composer_body: AnyElement = if let Some(task) = &selected_task_obj {
        let r_clear = root.clone();
        v_flex()
            .w_full()
            .px(px(18.0))
            .pt(px(16.0))
            .pb(px(12.0))
            .gap(px(6.0))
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
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .truncate()
                            .child(task.title.clone()),
                    )
                    .child(
                        Button::new("thread-workflow-clear-task")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_clear) {
                                    app.projects[i].screens.threads.selected_task = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when(!task.description.trim().is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(task.description.clone()),
                )
            })
            .into_any_element()
    } else if let Some(input) = &prompt_input {
        div()
            .w_full()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(4.0))
            .child(
                Textarea::new(input)
                    .appearance(false)
                    .bordered(false)
                    .h(px(96.0)),
            )
            .into_any_element()
    } else {
        div().into_any_element()
    };

    let r_wf_submit = root.clone();
    let r_wf_key = root.clone();
    let mut stack = v_flex()
        .w_full()
        .gap(px(10.0))
        .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
            launch_from_composer(app, &r_wf_submit, Some(window), cx);
            cx.stop_propagation();
        }))
        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            if is_primary_enter(event) {
                launch_from_composer(app, &r_wf_key, Some(window), cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        }))
        .child(
            theme::composer_card(cx)
                .overflow_hidden()
                .child(composer_body)
                .child(
                    h_flex()
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(s.border)
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(task_selector)
                                .child(flow_selector),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(Kbd::label(primary_enter_label()))
                                .child(run_button),
                        ),
                ),
        );

    if flow_options.is_empty() {
        let r_wf = root.clone();
        stack = stack.child(
            h_flex()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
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
                        .child(locale.text("runs.start.no_flows").to_owned()),
                )
                .child(
                    Button::new("thread-open-workflows")
                        .ghost()
                        .xsmall()
                        .label(locale.text("threads.workflow.configure").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_wf) {
                                app.projects[i].tab = Tab::Settings;
                                app.projects[i].settings_tab = SettingsTab::Workflows;
                                cx.notify();
                            }
                        })),
                ),
        );
    } else if hidden_flows > 0 {
        stack =
            stack.child(div().text_xs().text_color(s.muted).child(
                locale.format("runs.start.hidden", &[("count", &hidden_flows.to_string())]),
            ));
    }

    stack.into_any_element()
}

// ---- Active Thread Conversation View ---------------------------------------

fn render_thread_view(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let Some((thread, items, skipped)) = app.projects[index].screens.threads.cached_thread.clone()
    else {
        return render_new_thread_launcher(app, index, window, cx);
    };

    let inspector_open = app.inspector_open;
    let top_bar = render_thread_top_bar(app, index, &thread, &items, inspector_open, cx);
    let stream_pane = render_thread_stream_pane(app, index, &thread, &items, skipped, window, cx);

    let workspace: AnyElement = if inspector_open {
        let split_state = app.projects[index]
            .screens
            .threads
            .split
            .clone()
            .expect("split initialized");
        let inspector = render_thread_inspector(app, index, &thread, &items, window, cx);
        let initial_width = app.inspector_width;
        let app_handle = cx.entity().clone();
        h_resizable("threads-inspector-split")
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
                    .size(px(initial_width))
                    .size_range(px(*INSPECTOR_RANGE.start())..px(*INSPECTOR_RANGE.end()))
                    .child(inspector),
            )
            .into_any_element()
    } else {
        stream_pane
    };

    v_flex()
        .size_full()
        .bg(s.canvas)
        .child(top_bar)
        .child(div().flex_1().min_h_0().w_full().child(workspace))
        .into_any_element()
}

/// Opens or closes the inline find-in-conversation search bar for the active thread.
pub(crate) fn toggle_thread_search(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let currently_open = app.projects[index].screens.threads.search_open;
    if currently_open {
        app.projects[index].screens.threads.search_open = false;
        app.projects[index].screens.threads.search_query.clear();
        app.projects[index].screens.threads.search_active_match = 0;
        app.projects[index].screens.threads.search_input = None;
        let focus = app.focus_handle();
        window.focus(&focus, cx);
    } else {
        app.projects[index].screens.threads.search_open = true;
        let input = ensure_thread_search_input(app, index, window, cx);
        input.update(cx, |st, cx| st.focus(window, cx));
    }
    cx.notify();
}

fn ensure_thread_search_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Entity<InputState> {
    if let Some((input, _)) = &app.projects[index].screens.threads.search_input {
        return input.clone();
    }
    let root = app.projects[index].root.clone();
    let placeholder = app.locale.text("threads.search.placeholder").to_owned();
    let initial = app.projects[index].screens.threads.search_query.clone();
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
        move |app, input, event: &InputEvent, _window, cx| {
            let Some(i) = app.entry_index(&root) else {
                return;
            };
            match event {
                InputEvent::Change => {
                    let q = input.read(cx).value().to_string();
                    let st = &mut app.projects[i].screens.threads;
                    if st.search_query != q {
                        st.search_query = q;
                        st.search_active_match = 0;
                        st.search_scroll_pending = true;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let st = &mut app.projects[i].screens.threads;
                    if let Some((_, items, _)) = &st.cached_thread {
                        let count = matching_item_indices(items, &st.search_query).len();
                        if count > 0 {
                            st.search_active_match = (st.search_active_match + 1) % count;
                            st.search_scroll_pending = true;
                            cx.notify();
                        }
                    }
                }
                _ => {}
            }
        },
    );
    app.projects[index].screens.threads.search_input = Some((input.clone(), sub));
    input
}

/// Indices into `items` whose searchable text matches all whitespace-separated query terms.
pub(crate) fn matching_item_indices(items: &[ThreadItem], query: &str) -> Vec<usize> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let haystack = match &item.kind {
                ThreadItemKind::OperatorMessage { text, attachments } => {
                    let mut buf = text.clone();
                    for a in attachments {
                        buf.push(' ');
                        buf.push_str(&a.path);
                    }
                    buf
                }
                ThreadItemKind::AgentMessage { text, .. } => text.clone(),
                ThreadItemKind::Reasoning { summary, .. } => summary.clone(),
                ThreadItemKind::ToolCall {
                    name,
                    summary,
                    output,
                    ..
                } => format!("{name} {summary} {}", output.as_deref().unwrap_or_default()),
                ThreadItemKind::FileChange { path, .. } => path.clone(),
                ThreadItemKind::Approval { description, .. } => description.clone(),
                ThreadItemKind::GuideStage { title, brief, .. } => format!("{title} {brief}"),
                ThreadItemKind::Error { code, detail } => {
                    format!("{code} {}", detail.as_deref().unwrap_or_default())
                }
                ThreadItemKind::GitJob { branch, detail, .. } => {
                    format!("{branch} {}", detail.as_deref().unwrap_or_default())
                }
                ThreadItemKind::RunCard { run_id } => run_id.clone(),
                ThreadItemKind::TurnSummary { .. } => return None,
            };
            let lower = haystack.to_lowercase();
            terms
                .iter()
                .all(|t| lower.contains(t.as_str()))
                .then_some(idx)
        })
        .collect()
}

fn copy_thread_transcript(
    app: &mut SaioApp,
    thread: &Thread,
    items: &[ThreadItem],
    cx: &mut Context<SaioApp>,
) {
    let md = crate::run::export::format_thread_markdown(thread, items, app.locale);
    cx.write_to_clipboard(ClipboardItem::new_string(md));
    app.toasts
        .push(app.locale.text("threads.transcript_copied"), Tone::Success);
    cx.notify();
}

fn render_thread_top_bar(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    inspector_open: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let editing = app.projects[index].screens.threads.editing_title;
    let confirm_archive = app.projects[index].screens.threads.confirm_archive;
    let title_input = app.projects[index]
        .screens
        .threads
        .title_input
        .as_ref()
        .map(|(e, _)| e.clone());

    let display_title = if thread.title.is_empty() {
        locale.text("threads.untitled").to_owned()
    } else {
        thread.title.clone()
    };

    let title_block: AnyElement = if editing && let Some(input) = title_input {
        let r_save = root.clone();
        let r_cancel = root.clone();
        h_flex()
            .items_center()
            .gap(px(6.0))
            .flex_1()
            .min_w_0()
            .child(div().w(px(280.0)).child(Input::new(&input).small()))
            .child(
                Button::new("thread-title-save")
                    .primary()
                    .xsmall()
                    .label(locale.text("common.save").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        commit_title_edit(app, &r_save, cx);
                    })),
            )
            .child(
                Button::new("thread-title-cancel")
                    .ghost()
                    .xsmall()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_cancel) {
                            app.projects[i].screens.threads.editing_title = false;
                            app.projects[i].screens.threads.title_input = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    } else {
        let r_edit = root.clone();
        let raw_title = thread.title.clone();
        let can_edit = !thread.archived;
        h_flex()
            .items_center()
            .gap(px(8.0))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .truncate()
                    .child(display_title),
            )
            .when(can_edit, |row| {
                row.child(
                    Button::new("thread-title-edit")
                        .ghost()
                        .xsmall()
                        .label(locale.text("common.edit").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_edit) {
                                app.projects[i].screens.threads.editing_title = true;
                                app.projects[i].screens.threads.title_draft = raw_title.clone();
                                app.projects[i].screens.threads.title_input = None;
                                cx.notify();
                            }
                        })),
                )
            })
            .into_any_element()
    };

    let tone = thread_tone(thread.status);
    let status_chip = theme::badge(tone, status_label(locale, thread.status), cx);
    let loc_label = locale
        .text(&format!("threads.location.{}", thread.location.key()))
        .to_owned();

    let archive_area: AnyElement = if thread.archived {
        div().into_any_element()
    } else if confirm_archive {
        let r_no = root.clone();
        let r_yes = root.clone();
        let tid = thread.id.clone();
        h_flex()
            .items_center()
            .gap(px(6.0))
            .when(thread.worktree_branch.is_some(), |row| {
                row.child(
                    div()
                        .max_w(px(360.0))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("threads.archive.worktree_note").to_owned()),
                )
            })
            .child(
                Button::new("thread-archive-cancel")
                    .secondary()
                    .xsmall()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_no) {
                            app.projects[i].screens.threads.confirm_archive = false;
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("thread-archive-confirm")
                    .danger()
                    .xsmall()
                    .label(locale.text("threads.archive.confirm").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_yes) {
                            app.projects[i].screens.threads.confirm_archive = false;
                            if let Some(sup) = &app.projects[i].threads {
                                sup.send(ThreadCommand::Archive {
                                    thread_id: tid.clone(),
                                });
                                app.schedule_poll_if_needed(cx);
                            } else {
                                app.toasts
                                    .push(app.locale.text("threads.unavailable"), Tone::Danger);
                            }
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    } else {
        let r_ask = root.clone();
        Button::new("thread-archive")
            .ghost()
            .xsmall()
            .icon(theme::icon::TRASH)
            .tooltip(locale.text("threads.archive").to_owned())
            .disabled(thread.status.is_active())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_ask) {
                    app.projects[i].screens.threads.confirm_archive = true;
                    cx.notify();
                }
            }))
            .into_any_element()
    };

    let inspector_icon = if inspector_open {
        theme::icon::INSPECTOR_CLOSE
    } else {
        theme::icon::INSPECTOR_OPEN
    };
    let search_open = app.projects[index].screens.threads.search_open;
    let r_search = root.clone();
    let thread_for_copy = thread.clone();
    let items_for_copy = items.to_vec();

    h_flex()
        .w_full()
        .h(px(48.0))
        .px(px(20.0))
        .border_b_1()
        .border_color(s.border)
        .bg(s.canvas)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(title_block)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(theme::chip(
                    format!("{} · {}", thread.profile_name, thread.effective_model()),
                    cx,
                ))
                .child(theme::chip(loc_label, cx))
                .child(status_chip)
                .child(
                    Button::new("thread-search-toggle")
                        .debug_selector(|| "thread-search-toggle".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::SEARCH)
                        .tooltip(locale.text("threads.search.toggle").to_owned())
                        .when(search_open, |b| b.bg(s.active_row).text_color(s.text))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if let Some(i) = app.entry_index(&r_search) {
                                toggle_thread_search(app, i, window, cx);
                            }
                        })),
                )
                .child(
                    Button::new("thread-copy-transcript")
                        .debug_selector(|| "thread-copy-transcript".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::COPY)
                        .tooltip(locale.text("threads.copy_transcript").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            copy_thread_transcript(app, &thread_for_copy, &items_for_copy, cx);
                        })),
                )
                .child(archive_area)
                .child(
                    Button::new("thread-toggle-inspector")
                        .ghost()
                        .xsmall()
                        .icon(inspector_icon)
                        .tooltip(locale.text("threads.inspector.toggle").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.set_inspector_open(!app.inspector_open);
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

fn render_thread_stream_pane(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    skipped: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let search_open = app.projects[index].screens.threads.search_open;
    let search_input = if search_open {
        Some(ensure_thread_search_input(app, index, window, cx))
    } else {
        None
    };

    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let problem = app.projects[index].screens.threads.problem.clone();
    let scroll_handle = app.projects[index].screens.threads.scroll.clone();
    let search_query = app.projects[index].screens.threads.search_query.clone();
    let matches = if search_open && !search_query.trim().is_empty() {
        matching_item_indices(items, &search_query)
    } else {
        Vec::new()
    };
    let active_match_pos = if matches.is_empty() {
        0
    } else {
        app.projects[index]
            .screens
            .threads
            .search_active_match
            .min(matches.len() - 1)
    };
    let active_item_idx = matches.get(active_match_pos).copied();

    let search_bar = search_input.map(|input| {
        let count = matches.len();
        let count_label = if search_query.trim().is_empty() {
            String::new()
        } else if count == 0 {
            locale.text("threads.search.no_matches").to_owned()
        } else {
            locale.format(
                "threads.search.count",
                &[
                    ("current", &(active_match_pos + 1).to_string()),
                    ("total", &count.to_string()),
                ],
            )
        };
        let r_prev = root.clone();
        let r_next = root.clone();
        let r_close = root.clone();
        h_flex()
            .id("thread-search-bar")
            .debug_selector(|| "thread-search-bar".into())
            .w_full()
            .px(px(20.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(s.border)
            .bg(s.surface)
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(theme::STREAM_MAX_WIDTH))
                    .items_center()
                    .gap(px(8.0))
                    .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&input)
                                .xsmall()
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .when(!count_label.is_empty(), |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .flex_shrink_0()
                                .child(count_label),
                        )
                    })
                    .child(
                        Button::new("thread-search-prev")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::ARROW_UP)
                            .tooltip(locale.text("threads.search.prev").to_owned())
                            .disabled(count == 0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_prev)
                                    && count > 0
                                {
                                    let st = &mut app.projects[i].screens.threads;
                                    let cur = st.search_active_match.min(count - 1);
                                    st.search_active_match = (cur + count - 1) % count;
                                    st.search_scroll_pending = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("thread-search-next")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::ARROW_DOWN)
                            .tooltip(locale.text("threads.search.next").to_owned())
                            .disabled(count == 0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_next)
                                    && count > 0
                                {
                                    let st = &mut app.projects[i].screens.threads;
                                    st.search_active_match = (st.search_active_match + 1) % count;
                                    st.search_scroll_pending = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("thread-search-close")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if let Some(i) = app.entry_index(&r_close) {
                                    toggle_thread_search(app, i, window, cx);
                                }
                            })),
                    ),
            )
    });

    let mut stream_scroll = v_flex()
        .id("thread-stream-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(&scroll_handle)
        .overflow_y_scrollbar()
        .items_center()
        .px(px(28.0))
        .py(px(24.0))
        .gap(px(14.0));
    let mut scroll_child_count = 0usize;
    let wrap_row = |child: AnyElement| {
        div()
            .w_full()
            .max_w(px(theme::STREAM_MAX_WIDTH))
            .child(child)
    };

    if let Some(key) = problem {
        let r_dismiss = root.clone();
        stream_scroll = stream_scroll.child(wrap_row(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(theme::notice(
                    Tone::Danger,
                    locale.text(&key).to_owned(),
                    cx,
                )))
                .child(
                    Button::new("thread-dismiss-problem")
                        .ghost()
                        .xsmall()
                        .label(locale.text("runs.dismiss").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_dismiss) {
                                app.projects[i].screens.threads.problem = None;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    if skipped > 0 {
        stream_scroll = stream_scroll.child(wrap_row(
            theme::notice(
                Tone::Warning,
                locale.format("threads.skipped_items", &[("count", &skipped.to_string())]),
                cx,
            )
            .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    if thread.location == ExecutionLocation::Local {
        stream_scroll = stream_scroll.child(wrap_row(
            theme::notice(
                Tone::Warning,
                locale.text("threads.location.local_warning").to_owned(),
                cx,
            )
            .into_any_element(),
        ));
        scroll_child_count += 1;
    }

    let mut target_scroll_child: Option<usize> = None;
    if items.is_empty() {
        stream_scroll = stream_scroll.child(wrap_row(
            div()
                .py(px(32.0))
                .text_sm()
                .text_color(s.muted)
                .child(locale.text("threads.empty_stream").to_owned())
                .into_any_element(),
        ));
    } else {
        for (idx, item) in items.iter().enumerate() {
            let rendered = render_thread_item(app, index, thread, item, cx);
            let is_active_match = active_item_idx == Some(idx);
            let is_match = is_active_match || matches.contains(&idx);
            if is_active_match {
                target_scroll_child = Some(scroll_child_count);
            }
            if is_match {
                stream_scroll = stream_scroll.child(wrap_row(
                    div()
                        .w_full()
                        .p(px(6.0))
                        .rounded(px(theme::CARD_RADIUS))
                        .border_1()
                        .border_color(if is_active_match {
                            s.accent
                        } else {
                            s.border_strong
                        })
                        .when(is_active_match, |d| d.bg(s.accent_soft))
                        .child(rendered)
                        .into_any_element(),
                ));
            } else {
                stream_scroll = stream_scroll.child(wrap_row(rendered));
            }
            scroll_child_count += 1;
        }
    }

    if thread.status == ThreadStatus::BudgetExceeded
        && let Some(dim) = thread.budget.exhausted
    {
        stream_scroll = stream_scroll.child(wrap_row(render_budget_exceeded_banner(
            thread, dim, &root, locale, cx,
        )));
    }

    stream_scroll = stream_scroll.child(div().h(px(24.0)));

    if app.projects[index].screens.threads.search_scroll_pending {
        app.projects[index].screens.threads.search_scroll_pending = false;
        if let Some(child_idx) = target_scroll_child {
            scroll_handle.scroll_to_item(child_idx);
        }
    }

    let dock = render_reply_dock(app, index, thread, items, cx);

    v_flex()
        .size_full()
        .when_some(search_bar, |col, bar| col.child(bar))
        .child(stream_scroll)
        .child(dock)
        .into_any_element()
}

fn render_thread_item(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    item: &ThreadItem,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let fold_key = item.id.clone();
    let expanded = app.projects[index]
        .screens
        .threads
        .folds
        .get(&fold_key)
        .copied()
        .unwrap_or(false);

    match &item.kind {
        ThreadItemKind::OperatorMessage { text, attachments } => h_flex()
            .w_full()
            .justify_end()
            .child(
                v_flex()
                    .max_w(px(620.0))
                    .items_end()
                    .gap(px(6.0))
                    .when(!attachments.is_empty(), |col| {
                        let sel = format!("thread-op-attachments-{}", item.id);
                        col.child(
                            h_flex()
                                .debug_selector(move || sel.clone())
                                .flex_wrap()
                                .justify_end()
                                .gap(px(6.0))
                                .children(attachments.iter().map(|att| {
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(s.surface)
                                        .border_1()
                                        .border_color(s.border)
                                        .child(
                                            Icon::new(theme::icon::FILE)
                                                .xsmall()
                                                .text_color(s.muted),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(300.0))
                                                .text_xs()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(att.path.clone()),
                                        )
                                        .when(att.truncated, |chip| {
                                            chip.child(theme::tone_chip(
                                                Tone::Warning,
                                                locale.text("threads.files.truncated").to_owned(),
                                                cx,
                                            ))
                                        })
                                })),
                        )
                    })
                    .when(!text.trim().is_empty(), |col| {
                        col.child(
                            div()
                                .max_w(px(620.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .rounded(px(theme::CARD_RADIUS))
                                .bg(s.elevated)
                                .border_1()
                                .border_color(s.border_strong)
                                .text_sm()
                                .text_color(s.text)
                                .child(text.clone()),
                        )
                    }),
            )
            .into_any_element(),

        ThreadItemKind::AgentMessage { text, streaming } => {
            let copy_btn = (!*streaming && !text.trim().is_empty()).then(|| {
                let payload = text.clone();
                Button::new(SharedString::from(format!("thread-msg-copy-{}", item.id)))
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::COPY)
                    .tooltip(locale.text("threads.copy_response").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
                        app.toasts
                            .push(app.locale.text("common.copied"), Tone::Success);
                        cx.notify();
                    }))
            });
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(Icon::new(theme::icon::ROBOT).xsmall().text_color(s.muted))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.secondary)
                                        .child(thread.profile_name.clone()),
                                )
                                .when(*streaming, |row| row.child(Spinner::new().xsmall())),
                        )
                        .when_some(copy_btn, |row, btn| row.child(btn)),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pl(px(22.0))
                        .child(markdown::render(&item.id, text, false, locale, cx)),
                )
                .into_any_element()
        }

        ThreadItemKind::Reasoning { summary, streaming } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-reason-{}", item.id)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_fold) {
                                let entry = app.projects[i]
                                    .screens
                                    .threads
                                    .folds
                                    .entry(k.clone())
                                    .or_insert(false);
                                *entry = !*entry;
                                cx.notify();
                            }
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(if expanded {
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
                                        .text_color(s.secondary)
                                        .child(locale.text("threads.item.reasoning").to_owned()),
                                )
                                .when(*streaming, |row| row.child(Spinner::new().xsmall())),
                        ),
                )
                .when(expanded, |col| {
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px(px(14.0))
                            .pb(px(12.0))
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(s.border)
                            .child(markdown::render(
                                &format!("{}-reason", item.id),
                                summary,
                                true,
                                locale,
                                cx,
                            )),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::ToolCall {
            name,
            summary,
            input,
            output,
            state,
            ..
        } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            let tool_state = *state;
            let expanded = tool_call_expanded(
                &app.projects[index].screens.threads.folds,
                &fold_key,
                tool_state,
            );
            let tone = match state {
                ToolItemState::Running => Tone::Info,
                ToolItemState::Done => Tone::Success,
                ToolItemState::Failed => Tone::Danger,
            };
            let state_text = locale
                .text(&format!("threads.tool.{}", state.key()))
                .to_owned();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-tool-{}", item.id)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_fold) {
                                toggle_tool_call_fold(
                                    &mut app.projects[i].screens.threads.folds,
                                    &k,
                                    tool_state,
                                );
                                cx.notify();
                            }
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(if expanded {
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
                                        .text_color(s.text)
                                        .child(name.clone()),
                                )
                                .when(!summary.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(s.muted)
                                            .truncate()
                                            .child(summary.clone()),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(*state == ToolItemState::Running, |row| {
                                    row.child(Spinner::new().xsmall())
                                })
                                .child(theme::tone_chip(tone, state_text, cx)),
                        ),
                )
                .when(expanded, |col| {
                    col.child(
                        v_flex()
                            .w_full()
                            .px(px(14.0))
                            .py(px(10.0))
                            .gap(px(8.0))
                            .border_t_1()
                            .border_color(s.border)
                            .when(!input.is_empty(), |inner| {
                                inner.child(
                                    v_flex()
                                        .gap(px(4.0))
                                        .child(
                                            div().text_xs().text_color(s.muted).child(
                                                locale.text("threads.tool.input").to_owned(),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .p(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(s.elevated)
                                                .text_xs()
                                                .text_color(s.text)
                                                .child(input.clone()),
                                        ),
                                )
                            })
                            .when_some(output.clone(), |inner, out| {
                                inner.child(
                                    v_flex()
                                        .gap(px(4.0))
                                        .child(
                                            div().text_xs().text_color(s.muted).child(
                                                locale.text("threads.tool.output").to_owned(),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .p(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(s.elevated)
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .child(out),
                                        ),
                                )
                            }),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::FileChange { path, kind, diff } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            let kind_tone = match kind {
                FileChangeKind::Created => Tone::Success,
                FileChangeKind::Modified => Tone::Info,
                FileChangeKind::Deleted => Tone::Danger,
            };
            let kind_label = locale
                .text(&format!("threads.file.{}", kind.key()))
                .to_owned();
            let has_diff = diff.is_some();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-file-{}", item.id)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .when(has_diff, |el| {
                            el.cursor_pointer()
                                .hover(|st| st.bg(s.hover))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_fold) {
                                        let entry = app.projects[i]
                                            .screens
                                            .threads
                                            .folds
                                            .entry(k.clone())
                                            .or_insert(false);
                                        *entry = !*entry;
                                        cx.notify();
                                    }
                                }))
                        })
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .when(has_diff, |row| {
                                    row.child(
                                        Icon::new(if expanded {
                                            theme::icon::CHEVRON_DOWN
                                        } else {
                                            theme::icon::CHEVRON_RIGHT
                                        })
                                        .xsmall()
                                        .text_color(s.muted),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(path.clone()),
                                ),
                        )
                        .child(theme::tone_chip(kind_tone, kind_label, cx)),
                )
                .when(expanded, |col| {
                    col.when_some(diff.clone(), |inner, diff_text| {
                        inner.child(
                            div()
                                .w_full()
                                .p(px(12.0))
                                .border_t_1()
                                .border_color(s.border)
                                .bg(s.elevated)
                                .text_xs()
                                .text_color(s.secondary)
                                .child(diff_text),
                        )
                    })
                })
                .into_any_element()
        }

        ThreadItemKind::Approval {
            request_id,
            action,
            description,
            status,
            reason,
            ..
        } => {
            let tone = match status {
                ThreadApprovalStatus::Pending => Tone::Warning,
                ThreadApprovalStatus::Approved => Tone::Success,
                ThreadApprovalStatus::Denied | ThreadApprovalStatus::PolicyDenied => Tone::Danger,
                ThreadApprovalStatus::Withdrawn => Tone::Neutral,
            };
            let tc = theme::tone_colors(tone, cx);
            let action_label = locale
                .text(&format!("threads.approval.action.{}", action.key()))
                .to_owned();
            let status_text = locale
                .text(&format!("threads.approval.status.{}", status.key()))
                .to_owned();
            let summary_target = approval_target(action);
            let reason_text = reason
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(|r| approval_reason_text(locale, r));
            let pending = *status == ThreadApprovalStatus::Pending;

            let r_deny = root.clone();
            let r_approve = root.clone();
            let tid_deny = thread.id.clone();
            let tid_approve = thread.id.clone();
            let req_deny = request_id.clone();
            let req_approve = request_id.clone();

            v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(theme::CARD_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(tc.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(theme::status_dot(tone, cx))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(action_label),
                                ),
                        )
                        .child(theme::tone_chip(tone, status_text, cx)),
                )
                .when(!summary_target.is_empty(), |col| {
                    col.child(theme::mono_chip(summary_target, cx))
                })
                .when(!description.is_empty(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(s.secondary)
                            .child(description.clone()),
                    )
                })
                .when_some(reason_text, |col, why| {
                    col.child(div().text_xs().text_color(tc.fg).child(why))
                })
                .when(pending, |col| {
                    col.child(
                        h_flex()
                            .w_full()
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(s.border)
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new(SharedString::from(format!("thread-deny-{}", item.id)))
                                    .secondary()
                                    .small()
                                    .label(locale.text("threads.approval.deny").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_deny)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Deny {
                                                thread_id: tid_deny.clone(),
                                                request_id: req_deny.clone(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "thread-approve-{}",
                                    item.id
                                )))
                                .primary()
                                .small()
                                .label(locale.text("threads.approval.approve").to_owned())
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_approve)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Approve {
                                                thread_id: tid_approve.clone(),
                                                request_id: req_approve.clone(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::Error { code, detail } => {
            let key = format!("error.{code}");
            let base = locale.text(&key);
            let msg = match detail {
                Some(d) if !d.is_empty() => format!("{base} ({d})"),
                _ => base.to_owned(),
            };
            theme::notice(Tone::Danger, msg, cx).into_any_element()
        }

        ThreadItemKind::TurnSummary { usage, interrupted } => {
            let cost = match usage.cost_usd {
                Some(usd) => runs::format_money(usd),
                None => locale.text("threads.usage.cost_unavailable").to_owned(),
            };
            let tokens = usage.total_tokens.to_string();
            let summary = if *interrupted {
                locale.format(
                    "threads.turn.interrupted_summary",
                    &[("tokens", &tokens), ("cost", &cost)],
                )
            } else {
                locale.format(
                    "threads.turn.summary",
                    &[("tokens", &tokens), ("cost", &cost)],
                )
            };
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .py(px(2.0))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .child(div().text_xs().text_color(s.muted).child(summary))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .into_any_element()
        }

        ThreadItemKind::GitJob { .. } => {
            changes::render_job(app, index, thread, item, "stream", cx)
        }
        ThreadItemKind::RunCard { run_id } => run_card::render(app, index, &item.id, run_id, cx),
        ThreadItemKind::GuideStage {
            index: stage,
            total,
            title,
            gate,
            status,
            brief,
        } => render_guide_stage(
            app, index, thread, item, *stage, *total, title, *gate, *status, brief, cx,
        ),
    }
}

pub(crate) fn guide_is_active(status: GuideStatus) -> bool {
    matches!(
        status,
        GuideStatus::Running | GuideStatus::Waiting | GuideStatus::Paused
    )
}

/// A stage card. Approve (Waiting) and Continue (Paused) show only on the guide's current card,
/// each with Cancel.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn render_guide_stage(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    item: &ThreadItem,
    stage: usize,
    total: usize,
    title: &str,
    gate: bool,
    status: GuideStatus,
    brief: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let tone = match status {
        GuideStatus::Running => Tone::Info,
        GuideStatus::Waiting | GuideStatus::Paused => Tone::Warning,
        GuideStatus::Done => Tone::Success,
        GuideStatus::Cancelled => Tone::Neutral,
    };
    let tc = theme::tone_colors(tone, cx);
    let key = match status {
        GuideStatus::Running => "running",
        GuideStatus::Waiting => "waiting",
        GuideStatus::Paused => "paused",
        GuideStatus::Done => "done",
        GuideStatus::Cancelled => "cancelled",
    };
    let heading = locale.format(
        "threads.guide.stage",
        &[
            ("index", (stage + 1).to_string().as_str()),
            ("total", total.to_string().as_str()),
            ("title", title),
        ],
    );
    let current = thread
        .guide
        .as_ref()
        .is_some_and(|g| g.item_id.as_deref() == Some(item.id.as_str()));
    let gate_brief = if !gate {
        None
    } else if !brief.trim().is_empty() {
        Some(brief.trim().to_owned())
    } else if current {
        // Fallback only for an active card persisted before `GuideStage.brief` existed.
        thread
            .guide
            .as_ref()
            .and_then(|g| g.stages.get(stage))
            .filter(|st| st.gate && !st.prompt.trim().is_empty())
            .map(|st| st.prompt.trim().to_owned())
    } else {
        None
    };
    let hint = match status {
        GuideStatus::Waiting if current => Some("threads.guide.waiting_hint"),
        GuideStatus::Paused if current => Some("threads.guide.paused_hint"),
        _ => None,
    };
    let actions = current && matches!(status, GuideStatus::Waiting | GuideStatus::Paused);
    let busy = thread.status.is_active();
    let send = |action: GuideAction| {
        let root = app.projects[index].root.clone();
        let thread_id = thread.id.clone();
        cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::Guide {
                    thread_id: thread_id.clone(),
                    action: action.clone(),
                });
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        })
    };
    let mut cancel = Button::new(SharedString::from(format!("guide-cancel-{}", item.id)))
        .debug_selector(|| "guide-cancel".into())
        .secondary()
        .small()
        .label(locale.text("threads.guide.cancel").to_owned())
        .disabled(busy)
        .on_click(send(GuideAction::Cancel));
    let (go_id, go_label, go_action) = if status == GuideStatus::Waiting {
        (
            "guide-approve",
            "threads.guide.approve",
            GuideAction::Approve,
        )
    } else {
        (
            "guide-continue",
            "threads.guide.continue",
            GuideAction::Continue,
        )
    };
    let mut go = Button::new(SharedString::from(format!("{go_id}-{}", item.id)))
        .debug_selector(move || go_id.into())
        .primary()
        .small()
        .label(locale.text(go_label).to_owned())
        .disabled(busy)
        .on_click(send(go_action));
    if busy {
        let tip = locale.text("threads.guide.busy").to_owned();
        go = go.tooltip(tip.clone());
        cancel = cancel.tooltip(tip);
    }

    v_flex()
        .w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(tc.border)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(theme::status_dot(tone, cx))
                        .child(
                            div()
                                .min_w_0()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        ),
                )
                .child(theme::tone_chip(
                    tone,
                    locale
                        .text(&format!("threads.guide.status.{key}"))
                        .to_owned(),
                    cx,
                )),
        )
        .when_some(gate_brief, |col, note| {
            let sel = format!("guide-gate-brief-{}", item.id);
            col.child(
                div()
                    .debug_selector(move || sel.clone())
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .text_xs()
                    .text_color(s.text)
                    .child(note),
            )
        })
        .when_some(hint, |col, key| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.secondary)
                    .child(locale.text(key).to_owned()),
            )
        })
        .when(actions, |col| {
            col.child(
                h_flex()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(s.border)
                    .justify_end()
                    .gap(px(8.0))
                    .child(cancel)
                    .child(go),
            )
        })
        .into_any_element()
}

fn approval_reason_text(locale: Locale, code: &str) -> String {
    let key = format!("threads.approval.reason.{code}");
    let text = locale.text(&key);
    if text == key {
        code.to_owned()
    } else {
        text.to_owned()
    }
}

fn approval_target(action: &ThreadApprovalAction) -> String {
    match action {
        ThreadApprovalAction::WriteFile { path } | ThreadApprovalAction::DeleteFile { path } => {
            path.clone()
        }
        ThreadApprovalAction::ExecCommand { command } => command.clone(),
        ThreadApprovalAction::NetworkAccess { host } => host.clone(),
        ThreadApprovalAction::ToolCall { tool, summary } => {
            if summary.is_empty() {
                tool.clone()
            } else {
                format!("{tool}: {summary}")
            }
        }
    }
}

fn default_extend_delta(dim: BudgetDimension) -> u64 {
    match dim {
        BudgetDimension::Cost => 5,
        BudgetDimension::Turns => 10,
        BudgetDimension::Tokens => 250_000,
        BudgetDimension::Runtime => 30,
    }
}

fn render_budget_exceeded_banner(
    thread: &Thread,
    dim: BudgetDimension,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let danger = theme::tone_colors(Tone::Danger, cx);
    let dim_label = locale
        .text(&format!("threads.budget.dim.{}", dim.key()))
        .to_owned();
    let msg = locale.format("threads.budget.exceeded", &[("dimension", &dim_label)]);
    let r_ext = root.to_path_buf();
    let tid = thread.id.clone();
    let delta = default_extend_delta(dim);

    h_flex()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(danger.border)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(danger.fg)
                .child(msg),
        )
        .child(
            Button::new("thread-extend-budget")
                .primary()
                .xsmall()
                .label(locale.text("threads.budget.extend").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_ext)
                        && let Some(sup) = &app.projects[i].threads
                    {
                        sup.send(ThreadCommand::ExtendBudget {
                            thread_id: tid.clone(),
                            dimension: dim,
                            delta,
                        });
                        app.schedule_poll_if_needed(cx);
                        cx.notify();
                    }
                })),
        )
        .into_any_element()
}

#[inline(never)]
fn render_attach_button(
    app: &SaioApp,
    index: usize,
    id: &'static str,
    extra_disabled: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let count = app.projects[index]
        .screens
        .threads
        .current_attachments()
        .len();
    let full = count >= MAX_ATTACHED_FILES;
    let max_str = MAX_ATTACHED_FILES.to_string();
    let tip = if full {
        locale.format("threads.files.limit_tip", &[("max", max_str.as_str())])
    } else {
        locale.text("threads.files.attach_tip").to_owned()
    };
    Button::new(id)
        .debug_selector(move || id.into())
        .ghost()
        .xsmall()
        .icon(theme::icon::FILE)
        .label(locale.text("threads.files.attach").to_owned())
        .tooltip(tip)
        .disabled(extra_disabled || full)
        .on_click(cx.listener(move |app, _, _, cx| {
            open_manual_file_picker(app, &root, cx);
        }))
        .into_any_element()
}

#[inline(never)]
fn render_char_limit_hint(char_count: usize, locale: Locale, cx: &App) -> Option<AnyElement> {
    if char_count < CHAR_HINT_THRESHOLD {
        return None;
    }
    let tone = if char_count > MAX_OPERATOR_MESSAGE_CHARS {
        Tone::Danger
    } else {
        Tone::Warning
    };
    let tc = theme::tone_colors(tone, cx);
    let label = locale.format(
        "threads.composer.char_count",
        &[
            ("used", &char_count.to_string()),
            ("max", &MAX_OPERATOR_MESSAGE_CHARS.to_string()),
        ],
    );
    Some(
        div()
            .text_xs()
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(tc.fg)
            .child(label)
            .into_any_element(),
    )
}

#[inline(never)]
fn render_composer_attachments(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let attachments = app.projects[index]
        .screens
        .threads
        .current_attachments()
        .to_vec();
    if attachments.is_empty() {
        return None;
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let count = attachments.len();
    let show_counter = count >= 5;

    Some(
        h_flex()
            .debug_selector(|| "composer-attachments-bar".into())
            .w_full()
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(2.0))
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(attachments.into_iter().enumerate().map(|(idx, path)| {
                let r_rem = root.clone();
                let p_rem = path.clone();
                let display = path.clone();
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(8.0))
                    .pr(px(3.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border_strong)
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .max_w(px(260.0))
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(s.text)
                            .truncate()
                            .child(display),
                    )
                    .child(
                        Button::new(("composer-attachment-remove", idx))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .tooltip(locale.text("threads.files.remove").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_rem) {
                                    app.projects[i].screens.threads.remove_attachment(&p_rem);
                                    cx.notify();
                                }
                            })),
                    )
            }))
            .when(show_counter, |row| {
                row.child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(s.muted)
                        .child(format!("{count}/{MAX_ATTACHED_FILES}")),
                )
            })
            .into_any_element(),
    )
}

#[inline(never)]
fn render_file_picker_popover(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let picker = &app.projects[index].screens.threads.file_picker;
    if !picker.open {
        return None;
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let mode = picker.mode;
    let loading = picker.loading;
    let truncated = picker.truncated;
    let query = picker.query.clone();
    let search_input = picker.search_input.as_ref().map(|(e, _)| e.clone());
    let matches = app.projects[index].screens.threads.filtered_picker_files();
    let selected = picker.selected.min(matches.len().saturating_sub(1));

    let r_refresh = root.clone();
    let r_close = root.clone();
    let header: AnyElement = match mode {
        Some(PickerMode::Manual) => h_flex()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(s.border)
            .items_center()
            .gap(px(6.0))
            .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
            .child(div().flex_1().min_w_0().when_some(search_input, |el, inp| {
                el.child(Input::new(&inp).appearance(false).bordered(false).xsmall())
            }))
            .child(
                Button::new("file-picker-refresh")
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::REFRESH)
                    .tooltip(locale.text("threads.changes.refresh").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_refresh) {
                            request_workspace_files(app, i, true, cx);
                            cx.notify();
                        }
                    })),
            )
            .child(Kbd::label("Esc"))
            .into_any_element(),
        _ => h_flex()
            .w_full()
            .px(px(12.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(s.border)
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.secondary)
                            .truncate()
                            .child(if query.is_empty() {
                                locale.text("threads.files.picker_title").to_owned()
                            } else {
                                format!("@{query}")
                            }),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(Kbd::label("↵"))
                    .child(Kbd::label("Esc"))
                    .child(
                        Button::new("file-picker-close")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_close) {
                                    let target = app.projects[i].screens.threads.selected.clone();
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .file_picker
                                        .close(target, true);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element(),
    };

    let body: AnyElement = if loading && matches.is_empty() {
        h_flex()
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .items_center()
            .gap(px(8.0))
            .child(Spinner::new().xsmall())
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.files.loading").to_owned()),
            )
            .into_any_element()
    } else if matches.is_empty() {
        div()
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("threads.files.empty").to_owned())
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .max_h(px(220.0))
            .overflow_y_scrollbar()
            .p(px(4.0))
            .gap(px(1.0))
            .children(matches.into_iter().enumerate().map(|(idx, path)| {
                let is_sel = idx == selected;
                let (dir_part, file_name) = match path.rsplit_once('/') {
                    Some((d, f)) => (Some(d.to_owned()), f.to_owned()),
                    None => (None, path.clone()),
                };
                let r_pick = root.clone();
                let p_pick = path.clone();
                h_flex()
                    .id(("file-picker-row", idx))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(if is_sel {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        pick_file_from_picker(app, &r_pick, p_pick.clone(), Some(window), cx);
                    }))
                    .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .flex_shrink_0()
                            .child(file_name),
                    )
                    .when_some(dir_part, |row, dir| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(s.muted)
                                .truncate()
                                .child(dir),
                        )
                    })
            }))
            .into_any_element()
    };

    Some(
        v_flex()
            .debug_selector(|| "composer-file-picker".into())
            .w_full()
            .mb(px(6.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border_strong)
            .shadow_md()
            .overflow_hidden()
            .child(header)
            .child(body)
            .when(truncated, |col| {
                col.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(5.0))
                        .border_t_1()
                        .border_color(s.border)
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("threads.files.list_cut").to_owned()),
                )
            })
            .into_any_element(),
    )
}

#[inline(never)]
fn render_reply_dock(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;

    if thread.archived {
        let root = app.projects[index].root.clone();
        let tid = thread.id.clone();
        let th_copy = thread.clone();
        let items_copy = items.to_vec();
        return div()
            .w_full()
            .px(px(28.0))
            .py(px(14.0))
            .border_t_1()
            .border_color(s.border)
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(theme::STREAM_MAX_WIDTH))
                    .mx_auto()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(theme::notice(
                        Tone::Neutral,
                        locale.text("threads.archived_notice").to_owned(),
                        cx,
                    )))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(
                                Button::new("thread-archived-copy")
                                    .secondary()
                                    .small()
                                    .icon(theme::icon::COPY)
                                    .label(locale.text("threads.copy_transcript").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        copy_thread_transcript(app, &th_copy, &items_copy, cx);
                                    })),
                            )
                            .child(
                                Button::new("thread-restore-archived")
                                    .debug_selector(|| "thread-restore-archived".into())
                                    .primary()
                                    .small()
                                    .label(locale.text("threads.restore").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&root)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Unarchive {
                                                thread_id: tid.clone(),
                                            });
                                            app.toasts.push(
                                                app.locale.text("threads.restored"),
                                                Tone::Success,
                                            );
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element();
    }

    let queue_panel = (!thread.queued_messages.is_empty())
        .then(|| render_queued_messages_panel(app, index, thread, cx));
    let file_picker = render_file_picker_popover(app, index, cx);
    let composer_card = render_reply_composer_card(app, index, thread, cx);
    let root = app.projects[index].root.clone();
    let r_down = root.clone();
    let r_up = root.clone();
    let r_enter = root.clone();
    let r_tab = root.clone();
    let r_submit = root.clone();
    let r_key = root.clone();
    let active = thread.status.is_active();
    let budget_blocked = thread.status == ThreadStatus::BudgetExceeded;

    div()
        .w_full()
        .px(px(28.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(s.border)
        .bg(s.canvas)
        .child(
            div()
                .w_full()
                .max_w(px(theme::STREAM_MAX_WIDTH))
                .mx_auto()
                .capture_action(cx.listener(move |app, _: &MoveDown, _, cx| {
                    if let Some(i) = app.entry_index(&r_down)
                        && app.projects[i].screens.threads.file_picker.open
                    {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &MoveUp, _, cx| {
                    if let Some(i) = app.entry_index(&r_up)
                        && app.projects[i].screens.threads.file_picker.open
                    {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        app.projects[i]
                            .screens
                            .threads
                            .file_picker
                            .move_selection(-1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &InputEnter, window, cx| {
                    if let Some(i) = app.entry_index(&r_enter)
                        && app.projects[i].screens.threads.file_picker.open
                        && confirm_selected_file(app, &r_enter, Some(window), cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &IndentInline, window, cx| {
                    if let Some(i) = app.entry_index(&r_tab)
                        && app.projects[i].screens.threads.file_picker.open
                        && confirm_selected_file(app, &r_tab, Some(window), cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
                    if let Some(i) = app.entry_index(&r_submit) {
                        if app.projects[i].screens.threads.file_picker.open
                            || app.projects[i].screens.threads.editing_queue.is_some()
                        {
                            return;
                        }
                        if active {
                            queue_reply(app, &r_submit, true, Some(window), cx);
                        } else if !budget_blocked {
                            send_reply(app, &r_submit, Some(window), cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                    let Some(i) = app.entry_index(&r_key) else {
                        return;
                    };
                    if app.projects[i].screens.threads.file_picker.open {
                        let count = app.projects[i]
                            .screens
                            .threads
                            .filtered_picker_files()
                            .len();
                        let unmodified = !event.keystroke.modifiers.modified();
                        match event.keystroke.key.as_str() {
                            "down" if unmodified => {
                                app.projects[i]
                                    .screens
                                    .threads
                                    .file_picker
                                    .move_selection(1, count);
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "up" if unmodified => {
                                app.projects[i]
                                    .screens
                                    .threads
                                    .file_picker
                                    .move_selection(-1, count);
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "enter" | "tab"
                                if unmodified
                                    && confirm_selected_file(app, &r_key, Some(window), cx) =>
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    } else if is_primary_enter(event) {
                        if app.projects[i].screens.threads.editing_queue.is_some() {
                            return;
                        }
                        if active {
                            queue_reply(app, &r_key, true, Some(window), cx);
                        } else if !budget_blocked {
                            send_reply(app, &r_key, Some(window), cx);
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .when_some(queue_panel, |el, panel| el.child(panel))
                .when_some(file_picker, |el, pop| el.child(pop))
                .child(composer_card),
        )
        .into_any_element()
}

#[inline(never)]
fn render_reply_perm_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let active = thread.status.is_active();
    let current_mode = thread.permission_mode;
    let current_override = thread.model_override.clone();
    let tid_perm = thread.id.clone();
    let app_for_perm = cx.entity().clone();
    let root_for_perm = app.projects[index].root.clone();

    Button::new("thread-reply-perm")
        .ghost()
        .xsmall()
        .icon(theme::icon::POLICY)
        .label(
            locale
                .text(&format!("threads.permission.{}", current_mode.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .disabled(active)
        .dropdown_menu(move |mut menu, _, _| {
            for pm in PermissionMode::ALL {
                let h = app_for_perm.clone();
                let r = root_for_perm.clone();
                let tid = tid_perm.clone();
                let ov = current_override.clone();
                let label = locale
                    .text(&format!("threads.permission.{}", pm.key()))
                    .to_owned();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(current_mode == pm)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    if let Some(sup) = &app.projects[i].threads {
                                        sup.send(ThreadCommand::UpdateControls {
                                            thread_id: tid.clone(),
                                            model_override: ov.clone(),
                                            permission_mode: pm,
                                        });
                                        app.schedule_poll_if_needed(cx);
                                    } else {
                                        app.toasts.push(
                                            app.locale.text("threads.unavailable"),
                                            Tone::Danger,
                                        );
                                    }
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

#[inline(never)]
fn render_reply_workflow_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let active = thread.status.is_active();
    let flows: Vec<(String, String)> = app.projects[index]
        .screens
        .threads
        .cached_flows
        .as_ref()
        .map(|(list, _)| {
            list.iter()
                .map(|f| (f.id.clone(), f.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let linked_task = thread.task_id.as_deref().and_then(|tid| {
        app.projects[index]
            .screens
            .threads
            .cached_tasks
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|t| t.id == tid)
            .cloned()
    });
    let linked_done = linked_task.as_ref().is_some_and(|t| !runs::startable(t));
    let has_runner = app.projects[index].runner.is_some();
    let run_busy = app.projects[index].run_in_progress();
    let workflow_blocked_tip: Option<String> = if !has_runner {
        Some(locale.text("runs.start.unavailable").to_owned())
    } else if active {
        Some(locale.text("threads.workflow.thread_busy").to_owned())
    } else if run_busy {
        Some(locale.text("runs.start.busy").to_owned())
    } else if linked_done {
        Some(locale.text("runs.task.done").to_owned())
    } else if flows.is_empty() {
        Some(locale.text("runs.start.no_flows").to_owned())
    } else {
        None
    };
    let workflow_menu_header = match &linked_task {
        Some(task) => locale.format("threads.workflow.using_task", &[("title", &task.title)]),
        None => locale.text("threads.workflow.will_create_task").to_owned(),
    };
    let app_for_wf = cx.entity().clone();
    let root_for_wf = app.projects[index].root.clone();
    let tid_wf = thread.id.clone();
    let mut wf_btn = Button::new("thread-reply-workflow")
        .ghost()
        .xsmall()
        .icon(theme::icon::WORKFLOW)
        .label(locale.text("threads.workflow.run_in_thread").to_owned())
        .dropdown_caret(true)
        .disabled(workflow_blocked_tip.is_some());
    if let Some(tip) = workflow_blocked_tip {
        wf_btn = wf_btn.tooltip(tip);
    }
    wf_btn
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.label(workflow_menu_header.clone());
            for (fid, name) in &flows {
                let h = app_for_wf.clone();
                let r = root_for_wf.clone();
                let tid = tid_wf.clone();
                let flow_id = fid.clone();
                menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                    move |_, window, cx| {
                        h.update(cx, |app, cx| {
                            launch_workflow_in_thread(app, &r, &tid, &flow_id, Some(window), cx);
                        });
                    },
                ));
            }
            menu
        })
        .into_any_element()
}

/// The reply dock's "Follow workflow" menu. Hidden while a guide is active.
#[inline(never)]
fn render_reply_guide_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if thread
        .guide
        .as_ref()
        .is_some_and(|g| guide_is_active(g.status))
    {
        return None;
    }
    let locale = app.locale;
    let flows = app.projects[index]
        .screens
        .threads
        .cached_guided
        .clone()
        .unwrap_or_default();
    let tip = if thread.status.is_active() {
        Some(locale.text("threads.guide.busy").to_owned())
    } else if flows.is_empty() {
        Some(locale.text("threads.guide.no_flows").to_owned())
    } else if app.projects[index].threads.is_none() {
        Some(locale.text("threads.unavailable").to_owned())
    } else {
        None
    };
    let app_for_guide = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let mut button = Button::new("thread-reply-guide")
        .debug_selector(|| "thread-reply-guide".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::CHECK_CIRCLE)
        .label(locale.text("threads.guide.follow").to_owned())
        .dropdown_caret(true)
        .disabled(tip.is_some());
    if let Some(tip) = tip {
        button = button.tooltip(tip);
    }
    Some(
        button
            .dropdown_menu(move |mut menu, _, _| {
                for (flow_id, name) in &flows {
                    let h = app_for_guide.clone();
                    let r = root.clone();
                    let id = flow_id.clone();
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                        move |_, window, cx| {
                            h.update(cx, |app, cx| {
                                start_guide_in_thread(app, &r, &id, Some(window), cx);
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element(),
    )
}

#[inline(never)]
fn render_reply_action_buttons(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let active = thread.status.is_active();
    let budget_blocked = thread.status == ThreadStatus::BudgetExceeded;
    let draft_empty = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .trim()
        .is_empty();
    let has_sup = app.projects[index].threads.is_some();
    let send_disabled = active || budget_blocked || draft_empty || !has_sup;
    let queue_full = thread.queued_messages.len() >= MAX_QUEUED_MESSAGES;
    let has_queued = !thread.queued_messages.is_empty();
    let queue_disabled = draft_empty || queue_full || !has_sup;
    let full_tip = queue_full.then(|| {
        let max_str = MAX_QUEUED_MESSAGES.to_string();
        locale.format("threads.queue.full_tip", &[("max", max_str.as_str())])
    });

    if active {
        let r_queue = root.clone();
        let tid_stop = thread.id.clone();
        let mut queue_btn = Button::new("thread-queue-reply")
            .primary()
            .small()
            .icon(theme::icon::ARROW_UP)
            .label(locale.text("threads.queue.add").to_owned())
            .disabled(queue_disabled)
            .on_click(cx.listener(move |app, _, window, cx| {
                queue_reply(app, &r_queue, true, Some(window), cx);
            }));
        if let Some(tip) = full_tip {
            queue_btn = queue_btn.tooltip(tip);
        }
        let stop_btn = Button::new("thread-stop")
            .danger()
            .small()
            .label(locale.text("threads.stop").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&root)
                    && let Some(sup) = &app.projects[i].threads
                {
                    sup.send(ThreadCommand::Stop {
                        thread_id: tid_stop.clone(),
                    });
                    app.schedule_poll_if_needed(cx);
                    cx.notify();
                }
            }));
        return h_flex()
            .items_center()
            .gap(px(8.0))
            .child(queue_btn)
            .child(stop_btn)
            .into_any_element();
    }

    let r_send = root.clone();
    let send_btn = Button::new("thread-send-reply")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .label(locale.text("threads.send").to_owned())
        .disabled(send_disabled)
        .on_click(cx.listener(move |app, _, window, cx| {
            send_reply(app, &r_send, Some(window), cx);
        }));

    if !has_queued {
        return send_btn.into_any_element();
    }

    let mut queue_btn = Button::new("thread-queue-reply")
        .ghost()
        .small()
        .icon(theme::icon::PLUS)
        .label(locale.text("threads.queue.add").to_owned())
        .disabled(queue_disabled)
        .on_click(cx.listener(move |app, _, window, cx| {
            queue_reply(app, &root, false, Some(window), cx);
        }));
    if let Some(tip) = full_tip {
        queue_btn = queue_btn.tooltip(tip);
    }
    h_flex()
        .items_center()
        .gap(px(6.0))
        .child(queue_btn)
        .child(send_btn)
        .into_any_element()
}

#[inline(never)]
fn render_reply_composer_card(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let reply_input = app.projects[index]
        .screens
        .threads
        .reply_input
        .as_ref()
        .map(|(e, _)| e.clone());
    let draft_len = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .chars()
        .count();
    let has_sup = app.projects[index].threads.is_some();
    let attach_btn = render_attach_button(
        app,
        index,
        "thread-reply-attach",
        thread.archived || !has_sup,
        cx,
    );
    let attachments_bar = render_composer_attachments(app, index, cx);
    let char_hint = render_char_limit_hint(draft_len, locale, cx);
    let perm_selector = render_reply_perm_selector(app, index, thread, cx);
    let skills_selector = render_reply_skills_selector(app, index, thread, cx);
    let workflow_selector = render_reply_workflow_selector(app, index, thread, cx);
    let guide_selector = render_reply_guide_selector(app, index, thread, cx);
    let action_btn = render_reply_action_buttons(app, index, thread, cx);

    theme::composer_card(cx)
        .overflow_hidden()
        .when_some(attachments_bar, |card, bar| card.child(bar))
        .child(
            div()
                .w_full()
                .px(px(12.0))
                .pt(px(8.0))
                .pb(px(2.0))
                .when_some(reply_input, |el, input| {
                    el.child(
                        Textarea::new(&input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(64.0)),
                    )
                }),
        )
        .child(
            h_flex()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.0))
                        .min_w_0()
                        .child(attach_btn)
                        .child(perm_selector)
                        .children(skills_selector)
                        .child(workflow_selector)
                        .children(guide_selector),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when_some(char_hint, |row, hint| row.child(hint))
                        .child(Kbd::label(primary_enter_label()))
                        .child(action_btn),
                ),
        )
        .into_any_element()
}

fn queued_preview(text: &str) -> String {
    const MAX_PREVIEW_CHARS: usize = 200;
    let collapsed = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[inline(never)]
fn render_queued_panel_header(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let active = thread.status.is_active();
    let budget_blocked = thread.status == ThreadStatus::BudgetExceeded;
    let has_sup = app.projects[index].threads.is_some();

    let count_str = thread.queued_messages.len().to_string();
    let header_title = locale.format("threads.queue.title", &[("count", count_str.as_str())]);
    let status_hint = if active {
        locale.text("threads.queue.auto_hint")
    } else if budget_blocked {
        locale.text("threads.queue.paused_budget")
    } else {
        locale.text("threads.queue.paused_hint")
    };
    let status_el = if budget_blocked {
        theme::badge(Tone::Warning, status_hint.to_owned(), cx).into_any_element()
    } else {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(status_hint.to_owned())
            .into_any_element()
    };

    let r_clear = root.clone();
    let tid_clear = thread.id.clone();
    let clear_btn = Button::new("thread-queue-clear")
        .ghost()
        .xsmall()
        .label(locale.text("threads.queue.clear").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, window, cx| {
            if let Some(i) = app.entry_index(&r_clear)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::ClearQueue {
                    thread_id: tid_clear.clone(),
                });
                let was_editing = app.projects[i]
                    .screens
                    .threads
                    .editing_queue
                    .take()
                    .is_some();
                app.projects[i].screens.threads.queue_edit_draft.clear();
                app.projects[i].screens.threads.queue_edit_input = None;
                if was_editing {
                    let focus = app.focus_handle();
                    window.focus(&focus, cx);
                }
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        }));

    let tid_next = thread.id.clone();
    let send_next_btn = (!active).then(|| {
        Button::new("thread-queue-send-next")
            .primary()
            .xsmall()
            .icon(theme::icon::PLAY)
            .label(locale.text("threads.queue.send_next").to_owned())
            .disabled(budget_blocked || !has_sup)
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&root)
                    && let Some(sup) = &app.projects[i].threads
                {
                    sup.send(ThreadCommand::SendNextQueued {
                        thread_id: tid_next.clone(),
                    });
                    app.schedule_poll_if_needed(cx);
                    cx.notify();
                }
            }))
    });

    h_flex()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(header_title),
                )
                .child(status_el),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(clear_btn)
                .when_some(send_next_btn, |el, btn| el.child(btn)),
        )
        .into_any_element()
}

#[inline(never)]
fn render_queued_item_edit_row(
    app: &SaioApp,
    index: usize,
    idx: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let has_sup = app.projects[index].threads.is_some();
    let queue_edit_input = app.projects[index]
        .screens
        .threads
        .queue_edit_input
        .as_ref()
        .map(|(e, _)| e.clone());
    let edit_draft_empty = app.projects[index]
        .screens
        .threads
        .queue_edit_draft
        .trim()
        .is_empty();
    let r_cancel = root.clone();

    let cancel_btn = Button::new(("thread-queue-edit-cancel", idx))
        .ghost()
        .xsmall()
        .label(locale.text("common.cancel").to_owned())
        .on_click(cx.listener(move |app, _, window, cx| {
            if let Some(i) = app.entry_index(&r_cancel) {
                app.projects[i].screens.threads.editing_queue = None;
                app.projects[i].screens.threads.queue_edit_draft.clear();
                app.projects[i].screens.threads.queue_edit_input = None;
                let focus = app.focus_handle();
                window.focus(&focus, cx);
                cx.notify();
            }
        }));
    let r_save_submit = root.clone();
    let r_save_key = root.clone();
    let save_btn = Button::new(("thread-queue-edit-save", idx))
        .primary()
        .xsmall()
        .label(locale.text("common.save").to_owned())
        .disabled(edit_draft_empty || !has_sup)
        .on_click(cx.listener(move |app, _, window, cx| {
            commit_queue_edit(app, &root, window, cx);
        }));

    v_flex()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .gap(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
            commit_queue_edit(app, &r_save_submit, window, cx);
            cx.stop_propagation();
        }))
        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            if is_primary_enter(event) {
                commit_queue_edit(app, &r_save_key, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .border_1()
                .border_color(s.border)
                .bg(s.canvas)
                .px(px(8.0))
                .py(px(4.0))
                .when_some(queue_edit_input, |el, input| {
                    el.child(
                        Textarea::new(&input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(64.0)),
                    )
                }),
        )
        .child(
            h_flex()
                .w_full()
                .justify_end()
                .gap(px(6.0))
                .child(cancel_btn)
                .child(save_btn),
        )
        .into_any_element()
}

#[inline(never)]
fn render_queued_item_row(
    app: &SaioApp,
    index: usize,
    thread_id: &str,
    idx: usize,
    qm: &QueuedMessage,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let has_sup = app.projects[index].threads.is_some();

    let r_edit = root.clone();
    let tid_edit = thread_id.to_owned();
    let mid_edit = qm.id.clone();
    let text_edit = qm.text.clone();
    let edit_btn = Button::new(("thread-queue-edit", idx))
        .ghost()
        .xsmall()
        .label(locale.text("common.edit").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_edit) {
                app.projects[i].screens.threads.editing_queue =
                    Some((tid_edit.clone(), mid_edit.clone()));
                app.projects[i].screens.threads.queue_edit_draft = text_edit.clone();
                app.projects[i].screens.threads.queue_edit_input = None;
                cx.notify();
            }
        }));

    let tid_remove = thread_id.to_owned();
    let mid_remove = qm.id.clone();
    let remove_btn = Button::new(("thread-queue-remove", idx))
        .ghost()
        .xsmall()
        .icon(theme::icon::CLOSE)
        .tooltip(locale.text("common.remove").to_owned())
        .disabled(!has_sup)
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root)
                && let Some(sup) = &app.projects[i].threads
            {
                sup.send(ThreadCommand::RemoveQueuedMessage {
                    thread_id: tid_remove.clone(),
                    message_id: mid_remove.clone(),
                });
                app.schedule_poll_if_needed(cx);
                cx.notify();
            }
        }));

    h_flex()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .gap(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .items_center()
        .child(theme::chip(format!("{}", idx + 1), cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .text_sm()
                        .text_color(s.text)
                        .child(queued_preview(&qm.text)),
                )
                .when(!qm.attachments.is_empty(), |col| {
                    col.child(h_flex().flex_wrap().gap(px(4.0)).children(
                        qm.attachments.iter().map(|path| {
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(s.elevated)
                                .border_1()
                                .border_color(s.border)
                                .child(Icon::new(theme::icon::FILE).xsmall().text_color(s.muted))
                                .child(
                                    div()
                                        .max_w(px(300.0))
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(s.muted)
                                        .truncate()
                                        .child(path.clone()),
                                )
                        }),
                    ))
                }),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .child(edit_btn)
                .child(remove_btn),
        )
        .into_any_element()
}

#[inline(never)]
fn render_queued_messages_panel(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let editing_id = app.projects[index]
        .screens
        .threads
        .editing_queue
        .as_ref()
        .filter(|(tid, _)| tid == &thread.id)
        .map(|(_, mid)| mid.clone());

    let header = render_queued_panel_header(app, index, thread, cx);
    let mut rows = Vec::with_capacity(thread.queued_messages.len());
    for (idx, qm) in thread.queued_messages.iter().enumerate() {
        let row = if editing_id.as_deref() == Some(qm.id.as_str()) {
            render_queued_item_edit_row(app, index, idx, cx)
        } else {
            render_queued_item_row(app, index, &thread.id, idx, qm, cx)
        };
        rows.push(row);
    }

    v_flex()
        .w_full()
        .mb(px(10.0))
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(s.border)
        .bg(s.surface)
        .overflow_hidden()
        .child(header)
        .child(
            div()
                .id("thread-queue-list")
                .w_full()
                .max_h(px(220.0))
                .overflow_y_scrollbar()
                .child(v_flex().w_full().children(rows)),
        )
        .into_any_element()
}

// ---- Collapsible Thread Inspector ------------------------------------------

fn render_thread_inspector(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let changes_open = app.projects[index].screens.threads.changes.open;
    let tab_bar = TabBar::new("thread-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(usize::from(changes_open))
        .children([
            UiTab::new().label(locale.text("threads.changes.overview").to_owned()),
            UiTab::new().label(locale.text("threads.changes.title").to_owned()),
        ])
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(index) = app.entry_index(&root) {
                changes::select_tab(app, index, *selected == 1, cx);
            }
        }));
    let body = if changes_open {
        changes::render(app, index, thread, items, window, cx)
    } else {
        let profile = app.projects[index]
            .screens
            .threads
            .cached_agents
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|a| a.id == thread.profile_id)
            .cloned();
        let policy = app.projects[index].screens.threads.cached_policy.clone();
        let linked_task = thread.task_id.as_deref().and_then(|tid| {
            app.projects[index]
                .screens
                .threads
                .cached_tasks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|t| t.id == tid)
                .cloned()
        });
        let all_skills = app.skills().unwrap_or_default();
        let skill_budget = app.skill_budget();
        render_thread_overview(
            thread,
            profile.as_ref(),
            policy.as_ref(),
            linked_task.as_ref(),
            &all_skills,
            &skill_budget,
            &app.projects[index].root,
            locale,
            cx,
        )
    };
    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .child(
            div()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .child(tab_bar),
        )
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}

fn render_new_skills_selector(
    app: &SaioApp,
    index: usize,
    profile: &AgentProfile,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let all_skills = app.skills().unwrap_or_default();
    let enabled_skills: Vec<Skill> = all_skills.into_iter().filter(|sk| sk.enabled).collect();
    let budget = app.skill_budget();
    let overrides = app.projects[index]
        .screens
        .threads
        .draft_skill_overrides
        .clone();
    let resolved = crate::skills::resolve_skills(&enabled_skills, profile, Some(&overrides));
    let label = if resolved.items.is_empty() {
        locale.text("threads.skills.button_empty").to_owned()
    } else {
        locale.format(
            "threads.skills.button_count",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let tone = crate::skills::budget_tone(resolved.total_tokens, &budget);
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let profile_clone = profile.clone();

    Button::new("thread-composer-skills")
        .debug_selector(|| "thread-composer-skills".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::SKILLS)
        .label(label)
        .when(matches!(tone, Tone::Warning | Tone::Danger), |b| {
            b.text_color(theme::tone_colors(tone, cx).fg)
        })
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if enabled_skills.is_empty() {
                menu = menu.label(locale.text("threads.skills.none_available").to_owned());
            } else {
                for sk in &enabled_skills {
                    let inherited =
                        crate::skills::profile_skill_source(sk, &profile_clone).is_some();
                    let active_now = resolved.items.iter().any(|r| r.id == sk.id);
                    let stats = crate::skills::stats_for_skill(sk);
                    let item_label = format!(
                        "{} ({} tok)",
                        sk.name,
                        crate::skills::format_tokens(stats.total_tokens)
                    );
                    let h = app_handle.clone();
                    let r = root.clone();
                    let sid = sk.id.clone();
                    menu = menu.item(PopupMenuItem::new(item_label).checked(active_now).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .draft_skill_overrides
                                        .set_active(&sid, inherited, !active_now);
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
                if !overrides.is_empty() {
                    let h = app_handle.clone();
                    let r = root.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(locale.text("threads.skills.reset").to_owned())
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .threads
                                            .draft_skill_overrides
                                            .clear();
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
            }
            let h = app_handle.clone();
            menu.separator().item(
                PopupMenuItem::new(locale.text("agents.skills_manage").to_owned()).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| app.open_skills(cx));
                    },
                ),
            )
        })
        .into_any_element()
}

fn render_reply_skills_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let profile = app.projects[index]
        .screens
        .threads
        .cached_agents
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .find(|a| a.id == thread.profile_id)?
        .clone();
    let locale = app.locale;
    let active = thread.status.is_active();
    let all_skills = app.skills().unwrap_or_default();
    let enabled_skills: Vec<Skill> = all_skills.into_iter().filter(|sk| sk.enabled).collect();
    let budget = app.skill_budget();
    let resolved =
        crate::skills::resolve_skills(&enabled_skills, &profile, Some(&thread.skill_overrides));
    let label = if resolved.items.is_empty() {
        locale.text("threads.skills.button_empty").to_owned()
    } else {
        locale.format(
            "threads.skills.button_count",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let tone = crate::skills::budget_tone(resolved.total_tokens, &budget);
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let tid = thread.id.clone();
    let current_overrides = thread.skill_overrides.clone();

    Some(
        Button::new("thread-reply-skills")
            .debug_selector(|| "thread-reply-skills".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::SKILLS)
            .label(label)
            .when(matches!(tone, Tone::Warning | Tone::Danger), |b| {
                b.text_color(theme::tone_colors(tone, cx).fg)
            })
            .dropdown_caret(true)
            .disabled(active)
            .dropdown_menu(move |mut menu, _, _| {
                if enabled_skills.is_empty() {
                    menu = menu.label(locale.text("threads.skills.none_available").to_owned());
                } else {
                    for sk in &enabled_skills {
                        let inherited = crate::skills::profile_skill_source(sk, &profile).is_some();
                        let active_now = resolved.items.iter().any(|r| r.id == sk.id);
                        let stats = crate::skills::stats_for_skill(sk);
                        let item_label = format!(
                            "{} ({} tok)",
                            sk.name,
                            crate::skills::format_tokens(stats.total_tokens)
                        );
                        let h = app_handle.clone();
                        let r = root.clone();
                        let tid_item = tid.clone();
                        let sid = sk.id.clone();
                        let mut next_ov = current_overrides.clone();
                        next_ov.set_active(&sid, inherited, !active_now);
                        menu =
                            menu.item(PopupMenuItem::new(item_label).checked(active_now).on_click(
                                move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            if let Some(sup) = &app.projects[i].threads {
                                                sup.send(ThreadCommand::UpdateSkills {
                                                    thread_id: tid_item.clone(),
                                                    overrides: next_ov.clone(),
                                                });
                                                app.schedule_poll_if_needed(cx);
                                            }
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    if !current_overrides.is_empty() {
                        let h = app_handle.clone();
                        let r = root.clone();
                        let tid_reset = tid.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(locale.text("threads.skills.reset").to_owned())
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::UpdateSkills {
                                                thread_id: tid_reset.clone(),
                                                overrides: ThreadSkillOverrides::default(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                }
                let h = app_handle.clone();
                menu.separator().item(
                    PopupMenuItem::new(locale.text("agents.skills_manage").to_owned()).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| app.open_skills(cx));
                        },
                    ),
                )
            })
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_thread_overview(
    thread: &Thread,
    profile: Option<&AgentProfile>,
    policy: Option<&ToolPolicy>,
    linked_task: Option<&Task>,
    all_skills: &[Skill],
    skill_budget: &SkillBudgetConfig,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let cost_display = match thread.usage.cost_usd {
        Some(usd) => format!(
            "{} / {}",
            runs::format_money(usd),
            runs::format_money(thread.budget.max_cost_usd)
        ),
        None => locale.text("threads.usage.cost_unavailable").to_owned(),
    };
    let cost_pct = thread
        .usage
        .cost_usd
        .map_or(0.0, |c| ratio_pct(c, thread.budget.max_cost_usd));
    let turns_pct = ratio_pct(
        f64::from(thread.usage.turns),
        f64::from(thread.budget.max_turns),
    );
    let tokens_pct = ratio_pct(
        thread.usage.total_tokens as f64,
        thread.budget.max_total_tokens as f64,
    );
    let max_secs = u64::from(thread.budget.max_runtime_minutes).saturating_mul(60);
    let time_pct = ratio_pct(thread.usage.runtime_seconds as f64, max_secs as f64);

    let r_ext = root.to_path_buf();
    let tid = thread.id.clone();
    let extend_dim = thread
        .budget
        .exhausted
        .or_else(|| thread.budget.hard_exceeded(&thread.usage))
        .unwrap_or(BudgetDimension::Turns);
    let delta = default_extend_delta(extend_dim);
    let resolved_skills = profile
        .map(|p| crate::skills::resolve_skills(all_skills, p, Some(&thread.skill_overrides)));
    let skills_card = resolved_skills.map(|resolved| {
        let target = skill_budget.target_tokens_per_agent.max(1);
        let denom = (target.max(resolved.total_tokens) as f32).max(1.0);
        let segs: Vec<(f32, Hsla)> = resolved
            .items
            .iter()
            .enumerate()
            .map(|(i, sk)| {
                (
                    sk.estimated_tokens as f32 / denom,
                    theme::segment_color(i, cx),
                )
            })
            .collect();
        let tone = crate::skills::budget_tone(resolved.total_tokens, skill_budget);
        v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(locale.text("threads.inspector.skills").to_owned()),
                    )
                    .child(theme::badge(
                        tone,
                        format!(
                            "{} tok",
                            crate::skills::format_tokens(resolved.total_tokens)
                        ),
                        cx,
                    )),
            )
            .child(theme::token_bar(
                &segs,
                6.0,
                resolved.total_tokens > target,
                cx,
            ))
            .when(resolved.items.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("agents.skills_none_active").to_owned()),
                )
            })
            .children(resolved.items.iter().enumerate().map(|(i, sk)| {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme::segment_color(i, cx))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(s.text)
                                    .truncate()
                                    .child(sk.name.clone()),
                            ),
                    )
                    .child(div().text_xs().text_color(s.muted).child(format!(
                        "{} · {} tok",
                        locale.text(&format!("skills.source.{}", sk.source.key())),
                        crate::skills::format_tokens(sk.estimated_tokens)
                    )))
            }))
    });

    v_flex()
        .size_full()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .overflow_y_scrollbar()
        .p(px(16.0))
        .gap(px(16.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.muted)
                .child(locale.text("threads.inspector.title").to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(8.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(meta_row(
                    locale.text("threads.composer.agent"),
                    &thread.profile_name,
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.provider"),
                    &thread.provider_id,
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.model"),
                    thread.effective_model(),
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.permission"),
                    locale.text(&format!(
                        "threads.permission.{}",
                        thread.permission_mode.key()
                    )),
                    cx,
                ))
                .when_some(profile, |col, prof| {
                    let capabilities = format_profile_capabilities(prof, policy, locale);
                    col.child(meta_row(
                        locale.text("threads.inspector.capabilities"),
                        &capabilities,
                        cx,
                    ))
                })
                .child(meta_row(
                    locale.text("threads.inspector.location"),
                    locale.text(&format!("threads.location.{}", thread.location.key())),
                    cx,
                ))
                .when_some(thread.worktree_branch.as_deref(), |col, branch| {
                    let base = thread.base_commit.as_deref().unwrap_or_default();
                    col.child(meta_row(
                        locale.text("threads.inspector.branch"),
                        branch,
                        cx,
                    ))
                    .child(meta_row(
                        locale.text("threads.inspector.base"),
                        base.get(..7).unwrap_or(base),
                        cx,
                    ))
                    .child(meta_row(
                        locale.text("threads.inspector.worktree_folder"),
                        &format!(".saio/worktrees/{0}/{0}", thread.id),
                        cx,
                    ))
                }),
        )
        .when_some(skills_card, |col, card| col.child(card))
        .when_some(thread.guide.as_ref(), |col, guide| {
            let g_tone = match guide.status {
                GuideStatus::Running => Tone::Info,
                GuideStatus::Waiting | GuideStatus::Paused => Tone::Warning,
                GuideStatus::Done => Tone::Success,
                GuideStatus::Cancelled => Tone::Neutral,
            };
            let g_key = match guide.status {
                GuideStatus::Running => "running",
                GuideStatus::Waiting => "waiting",
                GuideStatus::Paused => "paused",
                GuideStatus::Done => "done",
                GuideStatus::Cancelled => "cancelled",
            };
            let mut stage_rows = v_flex().w_full().gap(px(5.0));
            for (si, st) in guide.stages.iter().enumerate() {
                let done = guide.status == GuideStatus::Done || si < guide.current;
                let is_current = guide.status != GuideStatus::Done && si == guide.current;
                let dot_tone = if done {
                    Tone::Success
                } else if is_current {
                    g_tone
                } else {
                    Tone::Neutral
                };
                let label_color = if is_current {
                    s.text
                } else if done {
                    s.secondary
                } else {
                    s.muted
                };
                stage_rows = stage_rows.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.0))
                                .child(theme::status_dot(dot_tone, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                        .text_color(label_color)
                                        .truncate()
                                        .child(format!("{}. {}", si + 1, st.title)),
                                ),
                        )
                        .when(st.gate, |row| {
                            row.child(theme::chip(
                                locale.text("threads.inspector.guide_gate").to_owned(),
                                cx,
                            ))
                        }),
                );
            }
            col.child(
                v_flex()
                    .debug_selector(|| "inspector-guide-card".into())
                    .w_full()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(locale.text("threads.inspector.guide").to_owned()),
                            )
                            .child(theme::tone_chip(
                                g_tone,
                                locale
                                    .text(&format!("threads.guide.status.{g_key}"))
                                    .to_owned(),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.secondary)
                            .truncate()
                            .child(guide.flow_name.clone()),
                    )
                    .child(stage_rows),
            )
        })
        .when_some(linked_task, |col, task| {
            let r_task = root.to_path_buf();
            let tid = task.id.clone();
            let status_tone = match task.status {
                TaskStatus::Open => Tone::Neutral,
                TaskStatus::InProgress => Tone::Info,
                TaskStatus::Blocked => Tone::Danger,
                TaskStatus::Done => Tone::Success,
            };
            let status_label = locale
                .text(&format!("tasks.status.{}", task.status.key()))
                .to_owned();
            let priority_label = locale
                .text(&format!("tasks.priority.{}", task.priority.key()))
                .to_owned();
            col.child(
                v_flex()
                    .w_full()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(locale.text("threads.linked_task").to_owned()),
                            )
                            .child(
                                Button::new("inspector-open-linked-task")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("threads.linked_task.open").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_task(r_task.clone(), tid.clone(), cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(task.title.clone()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(theme::badge(status_tone, status_label, cx))
                            .child(theme::chip(priority_label, cx)),
                    ),
            )
        })
        .child(
            v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(locale.text("threads.inspector.budget").to_owned()),
                        )
                        .when(!thread.archived, |row| {
                            row.child(
                                Button::new("inspector-extend-budget")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("threads.budget.extend").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_ext)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::ExtendBudget {
                                                thread_id: tid.clone(),
                                                dimension: extend_dim,
                                                delta,
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                )
                .child(budget_meter(
                    "cost",
                    locale.text("threads.budget.dim.cost"),
                    &cost_display,
                    cost_pct,
                    cx,
                ))
                .child(budget_meter(
                    "turns",
                    locale.text("threads.budget.dim.turns"),
                    &format!("{} / {}", thread.usage.turns, thread.budget.max_turns),
                    turns_pct,
                    cx,
                ))
                .child(budget_meter(
                    "tokens",
                    locale.text("threads.budget.dim.tokens"),
                    &format!(
                        "{} / {}",
                        thread.usage.total_tokens, thread.budget.max_total_tokens
                    ),
                    tokens_pct,
                    cx,
                ))
                .child(budget_meter(
                    "runtime",
                    locale.text("threads.budget.dim.runtime"),
                    &format!(
                        "{}s / {}m",
                        thread.usage.runtime_seconds, thread.budget.max_runtime_minutes
                    ),
                    time_pct,
                    cx,
                )),
        )
        .into_any_element()
}

fn meta_row(label: &str, value: &str, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.text)
                .truncate()
                .child(value.to_owned()),
        )
        .into_any_element()
}

fn budget_meter(id: &'static str, label: &str, value: &str, pct: f32, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(label.to_owned()),
                )
                .child(div().text_xs().text_color(s.muted).child(value.to_owned())),
        )
        .child(Progress::new(SharedString::from(format!("thread-budget-{id}"))).value(pct))
        .into_any_element()
}

fn ratio_pct(used: f64, limit: f64) -> f32 {
    if limit <= 0.0 || !used.is_finite() {
        return 0.0;
    }
    ((used / limit) * 100.0).clamp(0.0, 100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn prompt_splits_first_non_empty_line_as_title_and_rest_as_description() {
        assert_eq!(parse_prompt("   \n  "), None);
        assert_eq!(
            parse_prompt("Add dark mode"),
            Some(("Add dark mode".into(), String::new()))
        );
        assert_eq!(
            parse_prompt("\n  Fix login retry \n\nKeep backoff capped at 30s.\nAdd unit test.  "),
            Some((
                "Fix login retry".into(),
                "Keep backoff capped at 30s.\nAdd unit test.".into()
            ))
        );
    }

    #[test]
    fn format_task_prompt_includes_title_description_and_criteria_across_locales() {
        let task = Task {
            id: "t-1".into(),
            title: "Ship Phase 4".into(),
            description: "Embed live run cards inside threads.".into(),
            acceptance_criteria: vec!["Approvals sync with Runs".into(), "Questions sync".into()],
            priority: Priority::High,
            status: TaskStatus::Open,
            labels: vec!["harness".into()],
            created_at: "2026-12-07T08:00:00Z".into(),
            updated_at: "2026-12-07T08:00:00Z".into(),
        };
        for locale in Locale::ALL {
            let formatted = format_task_prompt(&task, locale);
            assert!(formatted.starts_with("Ship Phase 4\n\nEmbed live run cards inside threads."));
            assert!(formatted.contains(locale.text("tasks.form.criteria")));
            assert!(formatted.contains("- Approvals sync with Runs"));
            assert!(formatted.contains("- Questions sync"));
        }

        let minimal = Task {
            description: "   ".into(),
            acceptance_criteria: vec![],
            ..task
        };
        assert_eq!(
            format_task_prompt(&minimal, Locale::English),
            "Ship Phase 4"
        );
    }

    #[test]
    fn format_profile_capabilities_lists_active_permissions_and_enabled_tools() {
        let mut perms = AgentPermissions::read_only();
        perms.filesystem.write = true;
        let profile = AgentProfile {
            id: "ag-1".into(),
            name: "Builder".into(),
            description: String::new(),
            role: "worker".into(),
            model_policy: ModelPolicy {
                provider: "claude-code".into(),
                model: "sonnet".into(),
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: "worker".into(),
                custom: None,
            },
            permissions: perms,
            limits: AgentLimits::default(),
            output_schema: String::new(),
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            enabled: true,
            version: 1,
            versions: vec![],
            updated_at: "2026-12-07T00:00:00Z".into(),
        };

        // Default Builder: Read + Write, no Shell, no Network, no tools.
        assert_eq!(
            format_profile_capabilities(&profile, None, Locale::English),
            "Read · Write"
        );
        assert!(should_show_shell_disabled_hint(
            Some(&profile),
            PermissionMode::Ask
        ));
        assert!(should_show_shell_disabled_hint(
            Some(&profile),
            PermissionMode::Auto
        ));
        assert!(!should_show_shell_disabled_hint(
            Some(&profile),
            PermissionMode::ReadOnly
        ));
        assert!(!should_show_shell_disabled_hint(None, PermissionMode::Ask));

        // With Shell, Network, and 1 enabled + 1 disabled custom tool.
        let mut full = profile.clone();
        full.permissions.shell_execute = true;
        full.permissions.network = NetworkMode::Unrestricted;
        full.permissions.tools = vec!["t-on".into(), "t-off".into()];
        let policy = ToolPolicy {
            tools: vec![
                Tool {
                    id: "t-on".into(),
                    name: "Test".into(),
                    description: String::new(),
                    command: "cargo test".into(),
                    enabled: true,
                },
                Tool {
                    id: "t-off".into(),
                    name: "Lint".into(),
                    description: String::new(),
                    command: "cargo clippy".into(),
                    enabled: false,
                },
            ],
            ..ToolPolicy::default()
        };
        assert_eq!(
            format_profile_capabilities(&full, Some(&policy), Locale::English),
            "Read · Write · Shell · Network · Tools (1)"
        );
        assert!(!should_show_shell_disabled_hint(
            Some(&full),
            PermissionMode::Auto
        ));

        // Empty permissions fall back to localized "None".
        let mut empty = profile;
        empty.permissions.filesystem.read = false;
        empty.permissions.filesystem.write = false;
        assert_eq!(
            format_profile_capabilities(&empty, Some(&policy), Locale::English),
            Locale::English.text("common.none")
        );
    }

    #[test]
    fn failed_tool_call_defaults_expanded_and_toggles_cleanly() {
        let mut folds = HashMap::new();
        assert!(!tool_call_expanded(&folds, "t-run", ToolItemState::Running));
        assert!(!tool_call_expanded(&folds, "t-ok", ToolItemState::Done));
        assert!(tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));

        // Clicking a default-open failed tool collapses it, and clicking again re-expands it.
        toggle_tool_call_fold(&mut folds, "t-fail", ToolItemState::Failed);
        assert!(!tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));
        toggle_tool_call_fold(&mut folds, "t-fail", ToolItemState::Failed);
        assert!(tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));

        // Clicking a default-collapsed done tool expands it.
        toggle_tool_call_fold(&mut folds, "t-ok", ToolItemState::Done);
        assert!(tool_call_expanded(&folds, "t-ok", ToolItemState::Done));
    }

    #[test]
    fn prune_run_answers_preserves_other_thread_drafts_and_clears_resolved_ones() {
        let q = |run: &str, node: &str, id: u32| {
            (
                run.to_owned(),
                node.to_owned(),
                crate::run::QuestionTarget {
                    instance: 0,
                    round: 1,
                    question: id,
                },
            )
        };
        let a_active = q("run-a", "build", 1);
        let a_resolved = q("run-a", "build", 2);
        let b_other_thread = q("run-b", "plan", 1);

        let mut answers = HashMap::from([
            (a_active.clone(), "keep draft A".into()),
            (a_resolved.clone(), "stale resolved A".into()),
            (b_other_thread.clone(), "draft in thread B".into()),
        ]);

        // Inspecting thread A prunes only resolved questions on run-a; thread B's draft survives.
        let inspected_a = std::collections::HashSet::from(["run-a".to_owned()]);
        run_card::prune_run_answers(&mut answers, &inspected_a, std::slice::from_ref(&a_active));
        assert_eq!(
            answers.get(&a_active).map(String::as_str),
            Some("keep draft A")
        );
        assert!(!answers.contains_key(&a_resolved));
        assert_eq!(
            answers.get(&b_other_thread).map(String::as_str),
            Some("draft in thread B")
        );

        // Switching to a thread with no runs preserves all existing drafts.
        let inspected_empty = std::collections::HashSet::new();
        run_card::prune_run_answers(&mut answers, &inspected_empty, &[]);
        assert_eq!(
            answers.get(&a_active).map(String::as_str),
            Some("keep draft A")
        );
        assert_eq!(
            answers.get(&b_other_thread).map(String::as_str),
            Some("draft in thread B")
        );
    }

    #[test]
    fn cancel_confirm_survives_run_changed_ticks_until_uncancellable() {
        let store = crate::store::tests::memory();
        crate::defaults::seed(&store).unwrap();
        let flow = store.flows().unwrap().into_iter().next().unwrap();
        let task = store
            .create_task(TaskInput {
                title: "Test".into(),
                description: String::new(),
                acceptance_criteria: vec![],
                priority: Priority::Medium,
                labels: vec![],
            })
            .unwrap();
        let make_run = |status: RunStatus| Run {
            id: "run-1".into(),
            task: task.clone(),
            flow: flow.clone(),
            profiles: vec![],
            skills: vec![],
            budget: Budget::default(),
            tool_policy: ToolPolicy::default(),
            status,
            base_commit: String::new(),
            branch: String::new(),
            nodes: vec![],
            rework_loops: vec![],
            rework_notes: vec![],
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
            cause: None,
            created_at: "2026-12-07T00:00:00Z".into(),
            updated_at: "2026-12-07T00:00:00Z".into(),
            finished_at: None,
        };

        let mut state = State::default();
        state
            .cached_runs
            .insert("run-1".into(), (make_run(RunStatus::Running), vec![]));
        state.confirm_cancel_run = Some("run-1".into());

        // Periodic Engine::tick Notice::Changed updates must not dismiss the confirmation.
        state.on_run_changed("run-1");
        assert_eq!(state.confirm_cancel_run.as_deref(), Some("run-1"));
        state.reconcile_cancel_confirm();
        assert_eq!(state.confirm_cancel_run.as_deref(), Some("run-1"));

        // Once the run is no longer cancellable, reconcile clears the confirmation.
        state
            .cached_runs
            .insert("run-1".into(), (make_run(RunStatus::Succeeded), vec![]));
        state.reconcile_cancel_confirm();
        assert_eq!(state.confirm_cancel_run, None);

        // If the confirmed run disappears from the thread, reconcile clears it too.
        state.confirm_cancel_run = Some("run-missing".into());
        state.reconcile_cancel_confirm();
        assert_eq!(state.confirm_cancel_run, None);
    }

    #[test]
    fn queued_preview_collapses_newlines_and_truncates_cleanly() {
        assert_eq!(
            queued_preview("  Line one\n\n   Line two  \nLine three"),
            "Line one Line two Line three"
        );
        let long = "a".repeat(250);
        let preview = queued_preview(&long);
        assert!(preview.ends_with('…'));
        assert_eq!(preview.chars().count(), 201);
    }

    #[test]
    fn queue_edit_reconciles_on_dispatch_and_dismisses_on_escape() {
        let store = crate::store::tests::memory();
        crate::defaults::seed(&store).unwrap();
        let agent = store.agents().unwrap().into_iter().next().unwrap();
        let mut thread = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: Some("Queue UI".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        thread.queued_messages.push(QueuedMessage {
            id: "qm-1".into(),
            text: "Follow-up".into(),
            attachments: Vec::new(),
            created_at: store.now().unwrap(),
        });

        let mut state = State {
            cached_thread: Some((thread.clone(), vec![], 0)),
            ..State::default()
        };
        state.start_queue_edit_for_test(thread.id.clone(), "qm-1", "Edited text");

        // Still present: reconcile preserves the open inline editor.
        state.reconcile_queue_edit();
        assert_eq!(
            state.editing_queue,
            Some((thread.id.clone(), "qm-1".to_owned()))
        );

        // Escape dismisses the inline editor cleanly.
        assert!(state.dismiss_overlay());
        assert_eq!(state.editing_queue, None);
        assert!(state.queue_edit_draft.is_empty());

        // Re-open editor, then simulate background auto-dispatch popping `qm-1`.
        state.start_queue_edit_for_test(thread.id.clone(), "qm-1", "Stale edit");
        thread.queued_messages.clear();
        state.cached_thread = Some((thread, vec![], 0));
        state.reconcile_queue_edit();
        assert_eq!(state.editing_queue, None);
        assert!(state.queue_edit_draft.is_empty());
    }

    #[gpui_kit::test]
    fn guided_launcher_picker_and_stage_cards_render_with_their_buttons(cx: &mut TestAppContext) {
        use crate::project::{Registry, ThemePreference};
        use crate::run::fake::{Scripted, one_agent, seeded};
        use std::sync::Arc;

        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            crate::app::bind_keys(cx);
        });
        let seed = seeded("guide-ui", one_agent);
        let thread = seed
            .ws
            .store
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: Some("Guided".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        let root = seed.dir.0.clone();
        let flow_id = seed.flow.clone();
        let fake = Scripted::shared();
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    Arc::new(move |_| fake.clone()),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            window.focus(&app.read(cx).focus_handle(), cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };

        // The launcher's Guided mode shows the workflow picker for the guided-eligible flows.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let state = &mut app.projects[0].screens.threads;
                state.open_new();
                state.composer_mode = ComposerMode::Guided;
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("thread-composer-guide").is_some());
        app.read_with(visual_cx, |app, _| {
            let guided = app.projects[0].screens.threads.cached_guided.clone();
            assert_eq!(guided.unwrap(), vec![(flow_id.clone(), "Flow".to_owned())]);
        });
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].screens.threads.composer_mode = ComposerMode::Chat;
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("thread-composer-guide").is_none());

        // A stage card shows the buttons its state allows, on the current card only.
        let guide = |status| ThreadGuide {
            flow_id: flow_id.clone(),
            flow_name: "Flow".into(),
            stages: vec![GuideStage {
                node_id: "a".into(),
                title: "A".into(),
                gate: true,
                prompt: String::new(),
            }],
            current: 0,
            status,
            stage_turn: None,
            item_id: Some("ti-guide".into()),
        };
        let card = |thread: &Thread, id: &str, status| ThreadItem {
            id: id.into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::GuideStage {
                index: 0,
                total: 1,
                title: "A".into(),
                gate: true,
                status,
                brief: String::new(),
            },
        };
        let show = |vcx: &mut VisualTestContext, status, id: &str| {
            let mut shown = thread.clone();
            shown.guide = Some(guide(status));
            let item = card(&shown, id, status);
            vcx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.projects[0]
                        .screens
                        .threads
                        .set_thread_for_test(shown, vec![item]);
                    cx.notify();
                })
            });
            draw(vcx);
        };
        let has =
            |vcx: &mut VisualTestContext, name: &'static str| vcx.debug_bounds(name).is_some();
        for locale in Locale::ALL {
            visual_cx.update(|_, cx| {
                app.update(cx, |app, _| app.locale = locale);
            });
            show(visual_cx, GuideStatus::Waiting, "ti-guide");
            assert!(has(visual_cx, "guide-approve"));
            assert!(has(visual_cx, "guide-cancel"));
            assert!(!has(visual_cx, "guide-continue"));
            assert!(
                !has(visual_cx, "thread-reply-guide"),
                "hidden while a guide is active"
            );
            show(visual_cx, GuideStatus::Paused, "ti-guide");
            assert!(has(visual_cx, "guide-continue"));
            assert!(has(visual_cx, "guide-cancel"));
            assert!(!has(visual_cx, "guide-approve"));
            show(visual_cx, GuideStatus::Running, "ti-guide");
            assert!(!has(visual_cx, "guide-approve") && !has(visual_cx, "guide-continue"));
            show(visual_cx, GuideStatus::Waiting, "ti-old");
            assert!(
                !has(visual_cx, "guide-approve"),
                "only the current card acts"
            );
            show(visual_cx, GuideStatus::Done, "ti-guide");
            assert!(!has(visual_cx, "guide-approve") && !has(visual_cx, "guide-cancel"));
            assert!(
                has(visual_cx, "thread-reply-guide"),
                "a finished guide can be followed again"
            );
        }
    }

    #[gpui_kit::test]
    fn markdown_agent_message_gate_brief_and_inspector_guide_render(cx: &mut TestAppContext) {
        use crate::project::{Registry, ThemePreference};
        use crate::run::fake::{Scripted, one_agent, seeded};
        use std::sync::Arc;

        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            crate::app::bind_keys(cx);
        });
        let seed = seeded("threads-md-guide", one_agent);
        let thread = seed
            .ws
            .store
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: Some("Markdown & Guide".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::Ask),
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        let mut shown = thread.clone();
        shown.guide = Some(ThreadGuide {
            flow_id: seed.flow.clone(),
            flow_name: "Guided flow".into(),
            stages: vec![
                GuideStage {
                    node_id: "plan".into(),
                    title: "Plan".into(),
                    gate: false,
                    prompt: "Write a plan.".into(),
                },
                GuideStage {
                    node_id: "approve".into(),
                    title: "Approve".into(),
                    gate: true,
                    prompt: "Check tests and changed files before continuing.".into(),
                },
            ],
            current: 1,
            status: GuideStatus::Waiting,
            stage_turn: None,
            item_id: Some("ti-gate".into()),
        });
        let items = vec![
            ThreadItem {
                id: "ti-md".into(),
                thread_id: shown.id.clone(),
                turn: 1,
                seq: 1,
                created_at: shown.created_at.clone(),
                kind: ThreadItemKind::AgentMessage {
                    text: "## Plan\n\n- Check `guided_stages`\n- **Bold** & *italic* & [Docs](https://example.test)\n\n```rust\nfn ok() {}\n```\n\n| A | B |\n| - | - |\n| 1 | 2 |"
                        .into(),
                    streaming: false,
                },
            },
            ThreadItem {
                id: "ti-reason".into(),
                thread_id: shown.id.clone(),
                turn: 1,
                seq: 2,
                created_at: shown.created_at.clone(),
                kind: ThreadItemKind::Reasoning {
                    summary: "1. First step\n2. Second **step**".into(),
                    streaming: false,
                },
            },
            ThreadItem {
                id: "ti-gate".into(),
                thread_id: shown.id.clone(),
                turn: 1,
                seq: 3,
                created_at: shown.created_at.clone(),
                kind: ThreadItemKind::GuideStage {
                    index: 1,
                    total: 2,
                    title: "Approve".into(),
                    gate: true,
                    status: GuideStatus::Waiting,
                    brief: "Check tests and changed files before continuing.".into(),
                },
            },
            ThreadItem {
                id: "ti-old-gate".into(),
                thread_id: shown.id.clone(),
                turn: 0,
                seq: 0,
                created_at: shown.created_at.clone(),
                kind: ThreadItemKind::GuideStage {
                    index: 1,
                    total: 2,
                    title: "Old approve".into(),
                    gate: true,
                    status: GuideStatus::Done,
                    brief: String::new(),
                },
            },
        ];

        let root = seed.dir.0.clone();
        let fake = Scripted::shared();
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    Arc::new(move |_| fake.clone()),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            window.focus(&app.read(cx).focus_handle(), cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.inspector_open = true;
                app.projects[0]
                    .screens
                    .threads
                    .folds
                    .insert("ti-reason".into(), true);
                app.projects[0]
                    .screens
                    .threads
                    .set_thread_for_test(shown, items);
                cx.notify();
            })
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual_cx.debug_bounds("guide-gate-brief-ti-gate").is_some());
        assert!(
            visual_cx
                .debug_bounds("guide-gate-brief-ti-old-gate")
                .is_none(),
            "historical gate card without its own brief must not inherit the newer guide's brief"
        );
        assert!(visual_cx.debug_bounds("inspector-guide-card").is_some());
    }

    #[gpui_kit::test]
    fn composer_file_picker_chips_and_operator_attachments_render(cx: &mut TestAppContext) {
        use crate::project::{Registry, ThemePreference};
        use crate::run::fake::{Scripted, one_agent, seeded};
        use std::sync::Arc;

        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            crate::app::bind_keys(cx);
        });
        let seed = seeded("threads-file-picker", one_agent);
        let root = seed.dir.0.clone();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();

        let thread = seed
            .ws
            .store
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: Some("File Context UI".into()),
                model_override: None,
                permission_mode: Some(PermissionMode::ReadOnly),
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        let fake = Scripted::shared();
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    root.clone(),
                    Some(seed.ws),
                    Locale::English,
                    Registry::default(),
                    Arc::new(move |_| fake.clone()),
                    crate::run::fake::ready_app_db_at(&root),
                    cx,
                )
            });
            window.focus(&app.read(cx).focus_handle(), cx);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };

        // 1. Launcher composer: Attach button visible, inline @ mention opens picker, pick adds chip.
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("thread-composer-attach").is_some());
        assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
        assert!(visual_cx.debug_bounds("composer-attachments-bar").is_none());

        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].screens.threads.on_files(
                    None,
                    vec!["Cargo.toml".into(), "src/main.rs".into()],
                    false,
                );
                app.projects[0].screens.threads.prompt = "Explain @src/ma".into();
                sync_inline_mention(app, 0, "Explain @src/ma", cx);
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_some());

        // Confirming the selected file via real Enter keystroke inside the focused textarea
        // replaces @query and adds the chip without inserting a newline.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                focus_active_composer(app, 0, window, cx);
            })
        });
        draw(visual_cx);
        visual_cx.simulate_keystrokes("enter");
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
        assert!(visual_cx.debug_bounds("composer-attachments-bar").is_some());
        visual_cx.update(|_, cx| {
            let st = &app.read(cx).projects[0].screens.threads;
            assert_eq!(st.prompt, "Explain src/main.rs ");
            assert_eq!(st.current_attachments(), &["src/main.rs".to_owned()]);
        });

        // Confirming a second inline @ mention via real Tab keystroke inside the focused
        // launcher textarea also attaches the file without inserting a tab character.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let text = "Explain src/main.rs and @Car";
                app.projects[0].screens.threads.prompt = text.into();
                sync_inline_mention(app, 0, text, cx);
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
        visual_cx.simulate_keystrokes("tab");
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
        visual_cx.update(|_, cx| {
            let st = &app.read(cx).projects[0].screens.threads;
            assert_eq!(st.prompt, "Explain src/main.rs and Cargo.toml ");
            assert_eq!(
                st.current_attachments(),
                &["src/main.rs".to_owned(), "Cargo.toml".to_owned()]
            );
        });

        // Manual picker opens and Escape dismisses it cleanly while keeping focus on the composer.
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                open_manual_file_picker(app, &root, cx);
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
        visual_cx.simulate_keystrokes("escape");
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
        visual_cx.update(|window, cx| {
            let prompt_focused = app.read(cx).projects[0]
                .screens
                .threads
                .prompt_input
                .as_ref()
                .is_some_and(|(inp, _)| inp.read(cx).focus_handle(cx).is_focused(window));
            assert!(
                prompt_focused,
                "Escape dismissing the file picker must return focus to the composer textarea"
            );
        });

        // Real Ctrl+Enter (Cmd+Enter on macOS) submits the focused composer.
        let primary_enter = if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        };
        visual_cx.simulate_keystrokes(primary_enter);
        draw(visual_cx);
        visual_cx.update(|_, cx| {
            assert!(
                app.read(cx).projects[0].screens.threads.pending_start,
                "Ctrl+Enter / Cmd+Enter must submit the composer"
            );
        });

        // 2. Open thread view: OperatorMessage attachment chips + reply dock attach button render
        // across all 3 locales and both themes.
        let op_item = ThreadItem {
            id: "ti-op-att".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::OperatorMessage {
                text: "Check this file".into(),
                attachments: vec![FileAttachment {
                    path: "src/main.rs".into(),
                    truncated: true,
                }],
            },
        };
        let mut shown = thread.clone();
        shown.queued_messages.push(QueuedMessage {
            id: "qm-att".into(),
            text: "Follow-up".into(),
            attachments: vec!["Cargo.toml".into()],
            created_at: thread.created_at.clone(),
        });
        for pref in [ThemePreference::Dark, ThemePreference::Light] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.locale = locale;
                        theme::apply(pref, Some(window), cx);
                        app.projects[0]
                            .screens
                            .threads
                            .set_thread_for_test(shown.clone(), vec![op_item.clone()]);
                        cx.notify();
                    })
                });
                draw(visual_cx);
                assert!(visual_cx.debug_bounds("thread-reply-attach").is_some());
                assert!(
                    visual_cx
                        .debug_bounds("thread-op-attachments-ti-op-att")
                        .is_some()
                );
            }
        }

        // 3. Reply dock: real Tab keystroke confirms an inline @ mention inside the reply textarea.
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let tid = shown.id.clone();
                app.projects[0].screens.threads.on_files(
                    Some(tid.as_str()),
                    vec!["Cargo.toml".into(), "src/main.rs".into()],
                    false,
                );
                let text = "Check @src/ma";
                app.projects[0]
                    .screens
                    .threads
                    .reply_drafts
                    .insert(tid, text.into());
                sync_inline_mention(app, 0, text, cx);
                focus_active_composer(app, 0, window, cx);
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
        visual_cx.simulate_keystrokes("tab");
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
        visual_cx.update(|_, cx| {
            let st = &app.read(cx).projects[0].screens.threads;
            assert_eq!(
                st.reply_drafts.get(&shown.id).map(String::as_str),
                Some("Check src/main.rs ")
            );
            assert_eq!(st.current_attachments(), &["src/main.rs".to_owned()]);
        });
    }
}
