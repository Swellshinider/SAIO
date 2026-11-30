//! The window: a header with the project and navigation, and the active screen.

mod folder_picker;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui::{self, PanelState, RichText};
use folder_picker::FolderPicker;

use crate::error::Error;
use crate::i18n::Locale;
use crate::project::{self, Registry, Workspace};
use crate::run::{Backend, Notice, Runner};
use crate::theme::{self, Tone};
use crate::ui::{self, Ctx, Toasts};

/// How the app makes the backend of a project from its folder. The real one runs Git and the
/// native clients, and tests hand in a fake, so no test starts a client.
pub type BackendFactory = Box<dyn Fn(&Path) -> Arc<dyn Backend>>;

/// How often a frame is drawn while a run is live, so what the runner reports is shown
/// even when the operator does nothing, and how often while a start is preparing.
const LIVE_REPAINT: Duration = Duration::from_millis(500);
const STARTING_REPAINT: Duration = Duration::from_millis(100);

/// The open sidebar: its width until the operator drags it, and how far they may drag it.
/// Dragged below the rail's width it folds to the icon rail, which has a fixed width.
const SIDEBAR_DEFAULT: f32 = 248.0;
const SIDEBAR_RANGE: std::ops::RangeInclusive<f32> = 200.0..=420.0;
const RAIL_WIDTH: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tasks,
    Runs,
    Settings,
}

/// What the operator answers when asked whether to close with a run active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Stay,
    Stop,
}

/// Closing the window while a run is active asks first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Quit {
    #[default]
    Idle,
    /// The close was held back and the operator is being asked.
    Asking,
    /// The operator chose to stop: the runner is shutting down off the UI thread.
    Stopping,
    /// The operator chose to stop the run and quit, so the next close goes through.
    Leaving,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Agents,
    Workflows,
    Providers,
    Policies,
}

enum Mode {
    /// The folder has no project yet.
    Setup,
    Project(Box<Workspace>),
    Unavailable(Error),
    Closing(JoinHandle<()>),
}

#[derive(Default)]
struct Screens {
    tasks: ui::tasks::State,
    runs: ui::runs::State,
    agents: ui::agents::State,
    workflows: ui::workflows::State,
    providers: ui::providers::State,
    policies: ui::policies::State,
}

struct ProjectEntry {
    root: PathBuf,
    /// The engine of the open project. Declared before `mode` so it stops first, while the
    /// project's lock is still held: dropping it interrupts an active run.
    runner: Option<Runner>,
    mode: Mode,
    tab: Tab,
    settings_tab: SettingsTab,
    screens: Screens,
    setup: ui::setup::State,
    /// A run was active at the last change, so frames keep coming to show what it does.
    live: bool,
    /// The previous pass saw preparation or a queued resume.
    admitting: bool,
    /// The runner repaints the window when it has a notice.
    wired: bool,
    /// The tab drawn last, to tell when one is entered.
    drawn: Option<Tab>,
    expanded: bool,
}

pub struct App {
    projects: Vec<ProjectEntry>,
    selected: Option<PathBuf>,
    backend: BackendFactory,
    locale: Locale,
    registry: Registry,
    toasts: Toasts,
    title: String,
    quit: Quit,
    project_close: Option<PathBuf>,
    picker: Option<FolderPicker>,
    /// The sidebar is open, not folded to its icon rail.
    sidebar_open: bool,
}

