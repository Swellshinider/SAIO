//! Safe, zero-dependency Markdown parser and GPUI renderer for untrusted agent text.
//!
//! Input reaching this module has already been redacted and stripped of ANSI/bidi controls.
//! By construction, this renderer enforces SAIO's fail-closed untrusted-text rules:
//! - Raw HTML is never parsed or interpreted; it renders as literal text.
//! - Images (`![alt](url)`) never load local files or remote URLs; they render as inert text.
//! - Links (`[label](url)`) are never clickable and never call `open_url`; they render as
//!   `label (url)` so destinations cannot be hidden or spoofed.
//! - Input size, block count, nesting depth, and table dimensions are strictly bounded.
//! - Unclosed fenced code blocks render cleanly while an agent response is streaming.

use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::SaioApp;
use crate::i18n::Locale;
use crate::theme::{self, SurfacePalette, Tone};

mod blocks;
mod inline;
mod render;
#[cfg(test)]
mod tests;

pub use blocks::parse;
#[cfg(test)]
use inline::parse_inlines;
use inline::parse_inlines_bounded;
#[cfg(test)]
use render::flatten_inlines;
pub use render::render;

/// Hard byte ceiling for structured Markdown parsing. Any tail beyond this falls back to plain text.
pub const MAX_MARKDOWN_BYTES: usize = 64 * 1024;
/// Maximum top-level blocks per message before remaining content collapses to plain text.
pub const MAX_BLOCKS: usize = 256;
const MAX_QUOTE_DEPTH: usize = 4;
const MAX_LIST_DEPTH: usize = 4;
const MAX_TABLE_COLS: usize = 12;
const MAX_TABLE_ROWS: usize = 64;
const MAX_INLINE_DEPTH: usize = 6;
const MAX_INLINE_SCAN_BYTES: usize = 128 * 1024;
const MAX_LANG_CHARS: usize = 32;

// ---- Pure AST --------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    Code {
        lang: String,
        code: String,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: usize,
        items: Vec<ListItem>,
    },
    Table {
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Rule,
    /// Unparsed plain-text fallback when a parser bound is reached.
    Plain(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub inlines: Vec<Inline>,
    pub children: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strike(Vec<Inline>),
    /// Never clickable; displays `label` with a muted `(url)` suffix when distinct.
    InertLink {
        label: String,
        url: String,
    },
    /// Never loaded; displays `[alt]` with a muted `(url)` suffix.
    InertImage {
        alt: String,
        url: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanStyle {
    Bold,
    Italic,
    BoldItalic,
    Code,
    Strike,
    Muted,
}
