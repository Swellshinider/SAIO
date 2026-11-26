//! Visual style: a neutral graphite ramp in light and dark (following the
//! system), one cobalt accent for the primary action, selection and focus.
//! Color elsewhere means status, shown as a dot followed by text.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Shadow, Stroke, TextStyle,
    Theme, Visuals, vec2,
};

/// Phosphor Regular codepoints (see `assets/fonts/Phosphor-LICENSE.txt`).
pub mod icon {
    pub const PLUS: &str = "\u{E3D4}";
    pub const TRASH: &str = "\u{E4A6}";
    pub const X: &str = "\u{E4F6}";
}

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
    pub primary: Color32,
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
    bg: rgb(0xFAFAFA),
    surface: rgb(0xFFFFFF),
    raised: rgb(0xF4F4F5),
    hover: rgb(0xEBEBED),
    border: mix(0x171717, 0xFFFFFF, 12),
    border_strong: mix(0x171717, 0xFFFFFF, 50),
    text: rgb(0x171717),
    secondary: rgb(0x525252),
    muted: rgb(0x6B6B6B),
    primary: rgb(0x2447C8),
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
    bg: rgb(0x141415),
    surface: rgb(0x19191B),
    raised: rgb(0x232325),
    hover: rgb(0x2C2C2F),
    border: mix(0xEDEDED, 0x19191B, 12),
    border_strong: mix(0xEDEDED, 0x19191B, 50),
    text: rgb(0xEDEDED),
    secondary: rgb(0xA1A1A6),
    muted: rgb(0x8C8C92),
    primary: rgb(0x7C9BFF),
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
    fonts
}

fn style(mut visuals: Visuals, p: &Palette) -> egui::Style {
    let radius = CornerRadius::same(6);
    let shadow_alpha = if visuals.dark_mode { 115 } else { 20 };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    visuals.extreme_bg_color = p.surface;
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
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(10.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.window_margin = Margin::same(18);
    style.spacing.menu_margin = Margin::same(6);
    for (text_style, size) in [
        (TextStyle::Small, 12.0),
        (TextStyle::Body, 14.0),
        (TextStyle::Button, 14.0),
        (TextStyle::Heading, 20.0),
    ] {
        style
            .text_styles
            .insert(text_style, FontId::proportional(size));
    }
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(13.0));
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
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color));
        });
}

pub fn card(ui: &egui::Ui) -> egui::Frame {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
}

pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).heading().strong());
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

/// A square, frameless icon button whose tooltip doubles as its accessible name.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(icon).size(16.0))
            .frame_when_inactive(false)
            .min_size(vec2(28.0, 28.0)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response.on_hover_text(label).on_disabled_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;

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
