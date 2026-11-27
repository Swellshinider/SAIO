//! The window: a header with the project and navigation, and the active screen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, RichText};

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

pub struct App {
    root: PathBuf,
    /// The engine of the open project. Declared before `mode` so it stops first, while the
    /// project's lock is still held: dropping it interrupts an active run.
    runner: Option<Runner>,
    backend: BackendFactory,
    mode: Mode,
    locale: Locale,
    registry: Registry,
    toasts: Toasts,
    tab: Tab,
    settings_tab: SettingsTab,
    screens: Screens,
    setup: ui::setup::State,
    title: String,
    quit: Quit,
    /// A run was active at the last change, so frames keep coming to show what it does.
    live: bool,
}

impl App {
    pub fn new(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
    ) -> Self {
        let mut app = Self {
            root,
            runner: None,
            backend,
            mode: Mode::Setup,
            locale,
            registry,
            toasts: Toasts::default(),
            tab: Tab::Tasks,
            settings_tab: SettingsTab::Agents,
            screens: Screens::default(),
            setup: ui::setup::State::default(),
            title: String::new(),
            quit: Quit::Idle,
            live: false,
        };
        if let Some(workspace) = workspace {
            app.open(workspace);
        }
        app
    }

    pub fn window_title(&self) -> String {
        match &self.mode {
            Mode::Setup => "SAIO".into(),
            Mode::Project(ws) => self
                .locale
                .format("app.window_title", &[("name", &ws.info.name)]),
        }
    }

    /// Makes `workspace` the open project and remembers it for copy-from.
    fn open(&mut self, workspace: Workspace) {
        if let Ok(now) = workspace.store.now() {
            self.registry.touch(&workspace.info, &now);
            self.registry.save();
        }
        // The runner has its own connection to the project's database.
        let database = project::db_path(&self.root);
        let backend = (self.backend)(&self.root);
        match Runner::spawn(&database, backend) {
            Ok(runner) => self.runner = Some(runner),
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        self.mode = Mode::Project(Box::new(workspace));
    }

    /// A run is active or a start is preparing one.
    fn run_in_progress(&self) -> bool {
        let (Some(runner), Mode::Project(ws)) = (&self.runner, &self.mode) else {
            return false;
        };
        runner.starting() || ws.store.active_run().is_ok_and(|run| run.is_some())
    }

    /// Takes what the runner reports: refresh the screens, and say what went wrong.
    fn tick(&mut self, ctx: &egui::Context) {
        let Some(runner) = &self.runner else {
            return;
        };
        // Read before the notices are taken: a start puts its notice out before it clears.
        let starting = runner.starting();
        let mut changed = false;
        for notice in runner.notices() {
            changed = true;
            match notice {
                Notice::Changed(id) => {
                    self.screens.runs.changed(&id);
                    self.screens.tasks.refresh();
                }
                Notice::Failed(error) => {
                    let text = ui::error_text(self.locale, &error);
                    self.toasts.push(text, Tone::Danger);
                    self.screens.runs.problem(error.code());
                }
            }
        }
        if starting || changed {
            self.live = self.run_in_progress();
        }
        if starting {
            ctx.request_repaint_after(STARTING_REPAINT);
        } else if self.live {
            ctx.request_repaint_after(LIVE_REPAINT);
        }
    }

    /// Holds back the window's close while a run is active, and asks.
    fn close_guard(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && self.quit == Quit::Idle && self.run_in_progress() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit = Quit::Asking;
        }
        if self.quit != Quit::Asking {
            return;
        }
        if !self.run_in_progress() {
            // It ended while the question was open: nothing is left to stop.
            return self.leave(ctx);
        }
        let mut stay = false;
        let mut stop = false;
        let modal = egui::Modal::new(egui::Id::unique("quit-guard")).show(ctx, |ui| {
            ui.set_width(440.0);
            theme::heading(ui, self.locale.text("runs.close.title"));
            ui.label(self.locale.text("runs.close.body"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                stay = ui.button(self.locale.text("runs.close.stay")).clicked();
                let quit = theme::danger_button(ui, self.locale.text("runs.close.quit"));
                stop = ui.add(quit).clicked();
            });
        });
        if stop {
            self.answer(ctx, Answer::Stop);
        } else if stay || modal.should_close() {
            self.answer(ctx, Answer::Stay);
        }
    }

