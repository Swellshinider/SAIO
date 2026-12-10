//! Inline parser: emphasis, code spans, links and images, under a scan budget.

use super::*;

#[cfg(test)]
pub(super) fn parse_inlines(input: &str, depth: usize) -> Vec<Inline> {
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

pub(super) fn parse_inlines_bounded(input: &str, depth: usize, budget: &mut usize) -> Vec<Inline> {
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
