//! Prompt, reply, title, and search inputs plus the `@file` picker plumbing.

use super::actions::commit_title_edit;
use super::*;

pub(crate) fn ensure_data(app: &mut SaioApp, index: usize) {
    if app.projects[index].screens.threads.cached_skills.is_none() {
        let skills = app.skills().unwrap_or_default();
        let instructions = app.instructions().unwrap_or_default();
        app.projects[index].screens.threads.cached_skills = Some(skills);
        app.projects[index].screens.threads.cached_instructions = Some(instructions);
    }
    let state = &app.projects[index].screens.threads;
    let needs_agents = state.cached_agents.is_none();
    let needs_policy = state.cached_policy.is_none();
    let needs_providers = state.cached_providers.is_none();
    let needs_tasks = state.cached_tasks.is_none();
    let needs_flows = state.cached_flows.is_none();
    let selected = state.selected.clone();
    let needs_thread = selected.is_some() && (state.stale || state.cached_thread.is_none());

    if !needs_agents
        && !needs_policy
        && !needs_providers
        && !needs_tasks
        && !needs_flows
        && !needs_thread
    {
        return;
    }

    let providers = needs_providers.then(|| {
        app.ensure_provider_models();
        app.providers().unwrap_or_default()
    });
    let agents = needs_agents.then(|| app.agents().unwrap_or_default());
    let flows = needs_flows.then(|| {
        app.app_store
            .as_ref()
            .and_then(|s| runs::startable_flows(s).ok())
            .map(|(ok, hidden)| (ok, hidden.len()))
            .unwrap_or_default()
    });
    let fetched = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return;
        };
        let policy = needs_policy.then(|| ws.store.tool_policy().unwrap_or_default());
        let tasks = needs_tasks.then(|| ws.store.tasks().unwrap_or_default());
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
                        // The engine's own rule: the project's and the workflow's limits.
                        let resumable: HashSet<String> = runs_map
                            .values()
                            .map(|(run, _)| run)
                            .filter(|run| {
                                run.status == RunStatus::Interrupted
                                    && store
                                        .can_admit_run(&run.flow.id, Some(&run.id))
                                        .unwrap_or(false)
                            })
                            .map(|run| run.id.clone())
                            .collect();
                        let subagents_list = store.subagents_for_thread(id).unwrap_or_default();
                        let mut subagents_map = HashMap::new();
                        let mut subagent_order = Vec::new();
                        let mut subagent_items = HashMap::new();
                        for sub in subagents_list {
                            let (s_items, _) =
                                store.subagent_items_lenient(&sub.id).unwrap_or_default();
                            subagent_items.insert(sub.id.clone(), s_items);
                            subagent_order.push(sub.id.clone());
                            subagents_map.insert(sub.id.clone(), sub);
                        }
                        Ok((
                            thread,
                            items,
                            skipped,
                            runs_map,
                            resumable,
                            subagents_map,
                            subagent_order,
                            subagent_items,
                        ))
                    })
                    .ok()
            })
        } else {
            None
        };
        (agents, policy, providers, tasks, flows, thread)
    };

    let zoom = app.registry.zoom as f32 / 100.0;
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
    if needs_thread {
        if let Some((
            thread,
            items,
            skipped,
            runs_map,
            resumable,
            subagents_map,
            subagent_order,
            subagent_items,
        )) = fetched.5
        {
            let count = items.len();
            // A thread being opened follows its turn; later, new output is followed only
            // from the end, which includes the blank tail under the last row.
            let follow = if state.last_item_count == 0 {
                thread.status.is_active()
            } else {
                widgets::at_end(&state.scroll, zoom)
            };
            if follow {
                state.scroll.scroll_to_bottom();
            }
            state.last_item_count = count;
            state.cached_thread = Some((thread, items, skipped));
            state.cached_runs = runs_map;
            state.cached_resumable = resumable;
            state.cached_subagents = subagents_map;
            state.cached_subagent_order = subagent_order;
            state.cached_subagent_items = subagent_items;
            if state
                .focused_subagent
                .as_deref()
                .is_none_or(|id| !state.cached_subagents.contains_key(id))
            {
                state.focused_subagent = state.cached_subagent_order.last().cloned();
            }
            if state.cached_subagent_order.is_empty() {
                state.subagents_tab = false;
            }
            state.reconcile_cancel_confirm();
            state.reconcile_queue_edit();
        } else {
            state.selected = None;
            state.cached_thread = None;
            state.cached_runs.clear();
            state.cached_resumable.clear();
            state.cached_subagents.clear();
            state.cached_subagent_order.clear();
            state.cached_subagent_items.clear();
            state.focused_subagent = None;
            state.subagents_tab = false;
            state.reconcile_cancel_confirm();
            state.reconcile_queue_edit();
        }
    }
    state.stale = false;
}

