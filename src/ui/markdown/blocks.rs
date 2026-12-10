//! Block-level parser: fences, headings, quotes, tables and lists.

use super::*;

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
