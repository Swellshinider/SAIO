//! First run in a folder: name the project and optionally copy settings from another one.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::{Toasts, error_text, widgets};
use crate::i18n::Locale;
use crate::model::Section;
use crate::project::{self, CopyRequest, CreateRequest, Registry, Workspace};
use crate::theme::{self, Tone};

/// Width of the welcome column.
const COLUMN: f32 = 560.0;

pub struct State {
    /// The name is filled from the folder on the first frame.
    started: bool,
    name: String,
    description: String,
    source: Option<PathBuf>,
    /// Checked sections, in `Section::ALL` order.
    sections: [bool; Section::ALL.len()],
}

impl Default for State {
    fn default() -> Self {
        Self {
            started: false,
            name: String::new(),
            description: String::new(),
            source: None,
            sections: [true; Section::ALL.len()],
        }
    }
}

impl State {
    fn chosen(&self) -> Vec<Section> {
        Section::ALL
            .into_iter()
            .zip(self.sections)
            .filter_map(|(section, on)| on.then_some(section))
            .collect()
    }

    /// The error code that blocks Create. Mirrors the checks in `project::create`.
    fn issue(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            return Some("name_required");
        }
        self.source.as_ref()?;
        let chosen = self.chosen();
        if chosen.is_empty() {
            Some("sections_required")
        } else if chosen.contains(&Section::Flows) && !chosen.contains(&Section::Agents) {
            Some("agents_required")
        } else {
            None
        }
    }

    fn request(&self) -> CreateRequest {
        CreateRequest {
            name: self.name.clone(),
            description: self.description.clone(),
            copy: self.source.clone().map(|source| CopyRequest {
                source,
                sections: self.chosen(),
            }),
            defaults: true,
        }
    }
}

