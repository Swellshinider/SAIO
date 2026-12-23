//! Visual design system: calm Antigravity-inspired charcoal & alabaster layered surfaces in Dark
//! and Light (following the OS or an explicit choice), quiet hairline borders, neutral pill
//! selections, soft cobalt accent, semantic status tokens and shared layout helpers built on
//! GPUI + `gpui-component`.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeConfig, ThemeConfigColors, ThemeMode};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::project::ThemePreference;

/// Lucide SVG icons mapped to SAIO's concepts (supplied by `gpui-kit-assets`).
pub mod icon {
    use gpui_kit::component::IconName;

    pub const ARROW_UP: IconName = IconName::ArrowUp;
    pub const ARROW_DOWN: IconName = IconName::ArrowDown;
    pub const ARROW_LEFT: IconName = IconName::ArrowLeft;
    pub const PLUS: IconName = IconName::Plus;
    pub const MINUS: IconName = IconName::Minus;
    pub const UNDO: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Undo2;
    pub const REDO: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Redo2;
    pub const TRASH: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Trash;
    pub const ARCHIVE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Archive;
    pub const CLOSE: IconName = IconName::Close;
    pub const COPY: IconName = IconName::Copy;
    pub const CHECK: IconName = IconName::Check;
    pub const CHECK_CIRCLE: IconName = IconName::CircleCheck;
    pub const WARNING: IconName = IconName::TriangleAlert;
    pub const ERROR: IconName = IconName::CircleX;
    pub const INFO: IconName = IconName::Info;
    pub const GLOBE: IconName = IconName::Globe;
    pub const PLAY: IconName = IconName::Play;
    pub const ROBOT: IconName = IconName::Bot;
    pub const WORKFLOW: IconName = IconName::Network;
    pub const PROVIDER: IconName = IconName::Cpu;
    pub const POLICY: IconName = IconName::Settings2;
    pub const MEMORY: IconName = IconName::BookOpen;
    pub const FOLDER: IconName = IconName::Folder;
    pub const FOLDER_OPEN: IconName = IconName::FolderOpen;
    pub const FILE: IconName = IconName::File;
    pub const SIDEBAR_CLOSE: IconName = IconName::PanelLeftClose;
    pub const SIDEBAR_OPEN: IconName = IconName::PanelLeftOpen;
    pub const INSPECTOR_CLOSE: IconName = IconName::PanelRightClose;
    pub const INSPECTOR_OPEN: IconName = IconName::PanelRightOpen;
    pub const INBOX: IconName = IconName::Inbox;
    pub const SETTINGS: IconName = IconName::Settings;
    pub const SEARCH: IconName = IconName::Search;
    pub const SUN: IconName = IconName::Sun;
    pub const MOON: IconName = IconName::Moon;
    pub const PALETTE: IconName = IconName::Palette;
    pub const CHEVRON_DOWN: IconName = IconName::ChevronDown;
    pub const CHEVRON_RIGHT: IconName = IconName::ChevronRight;
    pub const REFRESH: IconName = IconName::RefreshCw;
    pub const FIT: IconName = IconName::Maximize;
    pub const BELL: IconName = IconName::Bell;
    pub const MORE: IconName = IconName::Ellipsis;
    pub const SKILLS: IconName = IconName::File;
    pub const ROLES: IconName = IconName::User;
    pub const KEY: IconName = IconName::Globe;
    pub const GIT_BRANCH: gpui_kit::assets::IconName = gpui_kit::assets::IconName::GitBranch;
    pub const GIT_MERGE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::GitMerge;
    pub const GIT_PR: gpui_kit::assets::IconName = gpui_kit::assets::IconName::GitPullRequest;
    pub const TERMINAL: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Terminal;
    pub const SPLIT: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Split;
    pub const REPEAT: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Repeat;
    pub const MERGE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Merge;
    pub const SHIELD_CHECK: gpui_kit::assets::IconName = gpui_kit::assets::IconName::ShieldCheck;
    pub const FILE_TEXT: gpui_kit::assets::IconName = gpui_kit::assets::IconName::FileText;
    pub const WEBHOOK: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Webhook;
    pub const SHUFFLE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Shuffle;
    pub const LAYOUT_GRID: gpui_kit::assets::IconName = gpui_kit::assets::IconName::LayoutGrid;
    pub const FLASK: gpui_kit::assets::IconName = gpui_kit::assets::IconName::FlaskConical;
    pub const LIST_TREE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::ListTree;
    pub const EYE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Eye;
    pub const COMPASS: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Compass;
    pub const SPARKLES: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Sparkles;
    pub const WRENCH: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Wrench;
    pub const ROUTE: gpui_kit::assets::IconName = gpui_kit::assets::IconName::Route;
}

