//! Tasks: a status board. Drag a card to another column, or open it and pick a
//! status, to move it. The same detail dialog edits and deletes.

use eframe::egui::{self, Align, Id, Layout, RichText, Sense, Stroke, StrokeKind, vec2};

use super::{Ctx, runs, widgets};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{Priority, Task, TaskInput, TaskStatus};
use crate::theme::{self, Tone, icon};

#[derive(Default)]
pub struct State {
    /// Cached list; `None` after a write so it is read again.
    tasks: Option<Vec<Task>>,
    /// The task whose detail dialog is open.
    selected: Option<String>,
    /// The delete confirmation is showing in the detail dialog.
    confirm_delete: bool,
    form: Option<Form>,
    /// What the Run button offers. Read when a task opens and again after a run changes.
    run: Option<RunInfo>,
    /// The workflow picked for the Run button.
    flow: Option<String>,
    /// A run was started from here: the shell shows the Runs screen.
    pub go_to_runs: bool,
}

impl State {
    /// A run changed, and with it the status of its task. Read the board again.
    pub fn refresh(&mut self) {
        self.tasks = None;
        self.run = None;
    }
}

/// The workflows a run can start with, as (id, name), and whether a run is active.
struct RunInfo {
    flows: Vec<(String, String)>,
    active: bool,
}