/// Shown when the folder has no `.saio/` yet. Returns the project once it is created.
pub fn show(
    state: &mut State,
    ui: &mut egui::Ui,
    locale: Locale,
    root: &Path,
    registry: &Registry,
    toasts: &mut Toasts,
) -> Option<Workspace> {
    if !state.started {
        state.started = true;
        state.name = root
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
    }
    let others = registry.others(root);
    let mut source_index = state.source.as_deref().and_then(|source| {
        others
            .iter()
            .position(|recent| Path::new(&recent.path) == source)
    });
    if source_index.is_none() {
        state.source = None;
    }
    let mut created = None;
    ui.add_space((ui.available_height() * 0.06).min(56.0));
    theme::page(
        ui,
        COLUMN,
        locale.text("setup.title"),
        Some(locale.text("setup.explain")),
        |_| {},
        |ui| {
            let p = theme::palette(ui);
            ui.horizontal(|ui| {
                ui.label(theme::muted(ui, locale.text("setup.folder")));
                egui::Frame::new()
                    .fill(p.raised)
                    .corner_radius(egui::CornerRadius::same(255))
                    .inner_margin(egui::Margin::symmetric(10, 3))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(root.display().to_string())
                                    .monospace()
                                    .color(p.secondary),
                            )
                            .truncate(),
                        );
                    });
            });
            ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);

            theme::section(ui, locale.text("setup.project"), None, |ui| {
                widgets::text_field(ui, locale.text("setup.name"), &mut state.name);
                widgets::text_area(
                    ui,
                    locale.text("setup.description"),
                    &mut state.description,
                    3,
                );
            });

            let hint = state
                .source
                .is_some()
                .then(|| locale.text("setup.excluded"));
            theme::section(ui, locale.text("setup.copy_title"), hint, |ui| {
                if others.is_empty() {
                    ui.label(theme::muted(ui, locale.text("setup.no_others")));
                } else {
                    let mut options = vec![(None, locale.text("common.none").to_owned())];
                    options.extend(
                        others
                            .iter()
                            .enumerate()
                            .map(|(i, p)| (Some(i), format!("{} - {}", p.name, p.path))),
                    );
                    let options: Vec<_> = options.iter().map(|(i, t)| (*i, t.as_str())).collect();
                    widgets::select(
                        ui,
                        locale.text("setup.copy_from"),
                        "setup-copy-from",
                        &mut source_index,
                        &options,
                    );
                }
                state.source = source_index
                    .and_then(|i| others.get(i))
                    .map(|p| PathBuf::from(&p.path));
                if state.source.is_some() {
                    theme::subheading(ui, locale.text("setup.copy_sections"));
                    ui.columns(2, |columns| {
                        let sections = Section::ALL.into_iter().zip(&mut state.sections);
                        for (i, (section, on)) in sections.enumerate() {
                            let key = format!("setup.section.{}", section.key());
                            widgets::check(&mut columns[i % 2], locale.text(&key), on);
                        }
                    });
                }
            });

            let issue = state.issue();
            if let Some(code) = issue {
                theme::notice(ui, Tone::Danger, locale.text(&format!("error.{code}")));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = theme::primary_button(ui, locale.text("common.create"));
                if ui.add_enabled(issue.is_none(), button).clicked() {
                    match project::create(root, state.request()) {
                        Ok(workspace) => created = Some(workspace),
                        Err(error) => toasts.push(error_text(locale, &error), Tone::Danger),
                    }
                }
            });
        },
    );
    created
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    fn named(name: &str) -> State {
        State {
            name: name.into(),
            ..State::default()
        }
    }

    #[test]
    fn issues_mirror_project_create() {
        assert_eq!(named("  ").issue(), Some("name_required"));
        assert_eq!(named("Demo").issue(), None);

        let mut state = named("Demo");
        state.source = Some(PathBuf::from("/other"));
        assert_eq!(state.issue(), None);
        state.sections = [false, true, false, false, false];
        assert_eq!(state.issue(), Some("agents_required"));
        state.sections = [true, true, false, false, false];
        assert_eq!(state.issue(), None);
        state.sections = [false; 5];
        assert_eq!(state.issue(), Some("sections_required"));
        // Without a source nothing is copied, so the sections do not matter.
        state.source = None;
        assert_eq!(state.issue(), None);
    }

    #[test]
    fn request_carries_the_form() {
        let mut state = named("Demo");
        state.description = "d".into();
        let plain = state.request();
        assert_eq!(
            (plain.name.as_str(), plain.description.as_str()),
            ("Demo", "d")
        );
        assert!(plain.copy.is_none());

        state.sections = [true, false, true, false, false];
        state.source = Some(PathBuf::from("/other"));
        let copy = state.request().copy.unwrap();
        assert_eq!(copy.source, Path::new("/other"));
        assert_eq!(copy.sections, vec![Section::Agents, Section::Providers]);
    }

    #[test]
    fn every_section_label_exists() {
        for locale in Locale::ALL {
            for section in Section::ALL {
                let key = format!("setup.section.{}", section.key());
                assert_ne!(locale.text(&key), key);
            }
        }
    }

    fn render(state: &mut State, root: &Path, registry: &Registry) {
        for locale in Locale::ALL {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut toasts = Toasts::default();
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    assert!(show(state, ui, locale, root, registry, &mut toasts).is_none());
                });
                output.textures_delta.clear();
            }
        }
    }

    #[test]
    fn renders_without_and_with_another_project() {
        let source = Scratch::new("setup-source");
        let ws = project::create(&source.0, state_request("Source")).unwrap();
        let mut registry = Registry::default();
        let now = ws.store.now().unwrap();
        registry.touch(&ws.info, &now);

        let target = Scratch::new("setup-target");
        let mut state = State::default();
        render(&mut state, &target.0, &Registry::default());
        render(&mut state, &target.0, &registry);
        state.source = Some(PathBuf::from(&ws.info.path));
        let other = Scratch::new("setup-more-recent");
        let other_ws = project::create(&other.0, state_request("More recent")).unwrap();
        registry.touch(&other_ws.info, &now);
        render(&mut state, &target.0, &registry);
        assert_eq!(
            state.request().copy.unwrap().source,
            Path::new(&ws.info.path)
        );
        assert_eq!(
            state.name,
            target.0.file_name().unwrap().to_string_lossy().as_ref()
        );
    }

    fn state_request(name: &str) -> CreateRequest {
        named(name).request()
    }
}
