//! Tasks: a 4-column Kanban board with GPUI native drag-and-drop and a slide-in detail/edit
//! drawer. Drag a card to another column, or open it and pick a status, to move it.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Ctx, error_text, runs, threads, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{ExecutionLocation, Priority, Task, TaskInput, TaskStatus, Thread};
use crate::run::{RunTaskSource, RunThreadTarget};
use crate::theme::{self, Tone};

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
    /// The task whose detail drawer is open.
    selected: Option<String>,
    /// The delete confirmation is showing in the detail drawer.
    confirm_delete: bool,
    form: Option<Form>,
    inputs: Option<FormInputs>,
    /// What the Run button offers. Read when a task opens and again after a run changes.
    run: Option<RunInfo>,
    /// The workflow picked for the Run button.
    flow: Option<String>,
    /// A run was started from here without a thread: the shell shows the Runs screen.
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

// ---- Pure logic ------------------------------------------------------------

fn group(tasks: &[Task]) -> Vec<Vec<&Task>> {
    TaskStatus::ALL
        .iter()
        .map(|status| tasks.iter().filter(|t| t.status == *status).collect())
        .collect()
}

fn move_to(current: TaskStatus, target: TaskStatus) -> Option<TaskStatus> {
    (current != target).then_some(target)
}

fn split_labels(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .collect()
}

fn date(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

fn label(locale: Locale, prefix: &str, key: &str) -> String {
    locale.text(&format!("{prefix}.{key}")).to_owned()
}

fn priority_tone(priority: Priority) -> Tone {
    match priority {
        Priority::Low | Priority::Medium => Tone::Neutral,
        Priority::High => Tone::Warning,
        Priority::Critical => Tone::Danger,
    }
}

fn status_tone(status: TaskStatus) -> Tone {
    match status {
        TaskStatus::Open => Tone::Neutral,
        TaskStatus::InProgress => Tone::Info,
        TaskStatus::Blocked => Tone::Danger,
        TaskStatus::Done => Tone::Success,
    }
}

fn open_task(state: &mut State, id: String) {
    state.selected = Some(id);
    state.confirm_delete = false;
    state.run = None;
}

fn start_run(state: &mut State, cx: &mut Ctx, task_id: &str, flow_id: &str) -> bool {
    if let Some(reason) = runs::check_start(&cx.ws.store, task_id, flow_id) {
        cx.toasts.push(reason.text(cx.locale), Tone::Danger);
        state.run = None;
        state.flow = None;
        return true;
    }
    let target = runs::preferred_thread_profile(&cx.ws.store, flow_id).map(|profile_id| {
        RunThreadTarget::New {
            profile_id,
            title: None,
            location: ExecutionLocation::Worktree,
        }
    });
    let opens_thread = target.is_some();
    let started = match cx.runner {
        Some(runner) => {
            runner.start_for_thread(RunTaskSource::Existing(task_id.to_owned()), flow_id, target)
        }
        None => Err(Error::Validation("invalid_state")),
    };
    match started {
        Ok(()) => {
            state.selected = None;
            if opens_thread {
                state.go_to_threads = true;
            } else {
                state.go_to_runs = true;
            }
        }
        Err(error) => cx.fail(&error),
    }
    false
}

fn run_info(cx: &mut Ctx, task_id: &str) -> RunInfo {
    let flows = cx
        .handle(runs::startable_flows(&cx.ws.store))
        .map(|(flows, _)| flows.into_iter().map(|f| (f.id, f.name)).collect())
        .unwrap_or_default();
    let active = cx
        .handle(cx.ws.store.active_run())
        .is_some_and(|run| run.is_some());
    let linked_threads = cx.ws.store.threads_for_task(task_id).unwrap_or_default();
    RunInfo {
        flows,
        active,
        linked_threads,
    }
}

fn run_blocked(cx: &Ctx, task: &Task, run: &RunInfo) -> Option<&'static str> {
    if cx.runner.is_none() {
        Some("runs.start.unavailable")
    } else if run.active || cx.runner.is_some_and(|r| r.starting()) {
        Some("runs.start.busy")
    } else if !runs::startable(task) {
        Some("runs.task.done")
    } else if run.flows.is_empty() {
        Some("runs.task.no_workflow")
    } else {
        None
    }
}