/// The icons the app embeds. The default bundle lacks the bin and archive ones, and a missing
/// icon draws as blank space.
pub use gpui_kit::assets::AllAssets as Assets;

/// The font size at 100% zoom. The root sets the window rem to the theme font size.
const BASE_FONT: f32 = 14.0;

/// A logical length that follows the interface zoom. UI files import it over `gpui_kit::px`,
/// which stays for device-independent values that must not scale.
pub fn px(value: f32) -> Rems {
    rems(value / BASE_FONT)
}

/// The zoom factor, for code that needs `Pixels`.
pub fn scale(cx: &App) -> f32 {
    f32::from(cx.theme().font_size) / BASE_FONT
}

/// A logical length in window pixels, where `Pixels` are required.
pub fn pixels(value: f32, cx: &App) -> Pixels {
    gpui_kit::px(value * scale(cx))
}

/// The window width in logical units, to compare with layout breakpoints.
pub fn viewport_width(window: &Window, cx: &App) -> f32 {
    f32::from(window.viewport_size().width) / scale(cx)
}

struct Zoom(u32);

impl Global for Zoom {}

/// Scales the whole interface to `percent`.
pub fn set_zoom(percent: u32, cx: &mut App) {
    cx.set_global(Zoom(percent));
    apply_sizes(cx);
    cx.refresh_windows();
}

/// Sizes of the active theme at the current zoom. A theme change resets them.
fn apply_sizes(cx: &mut App) {
    let zoom = cx.try_global::<Zoom>().map_or(100, |zoom| zoom.0) as f32 / 100.0;
    Theme::update(cx, |theme| {
        theme.font_size = gpui_kit::px(BASE_FONT * zoom);
        theme.mono_font_size = gpui_kit::px(12.5 * zoom);
        theme.radius = gpui_kit::px(WIDGET_RADIUS * zoom);
        theme.radius_lg = gpui_kit::px(CARD_RADIUS * zoom);
    });
    Theme::sync_base(cx);
}

/// Corner radii and layout constants, in logical pixels (4px rhythm).
pub const WIDGET_RADIUS: f32 = 8.0;
pub const CARD_RADIUS: f32 = 12.0;
pub const MODAL_RADIUS: f32 = 14.0;
pub const COMPOSER_RADIUS: f32 = 16.0;

/// Longest line of running prose so subtitles and hints stay readable on wide monitors.
pub const TEXT_WIDTH: f32 = 720.0;
/// Centered reading width for the Antigravity-style agent conversation stream and composer.
pub const STREAM_MAX_WIDTH: f32 = 780.0;
/// Space between page sections.
pub const SECTION_GAP: f32 = 16.0;

/// Semantic status tone used across badges, banners, dots and tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Danger,
    Info,
    Neutral,
}

/// Resolved foreground, soft background and border color for a [`Tone`].
#[derive(Clone, Copy, Debug)]
pub struct ToneColors {
    pub fg: Hsla,
    pub bg: Hsla,
    pub border: Hsla,
}

/// Elevated surfaces and borders tuned for crisp Dark & Light contrast.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePalette {
    pub canvas: Hsla,
    pub surface: Hsla,
    pub elevated: Hsla,
    pub hover: Hsla,
    pub active_row: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_text: Hsla,
    pub sidebar: Hsla,
    #[expect(dead_code)]
    pub running: Hsla,
}

