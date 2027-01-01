//! Threads & Chat: unified New Thread launcher (interactive chat OR quick workflow launch)
//! and multi-turn conversation stream with inline approvals, collapsible reasoning/tool/diff
//! rows, budget progress bars, and a collapsible right-hand Inspector.
//!
//! Agent messages and reasoning summaries render with SAIO's safe Markdown subset (`ui::markdown`:
//! no HTML, no image loads, no clickable links, strict parser bounds; see `docs/security.md`).
//! Tool I/O, diffs, approvals, and errors stay strictly plain text.

use std::collections::{HashMap, HashSet};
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

use super::{changes, error_text, markdown, run_card, runs, widgets};
use crate::app::{INSPECTOR_RANGE, Mode, ProjectEntry, SaioApp, SubmitComposer};
use crate::i18n::Locale;
use crate::model::{Priority, Task, *};
use crate::providers;
use crate::run::file_context;
use crate::run::session::MAX_OPERATOR_MESSAGE_CHARS;
use crate::run::thread::ThreadCommand;
use crate::run::{RunTaskSource, RunThreadTarget, Runner};
use crate::theme::{self, Tone};

mod actions;
mod activity;
mod approvals;
mod chat_composer;
mod composer;
#[cfg(test)]
mod composer_tests;
mod context_picker;
mod conversation;
mod inputs;
mod inspector;
mod instructions_context;
mod items;
mod launcher;
mod overview;
mod plan_card;
mod queue;
mod reply_controls;
mod subagent_card;
mod subagents_inspector;
mod thread_menu;

pub(crate) use actions::{
    launch_from_composer, launch_workflow_in_thread, queue_reply, send_new_thread,
};
#[cfg(test)]
pub(crate) use conversation::matching_item_indices;
use conversation::render_thread_view;
pub(crate) use conversation::toggle_thread_search;
pub(crate) use inputs::focus_active_composer;
use inputs::{
    ensure_data, ensure_prompt_input, ensure_queue_edit_input, ensure_reply_input, ensure_split,
    ensure_title_input,
};
use launcher::render_new_thread_launcher;
use thread_menu::render_header_menu;
pub(crate) use thread_menu::{render_confirm, render_row_actions};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerMode {
    #[default]
    Chat,
    Workflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerMode {
    /// Driven by an inline `@query` token inside the composer textarea.
    InlineMention { start: usize },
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
    }
}

const FILE_PICKER_VISIBLE_LIMIT: usize = 40;
/// Show a gentle character count badge when the draft exceeds 80% of the operator message cap.
const CHAR_HINT_THRESHOLD: usize = (MAX_OPERATOR_MESSAGE_CHARS * 4) / 5;

/// A conversation waiting for the operator to confirm its deletion.
struct DeleteTarget {
    thread_id: String,
    title: String,
    /// The Worktree branch the operator may delete along with it.
    branch: Option<String>,
    /// A run shown in it has not finished, and deleting does not stop it.
    live_run: bool,
}

