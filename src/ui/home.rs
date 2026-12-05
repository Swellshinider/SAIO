//! Project Home: Antigravity-style centered composer to start a workflow run from a quick prompt
//! (creating a task on the fly) or an existing task, alongside compact shortcuts to recent runs
//! and open tasks. Structured so interactive Threads (ADR-0014/0015) slot directly into this space.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{error_text, runs};
use crate::app::{Mode, ProjectEntry, SaioApp, SettingsTab, Tab};
use crate::model::{Priority, RunStatus, Task, TaskInput, TaskStatus, WorkflowDefinition};
use crate::run::Runner;
use crate::theme::{self, Tone};

#[derive(Default)]
pub struct State {
    prompt: String,
    /// `None` creates a new task from `prompt`; `Some(id)` runs an existing task.
    selected_task: Option<String>,
    selected_flow: Option<String>,
    prompt_input: Option<(Entity<TextareaState>, Subscription)>,
    cached_tasks: Option<Vec<Task>>,
    cached_flows: Option<(Vec<WorkflowDefinition>, usize)>,
}

impl State {
    pub fn refresh(&mut self) {
        self.cached_tasks = None;
        self.cached_flows = None;
    }

    pub fn load_task(&mut self, task_id: String) {
        self.selected_task = Some(task_id);
    }

    pub fn invalidate_input(&mut self) {
        self.prompt_input = None;
    }

    #[cfg(test)]
    pub fn set_prompt_for_test(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
        self.selected_task = None;
    }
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

fn ensure_data(app: &mut SaioApp, index: usize) {
    let needs_tasks = app.projects[index].screens.home.cached_tasks.is_none();
    let needs_flows = app.projects[index].screens.home.cached_flows.is_none();
    if !needs_tasks && !needs_flows {
        return;
    }
    let (tasks, flows) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return;
        };
        let tasks = if needs_tasks {
            Some(ws.store.tasks().unwrap_or_default())
        } else {
            None
        };
        let flows = if needs_flows {
            Some(
                runs::startable_flows(&ws.store)
                    .map(|(ok, hidden)| (ok, hidden.len()))
                    .unwrap_or_default(),
            )
        } else {
            None
        };
        (tasks, flows)
    };
    let home = &mut app.projects[index].screens.home;
    if let Some(tasks) = tasks {
        home.cached_tasks = Some(tasks);
    }
    if let Some(flows) = flows {
        home.cached_flows = Some(flows);
    }
}