/// Unsaved edits of the task form.
struct Form {
    /// `None` while creating.
    id: Option<String>,
    title: String,
    description: String,
    /// One criterion per line.
    criteria: String,
    priority: Priority,
    /// Comma separated.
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

/// What a frame asked for; applied once the dialogs are drawn.
enum Act {
    New,
    Select(String),
    Close,
    Move(String, TaskStatus),
    Edit(String),
    Delete(String),
    Save,
    Cancel,
    /// Start a run of this workflow on this task.
    Run(String, String),
}

// ---- Pure logic ------------------------------------------------------------

/// Tasks per status, in `TaskStatus::ALL` order, keeping the given order inside a column.
fn group(tasks: &[Task]) -> Vec<Vec<&Task>> {
    TaskStatus::ALL
        .iter()
        .map(|status| tasks.iter().filter(|t| t.status == *status).collect())
        .collect()
}

/// The status to write, or `None` when the task is already there.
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

/// `2026-05-01T10:30:00Z` as `2026-05-01 10:30`.
fn date(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

fn label(locale: Locale, prefix: &str, key: &str) -> String {
    locale.text(&format!("{prefix}.{key}")).to_owned()
}

fn tone(priority: Priority) -> Tone {
    match priority {
        Priority::Low | Priority::Medium => Tone::Neutral,
        Priority::High => Tone::Warning,
        Priority::Critical => Tone::Danger,
    }
}

fn card_id(task_id: &str) -> Id {
    Id::unique(("task-card", task_id))
}

fn column_id(status: TaskStatus) -> Id {
    Id::unique(("task-column", status))
}

// ---- Screen ----------------------------------------------------------------

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let tasks = match state.tasks.take() {
        Some(tasks) => tasks,
        None => cx.handle(cx.ws.store.tasks()).unwrap_or_default(),
    };
    let mut act = None;

    ui.horizontal(|ui| {
        theme::heading(ui, cx.t("nav.tasks"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(theme::primary_button(ui, cx.t("tasks.new")))
                .clicked()
            {
                act = Some(Act::New);
            }
        });
    });
    ui.add_space(8.0);
    if tasks.is_empty() {
        empty(ui, cx);
    } else if let Some(next) = board(ui, cx, &tasks) {
        act = Some(next);
    }

    let ctx = ui.ctx().clone();
    if let Some(form) = &mut state.form {
        if let Some(next) = form_dialog(&ctx, cx, form) {
            act = Some(next);
        }
    } else if let Some(task) = state
        .selected
        .as_ref()
        .and_then(|id| tasks.iter().find(|t| t.id == *id))
    {
        let run = state.run.get_or_insert_with(|| run_info(cx));
        let dialog = detail_dialog(
            &ctx,
            cx,
            task,
            &mut state.confirm_delete,
            run,
            &mut state.flow,
        );
        if let Some(next) = dialog {
            act = Some(next);
        }
    } else {
        state.selected = None;
    }

    let mut dirty = false;
    match act {
        None => {}
        Some(Act::New) => state.form = Some(Form::new()),
        Some(Act::Select(id)) => {
            state.selected = Some(id);
            state.confirm_delete = false;
        }
        Some(Act::Close) => state.selected = None,
        Some(Act::Move(id, target)) => {
            let current = tasks.iter().find(|t| t.id == id).map(|t| t.status);
            if let Some(status) = current.and_then(|current| move_to(current, target)) {
                dirty = cx
                    .handle(cx.ws.store.set_task_status(&id, status))
                    .is_some();
            }
        }
        Some(Act::Edit(id)) => {
            state.form = tasks.iter().find(|t| t.id == id).map(Form::from_task);
        }
        Some(Act::Delete(id)) => {
            if cx.handle(cx.ws.store.delete_task(&id)).is_some() {
                cx.ok("common.deleted");
                state.selected = None;
                dirty = true;
            }
        }
        Some(Act::Save) => {
            if let Some(form) = &state.form {
                let store = &cx.ws.store;
                let saved = match &form.id {
                    Some(id) => store.update_task(id, form.to_input()),
                    None => store.create_task(form.to_input()),
                };
                if cx.handle(saved).is_some() {
                    cx.ok("common.saved");
                    state.form = None;
                    dirty = true;
                }
            }
        }
        Some(Act::Cancel) => state.form = None,
        Some(Act::Run(task_id, flow_id)) => {
            let started = match cx.runner {
                Some(runner) => runner.start(&task_id, &flow_id),
                None => Err(Error::Validation("invalid_state")),
            };
            match started {
                Ok(()) => {
                    state.selected = None;
                    state.go_to_runs = true;
                }
                Err(error) => cx.fail(&error),
            }
        }
    }
    if !dirty {
        state.tasks = Some(tasks);
    }
}

fn empty(ui: &mut egui::Ui, cx: &Ctx) {
    theme::card(ui).show(ui, |ui| {
        ui.set_max_width(560.0);
        ui.label(RichText::new(cx.t("tasks.empty.title")).strong());
        ui.label(theme::muted(ui, cx.t("tasks.empty.body")));
    });
}

fn board(ui: &mut egui::Ui, cx: &Ctx, tasks: &[Task]) -> Option<Act> {
    let groups = group(tasks);
    let mut act = None;
    ui.columns(TaskStatus::ALL.len(), |columns| {
        for ((ui, status), cards) in columns.iter_mut().zip(TaskStatus::ALL).zip(&groups) {
            if let Some(next) = column(ui, cx, status, cards) {
                act = Some(next);
            }
        }
    });
    act
}

/// One status column: a drop target with its own scroll area.
fn column(ui: &mut egui::Ui, cx: &Ctx, status: TaskStatus, cards: &[&Task]) -> Option<Act> {
    let p = theme::palette(ui);
    let rect = ui.available_rect_before_wrap();
    // Registered first so the cards inside sit above it.
    let zone = ui.interact(rect, column_id(status), Sense::hover());
    let hot = zone.dnd_hover_payload::<String>().is_some();
    ui.painter().rect(
        rect,
        8.0,
        p.raised,
        Stroke::new(
            if hot { 2.0 } else { 1.0 },
            if hot { p.primary } else { p.border },
        ),
        StrokeKind::Inside,
    );
    let mut act = zone
        .dnd_release_payload::<String>()
        .map(|id| Act::Move((*id).clone(), status));

    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(8.0)), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label(cx.locale, "tasks.status", status.key())).strong());
            ui.label(theme::muted(ui, cards.len().to_string()));
        });
        egui::ScrollArea::vertical()
            .id_salt(("task-scroll", status))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if cards.is_empty() {
                    ui.label(theme::muted(ui, cx.t("tasks.column_empty")));
                }
                for task in cards {
                    if let Some(next) = card(ui, cx, task) {
                        act = Some(next);
                    }
                }
            });
    });
    act
}

/// A draggable, clickable card. Click or Enter opens the detail dialog.
fn card(ui: &mut egui::Ui, cx: &Ctx, task: &Task) -> Option<Act> {
    let p = theme::palette(ui);
    let inner = theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(&task.title).strong()).selectable(false));
        theme::badge(
            ui,
            tone(task.priority),
            &label(cx.locale, "tasks.priority", task.priority.key()),
        );
        if !task.labels.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(task.labels.join(", ")).color(p.muted))
                    .selectable(false),
            );
        }
    });
    let response = ui
        .interact(
            inner.response.rect,
            card_id(&task.id),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &task.title));
    response.dnd_set_drag_payload(task.id.clone());
    if response.dragged()
        && let Some(pos) = ui.ctx().pointer_interact_pos()
    {
        egui::Area::new(Id::unique(("task-ghost", &task.id)))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + vec2(12.0, 12.0))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                theme::card(ui).show(ui, |ui| ui.label(&task.title));
            });
    }
    ui.add_space(2.0);
    response.clicked().then(|| Act::Select(task.id.clone()))
}