pub struct State {
    pub(crate) changes: changes::State,
    /// `None` renders the centered New Thread launcher; `Some(id)` opens that thread's stream.
    selected: Option<String>,
    composer_mode: ComposerMode,
    /// Draft text in the New Thread / Workflow launcher composer.
    prompt: String,
    /// Attached workspace file paths for the New Thread launcher (Chat).
    prompt_attachments: Vec<String>,
    selected_provider: Option<String>,
    selected_model: Option<String>,
    selected_effort: Option<ReasoningEffort>,
    location: ExecutionLocation,
    /// `None` creates a new task from `prompt`; `Some(id)` runs an existing task (Workflow mode).
    selected_task: Option<String>,
    selected_flow: Option<String>,
    /// Per-conversation global skill overrides for a brand-new thread before turn 1.
    draft_skill_overrides: ThreadSkillOverrides,
    draft_instruction_overrides: ThreadSkillOverrides,
    /// Whether the New Thread Chat launcher will start the conversation in Plan mode.
    pub(super) draft_plan_mode: bool,
    /// Conversation mode for a brand-new thread before turn 1 (`/config`, `/help`, or Project).
    pub(super) draft_chat_mode: ChatMode,
    /// Chosen writable agent profile id per plan proposal when planning on a read-only profile.
    pub(super) plan_build_profile: HashMap<String, String>,
    /// Per-thread draft text in the active thread's bottom reply dock.
    reply_drafts: HashMap<String, String>,
    /// Per-thread attached workspace file paths in the active thread's bottom reply dock.
    reply_attachments: HashMap<String, Vec<String>>,
    /// State for the inline `@file` autocomplete.
    file_picker: FilePickerState,
    context_picker: context_picker::ContextPicker,
    cached_skills: Option<Vec<Skill>>,
    cached_instructions: Option<Vec<AgentInstruction>>,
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
    /// The conversation the delete dialog is asking about.
    confirm_delete: Option<DeleteTarget>,
    /// Whether deleting the open Worktree conversation also deletes its branch.
    delete_branch: bool,
    /// Dismissible error or start refusal from the thread supervisor or runner.
    problem: Option<runs::Refusal>,
    /// Collapsible disclosure state for reasoning, tool calls, diffs, and inline run previews.
    pub(crate) folds: HashMap<String, bool>,
    tool_output_scrolls: HashMap<String, ScrollHandle>,
    /// Cached store snapshots (reloaded on `stale`, never queried per frame).
    stale: bool,
    cached_agents: Option<Vec<AgentProfile>>,
    cached_policy: Option<ToolPolicy>,
    cached_providers: Option<Vec<Provider>>,
    cached_tasks: Option<Vec<Task>>,
    cached_flows: Option<(Vec<WorkflowDefinition>, usize)>,
    cached_thread: Option<(Thread, Vec<ThreadItem>, usize)>,
    /// Live `(Run, Vec<Approval>)` snapshots for every `RunCard` item in `cached_thread`.
    pub(crate) cached_runs: HashMap<String, (Run, Vec<Approval>)>,
    /// Shown runs that are interrupted and that the engine would admit again now.
    pub(crate) cached_resumable: HashSet<String>,
    /// Draft answers for inline agent questions inside embedded `RunCard`s.
    pub(crate) run_answers: HashMap<run_card::AnswerKey, String>,
    /// Lazy GPUI textarea entities for inline agent questions inside embedded `RunCard`s.
    pub(crate) run_answer_inputs:
        HashMap<run_card::AnswerKey, (Entity<TextareaState>, Subscription)>,
    /// Inline cancel confirmation state for a specific `run_id` inside a `RunCard`.
    pub(crate) confirm_cancel_run: Option<String>,
    /// The run card the operator is following. Without one, the newest live card.
    focused_run: Option<String>,
    /// The inspector shows the focused run.
    run_tab: bool,
    /// Cached subagents for `cached_thread`, indexed by subagent id (never queried per frame).
    pub(crate) cached_subagents: HashMap<String, SubagentRun>,
    /// Creation-order list of subagent ids belonging to `cached_thread`.
    pub(crate) cached_subagent_order: Vec<String>,
    /// Cached transcript items per subagent id.
    pub(crate) cached_subagent_items: HashMap<String, Vec<ThreadItem>>,
    /// Subagent currently selected in the Inspector's Subagents tab.
    pub(crate) focused_subagent: Option<String>,
    /// The inspector shows the Subagents tab.
    pub(crate) subagents_tab: bool,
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
            selected_provider: None,
            selected_model: None,
            selected_effort: None,
            location: ExecutionLocation::Local,
            selected_task: None,
            selected_flow: None,
            draft_skill_overrides: ThreadSkillOverrides::default(),
            draft_instruction_overrides: ThreadSkillOverrides::default(),
            draft_plan_mode: false,
            draft_chat_mode: ChatMode::Project,
            plan_build_profile: HashMap::new(),
            reply_drafts: HashMap::new(),
            reply_attachments: HashMap::new(),
            file_picker: FilePickerState::default(),
            context_picker: Default::default(),
            cached_skills: None,
            cached_instructions: None,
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
            confirm_delete: None,
            delete_branch: false,
            problem: None,
            folds: HashMap::new(),
            tool_output_scrolls: HashMap::new(),
            stale: true,
            cached_agents: None,
            cached_policy: None,
            cached_providers: None,
            cached_tasks: None,
            cached_flows: None,
            cached_thread: None,
            cached_runs: HashMap::new(),
            cached_resumable: HashSet::new(),
            run_answers: HashMap::new(),
            run_answer_inputs: HashMap::new(),
            confirm_cancel_run: None,
            focused_run: None,
            run_tab: false,
            cached_subagents: HashMap::new(),
            cached_subagent_order: Vec::new(),
            cached_subagent_items: HashMap::new(),
            focused_subagent: None,
            subagents_tab: false,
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
    /// Drops the inspector split so it takes its sizes again.
    pub(crate) fn reset_split(&mut self) {
        self.split = None;
    }

    /// Skills or instructions may have changed: the next frame reloads them.
    pub fn context_changed(&mut self) {
        self.cached_skills = None;
        self.cached_instructions = None;
    }

    /// A provider changed: the next frame reloads them.
    pub fn providers_changed(&mut self) {
        self.cached_providers = None;
    }

