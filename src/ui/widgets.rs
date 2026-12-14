//! Form building blocks shared by the GPUI screens.

use crate::theme::px;
use std::ops::RangeInclusive;

use gpui_kit::base::ScrollBounce;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::StepAction;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::i18n::Locale;
use crate::model::Tool;
use crate::theme;

/// `area` scrolled by a handle the caller keeps, with its scrollbar. `overflow_y_scrollbar`
/// scrolls on a handle of its own, so it cannot be driven from outside. `area` sets
/// `track_scroll(handle)` and `overflow_y_scroll()`.
pub fn scroll_area(id: impl Into<ElementId>, handle: &ScrollHandle, area: impl IntoElement) -> Div {
    v_flex()
        .relative()
        .child(ScrollBounce::new(id, handle, area))
        .vertical_scrollbar(handle)
}

/// Whether the area sits at its end, so new output may be followed. The slack covers the
/// blank tail under the last row.
pub fn at_end(handle: &ScrollHandle, zoom: f32) -> bool {
    handle.offset().y <= gpui_kit::px(48.0 * zoom) - handle.max_offset().y
}

/// A labelled form field with an optional small muted hint underneath.
pub fn field(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(5.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(label.into()),
        )
        .child(control)
        .when_some(hint, |col, hint| {
            col.child(
                div()
                    .max_w(px(theme::TEXT_WIDTH))
                    .text_xs()
                    .text_color(s.muted)
                    .child(hint),
            )
        })
}

/// A crisp switch row with label.
pub fn toggle_switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Switch {
    use gpui_kit::component::Disableable;
    Switch::new(id)
        .small()
        .label(label.into())
        .checked(checked)
        .disabled(disabled)
        .on_change(on_change)
}

/// A crisp checkbox row with label.
pub fn checkbox(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .small()
        .label(label.into())
        .checked(checked)
        .on_change(on_change)
}

/// Drops orphaned tool IDs (when tools are present) and renders checkboxes for each project tool.
pub fn prune_missing_tools(tools: &[Tool], selected: &mut Vec<String>) {
    if !tools.is_empty() {
        selected.retain(|id| tools.iter().any(|t| &t.id == id));
    }
}

/// Renders the custom-tool assignment checkboxes for an agent profile.
pub fn tool_picker(
    id_prefix: &'static str,
    locale: Locale,
    tools: &[Tool],
    selected: &[String],
    on_toggle: impl Fn(String, bool, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(locale.text("agents.tools").to_owned()),
        )
        .when(tools.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("agents.tools_none").to_owned()),
            )
        })
        .children(tools.iter().enumerate().map(|(index, tool)| {
            let checked = selected.contains(&tool.id);
            let label = if tool.enabled {
                tool.name.clone()
            } else {
                format!("{} ({})", tool.name, locale.text("agents.tool_disabled"))
            };
            let tool_id = tool.id.clone();
            let on_toggle = on_toggle.clone();
            checkbox(
                (id_prefix, index),
                label,
                checked,
                move |next, window, cx| {
                    on_toggle(tool_id.clone(), *next, window, cx);
                },
            )
        }))
}

/// Applies a `NumberInput` stepper increment/decrement clamped to `range`.
pub fn step_u32(current: u32, action: StepAction, step: u32, range: RangeInclusive<u32>) -> u32 {
    let next = match action {
        StepAction::Increment => current.saturating_add(step),
        StepAction::Decrement => current.saturating_sub(step),
    };
    next.clamp(*range.start(), *range.end())
}

/// Applies a `NumberInput` stepper increment/decrement for `u64` clamped to `range`.
pub fn step_u64(current: u64, action: StepAction, step: u64, range: RangeInclusive<u64>) -> u64 {
    let next = match action {
        StepAction::Increment => current.saturating_add(step),
        StepAction::Decrement => current.saturating_sub(step),
    };
    next.clamp(*range.start(), *range.end())
}

/// Applies a `NumberInput` stepper increment/decrement for `f64` clamped to `range`.
pub fn step_f64(current: f64, action: StepAction, step: f64, range: RangeInclusive<f64>) -> f64 {
    let next = match action {
        StepAction::Increment => current + step,
        StepAction::Decrement => current - step,
    };
    // Round to 2 decimal places so repeated 0.1/0.5 steps stay crisp in display.
    let rounded = (next * 100.0).round() / 100.0;
    rounded.clamp(*range.start(), *range.end())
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
    use core::prelude::v1::test;

    #[test]
    fn lines_round_trip_and_drop_blanks() {
        assert_eq!(lines("  a \n\n b\n   \n"), vec!["a", "b"]);
        assert_eq!(join(&["a".to_owned(), "b".to_owned()]), "a\nb");
        assert!(lines("").is_empty());
    }

    #[test]
    fn steppers_clamp_to_their_bounds() {
        assert_eq!(step_u32(1, StepAction::Decrement, 1, 1..=10), 1);
        assert_eq!(step_u32(10, StepAction::Increment, 1, 1..=10), 10);
        assert_eq!(step_u64(100, StepAction::Increment, 50, 1..=120), 120);
        assert_eq!(step_f64(0.5, StepAction::Decrement, 0.5, 0.01..=10.0), 0.01);
    }
}
