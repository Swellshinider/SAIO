//! Send, reply, queue, and workflow-launch actions for threads.

use super::inputs::{ensure_data, resolved_chat_effort, resolved_chat_target};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlashCommand<'a> {
    PlanOnly,
    PlanPrompt(&'a str),
    BuildOnly,
    BuildPrompt(&'a str),
    ConfigOnly,
    ConfigPrompt(&'a str),
    HelpOnly,
    HelpPrompt(&'a str),
    None,
}

pub(super) fn parse_slash_command(trimmed: &str) -> SlashCommand<'_> {
    let Some(rest) = trimmed.strip_prefix('/') else {
        return SlashCommand::None;
    };
    let (cmd, tail) = match rest.find(char::is_whitespace) {
        Some(pos) => (&rest[..pos], rest[pos..].trim_start()),
        None => (rest, ""),
    };
    if cmd.eq_ignore_ascii_case("plan") {
        if tail.is_empty() {
            SlashCommand::PlanOnly
        } else {
            SlashCommand::PlanPrompt(tail)
        }
    } else if cmd.eq_ignore_ascii_case("build") {
        if tail.is_empty() {
            SlashCommand::BuildOnly
        } else {
            SlashCommand::BuildPrompt(tail)
        }
    } else if cmd.eq_ignore_ascii_case("config") {
        if tail.is_empty() {
            SlashCommand::ConfigOnly
        } else {
            SlashCommand::ConfigPrompt(tail)
        }
    } else if cmd.eq_ignore_ascii_case("help") {
        if tail.is_empty() {
            SlashCommand::HelpOnly
        } else {
            SlashCommand::HelpPrompt(tail)
        }
    } else {
        SlashCommand::None
    }
}

/// Switches Plan mode on the launcher draft or on an open idle/interrupted conversation.
pub(super) fn set_plan_mode(
    app: &mut SaioApp,
    index: usize,
    plan: bool,
    cx: &mut Context<SaioApp>,
) -> bool {
    let state = &mut app.projects[index].screens.threads;
    let Some(selected_id) = state.selected.clone() else {
        if state.pending_start {
            return false;
        }
        state.draft_chat_mode = ChatMode::Project;
        state.draft_plan_mode = plan;
        cx.notify();
        return true;
    };
    let Some((thread, _, _)) = state
        .cached_thread
        .as_ref()
        .filter(|(t, _, _)| t.id == selected_id)
    else {
        return false;
    };
    if thread.archived
        || thread.status.is_active()
        || !matches!(
            thread.status,
            ThreadStatus::Idle | ThreadStatus::Interrupted
        )
    {
        return false;
    }
    let thread_id = thread.id.clone();
    let profile_id = thread.profile_id.clone();
    let was_assistant = thread.chat_mode.is_saio_assistant();
    let target_mode = if plan {
        PermissionMode::Plan
    } else if thread.is_direct_chat() {
        PermissionMode::default_for_provider(&thread.provider_id)
    } else {
        state
            .cached_agents
            .as_deref()
            .and_then(|agents| agents.iter().find(|a| a.id == profile_id))
            .map_or(PermissionMode::Ask, PermissionMode::default_for)
    };
    if app.projects[index].threads.is_none() {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }
    if let Some((thread, _, _)) = app.projects[index].screens.threads.cached_thread.as_mut() {
        thread.chat_mode = ChatMode::Project;
        thread.permission_mode = target_mode;
    }
    if let Some(supervisor) = &app.projects[index].threads {
        if was_assistant {
            supervisor.send(ThreadCommand::SetChatMode {
                thread_id: thread_id.clone(),
                mode: ChatMode::Project,
            });
        }
        supervisor.send(ThreadCommand::SetPermissionMode {
            thread_id,
            mode: target_mode,
        });
    }
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

/// Switches `ChatMode` (`/config`, `/help`, or `Project`) on the launcher draft or on an open
/// idle/interrupted conversation.
pub(super) fn set_chat_mode(
    app: &mut SaioApp,
    index: usize,
    mode: ChatMode,
    cx: &mut Context<SaioApp>,
) -> bool {
    let state = &mut app.projects[index].screens.threads;
    let Some(selected_id) = state.selected.clone() else {
        if state.pending_start {
            return false;
        }
        state.draft_chat_mode = mode;
        if mode.is_saio_assistant() {
            state.draft_plan_mode = false;
        }
        cx.notify();
        return true;
    };
    let Some((thread, _, _)) = state
        .cached_thread
        .as_ref()
        .filter(|(t, _, _)| t.id == selected_id)
    else {
        return false;
    };
    if thread.archived
        || thread.status.is_active()
        || !matches!(
            thread.status,
            ThreadStatus::Idle | ThreadStatus::Interrupted
        )
    {
        return false;
    }
    let thread_id = thread.id.clone();
    let profile_id = thread.profile_id.clone();
    let target_perm = if mode.is_saio_assistant() {
        PermissionMode::ReadOnly
    } else if thread.is_direct_chat() {
        PermissionMode::default_for_provider(&thread.provider_id)
    } else {
        state
            .cached_agents
            .as_deref()
            .and_then(|agents| agents.iter().find(|a| a.id == profile_id))
            .map_or(PermissionMode::Ask, PermissionMode::default_for)
    };
    if app.projects[index].threads.is_none() {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }
    if let Some((thread, _, _)) = app.projects[index].screens.threads.cached_thread.as_mut() {
        thread.chat_mode = mode;
        thread.permission_mode = target_perm;
    }
    if let Some(supervisor) = &app.projects[index].threads {
        supervisor.send(ThreadCommand::SetChatMode { thread_id, mode });
    }
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

/// Dispatches a new thread creation + first turn to the project's `ThreadSupervisor`.
///
/// The worker saves and shows the conversation, then starts its client.
pub(crate) fn send_new_thread(
    app: &mut SaioApp,
    root: &Path,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(index) = app.entry_index(root) else {
        return false;
    };
    if app.projects[index].screens.threads.pending_start {
        return false;
    }
    ensure_data(app, index);

    let raw_prompt = app.projects[index].screens.threads.prompt.trim().to_owned();
    let (chat_mode, plan_mode, prompt) = match parse_slash_command(&raw_prompt) {
        SlashCommand::PlanOnly => {
            clear_launcher_for_mode_switch(app, index, ChatMode::Project, true, window, cx);
            return false;
        }
        SlashCommand::BuildOnly => {
            clear_launcher_for_mode_switch(app, index, ChatMode::Project, false, window, cx);
            return false;
        }
        SlashCommand::ConfigOnly => {
            clear_launcher_for_mode_switch(app, index, ChatMode::Config, false, window, cx);
            return false;
        }
        SlashCommand::HelpOnly => {
            clear_launcher_for_mode_switch(app, index, ChatMode::Help, false, window, cx);
            return false;
        }
        SlashCommand::PlanPrompt(rest) => (ChatMode::Project, true, rest.to_owned()),
        SlashCommand::BuildPrompt(rest) => (ChatMode::Project, false, rest.to_owned()),
        SlashCommand::ConfigPrompt(rest) => (ChatMode::Config, false, rest.to_owned()),
        SlashCommand::HelpPrompt(rest) => (ChatMode::Help, false, rest.to_owned()),
        SlashCommand::None => (
            app.projects[index].screens.threads.draft_chat_mode,
            app.projects[index].screens.threads.draft_plan_mode,
            raw_prompt,
        ),
    };
    if prompt.is_empty() {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return false;
    }
    let Some((provider_id, _, model)) =
        resolved_chat_target(&app.projects[index].screens.threads, &app.registry)
    else {
        app.toasts.push(
            app.locale.text("threads.composer.no_providers"),
            Tone::Danger,
        );
        cx.notify();
        return false;
    };
    if app.projects[index].threads.is_none() {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }

    let effort = resolved_chat_effort(
        &app.projects[index].screens.threads,
        &app.registry,
        Some(&model),
    )
    .unwrap_or(ReasoningEffort::Default);
    app.registry.chat_provider = Some(provider_id.clone());
    app.registry.chat_model = Some(model.id.clone());
    if effort != ReasoningEffort::Default {
        app.registry.chat_effort = effort;
    }
    app.registry.save();
    let location = if chat_mode.is_saio_assistant() {
        ExecutionLocation::Local
    } else {
        app.projects[index].screens.threads.location
    };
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
            profile_id: String::new(),
            provider_id: Some(provider_id),
            title: None,
            model_override: Some(model.id),
            effort,
            location,
            task_id,
            skill_overrides,
            instruction_overrides: app.projects[index]
                .screens
                .threads
                .draft_instruction_overrides
                .clone(),
            permission_mode: (!chat_mode.is_saio_assistant() && plan_mode)
                .then_some(PermissionMode::Plan),
            chat_mode,
        };
        supervisor.send(ThreadCommand::StartThread {
            input,
            text: prompt,
            attachments,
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
    app.projects[index].screens.threads.context_picker = Default::default();
    app.projects[index].screens.threads.pending_start = true;
    app.projects[index].screens.threads.problem = None;
    app.schedule_poll_if_needed(cx);
    cx.notify();
    true
}

fn clear_launcher_for_mode_switch(
    app: &mut SaioApp,
    index: usize,
    chat_mode: ChatMode,
    plan: bool,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) {
    let state = &mut app.projects[index].screens.threads;
    state.draft_chat_mode = chat_mode;
    state.draft_plan_mode = !chat_mode.is_saio_assistant() && plan;
    state.prompt.clear();
    state.context_picker = Default::default();
    state.file_picker.close(None, false);
    if let (Some(window), Some(input)) =
        (window, state.prompt_input.as_ref().map(|(e, _)| e.clone()))
    {
        input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }
    cx.notify();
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
    let raw_text = app.projects[index]
        .screens
        .threads
        .current_reply_draft()
        .trim()
        .to_owned();
    if raw_text.is_empty() {
        app.toasts
            .push(app.locale.text("error.empty_message"), Tone::Warning);
        cx.notify();
        return false;
    }
    enum DesiredMode {
        Plan(bool),
        Chat(ChatMode),
    }

    let (desired_mode, text) = match parse_slash_command(&raw_text) {
        SlashCommand::PlanOnly => {
            if set_plan_mode(app, index, true, cx) {
                clear_reply_for_mode_switch(app, index, &thread_id, window, cx);
            } else if app.projects[index].threads.is_some() {
                app.toasts
                    .push(app.locale.text("threads.plan.locked"), Tone::Warning);
                cx.notify();
            }
            return false;
        }
        SlashCommand::BuildOnly => {
            if set_plan_mode(app, index, false, cx) {
                clear_reply_for_mode_switch(app, index, &thread_id, window, cx);
            } else if app.projects[index].threads.is_some() {
                app.toasts
                    .push(app.locale.text("threads.plan.locked"), Tone::Warning);
                cx.notify();
            }
            return false;
        }
        SlashCommand::ConfigOnly => {
            if set_chat_mode(app, index, ChatMode::Config, cx) {
                clear_reply_for_mode_switch(app, index, &thread_id, window, cx);
            } else if app.projects[index].threads.is_some() {
                app.toasts
                    .push(app.locale.text("threads.chat_mode.locked"), Tone::Warning);
                cx.notify();
            }
            return false;
        }
        SlashCommand::HelpOnly => {
            if set_chat_mode(app, index, ChatMode::Help, cx) {
                clear_reply_for_mode_switch(app, index, &thread_id, window, cx);
            } else if app.projects[index].threads.is_some() {
                app.toasts
                    .push(app.locale.text("threads.chat_mode.locked"), Tone::Warning);
                cx.notify();
            }
            return false;
        }
        SlashCommand::PlanPrompt(rest) => (Some(DesiredMode::Plan(true)), rest.to_owned()),
        SlashCommand::BuildPrompt(rest) => (Some(DesiredMode::Plan(false)), rest.to_owned()),
        SlashCommand::ConfigPrompt(rest) => {
            (Some(DesiredMode::Chat(ChatMode::Config)), rest.to_owned())
        }
        SlashCommand::HelpPrompt(rest) => {
            (Some(DesiredMode::Chat(ChatMode::Help)), rest.to_owned())
        }
        SlashCommand::None => (None, raw_text),
    };
    if app.projects[index].threads.is_none() {
        app.toasts
            .push(app.locale.text("threads.unavailable"), Tone::Danger);
        cx.notify();
        return false;
    }
    match desired_mode {
        Some(DesiredMode::Plan(want_plan)) => {
            let already_in_desired_mode = app.projects[index]
                .screens
                .threads
                .cached_thread
                .as_ref()
                .filter(|(t, _, _)| t.id == thread_id)
                .is_some_and(|(t, _, _)| {
                    !t.archived
                        && matches!(t.status, ThreadStatus::Idle | ThreadStatus::Interrupted)
                        && t.chat_mode == ChatMode::Project
                        && (t.permission_mode == PermissionMode::Plan) == want_plan
                });
            if !already_in_desired_mode && !set_plan_mode(app, index, want_plan, cx) {
                app.toasts
                    .push(app.locale.text("threads.plan.locked"), Tone::Warning);
                cx.notify();
                return false;
            }
        }
        Some(DesiredMode::Chat(want_mode)) => {
            let already_in_desired_mode = app.projects[index]
                .screens
                .threads
                .cached_thread
                .as_ref()
                .filter(|(t, _, _)| t.id == thread_id)
                .is_some_and(|(t, _, _)| {
                    !t.archived
                        && matches!(t.status, ThreadStatus::Idle | ThreadStatus::Interrupted)
                        && t.chat_mode == want_mode
                });
            if !already_in_desired_mode && !set_chat_mode(app, index, want_mode, cx) {
                app.toasts
                    .push(app.locale.text("threads.chat_mode.locked"), Tone::Warning);
                cx.notify();
                return false;
            }
        }
        None => {}
    }
    let attachments = app.projects[index]
        .screens
        .threads
        .reply_attachments
        .remove(&thread_id)
        .unwrap_or_default();
    if let Some(supervisor) = &app.projects[index].threads {
        supervisor.send(ThreadCommand::SendMessage {
            thread_id: thread_id.clone(),
            text,
            attachments,
        });
    }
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
    app.projects[index].screens.threads.context_picker = Default::default();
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

fn clear_reply_for_mode_switch(
    app: &mut SaioApp,
    index: usize,
    thread_id: &str,
    window: Option<&mut Window>,
    cx: &mut Context<SaioApp>,
) {
    let state = &mut app.projects[index].screens.threads;
    state.reply_drafts.remove(thread_id);
    state.file_picker.close(Some(thread_id.to_owned()), false);
    state.context_picker = Default::default();
    if let (Some(window), Some(input)) =
        (window, state.reply_input.as_ref().map(|(e, _)| e.clone()))
    {
        input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }
    state.problem = None;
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
    app.projects[index].screens.threads.context_picker = Default::default();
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

pub(super) fn commit_queue_edit(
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
/// embedding a live `RunCard` (none when no agent is enabled to own a conversation).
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
        let app_store = app.app_store.as_ref();
        let ProjectEntry {
            mode: Mode::Project(ws),
            runner,
            ..
        } = &app.projects[index]
        else {
            return false;
        };
        let Some(app_store) = app_store else {
            let msg = error_text(
                app.locale,
                &crate::error::Error::Validation("app_db_unavailable"),
            );
            app.toasts.push(msg, Tone::Danger);
            cx.notify();
            return false;
        };
        let found_flow_name = app_store
            .find::<crate::model::WorkflowDefinition>(crate::store::FLOW, &flow_id)
            .ok()
            .flatten()
            .map(|f| f.name);
        let refusal = match &task_source {
            RunTaskSource::Existing(id) | RunTaskSource::Claim(id) => {
                runs::check_start(&ws.store, app_store, id, &flow_id)
            }
            RunTaskSource::Create(_) | RunTaskSource::None { .. } => {
                runs::check_flow_start(Some(&ws.store), app_store, &flow_id)
            }
        };
        let flow_name = found_flow_name.unwrap_or_else(|| {
            if refusal.as_ref().is_some_and(|r| {
                matches!(
                    r.key.as_str(),
                    "runs.refusal.flow_gone" | "error.workflow_not_found"
                )
            }) {
                app.locale.text("runs.page.deleted_workflow").to_owned()
            } else {
                flow_id.clone()
            }
        });
        if let Some(reason) = refusal {
            (None, Err((flow_name, reason)))
        } else if let Some(runner) = runner {
            // The run gets a conversation when an agent can own one.
            let opens_thread = app_store
                .agents()
                .is_ok_and(|agents| agents.iter().any(|a| a.enabled));
            let res = runner
                .start(task_source, &flow_id)
                .map_err(|err| (flow_name, runs::Refusal::for_error(err.code())));
            (Some(opens_thread), res)
        } else {
            (
                None,
                Err((flow_name, runs::Refusal::plain("runs.start.unavailable"))),
            )
        }
    };

    match start_outcome {
        Ok(()) => {
            app.projects[index].screens.threads.prompt.clear();
            app.projects[index].screens.threads.context_picker = Default::default();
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
        Err((flow_name, refusal)) => {
            let message = refusal.text(app.locale);
            app.projects[index].screens.threads.refusal(refusal.clone());
            app.projects[index].record_start_refusal(flow_id.clone(), flow_name, refusal);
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
                let refusal = app.app_store.as_ref().and_then(|app_store| {
                    runs::check_start(&ws.store, app_store, &task.id, flow_id)
                });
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
                let refusal = app.app_store.as_ref().and_then(|app_store| {
                    runs::check_flow_start(Some(&ws.store), app_store, flow_id)
                });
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
        let flow_name = app
            .app_store
            .as_ref()
            .and_then(|s| {
                s.find::<crate::model::WorkflowDefinition>(crate::store::FLOW, flow_id)
                    .ok()
                    .flatten()
            })
            .map(|f| f.name)
            .unwrap_or_else(|| {
                if matches!(
                    reason.key.as_str(),
                    "runs.refusal.flow_gone" | "error.workflow_not_found"
                ) {
                    app.locale.text("runs.page.deleted_workflow").to_owned()
                } else {
                    flow_id.to_owned()
                }
            });
        app.toasts.push(reason.text(app.locale), Tone::Danger);
        app.projects[index].screens.threads.refusal(reason.clone());
        app.projects[index].record_start_refusal(flow_id.to_owned(), flow_name, reason);
        app.projects[index].screens.threads.refresh();
        app.refresh_project_summary(root);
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
                app.projects[index].screens.threads.context_picker = Default::default();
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

pub(super) fn commit_title_edit(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn parse_slash_commands_case_insensitive_with_and_without_prompt() {
        assert_eq!(parse_slash_command("/plan"), SlashCommand::PlanOnly);
        assert_eq!(
            parse_slash_command("/PLAN   design this"),
            SlashCommand::PlanPrompt("design this")
        );
        assert_eq!(parse_slash_command("/build"), SlashCommand::BuildOnly);
        assert_eq!(
            parse_slash_command("/Build ship it"),
            SlashCommand::BuildPrompt("ship it")
        );
        assert_eq!(parse_slash_command("/config"), SlashCommand::ConfigOnly);
        assert_eq!(
            parse_slash_command("/CONFIG\tset theme dark"),
            SlashCommand::ConfigPrompt("set theme dark")
        );
        assert_eq!(parse_slash_command("/help"), SlashCommand::HelpOnly);
        assert_eq!(
            parse_slash_command("/HeLp how do workflows work?"),
            SlashCommand::HelpPrompt("how do workflows work?")
        );
        assert_eq!(parse_slash_command("/unknown foo"), SlashCommand::None);
        assert_eq!(parse_slash_command("hello /config"), SlashCommand::None);
    }
}
