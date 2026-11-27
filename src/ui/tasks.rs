//! Tasks: a status board. Drag a card to another column, or open it and pick a
//! status, to move it. The same detail dialog edits and deletes.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Id, Layout, Margin, Sense, Stroke, StrokeKind, vec2,
};

use super::{Ctx, runs, widgets};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{Priority, Task, TaskInput, TaskStatus};
use crate::theme::{self, Tone, icon};

/// The least width of a status column; the board scrolls sideways below it.
const COLUMN_MIN: f32 = 232.0;
const COLUMN_GAP: f32 = 12.0;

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

    // The board needs the full width, so the title row is drawn here instead of by `theme::page`.
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::heading(ui, cx.t("nav.tasks"));
            ui.label(theme::muted(ui, cx.t("tasks.subtitle")));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(theme::primary_button(ui, cx.t("tasks.new")))
                .clicked()
            {
                act = Some(Act::New);
            }
        });
    });
    ui.add_space(theme::SECTION_GAP);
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
        Some(Act::Select(id)) => open_task(state, id),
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
        Some(Act::Run(task_id, flow_id)) => dirty = start_run(state, cx, &task_id, &flow_id),
    }
    if !dirty {
        state.tasks = Some(tasks);
    }
}

fn empty(ui: &mut egui::Ui, cx: &Ctx) {
    theme::empty_state(
        ui,
        icon::CHECK_CIRCLE,
        cx.t("tasks.empty.title"),
        cx.t("tasks.empty.body"),
    );
}

/// The dot in front of a column name.
fn status_color(p: &theme::Palette, status: TaskStatus) -> Color32 {
    match status {
        TaskStatus::Open => p.muted,
        TaskStatus::InProgress => p.info,
        TaskStatus::Blocked => p.danger,
        TaskStatus::Done => p.success,
    }
}

/// Something small in a card or dialog: the priority or one label.
enum Pill<'a> {
    Priority(Tone, &'a str),
    Label(&'a str),
}

impl Pill<'_> {
    fn width(&self, ui: &egui::Ui) -> f32 {
        let (text, size, extra) = match self {
            Self::Priority(_, text) => (text, 15.0, 14.0),
            Self::Label(text) => (text, 13.0, 20.0),
        };
        let galley = ui.painter().layout_no_wrap(
            (*text).to_owned(),
            FontId::proportional(size),
            Color32::PLACEHOLDER,
        );
        galley.size().x + extra
    }

    fn show(&self, ui: &mut egui::Ui) {
        match self {
            Self::Priority(tone, text) => theme::badge(ui, *tone, text),
            Self::Label(text) => theme::chip(ui, text),
        }
    }
}

/// Pills in rows that fit the width. A chip is a frame and does not wrap on its own, so the
/// rows are worked out from the measured widths.
fn pill_rows(ui: &mut egui::Ui, pills: &[Pill]) {
    let gap = ui.spacing().item_spacing.x;
    let room = ui.available_width();
    let mut rows: Vec<Vec<&Pill>> = vec![vec![]];
    let mut used = 0.0;
    for pill in pills {
        let width = pill.width(ui);
        if used > 0.0 && used + gap + width > room {
            rows.push(vec![]);
            used = 0.0;
        }
        used += width + gap;
        rows.last_mut().expect("one row").push(pill);
    }
    for row in rows {
        ui.horizontal(|ui| {
            for pill in row {
                pill.show(ui);
            }
        });
    }
}

/// The columns, side by side. They share the width down to a minimum each, and the board
/// scrolls sideways below that.
fn board(ui: &mut egui::Ui, cx: &Ctx, tasks: &[Task]) -> Option<Act> {
    let groups = group(tasks);
    let count = TaskStatus::ALL.len() as f32;
    let width = ((ui.available_width() - COLUMN_GAP * (count - 1.0)) / count).max(COLUMN_MIN);
    // Room for the scroll bar under the columns.
    let height = (ui.available_height() - 16.0).max(240.0);
    let mut act = None;
    egui::ScrollArea::horizontal()
        .id_salt("task-board")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (i, (status, cards)) in TaskStatus::ALL.into_iter().zip(&groups).enumerate() {
                    if i > 0 {
                        ui.add_space(COLUMN_GAP);
                    }
                    if let Some(next) = column(ui, cx, status, cards, vec2(width, height)) {
                        act = Some(next);
                    }
                }
            });
        });
    act
}