fn save_form_action(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let ProjectEntry {
        mode: Mode::Project(ws),
        screens,
        ..
    } = &mut app.projects[i]
    else {
        return;
    };
    let Some(form) = &screens.tasks.form else {
        return;
    };
    let saved = match &form.id {
        Some(id) => ws.store.update_task(id, form.to_input()),
        None => ws.store.create_task(form.to_input()),
    };
    match saved {
        Ok(_) => {
            app.toasts
                .push(app.locale.text("common.saved"), Tone::Success);
            screens.tasks.form = None;
            screens.tasks.inputs = None;
            screens.tasks.tasks = None;
            screens.threads.refresh();
            app.refresh_project_summary(root);
        }
        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
    }
    cx.notify();
}

fn move_task_action(
    app: &mut SaioApp,
    root: &Path,
    task_id: &str,
    target: TaskStatus,
    cx: &mut Context<SaioApp>,
) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let ProjectEntry {
        mode: Mode::Project(ws),
        screens,
        ..
    } = &mut app.projects[i]
    else {
        return;
    };
    let current = screens
        .tasks
        .tasks
        .as_ref()
        .and_then(|list| list.iter().find(|t| t.id == task_id))
        .map(|t| t.status)
        .or_else(|| {
            ws.store
                .tasks()
                .ok()?
                .into_iter()
                .find(|t| t.id == task_id)
                .map(|t| t.status)
        });
    if let Some(status) = current.and_then(|c| move_to(c, target)) {
        match ws.store.set_task_status(task_id, status) {
            Ok(_) => {
                screens.tasks.tasks = None;
                screens.threads.refresh();
                app.refresh_project_summary(root);
            }
            Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
        }
        cx.notify();
    }
}

fn ensure_form_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.tasks.inputs.is_some() {
        return;
    }
    let Some(form) = &app.projects[index].screens.tasks.form else {
        return;
    };
    let root = app.projects[index].root.clone();
    let title = cx.new(|cx| InputState::new(window, cx).default_value(form.title.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(form.description.clone()));
    let criteria = cx.new(|cx| TextareaState::new(window, cx).default_value(form.criteria.clone()));
    let labels = cx.new(|cx| InputState::new(window, cx).default_value(form.labels.clone()));

    let mut subs = Vec::new();
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &title,
            window,
            move |app, inp, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    if let Some(i) = app.entry_index(&r)
                        && let Some(form) = &mut app.projects[i].screens.tasks.form
                    {
                        form.title = inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    save_form_action(app, &r, cx);
                }
                _ => {}
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &description,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.description = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &criteria,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.criteria = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root;
        subs.push(
            cx.subscribe_in(&labels, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.labels = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }

    title.update(cx, |s, cx| s.focus(window, cx));
    app.projects[index].screens.tasks.inputs = Some(FormInputs {
        title,
        description,
        criteria,
        labels,
        _subs: subs,
    });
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

    let board_area: AnyElement = if tasks.is_empty() {
        theme::empty_state(
            theme::icon::CHECK_CIRCLE,
            locale.text("tasks.empty.title").to_owned(),
            locale.text("tasks.empty.body").to_owned(),
            None,
            cx,
        )
        .into_any_element()
    } else {
        render_board(&tasks, &root, locale, cx).into_any_element()
    };

    let drawer: Option<AnyElement> = if app.projects[index].screens.tasks.form.is_some() {
        Some(render_form_drawer(app, index, &root, cx))
    } else {
        selected_task
            .as_ref()
            .map(|task| render_detail_drawer(app, index, &root, task, cx))
    };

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
                .child(div().flex_1().min_h_0().w_full().child(board_area)),
        )
        .when_some(drawer, |wrap, sheet| wrap.child(sheet))
        .into_any_element()
}

