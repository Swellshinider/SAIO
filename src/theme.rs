//! Visual style: a warm neutral ramp in light and dark (following the system), one cobalt
//! accent for the primary action, selection and focus, generous spacing and rounded
//! surfaces. Color elsewhere means status, shown as a dot followed by text.
//!
//! The layout helpers every screen shares live here too: `page`, `section`, `kv_grid`,
//! `empty_state`, `selectable_card`, `card_grid`, `split`, `chip`, `switch`, and the button
//! styles.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Shadow, Stroke, TextStyle,
    Theme, Visuals, vec2,
};

/// Phosphor Regular codepoints (see `assets/fonts/Phosphor-LICENSE.txt`). Each one was
/// checked by drawing its glyph from the bundled font.
pub mod icon {
    pub const ARROW_UP: &str = "\u{E08E}";
    pub const ARROW_DOWN: &str = "\u{E03E}";
    pub const PLUS: &str = "\u{E3D4}";
    pub const TRASH: &str = "\u{E4A6}";
    pub const X: &str = "\u{E4F6}";
    pub const ARROW_LEFT: &str = "\u{E058}";
    pub const ARROW_CLOCKWISE: &str = "\u{E036}";
    pub const CHECK_CIRCLE: &str = "\u{E184}";
    pub const WARNING: &str = "\u{E4E0}";
    pub const INFO: &str = "\u{E2CE}";
    pub const GLOBE: &str = "\u{E288}";
    pub const PLAY: &str = "\u{E3D0}";
    pub const ROBOT: &str = "\u{E762}";
    pub const PLUG: &str = "\u{E946}";
    pub const SHIELD_CHECK: &str = "\u{E40C}";
    pub const CARET_DOUBLE_LEFT: &str = "\u{E128}";
    pub const CARET_DOUBLE_RIGHT: &str = "\u{E12A}";
}

/// Corner radii, in points: controls, cards and dialogs.
pub const WIDGET_RADIUS: u8 = 8;
pub const CARD_RADIUS: u8 = 12;
pub const MODAL_RADIUS: u8 = 16;

/// The `width` a page gives `page`: the most its column may take, centered when the window is
/// wider. Both are unbounded, so a page fills the window; the names stay so a screen still
/// says whether it is a form or a table.
pub const PAGE_FORM: f32 = f32::INFINITY;
pub const PAGE_WIDE: f32 = f32::INFINITY;
/// Longest line of running text (a page subtitle, a section hint), so prose stays readable
/// on a wide page.
pub const TEXT_WIDTH: f32 = 720.0;
/// Space between sections of a page.
pub const SECTION_GAP: f32 = 16.0;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub muted: Color32,
    pub sidebar: Color32,
    pub primary: Color32,
    pub primary_soft: Color32,
    pub primary_text: Color32,
    pub success: Color32,
    pub success_bg: Color32,
    pub warning: Color32,
    pub warning_bg: Color32,
    pub danger: Color32,
    pub danger_bg: Color32,
    pub info: Color32,
    pub info_bg: Color32,
}

const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

const fn blend(foreground: u32, background: u32, percent: u32, shift: u32) -> u8 {
    let f = (foreground >> shift) & 0xFF;
    let b = (background >> shift) & 0xFF;
    ((f * percent + b * (100 - percent)) / 100) as u8
}

/// `foreground` over `background` at `percent` opacity.
const fn mix(foreground: u32, background: u32, percent: u32) -> Color32 {
    Color32::from_rgb(
        blend(foreground, background, percent, 16),
        blend(foreground, background, percent, 8),
        blend(foreground, background, percent, 0),
    )
}

const LIGHT: Palette = Palette {
    bg: rgb(0xF7F7F5),
    surface: rgb(0xFFFFFF),
    raised: rgb(0xF1F0ED),
    hover: rgb(0xE8E7E3),
    border: mix(0x1A1A19, 0xFFFFFF, 10),
    border_strong: mix(0x1A1A19, 0xFFFFFF, 50),
    text: rgb(0x1A1A19),
    secondary: rgb(0x52514E),
    muted: rgb(0x6A6964),
    sidebar: rgb(0xEFEEEA),
    primary: rgb(0x3355D6),
    primary_soft: mix(0x3355D6, 0xEFEEEA, 12),
    primary_text: rgb(0xFFFFFF),
    success: rgb(0x17663A),
    success_bg: rgb(0xE8F4ED),
    warning: rgb(0x8A5300),
    warning_bg: rgb(0xFBF1DC),
    danger: rgb(0xB3261E),
    danger_bg: rgb(0xFBECEB),
    info: rgb(0x1E5A99),
    info_bg: rgb(0xEAF2FA),
};

