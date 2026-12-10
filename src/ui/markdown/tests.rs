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