/// One status column: a drop target with its own scroll area.
fn column(
    ui: &mut egui::Ui,
    cx: &Ctx,
    status: TaskStatus,
    cards: &[&Task],
    size: egui::Vec2,
) -> Option<Act> {
    let p = theme::palette(ui);
    let (_, rect) = ui.allocate_space(size);
    // Registered first so the cards inside sit above it.
    let zone = ui.interact(rect, column_id(status), Sense::hover());
    let hot = zone.dnd_hover_payload::<String>().is_some();
    ui.painter().rect(
        rect,
        CornerRadius::same(theme::CARD_RADIUS),
        if hot { p.primary_soft } else { p.raised },
        Stroke::new(
            if hot { 2.0 } else { 1.0 },
            if hot { p.primary } else { p.border },
        ),
        StrokeKind::Inside,
    );
    let mut act = zone
        .dnd_release_payload::<String>()
        .map(|id| Act::Move((*id).clone(), status));

    let inside = egui::UiBuilder::new()
        .max_rect(rect.shrink(12.0))
        .layout(Layout::top_down(Align::Min));
    ui.scope_builder(inside, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter()
                .circle_filled(dot.center(), 4.0, status_color(&p, status));
            ui.label(theme::semibold(
                label(cx.locale, "tasks.status", status.key()),
                15.0,
            ));
            theme::chip(ui, &cards.len().to_string());
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt(("task-scroll", status))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if cards.is_empty() {
                    egui::Frame::new()
                        .stroke(Stroke::new(1.0, p.border_strong))
                        .corner_radius(CornerRadius::same(theme::CARD_RADIUS))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical_centered(|ui| {
                                ui.label(theme::muted(ui, cx.t("tasks.column_empty")));
                            });
                        });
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
    let (_, response) = theme::selectable_card(
        ui,
        card_id(&task.id),
        false,
        Sense::click_and_drag(),
        |ui| {
            // The card claims the clicks and drags, not the text in it.
            ui.style_mut().interaction.selectable_labels = false;
            ui.add(egui::Label::new(theme::semibold(&task.title, 15.0)).selectable(false));
            if !task.description.trim().is_empty() {
                let mut job = egui::text::LayoutJob::simple(
                    task.description.trim().to_owned(),
                    FontId::proportional(13.0),
                    p.muted,
                    ui.available_width(),
                );
                job.wrap.max_rows = 2;
                job.wrap.overflow_character = Some('\u{2026}');
                ui.add(egui::Label::new(job).selectable(false));
            }
            let priority = label(cx.locale, "tasks.priority", task.priority.key());
            let mut pills = vec![Pill::Priority(tone(task.priority), &priority)];
            pills.extend(task.labels.iter().map(|l| Pill::Label(l)));
            pill_rows(ui, &pills);
        },
    );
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
    response.clicked().then(|| Act::Select(task.id.clone()))
}

/// Opens the detail dialog of a task. What the Run button offers is read again each time,
/// because workflows and agents change on other screens.
fn open_task(state: &mut State, id: String) {
    state.selected = Some(id);
    state.confirm_delete = false;
    state.run = None;
}