const DARK: Palette = Palette {
    bg: rgb(0x151517),
    surface: rgb(0x1D1D20),
    raised: rgb(0x262629),
    hover: rgb(0x303034),
    border: mix(0xEDEDED, 0x1D1D20, 11),
    border_strong: mix(0xEDEDED, 0x1D1D20, 50),
    text: rgb(0xEDEDED),
    secondary: rgb(0xA1A1A6),
    muted: rgb(0x8C8C92),
    sidebar: rgb(0x101012),
    primary: rgb(0x8AA4FF),
    primary_soft: mix(0x8AA4FF, 0x101012, 16),
    primary_text: rgb(0x0C1020),
    success: rgb(0x6FD09A),
    success_bg: rgb(0x14281D),
    warning: rgb(0xF0B95A),
    warning_bg: rgb(0x2E2410),
    danger: rgb(0xFF8D85),
    danger_bg: rgb(0x331816),
    info: rgb(0x8FC2F5),
    info_bg: rgb(0x13243A),
};

pub fn palette(ui: &egui::Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
    ctx.set_style_of(Theme::Dark, style(Visuals::dark(), &DARK));
    ctx.set_style_of(Theme::Light, style(Visuals::light(), &LIGHT));
    ctx.set_theme(egui::ThemePreference::System);
}

fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "phosphor".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Phosphor.ttf"
        ))),
    );
    if let Some(keys) = fonts.families.get_mut(&FontFamily::Proportional) {
        // Second, so the text font keeps priority for ordinary characters.
        keys.insert(keys.len().min(1), "phosphor".into());
    }
    // Headings, section titles and navigation use this family. It is the text font until a
    // heavier face is bundled, and then only this list changes.
    let semibold = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(semibold_family(), semibold);
    fonts
}

pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Text for titles: the semibold family at the body size, or at `size`.
pub fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, semibold_family()))
}

fn style(mut visuals: Visuals, p: &Palette) -> egui::Style {
    let radius = CornerRadius::same(WIDGET_RADIUS);
    let shadow_alpha = if visuals.dark_mode { 115 } else { 20 };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(MODAL_RADIUS);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    // Fields sit sunken into the cards that hold them.
    visuals.extreme_bg_color = p.bg;
    visuals.faint_bg_color = p.raised;
    visuals.hyperlink_color = p.primary;
    visuals.error_fg_color = p.danger;
    visuals.warn_fg_color = p.warning;
    visuals.selection.bg_fill = p.primary.gamma_multiply(0.3);
    visuals.selection.stroke = Stroke::new(1.5, p.primary);
    let widgets = &mut visuals.widgets;
    for (state, fill, stroke) in [
        (&mut widgets.noninteractive, p.surface, p.border),
        (&mut widgets.inactive, p.raised, p.border_strong),
        (&mut widgets.hovered, p.hover, p.secondary),
        (&mut widgets.active, p.hover, p.primary),
        (&mut widgets.open, p.hover, p.border_strong),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke.color = p.text;
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);

    let mut style = egui::Style {
        visuals,
        ..Default::default()
    };
    style.spacing.item_spacing = vec2(10.0, 8.0);
    style.spacing.button_padding = vec2(14.0, 7.0);
    style.spacing.interact_size.y = 34.0;
    style.spacing.window_margin = Margin::same(24);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.combo_width = 160.0;
    for (text_style, size) in [
        (TextStyle::Small, 13.0),
        (TextStyle::Body, 15.0),
        (TextStyle::Button, 15.0),
    ] {
        style
            .text_styles
            .insert(text_style, FontId::proportional(size));
    }
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(24.0, semibold_family()));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(13.5));
    style
}

// ---- Widgets ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Danger,
    Info,
    Neutral,
}