    fn answer(&mut self, ctx: &egui::Context, answer: Answer) {
        match answer {
            Answer::Stay => self.quit = Quit::Idle,
            Answer::Stop => self.leave(ctx),
        }
    }

    /// Stops the runner, which stops the agents and marks the run interrupted, and closes.
    fn leave(&mut self, ctx: &egui::Context) {
        self.runner = None;
        self.live = false;
        self.quit = Quit::Leaving;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.horizontal(|ui| {
            if let Mode::Project(ws) = &self.mode {
                ui.label(RichText::new(&ws.info.name).strong().size(16.0));
                ui.label(
                    RichText::new(&ws.info.path)
                        .monospace()
                        .small()
                        .color(p.muted),
                );
                ui.add_space(12.0);
                ui.selectable_value(&mut self.tab, Tab::Tasks, self.locale.text("nav.tasks"));
                ui.selectable_value(&mut self.tab, Tab::Runs, self.locale.text("runs.title"));
                ui.selectable_value(
                    &mut self.tab,
                    Tab::Settings,
                    self.locale.text("nav.settings"),
                );
            } else {
                ui.label(RichText::new("SAIO").strong().size(16.0));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let before = self.locale;
                egui::ComboBox::from_id_salt("language")
                    .selected_text(self.locale.label())
                    .show_ui(ui, |ui| {
                        for locale in Locale::ALL {
                            ui.selectable_value(&mut self.locale, locale, locale.label());
                        }
                    })
                    .response
                    .on_hover_text(before.text("header.language"));
                if self.locale != before {
                    self.registry.locale = Some(self.locale.code().to_owned());
                    self.registry.save();
                }
            });
        });
    }

    fn settings_nav(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, key) in [
                (SettingsTab::Agents, "settings.agents"),
                (SettingsTab::Workflows, "settings.workflows"),
                (SettingsTab::Providers, "settings.providers"),
                (SettingsTab::Policies, "settings.policies"),
            ] {
                ui.selectable_value(&mut self.settings_tab, tab, self.locale.text(key));
            }
        });
        ui.separator();
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        if matches!(self.mode, Mode::Setup) {
            let created = ui::setup::show(
                &mut self.setup,
                ui,
                self.locale,
                &self.root,
                &self.registry,
                &mut self.toasts,
            );
            if let Some(workspace) = created {
                self.open(workspace);
            }
            return;
        }
        if self.tab == Tab::Settings {
            self.settings_nav(ui);
        }
        let Mode::Project(ws) = &self.mode else {
            return;
        };
        let mut cx = Ctx {
            ws,
            locale: self.locale,
            toasts: &mut self.toasts,
            root: &self.root,
            runner: self.runner.as_ref(),
        };
        let egui_ctx = ui.ctx().clone();
        ui::providers::tick(&mut self.screens.providers, &egui_ctx, &mut cx);
        match (self.tab, self.settings_tab) {
            (Tab::Tasks, _) => {
                ui::tasks::show(&mut self.screens.tasks, ui, &mut cx);
                if std::mem::take(&mut self.screens.tasks.go_to_runs) {
                    self.screens.runs.follow_next();
                    self.tab = Tab::Runs;
                }
            }
            (Tab::Runs, _) => ui::runs::show(&mut self.screens.runs, ui, &mut cx),
            (Tab::Settings, SettingsTab::Agents) => {
                ui::agents::show(&mut self.screens.agents, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Workflows) => {
                ui::workflows::show(&mut self.screens.workflows, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Providers) => {
                ui::providers::show(&mut self.screens.providers, ui, &mut cx)
            }
            (Tab::Settings, SettingsTab::Policies) => {
                ui::policies::show(&mut self.screens.policies, ui, &mut cx)
            }
        }
    }

    /// One frame. Separate from `eframe::App::ui` so tests can drive it without a window.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        self.tick(ui.ctx());
        self.close_guard(ui.ctx());
        let title = self.window_title();
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        egui::Panel::top("header")
            .frame(
                egui::Frame::side_top_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| self.header(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(16))
            .show(ui, |ui| self.body(ui));
        self.toasts.show(ui.ctx());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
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

    /// Draws frames until `done` holds, as the window does while a run is live.
    fn until(app: &mut App, ctx: &egui::Context, what: &str, done: impl Fn(&App) -> bool) {
        wait(what, || {
            frame(app, ctx, false);
            done(app)
        });
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        ctx
    }

    fn store(app: &App) -> &crate::store::Store {
        match &app.mode {
            Mode::Project(ws) => &ws.store,
            Mode::Setup => panic!("no project is open"),
        }
    }

    fn first_run(app: &App) -> Option<Run> {
        store(app).runs().unwrap().into_iter().next()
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
        let Mode::Project(ws) = &app.mode else {
            panic!("no project is open");
        };
        let mut cx = Ctx {
            ws,
            locale: app.locale,
            toasts: &mut app.toasts,
            root: &app.root,
            runner: app.runner.as_ref(),
        };
        ui::runs::apply(&mut app.screens.runs, &mut cx, act);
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
                    (app.tab, app.settings_tab) = (tab, settings_tab);
                    run_frames(&mut app, &ctx, 2);
                }
            }
        }
        assert!(app.toasts.is_empty());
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
        assert!(app.runner.is_none());
        let ctx = context();
        run_frames(&mut app, &ctx, 2);

        let workspace = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
            },
        )
        .unwrap();
        app.open(workspace);
        assert_eq!(app.window_title(), "Demo · SAIO");
        assert_eq!(app.registry.projects[0].name, "Demo");
        assert!(app.runner.is_some(), "creating a project builds its runner");
    }

    /// From the Runs screen's own state to a finished run, on a fake backend.
    #[test]
    fn a_run_goes_from_the_screen_through_an_approval_to_success() {
        let fake = Scripted::shared();
        let (_dir, mut app, task, _flow) = app_on("flow", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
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
        until(&mut app, &ctx, "the app to see the end", |app| !app.live);
        assert!(app.toasts.is_empty());
        assert_eq!(store(&app).tasks().unwrap()[0].id, task);
    }

    #[test]
    fn a_refusal_reaches_the_operator_and_creates_nothing() {
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let (_dir, mut app, ..) = app_on("refused", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        act(&mut app, ui::runs::Act::Start);
        until(&mut app, &ctx, "the refusal", |app| !app.toasts.is_empty());
        assert!(store(&app).runs().unwrap().is_empty());
        // The refusal stays on the screen after the toast is gone.
        assert!(app.screens.runs.has_problem("not_a_git_repo"));
    }

    /// The owner's rule: Git can take a minute, and the window must not wait for it.
    #[test]
    fn starting_a_run_never_blocks_the_window() {
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let (_dir, mut app, ..) = app_on("nonblocking", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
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
        assert!(app.screens.runs.has_problem("run_active"));

        fake.git.hold.store(false, Ordering::SeqCst);
        until(&mut app, &ctx, "the run to wait at its gate", |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
        });
        until(&mut app, &ctx, "the start to end", |app| {
            !app_runner_starting(app)
        });
    }

    fn app_runner_starting(app: &App) -> bool {
        app.runner.as_ref().is_some_and(|r| r.starting())
    }

    /// Without an active run the window closes at once.
    #[test]
    fn closing_without_a_run_is_not_held_back() {
        let fake = Scripted::shared();
        let (_dir, mut app, ..) = app_on("close-idle", &fake);
        let ctx = context();
        let commands = frame(&mut app, &ctx, true);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Idle);
    }

    #[test]
    fn closing_with_a_run_asks_and_stopping_interrupts_it() {
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (_dir, mut app, ..) = app_on("close-active", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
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
        assert!(app.runner.is_some());
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Running);
        let commands = frame(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert_eq!(app.quit, Quit::Asking);

        // Stopping stops the agents, interrupts the run and lets the window close.
        app.answer(&ctx, Answer::Stop);
        assert!(app.runner.is_none(), "the engine is shut down");
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Interrupted);
        assert_eq!(app.quit, Quit::Leaving);
        let commands = frame(&mut app, &ctx, true);
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        // The run can be resumed the next time the project opens.
        assert!(ui::runs::can_cancel(&first_run(&app).unwrap()));
    }

    #[test]
    fn a_run_that_ends_while_asked_lets_the_window_close() {
        let fake = Scripted::shared();
        fake.hold_agent.store(true, Ordering::SeqCst);
        let (_dir, mut app, ..) = app_on("close-ends", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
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
}