/// The Run button. The choice may be older than the project, so it is checked again at the
/// click, and a refusal says why. Returns whether the cached tasks must be read again.
fn start_run(state: &mut State, cx: &mut Ctx, task_id: &str, flow_id: &str) -> bool {
    if let Some(reason) = runs::check_start(&cx.ws.store, task_id, flow_id) {
        cx.toasts.push(reason.text(cx.locale), Tone::Danger);
        state.run = None;
        state.flow = None;
        return true;
    }
    let started = match cx.runner {
        Some(runner) => runner.start(task_id, flow_id),
        None => Err(Error::Validation("invalid_state")),
    };
    match started {
        Ok(()) => {
            state.selected = None;
            state.go_to_runs = true;
        }
        Err(error) => cx.fail(&error),
    }
    false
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

/// The footer of the detail dialog: Delete on the left, then Edit, the workflow chooser (when
/// there are several) and Run on the right. Returns nothing; it sets `act` and `confirm_delete`.
fn detail_footer(
    ui: &mut egui::Ui,
    cx: &Ctx,
    task: &Task,
    run: &RunInfo,
    choice: &mut Option<String>,
    confirm_delete: &mut bool,
    act: &mut Option<Act>,
) {
    let blocked = run_blocked(cx, task, run);
    let index = runs::pick(choice, &run.flows);
    theme::dialog_actions(ui, |ui| {
        let button = ui.add_enabled(
            blocked.is_none(),
            theme::primary_button(ui, cx.t("runs.task.run")),
        );
        if button.clicked()
            && let Some((flow_id, _)) = run.flows.get(index)
        {
            *act = Some(Act::Run(task.id.clone(), flow_id.clone()));
        }
        if let Some(reason) = blocked {
            button.on_disabled_hover_text(cx.t(reason));
        }
        if let Some((current, _)) = run.flows.get(index).filter(|_| run.flows.len() > 1) {
            let mut picked = current.clone();
            let name = cx.t("runs.start.workflow");
            let chooser = widgets::pick_id(ui, "task-run-flow", &mut picked, &run.flows, "");
            chooser.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name));
            chooser.on_hover_text(name);
            *choice = Some(picked);
        }
        if ui
            .add(theme::secondary_button(cx.t("common.edit")))
            .clicked()
        {
            *act = Some(Act::Edit(task.id.clone()));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if ui
                .add(theme::danger_button(ui, cx.t("common.delete")))
                .clicked()
            {
                *confirm_delete = true;
            }
        });
    });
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
        ui.set_width(560.0);
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            if theme::icon_button(ui, icon::X, cx.t("tasks.close"), true).clicked() {
                act = Some(Act::Close);
            }
            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                ui.add(egui::Label::new(theme::semibold(&task.title, 20.0)).wrap());
            });
        });
        ui.add_space(8.0);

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
        ui.add_space(4.0);
        theme::kv_grid(
            ui,
            "task-meta",
            &[
                (
                    cx.t("tasks.form.priority"),
                    label(cx.locale, "tasks.priority", task.priority.key()),
                ),
                (cx.t("tasks.detail.created"), date(&task.created_at)),
                (cx.t("tasks.detail.updated"), date(&task.updated_at)),
            ],
        );

        theme::subheading(ui, cx.t("tasks.form.description"));
        if task.description.is_empty() {
            ui.label(theme::muted(ui, cx.t("tasks.detail.no_description")));
        } else {
            ui.label(&task.description);
        }
        if !task.acceptance_criteria.is_empty() {
            theme::subheading(ui, cx.t("tasks.form.criteria"));
            for criterion in &task.acceptance_criteria {
                ui.label(format!("\u{2022} {criterion}"));
            }
        }
        if !task.labels.is_empty() {
            theme::subheading(ui, cx.t("tasks.form.labels"));
            let pills: Vec<Pill> = task.labels.iter().map(|l| Pill::Label(l)).collect();
            pill_rows(ui, &pills);
        }
        ui.add_space(8.0);

        if *confirm_delete {
            let message = cx
                .locale
                .format("tasks.delete_confirm", &[("title", &task.title)]);
            theme::notice(ui, Tone::Danger, &message);
            theme::dialog_actions(ui, |ui| {
                if ui
                    .add(theme::danger_button(ui, cx.t("common.delete")))
                    .clicked()
                {
                    act = Some(Act::Delete(task.id.clone()));
                }
                if ui
                    .add(theme::secondary_button(cx.t("common.cancel")))
                    .clicked()
                {
                    *confirm_delete = false;
                }
            });
        } else {
            if let Some(reason) = run_blocked(cx, task, run) {
                ui.label(theme::muted(ui, cx.t(reason)).small());
            }
            detail_footer(ui, cx, task, run, choice, confirm_delete, &mut act);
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
        ui.label(theme::semibold(
            cx.t(if form.id.is_some() {
                "tasks.form.edit_title"
            } else {
                "tasks.form.new_title"
            }),
            20.0,
        ));
        ui.add_space(8.0);
        let title = widgets::text_field(ui, cx.t("tasks.form.title"), &mut form.title);
        if title.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            act = Some(Act::Save);
        }
        widgets::text_area(ui, cx.t("tasks.form.description"), &mut form.description, 4);
        widgets::lines_field(ui, cx.t("tasks.form.criteria"), &mut form.criteria);
        ui.label(theme::muted(ui, cx.t("tasks.form.criteria_hint")).small());

        let names: Vec<String> = Priority::ALL
            .iter()
            .map(|p| label(cx.locale, "tasks.priority", p.key()))
            .collect();
        let options: Vec<(Priority, &str)> = Priority::ALL
            .into_iter()
            .zip(names.iter().map(String::as_str))
            .collect();
        ui.columns(2, |columns| {
            widgets::select(
                &mut columns[0],
                cx.t("tasks.form.priority"),
                "task-priority",
                &mut form.priority,
                &options,
            );
            widgets::text_field(&mut columns[1], cx.t("tasks.form.labels"), &mut form.labels);
        });
        ui.label(theme::muted(ui, cx.t("tasks.form.labels_hint")).small());

        theme::dialog_actions(ui, |ui| {
            if ui
                .add(theme::primary_button(ui, cx.t("common.save")))
                .clicked()
            {
                act = Some(Act::Save);
            }
            if ui
                .add(theme::secondary_button(cx.t("common.cancel")))
                .clicked()
            {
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

    // ---- The Run button ------------------------------------------------------------

    use crate::model::RunStatus;
    use crate::run::Runner;
    use crate::run::fake::{Scripted, one_agent, seeded, wait};
    use std::sync::atomic::Ordering;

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

    /// One frame of the screen in a central panel.
    fn draw_run(ctx: &egui::Context, state: &mut State, cx: &mut Ctx) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| show(state, ui, cx));
            },
        );
        output.textures_delta.clear();
    }

    #[test]
    fn the_run_button_says_why_it_is_off() {
        let seed = seeded("tasks-blocked", one_agent);
        let fake = Scripted::shared();
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
        let mut toasts = Toasts::default();
        let mut task = seed.ws.store.tasks().unwrap().remove(0);
        let info = |flows: usize, active: bool| RunInfo {
            flows: (0..flows)
                .map(|i| (format!("f{i}"), format!("F{i}")))
                .collect(),
            active,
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
        // A start that is preparing blocks it too.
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
    fn the_task_dialog_with_a_run_button_and_its_chooser_renders_in_every_language() {
        let seed = seeded("tasks-chooser", one_agent);
        let store = &seed.ws.store;
        // A second workflow makes the chooser appear.
        let mut input = crate::model::FlowInput::from_definition(&store.flow(&seed.flow).unwrap());
        input.name = "Second flow".into();
        store.create_flow(input).unwrap();
        let fake = Scripted::shared();
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake).unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        for locale in Locale::ALL {
            state.selected = Some(seed.task.clone());
            let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
            cx.locale = locale;
            draw_run(&ctx, &mut state, &mut cx);
            draw_run(&ctx, &mut state, &mut cx);
        }
        let info = state.run.as_ref().expect("read when the dialog opened");
        assert_eq!(info.flows.len(), 2);
        assert!(!info.active);
        assert!(toasts.is_empty());
    }

    #[test]
    fn a_workflow_fixed_after_the_dialog_first_opened_is_offered_when_it_opens_again() {
        let seed = seeded("tasks-reopen", one_agent);
        let store = &seed.ws.store;
        let fake = Scripted::shared();
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake).unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        let ctx = egui::Context::default();
        theme::install(&ctx);

        // The workflow cannot start when the dialog opens first...
        let flow = store.flow(&seed.flow).unwrap();
        let mut broken = crate::model::FlowInput::from_definition(&flow);
        let mut fan = crate::model::FlowNode::new("fan", crate::model::NodeKind::DynamicFanout);
        fan.depends_on = vec!["a".into()];
        broken.nodes.push(fan);
        store.save_flow(&seed.flow, broken).unwrap();
        open_task(&mut state, seed.task.clone());
        let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
        draw_run(&ctx, &mut state, &mut cx);
        assert!(state.run.as_ref().unwrap().flows.is_empty());

        // ...it is fixed under Settings, and opening the task again reads it again.
        store
            .save_flow(&seed.flow, crate::model::FlowInput::from_definition(&flow))
            .unwrap();
        draw_run(&ctx, &mut state, &mut cx);
        assert!(
            state.run.as_ref().unwrap().flows.is_empty(),
            "same dialog, same read"
        );
        state.selected = None;
        open_task(&mut state, seed.task.clone());
        assert!(state.run.is_none());
        draw_run(&ctx, &mut state, &mut cx);
        assert_eq!(state.run.as_ref().unwrap().flows.len(), 1);
    }

    #[test]
    fn starting_from_the_task_opens_the_runs_screen_and_a_stale_choice_is_refused() {
        let seed = seeded("tasks-start", one_agent);
        let store = &seed.ws.store;
        let fake = Scripted::shared();
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        state.selected = Some(seed.task.clone());

        // A workflow that is gone: a clear refusal, nothing started, the choice is read again.
        let flow = store.flow(&seed.flow).unwrap();
        store.remove(crate::store::FLOW, &seed.flow).unwrap();
        {
            let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
            assert!(start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        }
        assert_eq!(toasts.len(), 1);
        assert!(!state.go_to_runs && state.run.is_none());
        assert!(!runner.starting());

        // A workflow that can start: the runner starts it and the shell opens the Runs screen.
        store.put(crate::store::FLOW, &seed.flow, &flow).unwrap();
        {
            let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
            assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        }
        assert!(
            state.go_to_runs,
            "the shell is told to show the Runs screen"
        );
        assert!(state.selected.is_none());
        wait("the run to finish", || {
            store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Succeeded)
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);

        // Without a runner it says so instead of doing nothing.
        let before = toasts.len();
        let mut state = State::default();
        let mut cx = run_cx(&seed, &mut toasts, None);
        store.set_task_status(&seed.task, TaskStatus::Open).unwrap();
        assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
        assert_eq!(cx.toasts.len(), before + 1);
        assert!(!state.go_to_runs);
    }
}