impl Tone {
    fn colors(self, p: &Palette) -> (Color32, Color32) {
        match self {
            Self::Success => (p.success, p.success_bg),
            Self::Warning => (p.warning, p.warning_bg),
            Self::Danger => (p.danger, p.danger_bg),
            Self::Info => (p.info, p.info_bg),
            Self::Neutral => (p.muted, p.raised),
        }
    }
}

/// A status: an 8px dot in the tone's color, then the label in the secondary color.
pub fn badge(ui: &mut egui::Ui, tone: Tone, text: &str) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), 4.0, tone.colors(&p).0);
        ui.label(RichText::new(text).color(p.secondary));
    });
}

/// An inline message: validation errors, empty-state hints and results.
pub fn notice(ui: &mut egui::Ui, tone: Tone, text: &str) {
    let (color, fill) = tone.colors(&palette(ui));
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.4)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color));
        });
}

pub fn card(ui: &egui::Ui) -> egui::Frame {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(18))
}

/// A page title.
pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).heading());
}

/// Secondary text for hints, paths and metadata.
pub fn muted(ui: &egui::Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).color(palette(ui).muted)
}

pub fn labeled(icon: &str, text: &str) -> String {
    format!("{icon}  {text}")
}

pub fn primary_button(ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(RichText::new(text).color(p.primary_text))
        .fill(p.primary)
        .stroke(Stroke::NONE)
}

pub fn danger_button(ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(RichText::new(text).color(p.danger))
        .fill(p.danger_bg)
        .stroke(Stroke::new(1.0, p.danger.gamma_multiply(0.4)))
}

/// The default button: a quiet fill and a border, for the action next to a primary one.
pub fn secondary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(text.into())
}

/// A button with no frame until it is hovered: Back, Dismiss and the like.
pub fn ghost_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(text.into()).frame_when_inactive(false)
}

/// A square, frameless icon button whose tooltip doubles as its accessible name.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(icon).size(17.0))
            .frame_when_inactive(false)
            .min_size(vec2(32.0, 32.0)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response.on_hover_text(label).on_disabled_hover_text(label)
}

// ---- Layout ----------------------------------------------------------------

/// A page: a title (with an optional subtitle) and `actions` on its right, then `body`,
/// in a scrolling column, centered in the window and at most `width` wide (a `width` of
/// infinity fills it).
pub fn page<R>(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    subtitle: Option<&str>,
    actions: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let column = ui.available_width().min(width);
            let side = (ui.available_width() - column) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(column);
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            heading(ui, title);
                            if let Some(subtitle) = subtitle {
                                ui.scope(|ui| {
                                    ui.set_max_width(TEXT_WIDTH);
                                    ui.label(muted(ui, subtitle));
                                });
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
                    });
                    ui.add_space(SECTION_GAP);
                    let shown = body(ui);
                    ui.add_space(SECTION_GAP);
                    shown
                })
                .inner
            })
            .inner
        })
        .inner
}

/// How many cards of at least `min_card` width, `gap` apart, fit in `width`. Never below one.
pub fn grid_columns(width: f32, min_card: f32, gap: f32) -> usize {
    (((width + gap) / (min_card + gap)).floor() as usize).max(1)
}

/// `items` as rows of equal-width cards, as many per row as fit at `min_card` wide.
pub fn card_grid<'a, T>(
    ui: &mut egui::Ui,
    min_card: f32,
    items: &'a [T],
    mut add: impl FnMut(&mut egui::Ui, &'a T),
) {
    let n = grid_columns(ui.available_width(), min_card, ui.spacing().item_spacing.x);
    for row in items.chunks(n) {
        ui.columns(n, |columns| {
            for (column, item) in columns.iter_mut().zip(row) {
                add(column, item);
            }
        });
    }
}

/// Calls `body` with column 0 then column 1 side by side when the parent is at least
/// `min_width` wide, else with the same `ui` twice so the two stack.
pub fn split(ui: &mut egui::Ui, min_width: f32, mut body: impl FnMut(&mut egui::Ui, usize)) {
    if ui.available_width() >= min_width {
        ui.columns(2, |columns| {
            for (i, column) in columns.iter_mut().enumerate() {
                body(column, i);
            }
        });
    } else {
        body(ui, 0);
        body(ui, 1);
    }
}

