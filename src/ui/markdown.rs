//! Safe, zero-dependency Markdown parser and GPUI renderer for untrusted agent text (ADR-0019).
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

// ---- Parser (pure) ---------------------------------------------------------

/// Parses sanitized untrusted Markdown into bounded structured blocks.
pub fn parse(input: &str) -> Vec<Block> {
    if input.is_empty() {
        return Vec::new();
    }
    let (head, tail) = split_at_byte_limit(input, MAX_MARKDOWN_BYTES);
    let lines: Vec<&str> = head.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut inline_budget = MAX_INLINE_SCAN_BYTES;
    let mut blocks = parse_blocks(&lines, 0, MAX_BLOCKS, &mut inline_budget);
    if !tail.is_empty() {
        blocks.push(Block::Plain(tail.to_owned()));
    }
    blocks
}

fn split_at_byte_limit(text: &str, max_bytes: usize) -> (&str, &str) {
    if text.len() <= max_bytes {
        return (text, "");
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], &text[end..])
}

fn parse_blocks(
    lines: &[&str],
    quote_depth: usize,
    max_blocks: usize,
    budget: &mut usize,
) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        if out.len() >= max_blocks {
            let rest = lines[i..].join("\n");
            if !rest.trim().is_empty() {
                out.push(Block::Plain(rest));
            }
            break;
        }
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }

        // 1. Fenced code block (``` or ~~~), including unclosed streaming fences.
        if let Some((fence_char, fence_len, lang)) = parse_fence_open(line) {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if is_fence_close(lines[i], fence_char, fence_len) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            out.push(Block::Code {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // 2. Horizontal rule (---, ***, ___).
        if is_horizontal_rule(line) {
            out.push(Block::Rule);
            i += 1;
            continue;
        }

        // 3. ATX heading (#..######).
        if let Some((level, content)) = parse_heading(line) {
            out.push(Block::Heading {
                level,
                inlines: parse_inlines_bounded(content, 0, budget),
            });
            i += 1;
            continue;
        }

        // 4. Blockquote (> ...).
        if strip_blockquote_prefix(line).is_some() {
            let mut quoted = Vec::new();
            while i < lines.len() {
                if let Some(inner) = strip_blockquote_prefix(lines[i]) {
                    quoted.push(inner);
                    i += 1;
                } else {
                    break;
                }
            }
            if quote_depth < MAX_QUOTE_DEPTH {
                let inner_blocks = parse_blocks(
                    &quoted,
                    quote_depth + 1,
                    max_blocks.saturating_sub(out.len()).max(1),
                    budget,
                );
                out.push(Block::Quote(inner_blocks));
            } else {
                out.push(Block::Paragraph(parse_inlines_bounded(
                    &quoted.join("\n"),
                    0,
                    budget,
                )));
            }
            continue;
        }

        // 5. GFM table (header row + separator row).
        if i + 1 < lines.len()
            && line.contains('|')
            && let Some(col_count) = parse_table_separator(lines[i + 1])
        {
            let cols = col_count.min(MAX_TABLE_COLS);
            let header_cells = split_table_row(line, cols);
            let headers = header_cells
                .into_iter()
                .map(|cell| parse_inlines_bounded(&cell, 0, budget))
                .collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len()
                && rows.len() < MAX_TABLE_ROWS
                && !lines[i].trim().is_empty()
                && lines[i].contains('|')
                && parse_fence_open(lines[i]).is_none()
            {
                let cells = split_table_row(lines[i], cols)
                    .into_iter()
                    .map(|cell| parse_inlines_bounded(&cell, 0, budget))
                    .collect();
                rows.push(cells);
                i += 1;
            }
            out.push(Block::Table { headers, rows });
            continue;
        }

        // 6. List (ordered or unordered, with nesting and task checkboxes).
        if parse_list_marker(line).is_some() {
            let (list_block, consumed) = parse_list(&lines[i..], 0, budget);
            out.push(list_block);
            i += consumed.max(1);
            continue;
        }

        // 7. Paragraph: collect lines until blank line or another block starter.
        let mut para_lines = vec![line];
        i += 1;
        while i < lines.len() {
            let next = lines[i];
            if next.trim().is_empty()
                || parse_fence_open(next).is_some()
                || is_horizontal_rule(next)
                || parse_heading(next).is_some()
                || strip_blockquote_prefix(next).is_some()
                || parse_list_marker(next).is_some()
                || (i + 1 < lines.len()
                    && next.contains('|')
                    && parse_table_separator(lines[i + 1]).is_some())
            {
                break;
            }
            para_lines.push(next);
            i += 1;
        }
        out.push(Block::Paragraph(parse_inlines_bounded(
            &para_lines.join("\n"),
            0,
            budget,
        )));
    }

    out
}

fn leading_spaces(line: &str) -> (usize, &str) {
    let mut spaces = 0;
    let mut byte_idx = 0;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => {
                spaces += 1;
                byte_idx = idx + 1;
            }
            '\t' => {
                spaces += 2;
                byte_idx = idx + 1;
            }
            _ => break,
        }
    }
    (spaces, &line[byte_idx..])
}

