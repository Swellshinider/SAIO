use std::borrow::Cow;
use std::path::{Path, PathBuf};

use eframe::egui;

use crate::{i18n::Locale, project, theme, ui};

pub(super) enum Action {
    Select(PathBuf),
    Cancel,
}

pub(super) struct FolderPicker {
    folder: PathBuf,
    input: String,
    children: Vec<PathBuf>,
    error: Option<crate::error::Error>,
}

impl FolderPicker {
    pub(super) fn new(folder: PathBuf) -> Self {
        let mut picker = Self {
            folder: PathBuf::new(),
            input: String::new(),
            children: Vec::new(),
            error: None,
        };
        picker.browse(folder);
        picker
    }

    fn browse(&mut self, folder: PathBuf) {
        self.input = folder.display().to_string();
        self.children.clear();
        self.error = match std::fs::read_dir(&folder) {
            Ok(entries) => {
                self.children.extend(
                    entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| path.is_dir()),
                );
                self.children.sort();
                None
            }
            Err(error) => Some(error.into()),
        };
        self.folder = folder;
    }

    fn chosen(&self) -> crate::error::Result<PathBuf> {
        if self.input == self.folder.to_string_lossy() {
            return project::canonical(&self.folder);
        }
        let input = Path::new(&self.input);
        if input.as_os_str().is_empty() {
            return Err(crate::error::Error::Validation("path_invalid"));
        }
        project::canonical(&self.folder.join(input))
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, locale: Locale) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::unique("project-folder")).show(ctx, |ui| {
            ui.set_width(440.0);
            theme::heading(ui, locale.text("nav.choose_folder"));
            let path_label = ui.label(locale.text("nav.folder_path"));
            ui.horizontal(|ui| {
                let button_width = 64.0;
                let input_width = ui.available_width() - button_width - ui.spacing().item_spacing.x;
                let field = ui
                    .add_sized(
                        [input_width, ui.spacing().interact_size.y],
                        egui::TextEdit::singleline(&mut self.input).desired_width(f32::INFINITY),
                    )
                    .labelled_by(path_label.id);
                let action = locale.text("nav.open_folder");
                let button = ui.add_sized(
                    [button_width, field.rect.height()],
                    egui::Button::new("[...]"),
                );
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, action));
                if button.on_hover_text(action).clicked() {
                    match self.chosen() {
                        Ok(folder) => self.browse(folder),
                        Err(error) => self.error = Some(error),
                    }
                }
            });
            if let Some(folder) = self.tree(ui, locale) {
                self.browse(folder);
            }
            if let Some(error) = &self.error {
                theme::notice(ui, theme::Tone::Danger, &ui::error_text(locale, error));
            }
            theme::dialog_actions(ui, |ui| {
                if ui
                    .add(theme::primary_button(ui, locale.text("nav.add_project")))
                    .clicked()
                {
                    match self.chosen() {
                        Ok(folder) => return Some(Action::Select(folder)),
                        Err(error) => self.error = Some(error),
                    }
                }
                if ui
                    .add(theme::secondary_button(locale.text("common.cancel")))
                    .clicked()
                {
                    return Some(Action::Cancel);
                }
                None
            })
        });
        let dismissed = modal.inner.is_none() && modal.should_close();
        modal.inner.or(dismissed.then_some(Action::Cancel))
    }

    fn tree(&self, ui: &mut egui::Ui, locale: Locale) -> Option<PathBuf> {
        let parent = self
            .folder
            .parent()
            .filter(|path| !path.as_os_str().is_empty());
        let folders = parent
            .into_iter()
            .chain(self.children.iter().map(PathBuf::as_path));
        let count = self.children.len() + usize::from(parent.is_some());
        let palette = theme::palette(ui);
        egui::Frame::new()
            .fill(palette.bg)
            .stroke(egui::Stroke::new(1.0, palette.border))
            .corner_radius(egui::CornerRadius::same(theme::WIDGET_RADIUS))
            .inner_margin(6)
            .show(ui, |ui| {
                let spacing = ui.spacing_mut();
                spacing.scroll = egui::style::ScrollStyle::solid();
                spacing.interact_size.y = 25.0;
                spacing.button_padding = egui::vec2(8.0, 3.0);
                spacing.item_spacing.y = 1.0;
                egui::ScrollArea::vertical()
                    .id_salt(&self.folder)
                    .auto_shrink([false, true])
                    .max_height(230.0)
                    .show(ui, |ui| {
                        let mut next = None;
                        let mut trunk_top = None;
                        let width = ui.available_width();
                        let stroke = egui::Stroke::new(1.0, palette.muted);
                        for (index, folder) in folders.enumerate() {
                            let (name, label) = if Some(folder) == parent {
                                (
                                    "../".to_owned(),
                                    Cow::Borrowed(locale.text("nav.parent_folder")),
                                )
                            } else {
                                let label =
                                    folder.file_name().unwrap_or_default().to_string_lossy();
                                (format!("{label}/"), label)
                            };
                            let gutter =
                                egui::Atom::custom(egui::IdSalt::new("branch"), [24.0, 1.0]);
                            let name = egui::RichText::new(name).monospace();
                            let row = egui::Button::new((gutter, name, egui::Atom::grow()))
                                .frame_when_inactive(false)
                                .min_size(egui::vec2(width, 25.0))
                                .truncate();
                            let response = ui.add(row);
                            let rect = response.rect;
                            let top = *trunk_top
                                .get_or_insert(egui::pos2(rect.left() + 10.0, rect.top() + 3.0));
                            let joint = egui::pos2(top.x, rect.center().y);
                            let end = joint + egui::vec2(18.0, 0.0);
                            if index + 1 == count {
                                ui.painter()
                                    .add(egui::Shape::line(vec![top, joint, end], stroke));
                            } else {
                                ui.painter().line_segment([joint, end], stroke);
                            }
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, &label)
                            });
                            if response.on_hover_text(label).clicked() {
                                next = Some(folder.to_owned());
                            }
                        }
                        next
                    })
                    .inner
            })
            .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn lists_folders_and_resolves_a_typed_path_from_the_current_folder() {
        let root = Scratch::new("folder-picker");
        let child = root.0.join("project");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(root.0.join("file.txt"), "").unwrap();
        let mut picker = FolderPicker::new(root.0.clone());
        assert_eq!(picker.children, std::slice::from_ref(&child));
        picker.input = "project".into();
        assert_eq!(
            picker.chosen().unwrap(),
            project::canonical(&child).unwrap()
        );
        picker.input = "file.txt".into();
        assert!(matches!(
            picker.chosen(),
            Err(crate::error::Error::Validation("path_invalid"))
        ));
    }

    #[test]
    fn the_inline_browse_button_and_parent_row_are_clickable() {
        let root = Scratch::new("folder-picker-parent");
        let child = root.0.join("child");
        std::fs::create_dir(&child).unwrap();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut picker = FolderPicker::new(root.0.clone());
        picker.input = "child".to_owned();
        let mut draw = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |_| {
                    picker.show(&ctx, Locale::English);
                },
            );
            output.textures_delta.clear();
            output
        };
        draw(Vec::new());
        let rendered = draw(Vec::new());
        let position = |rendered: &egui::FullOutput, label: &str| {
            rendered
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos),
                    _ => None,
                })
                .expect("the control is drawn")
        };
        let browse = position(&rendered, "[...]");
        let field = position(&rendered, "child");
        assert!(browse.x > field.x && (browse.y - field.y).abs() < 8.0);
        let click = |pos: egui::Pos2, pressed| egui::Event::PointerButton {
            pos: pos + egui::vec2(2.0, 3.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![click(browse, true)]);
        draw(vec![click(browse, false)]);
        let rendered = draw(Vec::new());
        let child = project::canonical(&child).unwrap();
        position(&rendered, &child.to_string_lossy());
        let parent = position(&rendered, "../");
        draw(vec![click(parent, true)]);
        draw(vec![click(parent, false)]);
        assert_eq!(picker.folder, child.parent().unwrap());
    }

    #[test]
    fn overflowing_folder_tree_puts_the_scrollbar_at_the_right_edge() {
        let root = Scratch::new("folder-picker-scrollbar");
        let mut picker = FolderPicker::new(root.0.clone());
        picker.children = (0..20)
            .map(|index| root.0.join(format!("folder-{index:02}")))
            .collect();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut right = 0.0;
        let mut draw = || {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(440.0);
                right = ui.max_rect().right();
                picker.tree(ui, Locale::English);
            })
        };
        draw().textures_delta.clear();
        let mut output = draw();
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(shape)
                if shape.rect.height() >= 200.0
                    && shape.rect.width() <= 20.0
                    && (right - shape.rect.right()).abs() <= 20.0)
        }));
    }

    #[test]
    fn folder_tree_draws_one_trunk_with_a_joined_last_branch() {
        let root = Scratch::new("folder-picker-branches");
        let mut picker = FolderPicker::new(root.0.clone());
        picker.children = ["first", "middle", "last"]
            .map(|name| root.0.join(name))
            .to_vec();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_width(440.0);
            picker.tree(ui, Locale::English);
        });
        output.textures_delta.clear();
        let [top, joint, end] = output
            .shapes
            .iter()
            .find_map(|clipped| {
                if let egui::Shape::Path(path) = &clipped.shape
                    && let [top, joint, end] = path.points.as_slice()
                {
                    return Some([*top, *joint, *end]);
                }
                None
            })
            .expect("a single path joins the trunk to the last row");
        assert_eq!(top.x, joint.x);
        assert_eq!(joint.y, end.y);
        let arms: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::LineSegment {
                    points: [start, end],
                    ..
                } if start.x == top.x => Some((start, end)),
                _ => None,
            })
            .collect();
        assert_eq!(arms.len(), 3);
        assert!(arms.into_iter().all(|(start, finish)| {
            top.y < start.y && start.y < joint.y && start.y == finish.y && finish.x == end.x
        }));
    }
}