/// A titled card across the width of its parent, with an optional hint under the title.
pub fn section<R>(
    ui: &mut egui::Ui,
    title: &str,
    hint: Option<&str>,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let shown = card(ui)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(semibold(title, 17.0));
            }
            if let Some(hint) = hint {
                ui.scope(|ui| {
                    ui.set_max_width(TEXT_WIDTH);
                    ui.label(muted(ui, hint).small());
                });
            }
            if !title.is_empty() || hint.is_some() {
                ui.add_space(4.0);
            }
            body(ui)
        })
        .inner;
    ui.add_space(SECTION_GAP - ui.spacing().item_spacing.y);
    shown
}

/// The footer of a dialog: a rule, then the actions on the right. They are laid out right to
/// left, so add the primary action first and the cancel last, and they read Cancel, Primary.
pub fn dialog_actions<R>(ui: &mut egui::Ui, actions: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions)
        .inner
}

/// A small heading inside a card or dialog, for a group of fields.
pub fn subheading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(semibold(text, 15.0));
}

/// Nothing to show yet: an icon, a title and a line saying what to do, centered.
pub fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, body: &str) {
    let p = palette(ui);
    ui.vertical_centered(|ui| {
        ui.set_max_width(420.0);
        ui.add_space(24.0);
        ui.label(RichText::new(icon).size(32.0).color(p.muted));
        ui.add_space(4.0);
        ui.label(semibold(title, 17.0));
        ui.label(muted(ui, body));
        ui.add_space(24.0);
    });
}

/// A card that can be clicked. `add` draws what it holds, which must not be interactive
/// itself, because the card claims the clicks. The card fills when hovered and gets the
/// primary stroke when `selected`.
pub fn selectable_card<R>(
    ui: &mut egui::Ui,
    id: egui::Id,
    selected: bool,
    sense: egui::Sense,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> (R, egui::Response) {
    let p = palette(ui);
    let mut prepared = card(ui).begin(ui);
    prepared
        .content_ui
        .set_width(prepared.content_ui.available_width());
    let shown = add(&mut prepared.content_ui);
    let rect = prepared.allocate_space(ui).rect;
    let response = ui
        .interact(rect, id, sense)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        prepared.frame = prepared.frame.fill(p.raised);
    }
    if selected {
        prepared.frame = prepared.frame.stroke(Stroke::new(1.5, p.primary));
    }
    prepared.paint(ui);
    (shown, response)
}

/// Label and value pairs in two aligned columns.
pub fn kv_grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    let color = palette(ui).muted;
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            for (key, value) in rows {
                ui.label(RichText::new(*key).color(color));
                ui.label(value);
                ui.end_row();
            }
        });
}

/// A small pill for a label or a tag.
pub fn chip(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(p.secondary));
        });
}

/// A pill toggle with its label after it. The label is its accessible name.
pub fn switch(ui: &mut egui::Ui, label: &str, on: &mut bool) -> egui::Response {
    let p = palette(ui);
    let size = vec2(38.0, 22.0);
    let mut response = ui
        .horizontal(|ui| {
            let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
            if response.clicked() {
                *on = !*on;
                response.mark_changed();
            }
            let t = ui.ctx().animate_bool_responsive(response.id, *on);
            let radius = rect.height() / 2.0;
            let track = if *on { p.primary } else { p.border_strong };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(radius as u8), track);
            let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
            ui.painter()
                .circle_filled(egui::pos2(x, rect.center().y), radius - 3.0, p.surface);
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(radius as u8 + 2),
                    Stroke::new(1.5, p.primary),
                    egui::StrokeKind::Outside,
                );
            }
            ui.label(label);
            response
        })
        .inner;
    response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let on = *on;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, on, label));
    response
}

