//! The window: a header with the project and navigation, and the active screen.

use std::path::PathBuf;

use eframe::egui::{self, RichText};

use crate::i18n::Locale;
use crate::project::{Registry, Workspace};
use crate::theme;
use crate::ui::{self, Ctx, Toasts};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tasks,
    Settings,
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
    agents: ui::agents::State,
    workflows: ui::workflows::State,
    providers: ui::providers::State,
    policies: ui::policies::State,
}

pub struct App {
    root: PathBuf,
    mode: Mode,
    locale: Locale,
    registry: Registry,
    toasts: Toasts,
    tab: Tab,
    settings_tab: SettingsTab,
    screens: Screens,
    setup: ui::setup::State,
    title: String,
}

impl App {
    pub fn new(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
    ) -> Self {
        let mut app = Self {
            root,
            mode: Mode::Setup,
            locale,
            registry,
            toasts: Toasts::default(),
            tab: Tab::Tasks,
            settings_tab: SettingsTab::Agents,
            screens: Screens::default(),
            setup: ui::setup::State::default(),
            title: String::new(),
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
        self.mode = Mode::Project(Box::new(workspace));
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
        };
        let egui_ctx = ui.ctx().clone();
        ui::providers::tick(&mut self.screens.providers, &egui_ctx, &mut cx);
        match (self.tab, self.settings_tab) {
            (Tab::Tasks, _) => ui::tasks::show(&mut self.screens.tasks, ui, &mut cx),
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
    use crate::project::{self, CreateRequest, tests::Scratch};

    fn run_frames(app: &mut App, ctx: &egui::Context, frames: usize) {
        for _ in 0..frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame(ui));
            output.textures_delta.clear();
        }
    }

    /// Every screen draws in every language and both themes without panicking.
    #[test]
    fn every_screen_renders_headless() {
        let dir = Scratch::new("render");
        let workspace = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
            },
        )
        .unwrap();
        let mut app = App::new(
            dir.0.clone(),
            Some(workspace),
            Locale::English,
            Registry::default(),
        );
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            ctx.set_theme(theme);
            for locale in Locale::ALL {
                app.locale = locale;
                for (tab, settings_tab) in [
                    (Tab::Tasks, SettingsTab::Agents),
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
    }

    #[test]
    fn setup_renders_and_creating_opens_the_project() {
        let dir = Scratch::new("setup");
        let mut app = App::new(
            dir.0.clone(),
            None,
            Locale::PortugueseBrazil,
            Registry::default(),
        );
        assert_eq!(app.window_title(), "SAIO");
        let ctx = egui::Context::default();
        theme::install(&ctx);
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
    }
}