fn hex_color(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn hex_alpha(hex: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(hex).into();
    color.a = alpha;
    color
}

pub fn surfaces(cx: &App) -> SurfacePalette {
    if cx.theme().is_dark() {
        SurfacePalette {
            canvas: hex_color(0x121315),
            surface: hex_color(0x1B1C20),
            elevated: hex_color(0x22242A),
            hover: hex_color(0x26282F),
            active_row: hex_alpha(0xFFFFFF, 0.075),
            border: hex_alpha(0xFFFFFF, 0.065),
            border_strong: hex_alpha(0xFFFFFF, 0.13),
            text: hex_color(0xECEEEF),
            secondary: hex_color(0xA6AAB4),
            muted: hex_color(0x747985),
            accent: hex_color(0x6D9BFF),
            accent_soft: hex_alpha(0x6D9BFF, 0.12),
            accent_text: hex_color(0x0B1120),
            sidebar: hex_color(0x17181B),
            running: hex_color(0x6D9BFF),
        }
    } else {
        SurfacePalette {
            canvas: hex_color(0xFFFFFF),
            surface: hex_color(0xFFFFFF),
            elevated: hex_color(0xF2F3F6),
            hover: hex_color(0xEBECEF),
            active_row: hex_alpha(0x14151A, 0.065),
            border: hex_alpha(0x14151A, 0.08),
            border_strong: hex_alpha(0x14151A, 0.16),
            text: hex_color(0x16181D),
            secondary: hex_color(0x4E5360),
            muted: hex_color(0x777D8C),
            accent: hex_color(0x2E5BE5),
            accent_soft: hex_alpha(0x2E5BE5, 0.09),
            accent_text: hex_color(0xFFFFFF),
            sidebar: hex_color(0xF5F6F8),
            running: hex_color(0x2E5BE5),
        }
    }
}

pub fn tone_colors(tone: Tone, cx: &App) -> ToneColors {
    if cx.theme().is_dark() {
        match tone {
            Tone::Success => ToneColors {
                fg: hex_color(0x34D399),
                bg: hex_alpha(0x10B981, 0.14),
                border: hex_alpha(0x34D399, 0.30),
            },
            Tone::Warning => ToneColors {
                fg: hex_color(0xF5B041),
                bg: hex_alpha(0xF59E0B, 0.14),
                border: hex_alpha(0xF5B041, 0.32),
            },
            Tone::Danger => ToneColors {
                fg: hex_color(0xF87171),
                bg: hex_alpha(0xEF4444, 0.14),
                border: hex_alpha(0xF87171, 0.32),
            },
            Tone::Info => ToneColors {
                fg: hex_color(0x60A5FA),
                bg: hex_alpha(0x3B82F6, 0.15),
                border: hex_alpha(0x60A5FA, 0.32),
            },
            Tone::Neutral => ToneColors {
                fg: hex_color(0xA1A4AE),
                bg: hex_alpha(0xFFFFFF, 0.06),
                border: hex_alpha(0xFFFFFF, 0.10),
            },
        }
    } else {
        match tone {
            Tone::Success => ToneColors {
                fg: hex_color(0x157347),
                bg: hex_color(0xE8F7EF),
                border: hex_alpha(0x157347, 0.25),
            },
            Tone::Warning => ToneColors {
                fg: hex_color(0x9A5B00),
                bg: hex_color(0xFEF4E0),
                border: hex_alpha(0x9A5B00, 0.28),
            },
            Tone::Danger => ToneColors {
                fg: hex_color(0xC02A24),
                bg: hex_color(0xFCECEC),
                border: hex_alpha(0xC02A24, 0.28),
            },
            Tone::Info => ToneColors {
                fg: hex_color(0x1D5FB8),
                bg: hex_color(0xEAF2FD),
                border: hex_alpha(0x1D5FB8, 0.26),
            },
            Tone::Neutral => ToneColors {
                fg: hex_color(0x525663),
                bg: hex_color(0xECEEF3),
                border: hex_alpha(0x14151A, 0.10),
            },
        }
    }
}

fn c(value: &'static str) -> Option<SharedString> {
    Some(SharedString::from(value))
}

fn dark_theme_config() -> ThemeConfig {
    let mut colors = ThemeConfigColors::default();
    colors.background = c("#121315");
    colors.foreground = c("#ECEEEF");
    colors.border = c("#25272E");
    colors.input = c("#434753");
    colors.ring = c("#6D9BFF");
    colors.caret = c("#6D9BFF");
    colors.selection = c("#6D9BFF38");
    colors.primary = c("#6D9BFF");
    colors.primary_hover = c("#82AAFF");
    colors.primary_active = c("#5786EC");
    colors.primary_foreground = c("#0B1120");
    colors.secondary = c("#22242A");
    colors.secondary_hover = c("#2A2C34");
    colors.secondary_active = c("#323540");
    colors.secondary_foreground = c("#ECEEEF");
    colors.accent = c("#26282F");
    colors.accent_foreground = c("#ECEEEF");
    colors.muted = c("#1B1C20");
    colors.muted_foreground = c("#8B909C");
    colors.popover = c("#1C1D22");
    colors.popover_foreground = c("#ECEEEF");
    colors.group_box = c("#1B1C20");
    colors.group_box_foreground = c("#ECEEEF");
    colors.group_box_title_foreground = c("#ECEEEF");
    colors.sidebar = c("#17181B");
    colors.sidebar_foreground = c("#D5D8E0");
    colors.sidebar_border = c("#23252C");
    colors.sidebar_accent = c("#24262D");
    colors.sidebar_accent_foreground = c("#ECEEEF");
    colors.sidebar_primary = c("#6D9BFF");
    colors.sidebar_primary_foreground = c("#0B1120");
    colors.title_bar = c("#17181B");
    colors.title_bar_border = c("#23252C");
    colors.status_bar = c("#17181B");
    colors.status_bar_border = c("#23252C");
    colors.list = c("#1B1C20");
    colors.list_even = c("#1E2025");
    colors.list_head = c("#1E2025");
    colors.list_hover = c("#26282F");
    colors.list_active = c("#FFFFFF13");
    colors.list_active_border = c("#6D9BFF");
    colors.list_highlight_foreground = c("#8BB0FF");
    colors.table = c("#1B1C20");
    colors.table_even = c("#1E2025");
    colors.table_head = c("#1E2025");
    colors.table_head_foreground = c("#989CA8");
    colors.table_hover = c("#26282F");
    colors.table_active = c("#6D9BFF20");
    colors.table_active_border = c("#6D9BFF");
    colors.table_row_border = c("#24262D");
    colors.tab_bar = c("#17181B");
    colors.tab_bar_segmented = c("#1E2025");
    colors.tab = c("#17181B");
    colors.tab_foreground = c("#989CA8");
    colors.tab_active = c("#26282F");
    colors.tab_active_foreground = c("#ECEEEF");
    colors.button = c("#22242A");
    colors.button_hover = c("#2B2D35");
    colors.button_active = c("#323540");
    colors.button_foreground = c("#ECEEEF");
    colors.button_primary = c("#6D9BFF");
    colors.button_primary_hover = c("#82AAFF");
    colors.button_primary_active = c("#5786EC");
    colors.button_primary_foreground = c("#0B1120");
    colors.button_secondary = c("#22242A");
    colors.button_secondary_hover = c("#2B2D35");
    colors.button_secondary_active = c("#323540");
    colors.button_secondary_foreground = c("#ECEEEF");
    colors.button_danger = c("#E5484D");
    colors.button_danger_hover = c("#F15C61");
    colors.button_danger_active = c("#CE383D");
    colors.button_danger_foreground = c("#FFFFFF");
    colors.danger = c("#F87171");
    colors.danger_hover = c("#FCA5A5");
    colors.danger_active = c("#EF4444");
    colors.danger_foreground = c("#FFFFFF");
    colors.success = c("#34D399");
    colors.success_hover = c("#6EE7B7");
    colors.success_active = c("#10B981");
    colors.success_foreground = c("#062016");
    colors.warning = c("#F5B041");
    colors.warning_hover = c("#F8C46B");
    colors.warning_active = c("#D99426");
    colors.warning_foreground = c("#1F1404");
    colors.info = c("#60A5FA");
    colors.info_hover = c("#93C5FD");
    colors.info_active = c("#3B82F6");
    colors.info_foreground = c("#071529");
    colors.switch = c("#30333D");
    colors.switch_thumb = c("#ECEEEF");
    colors.progress_bar = c("#6D9BFF");
    colors.drag_border = c("#6D9BFF");
    colors.drop_target = c("#6D9BFF20");
    colors.link = c("#8BB0FF");
    colors.link_hover = c("#A8C4FF");
    colors.link_active = c("#6D9BFF");
    colors.scrollbar = c("#12131500");
    colors.scrollbar_thumb = c("#FFFFFF1F");
    colors.scrollbar_thumb_hover = c("#FFFFFF38");
    colors.overlay = c("#00000080");
    colors.window_border = c("#25272E");

    let mut cfg = ThemeConfig::default();
    cfg.name = SharedString::from("SAIO Dark");
    cfg.mode = ThemeMode::Dark;
    cfg.font_size = Some(14.0);
    cfg.mono_font_size = Some(12.5);
    cfg.radius = Some(WIDGET_RADIUS as usize);
    cfg.radius_lg = Some(CARD_RADIUS as usize);
    cfg.shadow = Some(true);
    cfg.colors = colors;
    cfg
}

fn light_theme_config() -> ThemeConfig {
    let mut colors = ThemeConfigColors::default();
    colors.background = c("#FFFFFF");
    colors.foreground = c("#16181D");
    colors.border = c("#E6E8EE");
    colors.input = c("#C3C8D3");
    colors.ring = c("#2E5BE5");
    colors.caret = c("#2E5BE5");
    colors.selection = c("#2E5BE526");
    colors.primary = c("#2E5BE5");
    colors.primary_hover = c("#234DD0");
    colors.primary_active = c("#1B41B8");
    colors.primary_foreground = c("#FFFFFF");
    colors.secondary = c("#F2F3F6");
    colors.secondary_hover = c("#E8EAEF");
    colors.secondary_active = c("#DFE2E9");
    colors.secondary_foreground = c("#16181D");
    colors.accent = c("#ECEEF4");
    colors.accent_foreground = c("#16181D");
    colors.muted = c("#F3F4F7");
    colors.muted_foreground = c("#696F7E");
    colors.popover = c("#FFFFFF");
    colors.popover_foreground = c("#16181D");
    colors.group_box = c("#FFFFFF");
    colors.group_box_foreground = c("#16181D");
    colors.group_box_title_foreground = c("#16181D");
    colors.sidebar = c("#F5F6F8");
    colors.sidebar_foreground = c("#262933");
    colors.sidebar_border = c("#E6E8EE");
    colors.sidebar_accent = c("#EAECEF");
    colors.sidebar_accent_foreground = c("#16181D");
    colors.sidebar_primary = c("#2E5BE5");
    colors.sidebar_primary_foreground = c("#FFFFFF");
    colors.title_bar = c("#F5F6F8");
    colors.title_bar_border = c("#E6E8EE");
    colors.status_bar = c("#F5F6F8");
    colors.status_bar_border = c("#E6E8EE");
    colors.list = c("#FFFFFF");
    colors.list_even = c("#FAFBFD");
    colors.list_head = c("#F5F6F8");
    colors.list_hover = c("#F1F3F6");
    colors.list_active = c("#14151A10");
    colors.list_active_border = c("#2E5BE5");
    colors.list_highlight_foreground = c("#234DD0");
    colors.table = c("#FFFFFF");
    colors.table_even = c("#FAFBFD");
    colors.table_head = c("#F5F6F8");
    colors.table_head_foreground = c("#565B69");
    colors.table_hover = c("#F1F3F6");
    colors.table_active = c("#2E5BE516");
    colors.table_active_border = c("#2E5BE5");
    colors.table_row_border = c("#ECEEF3");
    colors.tab_bar = c("#F5F6F8");
    colors.tab_bar_segmented = c("#ECEEF2");
    colors.tab = c("#F5F6F8");
    colors.tab_foreground = c("#565B69");
    colors.tab_active = c("#FFFFFF");
    colors.tab_active_foreground = c("#16181D");
    colors.button = c("#FFFFFF");
    colors.button_hover = c("#F2F3F6");
    colors.button_active = c("#E7E9EF");
    colors.button_foreground = c("#16181D");
    colors.button_primary = c("#2E5BE5");
    colors.button_primary_hover = c("#234DD0");
    colors.button_primary_active = c("#1B41B8");
    colors.button_primary_foreground = c("#FFFFFF");
    colors.button_secondary = c("#F2F3F6");
    colors.button_secondary_hover = c("#E7E9EF");
    colors.button_secondary_active = c("#DCE0E9");
    colors.button_secondary_foreground = c("#16181D");
    colors.button_danger = c("#C92A2A");
    colors.button_danger_hover = c("#B02121");
    colors.button_danger_active = c("#981B1B");
    colors.button_danger_foreground = c("#FFFFFF");
    colors.danger = c("#C02A24");
    colors.danger_hover = c("#A5221D");
    colors.danger_active = c("#8B1C18");
    colors.danger_foreground = c("#FFFFFF");
    colors.success = c("#157347");
    colors.success_hover = c("#115E3A");
    colors.success_active = c("#0D4A2E");
    colors.success_foreground = c("#FFFFFF");
    colors.warning = c("#9A5B00");
    colors.warning_hover = c("#804B00");
    colors.warning_active = c("#663C00");
    colors.warning_foreground = c("#FFFFFF");
    colors.info = c("#1D5FB8");
    colors.info_hover = c("#174D96");
    colors.info_active = c("#123D78");
    colors.info_foreground = c("#FFFFFF");
    colors.switch = c("#CBCFD9");
    colors.switch_thumb = c("#FFFFFF");
    colors.progress_bar = c("#2E5BE5");
    colors.drag_border = c("#2E5BE5");
    colors.drop_target = c("#2E5BE516");
    colors.link = c("#2E5BE5");
    colors.link_hover = c("#234DD0");
    colors.link_active = c("#1B41B8");
    colors.scrollbar = c("#FFFFFF00");
    colors.scrollbar_thumb = c("#14151A1F");
    colors.scrollbar_thumb_hover = c("#14151A38");
    colors.overlay = c("#0B0D144A");
    colors.window_border = c("#DFE2EA");

    let mut cfg = ThemeConfig::default();
    cfg.name = SharedString::from("SAIO Light");
    cfg.mode = ThemeMode::Light;
    cfg.font_size = Some(14.0);
    cfg.mono_font_size = Some(12.5);
    cfg.radius = Some(WIDGET_RADIUS as usize);
    cfg.radius_lg = Some(CARD_RADIUS as usize);
    cfg.shadow = Some(true);
    cfg.colors = colors;
    cfg
}

/// Installs SAIO's custom light and dark theme configs and applies `preference`.
pub fn install(preference: ThemePreference, cx: &mut App) {
    let dark = Rc::new(dark_theme_config());
    let light = Rc::new(light_theme_config());
    Theme::update(cx, |theme| {
        theme.dark_theme = dark;
        theme.light_theme = light;
    });
    apply(preference, None, cx);
}

/// Switches the active GPUI Component theme to match `preference`.
pub fn apply(preference: ThemePreference, window: Option<&mut Window>, cx: &mut App) {
    match preference {
        ThemePreference::System => Theme::sync_system_appearance(window, cx),
        ThemePreference::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemePreference::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
    apply_sizes(cx);
}

// ---- Shared Building Blocks ------------------------------------------------

/// An 8px semantic status dot.
pub fn status_dot(tone: Tone, cx: &App) -> Div {
    let fg = tone_colors(tone, cx).fg;
    div().size(px(8.0)).rounded_full().bg(fg).flex_shrink_0()
}

/// A compact status pill: semantic dot + crisp label.
pub fn badge(tone: Tone, text: impl Into<SharedString>, cx: &App) -> Div {
    let colors = tone_colors(tone, cx);
    h_flex()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(3.0))
        .rounded_full()
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(colors.fg)
                .flex_shrink_0(),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.fg)
                .child(text.into()),
        )
}

