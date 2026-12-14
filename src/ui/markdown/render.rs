//! Inline flattening for `StyledText` and the GPUI block renderer.

use super::*;
use crate::theme::px;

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
                thickness: gpui_kit::px(1.0),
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