impl ProjectEntry {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            runner: None,
            mode: Mode::Setup,
            tab: Tab::Tasks,
            settings_tab: SettingsTab::Agents,
            screens: Screens::default(),
            setup: ui::setup::State::default(),
            live: false,
            admitting: false,
            wired: false,
            drawn: None,
            expanded: false,
        }
    }

    fn name(&self) -> String {
        match &self.mode {
            Mode::Project(ws) => ws.info.name.clone(),
            _ => self.root.file_name().map_or_else(
                || self.root.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        }
    }

    fn status(&self, locale: Locale) -> Option<&str> {
        match self.mode {
            Mode::Setup => Some(locale.text("nav.project_loading")),
            Mode::Unavailable(Error::Locked) => Some(locale.text("nav.project_locked")),
            Mode::Unavailable(_) => Some(locale.text("nav.project_unavailable")),
            Mode::Closing(_) => Some(locale.text("nav.project_closing")),
            Mode::Project(_) if self.live => Some(locale.text("runs.status.running")),
            Mode::Project(_) => None,
        }
    }

    /// A run is active or a start is preparing one. When the store cannot say, it counts as
    /// active, so the close guard asks instead of letting a run be cut off unasked.
    fn run_in_progress(&self) -> bool {
        let (Some(runner), Mode::Project(ws)) = (&self.runner, &self.mode) else {
            return false;
        };
        runner.admitting() || ws.store.active_run().map_or(true, |run| run.is_some())
    }

    /// Has the runner repaint the window when it has something to say, so the result of a
    /// command shows at once even when no run is live and nothing else would draw.
    fn wire(&mut self, ctx: &egui::Context) {
        if let (false, Some(runner)) = (self.wired, &self.runner) {
            let ctx = ctx.clone();
            runner.on_notice(Arc::new(move || ctx.request_repaint()));
            self.wired = true;
        }
    }

    /// Takes what the runner reports: refresh the screens, and say what went wrong.
    fn tick(&mut self, ctx: &egui::Context, locale: Locale, toasts: &mut Toasts) {
        self.wire(ctx);
        if let Mode::Project(ws) = &self.mode {
            ui::providers::tick(
                &mut self.screens.providers,
                ctx,
                &mut Ctx {
                    ws,
                    locale,
                    toasts,
                    root: &self.root,
                    runner: self.runner.as_ref(),
                },
            );
        }
        let Some(runner) = &self.runner else {
            return;
        };
        // A start's notice can still be on its way when its flag clears: the waker repaints
        // when it arrives, so it is taken on the next pass.
        let admitting = runner.admitting();
        let mut changed = false;
        for notice in runner.notices() {
            changed = true;
            match notice {
                Notice::Changed(id) => {
                    self.screens.runs.changed(&id);
                    self.screens.tasks.refresh();
                }
                Notice::Failed(error) => {
                    let text = ui::error_text(locale, &error);
                    toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                    self.screens.runs.problem(error.code());
                    self.screens.runs.refused();
                }
            }
        }
        if self.admitting != admitting || changed {
            self.live = self.run_in_progress();
        }
        self.admitting = admitting;
        if admitting {
            ctx.request_repaint_after(STARTING_REPAINT);
        } else if self.live {
            ctx.request_repaint_after(LIVE_REPAINT);
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui, expanded: bool, locale: Locale) -> bool {
        use theme::icon;
        let text = |key| locale.text(key);
        let (tasks, runs) = (text("nav.tasks"), text("runs.title"));
        let live = self.live;
        let running = locale.text("runs.status.running");
        let mut selected_tab = false;
        let mut go = |ui: &mut egui::Ui, tab, settings_tab, icon, label: &str, live| {
            let selected =
                self.tab == tab && (tab != Tab::Settings || self.settings_tab == settings_tab);
            // The rail has no room for the dot's meaning, so it joins the label that is read
            // aloud and shown on hover.
            let label = if live && !expanded {
                format!("{label}: {running}")
            } else {
                label.to_owned()
            };
            if theme::nav_item(ui, icon, &label, selected, live, !expanded).clicked() {
                selected_tab = true;
                self.tab = tab;
                self.settings_tab = settings_tab;
            }
        };
        go(
            ui,
            Tab::Tasks,
            SettingsTab::Agents,
            icon::CHECK_CIRCLE,
            tasks,
            false,
        );
        go(ui, Tab::Runs, SettingsTab::Agents, icon::PLAY, runs, live);
        ui.add_space(18.0);
        if expanded {
            ui.label(theme::muted(ui, locale.text("nav.settings")).small());
            ui.add_space(4.0);
        } else {
            // The caption is gone, and its room stays so the items do not jump.
            ui.add_space(ui.text_style_height(&egui::TextStyle::Small) + 4.0);
        }
        for (tab, key, glyph) in [
            (SettingsTab::Agents, "settings.agents", icon::ROBOT),
            (
                SettingsTab::Workflows,
                "settings.workflows",
                icon::ARROW_CLOCKWISE,
            ),
            (SettingsTab::Providers, "settings.providers", icon::PLUG),
            (
                SettingsTab::Policies,
                "settings.policies",
                icon::SHIELD_CHECK,
            ),
        ] {
            go(ui, Tab::Settings, tab, glyph, locale.text(key), false);
        }
        selected_tab
    }

    fn stop(&mut self, ctx: &egui::Context) {
        let Mode::Project(_) = self.mode else { return };
        let Mode::Project(workspace) = std::mem::replace(&mut self.mode, Mode::Setup) else {
            unreachable!()
        };
        let runner = self.runner.take();
        if let Some(runner) = &runner {
            runner.request_shutdown();
        }
        let ctx = ctx.clone();
        self.mode = Mode::Closing(thread::spawn(move || {
            drop(runner);
            drop(workspace);
            ctx.request_repaint();
        }));
    }
}

impl App {
    pub fn launch(
        requested: Option<PathBuf>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
    ) -> Self {
        let desired = requested
            .clone()
            .or_else(|| registry.selected_project.clone());
        let roots = requested.map_or_else(|| registry.open_projects.clone(), |root| vec![root]);
        let mut app = Self::empty(locale, registry, backend);
        for root in roots {
            let root = project::canonical(&root).unwrap_or(root);
            if app.entry(&root).is_none() {
                app.add_entry(root);
            }
        }
        let selected = desired
            .map(|root| project::canonical(&root).unwrap_or(root))
            .filter(|root| app.entry(root).is_some())
            .or_else(|| app.projects.first().map(|entry| entry.root.clone()));
        if let Some(root) = selected {
            app.select(root);
        }
        app
    }

    fn empty(locale: Locale, registry: Registry, backend: BackendFactory) -> Self {
        Self {
            sidebar_open: !registry.sidebar_collapsed,
            projects: Vec::new(),
            selected: None,
            backend,
            locale,
            registry,
            toasts: Toasts::default(),
            title: String::new(),
            quit: Quit::Idle,
            project_close: None,
            picker: None,
        }
    }

    #[cfg(test)]
    fn new(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
    ) -> Self {
        let mut app = Self::empty(locale, registry, backend);
        app.projects.push(ProjectEntry::new(root.clone()));
        if let Some(workspace) = workspace {
            app.open(0, workspace);
        }
        app.select(root);
        app
    }

    fn entry(&self, root: &Path) -> Option<&ProjectEntry> {
        self.projects.iter().find(|entry| entry.root == root)
    }

    fn current(&self) -> Option<&ProjectEntry> {
        self.entry(self.selected.as_ref()?)
    }

    fn select(&mut self, root: PathBuf) {
        if let Some(entry) = self
            .projects
            .iter_mut()
            .find(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
            && self.selected.as_ref() != Some(&root)
        {
            entry.drawn = None;
            entry.expanded = true;
            self.selected = Some(root);
            self.save_session();
        }
    }

    fn save_session(&mut self) {
        self.registry.open_projects = self
            .projects
            .iter()
            .filter(|entry| !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        self.registry.selected_project.clone_from(&self.selected);
        self.registry.save();
    }

    fn add_entry(&mut self, root: PathBuf) {
        self.projects.push(ProjectEntry::new(root));
        self.load_entry(self.projects.len() - 1);
    }

    fn add_project(&mut self, root: PathBuf) {
        if self.entry(&root).is_none() {
            self.add_entry(root.clone());
        }
        self.select(root);
    }

    fn retry(&mut self, index: usize) {
        let old = &self.projects[index].root;
        if let Ok(root) = project::canonical(old)
            && old != &root
        {
            if let Some(entry) = self.entry(&root) {
                if !matches!(entry.mode, Mode::Closing(_)) {
                    self.projects.remove(index);
                    self.select(root);
                }
                return;
            }
            self.projects[index].root = root.clone();
            self.selected = Some(root);
        }
        self.load_entry(index);
        self.save_session();
    }

    fn load_entry(&mut self, index: usize) {
        match project::open(&self.projects[index].root) {
            Ok(workspace) => self.open(index, workspace),
            Err(Error::NotInitialized) => self.projects[index].mode = Mode::Setup,
            Err(error) => self.projects[index].mode = Mode::Unavailable(error),
        }
    }

    fn open(&mut self, index: usize, workspace: Workspace) {
        let entry = &mut self.projects[index];
        if let Ok(now) = workspace.store.now() {
            self.registry.touch(&workspace.info, &now);
        }
        match Runner::spawn(&project::db_path(&entry.root), (self.backend)(&entry.root)) {
            Ok(runner) => entry.runner = Some(runner),
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        entry.mode = Mode::Project(Box::new(workspace));
        entry.live = entry.run_in_progress();
        entry.wired = false;
    }

    pub fn window_title(&self) -> String {
        match self.current() {
            Some(ProjectEntry {
                mode: Mode::Project(ws),
                ..
            }) => self
                .locale
                .format("app.window_title", &[("name", &ws.info.name)]),
            _ => "SAIO".into(),
        }
    }

    fn run_in_progress(&self) -> bool {
        self.projects.iter().any(ProjectEntry::run_in_progress)
    }

    /// Handles notices and close requests even when the window is hidden.
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.projects
            .retain(|entry| !matches!(&entry.mode, Mode::Closing(worker) if worker.is_finished()));
        for entry in &mut self.projects {
            entry.tick(ctx, self.locale, &mut self.toasts);
        }
        if self
            .projects
            .iter()
            .any(|entry| matches!(entry.mode, Mode::Closing(_)))
        {
            ctx.request_repaint_after(STARTING_REPAINT);
        }
        self.close_request(ctx);
        if let Some(root) = &self.project_close
            && self
                .entry(root)
                .is_some_and(|entry| !entry.run_in_progress())
        {
            self.close_project(ctx, root.clone());
        }
    }

    /// Holds back the window's close while a run is active, and asks. A second request while
    /// the question is open, or while the run is being stopped, is held back too.
    fn close_request(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && self.quit != Quit::Leaving {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.quit == Quit::Idle {
                self.project_close = None;
                self.picker = None;
                if self.run_in_progress() {
                    self.quit = Quit::Asking;
                } else {
                    self.leave(ctx);
                }
            }
        }
        match self.quit {
            // It ended while the question was open: nothing is left to stop.
            Quit::Asking if !self.run_in_progress() => self.leave(ctx),
            // The runner is down: the window may close now.
            Quit::Stopping if self.projects.is_empty() => {
                self.quit = Quit::Leaving;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
            _ => {}
        }
    }

    /// The question, or the wait while the run stops.
    fn close_dialog(&mut self, ctx: &egui::Context) {
        let (mut stay, mut stop) = (false, false);
        let project = self
            .project_close
            .as_ref()
            .and_then(|root| self.entry(root));
        let asking = match self.quit {
            Quit::Asking => true,
            Quit::Idle if project.is_some() => true,
            Quit::Stopping => false,
            Quit::Idle | Quit::Leaving => return,
        };
        let modal = egui::Modal::new(egui::Id::unique("quit-guard")).show(ctx, |ui| {
            ui.set_width(440.0);
            if asking {
                let (title, body, action) = if let Some(entry) = project {
                    (
                        self.locale
                            .format("nav.close_project_title", &[("name", &entry.name())]),
                        "nav.close_project_body",
                        "nav.stop_project",
                    )
                } else {
                    (
                        self.locale.text("nav.close_window_title").to_owned(),
                        "nav.close_window_body",
                        "nav.stop_window",
                    )
                };
                theme::heading(ui, &title);
                ui.label(self.locale.text(body));
                theme::dialog_actions(ui, |ui| {
                    let quit = theme::danger_button(ui, self.locale.text(action));
                    stop = ui.add(quit).clicked();
                    stay = ui
                        .add(theme::secondary_button(self.locale.text("runs.close.stay")))
                        .clicked();
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.locale.text("nav.window_closing"));
                });
            }
        });
        if stop {
            self.answer(ctx, Answer::Stop);
        } else if asking && (stay || modal.should_close()) {
            self.answer(ctx, Answer::Stay);
        }
    }

    fn answer(&mut self, ctx: &egui::Context, answer: Answer) {
        if let Some(root) = self.project_close.take() {
            if answer == Answer::Stop {
                self.close_project(ctx, root);
            }
            return;
        }
        match answer {
            Answer::Stay => self.quit = Quit::Idle,
            Answer::Stop => self.leave(ctx),
        }
    }

    /// Stops the runner, which stops the agents and marks the run interrupted. That can wait
    /// on Git, so it happens on its own thread while the window shows that it is stopping,
    /// and the window closes when it is done.
    fn leave(&mut self, ctx: &egui::Context) {
        self.save_session();
        self.quit = Quit::Stopping;
        for entry in &mut self.projects {
            entry.stop(ctx);
        }
        self.projects
            .retain(|entry| matches!(entry.mode, Mode::Closing(_)));
    }

    fn request_project_close(&mut self, ctx: &egui::Context, root: PathBuf) {
        if self.entry(&root).is_some_and(ProjectEntry::run_in_progress) {
            self.project_close = Some(root);
        } else {
            self.close_project(ctx, root);
        }
    }

    fn close_project(&mut self, ctx: &egui::Context, root: PathBuf) {
        self.project_close = None;
        if let Some(index) = self.projects.iter().position(|entry| entry.root == root) {
            match self.projects[index].mode {
                Mode::Project(_) => self.projects[index].stop(ctx),
                Mode::Closing(_) => return,
                _ => {
                    self.projects.remove(index);
                }
            }
        }
        if self.selected.as_ref() == Some(&root) {
            self.selected = None;
            if let Some(entry) = self
                .projects
                .iter()
                .find(|entry| !matches!(entry.mode, Mode::Closing(_)))
            {
                self.select(entry.root.clone());
                return;
            }
        }
        self.save_session();
    }

    /// Switches the language and remembers the choice.
    fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.registry.locale = Some(locale.code().to_owned());
        self.registry.save();
    }

    /// The language menu, shared by the sidebar and the setup bar.
    fn language_menu(&mut self, ui: &mut egui::Ui) {
        let before = self.locale;
        let mut chosen = before;
        egui::ComboBox::from_id_salt("language")
            .selected_text(theme::labeled(theme::icon::GLOBE, before.label()))
            .width(ui.available_width() - 24.0)
            .show_ui(ui, |ui| {
                for locale in Locale::ALL {
                    ui.selectable_value(&mut chosen, locale, locale.label());
                }
            })
            .response
            .on_hover_text(before.text("header.language"));
        if chosen != before {
            self.set_locale(chosen);
        }
    }

    /// The language menu of the icon rail: a globe that lists the languages.
    fn language_button(&mut self, ui: &mut egui::Ui) {
        let label = self.locale.text("header.language");
        let mut chosen = self.locale;
        let button = egui::Button::new(RichText::new(theme::icon::GLOBE).size(17.0))
            .frame_when_inactive(false)
            .min_size(egui::vec2(32.0, 32.0));
        let (response, menu) = egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
            for locale in Locale::ALL {
                if ui
                    .selectable_label(locale == chosen, locale.label())
                    .clicked()
                {
                    chosen = locale;
                    ui.close();
                }
            }
        });
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if menu.is_none() {
            // Not over the open menu, which would hide the languages.
            response.on_hover_text(label);
        }
        if chosen != self.locale {
            self.set_locale(chosen);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, expanded: bool) -> bool {
        use theme::icon;
        let (toggle_icon, toggle_label) = if expanded {
            (icon::CARET_DOUBLE_LEFT, self.locale.text("nav.collapse"))
        } else {
            (icon::CARET_DOUBLE_RIGHT, self.locale.text("nav.expand"))
        };
        let toggled = if expanded {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                theme::icon_button(ui, toggle_icon, toggle_label, true).clicked()
            })
            .inner
        } else {
            ui.vertical_centered(|ui| theme::icon_button(ui, toggle_icon, toggle_label, true))
                .inner
                .clicked()
        };
        egui::Panel::bottom("nav-language")
            .resizable(false)
            .exact_size(36.0)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                if expanded {
                    self.language_menu(ui);
                } else {
                    ui.vertical_centered(|ui| self.language_button(ui));
                }
            });
        let add = self.locale.text("nav.add_project");
        let add_clicked = if expanded {
            ui.button(theme::labeled(icon::PLUS, add)).clicked()
        } else {
            ui.vertical_centered(|ui| theme::icon_button(ui, icon::PLUS, add, true))
                .inner
                .clicked()
        };
        if add_clicked {
            let start = self
                .selected
                .clone()
                .or_else(|| std::env::current_dir().ok());
            self.picker = Some(FolderPicker::new(
                start.unwrap_or_else(|| PathBuf::from(".")),
            ));
        }
        ui.add_space(10.0);
        if expanded {
            self.project_list(ui);
        } else {
            self.project_rail(ui);
        }
        toggled
    }

    fn project_list(&mut self, ui: &mut egui::Ui) {
        use theme::icon;
        let locale = self.locale;
        let mut select = None;
        let mut close = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for entry in &mut self.projects {
                let selected = self.selected.as_ref() == Some(&entry.root);
                let closing = matches!(entry.mode, Mode::Closing(_));
                ui.push_id(entry.root.clone(), |ui| {
                    let name = entry.name();
                    ui.horizontal(|ui| {
                        if matches!(entry.mode, Mode::Project(_)) {
                            let (glyph, key) = if entry.expanded {
                                (icon::ARROW_DOWN, "nav.collapse")
                            } else {
                                (icon::CARET_DOUBLE_RIGHT, "nav.expand")
                            };
                            if theme::icon_button(ui, glyph, locale.text(key), true).clicked() {
                                entry.expanded = !entry.expanded;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::icon_button(
                                ui,
                                icon::X,
                                locale.text("nav.close_project"),
                                !closing,
                            )
                            .clicked()
                            {
                                close = Some(entry.root.clone());
                            }
                            if ui
                                .add_enabled(
                                    !closing,
                                    egui::Button::selectable(selected, &name).truncate(),
                                )
                                .on_hover_text(entry.root.display().to_string())
                                .clicked()
                            {
                                select = Some(entry.root.clone());
                            }
                        });
                    });
                    if let Some(status) = entry.status(locale) {
                        ui.label(theme::muted(ui, status).small());
                    }
                    if entry.expanded
                        && matches!(entry.mode, Mode::Project(_))
                        && entry.tabs(ui, true, locale)
                    {
                        select = Some(entry.root.clone());
                    }
                });
                ui.add_space(8.0);
            }
        });
        if let Some(root) = select {
            self.select(root);
        }
        if let Some(root) = close {
            self.request_project_close(ui.ctx(), root);
        }
    }

    fn project_rail(&mut self, ui: &mut egui::Ui) {
        let locale = self.locale;
        let mut select = None;
        let mut close = None;
        ui.vertical_centered(|ui| {
            let label = locale.text("nav.projects");
            let caption = self.current().map(|entry| entry.name()).unwrap_or_default();
            let glyph = caption
                .chars()
                .next()
                .map_or("…".to_owned(), |letter| letter.to_string());
            let button =
                egui::Button::new(RichText::new(glyph).size(17.0)).min_size(egui::vec2(32.0, 32.0));
            let (response, menu) = egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
                for entry in &self.projects {
                    let name = entry.name();
                    let enabled = !matches!(entry.mode, Mode::Closing(_));
                    let selected = self.selected.as_ref() == Some(&entry.root);
                    ui.push_id(&entry.root, |ui| {
                        ui.horizontal(|ui| {
                            let name = match entry.status(locale) {
                                Some(status) => format!("{name} · {status}"),
                                None => name,
                            };
                            if ui
                                .add_enabled(enabled, egui::Button::selectable(selected, name))
                                .clicked()
                            {
                                select = Some(entry.root.clone());
                                ui.close();
                            }
                            if theme::icon_button(
                                ui,
                                theme::icon::X,
                                locale.text("nav.close_project"),
                                enabled,
                            )
                            .clicked()
                            {
                                close = Some(entry.root.clone());
                                ui.close();
                            }
                        });
                    });
                }
                if self.projects.is_empty() {
                    ui.label(locale.text("nav.empty_projects"));
                }
            });
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            if menu.is_none() {
                response.on_hover_text(label);
            }
        });
        if let Some(root) = select {
            self.select(root);
        }
        if let Some(root) = close {
            self.request_project_close(ui.ctx(), root);
        }
        if let Some(root) = &self.selected
            && let Some(entry) = self.projects.iter_mut().find(|entry| &entry.root == root)
            && matches!(entry.mode, Mode::Project(_))
        {
            entry.tabs(ui, false, locale);
        }
    }

    /// Keeps the sidebar layout across runs: folded or open when that changes, and the width
    /// once a drag has ended. egui stores a panel's size only when it is settled, not while it
    /// is dragged or sliding, so one save follows each change, never one per frame.
    ///
    /// `room` is the width the window leaves for the panel. On a narrow window egui clamps
    /// the panel to it before storing, and that smaller width is not what the operator chose.
    fn remember_sidebar(&mut self, ctx: &egui::Context, nav: egui::Id, room: f32) {
        let mut changed = self.registry.sidebar_collapsed == self.sidebar_open;
        self.registry.sidebar_collapsed = !self.sidebar_open;
        if let Some(state) = PanelState::load(ctx, nav) {
            let width = state.size().x;
            let stored = self.registry.sidebar_width.unwrap_or(SIDEBAR_DEFAULT);
            let squeezed = width < stored && width >= room - 1.0;
            if (width - stored).abs() >= 1.0 && SIDEBAR_RANGE.contains(&width) && !squeezed {
                self.registry.sidebar_width = Some(width);
                changed = true;
            }
        }
        if changed {
            self.registry.save();
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self
            .projects
            .iter()
            .position(|entry| Some(&entry.root) == self.selected.as_ref())
        else {
            ui.label(self.locale.text("nav.empty_projects"));
            return;
        };
        let entry = &mut self.projects[index];
        match &entry.mode {
            Mode::Setup => {
                let created = ui::setup::show(
                    &mut entry.setup,
                    ui,
                    self.locale,
                    &entry.root,
                    &self.registry,
                    &mut self.toasts,
                );
                if let Some(workspace) = created {
                    self.open(index, workspace);
                    self.save_session();
                }
                return;
            }
            Mode::Unavailable(error) => {
                let name = entry.name();
                theme::heading(ui, &name);
                ui.label(entry.root.display().to_string());
                theme::notice(ui, Tone::Danger, &ui::error_text(self.locale, error));
                if ui.button(self.locale.text("nav.retry_project")).clicked() {
                    self.retry(index);
                }
                return;
            }
            Mode::Closing(_) => return,
            Mode::Project(_) => {}
        }
        if entry.drawn != Some(entry.tab) {
            // What the Runs screen lists (tasks, workflows and what they need) may have changed
            // under the other tabs, so entering it reads again.
            if entry.tab == Tab::Runs {
                entry.screens.runs.entered();
            }
            entry.drawn = Some(entry.tab);
        }
        let Mode::Project(ws) = &entry.mode else {
            return;
        };
        let mut cx = Ctx {
            ws,
            locale: self.locale,
            toasts: &mut self.toasts,
            root: &entry.root,
            runner: entry.runner.as_ref(),
        };
        match (entry.tab, entry.settings_tab) {
            (Tab::Tasks, _) => {
                ui::tasks::show(&mut entry.screens.tasks, ui, &mut cx);
                if std::mem::take(&mut entry.screens.tasks.go_to_runs) {
                    entry.screens.runs.follow_next();
                    entry.tab = Tab::Runs;
                }
            }
            (Tab::Runs, _) => ui::runs::show(&mut entry.screens.runs, ui, &mut cx),
            (Tab::Settings, SettingsTab::Agents) => {
                ui::agents::show(&mut entry.screens.agents, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Workflows) => {
                ui::workflows::show(&mut entry.screens.workflows, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Providers) => {
                ui::providers::show(&mut entry.screens.providers, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Policies) => {
                ui::policies::show(&mut entry.screens.policies, ui, &mut cx)
            }
        }
    }

    /// One drawn pass, as eframe does it: `logic`, then `draw`. Tests drive it without a window.
    #[cfg(test)]
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        self.logic(ui.ctx());
        self.draw(ui);
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let title = self.window_title();
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        let p = theme::palette(ui);
        if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            self.close_dialog(ui.ctx());
            return;
        }
        {
            let frame = egui::Frame::new()
                .fill(p.sidebar)
                .inner_margin(egui::Margin::symmetric(14, 20));
            let rail = egui::Panel::left("nav-rail")
                .resizable(false)
                .exact_size(RAIL_WIDTH)
                .frame(frame);
            let nav = egui::Panel::left("nav")
                .resizable(true)
                .default_size(self.registry.sidebar_width.unwrap_or(SIDEBAR_DEFAULT))
                .size_range(SIDEBAR_RANGE)
                .frame(frame);
            let nav_id = ui.scope_id().with("nav");
            let room = ui.available_width();
            let mut open = self.sidebar_open;
            let toggled = egui::Panel::show_switched(ui, &mut open, rail, nav, |ui, expanded| {
                self.sidebar(ui, expanded)
            })
            .inner;
            // A drag or a double click on the edge already changed `open`, and wins over a
            // click on the toggle in the same frame.
            self.sidebar_open = if open != self.sidebar_open {
                open
            } else {
                open != toggled
            };
            self.remember_sidebar(ui.ctx(), nav_id, room);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(24, 20)),
            )
            .show(ui, |ui| {
                let project = self.selected.clone();
                ui.push_id(project, |ui| self.body(ui));
            });
        if let Some(action) = self
            .picker
            .as_mut()
            .and_then(|picker| picker.show(ui.ctx(), self.locale))
        {
            self.picker = None;
            if let folder_picker::Action::Select(root) = action {
                self.add_project(root);
            }
        }
        self.close_dialog(ui.ctx());
        self.toasts.show(ui.ctx());
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        App::logic(self, ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use crate::project::{self, CreateRequest, tests::Scratch};
    use crate::run::Command;
    use crate::run::fake::{Scripted, Seed, seeded, wait};
    use crate::ui::runs::testkit::{flow_nodes, seed_runs};
    use std::sync::atomic::Ordering;

    fn factory(fake: &Arc<Scripted>) -> BackendFactory {
        let fake = fake.clone();
        Box::new(move |_| fake.clone())
    }

    /// One frame. `close` sends the window's close request with it. Returns what the app
    /// asked the window to do.
    fn frame(app: &mut App, ctx: &egui::Context, close: bool) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        if close {
            let root = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            root.events.push(egui::ViewportEvent::Close);
        }
        let mut output = ctx.run_ui(input, |ui| app.frame(ui));
        output.textures_delta.clear();
        output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .map(|v| v.commands)
            .unwrap_or_default()
    }

    fn run_frames(app: &mut App, ctx: &egui::Context, frames: usize) {
        for _ in 0..frames {
            frame(app, ctx, false);
        }
    }

    /// Draws frames until `done` holds, as the window does while a run is live. Returns what
    /// the app asked the window to do meanwhile.
    fn until(
        app: &mut App,
        ctx: &egui::Context,
        what: &str,
        done: impl Fn(&App) -> bool,
    ) -> Vec<egui::ViewportCommand> {
        let mut seen = Vec::new();
        wait(what, || {
            seen.extend(frame(app, ctx, false));
            done(app)
        });
        seen
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        ctx
    }

    fn store(app: &App) -> &crate::store::Store {
        let Mode::Project(ws) = &app.current().unwrap().mode else {
            panic!("no project is open");
        };
        &ws.store
    }

    fn first_run(app: &App) -> Option<Run> {
        store(app).runs().unwrap().into_iter().next()
    }

    #[test]
    fn restores_the_saved_list_and_selection_but_an_explicit_path_opens_alone() {
        let fake = Scripted::shared();
        let config = Scratch::new("session-registry");
        let file = config.0.join("recent.json");
        let first = Scratch::new("session-first");
        let second = Scratch::new("session-second");
        let a = project::canonical(&first.0).unwrap();
        let b = project::canonical(&second.0).unwrap();
        std::fs::write(&file, r#"{"projects":[],"locale":"es"}"#).unwrap();
        let mut app = App::launch(
            None,
            Locale::Spanish,
            Registry::load_from(&file).saving_to(file.clone()),
            factory(&fake),
        );
        assert!(app.projects.is_empty());
        let ctx = context();
        run_frames(&mut app, &ctx, 2);
        app.add_project(a.clone());
        app.add_project(b.clone());
        app.add_project(a.clone());
        assert_eq!(app.projects.len(), 2);
        app.leave(&ctx);
        let saved = Registry::load_from(&file);
        assert_eq!(saved.open_projects, [a.clone(), b.clone()]);
        assert_eq!(saved.selected_project.as_ref(), Some(&a));

        let restored = App::launch(None, Locale::Spanish, saved.clone(), factory(&fake));
        assert_eq!(restored.selected, Some(a));
        assert_eq!(restored.projects.len(), 2);
        let explicit = App::launch(Some(b.clone()), Locale::Spanish, saved, factory(&fake));
        assert_eq!(explicit.selected, Some(b));
        assert_eq!(explicit.projects.len(), 1);
    }

    #[test]
    fn a_locked_entry_starts_no_runner_and_can_be_retried() {
        let fake = Scripted::shared();
        let seed = seeded("lock-retry", flow_nodes);
        let root = project::canonical(&seed.dir.0).unwrap();
        let mut app = App::launch(
            Some(root.clone()),
            Locale::English,
            Registry::default(),
            factory(&fake),
        );
        let locked = app.entry(&root).unwrap();
        assert!(matches!(locked.mode, Mode::Unavailable(Error::Locked)));
        assert!(locked.runner.is_none());
        let ctx = context();
        run_frames(&mut app, &ctx, 2);
        drop(seed.ws);
        app.retry(0);
        assert!(app.entry(&root).unwrap().runner.is_some());
        assert_eq!(app.registry.projects.len(), 1);
        app.request_project_close(&ctx, root.clone());
        until(&mut app, &ctx, "the lock to be released", |app| {
            app.entry(&root).is_none()
        });
        assert!(app.registry.open_projects.is_empty());
        assert_eq!(
            app.registry.projects.len(),
            1,
            "the project is still offered for copy-from"
        );
        assert!(project::open(&root).is_ok());
    }

    #[test]
    fn the_sidebar_keeps_project_actions_visible_above_the_language_menu() {
        fn visible_y(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<f32> {
            fn text_position(shape: &egui::Shape, clip: egui::Rect, label: &str) -> Option<f32> {
                match shape {
                    egui::Shape::Vec(shapes) => shapes
                        .iter()
                        .find_map(|shape| text_position(shape, clip, label)),
                    egui::Shape::Text(text)
                        if text.galley.text().contains(label) && clip.contains(text.pos) =>
                    {
                        Some(text.pos.y)
                    }
                    _ => None,
                }
            }
            shapes
                .iter()
                .find_map(|shape| text_position(&shape.shape, shape.clip_rect, label))
        }
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("sidebar-actions", &fake);
        let ctx = context();
        run_frames(&mut app, &ctx, 3);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 520.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| app.frame(ui));
        let add = visible_y(&output.shapes, "Add project").expect("Add project is visible");
        let tasks = visible_y(&output.shapes, "Tasks").expect("Tasks is visible");
        let language = visible_y(&output.shapes, "English").expect("Language menu is visible");
        assert!(add < tasks && tasks < language);
    }

    #[test]
    fn runs_continue_in_both_projects_and_window_close_checks_the_background_project() {
        let left = Scripted::shared();
        let right = Scripted::shared();
        let (_dir, mut app, left_task, left_flow) = app_on("parallel-left", &left);
        let a = app.selected.clone().unwrap();
        let seed = seeded("parallel-right", flow_nodes);
        let b = project::canonical(&seed.dir.0).unwrap();
        drop(seed.ws);
        let backend_a = left.clone();
        let backend_b = right.clone();
        let root_a = a.clone();
        app.backend = Box::new(move |root| {
            if root == root_a {
                backend_a.clone()
            } else {
                backend_b.clone()
            }
        });
        app.add_project(b.clone());
        for fake in [&left, &right] {
            fake.hold_agent.store(true, Ordering::SeqCst);
        }
        app.entry(&a)
            .unwrap()
            .runner
            .as_ref()
            .unwrap()
            .start(&left_task, &left_flow)
            .unwrap();
        app.entry(&b)
            .unwrap()
            .runner
            .as_ref()
            .unwrap()
            .start(&seed.task, &seed.flow)
            .unwrap();
        let ctx = context();
        until(&mut app, &ctx, "both projects to have a live run", |app| {
            app.projects.iter().all(|entry| entry.live)
        });
        wait("both agents to launch", || {
            !left.launched.lock().unwrap().is_empty() && !right.launched.lock().unwrap().is_empty()
        });
        app.request_project_close(&ctx, b.clone());
        assert_eq!(app.project_close.as_ref(), Some(&b));
        app.answer(&ctx, Answer::Stop);
        until(
            &mut app,
            &ctx,
            "only the background run to stay live",
            |app| app.entry(&b).is_none(),
        );
        assert!(app.entry(&a).unwrap().run_in_progress());
        // A setup selection has no runner, but closing the window still asks about A.
        let setup = Scratch::new("parallel-setup");
        app.add_project(project::canonical(&setup.0).unwrap());
        assert!(matches!(app.current().unwrap().mode, Mode::Setup));
        assert!(hidden_pass(&mut app, &ctx, true).contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);
    }

    #[test]
    fn project_close_holds_the_lock_while_a_run_is_preparing() {
        let fake = Scripted::shared();
        let (_dir, mut app, task, flow) = app_on("prepare-lock", &fake);
        let root = app.selected.clone().unwrap();
        let ctx = context();
        fake.git.hold.store(true, Ordering::SeqCst);
        app.current()
            .unwrap()
            .runner
            .as_ref()
            .unwrap()
            .start(&task, &flow)
            .unwrap();
        wait("Git to begin preparation", || {
            fake.git.entered.load(Ordering::SeqCst)
        });
        app.request_project_close(&ctx, root.clone());
        assert_eq!(app.project_close.as_ref(), Some(&root));
        app.answer(&ctx, Answer::Stop);
        let other = Scratch::new("preparing-neighbor");
        app.add_project(project::canonical(&other.0).unwrap());
        run_frames(&mut app, &ctx, 2);
        assert!(matches!(app.current().unwrap().mode, Mode::Setup));
        assert!(matches!(project::open(&root), Err(Error::Locked)));
        fake.git.hold.store(false, Ordering::SeqCst);
        until(&mut app, &ctx, "the project shutdown to finish", |app| {
            app.entry(&root).is_none()
        });
        let workspace = project::open(&root).unwrap();
        assert_eq!(
            workspace.store.runs().unwrap()[0].status,
            RunStatus::Interrupted
        );
        assert!(fake.launched.lock().unwrap().is_empty());
    }

    /// An app on a seeded project (a task, and a flow of an agent, a gate and an agent)
    /// whose runner is built on `fake`.
    fn app_on(label: &str, fake: &Arc<Scripted>) -> (Scratch, App, String, String) {
        let Seed {
            dir,
            ws,
            task,
            flow,
            ..
        } = seeded(label, |profile| {
            let mut a = FlowNode::new("a", NodeKind::Agent);
            a.profile_id = Some(profile.into());
            let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
            gate.depends_on = vec!["a".into()];
            let mut b = FlowNode::new("b", NodeKind::Agent);
            b.profile_id = Some(profile.into());
            b.depends_on = vec!["gate".into()];
            vec![a, gate, b]
        });
        let app = App::new(
            dir.0.clone(),
            Some(ws),
            Locale::English,
            Registry::default(),
            factory(fake),
        );
        (dir, app, task, flow)
    }

    fn act(app: &mut App, act: ui::runs::Act) {
        let entry = app
            .projects
            .iter_mut()
            .find(|entry| Some(&entry.root) == app.selected.as_ref())
            .unwrap();
        let Mode::Project(ws) = &entry.mode else {
            panic!("no project is open");
        };
        let mut cx = Ctx {
            ws,
            locale: app.locale,
            toasts: &mut app.toasts,
            root: &entry.root,
            runner: entry.runner.as_ref(),
        };
        ui::runs::apply(&mut entry.screens.runs, &mut cx, act);
    }

    /// Every screen draws in every language and both themes without panicking.
    #[test]
    fn every_screen_renders_headless() {
        let fake = Scripted::shared();
        let seed = seeded("render", flow_nodes);
        seed_runs(&seed.ws.store, &seed.task, &seed.flow);
        let mut app = App::new(
            seed.dir.0.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
        );
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let ctx = context();
            ctx.set_theme(theme);
            for locale in Locale::ALL {
                app.locale = locale;
                for (tab, settings_tab) in [
                    (Tab::Tasks, SettingsTab::Agents),
                    (Tab::Runs, SettingsTab::Agents),
                    (Tab::Settings, SettingsTab::Agents),
                    (Tab::Settings, SettingsTab::Workflows),
                    (Tab::Settings, SettingsTab::Providers),
                    (Tab::Settings, SettingsTab::Policies),
                ] {
                    (app.projects[0].tab, app.projects[0].settings_tab) = (tab, settings_tab);
                    // An animated swap of the sidebar takes more than one frame.
                    for open in [true, false] {
                        app.sidebar_open = open;
                        run_frames(&mut app, &ctx, 3);
                    }
                }
            }
        }
        assert!(app.toasts.is_empty());
    }

    /// The outer width of the open sidebar and of the icon rail, as egui last stored them.
    fn panel_widths(app: &mut App, ctx: &egui::Context) -> (Option<f32>, Option<f32>) {
        let mut ids = None;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            app.frame(ui);
            ids = Some((ui.scope_id().with("nav"), ui.scope_id().with("nav-rail")));
        });
        let (nav, rail) = ids.unwrap();
        let width = |id| PanelState::load(ctx, id).map(|state| state.size().x);
        (width(nav), width(rail))
    }

    #[test]
    fn the_sidebar_starts_at_its_stored_width_and_does_not_drift() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("sidebar-width", &fake);
        app.registry.sidebar_width = Some(320.0);
        let ctx = context();
        run_frames(&mut app, &ctx, 3);
        let (nav, _) = panel_widths(&mut app, &ctx);
        assert_eq!(nav, Some(320.0));
        assert_eq!(app.registry.sidebar_width, Some(320.0), "nothing to save");

        // Without a stored width it is the default, and that is not stored either.
        let (_other, mut second, ..) = app_on("sidebar-default", &fake);
        let ctx = context();
        run_frames(&mut second, &ctx, 3);
        assert_eq!(panel_widths(&mut second, &ctx).0, Some(SIDEBAR_DEFAULT));
        assert_eq!(second.registry.sidebar_width, None);
    }

    /// Makes egui's stored size of the open sidebar `width`, as if a drag had just ended.
    fn store_nav_width(ctx: &egui::Context, id: egui::Id, width: f32) {
        let outer_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0));
        ctx.data_mut(|d| d.insert_persisted(id, PanelState { outer_rect }));
    }

    fn nav_id(ctx: &egui::Context) -> egui::Id {
        let mut id = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            id = Some(ui.scope_id().with("nav"));
        });
        output.textures_delta.clear();
        id.unwrap()
    }

    #[test]
    fn a_settled_width_is_saved_once_and_reaches_the_file() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("sidebar-save", &fake);
        let config = Scratch::new("sidebar-config");
        let file = config.0.join("recent.json");
        app.registry = Registry::default().saving_to(file.clone());
        let ctx = context();
        run_frames(&mut app, &ctx, 3);
        assert!(!file.exists(), "nothing changed, so nothing is written");
        let id = nav_id(&ctx);

        store_nav_width(&ctx, id, 340.0);
        run_frames(&mut app, &ctx, 1);
        assert_eq!(app.registry.sidebar_width, Some(340.0));
        assert_eq!(Registry::load_from(&file).sidebar_width, Some(340.0));

        // A change of less than a point is not a change.
        store_nav_width(&ctx, id, 340.4);
        run_frames(&mut app, &ctx, 1);
        assert_eq!(app.registry.sidebar_width, Some(340.0));

        // Folding it is kept too.
        app.sidebar_open = false;
        run_frames(&mut app, &ctx, 1);
        assert!(Registry::load_from(&file).sidebar_collapsed);
    }

    #[test]
    fn a_width_outside_the_range_or_squeezed_by_the_window_is_not_saved() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("sidebar-squeeze", &fake);
        let ctx = context();
        run_frames(&mut app, &ctx, 1);
        let id = nav_id(&ctx);
        app.registry.sidebar_width = Some(420.0);

        store_nav_width(&ctx, id, 150.0);
        app.remember_sidebar(&ctx, id, 1200.0);
        assert_eq!(app.registry.sidebar_width, Some(420.0), "below the range");

        // On a window that leaves only 300 points, egui stores 300 for a panel meant to be 420.
        store_nav_width(&ctx, id, 300.0);
        app.remember_sidebar(&ctx, id, 300.0);
        assert_eq!(app.registry.sidebar_width, Some(420.0), "squeezed");

        // The same width on a window with room is a choice.
        app.remember_sidebar(&ctx, id, 1200.0);
        assert_eq!(app.registry.sidebar_width, Some(300.0));
    }

    #[test]
    fn the_app_opens_with_the_sidebar_the_registry_remembers() {
        let fake = Scripted::shared();
        for collapsed in [false, true] {
            let seed = seeded("sidebar-new", flow_nodes);
            let mut registry = Registry::default();
            registry.sidebar_collapsed = collapsed;
            let app = App::new(
                seed.dir.0.clone(),
                Some(seed.ws),
                Locale::English,
                registry,
                factory(&fake),
            );
            assert_eq!(app.sidebar_open, !collapsed);
        }
    }

    #[test]
    fn a_collapsed_sidebar_is_the_rail_and_the_choice_is_remembered() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("sidebar-rail", &fake);
        app.registry.sidebar_collapsed = true;
        app.sidebar_open = false;
        let ctx = context();
        run_frames(&mut app, &ctx, 3);
        assert_eq!(panel_widths(&mut app, &ctx).1, Some(RAIL_WIDTH));
        assert!(app.registry.sidebar_collapsed);

        app.sidebar_open = true;
        run_frames(&mut app, &ctx, 30);
        assert!(!app.registry.sidebar_collapsed);
        assert_eq!(panel_widths(&mut app, &ctx).0, Some(SIDEBAR_DEFAULT));

        app.sidebar_open = false;
        run_frames(&mut app, &ctx, 30);
        assert!(app.registry.sidebar_collapsed);
    }

    #[test]
    fn setup_renders_and_creating_opens_the_project() {
        let dir = Scratch::new("setup");
        let fake = Scripted::shared();
        let mut app = App::new(
            dir.0.clone(),
            None,
            Locale::PortugueseBrazil,
            Registry::default(),
            factory(&fake),
        );
        assert_eq!(app.window_title(), "SAIO");
        assert!(app.projects[0].runner.is_none());
        let ctx = context();
        run_frames(&mut app, &ctx, 2);

        let workspace = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
                defaults: false,
            },
        )
        .unwrap();
        app.open(0, workspace);
        app.save_session();
        assert_eq!(app.window_title(), "Demo · SAIO");
        assert_eq!(app.registry.projects[0].name, "Demo");
        assert!(
            app.projects[0].runner.is_some(),
            "creating a project builds its runner"
        );
    }

    /// From the Runs screen's own state to a finished run, on a fake backend.
    #[test]
    fn a_run_goes_from_the_screen_through_an_approval_to_success() {
        let fake = Scripted::shared();
        let (_dir, mut app, task, _flow) = app_on("flow", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        // The first frame fills the start form with the first task and workflow.
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        assert!(app.toasts.is_empty());

        // The run waits at its gate, after the first agent.
        until(&mut app, &ctx, "the run to wait at the gate", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
        let run = first_run(&app).unwrap();
        let approval = store(&app)
            .approvals(&run.id)
            .unwrap()
            .into_iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .expect("the gate asks");
        assert!(ui::runs::can_decide(&run, &approval));
        assert_eq!(
            store(&app).tasks().unwrap()[0].status,
            TaskStatus::InProgress
        );

        act(&mut app, ui::runs::Act::Send(Command::Approve(approval.id)));
        until(&mut app, &ctx, "the run to succeed", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
        });
        assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a", "b"]);
        // The runner reported the end, so nothing is left live.
        until(&mut app, &ctx, "the app to see the end", |app| {
            !app.projects[0].live
        });
        assert!(app.toasts.is_empty());
        assert_eq!(store(&app).tasks().unwrap()[0].id, task);
    }

    #[test]
    fn a_refusal_reaches_the_operator_and_creates_nothing() {
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let (_dir, mut app, ..) = app_on("refused", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        until(&mut app, &ctx, "the refusal", |app| !app.toasts.is_empty());
        assert!(store(&app).runs().unwrap().is_empty());
        // The refusal stays on the screen after the toast is gone.
        assert!(app.projects[0].screens.runs.has_problem("not_a_git_repo"));
    }

    /// The owner's rule: Git can take a minute, and the window must not wait for it.
    #[test]
    fn starting_a_run_never_blocks_the_window() {
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let (_dir, mut app, ..) = app_on("nonblocking", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);

        // Git is held, so a start that waited for it would never come back here.
        act(&mut app, ui::runs::Act::Start);
        wait("git was asked", || fake.git.entered.load(Ordering::SeqCst));
        assert!(app_runner_starting(&app));
        // The window keeps drawing, and shows that a start is under way.
        run_frames(&mut app, &ctx, 20);
        assert!(app_runner_starting(&app));
        assert!(app.run_in_progress());
        assert!(store(&app).runs().unwrap().is_empty());

        // A second start while one prepares is refused, and nothing else happens.
        act(&mut app, ui::runs::Act::Start);
        assert!(!app.toasts.is_empty());
        assert!(app.projects[0].screens.runs.has_problem("run_active"));

        fake.git.hold.store(false, Ordering::SeqCst);
        until(&mut app, &ctx, "the run to wait at its gate", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
        });
        until(&mut app, &ctx, "the start to end", |app| {
            !app_runner_starting(app)
        });
    }

    fn app_runner_starting(app: &App) -> bool {
        app.projects[0]
            .runner
            .as_ref()
            .is_some_and(|r| r.starting())
    }

    #[test]
    fn closing_without_a_run_skips_confirmation() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("close-idle", &fake);
        let ctx = context();
        let commands = frame(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Stopping);
        until(&mut app, &ctx, "idle shutdown", |app| {
            app.quit == Quit::Leaving
        });
    }

    #[test]
    fn closing_with_a_run_asks_and_stopping_interrupts_it() {
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (dir, mut app, ..) = app_on("close-active", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        until(&mut app, &ctx, "the agent to be running", |_| {
            !fake.launched.lock().unwrap().is_empty()
        });
        until(&mut app, &ctx, "the run to be running", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Running)
        });

        // The close is held back and the question is shown, in every language.
        let commands = frame(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);
        for locale in Locale::ALL {
            app.locale = locale;
            run_frames(&mut app, &ctx, 2);
            assert_eq!(app.quit, Quit::Asking, "the question stays until answered");
        }

        // Staying keeps everything as it was, and a new close asks again.
        app.answer(&ctx, Answer::Stay);
        assert_eq!(app.quit, Quit::Idle);
        assert!(app.projects[0].runner.is_some());
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Running);
        let commands = frame(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);

        // Stopping stops the agents, interrupts the run and lets the window close.
        app.answer(&ctx, Answer::Stop);
        assert_eq!(app.quit, Quit::Stopping);
        assert!(app.projects[0].runner.is_none(), "the engine is shut down");
        let seen = until(&mut app, &ctx, "the window to be told to close", |app| {
            app.quit == Quit::Leaving
        });
        assert!(seen.contains(&egui::ViewportCommand::Close));
        let reopened = project::open(&dir.0).unwrap();
        let runs = reopened.store.runs().unwrap();
        assert_eq!(runs[0].status, RunStatus::Interrupted);
        let commands = frame(&mut app, &ctx, true);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        // The run can be resumed the next time the project opens.
        assert!(ui::runs::can_cancel(&runs[0]));
    }

    #[test]
    fn a_run_that_ends_while_asked_lets_the_window_close() {
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (_dir, mut app, ..) = app_on("close-ends", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        until(&mut app, &ctx, "the run to be running", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Running)
        });
        frame(&mut app, &ctx, true);
        assert_eq!(app.quit, Quit::Asking);
        let id = first_run(&app).unwrap().id;
        act(&mut app, ui::runs::Act::Send(Command::Cancel(id)));
        until(&mut app, &ctx, "the window to be told to close", |app| {
            app.quit == Quit::Leaving
        });
    }

    /// The window is minimized or hidden: eframe runs only `logic`, with no pass drawn.
    fn hidden_pass(app: &mut App, ctx: &egui::Context, close: bool) -> Vec<egui::ViewportCommand> {
        let mut raw = egui::RawInput::default();
        if close {
            let root = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            root.events.push(egui::ViewportEvent::Close);
        }
        let output = ctx.run_logic(&raw, |ctx| app.logic(ctx));
        output
            .viewport_commands
            .get(&egui::ViewportId::ROOT)
            .cloned()
            .unwrap_or_default()
    }

    /// Starts a run whose agent is held, and waits until it is running.
    fn running(label: &str, fake: &Arc<Scripted>) -> (Scratch, App, egui::Context) {
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (dir, mut app, ..) = app_on(label, fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        until(&mut app, &ctx, "the run to be running", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::Running)
        });
        (dir, app, ctx)
    }

    #[test]
    fn a_second_close_request_while_asked_is_held_back_too() {
        let fake = Scripted::shared();
        let (_dir, mut app, ctx) = running("close-twice", &fake);
        assert!(frame(&mut app, &ctx, true).contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);
        // The operator closes again instead of answering: the window still stays.
        for _ in 0..3 {
            let commands = frame(&mut app, &ctx, true);
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
            assert_eq!(app.quit, Quit::Asking);
        }
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Running);
    }

    #[test]
    fn a_minimized_window_still_holds_the_close_and_asks() {
        let fake = Scripted::shared();
        let (_dir, mut app, ctx) = running("close-hidden", &fake);
        // No screen is drawn, and the close request is still seen and held back.
        let commands = hidden_pass(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Running);
        // And again while it is still hidden.
        assert!(hidden_pass(&mut app, &ctx, true).contains(&egui::ViewportCommand::CancelClose));
        // The question is waiting when the window comes back.
        run_frames(&mut app, &ctx, 2);
        assert_eq!(app.quit, Quit::Asking);
        // A hidden window with no run starts shutdown without confirmation.
        let fake = Scripted::shared();
        let (_dir2, mut idle, ..) = app_on("close-hidden-idle", &fake);
        let ctx2 = context();
        assert!(hidden_pass(&mut idle, &ctx2, true).contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(idle.quit, Quit::Stopping);
    }

    #[test]
    fn the_runners_notices_are_taken_while_the_window_is_hidden() {
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let (_dir, mut app, ..) = app_on("hidden-notices", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        wait("the refusal to be taken", || {
            hidden_pass(&mut app, &ctx, false);
            !app.toasts.is_empty()
        });
    }

    #[test]
    fn the_close_guard_asks_when_the_store_cannot_say_whether_a_run_is_active() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("close-unknown", &fake);
        let ctx = context();
        assert!(!app.run_in_progress());
        // A run record that cannot be read, and may be a run another SAIO version started.
        store(&app)
            .put(
                crate::store::RUN,
                "alien",
                &serde_json::json!({"status": "running"}),
            )
            .unwrap();
        assert!(store(&app).active_run().is_err());
        assert!(app.run_in_progress(), "it fails closed");
        assert!(frame(&mut app, &ctx, true).contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);
    }

    #[test]
    fn stopping_the_run_does_not_freeze_the_window() {
        let fake = Scripted::shared();
        let (dir, mut app, ctx) = running("close-stopping", &fake);
        frame(&mut app, &ctx, true);
        // Git is busy removing worktrees, and the runner is shut down on its own thread.
        fake.git.hold_remove.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        app.answer(&ctx, Answer::Stop);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "answering returned at once"
        );
        assert_eq!(app.quit, Quit::Stopping);
        assert!(app.projects[0].runner.is_none());

        // The window keeps drawing and shows that it is stopping, in every language, and a
        // close request meanwhile is held back too.
        for locale in Locale::ALL {
            app.locale = locale;
            let commands = frame(&mut app, &ctx, true);
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
            assert_eq!(app.quit, Quit::Stopping);
        }
        for locale in Locale::ALL {
            assert_ne!(locale.text("nav.window_closing"), "nav.window_closing");
        }
        assert!(matches!(project::open(&dir.0), Err(Error::Locked)));

        // Git lets go, the runner is down, and only then is the window told to close.
        fake.git.hold_remove.store(false, Ordering::SeqCst);
        let mut seen = Vec::new();
        wait("the window to be told to close", || {
            seen.extend(frame(&mut app, &ctx, false));
            app.quit == Quit::Leaving
        });
        seen.extend(frame(&mut app, &ctx, false));
        assert!(seen.contains(&egui::ViewportCommand::Close));
        let reopened = project::open(&dir.0).unwrap();
        let runs = reopened.store.runs().unwrap();
        assert_eq!(runs[0].status, RunStatus::Interrupted);
        assert!(!frame(&mut app, &ctx, true).contains(&egui::ViewportCommand::CancelClose));
    }

    #[test]
    fn a_damaged_run_record_does_not_make_the_window_toast_every_frame() {
        let fake = Scripted::shared();
        let seed = seeded("damaged", flow_nodes);
        seed_runs(&seed.ws.store, &seed.task, &seed.flow);
        seed.ws
            .store
            .put_raw(crate::store::RUN, "broken", "{ not json");
        let mut app = App::new(
            seed.dir.0.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
        );
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 30);
        assert!(app.toasts.is_empty(), "30 frames, no toast");
        // The same through the other tabs and back.
        for tab in [Tab::Tasks, Tab::Runs, Tab::Settings, Tab::Runs] {
            app.projects[0].tab = tab;
            run_frames(&mut app, &ctx, 3);
        }
        assert!(app.toasts.is_empty());
    }

    #[test]
    fn entering_the_runs_tab_reads_what_it_lists_again() {
        let fake = Scripted::shared();
        let (_dir, mut app, task, flow) = app_on("entered", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert_eq!(app.projects[0].screens.runs.offered(), (1, 1));

        // On another tab a workflow is broken and a task is added.
        app.projects[0].tab = Tab::Tasks;
        run_frames(&mut app, &ctx, 2);
        let s = store(&app);
        let mut input = crate::model::FlowInput::from_definition(&s.flow(&flow).unwrap());
        input.settings.max_concurrency = 0;
        s.put(
            crate::store::FLOW,
            &flow,
            &WorkflowDefinition {
                settings: input.settings,
                ..s.flow(&flow).unwrap()
            },
        )
        .unwrap();
        s.create_task(crate::store::tests::task_input("Another"))
            .unwrap();
        assert_eq!(s.tasks().unwrap().len(), 2);
        let _ = task;

        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert_eq!(app.projects[0].screens.runs.offered(), (2, 0));
    }

    #[test]
    fn opening_the_project_cleans_what_an_interrupted_run_left_behind() {
        let fake = Scripted::shared();
        let seed = seeded("open-sweep", flow_nodes);
        let run = crate::run::prepare(&seed.ws.store, &fake.git, &seed.task, &seed.flow).unwrap();
        // The app was closed with the run active, and its worktrees could not all be removed.
        drop(seed.ws);
        let ws = project::tests::open_when_free(&seed.dir.0);
        assert_eq!(
            ws.store.run(&run.id).unwrap().status,
            RunStatus::Interrupted
        );
        let _app = App::new(
            seed.dir.0.clone(),
            Some(ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
        );
        wait("the leftovers to be removed", || {
            fake.git.removed.lock().unwrap().contains(&run.id)
        });
    }

    #[test]
    fn the_runner_repaints_the_window_when_it_has_a_notice() {
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let (_dir, mut app, ..) = app_on("repaint", &fake);
        let ctx = context();
        app.projects[0].tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert!(app.projects[0].wired);
        // Nothing is live and no frame is coming: only the wake-up can show the refusal.
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        act(&mut app, ui::runs::Act::Start);
        wait("a repaint to be requested", || ctx.has_requested_repaint());
    }
}