/// Calm, distinct categorical colors for stacked token breakdown bars in Dark and Light modes.
pub fn segment_color(index: usize, cx: &App) -> Hsla {
    const DARK: [u32; 6] = [
        0x6D9BFF, // cobalt
        0x34D399, // emerald
        0xF5B041, // amber
        0xA78BFA, // soft violet
        0x38BDF8, // sky
        0xFB7185, // rose
    ];
    const LIGHT: [u32; 6] = [
        0x2E5BE5, // cobalt
        0x157347, // emerald
        0xC27803, // amber
        0x6D4AFF, // violet
        0x0284C7, // sky
        0xD6336C, // rose
    ];
    let palette = if cx.theme().is_dark() { &DARK } else { &LIGHT };
    hex_color(palette[index % palette.len()])
}

/// Stacked horizontal token bar where each `(fraction_0_to_1, color)` slice renders proportionally.
pub fn token_bar(segments: &[(f32, Hsla)], height: f32, overflow: bool, cx: &App) -> Div {
    let s = theme_surfaces_local(cx);
    let danger = tone_colors(Tone::Danger, cx);
    let mut track = h_flex()
        .w_full()
        .h(px(height))
        .rounded_full()
        .overflow_hidden()
        .bg(s.elevated)
        .border_1()
        .border_color(if overflow { danger.border } else { s.border });
    for &(frac, color) in segments {
        let clamped = frac.clamp(0.0, 1.0);
        if clamped <= 0.001 {
            continue;
        }
        track = track.child(div().h_full().w(relative(clamped)).bg(color));
    }
    track
}