fn parse_fence_open(line: &str) -> Option<(char, usize, String)> {
    let (indent, rest) = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let after = rest[count..].trim();
    // Backtick info strings cannot contain backticks (otherwise it's inline code).
    if first == '`' && after.contains('`') {
        return None;
    }
    let lang: String = after
        .split_whitespace()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.' | '#'))
        .take(MAX_LANG_CHARS)
        .collect();
    Some((first, count, lang))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let (indent, rest) = leading_spaces(line);
    if indent > 3 {
        return false;
    }
    let count = rest.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn is_horizontal_rule(line: &str) -> bool {
    let (indent, rest) = leading_spaces(line);
    if indent > 3 {
        return false;
    }
    let trimmed = rest.trim();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch == first {
            count += 1;
        } else if ch != ' ' && ch != '\t' {
            return false;
        }
    }
    count >= 3
}

fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let (indent, rest) = leading_spaces(line);
    if indent > 3 || !rest.starts_with('#') {
        return None;
    }
    let level = rest.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let mut content = after.trim();
    // Strip optional closing ATX hashes preceded by whitespace.
    let without_end_hashes = content.trim_end_matches('#');
    if without_end_hashes.len() < content.len()
        && (without_end_hashes.is_empty() || without_end_hashes.ends_with([' ', '\t']))
    {
        content = without_end_hashes.trim_end();
    }
    Some((level as u8, content))
}

fn strip_blockquote_prefix(line: &str) -> Option<&str> {
    let (indent, rest) = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let after = rest.strip_prefix('>')?;
    Some(after.strip_prefix(' ').unwrap_or(after))
}

fn parse_table_separator(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return None;
    }
    let stripped = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    let cells: Vec<&str> = stripped.split('|').collect();
    if cells.is_empty() {
        return None;
    }
    for cell in &cells {
        let c = cell.trim();
        if c.is_empty() || !c.contains('-') || !c.chars().all(|ch| matches!(ch, '-' | ':')) {
            return None;
        }
    }
    Some(cells.len())
}

fn split_table_row(line: &str, col_count: usize) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::with_capacity(col_count);
    let mut current = String::new();
    let mut chars = inner.chars().peekable();
    let mut in_code = false;

    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !in_code && chars.peek() == Some(&'|') => {
                chars.next();
                current.push('|');
            }
            '`' => {
                in_code = !in_code;
                current.push('`');
            }
            '|' if !in_code => {
                cells.push(current.trim().to_owned());
                current.clear();
                if cells.len() + 1 >= col_count {
                    // Put any remaining text into the final column rather than dropping data.
                    let rest: String = chars.collect();
                    if !rest.trim().is_empty() {
                        cells.push(rest.trim().to_owned());
                    }
                    break;
                }
            }
            _ => current.push(ch),
        }
    }
    if cells.len() < col_count {
        cells.push(current.trim().to_owned());
    }
    while cells.len() < col_count {
        cells.push(String::new());
    }
    cells.truncate(col_count);
    cells
}

struct ListMarker<'a> {
    indent: usize,
    ordered: bool,
    number: usize,
    content: &'a str,
}

fn parse_list_marker(line: &str) -> Option<ListMarker<'_>> {
    let (indent, rest) = leading_spaces(line);
    if is_horizontal_rule(line) {
        return None;
    }
    // Unordered: `- `, `* `, `+ `
    if let Some(first) = rest.chars().next()
        && matches!(first, '-' | '*' | '+')
        && rest.len() >= 2
        && rest.as_bytes()[1].is_ascii_whitespace()
    {
        return Some(ListMarker {
            indent,
            ordered: false,
            number: 1,
            content: rest[2..].trim_start(),
        });
    }
    // Ordered: `1. ` or `1) `
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) && rest.len() > digits + 1 {
        let sep = rest.as_bytes()[digits];
        let after = rest.as_bytes()[digits + 1];
        if matches!(sep, b'.' | b')') && after.is_ascii_whitespace() {
            let number = rest[..digits].parse::<usize>().ok()?;
            return Some(ListMarker {
                indent,
                ordered: true,
                number,
                content: rest[digits + 2..].trim_start(),
            });
        }
    }
    None
}

fn strip_task_checkbox(content: &str) -> (Option<bool>, &str) {
    if let Some(rest) = content.strip_prefix("[ ] ") {
        (Some(false), rest)
    } else if let Some(rest) = content
        .strip_prefix("[x] ")
        .or_else(|| content.strip_prefix("[X] "))
    {
        (Some(true), rest)
    } else {
        (None, content)
    }
}