fn render_board(
    tasks: &[Task],
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> impl IntoElement {
    let groups = group(tasks);
    let s = theme::surfaces(cx);

    h_flex()
        .id("tasks-kanban-board")
        .size_full()
        .overflow_x_scrollbar()
        .items_stretch()
        .gap(px(COLUMN_GAP))
        .children(TaskStatus::ALL.into_iter().zip(groups).enumerate().map(
            |(col_idx, (status, cards))| {
                let r_drop = root.to_path_buf();
                let accent = s.accent;
                let accent_soft = s.accent_soft;

                v_flex()
                    .id(("task-col", col_idx))
                    .flex_1()
                    .min_w(px(COLUMN_MIN))
                    .h_full()
                    .p(px(12.0))
                    .rounded(px(theme::CARD_RADIUS))
                    .bg(s.sidebar)
                    .border_1()
                    .border_color(s.border)
                    .gap(px(10.0))
                    .drag_over::<DraggedTask>(move |style, _, _, _| {
                        style.bg(accent_soft).border_2().border_color(accent)
                    })
                    .on_drop::<DraggedTask>(cx.listener(
                        move |app, dragged: &DraggedTask, _, cx| {
                            move_task_action(app, &r_drop, &dragged.id, status, cx);
                        },
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .px(px(2.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(theme::status_dot(status_tone(status), cx))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(s.text)
                                            .child(label(locale, "tasks.status", status.key())),
                                    ),
                            )
                            .child(theme::chip(cards.len().to_string(), cx)),
                    )
                    .child(
                        v_flex()
                            .id(("task-col-scroll", col_idx))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scrollbar()
                            .gap(px(8.0))
                            .when(cards.is_empty(), |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .py(px(20.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_dashed()
                                        .border_color(s.border_strong)
                                        .text_center()
                                        .text_xs()
                                        .text_color(s.muted)
                                        .child(locale.text("tasks.column_empty").to_owned()),
                                )
                            })
                            .children(
                                cards
                                    .into_iter()
                                    .map(|task| render_card(task, root, locale, cx)),
                            ),
                    )
            },
        ))
}

fn render_card(
    task: &Task,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let task_id = task.id.clone();
    let r_open = root.to_path_buf();
    let drag_payload = DraggedTask {
        id: task.id.clone(),
        title: task.title.clone(),
        priority: task.priority,
    };
    let priority_text = label(locale, "tasks.priority", task.priority.key());
    let desc = task.description.trim();
    let desc_preview = if desc.chars().count() > 110 {
        let cut: String = desc.chars().take(110).collect();
        format!("{cut}…")
    } else {
        desc.to_owned()
    };

    v_flex()
        .id(SharedString::from(format!("task-card-{}", task.id)))
        .w_full()
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .hover(|st| st.border_color(s.border_strong).bg(s.hover))
        .cursor_pointer()
        .gap(px(8.0))
        .on_drag(drag_payload, move |drag, _, _, cx| {
            let p_label = label(locale, "tasks.priority", drag.priority.key());
            cx.new(|_| DragPreview {
                title: drag.title.clone(),
                priority: drag.priority,
                priority_label: p_label,
            })
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_open) {
                open_task(&mut app.projects[i].screens.tasks, task_id.clone());
                cx.notify();
            }
        }))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(task.title.clone()),
        )
        .when(!desc_preview.is_empty(), |card| {
            card.child(div().text_xs().text_color(s.muted).child(desc_preview))
        })
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(5.0))
                .child(theme::badge(
                    priority_tone(task.priority),
                    priority_text,
                    cx,
                ))
                .children(task.labels.iter().map(|lbl| theme::chip(lbl.clone(), cx))),
        )
}

