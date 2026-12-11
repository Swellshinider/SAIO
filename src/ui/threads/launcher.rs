//! New Thread / Quick Workflow launcher and its workflow composer.

use super::chat_composer::render_chat_launcher_composer;
use super::inputs::{is_primary_enter, primary_enter_label};
use super::*;

// ---- New Thread / Quick Workflow Launcher ----------------------------------

fn project_path_label(root: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| root.strip_prefix(home).ok()) {
        Some(relative) if relative.as_os_str().is_empty() => "~".into(),
        Some(relative) => Path::new("~").join(relative).display().to_string(),
        None => root.display().to_string(),
    }
}

pub(super) fn render_new_thread_launcher(
    app: &mut SaioApp,
    index: usize,
    _window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let project_name = app.projects[index].name();
    let project_path = project_path_label(&root, std::env::home_dir().as_deref());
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

#[cfg(test)]
mod tests {
    use super::project_path_label;
    use std::path::Path;

    #[test]
    fn project_path_abbreviates_only_the_home_directory_prefix() {
        let home = Path::new("C:/Users/operator");
        let project = home.join("Projects").join("SAIO");
        assert_eq!(
            project_path_label(&project, Some(home)),
            Path::new("~")
                .join("Projects")
                .join("SAIO")
                .display()
                .to_string()
        );
        assert_eq!(project_path_label(home, Some(home)), "~");
        for root in [
            Path::new("C:/Users/operator-other/SAIO"),
            Path::new("D:/Projects/SAIO"),
        ] {
            assert_eq!(
                project_path_label(root, Some(home)),
                root.display().to_string()
            );
        }
        assert_eq!(
            project_path_label(&project, None),
            project.display().to_string()
        );
    }
}