fn theme_surfaces_local(cx: &App) -> SurfacePalette {
    surfaces(cx)
}

/// An inline tonal callout for validation issues, warnings and status hints.
pub fn notice(tone: Tone, text: impl Into<SharedString>, cx: &App) -> Div {
    let colors = tone_colors(tone, cx);
    let icon = match tone {
        Tone::Success => icon::CHECK_CIRCLE,
        Tone::Warning => icon::WARNING,
        Tone::Danger => icon::ERROR,
        Tone::Info | Tone::Neutral => icon::INFO,
    };
    h_flex()
        .w_full()
        .items_start()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(8.0))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .child(
            Icon::new(icon)
                .small()
                .text_color(colors.fg)
                .mt(px(2.0))
                .flex_shrink_0(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(colors.fg)
                .child(text.into()),
        )
}

/// Base elevated card surface with quiet hairline border.
pub fn card(cx: &App) -> Div {
    let s = surfaces(cx);
    v_flex()
        .rounded(px(CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .p(px(20.0))
}

/// Antigravity-style elevated composer shell (used in Home launcher and Runs reply dock).
pub fn composer_card(cx: &App) -> Div {
    let s = surfaces(cx);
    v_flex()
        .w_full()
        .rounded(px(COMPOSER_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border_strong)
        .shadow_sm()
}

/// A titled section card across the width of its parent with an optional muted hint.
pub fn section(
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    body: impl IntoElement,
    cx: &App,
) -> Div {
    let s = surfaces(cx);
    let title: SharedString = title.into();
    let has_header = !title.is_empty() || hint.is_some();
    card(cx)
        .w_full()
        .gap(px(12.0))
        .when(has_header, |this| {
            this.child(
                v_flex()
                    .gap(px(4.0))
                    .when(!title.is_empty(), |col| {
                        col.child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(title),
                        )
                    })
                    .when_some(hint, |col, hint| {
                        col.child(
                            div()
                                .max_w(px(TEXT_WIDTH))
                                .text_xs()
                                .text_color(s.muted)
                                .child(hint),
                        )
                    }),
            )
        })
        .child(body)
}

/// A standard scrolling page with a crisp title/subtitle/actions header and vertical spacing.
pub fn page(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    actions: Option<AnyElement>,
    body: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let s = surfaces(cx);
    let title: SharedString = title.into();
    let has_header = !title.is_empty() || subtitle.is_some() || actions.is_some();
    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .px(px(32.0))
        .py(px(24.0))
        .gap(px(SECTION_GAP))
        .when(has_header, |page| {
            page.child(
                h_flex()
                    .w_full()
                    .items_start()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.0))
                            .when(!title.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(px(20.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(title),
                                )
                            })
                            .when_some(subtitle, |col, sub| {
                                col.child(
                                    div()
                                        .max_w(px(TEXT_WIDTH))
                                        .text_sm()
                                        .text_color(s.muted)
                                        .child(sub),
                                )
                            }),
                    )
                    .when_some(actions, |row, actions| {
                        row.child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .flex_shrink_0()
                                .child(actions),
                        )
                    }),
            )
        })
        .child(body)
        .child(div().h(px(12.0)))
        .into_any_element()
}