fn parse_list(lines: &[&str], depth: usize, budget: &mut usize) -> (Block, usize) {
    let first = parse_list_marker(lines[0]).expect("caller verified list marker");
    let base_indent = first.indent;
    let ordered = first.ordered;
    let start = first.number;
    let mut items = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let Some(marker) = parse_list_marker(lines[i]) else {
            break;
        };
        if marker.indent != base_indent || marker.ordered != ordered {
            break;
        }
        let (checked, text_first) = strip_task_checkbox(marker.content);
        let mut item_lines = vec![text_first];
        let mut children = Vec::new();
        i += 1;

        while i < lines.len() {
            let next = lines[i];
            if next.trim().is_empty() {
                // Allow a blank line inside a list only if the next non-blank line continues the same list.
                let next_non_blank = lines[i + 1..].iter().find(|l| !l.trim().is_empty());
                if let Some(after_blank) = next_non_blank
                    && let Some(m) = parse_list_marker(after_blank)
                    && m.indent == base_indent
                    && m.ordered == ordered
                {
                    i += 1;
                    break;
                }
                break;
            }
            if let Some(sub) = parse_list_marker(next) {
                if sub.indent > base_indent && depth < MAX_LIST_DEPTH {
                    let (sub_block, consumed) = parse_list(&lines[i..], depth + 1, budget);
                    children.push(sub_block);
                    i += consumed.max(1);
                    continue;
                }
                if sub.indent <= base_indent {
                    break;
                }
            }
            let (next_indent, next_rest) = leading_spaces(next);
            if next_indent > base_indent && parse_fence_open(next).is_none() {
                if children.is_empty() {
                    item_lines.push(next_rest);
                    i += 1;
                } else {
                    // Preserve source order: continuation lines after nested children render after them.
                    let mut cont = vec![next_rest];
                    i += 1;
                    while i < lines.len() {
                        let follow = lines[i];
                        if follow.trim().is_empty()
                            || parse_list_marker(follow).is_some()
                            || parse_fence_open(follow).is_some()
                        {
                            break;
                        }
                        let (fi, frest) = leading_spaces(follow);
                        if fi > base_indent {
                            cont.push(frest);
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    children.push(Block::Paragraph(parse_inlines_bounded(
                        &cont.join("\n"),
                        0,
                        budget,
                    )));
                }
            } else {
                break;
            }
        }

        items.push(ListItem {
            checked,
            inlines: parse_inlines_bounded(&item_lines.join("\n"), 0, budget),
            children,
        });
    }

    (
        Block::List {
            ordered,
            start,
            items,
        },
        i,
    )
}

// ---- Inline Parser ---------------------------------------------------------

#[cfg(test)]
fn parse_inlines(input: &str, depth: usize) -> Vec<Inline> {
    let mut budget = MAX_INLINE_SCAN_BYTES;
    parse_inlines_bounded(input, depth, &mut budget)
}

enum DelimScan<'a> {
    Matched(&'a str, usize),
    /// Rejected immediately at the opening delimiter (e.g. followed by whitespace).
    NoOpen,
    /// Scanned to the end of the current line (relative byte offset `line_end`) with no valid close.
    NoClose(usize),
}

fn consume_budget(budget: &mut usize, bytes: usize) -> bool {
    if bytes > *budget {
        *budget = 0;
        false
    } else {
        *budget -= bytes;
        true
    }
}

fn parse_inlines_bounded(input: &str, depth: usize, budget: &mut usize) -> Vec<Inline> {
    if input.is_empty() {
        return Vec::new();
    }
    if depth >= MAX_INLINE_DEPTH || *budget == 0 {
        return vec![Inline::Text(input.to_owned())];
    }

    let bytes = input.as_bytes();
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    // Per-delimiter byte offset (within `input`) before which no valid closing delimiter exists on
    // the current line, preventing repeated rescans on lines full of unmatched markers.
    // Slots: 0 = "***", 1 = "**", 2 = "__", 3 = "~~", 4 = "*", 5 = "_".
    let mut dead_until = [0usize; 6];

    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        if *budget == 0 {
            buf.push_str(&input[i..]);
            break;
        }
        let rest = &input[i..];

        // 1. Backslash escape of ASCII punctuation.
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() {
            buf.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }

        // 2. Inline code span (`...` or ``...``).
        if bytes[i] == b'`' {
            let ticks = rest.bytes().take_while(|&b| b == b'`').count();
            if let Some((code, consumed)) = parse_code_span(rest, ticks, budget) {
                flush(&mut buf, &mut out);
                out.push(Inline::Code(code));
                i += consumed;
                continue;
            }
            buf.push_str(&rest[..ticks]);
            i += ticks;
            continue;
        }

        // 3. Inert image: ![alt](url)
        if rest.starts_with("![")
            && let Some((alt, url, consumed)) = parse_bracket_paren(&rest[1..], budget)
        {
            flush(&mut buf, &mut out);
            out.push(Inline::InertImage { alt, url });
            i += 1 + consumed;
            continue;
        }

        // 4. Inert link: [label](url)
        if bytes[i] == b'['
            && let Some((label, url, consumed)) = parse_bracket_paren(rest, budget)
        {
            flush(&mut buf, &mut out);
            out.push(Inline::InertLink { label, url });
            i += consumed;
            continue;
        }

        // 5. Bold + italic: ***...***
        if rest.starts_with("***") && i >= dead_until[0] {
            match parse_delimited(rest, "***", false, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Strong(vec![Inline::Emphasis(
                        parse_inlines_bounded(inner, depth + 1, budget),
                    )]));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[0] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }

        // 6. Bold: **...** or __...__ (word-boundary guarded for `_`).
        if rest.starts_with("**") && i >= dead_until[1] {
            match parse_delimited(rest, "**", false, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Strong(parse_inlines_bounded(
                        inner,
                        depth + 1,
                        budget,
                    )));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[1] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }
        if rest.starts_with("__") && i >= dead_until[2] && is_word_boundary_before(input, i) {
            match parse_delimited(rest, "__", true, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Strong(parse_inlines_bounded(
                        inner,
                        depth + 1,
                        budget,
                    )));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[2] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }

        // 7. Strikethrough: ~~...~~
        if rest.starts_with("~~") && i >= dead_until[3] {
            match parse_delimited(rest, "~~", false, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Strike(parse_inlines_bounded(
                        inner,
                        depth + 1,
                        budget,
                    )));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[3] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }

        // 8. Italic: *...* or _..._ (word-boundary guarded for `_` so snake_case stays intact).
        if bytes[i] == b'*' && !rest.starts_with("**") && i >= dead_until[4] {
            match parse_delimited(rest, "*", false, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Emphasis(parse_inlines_bounded(
                        inner,
                        depth + 1,
                        budget,
                    )));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[4] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }
        if bytes[i] == b'_'
            && !rest.starts_with("__")
            && i >= dead_until[5]
            && is_word_boundary_before(input, i)
        {
            match parse_delimited(rest, "_", true, budget) {
                DelimScan::Matched(inner, consumed) => {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Emphasis(parse_inlines_bounded(
                        inner,
                        depth + 1,
                        budget,
                    )));
                    i += consumed;
                    continue;
                }
                DelimScan::NoClose(line_end) => dead_until[5] = i + line_end,
                DelimScan::NoOpen => {}
            }
        }

        // Plain character (preserving full UTF-8 scalar value).
        let ch = rest.chars().next().expect("non-empty rest");
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &mut out);
    out
}

