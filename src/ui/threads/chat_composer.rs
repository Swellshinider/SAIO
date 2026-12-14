//! Chat composer card of the New Thread launcher.

use super::composer::{
    confirm_picker_selection, handle_composer_key, handle_enter_action, move_picker_selection,
    render_char_limit_hint, render_composer_attachments, render_file_picker_popover,
};
use super::context_picker::{render_context_picker, render_context_summary};
use super::inputs::{profile_block_reason, resolved_profile, send_tooltip};
use super::*;
use crate::theme::px;
use gpui_kit::component::tooltip::Tooltip;

pub(super) fn render_chat_launcher_composer(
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
    let effective_mode = picked
        .as_ref()
        .map_or(PermissionMode::ReadOnly, PermissionMode::default_for);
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
    let agent_items: Vec<(String, String)> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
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
            for (aid, name) in &agent_items {
                let h = app_for_agent.clone();
                let r = root_for_agent.clone();
                let id = aid.clone();
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(current_pid.as_deref() == Some(aid.as_str()))
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.threads.selected_profile =
                                        Some(id.clone());
                                    app.projects[i].screens.threads.model_override = None;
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
        .debug_selector(|| "thread-composer-model".into())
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
                                .child(agent_selector)
                                .child(loc_selector)
                                .children(guide_selector),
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
        .when_some(guide_stage_preview, |col, preview| col.child(preview))
        .when_some(guide_empty_hint, |col, hint| col.child(hint))
        .when_some(shell_disabled_hint, |col, hint| col.child(hint))
        .into_any_element()
}