/// A small semibold subheading inside a card or drawer.
pub fn subheading(text: impl Into<SharedString>, cx: &App) -> Div {
    let s = surfaces(cx);
    div()
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(s.text)
        .child(text.into())
}

/// Centered empty-state block with icon well, title, description and optional CTA.
pub fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cta: Option<AnyElement>,
    cx: &App,
) -> Div {
    let s = surfaces(cx);
    v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .py(px(48.0))
        .px(px(24.0))
        .child(
            v_flex()
                .max_w(px(420.0))
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .size(px(44.0))
                        .rounded(px(12.0))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(icon).size(px(22.0)).text_color(s.muted)),
                )
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .text_center()
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(s.muted)
                        .text_center()
                        .child(body.into()),
                )
                .when_some(cta, |col, button| {
                    col.child(div().pt(px(6.0)).child(button))
                }),
        )
}

/// Label and value pairs in an aligned two-column layout.
pub fn kv_grid(rows: &[(&str, String)], cx: &App) -> Div {
    let s = surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(8.0))
        .children(rows.iter().map(|(key, value)| {
            h_flex()
                .w_full()
                .items_start()
                .gap(px(16.0))
                .child(
                    div()
                        .w(px(150.0))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(s.muted)
                        .child((*key).to_owned()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(s.text)
                        .child(value.clone()),
                )
        }))
}