fn run_info(cx: &mut Ctx) -> RunInfo {
    let flows = cx
        .handle(runs::startable_flows(&cx.ws.store))
        .map(|(flows, _)| flows.into_iter().map(|f| (f.id, f.name)).collect())
        .unwrap_or_default();
    let active = cx
        .handle(cx.ws.store.active_run())
        .is_some_and(|run| run.is_some());
    RunInfo { flows, active }
}

/// Why the Run button is off, as a catalog key.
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

/// The workflow chooser (when there are several) and the Run button.
fn run_controls(
    ui: &mut egui::Ui,
    cx: &Ctx,
    task: &Task,
    run: &RunInfo,
    choice: &mut Option<String>,
    act: &mut Option<Act>,
) {
    let blocked = run_blocked(cx, task, run);
    let index = runs::pick(choice, &run.flows);
    let Some((flow_id, _)) = run.flows.get(index) else {
        ui.add_enabled(false, egui::Button::new(cx.t("runs.task.run")));
        if let Some(reason) = blocked {
            ui.label(theme::muted(ui, cx.t(reason)));
        }
        return;
    };
    if run.flows.len() > 1 {
        let shown: Vec<(usize, &str)> = run
            .flows
            .iter()
            .enumerate()
            .map(|(i, (_, name))| (i, name.as_str()))
            .collect();
        let mut picked = index;
        widgets::select(
            ui,
            cx.t("runs.start.workflow"),
            "task-run-flow",
            &mut picked,
            &shown,
        );
        *choice = Some(run.flows[picked].0.clone());
    }
    let button = ui.add_enabled(
        blocked.is_none(),
        theme::primary_button(ui, cx.t("runs.task.run")),
    );
    if button.clicked() {
        *act = Some(Act::Run(task.id.clone(), flow_id.clone()));
    }
    if let Some(reason) = blocked {
        button.on_disabled_hover_text(cx.t(reason));
        ui.label(theme::muted(ui, cx.t(reason)));
    }
}

fn detail_dialog(
    ctx: &egui::Context,
    cx: &Ctx,
    task: &Task,
    confirm_delete: &mut bool,
    run: &RunInfo,
    choice: &mut Option<String>,
) -> Option<Act> {
    let mut act = None;
    let modal = egui::Modal::new(Id::unique("task-detail")).show(ctx, |ui| {
        ui.set_width(480.0);
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(&task.title).heading().strong()).wrap());
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                if theme::icon_button(ui, icon::X, cx.t("tasks.close"), true).clicked() {
                    act = Some(Act::Close);
                }
            });
        });
        theme::badge(
            ui,
            tone(task.priority),
            &label(cx.locale, "tasks.priority", task.priority.key()),
        );
        if !task.labels.is_empty() {
            ui.label(theme::muted(ui, task.labels.join(", ")));
        }
        ui.add_space(6.0);

        let mut status = task.status;
        let names: Vec<String> = TaskStatus::ALL
            .iter()
            .map(|s| label(cx.locale, "tasks.status", s.key()))
            .collect();
        let options: Vec<(TaskStatus, &str)> = TaskStatus::ALL
            .into_iter()
            .zip(names.iter().map(String::as_str))
            .collect();
        widgets::select(
            ui,
            cx.t("tasks.detail.status"),
            "task-status",
            &mut status,
            &options,
        );
        if status != task.status {
            act = Some(Act::Move(task.id.clone(), status));
        }

        ui.add_space(6.0);
        ui.label(RichText::new(cx.t("tasks.form.description")).strong());
        if task.description.is_empty() {
            ui.label(theme::muted(ui, cx.t("tasks.detail.no_description")));
        } else {
            ui.label(&task.description);
        }
        if !task.acceptance_criteria.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(cx.t("tasks.form.criteria")).strong());
            for criterion in &task.acceptance_criteria {
                ui.label(format!("\u{2022} {criterion}"));
            }
        }
        ui.add_space(6.0);
        ui.label(theme::muted(
            ui,
            format!(
                "{}: {}",
                cx.t("tasks.detail.created"),
                date(&task.created_at)
            ),
        ));
        ui.label(theme::muted(
            ui,
            format!(
                "{}: {}",
                cx.t("tasks.detail.updated"),
                date(&task.updated_at)
            ),
        ));
        ui.add_space(8.0);

        if *confirm_delete {
            let message = cx
                .locale
                .format("tasks.delete_confirm", &[("title", &task.title)]);
            theme::notice(ui, Tone::Danger, &message);
            ui.horizontal(|ui| {
                if ui
                    .add(theme::danger_button(ui, cx.t("common.delete")))
                    .clicked()
                {
                    act = Some(Act::Delete(task.id.clone()));
                }
                if ui.button(cx.t("common.cancel")).clicked() {
                    *confirm_delete = false;
                }
            });
        } else {
            ui.horizontal(|ui| {
                if ui.button(cx.t("common.edit")).clicked() {
                    act = Some(Act::Edit(task.id.clone()));
                }
                if ui
                    .add(theme::danger_button(ui, cx.t("common.delete")))
                    .clicked()
                {
                    *confirm_delete = true;
                }
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| run_controls(ui, cx, task, run, choice, &mut act));
        }
    });
    if modal.should_close() {
        // Escape first backs out of the confirmation, then closes the dialog.
        if *confirm_delete {
            *confirm_delete = false;
        } else {
            act = Some(Act::Close);
        }
    }
    act
}