    pub fn refresh(&mut self) {
        self.stale = true;
        self.cached_agents = None;
        self.cached_skills = None;
        self.cached_instructions = None;
        self.cached_policy = None;
        self.cached_providers = None;
        self.cached_tasks = None;
        self.cached_flows = None;
        self.cached_thread = None;
        self.cached_runs.clear();
        self.cached_resumable.clear();
        self.cached_subagents.clear();
        self.cached_subagent_order.clear();
        self.cached_subagent_items.clear();
        self.file_picker.loaded_for = None;
    }

    /// Whether the delete question that is open warns of an unfinished run.
    #[cfg(test)]
    pub(crate) fn delete_warns_of_a_run(&self) -> Option<bool> {
        self.confirm_delete.as_ref().map(|target| target.live_run)
    }

    pub fn open_new(&mut self) {
        self.changes.clear_view();
        self.selected = None;
        self.selected_provider = None;
        self.selected_model = None;
        self.selected_effort = None;
        self.context_picker = Default::default();
        self.composer_mode = ComposerMode::Chat;
        self.selected_task = None;
        self.draft_skill_overrides.clear();
        self.draft_instruction_overrides.clear();
        self.draft_plan_mode = false;
        self.draft_chat_mode = ChatMode::Project;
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
        self.confirm_delete = None;
        self.delete_branch = false;
        self.confirm_cancel_run = None;
        self.problem = None;
        self.pending_start = false;
        self.prompt_input = None;
        self.file_picker.close(None, false);
        self.file_picker.loaded_for = None;
        self.file_picker.dismissed_mention = None;
        self.refresh();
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

    /// The unsent New Thread text.
    #[cfg(test)]
    pub fn draft(&mut self) -> &mut String {
        &mut self.prompt
    }

    pub(crate) fn focus_run(&mut self, run_id: &str) {
        self.focused_run = Some(run_id.to_owned());
        self.subagents_tab = false;
    }

    pub(crate) fn focus_subagent(&mut self, subagent_id: &str) {
        self.focused_subagent = Some(subagent_id.to_owned());
        self.subagents_tab = true;
        self.run_tab = false;
        self.changes.open = false;
    }

    pub(crate) fn open_activity(&mut self, run_id: &str) {
        self.folds.insert(activity_fold(run_id), true);
    }

    #[cfg(test)]
    pub(crate) fn show_run_tab_for_test(&mut self) {
        self.run_tab = true;
    }

    /// The runs behind the cards of the open conversation, in the order of the cards.
    fn card_runs(&self) -> Vec<(Run, Vec<Approval>)> {
        let Some((_, items, _)) = &self.cached_thread else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| match &item.kind {
                ThreadItemKind::RunCard { run_id } => self.cached_runs.get(run_id).cloned(),
                _ => None,
            })
            .collect()
    }

    /// The focus stays where it is while its card is here, so a run that ends or one that
    /// starts by itself never moves it.
    fn resolve_focus(&mut self, cards: &[(Run, Vec<Approval>)]) -> Option<String> {
        let kept = self
            .focused_run
            .clone()
            .filter(|id| cards.iter().any(|(run, _)| run.id == *id));
        let focus = kept.or_else(|| {
            let live = cards.iter().rev().find(|(run, _)| runs::can_cancel(run));
            Some(live.or_else(|| cards.last())?.0.id.clone())
        })?;
        self.focused_run = Some(focus.clone());
        Some(focus)
    }

    pub fn follow_next_thread_run(&mut self) {
        self.follow_thread_run = true;
    }