/// One item of the sidebar: an icon and a label across the width, filled when selected.
/// `live` adds a dot after the label, for something running. `compact` is the icon rail: only
/// the icon, centered, with the label as its tooltip and the dot at the icon's corner.
pub fn nav_item(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    selected: bool,
    live: bool,
    compact: bool,
) -> egui::Response {
    let p = palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 38.0), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label));
    let (fill, ink) = if selected {
        (p.primary_soft, p.primary)
    } else if response.hovered() {
        (p.hover, p.text)
    } else {
        (Color32::TRANSPARENT, p.secondary)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(WIDGET_RADIUS), fill);
    let painter = ui.painter();
    if compact {
        let icon_at = painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::proportional(18.0),
            ink,
        );
        if live {
            painter.circle_filled(icon_at.right_top(), 4.0, p.success);
        }
        return response.on_hover_text(label);
    }
    painter.text(
        rect.left_center() + vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        icon,
        FontId::proportional(18.0),
        ink,
    );
    let font = if selected {
        FontId::new(15.0, semibold_family())
    } else {
        FontId::proportional(15.0)
    };
    let text = painter.text(
        rect.left_center() + vec2(40.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        ink,
    );
    if live {
        painter.circle_filled(
            egui::pos2(text.right() + 10.0, rect.center().y),
            4.0,
            p.success,
        );
    }
    response
}

/// Save and Revert with the unsaved marker, in one row. Returns (saved, reverted).
pub fn save_bar(
    ui: &mut egui::Ui,
    dirty: bool,
    can_save: bool,
    labels: (&str, &str, &str),
) -> (bool, bool) {
    let (save, revert, unsaved) = labels;
    let (mut saved, mut reverted) = (false, false);
    ui.horizontal(|ui| {
        saved = ui.add_enabled(can_save, primary_button(ui, save)).clicked();
        reverted = ui.add_enabled(dirty, secondary_button(revert)).clicked();
        if dirty {
            badge(ui, Tone::Warning, unsaved);
        }
    });
    (saved, reverted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_uses_the_whole_width() {
        let ctx = egui::Context::default();
        install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1800.0, 900.0),
            )),
            ..Default::default()
        };
        let mut body = 0.0;
        let long = "word ".repeat(200);
        let mut output = ctx.run_ui(input, |ui| {
            page(
                ui,
                PAGE_FORM,
                "Title",
                Some(&long),
                |_| {},
                |ui| {
                    body = ui.available_width();
                    section(ui, "Section", Some(&long), |_| {});
                },
            );
        });
        output.textures_delta.clear();
        assert!(body > 1100.0, "the body is {body} wide");

        // The subtitle and the section hint wrap at `TEXT_WIDTH`, whatever the window.
        let mut widest = 0.0f32;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                widest = widest.max(text.galley.rect.width());
            }
        }
        assert!(widest > TEXT_WIDTH - 120.0, "the prose is {widest} wide");
        assert!(widest <= TEXT_WIDTH, "the prose is {widest} wide");
    }

    #[test]
    fn grid_columns_fit_whole_cards_and_never_drop_below_one() {
        assert_eq!(grid_columns(0.0, 300.0, 10.0), 1);
        assert_eq!(grid_columns(200.0, 300.0, 10.0), 1);
        assert_eq!(grid_columns(300.0, 300.0, 10.0), 1);
        assert_eq!(grid_columns(609.0, 300.0, 10.0), 1);
        assert_eq!(grid_columns(610.0, 300.0, 10.0), 2);
        assert_eq!(grid_columns(940.0, 300.0, 10.0), 3);
    }

    #[test]
    fn split_makes_two_columns_when_wide_and_stacks_when_narrow() {
        let ctx = egui::Context::default();
        install(&ctx);
        let widths = |screen: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(screen, 600.0),
                )),
                ..Default::default()
            };
            let mut seen = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let whole = ui.available_width();
                split(ui, 800.0, |ui, column| {
                    seen.push((column, ui.available_width(), whole));
                });
            });
            output.textures_delta.clear();
            seen
        };
        let wide = widths(1000.0);
        assert_eq!(wide.iter().map(|s| s.0).collect::<Vec<_>>(), [0, 1]);
        assert!(wide.iter().all(|(_, w, whole)| *w < whole * 0.6));
        let narrow = widths(600.0);
        assert_eq!(narrow.iter().map(|s| s.0).collect::<Vec<_>>(), [0, 1]);
        assert!(narrow.iter().all(|(_, w, whole)| w == whole));
    }

    #[test]
    fn mix_blends_towards_the_background() {
        assert_eq!(
            mix(0x000000, 0xFFFFFF, 50),
            Color32::from_rgb(127, 127, 127)
        );
        assert_eq!(mix(0x123456, 0xFFFFFF, 100), rgb(0x123456));
        assert_eq!(mix(0x123456, 0xFFFFFF, 0), rgb(0xFFFFFF));
    }
}