fn form_dialog(ctx: &egui::Context, cx: &Ctx, form: &mut Form) -> Option<Act> {
    let mut act = None;
    let modal = egui::Modal::new(Id::unique("task-form")).show(ctx, |ui| {
        ui.set_width(520.0);
        theme::heading(
            ui,
            cx.t(if form.id.is_some() {
                "tasks.form.edit_title"
            } else {
                "tasks.form.new_title"
            }),
        );
        let title = widgets::text_field(ui, cx.t("tasks.form.title"), &mut form.title);
        if title.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            act = Some(Act::Save);
        }
        widgets::text_area(ui, cx.t("tasks.form.description"), &mut form.description, 4);
        widgets::lines_field(ui, cx.t("tasks.form.criteria"), &mut form.criteria);
        ui.label(theme::muted(ui, cx.t("tasks.form.criteria_hint")));

        let names: Vec<String> = Priority::ALL
            .iter()
            .map(|p| label(cx.locale, "tasks.priority", p.key()))
            .collect();
        let options: Vec<(Priority, &str)> = Priority::ALL
            .into_iter()
            .zip(names.iter().map(String::as_str))
            .collect();
        widgets::select(
            ui,
            cx.t("tasks.form.priority"),
            "task-priority",
            &mut form.priority,
            &options,
        );
        widgets::text_field(ui, cx.t("tasks.form.labels"), &mut form.labels);
        ui.label(theme::muted(ui, cx.t("tasks.form.labels_hint")));

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(theme::primary_button(ui, cx.t("common.save")))
                .clicked()
            {
                act = Some(Act::Save);
            }
            if ui.button(cx.t("common.cancel")).clicked() {
                act = Some(Act::Cancel);
            }
        });
    });
    if modal.should_close() {
        act = Some(Act::Cancel);
    }
    act
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{self, tests::Scratch};
    use crate::store::tests::task_input;
    use crate::ui::Toasts;

    fn task(id: &str, status: TaskStatus) -> Task {
        Task {
            id: id.into(),
            title: id.into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            status,
            labels: vec![],
            created_at: "2026-05-01T10:30:00Z".into(),
            updated_at: "2026-05-01T10:30:00Z".into(),
        }
    }

    #[test]
    fn grouping_is_by_status_in_board_order_and_stable() {
        let tasks = [
            task("a", TaskStatus::Done),
            task("b", TaskStatus::Open),
            task("c", TaskStatus::Done),
            task("d", TaskStatus::Blocked),
        ];
        let groups = group(&tasks);
        let ids: Vec<Vec<&str>> = groups
            .iter()
            .map(|g| g.iter().map(|t| t.id.as_str()).collect())
            .collect();
        assert_eq!(ids, [vec!["b"], vec![], vec!["d"], vec!["a", "c"]]);
        assert!(group(&[]).iter().all(Vec::is_empty));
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
        for status in TaskStatus::ALL {
            let key = format!("tasks.status.{}", status.key());
            assert_ne!(Locale::English.text(&key), key);
        }
        for priority in Priority::ALL {
            let key = format!("tasks.priority.{}", priority.key());
            assert_ne!(Locale::English.text(&key), key);
        }
    }

    /// One frame of the screen in a central panel, with `events` as input.
    fn draw(
        ctx: &egui::Context,
        state: &mut State,
        ws: &project::Workspace,
        locale: Locale,
        toasts: &mut Toasts,
        events: Vec<egui::Event>,
    ) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1200.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let mut cx = Ctx {
                    ws,
                    locale,
                    toasts,
                    root: std::path::Path::new(""),
                    runner: None,
                };
                egui::CentralPanel::default().show(ui, |ui| show(state, ui, &mut cx));
            },
        );
        output.textures_delta.clear();
    }

    fn workspace(label: &str) -> (Scratch, project::Workspace) {
        let dir = Scratch::new(label);
        let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
        (dir, ws)
    }

    #[test]
    fn renders_empty_board_cards_and_dialogs_in_every_language() {
        let (_dir, ws) = workspace("tasks-render");
        let mut state = State::default();
        let mut toasts = Toasts::default();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        for locale in Locale::ALL {
            draw(&ctx, &mut state, &ws, locale, &mut toasts, vec![]);
        }
        let mut input = task_input("Write docs");
        input.labels = vec!["docs".into()];
        input.acceptance_criteria = vec!["reviewed".into()];
        let first = ws.store.create_task(input).unwrap();
        ws.store.create_task(task_input("Ship")).unwrap();
        state.tasks = None;
        for locale in Locale::ALL {
            state.form = None;
            state.selected = Some(first.id.clone());
            state.confirm_delete = true;
            for _ in 0..2 {
                draw(&ctx, &mut state, &ws, locale, &mut toasts, vec![]);
            }
            state.selected = None;
            state.form = Some(Form::from_task(&first));
            for _ in 0..2 {
                draw(&ctx, &mut state, &ws, locale, &mut toasts, vec![]);
            }
        }
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn dragging_a_card_onto_a_column_moves_it_and_escape_or_outside_cancels() {
        let (_dir, ws) = workspace("tasks-dnd");
        let task = ws.store.create_task(task_input("Move me")).unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut frame = |events: Vec<egui::Event>, state: &mut State| {
            draw(&ctx, state, &ws, Locale::English, &mut toasts, events)
        };
        frame(vec![], &mut state);
        frame(vec![], &mut state);
        let rect_of = |id| ctx.read_response(id).unwrap().rect;
        let source = rect_of(card_id(&task.id)).center();
        let done = rect_of(column_id(TaskStatus::Done)).center();
        let status = || ws.store.tasks().unwrap()[0].status;
        let start_drag = |frame: &mut dyn FnMut(Vec<egui::Event>, &mut State),
                          state: &mut State| {
            frame(
                vec![egui::Event::PointerMoved(source), pointer(source, true)],
                state,
            );
            frame(
                vec![egui::Event::PointerMoved(source + vec2(0.0, 20.0))],
                state,
            );
            assert!(egui::DragAndDrop::has_payload_of_type::<String>(&ctx));
        };

        // Escape cancels, so releasing over the column afterwards moves nothing.
        start_drag(&mut frame, &mut state);
        frame(vec![egui::Event::PointerMoved(done)], &mut state);
        frame(
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut state,
        );
        frame(vec![pointer(done, false)], &mut state);
        frame(vec![], &mut state);
        assert_eq!(status(), TaskStatus::Open);

        // Dropping outside every column cancels.
        start_drag(&mut frame, &mut state);
        let outside = egui::pos2(1199.0, 799.0);
        frame(
            vec![egui::Event::PointerMoved(outside), pointer(outside, false)],
            &mut state,
        );
        frame(vec![], &mut state);
        assert_eq!(status(), TaskStatus::Open);
        assert!(!egui::DragAndDrop::has_any_payload(&ctx));

        // Dropping on the Done column moves it.
        start_drag(&mut frame, &mut state);
        frame(vec![egui::Event::PointerMoved(done)], &mut state);
        frame(vec![pointer(done, false)], &mut state);
        frame(vec![], &mut state);
        assert_eq!(status(), TaskStatus::Done);
    }
}
