//! First run in a folder: name the project and optionally copy settings from another one.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{error_text, widgets};
use crate::app::SaioApp;
use crate::model::Section;
use crate::project::{self, CopyRequest, CreateRequest};
use crate::theme::{self, Tone};

/// Width of the centered setup card column.
const COLUMN: f32 = 580.0;

struct SetupInputs {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

pub struct State {
    /// The name is filled from the folder on the first render.
    started: bool,
    name: String,
    description: String,
    source: Option<PathBuf>,
    /// Checked sections, in `Section::ALL` order.
    sections: [bool; Section::ALL.len()],
    inputs: Option<SetupInputs>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            started: false,
            name: String::new(),
            description: String::new(),
            source: None,
            sections: [true; Section::ALL.len()],
            inputs: None,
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

fn ensure_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> (Entity<InputState>, Entity<TextareaState>) {
    let root = app.projects[index].root.clone();
    if !app.projects[index].setup.started {
        app.projects[index].setup.started = true;
        app.projects[index].setup.name = root
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
    }
    if let Some(inputs) = &app.projects[index].setup.inputs {
        return (inputs.name.clone(), inputs.description.clone());
    }
    let init_name = app.projects[index].setup.name.clone();
    let init_desc = app.projects[index].setup.description.clone();

    let name_input = cx.new(|cx| InputState::new(window, cx).default_value(init_name));
    let desc_input = cx.new(|cx| TextareaState::new(window, cx).default_value(init_desc));

    let r1 = root.clone();
    let sub1 = cx.subscribe_in(
        &name_input,
        window,
        move |app, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(i) = app.entry_index(&r1)
            {
                app.projects[i].setup.name = input.read(cx).value().to_string();
                cx.notify();
            }
        },
    );
    let r2 = root;
    let sub2 = cx.subscribe_in(
        &desc_input,
        window,
        move |app, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(i) = app.entry_index(&r2)
            {
                app.projects[i].setup.description = input.read(cx).value().to_string();
                cx.notify();
            }
        },
    );

    app.projects[index].setup.inputs = Some(SetupInputs {
        name: name_input.clone(),
        description: desc_input.clone(),
        _subs: vec![sub1, sub2],
    });
    (name_input, desc_input)
}