fn render_detail_drawer(
    app: &mut SaioApp,
    index: usize,
    root: &Path,
    task: &Task,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;

    let confirm_delete = app.projects[index].screens.tasks.confirm_delete;
    let (blocked_reason, flows, picked_index, linked_threads) = {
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
        let run = screens.tasks.run.as_ref().expect("run info initialized");
        let ctx = Ctx {
            ws,
            locale: app.locale,
            toasts: &mut app.toasts,
            root: entry_root,
            runner: runner.as_ref(),
        };
        let blocked = run_blocked(&ctx, task, run);
        let idx = runs::pick(&screens.tasks.flow, &run.flows);
        (blocked, run.flows.clone(), idx, run.linked_threads.clone())
    };

    // Status dropdown.
    let app_h1 = cx.entity().clone();
    let r_status = root.to_path_buf();
    let tid_status = task.id.clone();
    let current_status = task.status;
    let status_select = Button::new("task-detail-status")
        .secondary()
        .small()
        .label(label(locale, "tasks.status", current_status.key()))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for st in TaskStatus::ALL {
                let h = app_h1.clone();
                let r = r_status.clone();
                let tid = tid_status.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(locale, "tasks.status", st.key()))
                        .checked(current_status == st)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                move_task_action(app, &r, &tid, st, cx);
                            });
                        }),
                );
            }
            menu
        });

    let r_close_bg = root.to_path_buf();
    let r_close_btn = root.to_path_buf();

    let footer: AnyElement = if confirm_delete {
        let r_del = root.to_path_buf();
        let r_cancel_del = root.to_path_buf();
        let tid_del = task.id.clone();
        let message = locale.format("tasks.delete_confirm", &[("title", &task.title)]);
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(theme::notice(Tone::Danger, message, cx))
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("task-delete-cancel")
                            .secondary()
                            .small()
                            .label(locale.text("common.cancel").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_cancel_del) {
                                    app.projects[i].screens.tasks.confirm_delete = false;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("task-delete-confirm")
                            .danger()
                            .small()
                            .label(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let Some(i) = app.entry_index(&r_del) else {
                                    return;
                                };
                                let ProjectEntry {
                                    mode: Mode::Project(ws),
                                    screens,
                                    ..
                                } = &mut app.projects[i]
                                else {
                                    return;
                                };
                                match ws.store.delete_task(&tid_del) {
                                    Ok(()) => {
                                        app.toasts
                                            .push(app.locale.text("common.deleted"), Tone::Success);
                                        screens.tasks.selected = None;
                                        screens.tasks.confirm_delete = false;
                                        screens.tasks.tasks = None;
                                        screens.threads.refresh();
                                        app.refresh_project_summary(&r_del);
                                    }
                                    Err(err) => {
                                        app.toasts.push(error_text(app.locale, &err), Tone::Danger)
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    } else {
        let r_ask_del = root.to_path_buf();
        let r_edit = root.to_path_buf();
        let r_thread = root.to_path_buf();
        let task_for_edit = task.clone();
        let task_for_thread = task.clone();
        let r_run = root.to_path_buf();
        let tid_run = task.id.clone();
        let picked_flow = flows.get(picked_index).cloned();

        let flow_chooser = (flows.len() > 1).then(|| {
            let app_h2 = cx.entity().clone();
            let r_flow = root.to_path_buf();
            let current_id = picked_flow
                .as_ref()
                .map(|(id, _)| id.clone())
                .unwrap_or_default();
            let current_name = picked_flow
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            let flows_menu = flows.clone();
            Button::new("task-run-flow")
                .secondary()
                .small()
                .label(current_name)
                .tooltip(locale.text("runs.start.workflow").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (fid, fname) in &flows_menu {
                        let h = app_h2.clone();
                        let r = r_flow.clone();
                        let id = fid.clone();
                        menu = menu.item(
                            PopupMenuItem::new(fname.clone())
                                .checked(*fid == current_id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            app.projects[i].screens.tasks.flow = Some(id.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                })
        });

        let run_btn = {
            let mut b = Button::new("task-run-start")
                .primary()
                .small()
                .icon(theme::icon::PLAY)
                .label(locale.text("runs.task.run").to_owned())
                .disabled(blocked_reason.is_some());
            if let Some(reason) = blocked_reason {
                b = b.tooltip(locale.text(reason).to_owned());
            }
            b.on_click(cx.listener(move |app, _, _, cx| {
                let Some((flow_id, _)) = picked_flow.as_ref() else {
                    return;
                };
                let Some(i) = app.entry_index(&r_run) else {
                    return;
                };
                let (go_to_runs, go_to_threads) = {
                    let ProjectEntry {
                        root: entry_root,
                        runner,
                        mode: Mode::Project(ws),
                        screens,
                        ..
                    } = &mut app.projects[i]
                    else {
                        return;
                    };
                    let mut ctx = Ctx {
                        ws,
                        locale: app.locale,
                        toasts: &mut app.toasts,
                        root: entry_root,
                        runner: runner.as_ref(),
                    };
                    let dirty = start_run(&mut screens.tasks, &mut ctx, &tid_run, flow_id);
                    if dirty {
                        screens.tasks.tasks = None;
                    }
                    (
                        std::mem::take(&mut screens.tasks.go_to_runs),
                        std::mem::take(&mut screens.tasks.go_to_threads),
                    )
                };
                if go_to_threads {
                    app.open_threads_following_run(&r_run);
                    app.schedule_poll_if_needed(cx);
                } else if go_to_runs {
                    app.open_runs_following(&r_run);
                    app.schedule_poll_if_needed(cx);
                }
                cx.notify();
            }))
        };

        v_flex()
            .w_full()
            .gap(px(8.0))
            .when_some(blocked_reason, |col, reason| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text(reason).to_owned()),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        Button::new("task-delete-ask")
                            .danger()
                            .small()
                            .icon(theme::icon::TRASH)
                            .label(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_ask_del) {
                                    app.projects[i].screens.tasks.confirm_delete = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("task-edit-open")
                                    .secondary()
                                    .small()
                                    .label(locale.text("common.edit").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_edit) {
                                            app.projects[i].screens.tasks.form =
                                                Some(Form::from_task(&task_for_edit));
                                            app.projects[i].screens.tasks.inputs = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("task-start-thread")
                                    .secondary()
                                    .small()
                                    .icon(theme::icon::ROBOT)
                                    .label(locale.text("tasks.detail.start_thread").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_thread_from_task(
                                            r_thread.clone(),
                                            task_for_thread.clone(),
                                            cx,
                                        );
                                    })),
                            )
                            .when_some(flow_chooser, |row, chooser| row.child(chooser))
                            .child(run_btn),
                    ),
            )
            .into_any_element()
    };

    div()
        .id("task-detail-backdrop")
        .absolute()
        .inset_0()
        .bg(overlay_bg)
        .flex()
        .justify_end()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_close_bg) {
                    if app.projects[i].screens.tasks.confirm_delete {
                        app.projects[i].screens.tasks.confirm_delete = false;
                    } else {
                        app.projects[i].screens.tasks.selected = None;
                    }
                    cx.notify();
                }
            }),
        )
        .child(
            v_flex()
                .id("task-detail-sheet")
                .w(px(540.0))
                .h_full()
                .bg(s.surface)
                .border_l_1()
                .border_color(s.border_strong)
                .shadow_xl()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(s.border)
                        .items_start()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(task.title.clone()),
                        )
                        .child(
                            Button::new("task-detail-close")
                                .ghost()
                                .small()
                                .icon(theme::icon::CLOSE)
                                .tooltip(locale.text("tasks.close").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_close_btn) {
                                        app.projects[i].screens.tasks.selected = None;
                                        app.projects[i].screens.tasks.confirm_delete = false;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(20.0))
                        .gap(px(16.0))
                        .child(widgets::field(
                            locale.text("tasks.detail.status").to_owned(),
                            None,
                            status_select,
                            cx,
                        ))
                        .child(theme::kv_grid(
                            &[
                                (
                                    locale.text("tasks.form.priority"),
                                    label(locale, "tasks.priority", task.priority.key()),
                                ),
                                (locale.text("tasks.detail.created"), date(&task.created_at)),
                                (locale.text("tasks.detail.updated"), date(&task.updated_at)),
                            ],
                            cx,
                        ))
                        .child(
                            v_flex()
                                .gap(px(6.0))
                                .child(theme::subheading(
                                    locale.text("tasks.form.description").to_owned(),
                                    cx,
                                ))
                                .child(if task.description.is_empty() {
                                    div().text_sm().text_color(s.muted).child(
                                        locale.text("tasks.detail.no_description").to_owned(),
                                    )
                                } else {
                                    div()
                                        .text_sm()
                                        .text_color(s.text)
                                        .child(task.description.clone())
                                }),
                        )
                        .when(!task.acceptance_criteria.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.form.criteria").to_owned(),
                                        cx,
                                    ))
                                    .children(task.acceptance_criteria.iter().map(|c| {
                                        div()
                                            .text_sm()
                                            .text_color(s.secondary)
                                            .child(format!("• {c}"))
                                    })),
                            )
                        })
                        .when(!task.labels.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.form.labels").to_owned(),
                                        cx,
                                    ))
                                    .child(h_flex().flex_wrap().gap(px(6.0)).children(
                                        task.labels.iter().map(|l| theme::chip(l.clone(), cx)),
                                    )),
                            )
                        })
                        .when(!linked_threads.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.detail.linked_threads").to_owned(),
                                        cx,
                                    ))
                                    .children(linked_threads.iter().enumerate().map(
                                        |(idx, th)| {
                                            let r_open = root.to_path_buf();
                                            let tid = th.id.clone();
                                            let title = if th.title.is_empty() {
                                                locale.text("threads.untitled").to_owned()
                                            } else {
                                                th.title.clone()
                                            };
                                            h_flex()
                                                .id(("task-linked-thread", idx))
                                                .w_full()
                                                .px(px(10.0))
                                                .py(px(8.0))
                                                .rounded(px(theme::WIDGET_RADIUS))
                                                .bg(s.elevated)
                                                .border_1()
                                                .border_color(s.border)
                                                .hover(|st| st.bg(s.hover))
                                                .cursor_pointer()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.open_thread(
                                                        r_open.clone(),
                                                        tid.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    h_flex()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(theme::status_dot(
                                                            threads::thread_tone(th.status),
                                                            cx,
                                                        ))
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
                                                        .child(th.profile_name.clone()),
                                                )
                                        },
                                    )),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t_1()
                        .border_color(s.border)
                        .child(footer),
                ),
        )
        .into_any_element()
}