fn ensure_prompt_input(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.home.prompt_input.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let placeholder = app.locale.text("nav.home.placeholder").to_owned();
    let initial = app.projects[index].screens.home.prompt.clone();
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
            app.projects[i].screens.home.prompt = input.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.projects[index].screens.home.prompt_input = Some((entity, sub));
}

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
        let home = &app.projects[index].screens.home;
        let flows: Vec<(String, String)> = home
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
        let picked = runs::pick(&home.selected_flow, &flows);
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

    let selected_task = app.projects[index].screens.home.selected_task.clone();
    let prompt_text = app.projects[index].screens.home.prompt.clone();

    let (task_id, created_task) = match selected_task {
        Some(id) => (id, None),
        None => {
            let Some((title, description)) = parse_prompt(&prompt_text) else {
                app.toasts
                    .push(app.locale.text("nav.home.empty_prompt"), Tone::Warning);
                cx.notify();
                return false;
            };
            let Mode::Project(ws) = &app.projects[index].mode else {
                return false;
            };
            if let Some(reason) = runs::check_flow_start(&ws.store, &flow_id) {
                let message = reason.text(app.locale);
                app.projects[index].screens.home.refresh();
                app.toasts.push(message, Tone::Danger);
                cx.notify();
                return false;
            }
            match ws.store.create_task(TaskInput {
                title,
                description,
                acceptance_criteria: Vec::new(),
                priority: Priority::Medium,
                labels: Vec::new(),
            }) {
                Ok(task) => (task.id.clone(), Some(task.id)),
                Err(err) => {
                    app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    cx.notify();
                    return false;
                }
            }
        }
    };

    let start_outcome = {
        let ProjectEntry {
            mode: Mode::Project(ws),
            runner,
            ..
        } = &app.projects[index]
        else {
            return false;
        };
        if let Some(reason) = runs::check_start(&ws.store, &task_id, &flow_id) {
            Err(reason.text(app.locale))
        } else if let Some(runner) = runner {
            runner
                .start(&task_id, &flow_id)
                .map_err(|err| error_text(app.locale, &err))
        } else {
            Err(app.locale.text("runs.start.unavailable").to_owned())
        }
    };

    match start_outcome {
        Ok(()) => {
            app.projects[index].screens.home.prompt.clear();
            app.projects[index].screens.home.selected_task = None;
            app.projects[index].screens.home.refresh();
            app.projects[index].screens.tasks.refresh();
            if let (Some(window), Some(input)) = (
                window,
                app.projects[index]
                    .screens
                    .home
                    .prompt_input
                    .as_ref()
                    .map(|(e, _)| e.clone()),
            ) {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            app.refresh_project_summary(root);
            app.open_runs_following(root);
            cx.notify();
            true
        }
        Err(message) => {
            if let (Some(created_id), Mode::Project(ws)) = (created_task, &app.projects[index].mode)
            {
                let _ = ws.store.delete_task(&created_id);
            }
            app.projects[index].screens.home.refresh();
            app.projects[index].screens.tasks.refresh();
            app.refresh_project_summary(root);
            app.toasts.push(message, Tone::Danger);
            cx.notify();
            false
        }
    }
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_data(app, index);
    ensure_prompt_input(app, index, window, cx);

    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let project_name = app.projects[index].name();
    let project_path = root.display().to_string();
    let live = app.projects[index].live;
    let starting = app.projects[index]
        .runner
        .as_ref()
        .is_some_and(Runner::starting);
    let has_runner = app.projects[index].runner.is_some();
    let busy = live || starting;

    let (tasks, flows, hidden_flows) = {
        let home = &app.projects[index].screens.home;
        let tasks = home.cached_tasks.clone().unwrap_or_default();
        let (flows, hidden) = home.cached_flows.clone().unwrap_or_default();
        (tasks, flows, hidden)
    };

    let startable_tasks: Vec<Task> = tasks
        .iter()
        .filter(|t| runs::startable(t))
        .cloned()
        .collect();
    let flow_options: Vec<(String, String)> = flows
        .iter()
        .map(|f| (f.id.clone(), f.name.clone()))
        .collect();

    // Keep selected task & workflow valid.
    let selected_task_obj = app.projects[index]
        .screens
        .home
        .selected_task
        .as_ref()
        .and_then(|id| startable_tasks.iter().find(|t| &t.id == id).cloned());
    if selected_task_obj.is_none() {
        app.projects[index].screens.home.selected_task = None;
    }

    let flow_idx = runs::pick(
        &app.projects[index].screens.home.selected_flow,
        &flow_options,
    );
    let picked_flow = flow_options.get(flow_idx).cloned();
    if let Some((ref id, _)) = picked_flow {
        app.projects[index].screens.home.selected_flow = Some(id.clone());
    }

    let prompt_ready = selected_task_obj.is_some()
        || parse_prompt(&app.projects[index].screens.home.prompt).is_some();

    let blocked_tip: Option<String> = if !has_runner {
        Some(locale.text("runs.start.unavailable").to_owned())
    } else if busy {
        Some(locale.text("runs.start.busy").to_owned())
    } else if picked_flow.is_none() {
        Some(locale.text("runs.start.no_flows").to_owned())
    } else if !prompt_ready {
        Some(locale.text("nav.home.empty_prompt").to_owned())
    } else {
        None
    };

    let prompt_input = app.projects[index]
        .screens
        .home
        .prompt_input
        .as_ref()
        .map(|(entity, _)| entity.clone());

    // Task selector pill in composer toolbar.
    let task_pill_label = selected_task_obj
        .as_ref()
        .map(|t| t.title.clone())
        .unwrap_or_else(|| locale.text("nav.home.new_task").to_owned());
    let task_menu_items: Vec<(String, String)> = startable_tasks
        .iter()
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();
    let current_task_id = selected_task_obj.as_ref().map(|t| t.id.clone());
    let app_for_task = cx.entity().clone();
    let root_for_task = root.clone();
    let new_task_label = locale.text("nav.home.new_task").to_owned();

    let task_selector = Button::new("home-composer-task")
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
                                app.projects[i].screens.home.selected_task = None;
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
                                    app.projects[i].screens.home.selected_task = Some(id.clone());
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Workflow selector pill in composer toolbar.
    let flow_pill_label = picked_flow
        .as_ref()
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| locale.text("nav.home.workflow_label").to_owned());
    let current_flow_id = picked_flow.as_ref().map(|(id, _)| id.clone());
    let app_for_flow = cx.entity().clone();
    let root_for_flow = root.clone();
    let flow_menu_items = flow_options.clone();
    let no_flows_label = locale.text("common.none").to_owned();

    let flow_selector = Button::new("home-composer-flow")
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
                                    app.projects[i].screens.home.selected_flow = Some(id.clone());
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let root_launch = root.clone();
    let mut run_button = Button::new("home-composer-start")
        .primary()
        .small()
        .icon(theme::icon::ARROW_UP)
        .label(locale.text("nav.home.start").to_owned())
        .disabled(blocked_tip.is_some())
        .on_click(cx.listener(move |app, _, window, cx| {
            launch_from_composer(app, &root_launch, Some(window), cx);
        }));
    if let Some(tip) = blocked_tip {
        run_button = run_button.tooltip(tip);
    }

    // Composer body: either selected existing task preview or clean prompt textarea.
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
                        Button::new("home-clear-task")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_clear) {
                                    app.projects[i].screens.home.selected_task = None;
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

    let composer = theme::composer_card(cx)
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
                .child(run_button),
        );

    // Contextual banners below composer.
    let active_banner = busy.then(|| {
        let r_open = root.clone();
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
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Spinner::new().xsmall())
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.secondary)
                            .child(locale.text("nav.home.active_run_notice").to_owned()),
                    ),
            )
            .child(
                Button::new("home-open-active-run")
                    .ghost()
                    .xsmall()
                    .label(locale.text("nav.home.open_active_run").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_active_run(r_open.clone(), cx);
                    })),
            )
    });

    let no_flows_banner = flow_options.is_empty().then(|| {
        let r_wf = root.clone();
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
                Button::new("home-open-workflows")
                    .ghost()
                    .xsmall()
                    .label(locale.text("nav.home.open_workflows").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_wf) {
                            app.projects[i].tab = Tab::Settings;
                            app.projects[i].settings_tab = SettingsTab::Workflows;
                            cx.notify();
                        }
                    })),
            )
    });

    // Quick context columns below composer: Recent runs + Open tasks.
    let recent_runs = app.projects[index].sidebar_runs.clone();
    let recent_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.muted)
                .child(locale.text("nav.home.recent_runs").to_owned()),
        )
        .when(recent_runs.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("nav.no_runs_yet").to_owned()),
            )
        })
        .children(
            recent_runs
                .into_iter()
                .take(4)
                .enumerate()
                .map(|(idx, run)| {
                    let r_run = root.clone();
                    let run_id = run.id.clone();
                    let tone = runs::run_tone(run.status);
                    let indicator: AnyElement = if run.status == RunStatus::Running {
                        Spinner::new().xsmall().into_any_element()
                    } else {
                        theme::status_dot(tone, cx).into_any_element()
                    };
                    h_flex()
                        .id(("home-recent-run", idx))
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
                            app.open_run(r_run.clone(), run_id.clone(), cx);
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
                                        .child(run.task_title),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .flex_shrink_0()
                                .child(runs::format_money(run.cost_usd)),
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
                        .child(locale.text("nav.home.open_tasks").to_owned()),
                )
                .child(
                    Button::new("home-view-board")
                        .ghost()
                        .xsmall()
                        .label(locale.text("nav.home.view_board").to_owned())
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
                    .child(locale.text("nav.home.no_open_tasks").to_owned()),
            )
        })
        .children(
            startable_tasks
                .into_iter()
                .take(4)
                .enumerate()
                .map(|(idx, task)| {
                    let r_pick = root.clone();
                    let tid = task.id.clone();
                    let dot_tone = match task.status {
                        TaskStatus::Open => Tone::Neutral,
                        TaskStatus::InProgress => Tone::Info,
                        TaskStatus::Blocked => Tone::Danger,
                        TaskStatus::Done => Tone::Success,
                    };
                    h_flex()
                        .id(("home-open-task", idx))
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
                            if let Some(i) = app.entry_index(&r_pick) {
                                app.projects[i].screens.home.load_task(tid.clone());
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

    let hidden_note = (hidden_flows > 0 && !flow_options.is_empty()).then(|| {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.format("runs.start.hidden", &[("count", &hidden_flows.to_string())]))
    });

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .items_center()
        .px(px(32.0))
        .py(px(48.0))
        .child(
            v_flex()
                .w_full()
                .max_w(px(740.0))
                .gap(px(20.0))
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
                .child(composer)
                .when_some(active_banner, |col, banner| col.child(banner))
                .when_some(no_flows_banner, |col, banner| col.child(banner))
                .when_some(hidden_note, |col, note| col.child(note))
                .child(
                    div().pt(px(8.0)).child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(px(20.0))
                            .child(recent_col)
                            .child(tasks_col),
                    ),
                ),
        )
        .child(div().h(px(24.0)))
        .into_any_element()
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
}
