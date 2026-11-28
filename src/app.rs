//! The window: a header with the project and navigation, and the active screen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eframe::egui::{self, PanelState, RichText};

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
    /// The runner repaints the window when it has a notice.
    wired: bool,
    /// Set by the thread that shuts the runner down, when it is done.
    stopped: Option<Arc<AtomicBool>>,
    /// The tab drawn last, to tell when one is entered.
    drawn: Option<Tab>,
    /// The sidebar is open, not folded to its icon rail.
    sidebar_open: bool,
}

impl App {
    pub fn new(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
    ) -> Self {
        let sidebar_open = !registry.sidebar_collapsed;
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
            wired: false,
            stopped: None,
            drawn: None,
            sidebar_open,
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
            Ok(runner) => {
                self.runner = Some(runner);
                self.wired = false;
            }
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        self.mode = Mode::Project(Box::new(workspace));
    }

    /// A run is active or a start is preparing one. When the store cannot say, it counts as
    /// active, so the close guard asks instead of letting a run be cut off unasked.
    fn run_in_progress(&self) -> bool {
        let (Some(runner), Mode::Project(ws)) = (&self.runner, &self.mode) else {
            return false;
        };
        runner.starting() || ws.store.active_run().map_or(true, |run| run.is_some())
    }

    /// What happens on every pass, drawn or not: the runner's notices and the window's close
    /// request. eframe calls it also while the window is minimized or hidden, when no screen
    /// is drawn, so a run is never cut off by a close nobody was asked about.
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.wire(ctx);
        self.tick(ctx);
        self.close_request(ctx);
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
    fn tick(&mut self, ctx: &egui::Context) {
        let Some(runner) = &self.runner else {
            return;
        };
        // A start's notice can still be on its way when its flag clears: the waker repaints
        // when it arrives, so it is taken on the next pass.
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
                    self.screens.runs.refused();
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

    /// Holds back the window's close while a run is active, and asks. A second request while
    /// the question is open, or while the run is being stopped, is held back too.
    fn close_request(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        let hold = match self.quit {
            Quit::Idle => requested && self.run_in_progress(),
            Quit::Asking | Quit::Stopping => requested,
            Quit::Leaving => false,
        };
        if hold {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.quit == Quit::Idle {
                self.quit = Quit::Asking;
            }
        }
        match self.quit {
            // It ended while the question was open: nothing is left to stop.
            Quit::Asking if !self.run_in_progress() => self.leave(ctx),
            // The runner is down: the window may close now.
            Quit::Stopping
                if self
                    .stopped
                    .as_ref()
                    .is_some_and(|s| s.load(Ordering::SeqCst)) =>
            {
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
        let asking = match self.quit {
            Quit::Asking => true,
            Quit::Stopping => false,
            Quit::Idle | Quit::Leaving => return,
        };
        let modal = egui::Modal::new(egui::Id::unique("quit-guard")).show(ctx, |ui| {
            ui.set_width(440.0);
            theme::heading(ui, self.locale.text("runs.close.title"));
            if asking {
                ui.label(self.locale.text("runs.close.body"));
                theme::dialog_actions(ui, |ui| {
                    let quit = theme::danger_button(ui, self.locale.text("runs.close.quit"));
                    stop = ui.add(quit).clicked();
                    stay = ui
                        .add(theme::secondary_button(self.locale.text("runs.close.stay")))
                        .clicked();
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.locale.text("runs.close.stopping"));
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
        match answer {
            Answer::Stay => self.quit = Quit::Idle,
            Answer::Stop => self.leave(ctx),
        }
    }

    /// Stops the runner, which stops the agents and marks the run interrupted. That can wait
    /// on Git, so it happens on its own thread while the window shows that it is stopping,
    /// and the window closes when it is done.
    fn leave(&mut self, ctx: &egui::Context) {
        let runner = self.runner.take();
        self.live = false;
        self.quit = Quit::Stopping;
        let done = Arc::new(AtomicBool::new(false));
        self.stopped = Some(done.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            drop(runner);
            done.store(true, Ordering::SeqCst);
            ctx.request_repaint();
        });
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

    /// Before a project is open there is nothing to navigate: the name of the app, and the
    /// language.
    fn setup_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(theme::semibold("SAIO", 18.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.set_width(180.0);
                self.language_menu(ui);
            });
        });
    }

    /// The project, its screens and the language, down the left edge. `expanded` is the open
    /// sidebar, else the icon rail. Returns whether the operator asked to fold or open it.
    fn sidebar(&mut self, ui: &mut egui::Ui, expanded: bool) -> bool {
        use theme::icon;
        let p = theme::palette(ui);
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
        if let (true, Mode::Project(ws)) = (expanded, &self.mode) {
            ui.add(egui::Label::new(theme::semibold(&ws.info.name, 18.0)).truncate());
            ui.add(
                egui::Label::new(RichText::new(&ws.info.path).small().color(p.muted)).truncate(),
            )
            .on_hover_text(&ws.info.path);
        }
        ui.add_space(20.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let text = |key| self.locale.text(key);
        let (tasks, runs) = (text("nav.tasks"), text("runs.title"));
        let live = self.live;
        let running = self.locale.text("runs.status.running");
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
            ui.label(theme::muted(ui, self.locale.text("nav.settings")).small());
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
            go(ui, Tab::Settings, tab, glyph, self.locale.text(key), false);
        }
        if expanded {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                self.language_menu(ui);
            });
        } else {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                self.language_button(ui);
            });
        }
        toggled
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
        if self.drawn != Some(self.tab) {
            // What the Runs screen lists (tasks, workflows and what they need) may have changed
            // under the other tabs, so entering it reads again.
            if self.tab == Tab::Runs {
                self.screens.runs.entered();
            }
            self.drawn = Some(self.tab);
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
        if matches!(self.mode, Mode::Setup) {
            egui::Panel::top("header")
                .frame(
                    egui::Frame::side_top_panel(ui.style())
                        .inner_margin(egui::Margin::symmetric(24, 14)),
                )
                .show(ui, |ui| self.setup_bar(ui));
        } else {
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
            .show(ui, |ui| self.body(ui));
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
        assert!(app.runner.is_none());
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
        assert_eq!(app.quit, Quit::Stopping);
        assert!(app.runner.is_none(), "the engine is shut down");
        let seen = until(&mut app, &ctx, "the window to be told to close", |app| {
            app.quit == Quit::Leaving
        });
        assert!(seen.contains(&egui::ViewportCommand::Close));
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Interrupted);
        let commands = frame(&mut app, &ctx, true);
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
        app.tab = Tab::Runs;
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
        // A hidden window with no run closes at once.
        let fake = Scripted::shared();
        let (_dir2, mut idle, ..) = app_on("close-hidden-idle", &fake);
        let ctx2 = context();
        assert!(!hidden_pass(&mut idle, &ctx2, true).contains(&egui::ViewportCommand::CancelClose));
    }

    #[test]
    fn the_runners_notices_are_taken_while_the_window_is_hidden() {
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let (_dir, mut app, ..) = app_on("hidden-notices", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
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
        let (_dir, mut app, ctx) = running("close-stopping", &fake);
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
        assert!(app.runner.is_none());

        // The window keeps drawing and shows that it is stopping, in every language, and a
        // close request meanwhile is held back too.
        for locale in Locale::ALL {
            app.locale = locale;
            let commands = frame(&mut app, &ctx, true);
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
            assert_eq!(app.quit, Quit::Stopping);
        }
        for locale in Locale::ALL {
            assert_ne!(locale.text("runs.close.stopping"), "runs.close.stopping");
        }

        // Git lets go, the runner is down, and only then is the window told to close.
        fake.git.hold_remove.store(false, Ordering::SeqCst);
        let mut seen = Vec::new();
        wait("the window to be told to close", || {
            seen.extend(frame(&mut app, &ctx, false));
            app.quit == Quit::Leaving
        });
        seen.extend(frame(&mut app, &ctx, false));
        assert!(seen.contains(&egui::ViewportCommand::Close));
        assert_eq!(first_run(&app).unwrap().status, RunStatus::Interrupted);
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
        app.tab = Tab::Runs;
        run_frames(&mut app, &ctx, 30);
        assert!(app.toasts.is_empty(), "30 frames, no toast");
        // The same through the other tabs and back.
        for tab in [Tab::Tasks, Tab::Runs, Tab::Settings, Tab::Runs] {
            app.tab = tab;
            run_frames(&mut app, &ctx, 3);
        }
        assert!(app.toasts.is_empty());
    }

    #[test]
    fn entering_the_runs_tab_reads_what_it_lists_again() {
        let fake = Scripted::shared();
        let (_dir, mut app, task, flow) = app_on("entered", &fake);
        let ctx = context();
        app.tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert_eq!(app.screens.runs.offered(), (1, 1));

        // On another tab a workflow is broken and a task is added.
        app.tab = Tab::Tasks;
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

        app.tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert_eq!(app.screens.runs.offered(), (2, 0));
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
        app.tab = Tab::Runs;
        run_frames(&mut app, &ctx, 2);
        assert!(app.wired);
        // Nothing is live and no frame is coming: only the wake-up can show the refusal.
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        act(&mut app, ui::runs::Act::Start);
        wait("a repaint to be requested", || ctx.has_requested_repaint());
    }
}
