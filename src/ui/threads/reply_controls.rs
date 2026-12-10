//! Reply composer selectors, action buttons, and composer card.

use super::actions::{send_reply, start_guide_in_thread};
use super::composer::{render_attach_button, render_char_limit_hint, render_composer_attachments};
use super::guide_stage::guide_is_active;
use super::inputs::primary_enter_label;
use super::inspector::render_reply_skills_selector;
use super::instructions_context::render_reply_instructions_selector;
use super::*;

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
    let instructions_selector = render_reply_instructions_selector(app, index, thread, cx);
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
                        .children(instructions_selector)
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