    pub fn select_thread(&mut self, thread_id: String) {
        if self.selected.as_deref() != Some(thread_id.as_str()) {
            self.changes.clear_view();
            self.tool_output_scrolls.clear();
            self.selected = Some(thread_id);
            self.context_picker = Default::default();
            self.editing_title = false;
            self.search_open = false;
            self.search_query.clear();
            self.search_active_match = 0;
            self.search_scroll_pending = false;
            self.search_input = None;
            self.editing_queue = None;
            self.queue_edit_draft.clear();
            self.confirm_archive = false;
            self.confirm_delete = None;
            self.delete_branch = false;
            self.confirm_cancel_run = None;
            self.focused_run = None;
            self.focused_subagent = None;
            self.subagents_tab = false;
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
        self.cached_skills = None;
        self.cached_instructions = None;
        self.cached_policy = None;
        self.cached_runs.clear();
        self.cached_subagents.clear();
        self.cached_subagent_order.clear();
        self.cached_subagent_items.clear();
        self.stale = true;
    }

    pub fn on_thread_created(&mut self, thread_id: String) {
        self.pending_start = false;
        self.prompt.clear();
        self.prompt_attachments.clear();
        self.selected_task = None;
        self.draft_plan_mode = false;
        self.draft_chat_mode = ChatMode::Project;
        self.prompt_input = None;
        self.file_picker.close(None, false);
        self.select_thread(thread_id);
    }

    /// Called when `Runner` emits `Notice::ThreadRunStarted`. Only a start the operator asked
    /// for (`operator`) moves the selection or settles a pending draft.
    pub fn on_thread_run_started(&mut self, thread_id: String, operator: bool) {
        if operator {
            self.pending_workflow_draft = None;
            // The new card of the run the operator just started takes the focus.
            self.focused_run = None;
        }
        if operator && self.follow_thread_run {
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

    /// Targeted refresh when a workflow run changes so inline `RunCard`s stay current.
    /// Keeps the last rendered `cached_runs` in place until `ensure_data` swaps in the fresh
    /// snapshot, avoiding blank frames between `Notice::Changed` and the next draw.
    /// Preserves any open cancel confirmation across ordinary runtime ticks; `reconcile_cancel_confirm`
    /// clears it once the run is no longer cancellable.
    pub fn on_run_changed(&mut self, _run_id: &str) {
        self.stale = true;
        self.cached_resumable.clear();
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
                .unwrap_or_else(|| (thread_id.map(str::to_owned), None));
            self.file_picker.loaded_for = Some(key);
            self.file_picker.loading = false;
            self.file_picker.files = files;
            self.file_picker.truncated = truncated;
            self.file_picker.selected = 0;
        }
    }

    pub fn file_picker_open(&self) -> bool {
        self.file_picker.open || self.context_picker.start.is_some()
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

    /// Adds `path` unless the composer already holds `max` files (App Settings).
    pub(crate) fn add_attachment(&mut self, path: String, max: usize) -> bool {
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
        if list.len() >= max {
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
        self.problem = Some(runs::Refusal::for_error(code));
    }

    pub fn refusal(&mut self, refusal: runs::Refusal) {
        self.problem = Some(refusal);
    }

    #[cfg(test)]
    pub fn problem_refusal(&self) -> Option<&runs::Refusal> {
        self.problem.as_ref()
    }

    #[cfg(test)]
    pub fn select_workflow_mode(&mut self, flow_id: &str) {
        self.selected = None;
        self.selected_task = None;
        self.selected_flow = Some(flow_id.to_owned());
        self.composer_mode = ComposerMode::Workflow;
        self.prompt_input = None;
    }

    #[cfg(test)]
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
        self.run_answer_inputs.clear();
    }

    pub fn dismiss_overlay(&mut self) -> bool {
        // A confirmation is a modal over everything else, so it closes first.
        if self.confirm_delete.take().is_some() {
            self.delete_branch = false;
            true
        } else if std::mem::take(&mut self.confirm_archive)
            || self.changes.dismiss_overlay()
            || self.confirm_cancel_run.take().is_some()
        {
            true
        } else if self.context_picker.start.is_some() {
            self.context_picker.dismiss();
            true
        } else if self.file_picker.open {
            let target = self.selected.clone();
            self.file_picker.close(target, true);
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
}

/// The fold that shows the live activity of a run's card.
pub(crate) fn activity_fold(run_id: &str) -> String {
    format!("card-activity:{run_id}")
}

/// Follows the runs of the open conversation's cards.
fn sync_runs(app: &mut SaioApp, index: usize, window: &mut Window, cx: &mut Context<SaioApp>) {
    let threads = &mut app.projects[index].screens.threads;
    let cards = threads.card_runs();
    let chat = threads.scroll.clone();
    if let Some(run_id) = threads.resolve_focus(&cards) {
        app.projects[index].screens.runs.focus(&run_id);
    }
    runs::sync(app, index, &cards, &chat, window, cx);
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
        Some(pol) => assigned(profile, pol).count(),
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
#[cfg(test)]
pub(crate) fn should_show_shell_disabled_hint(
    profile: Option<&AgentProfile>,
    effective_mode: PermissionMode,
) -> bool {
    profile.is_some_and(|p| !effective_mode.is_read_only() && !p.permissions.shell_execute)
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

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_data(app, index);

    if app.projects[index].screens.threads.selected.is_some() {
        ensure_reply_input(app, index, window, cx);
        ensure_title_input(app, index, window, cx);
        ensure_queue_edit_input(app, index, window, cx);
        ensure_split(app, index, cx);
        run_card::sync_question_inputs(app, index, window, cx);
        sync_runs(app, index, window, cx);
        render_thread_view(app, index, window, cx)
    } else {
        ensure_prompt_input(app, index, window, cx);
        render_new_thread_launcher(app, index, window, cx)
    }
}

#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod tests;
