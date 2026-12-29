//! Reply composer selectors, action buttons, and composer card.

use super::actions::send_reply;
use super::composer::{render_char_limit_hint, render_composer_attachments};
use super::context_picker::render_context_summary;
use super::inputs::send_tooltip;
use super::plan_card::{render_chat_mode_pill, render_plan_toggle};
use super::*;
use crate::theme::px;

#[inline(never)]
fn render_reply_model_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let listed = app.projects[index]
        .screens
        .threads
        .cached_providers
        .as_deref()
        .unwrap_or_default();
    let handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let thread_id = thread.id.clone();
    let current_effort = thread.effort;
    let disabled =
        thread.status.is_active() || thread.archived || app.projects[index].threads.is_none();

    if thread.is_direct_chat() {
        let active_groups = providers::active_chat_models(listed);
        let current_provider = thread.provider_id.clone();
        let current_model = thread.effective_model().to_owned();
        let current_label = providers::find_model(listed, &current_provider, &current_model)
            .map(|m| m.display_name)
            .unwrap_or_else(|| current_model.clone());
        let none_label = locale.text("common.none").to_owned();
        return Button::new("thread-reply-model")
            .debug_selector(|| "thread-reply-model".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::PROVIDER)
            .label(current_label)
            .dropdown_caret(true)
            .disabled(disabled)
            .dropdown_menu(move |mut menu, window, cx| {
                if active_groups.is_empty() {
                    return menu.label(none_label.clone());
                }
                #[allow(clippy::too_many_arguments)]
                fn append_models(
                    mut target: gpui_kit::component::menu::PopupMenu,
                    group: &providers::ActiveProviderModels,
                    current_provider: &str,
                    current_model: &str,
                    current_effort: ReasoningEffort,
                    handle: &Entity<SaioApp>,
                    root: &std::path::Path,
                    thread_id: &str,
                ) -> gpui_kit::component::menu::PopupMenu {
                    for model in &group.models {
                        let h = handle.clone();
                        let r = root.to_path_buf();
                        let tid = thread_id.to_owned();
                        let pid = group.provider_id.clone();
                        let chosen = model.clone();
                        let checked = current_provider == group.provider_id
                            && chosen.matches_model_id(current_model);
                        target = target.item(
                            PopupMenuItem::new(model.display_name.clone())
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    let next_effort = chosen
                                        .effective_effort(
                                            Some(current_effort)
                                                .filter(|e| *e != ReasoningEffort::Default),
                                        )
                                        .unwrap_or(ReasoningEffort::Default);
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::UpdateControls {
                                                thread_id: tid.clone(),
                                                provider_id: Some(pid.clone()),
                                                model_override: Some(chosen.id.clone()),
                                                effort: next_effort,
                                            });
                                            app.projects[i].screens.threads.selected_provider =
                                                Some(pid.clone());
                                            app.projects[i].screens.threads.selected_model =
                                                Some(chosen.id.clone());
                                            if next_effort != ReasoningEffort::Default {
                                                app.projects[i].screens.threads.selected_effort =
                                                    Some(next_effort);
                                                app.registry.chat_effort = next_effort;
                                            }
                                            app.registry.chat_provider = Some(pid.clone());
                                            app.registry.chat_model = Some(chosen.id.clone());
                                            app.registry.save();
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    target.scrollable(true).max_h(gpui_kit::px(360.0))
                }

                if active_groups.len() == 1 {
                    let group = &active_groups[0];
                    menu = menu.label(group.provider_name.clone());
                    return append_models(
                        menu,
                        group,
                        &current_provider,
                        &current_model,
                        current_effort,
                        &handle,
                        &root,
                        &thread_id,
                    );
                }

                for group in &active_groups {
                    let group = group.clone();
                    let current_provider = current_provider.clone();
                    let current_model = current_model.clone();
                    let handle = handle.clone();
                    let root = root.clone();
                    let thread_id = thread_id.clone();
                    let label = group.provider_name.clone();
                    menu = menu.submenu(label, window, cx, move |sub, _, _| {
                        append_models(
                            sub,
                            &group,
                            &current_provider,
                            &current_model,
                            current_effort,
                            &handle,
                            &root,
                            &thread_id,
                        )
                    });
                }
                menu
            })
            .into_any_element();
    }

    let current_override = thread.model_override.clone();
    let profile_meta = providers::find_model(listed, &thread.provider_id, &thread.profile_model);
    let profile_display = profile_meta
        .as_ref()
        .map(|m| m.display_name.as_str())
        .unwrap_or(&thread.profile_model);
    let mut models: Vec<(String, Option<String>, Option<crate::model::ProviderModel>)> = vec![(
        locale.format(
            "threads.composer.model_profile",
            &[("model", profile_display)],
        ),
        None,
        profile_meta,
    )];
    models.extend(
        providers::provider_models(listed, &thread.provider_id)
            .into_iter()
            .filter(|model| {
                !model.matches_model_id(&thread.profile_model)
                    || current_override
                        .as_deref()
                        .is_some_and(|o| model.matches_model_id(o))
            })
            .map(|model| {
                (
                    model.display_name.clone(),
                    Some(model.id.clone()),
                    Some(model),
                )
            }),
    );
    let current_label =
        providers::find_model(listed, &thread.provider_id, thread.effective_model())
            .map(|m| m.display_name)
            .unwrap_or_else(|| thread.effective_model().to_owned());
    Button::new("thread-reply-model")
        .debug_selector(|| "thread-reply-model".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::PROVIDER)
        .label(current_label)
        .dropdown_caret(true)
        .disabled(disabled)
        .dropdown_menu(move |mut menu, _, _| {
            for (label, model, meta) in &models {
                let h = handle.clone();
                let r = root.clone();
                let tid = thread_id.clone();
                let selected = model.clone();
                let next_effort = meta
                    .as_ref()
                    .and_then(|m| {
                        m.effective_effort(
                            Some(current_effort).filter(|e| *e != ReasoningEffort::Default),
                        )
                    })
                    .unwrap_or(ReasoningEffort::Default);
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(current_override == *model)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(sup) = &app.projects[i].threads
                                {
                                    sup.send(ThreadCommand::UpdateControls {
                                        thread_id: tid.clone(),
                                        provider_id: None,
                                        model_override: selected.clone(),
                                        effort: next_effort,
                                    });
                                    app.schedule_poll_if_needed(cx);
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
fn render_reply_effort_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let listed = app.projects[index]
        .screens
        .threads
        .cached_providers
        .as_deref()
        .unwrap_or_default();
    let model = providers::find_model(listed, &thread.provider_id, thread.effective_model())?;
    let current =
        model.effective_effort(Some(thread.effort).filter(|e| *e != ReasoningEffort::Default))?;
    let supported = model.supported_efforts;
    let locale = app.locale;
    let label = locale
        .text(&format!("threads.effort.{}", current.key()))
        .to_owned();
    let handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let thread_id = thread.id.clone();
    let current_override = thread.model_override.clone();
    let disabled =
        thread.status.is_active() || thread.archived || app.projects[index].threads.is_none();
    Some(
        Button::new("thread-reply-effort")
            .debug_selector(|| "thread-reply-effort".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::SPARKLES)
            .label(label)
            .tooltip(locale.text("threads.composer.effort").to_owned())
            .dropdown_caret(true)
            .disabled(disabled)
            .dropdown_menu(move |mut menu, _, _| {
                for &level in &supported {
                    let h = handle.clone();
                    let r = root.clone();
                    let tid = thread_id.clone();
                    let mo = current_override.clone();
                    let item_label = locale
                        .text(&format!("threads.effort.{}", level.key()))
                        .to_owned();
                    menu = menu.item(
                        PopupMenuItem::new(item_label)
                            .checked(current == level)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r)
                                        && let Some(sup) = &app.projects[i].threads
                                    {
                                        sup.send(ThreadCommand::UpdateControls {
                                            thread_id: tid.clone(),
                                            provider_id: None,
                                            model_override: mo.clone(),
                                            effort: level,
                                        });
                                        app.projects[i].screens.threads.selected_effort =
                                            Some(level);
                                        app.registry.chat_effort = level;
                                        app.registry.save();
                                        app.schedule_poll_if_needed(cx);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element(),
    )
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
    let max_queued = app.registry.max_queued_messages as usize;
    let queue_full = thread.queued_messages.len() >= max_queued;
    let has_queued = !thread.queued_messages.is_empty();
    let queue_disabled = draft_empty || queue_full || !has_sup;
    let full_tip = queue_full.then(|| {
        let max_str = max_queued.to_string();
        locale.format("threads.queue.full_tip", &[("max", max_str.as_str())])
    });

    if active {
        let r_queue = root.clone();
        let tid_stop = thread.id.clone();
        let mut queue_btn = Button::new("thread-queue-reply")
            .primary()
            .small()
            .icon(theme::icon::ARROW_UP)
            .tooltip(send_tooltip(
                locale,
                app.registry.send_with_enter,
                locale.text("threads.queue.add"),
            ))
            .disabled(queue_disabled)
            .on_click(cx.listener(move |app, _, window, cx| {
                queue_reply(app, &r_queue, true, Some(window), cx);
            }));
        if let Some(tip) = full_tip {
            queue_btn = queue_btn.tooltip(format!(
                "{}\n{tip}",
                send_tooltip(
                    locale,
                    app.registry.send_with_enter,
                    locale.text("threads.queue.add")
                )
            ));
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
    let mut send_tip = send_tooltip(
        locale,
        app.registry.send_with_enter,
        locale.text("threads.send"),
    );
    let blocked_key = if !has_sup {
        Some("threads.unavailable")
    } else if budget_blocked {
        Some("threads.queue.paused_budget")
    } else if draft_empty {
        Some("error.empty_message")
    } else {
        None
    };
    if let Some(key) = blocked_key {
        send_tip.push('\n');
        send_tip.push_str(locale.text(key));
    }
    let send_btn = Button::new("thread-send-reply")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .tooltip(send_tip)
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
pub(super) fn render_reply_composer_card(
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
    let attachments_bar = render_composer_attachments(app, index, cx);
    let context_summary = render_context_summary(app, index, cx);
    let char_hint = render_char_limit_hint(draft_len, locale, cx);
    let model_selector = render_reply_model_selector(app, index, thread, cx);
    let effort_selector = render_reply_effort_selector(app, index, thread, cx);
    let agent_indicator = (!thread.is_direct_chat()).then(|| {
        let profile = app.projects[index]
            .screens
            .threads
            .cached_agents
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|p| p.id == thread.profile_id);
        let agent_tip = profile
            .map(|profile| {
                let capabilities = format_profile_capabilities(
                    profile,
                    app.projects[index].screens.threads.cached_policy.as_ref(),
                    locale,
                );
                if profile.description.is_empty() {
                    capabilities
                } else {
                    format!("{}\n{capabilities}", profile.description)
                }
            })
            .unwrap_or_else(|| thread.profile_name.clone());
        Button::new("thread-reply-agent")
            .debug_selector(|| "thread-reply-agent".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::ROBOT)
            .label(thread.profile_name.clone())
            .tooltip(agent_tip)
    });
    let location_indicator = Button::new("thread-reply-location")
        .debug_selector(|| "thread-reply-location".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::FOLDER)
        .label(
            locale
                .text(&format!("threads.location.{}", thread.location.key()))
                .to_owned(),
        );
    let in_plan =
        thread.chat_mode == ChatMode::Project && thread.permission_mode == PermissionMode::Plan;
    let plan_disabled = thread.status.is_active()
        || thread.archived
        || !matches!(
            thread.status,
            ThreadStatus::Idle | ThreadStatus::Interrupted
        )
        || app.projects[index].threads.is_none();
    let plan_locked_tip = thread
        .status
        .is_active()
        .then(|| locale.text("threads.plan.locked").to_owned());
    let plan_toggle = render_plan_toggle(
        "thread-reply-plan",
        in_plan,
        plan_disabled,
        plan_locked_tip,
        app.projects[index].root.clone(),
        locale,
        cx,
    );
    let chat_mode_pill = render_chat_mode_pill(
        "thread-reply-chat-mode",
        thread.chat_mode,
        plan_disabled,
        thread
            .status
            .is_active()
            .then(|| locale.text("threads.chat_mode.locked").to_owned()),
        app.projects[index].root.clone(),
        locale,
        cx,
    );
    let workflow_selector = render_reply_workflow_selector(app, index, thread, cx);
    let action_btn = render_reply_action_buttons(app, index, thread, cx);
    let usage_chip = app.projects[index]
        .screens
        .threads
        .cached_providers
        .as_deref()
        .and_then(|list| crate::ui::usage::chip(app, list, &thread.provider_id, cx));

    theme::composer_card(cx)
        .overflow_hidden()
        .when_some(attachments_bar, |card, bar| card.child(bar))
        .when_some(context_summary, |card, summary| card.child(summary))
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
                        .child(model_selector)
                        .when_some(effort_selector, |row, el| row.child(el))
                        .when_some(agent_indicator, |row, ind| row.child(ind))
                        .child(location_indicator)
                        .child(plan_toggle)
                        .when_some(chat_mode_pill, |row, pill| row.child(pill))
                        .child(workflow_selector)
                        .children(usage_chip),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when_some(char_hint, |row, hint| row.child(hint))
                        .child(action_btn),
                ),
        )
        .into_any_element()
}