fn is_word_boundary_before(input: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 {
        return true;
    }
    input[..byte_idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

fn is_word_boundary_after(s: &str, byte_idx: usize) -> bool {
    s[byte_idx..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric())
}

fn parse_code_span(rest: &str, ticks: usize, budget: &mut usize) -> Option<(String, usize)> {
    let mut pos = ticks;
    let bytes = rest.as_bytes();
    while pos < bytes.len() {
        if bytes[pos] == b'\n' {
            consume_budget(budget, pos - ticks);
            return None;
        }
        if bytes[pos] == b'`' {
            let run = rest[pos..].bytes().take_while(|&b| b == b'`').count();
            if run == ticks {
                if !consume_budget(budget, (pos + ticks) - ticks) {
                    return None;
                }
                let mut content = &rest[ticks..pos];
                if content.len() >= 2
                    && content.starts_with(' ')
                    && content.ends_with(' ')
                    && content.bytes().any(|b| b != b' ')
                {
                    content = &content[1..content.len() - 1];
                }
                return Some((content.to_owned(), pos + ticks));
            }
            pos += run;
            continue;
        }
        let ch = rest[pos..].chars().next()?;
        pos += ch.len_utf8();
        if pos - ticks > *budget {
            *budget = 0;
            return None;
        }
    }
    consume_budget(budget, pos - ticks);
    None
}

fn parse_delimited<'a>(
    rest: &'a str,
    delim: &str,
    word_boundary: bool,
    budget: &mut usize,
) -> DelimScan<'a> {
    let dlen = delim.len();
    let after_open = &rest[dlen..];
    // Opening delimiter cannot be immediately followed by whitespace or newline.
    let Some(first) = after_open.chars().next() else {
        return DelimScan::NoOpen;
    };
    if first.is_whitespace() {
        return DelimScan::NoOpen;
    }
    // Restrict search to the current line so closing-delimiter checks stay O(1) without rescanning.
    let line_len = after_open.find('\n').unwrap_or(after_open.len());
    let line = &after_open[..line_len];
    let mut search_from = 0;
    while let Some(rel) = line[search_from..].find(delim) {
        let close_at = search_from + rel;
        let step_bytes = (close_at - search_from) + dlen;
        if !consume_budget(budget, step_bytes) {
            return DelimScan::NoClose(dlen + line_len);
        }
        let inner = &line[..close_at];
        let after_close_idx = dlen + close_at + dlen;
        let valid_end = !inner.is_empty()
            && !inner.ends_with(char::is_whitespace)
            && (!word_boundary || is_word_boundary_after(rest, after_close_idx));
        // For single-char `*` or `_`, avoid matching inside `**` or `__` when closing.
        let same_char_double = dlen == 1 && rest[after_close_idx..].starts_with(delim);
        if valid_end && !same_char_double {
            return DelimScan::Matched(inner, after_close_idx);
        }
        search_from = close_at + dlen;
    }
    consume_budget(budget, line_len.saturating_sub(search_from));
    DelimScan::NoClose(dlen + line_len)
}

