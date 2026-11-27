//! Form building blocks shared by the screens. A label sits above its field and
//! is attached to it for assistive technology.

use std::ops::RangeInclusive;

use eframe::egui::{self, Response, TextEdit, Ui};

use crate::i18n::Locale;

fn labelled(ui: &mut Ui, label: &str, field: impl FnOnce(&mut Ui) -> Response) -> Response {
    let name = ui.label(label);
    let response = field(ui);
    response.labelled_by(name.id)
}

/// A single-line text field across the full width.
pub fn text_field(ui: &mut Ui, label: &str, value: &mut String) -> Response {
    labelled(ui, label, |ui| {
        ui.add(TextEdit::singleline(value).desired_width(f32::INFINITY))
    })
}

/// A multi-line text field across the full width.
pub fn text_area(ui: &mut Ui, label: &str, value: &mut String, rows: usize) -> Response {
    labelled(ui, label, |ui| {
        ui.add(
            TextEdit::multiline(value)
                .desired_rows(rows)
                .desired_width(f32::INFINITY),
        )
    })
}

/// A multi-line field where each line is one entry of a list. Use `lines` and `join` to convert.
pub fn lines_field(ui: &mut Ui, label: &str, value: &mut String) -> Response {
    text_area(ui, label, value, 3)
}

pub fn int_field(
    ui: &mut Ui,
    label: &str,
    value: &mut u32,
    range: RangeInclusive<u32>,
) -> Response {
    labelled(ui, label, |ui| {
        ui.add(egui::DragValue::new(value).range(range))
    })
}

pub fn float_field(
    ui: &mut Ui,
    label: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
) -> Response {
    labelled(ui, label, |ui| {
        ui.add(egui::DragValue::new(value).range(range).speed(0.1))
    })
}

/// A drop-down over `options` (value, shown text). `id` must be unique within the screen.
pub fn select<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    id: &str,
    current: &mut T,
    options: &[(T, &str)],
) -> Response {
    labelled(ui, label, |ui| {
        let shown = options
            .iter()
            .find(|(value, _)| value == current)
            .map_or("", |(_, text)| *text);
        egui::ComboBox::from_id_salt(id)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (value, text) in options {
                    ui.selectable_value(current, *value, *text);
                }
            })
            .response
    })
}

/// A drop-down over the values of an enum, shown as the catalog text `<prefix>.<key>`.
/// `label_key` is the catalog key of the label and doubles as the id of the drop-down.
pub fn enum_select<T: Copy + PartialEq>(
    ui: &mut Ui,
    locale: Locale,
    label_key: &str,
    current: &mut T,
    (all, prefix, key): (&[T], &str, fn(T) -> &'static str),
) -> Response {
    let texts: Vec<(T, String)> = all
        .iter()
        .map(|v| (*v, locale.text(&format!("{prefix}.{}", key(*v))).to_owned()))
        .collect();
    let options: Vec<(T, &str)> = texts.iter().map(|(v, t)| (*v, t.as_str())).collect();
    select(ui, locale.text(label_key), label_key, current, &options)
}

/// A drop-down over (id, shown text) pairs that edits an id. An id that is not among the
/// options is shown as it is, and an empty one shows `placeholder`.
pub fn pick_id(
    ui: &mut Ui,
    salt: &str,
    current: &mut String,
    options: &[(String, String)],
    placeholder: &str,
) -> Response {
    let shown = options
        .iter()
        .find(|(value, _)| value == current)
        .map_or(
            if current.is_empty() {
                placeholder
            } else {
                current.as_str()
            },
            |(_, text)| text.as_str(),
        )
        .to_owned();
    egui::ComboBox::from_id_salt(salt)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (value, text) in options {
                ui.selectable_value(current, value.clone(), text.as_str());
            }
        })
        .response
}

/// A checkbox with its label.
pub fn check(ui: &mut Ui, label: &str, value: &mut bool) -> Response {
    ui.checkbox(value, label)
}

/// Non-empty trimmed lines of `text`, one list entry each.
pub fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn join(list: &[String]) -> String {
    list.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip_and_drop_blanks() {
        assert_eq!(lines("  a \n\n b\n   \n"), vec!["a", "b"]);
        assert_eq!(join(&["a".to_owned(), "b".to_owned()]), "a\nb");
        assert!(lines("").is_empty());
    }
}
