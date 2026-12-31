//! Tasks: a 4-column Kanban board with GPUI native drag-and-drop and a slide-in detail/edit
//! drawer. Drag a card to another column, or open it and pick a status, to move it.

use crate::theme::px;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{Ctx, error_text, runs, threads, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{Priority, Task, TaskInput, TaskStatus, Thread};
use crate::run::RunTaskSource;
use crate::theme::{self, Tone};

mod actions;
mod board;
mod detail;
mod form;
#[cfg(test)]
mod tests;

#[cfg(test)]
use actions::move_to;
use actions::{
    date, ensure_form_inputs, filtered, group, label, move_task_action, open_task, priority_tone,
    run_blocked, run_info, save_form_action, split_labels, start_run, status_tone,
};
use board::{render_board, render_filters};
pub(crate) use detail::render_confirm;
use detail::render_detail_drawer;
use form::render_form_drawer;

const COLUMN_MIN: f32 = 248.0;
const COLUMN_GAP: f32 = 12.0;

#[derive(Clone, Debug)]
struct DraggedTask {
    id: String,
    title: String,
    priority: Priority,
}

struct DragPreview {
    title: String,
    priority: Priority,
    priority_label: String,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = theme::surfaces(cx);
        v_flex()
            .w(px(240.0))
            .p(px(12.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.elevated)
            .border_2()
            .border_color(s.accent)
            .shadow_xl()
            .opacity(0.92)
            .gap(px(6.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .truncate()
                    .child(self.title.clone()),
            )
            .child(theme::badge(
                priority_tone(self.priority),
                self.priority_label.clone(),
                cx,
            ))
    }
}

struct FormInputs {
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    criteria: Entity<TextareaState>,
    labels: Entity<InputState>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    /// Cached list; `None` after a write so it is read again.
    tasks: Option<Vec<Task>>,
    /// What the board is narrowed to: text of a title or a label, and a priority.
    query: String,
    priority: Option<Priority>,
    search_input: Option<(Entity<InputState>, Subscription)>,
    /// The task whose detail drawer is open.
    selected: Option<String>,
    /// The delete confirmation of the open task is showing.
    confirm_delete: bool,
    form: Option<Form>,
    inputs: Option<FormInputs>,
    /// What the Run button offers. Read when a task opens and again after a run changes.
    run: Option<RunInfo>,
    /// The workflow picked for the Run button.
    flow: Option<String>,
    /// Dismissible run-start refusal shown on the Tasks screen / detail drawer.
    problem: Option<runs::Refusal>,
    /// A run was started from here without a thread: the shell shows the Automations screen.
    pub go_to_runs: bool,
    /// A run was started from here into a new linked thread: the shell follows it in Threads.
    pub go_to_threads: bool,
}

impl State {
    /// A run changed, and with it the status of its task. Read the board again.
    pub fn refresh(&mut self) {
        self.tasks = None;
        self.run = None;
    }

    /// The placeholder follows the language, so the search field is made again.
    pub fn invalidate_inputs(&mut self) {
        self.search_input = None;
    }

    pub fn select_task(&mut self, id: String) {
        open_task(self, id);
        self.tasks = None;
    }

    pub fn open_new(&mut self) {
        self.form = Some(Form::new());
        self.inputs = None;
    }

    /// Closes one layer of overlay on Escape: form -> delete confirmation -> detail drawer.
    pub fn dismiss_overlay(&mut self) -> bool {
        if self.form.is_some() {
            self.form = None;
            self.inputs = None;
            true
        } else if self.confirm_delete {
            self.confirm_delete = false;
            true
        } else if self.selected.is_some() {
            self.selected = None;
            true
        } else {
            false
        }
    }
}

struct RunInfo {
    flows: Vec<(String, String)>,
    active: bool,
    linked_threads: Vec<Thread>,
}

struct Form {
    id: Option<String>,
    title: String,
    description: String,
    criteria: String,
    priority: Priority,
    labels: String,
}

impl Form {
    fn new() -> Self {
        Self {
            id: None,
            title: String::new(),
            description: String::new(),
            criteria: String::new(),
            priority: Priority::Medium,
            labels: String::new(),
        }
    }

    fn from_task(task: &Task) -> Self {
        Self {
            id: Some(task.id.clone()),
            title: task.title.clone(),
            description: task.description.clone(),
            criteria: widgets::join(&task.acceptance_criteria),
            priority: task.priority,
            labels: task.labels.join(", "),
        }
    }

    fn to_input(&self) -> TaskInput {
        TaskInput {
            title: self.title.clone(),
            description: self.description.clone(),
            acceptance_criteria: widgets::lines(&self.criteria),
            priority: self.priority,
            labels: split_labels(&self.labels),
        }
    }
}

// ---- Render ----------------------------------------------------------------

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();

    // Ensure cached tasks loaded.
    if app.projects[index].screens.tasks.tasks.is_none() {
        let loaded = {
            let Mode::Project(ws) = &app.projects[index].mode else {
                return div().into_any_element();
            };
            ws.store.tasks()
        };
        let list = match loaded {
            Ok(list) => list,
            Err(err) => {
                app.toasts.push(error_text(locale, &err), Tone::Danger);
                Vec::new()
            }
        };
        app.projects[index].screens.tasks.tasks = Some(list);
    }

    let tasks: Vec<Task> = app.projects[index]
        .screens
        .tasks
        .tasks
        .clone()
        .unwrap_or_default();

    // Validate selected task still exists and populate RunInfo if detail open.
    let selected_task: Option<Task> = app.projects[index]
        .screens
        .tasks
        .selected
        .as_ref()
        .and_then(|id| tasks.iter().find(|t| &t.id == id).cloned());
    match &selected_task {
        None => {
            app.projects[index].screens.tasks.selected = None;
        }
        Some(task) if app.projects[index].screens.tasks.run.is_none() => {
            let task_id = task.id.clone();
            let app_store = app.app_store.as_ref();
            let ProjectEntry {
                root: entry_root,
                runner,
                mode: Mode::Project(ws),
                screens,
                ..
            } = &mut app.projects[index]
            else {
                return div().into_any_element();
            };
            let mut ctx = Ctx {
                ws,
                app_store,
                locale: app.locale,
                toasts: &mut app.toasts,
                root: entry_root,
                runner: runner.as_ref(),
            };
            screens.tasks.run = Some(run_info(&mut ctx, &task_id));
        }
        Some(_) => {}
    }

    if app.projects[index].screens.tasks.form.is_some() {
        ensure_form_inputs(app, index, window, cx);
    }

    let r_new = root.to_path_buf();
    let header = h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(16.0))
        .child(
            v_flex()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(21.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("nav.tasks").to_owned()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(s.muted)
                        .child(locale.text("tasks.subtitle").to_owned()),
                ),
        )
        .child(
            Button::new("tasks-new")
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(locale.text("tasks.new").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_new) {
                        app.projects[i].screens.tasks.open_new();
                        cx.notify();
                    }
                })),
        );

    let filters = (!tasks.is_empty()).then(|| render_filters(app, index, &root, window, cx));
    let state = &app.projects[index].screens.tasks;
    let filtering = !state.query.trim().is_empty() || state.priority.is_some();
    let none = tasks.is_empty();
    let shown = filtered(tasks, &state.query, state.priority);

    let board_area: AnyElement = if none {
        theme::empty_state(
            theme::icon::CHECK_CIRCLE,
            locale.text("tasks.empty.title").to_owned(),
            locale.text("tasks.empty.body").to_owned(),
            None,
            cx,
        )
        .into_any_element()
    } else {
        render_board(&shown, filtering, &root, locale, cx).into_any_element()
    };

    let drawer: Option<AnyElement> = if app.projects[index].screens.tasks.form.is_some() {
        Some(render_form_drawer(app, index, &root, cx))
    } else {
        selected_task
            .as_ref()
            .map(|task| render_detail_drawer(app, index, &root, task, cx))
    };

    let problem = app.projects[index].screens.tasks.problem.clone();
    let r_dismiss = root.to_path_buf();

    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .size_full()
                .px(px(32.0))
                .py(px(24.0))
                .gap(px(theme::SECTION_GAP))
                .child(header)
                .when_some(problem, |col, refusal| {
                    col.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(theme::notice(
                                Tone::Danger,
                                refusal.text(locale),
                                cx,
                            )))
                            .child(
                                Button::new("tasks-dismiss-problem")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("runs.dismiss").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_dismiss) {
                                            app.projects[i].screens.tasks.problem = None;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                })
                .children(filters)
                .child(div().flex_1().min_h_0().w_full().child(board_area)),
        )
        .when_some(drawer, |wrap, sheet| wrap.child(sheet))
        .into_any_element()
}