fn render_form_drawer(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;
    let state = &app.projects[index].screens.tasks;
    let (Some(form), Some(inputs)) = (&state.form, &state.inputs) else {
        return div().into_any_element();
    };

    let heading = locale
        .text(if form.id.is_some() {
            "tasks.form.edit_title"
        } else {
            "tasks.form.new_title"
        })
        .to_owned();
    let priority = form.priority;

    let app_h = cx.entity().clone();
    let r_prio = root.to_path_buf();
    let prio_select = Button::new("task-form-priority")
        .secondary()
        .small()
        .label(label(locale, "tasks.priority", priority.key()))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for p in Priority::ALL {
                let h = app_h.clone();
                let r = r_prio.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(locale, "tasks.priority", p.key()))
                        .checked(priority == p)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                                {
                                    form.priority = p;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let r_cancel_bg = root.to_path_buf();
    let r_cancel_btn = root.to_path_buf();
    let r_save = root.to_path_buf();

    div()
        .id("task-form-backdrop")
        .absolute()
        .inset_0()
        .bg(overlay_bg)
        .flex()
        .justify_end()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_cancel_bg) {
                    app.projects[i].screens.tasks.form = None;
                    app.projects[i].screens.tasks.inputs = None;
                    cx.notify();
                }
            }),
        )
        .child(
            v_flex()
                .id("task-form-sheet")
                .w(px(520.0))
                .h_full()
                .bg(s.surface)
                .border_l_1()
                .border_color(s.border_strong)
                .shadow_xl()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(s.border)
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(20.0))
                        .gap(px(14.0))
                        .child(widgets::field(
                            locale.text("tasks.form.title").to_owned(),
                            None,
                            Input::new(&inputs.title).small(),
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("tasks.form.description").to_owned(),
                            None,
                            Textarea::new(&inputs.description).h(px(108.0)),
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("tasks.form.criteria").to_owned(),
                            Some(locale.text("tasks.form.criteria_hint").to_owned().into()),
                            Textarea::new(&inputs.criteria).h(px(88.0)),
                            cx,
                        ))
                        .child(
                            h_flex()
                                .w_full()
                                .items_start()
                                .gap(px(12.0))
                                .child(widgets::field(
                                    locale.text("tasks.form.priority").to_owned(),
                                    None,
                                    prio_select,
                                    cx,
                                ))
                                .child(widgets::field(
                                    locale.text("tasks.form.labels").to_owned(),
                                    Some(locale.text("tasks.form.labels_hint").to_owned().into()),
                                    Input::new(&inputs.labels).small(),
                                    cx,
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t_1()
                        .border_color(s.border)
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("task-form-cancel")
                                .secondary()
                                .small()
                                .label(locale.text("common.cancel").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_cancel_btn) {
                                        app.projects[i].screens.tasks.form = None;
                                        app.projects[i].screens.tasks.inputs = None;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("task-form-save")
                                .primary()
                                .small()
                                .label(locale.text("common.save").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    save_form_action(app, &r_save, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RunStatus;
    use crate::project;
    use crate::run::Runner;
    use crate::run::fake::{Scripted, one_agent, seeded, wait};
    use crate::ui::Toasts;
    use core::prelude::v1::test;
    use std::sync::atomic::Ordering;

    fn task(id: &str, status: TaskStatus) -> Task {
        Task {
            id: id.into(),
            title: id.into(),
            description: String::new(),
            acceptance_criteria: vec![],
            status,
            priority: Priority::Medium,
            labels: vec![],
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn grouping_is_by_status_in_board_order_and_stable() {
        let tasks = vec![
            task("d1", TaskStatus::Done),
            task("o1", TaskStatus::Open),
            task("o2", TaskStatus::Open),
            task("b1", TaskStatus::Blocked),
        ];
        let grouped = group(&tasks);
        let ids: Vec<Vec<&str>> = grouped
            .iter()
            .map(|col| col.iter().map(|t| t.id.as_str()).collect())
            .collect();
        assert_eq!(ids, vec![vec!["o1", "o2"], vec![], vec!["b1"], vec!["d1"]]);
    }

    #[test]
    fn moving_to_the_same_status_writes_nothing() {
        assert_eq!(move_to(TaskStatus::Open, TaskStatus::Open), None);
        assert_eq!(
            move_to(TaskStatus::Open, TaskStatus::Done),
            Some(TaskStatus::Done)
        );
    }

    #[test]
    fn the_form_converts_to_input_and_back() {
        let mut form = Form::new();
        form.title = "Fix".into();
        form.criteria = " one \n\ntwo\n".into();
        form.labels = "api, ,security,".into();
        form.priority = Priority::High;
        let input = form.to_input();
        assert_eq!(input.acceptance_criteria, ["one", "two"]);
        assert_eq!(input.labels, ["api", "security"]);
        assert_eq!(input.priority, Priority::High);

        let mut existing = task("t1", TaskStatus::Open);
        existing.acceptance_criteria = input.acceptance_criteria.clone();
        existing.labels = input.labels.clone();
        let back = Form::from_task(&existing);
        assert_eq!(back.id.as_deref(), Some("t1"));
        assert_eq!(back.criteria, "one\ntwo");
        assert_eq!(back.labels, "api, security");
        assert_eq!(back.to_input().labels, input.labels);
    }

    #[test]
    fn dates_show_minutes() {
        assert_eq!(date("2026-05-01T10:30:45.123Z"), "2026-05-01 10:30");
        assert_eq!(date("short"), "short");
    }

    #[test]
    fn every_status_and_priority_label_exists() {
        for locale in Locale::ALL {
            for status in TaskStatus::ALL {
                let key = format!("tasks.status.{}", status.key());
                assert_ne!(locale.text(&key), key);
            }
            for priority in Priority::ALL {
                let key = format!("tasks.priority.{}", priority.key());
                assert_ne!(locale.text(&key), key);
            }
        }
    }

    fn run_cx<'a>(
        seed: &'a crate::run::fake::Seed,
        toasts: &'a mut Toasts,
        runner: Option<&'a Runner>,
    ) -> Ctx<'a> {
        Ctx {
            ws: &seed.ws,
            locale: Locale::English,
            toasts,
            root: &seed.dir.0,
            runner,
        }
    }

    #[test]
    fn the_run_button_says_why_it_is_off() {
        let seed = seeded("tasks-blocked", one_agent);
        let fake = Scripted::shared();
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        let mut toasts = Toasts::default();
        let mut task = seed.ws.store.tasks().unwrap().remove(0);
        let info = |flows: usize, active: bool| RunInfo {
            flows: (0..flows)
                .map(|i| (format!("f{i}"), format!("F{i}")))
                .collect(),
            active,
            linked_threads: Vec::new(),
        };
        {
            let cx = run_cx(&seed, &mut toasts, None);
            assert_eq!(
                run_blocked(&cx, &task, &info(1, false)),
                Some("runs.start.unavailable")
            );
        }
        let cx = run_cx(&seed, &mut toasts, Some(&runner));
        assert_eq!(run_blocked(&cx, &task, &info(1, false)), None);
        assert_eq!(
            run_blocked(&cx, &task, &info(1, true)),
            Some("runs.start.busy")
        );
        assert_eq!(
            run_blocked(&cx, &task, &info(0, false)),
            Some("runs.task.no_workflow")
        );
        task.status = TaskStatus::Done;
        assert_eq!(
            run_blocked(&cx, &task, &info(1, false)),
            Some("runs.task.done")
        );
        task.status = TaskStatus::Open;
        fake.git.hold.store(true, Ordering::SeqCst);
        runner.start(&seed.task, &seed.flow).unwrap();
        assert_eq!(
            run_blocked(&cx, &task, &info(1, false)),
            Some("runs.start.busy")
        );
        fake.git.hold.store(false, Ordering::SeqCst);
        wait("the start to end", || !runner.starting());
        for locale in Locale::ALL {
            for key in [
                "runs.start.unavailable",
                "runs.start.busy",
                "runs.task.no_workflow",
                "runs.task.done",
                "runs.task.run",
            ] {
                assert_ne!(locale.text(key), key);
            }
        }
    }

    #[test]
    fn starting_from_the_task_opens_the_runs_screen_and_a_stale_choice_is_refused() {
        let seed = seeded("tasks-start", one_agent);
        let store = &seed.ws.store;
        let fake = Scripted::shared();
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        state.selected = Some(seed.task.clone());

        let flow = store.flow(&seed.flow).unwrap();
        store.remove(crate::store::FLOW, &seed.flow).unwrap();
        {
            let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
            assert!(start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        }
        assert_eq!(toasts.len(), 1);
        assert!(!state.go_to_runs && state.run.is_none());
        assert!(!runner.starting());

        store.put(crate::store::FLOW, &seed.flow, &flow).unwrap();
        {
            let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
            assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        }
        assert!(state.go_to_threads);
        assert!(!state.go_to_runs);
        assert!(state.selected.is_none());
        wait("the run to finish", || {
            store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Succeeded)
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
        let linked = store.threads_for_task(&seed.task).unwrap();
        assert_eq!(linked.len(), 1);
        let (items, _) = store.thread_items_lenient(&linked[0].id).unwrap();
        assert!(matches!(
            items.first().map(|i| &i.kind),
            Some(crate::model::ThreadItemKind::RunCard { .. })
        ));

        let before = toasts.len();
        let mut state = State::default();
        let mut cx = run_cx(&seed, &mut toasts, None);
        store.set_task_status(&seed.task, TaskStatus::Open).unwrap();
        assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        assert_eq!(cx.toasts.len(), before + 1);
        assert!(!state.go_to_runs && !state.go_to_threads);
    }

    #[test]
    fn dismiss_overlay_closes_form_then_delete_confirm_then_drawer() {
        let mut state = State {
            selected: Some("t-1".into()),
            confirm_delete: true,
            form: Some(Form::new()),
            ..State::default()
        };
        assert!(state.dismiss_overlay());
        assert!(state.form.is_none() && state.confirm_delete && state.selected.is_some());
        assert!(state.dismiss_overlay());
        assert!(!state.confirm_delete && state.selected.is_some());
        assert!(state.dismiss_overlay());
        assert!(state.selected.is_none());
        assert!(!state.dismiss_overlay());
    }
}
