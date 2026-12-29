//! Chat composer card of the New Thread launcher.

use super::composer::{
    confirm_picker_selection, handle_composer_key, handle_enter_action, move_picker_selection,
    render_char_limit_hint, render_composer_attachments, render_file_picker_popover,
};
use super::context_picker::{render_context_picker, render_context_summary};
use super::inputs::{resolved_chat_effort, resolved_chat_target, send_tooltip};
use super::plan_card::{render_chat_mode_pill, render_plan_toggle};
use super::*;
use crate::theme::px;
use gpui_kit::component::tooltip::Tooltip;

pub(super) fn render_chat_launcher_composer(
    app: &mut SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();

    let providers_list = app.projects[index]
        .screens
        .threads
        .cached_providers
        .clone()
        .unwrap_or_default();
    let active_groups = providers::active_chat_models(&providers_list);
    let picked = resolved_chat_target(&app.projects[index].screens.threads, &app.registry);
    if let Some((ref pid, _, ref model)) = picked {
        app.projects[index].screens.threads.selected_provider = Some(pid.clone());
        app.projects[index].screens.threads.selected_model = Some(model.id.clone());
    }
    let picked_model = picked.as_ref().map(|(_, _, m)| m);
    let effort = resolved_chat_effort(
        &app.projects[index].screens.threads,
        &app.registry,
        picked_model,
    );
    let draft_plan_mode = app.projects[index].screens.threads.draft_plan_mode;
    let draft_chat_mode = app.projects[index].screens.threads.draft_chat_mode;
    let location = app.projects[index].screens.threads.location;
    let prompt_ready = !app.projects[index].screens.threads.prompt.trim().is_empty();
    let pending_start = app.projects[index].screens.threads.pending_start;
    let has_supervisor = app.projects[index].threads.is_some();
    let blocked_tip: Option<String> = if !has_supervisor {
        Some(locale.text("threads.unavailable").to_owned())
    } else if pending_start {
        Some(locale.text("threads.status.running").to_owned())
    } else if picked.is_none() {
        Some(locale.text("threads.composer.no_providers").to_owned())
    } else if !prompt_ready {
        Some(locale.text("error.empty_message").to_owned())
    } else {
        None
    };

    // Model selector across all active providers (grouped by provider)
    let model_label = picked
        .as_ref()
        .map(|(_, _, model)| model.display_name.clone())
        .unwrap_or_else(|| locale.text("threads.composer.model_default").to_owned());
    let current_pair = picked
        .as_ref()
        .map(|(pid, _, m)| (pid.clone(), m.id.clone()));
    let app_for_model = cx.entity().clone();
    let root_for_model = root.clone();
    let none_label = locale.text("common.none").to_owned();

    let model_selector = Button::new("thread-composer-model")
        .debug_selector(|| "thread-composer-model".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::PROVIDER)
        .label(model_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, window, cx| {
            if active_groups.is_empty() {
                return menu.label(none_label.clone());
            }
            let append_models =
                |mut target: gpui_kit::component::menu::PopupMenu,
                 group: &providers::ActiveProviderModels,
                 current_pair: &Option<(String, String)>,
                 app_for_model: &Entity<SaioApp>,
                 root_for_model: &std::path::PathBuf| {
                    for model in &group.models {
                        let h = app_for_model.clone();
                        let r = root_for_model.clone();
                        let pid = group.provider_id.clone();
                        let chosen = model.clone();
                        let checked = current_pair.as_ref().is_some_and(|(cp, cm)| {
                            cp == &group.provider_id && chosen.matches_model_id(cm)
                        });
                        target = target.item(
                            PopupMenuItem::new(model.display_name.clone())
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        let clamped = chosen.effective_effort(
                                            Some(app.registry.chat_effort)
                                                .filter(|e| *e != ReasoningEffort::Default),
                                        );
                                        if let Some(i) = app.entry_index(&r) {
                                            app.projects[i].screens.threads.selected_provider =
                                                Some(pid.clone());
                                            app.projects[i].screens.threads.selected_model =
                                                Some(chosen.id.clone());
                                            app.projects[i].screens.threads.selected_effort =
                                                clamped;
                                        }
                                        app.registry.chat_provider = Some(pid.clone());
                                        app.registry.chat_model = Some(chosen.id.clone());
                                        app.registry.save();
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    target.scrollable(true).max_h(gpui_kit::px(360.0))
                };

            if active_groups.len() == 1 {
                let group = &active_groups[0];
                menu = menu.label(group.provider_name.clone());
                return append_models(menu, group, &current_pair, &app_for_model, &root_for_model);
            }

            for group in &active_groups {
                let group = group.clone();
                let current_pair = current_pair.clone();
                let app_for_model = app_for_model.clone();
                let root_for_model = root_for_model.clone();
                let label = group.provider_name.clone();
                menu = menu.submenu(label, window, cx, move |sub, _, _| {
                    append_models(sub, &group, &current_pair, &app_for_model, &root_for_model)
                });
            }
            menu
        });

    // Reasoning effort selector — shown only when the selected model supports effort levels.
    let effort_selector = picked_model.and_then(|model| {
        let current = effort?;
        let supported = model.supported_efforts.clone();
        if supported.is_empty() {
            return None;
        }
        let effort_label = locale
            .text(&format!("threads.effort.{}", current.key()))
            .to_owned();
        let app_for_effort = cx.entity().clone();
        let root_for_effort = root.clone();
        Some(
            Button::new("thread-composer-effort")
                .debug_selector(|| "thread-composer-effort".into())
                .ghost()
                .xsmall()
                .icon(theme::icon::SPARKLES)
                .label(effort_label)
                .tooltip(locale.text("threads.composer.effort").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for &level in &supported {
                        let h = app_for_effort.clone();
                        let r = root_for_effort.clone();
                        let label = locale
                            .text(&format!("threads.effort.{}", level.key()))
                            .to_owned();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(current == level)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            app.projects[i].screens.threads.selected_effort =
                                                Some(level);
                                        }
                                        app.registry.chat_effort = level;
                                        app.registry.save();
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
    });

    // Location selector (Local default, Worktree explicit; disabled in SAIO assistant modes)
    let assistant_mode = draft_chat_mode.is_saio_assistant();
    let loc_label = locale
        .text(&format!(
            "threads.location.{}",
            if assistant_mode {
                ExecutionLocation::Local.key()
            } else {
                location.key()
            }
        ))
        .to_owned();
    let app_for_loc = cx.entity().clone();
    let root_for_loc = root.clone();
    let loc_selector = Button::new("thread-composer-location")
        .ghost()
        .xsmall()
        .icon(theme::icon::FOLDER)
        .label(loc_label)
        .dropdown_caret(!assistant_mode)
        .disabled(assistant_mode)
        .when(assistant_mode, |b| {
            b.tooltip(
                locale
                    .text("threads.chat_mode.location_readonly")
                    .to_owned(),
            )
        })
        .dropdown_menu(move |mut menu, _, _| {
            for loc in ExecutionLocation::ALL {
                let h = app_for_loc.clone();
                let r = root_for_loc.clone();
                let label = locale
                    .text(&format!("threads.location.{}", loc.key()))
                    .to_owned();
                let tip = locale
                    .text(match loc {
                        ExecutionLocation::Local => "threads.location.local_warning",
                        ExecutionLocation::Worktree => "threads.location.worktree_note",
                    })
                    .to_owned();
                menu = menu.item(
                    PopupMenuItem::element({
                        let label = label.clone();
                        move |_, _| {
                            let tip = tip.clone();
                            div().id(loc.key()).w_full().child(label.clone()).tooltip(
                                move |window, cx| Tooltip::new(tip.clone()).build(window, cx),
                            )
                        }
                    })
                    .accessibility_label(label)
                    .checked(location == loc)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.threads.location = loc;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    let plan_toggle = render_plan_toggle(
        "thread-composer-plan",
        draft_plan_mode && !assistant_mode,
        pending_start,
        pending_start.then(|| locale.text("threads.plan.locked").to_owned()),
        root.clone(),
        locale,
        cx,
    );
    let chat_mode_pill = render_chat_mode_pill(
        "thread-composer-chat-mode",
        draft_chat_mode,
        pending_start,
        pending_start.then(|| locale.text("threads.chat_mode.locked").to_owned()),
        root.clone(),
        locale,
        cx,
    );

    let root_send = root.clone();
    let mut send_tip = send_tooltip(
        locale,
        app.registry.send_with_enter,
        locale.text("threads.send"),
    );
    if let Some(reason) = &blocked_tip {
        send_tip.push('\n');
        send_tip.push_str(reason);
    }
    let send_button = Button::new("thread-composer-send")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .tooltip(send_tip)
        .disabled(blocked_tip.is_some())
        .on_click(cx.listener(move |app, _, window, cx| {
            send_new_thread(app, &root_send, Some(window), cx);
        }));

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
    let attachments_bar = render_composer_attachments(app, index, cx);
    let file_picker_popover = render_file_picker_popover(app, index, cx);
    let context_picker = render_context_picker(app, index, cx);
    let context_summary = render_context_summary(app, index, cx);
    let char_hint = render_char_limit_hint(prompt_len, locale, cx);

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
            if let Some(i) = app.entry_index(&r_down) {
                move_picker_selection(app, i, 1, cx);
            }
        }))
        .capture_action(cx.listener(move |app, _: &MoveUp, _, cx| {
            if let Some(i) = app.entry_index(&r_up) {
                move_picker_selection(app, i, -1, cx);
            }
        }))
        .capture_action(cx.listener(move |app, action: &InputEnter, window, cx| {
            if let Some(i) = app.entry_index(&r_enter) {
                handle_enter_action(app, i, action.secondary, action.shift, window, cx);
            }
        }))
        .capture_action(cx.listener(move |app, _: &IndentInline, window, cx| {
            if let Some(i) = app.entry_index(&r_tab) {
                confirm_picker_selection(app, i, window, cx);
            }
        }))
        .capture_action(cx.listener(move |app, _: &SubmitComposer, window, cx| {
            if let Some(i) = app.entry_index(&r_submit) {
                handle_enter_action(app, i, true, false, window, cx);
            }
        }))
        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            if let Some(i) = app.entry_index(&r_key) {
                handle_composer_key(app, i, event, window, cx);
            }
        }))
        .when_some(file_picker_popover, |col, pop| col.child(pop))
        .when_some(context_picker, |col, pop| col.child(pop))
        .child(
            theme::composer_card(cx)
                .overflow_hidden()
                .when_some(linked_banner, |card, banner| card.child(banner))
                .when_some(attachments_bar, |card, bar| card.child(bar))
                .when_some(context_summary, |card, summary| card.child(summary))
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
                                .child(model_selector)
                                .when_some(effort_selector, |row, el| row.child(el))
                                .child(loc_selector)
                                .child(plan_toggle)
                                .when_some(chat_mode_pill, |row, pill| row.child(pill)),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .when_some(char_hint, |row, hint| row.child(hint))
                                .child(send_button),
                        ),
                ),
        )
        .into_any_element()
}