fn parse_bracket_paren(rest: &str, budget: &mut usize) -> Option<(String, String, usize)> {
    debug_assert!(rest.starts_with('['));
    let bytes = rest.as_bytes();
    let mut i = 1;
    let mut label = String::new();
    let mut found_close = false;
    while i < bytes.len() {
        if i > *budget {
            *budget = 0;
            return None;
        }
        match bytes[i] {
            b'\n' | b'[' => {
                consume_budget(budget, i);
                return None;
            }
            b'\\' if i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() => {
                label.push(bytes[i + 1] as char);
                i += 2;
            }
            b']' => {
                found_close = true;
                i += 1;
                break;
            }
            _ => {
                let ch = rest[i..].chars().next()?;
                label.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    if !found_close || i >= bytes.len() || bytes[i] != b'(' {
        consume_budget(budget, i);
        return None;
    }
    i += 1;
    let url_start = i;
    let mut paren_depth = 0usize;
    while i < bytes.len() {
        if i > *budget {
            *budget = 0;
            return None;
        }
        match bytes[i] {
            b'\n' => {
                consume_budget(budget, i);
                return None;
            }
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                if paren_depth == 0 {
                    if !consume_budget(budget, i + 1) {
                        return None;
                    }
                    let url = rest[url_start..i].trim().to_owned();
                    if url.is_empty() {
                        return None;
                    }
                    return Some((label, url, i + 1));
                }
                paren_depth -= 1;
                i += 1;
            }
            _ => {
                let ch = rest[i..].chars().next()?;
                i += ch.len_utf8();
            }
        }
    }
    consume_budget(budget, i);
    None
}

// ---- Inline Flattening for GPUI StyledText ---------------------------------

#[derive(Clone, Copy, Default)]
struct ActiveFlags {
    bold: bool,
    italic: bool,
    strike: bool,
}

/// Flattens parsed inlines into a plain string and UTF-8-safe style highlight ranges.
pub fn flatten_inlines(inlines: &[Inline]) -> (String, Vec<(Range<usize>, SpanStyle)>) {
    let mut text = String::new();
    let mut spans = Vec::new();
    flatten_into(inlines, ActiveFlags::default(), &mut text, &mut spans);
    (text, spans)
}

fn flatten_into(
    inlines: &[Inline],
    flags: ActiveFlags,
    out: &mut String,
    spans: &mut Vec<(Range<usize>, SpanStyle)>,
) {
    for inline in inlines {
        match inline {
            Inline::Text(s) => {
                let start = out.len();
                out.push_str(s);
                let end = out.len();
                if end > start {
                    if flags.strike {
                        spans.push((start..end, SpanStyle::Strike));
                    }
                    match (flags.bold, flags.italic) {
                        (true, true) => spans.push((start..end, SpanStyle::BoldItalic)),
                        (true, false) => spans.push((start..end, SpanStyle::Bold)),
                        (false, true) => spans.push((start..end, SpanStyle::Italic)),
                        (false, false) => {}
                    }
                }
            }
            Inline::Code(code) => {
                let start = out.len();
                out.push_str(code);
                let end = out.len();
                if end > start {
                    spans.push((start..end, SpanStyle::Code));
                }
            }
            Inline::Strong(children) => {
                let mut next = flags;
                next.bold = true;
                flatten_into(children, next, out, spans);
            }
            Inline::Emphasis(children) => {
                let mut next = flags;
                next.italic = true;
                flatten_into(children, next, out, spans);
            }
            Inline::Strike(children) => {
                let mut next = flags;
                next.strike = true;
                flatten_into(children, next, out, spans);
            }
            Inline::InertLink { label, url } => {
                let shown_label = if label.is_empty() { url } else { label };
                let l_start = out.len();
                out.push_str(shown_label);
                let l_end = out.len();
                if l_end > l_start {
                    match (flags.bold, flags.italic) {
                        (true, true) => spans.push((l_start..l_end, SpanStyle::BoldItalic)),
                        (true, false) => spans.push((l_start..l_end, SpanStyle::Bold)),
                        (false, true) => spans.push((l_start..l_end, SpanStyle::Italic)),
                        (false, false) => {}
                    }
                }
                if !url.is_empty() && shown_label != url {
                    let u_start = out.len();
                    out.push_str(" (");
                    out.push_str(url);
                    out.push(')');
                    let u_end = out.len();
                    spans.push((u_start..u_end, SpanStyle::Muted));
                }
            }
            Inline::InertImage { alt, url } => {
                let start = out.len();
                if alt.is_empty() {
                    out.push_str("[image]");
                } else {
                    out.push('[');
                    out.push_str(alt);
                    out.push(']');
                }
                if !url.is_empty() {
                    out.push_str(" (");
                    out.push_str(url);
                    out.push(')');
                }
                let end = out.len();
                if end > start {
                    spans.push((start..end, SpanStyle::Muted));
                }
            }
        }
    }
}

// ---- GPUI Renderer ---------------------------------------------------------

/// Renders sanitized agent Markdown as structured, non-interactive GPUI elements.
/// Set `compact = true` for smaller secondary streams such as collapsible reasoning blocks.
pub fn render(
    id_prefix: &str,
    text: &str,
    compact: bool,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let blocks = parse(text);
    if blocks.is_empty() {
        return div().into_any_element();
    }
    let s = theme::surfaces(cx);
    let mut counter = 0usize;
    let gap = if compact { px(6.0) } else { px(8.0) };

    v_flex()
        .w_full()
        .min_w_0()
        .gap(gap)
        .children(
            blocks.into_iter().map(|block| {
                render_block(block, id_prefix, &mut counter, compact, 0, &s, locale, cx)
            }),
        )
        .into_any_element()
}

fn highlight_style(kind: SpanStyle, s: &SurfacePalette, dark: bool) -> HighlightStyle {
    match kind {
        SpanStyle::Bold => HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        },
        SpanStyle::Italic => HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        },
        SpanStyle::BoldItalic => HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        },
        SpanStyle::Code => {
            let mut bg = s.accent;
            bg.a = if dark { 0.14 } else { 0.10 };
            HighlightStyle {
                color: Some(s.text),
                background_color: Some(bg),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            }
        }
        SpanStyle::Strike => HighlightStyle {
            color: Some(s.muted),
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(s.muted),
            }),
            ..Default::default()
        },
        SpanStyle::Muted => HighlightStyle {
            color: Some(s.muted),
            ..Default::default()
        },
    }
}