pub(super) fn ensure_prompt_input(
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

pub(super) fn ensure_reply_input(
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

pub(super) fn request_workspace_files(
    app: &mut SaioApp,
    index: usize,
    force: bool,
    cx: &mut Context<SaioApp>,
) {
    let target = app.projects[index].screens.threads.selected.clone();
    let profile_id = target.as_ref().and_then(|_| {
        app.projects[index]
            .screens
            .threads
            .cached_thread
            .as_ref()
            .filter(|(th, _, _)| !th.is_direct_chat())
            .map(|(th, _, _)| th.profile_id.clone())
    });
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

pub(super) fn sync_inline_mention(
    app: &mut SaioApp,
    index: usize,
    text: &str,
    cx: &mut Context<SaioApp>,
) {
    context_picker::sync(app, index, text);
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
        request_workspace_files(app, index, false, cx);
    } else {
        let picker = &mut app.projects[index].screens.threads.file_picker;
        picker.dismissed_mention = None;
        if picker.open && matches!(picker.mode, Some(PickerMode::InlineMention { .. })) {
            picker.close(target, false);
        }
    }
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

pub(super) fn pick_file_from_picker(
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
        .add_attachment(path.clone(), app.registry.max_attachments as usize)
    {
        let max_str = app.registry.max_attachments.to_string();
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

pub(super) fn confirm_selected_file(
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

pub(super) fn is_primary_enter(event: &KeyDownEvent) -> bool {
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

pub(super) fn ensure_title_input(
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
            // Leaving the field discards the draft. Buttons never take focus, so ↵ still saves.
            InputEvent::Blur => {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i].screens.threads.editing_title = false;
                    app.projects[i].screens.threads.title_input = None;
                    cx.notify();
                }
            }
            _ => {}
        },
    );
    entity.update(cx, |input, cx| input.focus(window, cx));
    app.projects[index].screens.threads.title_input = Some((entity, sub));
}

pub(super) fn ensure_queue_edit_input(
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

pub(super) fn ensure_split(app: &mut SaioApp, index: usize, cx: &mut Context<SaioApp>) {
    if app.projects[index].screens.threads.split.is_none() {
        app.projects[index].screens.threads.split = Some(cx.new(|_| ResizableState::default()));
    }
}

/// Resolves the `(provider_id, provider_name, model)` for a new direct-chat conversation
/// from the launcher state, falling back to the user's saved registry choice, then to the
/// first active (enabled and available) provider's first model.
pub(super) fn resolved_chat_target(
    state: &State,
    registry: &crate::project::Registry,
) -> Option<(String, String, crate::model::ProviderModel)> {
    let list = state.cached_providers.as_deref().unwrap_or(&[]);
    let active = providers::active_chat_models(list);
    if active.is_empty() {
        return None;
    }
    let find_pair = |pid: Option<&str>,
                     model: Option<&str>|
     -> Option<(String, String, crate::model::ProviderModel)> {
        let pid = pid?;
        let group = active.iter().find(|g| g.provider_id == pid)?;
        let chosen = model
            .and_then(|m| group.models.iter().find(|cand| cand.matches_model_id(m)))
            .or_else(|| group.models.first())?
            .clone();
        Some((
            group.provider_id.clone(),
            group.provider_name.clone(),
            chosen,
        ))
    };
    find_pair(
        state.selected_provider.as_deref(),
        state.selected_model.as_deref(),
    )
    .or_else(|| {
        find_pair(
            registry.chat_provider.as_deref(),
            registry.chat_model.as_deref(),
        )
    })
    .or_else(|| {
        let first = active.first()?;
        let model = first.models.first()?.clone();
        Some((
            first.provider_id.clone(),
            first.provider_name.clone(),
            model,
        ))
    })
}

/// Resolves the active effort level for the new-chat launcher, clamped to the selected
/// model's supported effort levels. Returns `None` when the model does not support effort.
pub(super) fn resolved_chat_effort(
    state: &State,
    registry: &crate::project::Registry,
    model: Option<&crate::model::ProviderModel>,
) -> Option<ReasoningEffort> {
    let model = model?;
    let preferred = state
        .selected_effort
        .or(Some(registry.chat_effort))
        .filter(|e| *e != ReasoningEffort::Default);
    model.effective_effort(preferred)
}

/// Synthesizes a direct-chat `AgentProfile` for UI context resolution (skills, instructions,
/// inspector capabilities) when a thread has no configured `AgentProfile`.
pub(super) fn effective_chat_profile(
    state: &State,
    registry: &crate::project::Registry,
    thread: Option<&Thread>,
) -> Option<AgentProfile> {
    let policy = state.cached_policy.clone().unwrap_or_default();
    if let Some(thread) = thread {
        if !thread.is_direct_chat() {
            return state
                .cached_agents
                .as_deref()
                .and_then(|agents| agents.iter().find(|a| a.id == thread.profile_id))
                .cloned();
        }
        return Some(crate::run::thread::direct_chat_profile(
            &thread.provider_id,
            &thread.profile_name,
            thread.effective_model(),
            &policy,
        ));
    }
    let (provider_id, provider_name, model) = resolved_chat_target(state, registry)?;
    Some(crate::run::thread::direct_chat_profile(
        &provider_id,
        &provider_name,
        &model.id,
        &policy,
    ))
}

/// The shortcut preference belongs to the composer, never to other multiline forms.
pub(super) fn handle_composer_enter(
    app: &mut SaioApp,
    index: usize,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> bool {
    let key = &event.keystroke;
    if key.key != "enter" || key.modifiers.alt {
        return false;
    }
    let modified = is_primary_enter(event);
    let plain = !key.modifiers.modified();
    let newline = key.modifiers.shift
        || (app.registry.send_with_enter && modified)
        || (!app.registry.send_with_enter && plain);
    if !newline && !plain && !modified {
        return false;
    }
    let state = &app.projects[index].screens.threads;
    if state.editing_queue.is_some() {
        return false;
    }
    let input = if state.selected.is_some() {
        &state.reply_input
    } else {
        &state.prompt_input
    };
    if !input
        .as_ref()
        .is_some_and(|(input, _)| input.read(cx).focus_handle(cx).is_focused(window))
    {
        return false;
    }
    if input
        .as_ref()
        .is_some_and(|(input, _)| input.read(cx).is_composing())
    {
        return false;
    }
    if newline {
        let input = if state.selected.is_some() {
            &state.reply_input
        } else {
            &state.prompt_input
        };
        if let Some((input, _)) = input {
            input.update(cx, |s, cx| s.replace_text_in_range(None, "\n", window, cx));
        }
    } else if !state.file_picker.open && !context_picker::context_open(app, index) {
        let root = app.projects[index].root.clone();
        if let Some((thread, _, _)) = &state.cached_thread {
            if thread.status.is_active() {
                queue_reply(app, &root, true, Some(window), cx);
            } else if thread.status != ThreadStatus::BudgetExceeded {
                actions::send_reply(app, &root, Some(window), cx);
            }
        } else if state.composer_mode == ComposerMode::Workflow {
            launch_from_composer(app, &root, Some(window), cx);
        } else {
            send_new_thread(app, &root, Some(window), cx);
        }
    }
    window.prevent_default();
    cx.stop_propagation();
    true
}

pub(super) fn send_tooltip(locale: Locale, send_with_enter: bool, action: &str) -> String {
    let modified = if cfg!(target_os = "macos") {
        "Cmd+Enter"
    } else {
        "Ctrl+Enter"
    };
    let (send, newline) = if send_with_enter {
        ("Enter", modified)
    } else {
        (modified, "Enter")
    };
    locale.format(
        "threads.send_tooltip",
        &[("action", action), ("send", send), ("newline", newline)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EffortModelVariant, ProviderModel, ProviderStatus};
    use core::prelude::v1::test;

    #[test]
    fn resolved_chat_effort_clamps_to_model_and_hides_when_unsupported() {
        let reasoning = ProviderModel {
            id: "gpt-5.4".into(),
            display_name: "GPT-5.4".into(),
            supported_efforts: vec![ReasoningEffort::Low, ReasoningEffort::High],
            default_effort: Some(ReasoningEffort::High),
            effort_models: Vec::new(),
        };
        let non_reasoning = ProviderModel {
            id: "qwen3-coder".into(),
            display_name: "qwen3-coder".into(),
            supported_efforts: Vec::new(),
            default_effort: None,
            effort_models: Vec::new(),
        };
        let state = State::default();
        let mut registry = crate::project::Registry::default();

        // Default registry effort resolves to model's default_effort (never Default).
        assert_eq!(
            resolved_chat_effort(&state, &registry, Some(&reasoning)),
            Some(ReasoningEffort::High)
        );
        // Supported preference is respected.
        registry.chat_effort = ReasoningEffort::Low;
        assert_eq!(
            resolved_chat_effort(&state, &registry, Some(&reasoning)),
            Some(ReasoningEffort::Low)
        );
        // Unsupported preference clamps to model's default_effort.
        registry.chat_effort = ReasoningEffort::Medium;
        assert_eq!(
            resolved_chat_effort(&state, &registry, Some(&reasoning)),
            Some(ReasoningEffort::High)
        );
        // Model without effort support returns None so UI hides the dropdown.
        assert_eq!(
            resolved_chat_effort(&state, &registry, Some(&non_reasoning)),
            None
        );
    }

    #[test]
    fn resolved_chat_target_maps_legacy_suffixed_model_to_grouped_base() {
        let mut list = providers::catalog();
        list[2].enabled = true;
        list[2].status = ProviderStatus::Available;
        list[2].model_catalog = vec![ProviderModel {
            id: "gemini-4-neon".into(),
            display_name: "Gemini 4 Neon".into(),
            supported_efforts: vec![ReasoningEffort::Medium, ReasoningEffort::High],
            default_effort: Some(ReasoningEffort::Medium),
            effort_models: vec![
                EffortModelVariant {
                    effort: ReasoningEffort::Medium,
                    model_id: "gemini-4-neon-medium".into(),
                },
                EffortModelVariant {
                    effort: ReasoningEffort::High,
                    model_id: "gemini-4-neon-high".into(),
                },
            ],
        }];
        let state = State {
            cached_providers: Some(list),
            ..Default::default()
        };
        let mut registry = crate::project::Registry::default();
        registry.chat_provider = Some("antigravity".into());
        registry.chat_model = Some("gemini-4-neon-medium".into());

        let (pid, _, model) = resolved_chat_target(&state, &registry).expect("target");
        assert_eq!(pid, "antigravity");
        assert_eq!(model.id, "gemini-4-neon");
        assert_eq!(model.display_name, "Gemini 4 Neon");
    }
}