/// Shown when the folder has no `.saio/` yet.
pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let (name_input, desc_input) = ensure_inputs(app, index, window, cx);
    let root = app.projects[index].root.clone();
    let locale = app.locale;
    let others: Vec<(PathBuf, String)> = app
        .registry
        .others(&root)
        .into_iter()
        .map(|r| (PathBuf::from(&r.path), format!("{} - {}", r.name, r.path)))
        .collect();

    if app.projects[index]
        .setup
        .source
        .as_ref()
        .is_some_and(|src| !others.iter().any(|(p, _)| p == src))
    {
        app.projects[index].setup.source = None;
    }

    let source = app.projects[index].setup.source.clone();
    let sections = app.projects[index].setup.sections;
    let issue = app.projects[index].setup.issue();
    let s = theme::surfaces(cx);

    let copy_label = source
        .as_ref()
        .and_then(|src| {
            others
                .iter()
                .find(|(p, _)| p == src)
                .map(|(_, l)| l.clone())
        })
        .unwrap_or_else(|| locale.text("common.none").to_owned());

    let app_handle = cx.entity().clone();
    let root_for_menu = root.clone();
    let none_label = locale.text("common.none").to_owned();
    let current_source = source.clone();
    let others_for_menu = others.clone();

    let copy_control: AnyElement = if others.is_empty() {
        div()
            .text_sm()
            .text_color(s.muted)
            .child(locale.text("setup.no_others").to_owned())
            .into_any_element()
    } else {
        widgets::field(
            locale.text("setup.copy_from").to_owned(),
            None,
            Button::new("setup-copy-from")
                .secondary()
                .small()
                .label(copy_label)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    let h = app_handle.clone();
                    let r = root_for_menu.clone();
                    menu = menu.item(
                        PopupMenuItem::new(none_label.clone())
                            .checked(current_source.is_none())
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i].setup.source = None;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                    for (path, label) in &others_for_menu {
                        let h = app_handle.clone();
                        let r = root_for_menu.clone();
                        let p = path.clone();
                        let checked = current_source.as_ref() == Some(path);
                        menu =
                            menu.item(PopupMenuItem::new(label.clone()).checked(checked).on_click(
                                move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            app.projects[i].setup.source = Some(p.clone());
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    menu
                }),
            cx,
        )
        .into_any_element()
    };

    let sections_grid = source.as_ref().map(|_| {
        let mut left = v_flex().flex_1().gap(px(8.0));
        let mut right = v_flex().flex_1().gap(px(8.0));
        for (i, (section, checked)) in Section::ALL.into_iter().zip(sections).enumerate() {
            let key = format!("setup.section.{}", section.key());
            let r = root.clone();
            let cb = widgets::checkbox(
                ("setup-section", i),
                locale.text(&key).to_owned(),
                checked,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(idx) = app.entry_index(&r) {
                        app.projects[idx].setup.sections[i] = *next;
                        cx.notify();
                    }
                }),
            );
            if i % 2 == 0 {
                left = left.child(cb);
            } else {
                right = right.child(cb);
            }
        }
        v_flex()
            .w_full()
            .pt(px(6.0))
            .gap(px(8.0))
            .child(theme::subheading(
                locale.text("setup.copy_sections").to_owned(),
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(16.0))
                    .child(left)
                    .child(right),
            )
    });

    let root_create = root.clone();

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .items_center()
        .px(px(28.0))
        .py(px(36.0))
        .child(
            v_flex()
                .w(px(COLUMN))
                .max_w(px(COLUMN))
                .gap(px(theme::SECTION_GAP))
                .child(
                    v_flex()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(22.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(locale.text("setup.title").to_owned()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(s.muted)
                                .child(locale.text("setup.explain").to_owned()),
                        )
                        .child(
                            h_flex()
                                .pt(px(6.0))
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(s.muted)
                                        .child(locale.text("setup.folder").to_owned()),
                                )
                                .child(theme::mono_chip(root.display().to_string(), cx)),
                        ),
                )
                .child(theme::section(
                    locale.text("setup.project").to_owned(),
                    None,
                    v_flex()
                        .w_full()
                        .gap(px(12.0))
                        .child(widgets::field(
                            locale.text("setup.name").to_owned(),
                            None,
                            Input::new(&name_input).small(),
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("setup.description").to_owned(),
                            None,
                            Textarea::new(&desc_input).h(px(84.0)),
                            cx,
                        )),
                    cx,
                ))
                .child(theme::section(
                    locale.text("setup.copy_title").to_owned(),
                    source
                        .is_some()
                        .then(|| locale.text("setup.excluded").to_owned().into()),
                    v_flex()
                        .w_full()
                        .gap(px(10.0))
                        .child(copy_control)
                        .when_some(sections_grid, |col, grid| col.child(grid)),
                    cx,
                ))
                .when_some(issue, |col, code| {
                    col.child(theme::notice(
                        Tone::Danger,
                        locale.text(&format!("error.{code}")).to_owned(),
                        cx,
                    ))
                })
                .child(
                    h_flex().w_full().justify_end().child(
                        Button::new("setup-create")
                            .primary()
                            .label(locale.text("common.create").to_owned())
                            .disabled(issue.is_some())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let Some(i) = app.entry_index(&root_create) else {
                                    return;
                                };
                                let req = app.projects[i].setup.request();
                                match project::create(&root_create, req) {
                                    Ok(workspace) => {
                                        app.complete_setup(&root_create, workspace, cx)
                                    }
                                    Err(error) => {
                                        app.toasts
                                            .push(error_text(app.locale, &error), Tone::Danger);
                                        cx.notify();
                                    }
                                }
                            })),
                    ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::{Registry, tests::Scratch};
    use core::prelude::v1::test;
    use std::path::Path;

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

    #[gpui_kit::test]
    fn renders_without_and_with_another_project(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(crate::project::ThemePreference::Dark, cx);
        });
        let source = Scratch::new("setup-source");
        let ws = project::create(&source.0, named("Source").request()).unwrap();
        let mut registry = Registry::default();
        let now = ws.store.now().unwrap();
        registry.touch(&ws.info, &now);

        let target = Scratch::new("setup-target");
        let target_root = target.0.clone();
        let fake = crate::run::fake::Scripted::shared();
        let factory: crate::app::BackendFactory = {
            let fake = fake.clone();
            Box::new(move |_| fake.clone())
        };

        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                SaioApp::new_for_test(
                    target_root.clone(),
                    None,
                    Locale::English,
                    registry.clone(),
                    factory,
                    cx,
                )
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |r, _| {
            r.view().clone().downcast::<SaioApp>().unwrap()
        });

        for locale in Locale::ALL {
            visual_cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.locale = locale;
                    app.projects[0].setup.source = Some(PathBuf::from(&ws.info.path));
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
        }
        app.read_with(visual_cx, |app, _| {
            assert_eq!(
                app.projects[0].setup.request().copy.unwrap().source,
                Path::new(&ws.info.path)
            );
            assert_eq!(
                app.projects[0].setup.name,
                target.0.file_name().unwrap().to_string_lossy().as_ref()
            );
        });
    }
}