fn render_inlines(inlines: &[Inline], s: &SurfacePalette, dark: bool) -> StyledText {
    let (plain, spans) = flatten_inlines(inlines);
    let highlights: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|(range, kind)| (range, highlight_style(kind, s, dark)))
        .collect();
    StyledText::new(plain).with_highlights(highlights)
}

#[allow(clippy::too_many_arguments)]
fn render_block(
    block: Block,
    id_prefix: &str,
    counter: &mut usize,
    compact: bool,
    list_depth: usize,
    s: &SurfacePalette,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let dark = cx.theme().is_dark();
    let base_color = if compact { s.secondary } else { s.text };
    let body_size = if compact { px(12.0) } else { px(14.0) };

    match block {
        Block::Heading { level, inlines } => {
            let (size, weight, color, pt_px, underline) = if compact {
                match level {
                    1 => (px(14.0), FontWeight::BOLD, s.text, 4.0, false),
                    2 => (px(13.0), FontWeight::SEMIBOLD, s.text, 4.0, false),
                    _ => (px(12.0), FontWeight::SEMIBOLD, s.secondary, 2.0, false),
                }
            } else {
                match level {
                    1 => (px(18.0), FontWeight::BOLD, s.text, 6.0, true),
                    2 => (px(16.0), FontWeight::SEMIBOLD, s.text, 6.0, false),
                    3 => (px(14.0), FontWeight::SEMIBOLD, s.text, 4.0, false),
                    _ => (px(13.0), FontWeight::SEMIBOLD, s.secondary, 2.0, false),
                }
            };
            div()
                .w_full()
                .min_w_0()
                .pt(px(pt_px))
                .when(underline, |d| {
                    d.pb(px(4.0)).border_b_1().border_color(s.border)
                })
                .text_size(size)
                .font_weight(weight)
                .text_color(color)
                .line_height(relative(1.35))
                .child(render_inlines(&inlines, s, dark))
                .into_any_element()
        }

        Block::Paragraph(inlines) => div()
            .w_full()
            .min_w_0()
            .text_size(body_size)
            .text_color(base_color)
            .line_height(relative(1.5))
            .child(render_inlines(&inlines, s, dark))
            .into_any_element(),

        Block::Plain(raw) => div()
            .w_full()
            .min_w_0()
            .text_size(body_size)
            .text_color(base_color)
            .line_height(relative(1.5))
            .child(raw)
            .into_any_element(),

        Block::Rule => div()
            .w_full()
            .my(px(4.0))
            .h(px(1.0))
            .bg(s.border_strong)
            .into_any_element(),

        Block::Code { lang, code } => {
            let block_idx = *counter;
            *counter += 1;
            let label = if lang.is_empty() {
                "code".to_owned()
            } else {
                lang
            };
            let copy_payload = code.clone();
            let copy_tip = locale.text("common.copy").to_owned();
            let copy_btn = Button::new(SharedString::from(format!(
                "md-copy-{id_prefix}-{block_idx}"
            )))
            .ghost()
            .xsmall()
            .icon(theme::icon::COPY)
            .tooltip(copy_tip)
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                app.toasts
                    .push(app.locale.text("common.copied"), Tone::Success);
                cx.notify();
            }));

            v_flex()
                .w_full()
                .min_w_0()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.elevated)
                .border_1()
                .border_color(s.border)
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .px(px(10.0))
                        .py(px(4.0))
                        .bg(s.surface)
                        .border_b_1()
                        .border_color(s.border)
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.muted)
                                .child(label),
                        )
                        .child(copy_btn),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(12.0))
                        .py(px(10.0))
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(s.text)
                        .line_height(relative(1.45))
                        .child(code),
                )
                .into_any_element()
        }

        Block::Quote(children) => v_flex()
            .w_full()
            .min_w_0()
            .pl(px(12.0))
            .py(px(2.0))
            .border_l_2()
            .border_color(s.border_strong)
            .gap(px(6.0))
            .children(children.into_iter().map(|child| {
                render_block(child, id_prefix, counter, true, list_depth, s, locale, cx)
            }))
            .into_any_element(),

        Block::List {
            ordered,
            start,
            items,
        } => {
            let bullet = if list_depth.is_multiple_of(2) {
                "•"
            } else {
                "◦"
            };
            let success = theme::tone_colors(Tone::Success, cx);
            v_flex()
                .w_full()
                .min_w_0()
                .pl(px(if list_depth == 0 { 2.0 } else { 14.0 }))
                .gap(px(4.0))
                .children(items.into_iter().enumerate().map(|(idx, item)| {
                    let marker: AnyElement = if let Some(checked) = item.checked {
                        div()
                            .w(px(15.0))
                            .h(px(15.0))
                            .mt(px(3.0))
                            .flex_shrink_0()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if checked {
                                success.border
                            } else {
                                s.border_strong
                            })
                            .bg(if checked { success.bg } else { s.surface })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked, |box_el| {
                                box_el.child(
                                    Icon::new(theme::icon::CHECK)
                                        .xsmall()
                                        .text_color(success.fg),
                                )
                            })
                            .into_any_element()
                    } else if ordered {
                        div()
                            .min_w(px(20.0))
                            .flex_shrink_0()
                            .text_size(body_size)
                            .text_color(s.muted)
                            .line_height(relative(1.5))
                            .child(format!("{}.", start.saturating_add(idx)))
                            .into_any_element()
                    } else {
                        div()
                            .w(px(14.0))
                            .flex_shrink_0()
                            .text_size(body_size)
                            .text_color(s.muted)
                            .line_height(relative(1.5))
                            .child(bullet)
                            .into_any_element()
                    };

                    let child_els: Vec<AnyElement> = item
                        .children
                        .into_iter()
                        .map(|sub| {
                            render_block(
                                sub,
                                id_prefix,
                                counter,
                                compact,
                                list_depth + 1,
                                s,
                                locale,
                                cx,
                            )
                        })
                        .collect();

                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .gap(px(8.0))
                        .child(marker)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_size(body_size)
                                        .text_color(base_color)
                                        .line_height(relative(1.5))
                                        .child(render_inlines(&item.inlines, s, dark)),
                                )
                                .children(child_els),
                        )
                }))
                .into_any_element()
        }

        Block::Table { headers, rows } => {
            let header_row = h_flex()
                .w_full()
                .min_w_0()
                .bg(s.elevated)
                .border_b_1()
                .border_color(s.border)
                .children(headers.into_iter().map(|cell| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(render_inlines(&cell, s, dark))
                }));

            v_flex()
                .w_full()
                .min_w_0()
                .rounded(px(theme::WIDGET_RADIUS))
                .border_1()
                .border_color(s.border)
                .bg(s.surface)
                .overflow_hidden()
                .child(header_row)
                .children(rows.into_iter().enumerate().map(|(ri, row)| {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .when(ri > 0, |r| r.border_t_1().border_color(s.border))
                        .children(row.into_iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.0))
                                .py(px(6.0))
                                .text_xs()
                                .text_color(base_color)
                                .child(render_inlines(&cell, s, dark))
                        }))
                }))
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn parses_headings_paragraphs_rules_and_blockquotes() {
        let md = "# Main title\n\nSome **bold**, *italic*, ~~old~~ and `inline_code`.\n\n---\n\n> Quoted *note*";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 4);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, .. }));
        assert!(matches!(&blocks[1], Block::Paragraph(_)));
        assert_eq!(blocks[2], Block::Rule);
        assert!(matches!(&blocks[3], Block::Quote(inner) if inner.len() == 1));
    }

    #[test]
    fn preserves_snake_case_identifiers_without_turning_underscores_into_italic() {
        let inlines = parse_inlines("Check guided_stages and max_rework_loops now.", 0);
        assert_eq!(
            inlines,
            vec![Inline::Text(
                "Check guided_stages and max_rework_loops now.".into()
            )]
        );
        let with_italic = parse_inlines("This is _emphasized_ text.", 0);
        assert_eq!(
            with_italic,
            vec![
                Inline::Text("This is ".into()),
                Inline::Emphasis(vec![Inline::Text("emphasized".into())]),
                Inline::Text(" text.".into()),
            ]
        );
    }

    #[test]
    fn handles_closed_and_streaming_unclosed_code_fences() {
        let closed = parse("```rust\nfn main() {}\n```\n\nAfter");
        assert_eq!(
            closed,
            vec![
                Block::Code {
                    lang: "rust".into(),
                    code: "fn main() {}".into(),
                },
                Block::Paragraph(vec![Inline::Text("After".into())]),
            ]
        );

        let streaming = parse("Starting:\n```ts\nconst x = 1;");
        assert_eq!(
            streaming,
            vec![
                Block::Paragraph(vec![Inline::Text("Starting:".into())]),
                Block::Code {
                    lang: "ts".into(),
                    code: "const x = 1;".into(),
                },
            ]
        );
    }

    #[test]
    fn parses_nested_lists_ordered_lists_and_task_checkboxes() {
        let md = "- [x] Done item\n- [ ] Todo item\n  - Nested bullet\n\n2. Second\n3. Third";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 2);
        let Block::List {
            ordered: false,
            items,
            ..
        } = &blocks[0]
        else {
            panic!("expected unordered list");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].checked, Some(true));
        assert_eq!(items[1].checked, Some(false));
        assert_eq!(items[1].children.len(), 1);
        let Block::List {
            ordered: true,
            start: 2,
            items: ord,
        } = &blocks[1]
        else {
            panic!("expected ordered list");
        };
        assert_eq!(ord.len(), 2);
    }

    #[test]
    fn parses_gfm_tables_with_inline_formatting() {
        let md = "| Step | Status |\n| --- | :---: |\n| `plan` | **Done** |\n| `build` | Pending |";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 1);
        let Block::Table { headers, rows } = &blocks[0] else {
            panic!("expected table");
        };
        assert_eq!(headers.len(), 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], vec![Inline::Code("plan".into())]);
        assert_eq!(
            rows[0][1],
            vec![Inline::Strong(vec![Inline::Text("Done".into())])]
        );
    }

    #[test]
    fn raw_html_links_and_images_remain_strictly_inert() {
        let md = "<script>alert(1)</script> [Docs](https://example.test/a) ![pic](/etc/passwd)";
        let blocks = parse(md);
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(
            inlines,
            &vec![
                Inline::Text("<script>alert(1)</script> ".into()),
                Inline::InertLink {
                    label: "Docs".into(),
                    url: "https://example.test/a".into(),
                },
                Inline::Text(" ".into()),
                Inline::InertImage {
                    alt: "pic".into(),
                    url: "/etc/passwd".into(),
                },
            ]
        );
        let (plain, spans) = flatten_inlines(inlines);
        assert_eq!(
            plain,
            "<script>alert(1)</script> Docs (https://example.test/a) [pic] (/etc/passwd)"
        );
        assert!(spans.iter().all(|(r, _)| r.start < r.end
            && r.end <= plain.len()
            && plain.is_char_boundary(r.start)
            && plain.is_char_boundary(r.end)));
    }

    #[test]
    fn enforces_byte_and_block_limits_and_multibyte_utf8_boundaries() {
        let accented = "Ação **rápida** com `código` e 🚀 emoji!\n\n";
        let (plain, spans) = flatten_inlines(&parse_inlines(accented.trim(), 0));
        for (range, _) in &spans {
            assert!(plain.is_char_boundary(range.start));
            assert!(plain.is_char_boundary(range.end));
            assert!(range.start < range.end && range.end <= plain.len());
        }

        let huge = "á".repeat(MAX_MARKDOWN_BYTES + 200);
        let blocks = parse(&huge);
        assert!(blocks.iter().any(|b| matches!(b, Block::Plain(_))));

        let many_blocks = (0..(MAX_BLOCKS + 30))
            .map(|i| format!("# Heading {i}\n"))
            .collect::<Vec<_>>()
            .join("\n");
        let blocks = parse(&many_blocks);
        assert_eq!(blocks.len(), MAX_BLOCKS + 1);
        assert!(matches!(blocks.last(), Some(Block::Plain(_))));
    }

    #[test]
    fn link_label_backslash_before_multibyte_utf8_never_panics() {
        let md = r#"[C:\área\file](local) and ![C:\é](img)"#;
        let blocks = parse(md);
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(
            inlines,
            &vec![
                Inline::InertLink {
                    label: r#"C:\área\file"#.into(),
                    url: "local".into(),
                },
                Inline::Text(" and ".into()),
                Inline::InertImage {
                    alt: r#"C:\é"#.into(),
                    url: "img".into(),
                },
            ]
        );
    }

    #[test]
    fn repeated_unmatched_inline_delimiters_stay_linear_and_fast() {
        use std::time::Instant;
        for hostile in [
            "__a".repeat(8000),
            "*a ".repeat(8000),
            "~~a ".repeat(8000),
            "`a ".repeat(8000),
            "[a".repeat(8000),
        ] {
            let start = Instant::now();
            let blocks = parse(&hostile);
            assert!(!blocks.is_empty());
            assert!(
                start.elapsed().as_secs_f32() < 1.0,
                "pathological inline input took too long: {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn continuation_text_after_nested_list_preserves_source_order() {
        let md = "- Parent\n  - Child\n  After child";
        let blocks = parse(md);
        let Block::List { items, .. } = &blocks[0] else {
            panic!("expected list");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].inlines, vec![Inline::Text("Parent".into())]);
        assert_eq!(items[0].children.len(), 2);
        assert!(matches!(&items[0].children[0], Block::List { .. }));
        assert_eq!(
            items[0].children[1],
            Block::Paragraph(vec![Inline::Text("After child".into())])
        );
    }
}