/// A compact neutral tag pill.
pub fn chip(text: impl Into<SharedString>, cx: &App) -> Div {
    let s = surfaces(cx);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .text_xs()
        .text_color(s.secondary)
        .child(text.into())
}

/// A monospace pill for branch names, paths, SHAs, step IDs and versions.
pub fn mono_chip(text: impl Into<SharedString>, cx: &App) -> Div {
    let s = surfaces(cx);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(12.0))
        .text_color(s.secondary)
        .child(text.into())
}

/// Quiet monospace text for shortcuts and counts beside a label, with no box.
pub fn mono_hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(11.0))
        .text_color(surfaces(cx).muted)
        .child(text.into())
}

/// A compact semantic tag pill without a dot.
pub fn tone_chip(tone: Tone, text: impl Into<SharedString>, cx: &App) -> Div {
    let colors = tone_colors(tone, cx);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors.fg)
        .child(text.into())
}

/// Save and Revert buttons with an unsaved warning pill.
pub fn save_bar(
    id_prefix: &'static str,
    dirty: bool,
    can_save: bool,
    labels: (&str, &str, &str),
    on_save: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_revert: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let (save, revert, unsaved) = labels;
    h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new((id_prefix, 1usize))
                .secondary()
                .small()
                .label(revert.to_owned())
                .disabled(!dirty)
                .on_click(on_revert),
        )
        .child(
            Button::new((id_prefix, 0usize))
                .primary()
                .small()
                .label(save.to_owned())
                .disabled(!can_save)
                .on_click(on_save),
        )
        .when(dirty, |row| {
            row.child(badge(Tone::Warning, unsaved.to_owned(), cx))
        })
}

/// How many cards of at least `min_card` width, `gap` apart, fit in `width`. Never below one.
pub fn grid_columns(width: f32, min_card: f32, gap: f32) -> usize {
    (((width + gap) / (min_card + gap)).floor() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn control_outlines_differ_from_the_card_under_them() {
        for config in [dark_theme_config(), light_theme_config()] {
            assert_ne!(config.colors.input, config.colors.group_box);
            assert_ne!(config.colors.input, config.colors.popover);
        }
    }

    #[test]
    fn embedded_assets_serve_the_bin_and_archive_icons() {
        for name in [icon::TRASH, icon::ARCHIVE] {
            assert!(Assets.load(&name.path()).unwrap().is_some());
        }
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

    #[gpui_kit::test]
    fn theme_install_and_switch_updates_dark_and_light_modes(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(ThemePreference::Dark, cx);
            assert!(cx.theme().is_dark());
            assert_eq!(cx.theme().theme_name().as_ref(), "SAIO Dark");

            apply(ThemePreference::Light, None, cx);
            assert!(!cx.theme().is_dark());
            assert_eq!(cx.theme().theme_name().as_ref(), "SAIO Light");

            apply(ThemePreference::System, None, cx);
        });
    }
}
