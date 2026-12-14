//! Consecutive activity rows and their disclosure in the conversation stream.

use crate::theme::px;
use std::ops::Range;

use super::items::render_thread_item;
use super::*;
use crate::ui::activity::Summary;

fn is_activity(item: &ThreadItem) -> bool {
    matches!(
        item.kind,
        ThreadItemKind::Reasoning { .. } | ThreadItemKind::ToolCall { .. }
    )
}

pub(super) fn rows(items: &[ThreadItem]) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        if is_activity(&items[start]) {
            while end < items.len()
                && items[end].turn == items[start].turn
                && is_activity(&items[end])
            {
                end += 1;
            }
        }
        result.push(start..end);
        start = end;
    }
    result
}

fn summarize(items: &[ThreadItem]) -> Summary {
    let mut summary = Summary::default();
    for item in items {
        if let ThreadItemKind::ToolCall { name, state, .. } = &item.kind {
            summary.tool(
                name,
                *state == ToolItemState::Running,
                *state == ToolItemState::Failed,
            );
        }
    }
    summary
}

pub(super) struct Search<'a> {
    pub matches: &'a [usize],
    pub active: Option<usize>,
}

impl Search<'_> {
    fn highlight(&self, child: AnyElement, idx: usize, cx: &App) -> AnyElement {
        let active = self.active == Some(idx);
        if !active && !self.matches.contains(&idx) {
            return child;
        }
        let s = theme::surfaces(cx);
        div()
            .w_full()
            .p(px(6.0))
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(if active { s.accent } else { s.border_strong })
            .when(active, |d| d.bg(s.accent_soft))
            .child(child)
            .into_any_element()
    }
}

pub(super) fn render_row(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    range: Range<usize>,
    search: &Search<'_>,
    cx: &mut Context<SaioApp>,
) -> Vec<(Option<usize>, AnyElement)> {
    let first = &items[range.start];
    if !is_activity(first) {
        let child = render_thread_item(
            app,
            index,
            thread,
            first,
            search.active == Some(range.start),
            cx,
        );
        return vec![(Some(range.start), search.highlight(child, range.start, cx))];
    }

    let summary = summarize(&items[range.clone()]);
    let owner_active = thread.status.is_active() && first.turn == thread.active_turn;
    let live = summary.live(owner_active, range.end == items.len());
    let fold_key = format!("thread:{}:activity:{}", thread.id, first.id);
    let default_open = summary.failed > 0;
    let state = &app.projects[index].screens.threads;
    let holds_match = search.active.is_some_and(|idx| range.contains(&idx));
    let open = holds_match || state.folds.get(&fold_key).copied().unwrap_or(default_open);
    let root = app.projects[index].root.clone();
    let id = format!("thread-activity-{}", first.id);
    let s = theme::surfaces(cx);
    let color = if summary.failed > 0 {
        theme::tone_colors(Tone::Danger, cx).fg
    } else {
        s.muted
    };
    let header = h_flex()
        .items_center()
        .gap(px(6.0))
        .child(
            Button::new(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .ghost()
                .xsmall()
                .text_color(color)
                .icon(if open {
                    theme::icon::CHEVRON_DOWN
                } else {
                    theme::icon::CHEVRON_RIGHT
                })
                .label(summary.label(app.locale, live))
                .on_click(cx.listener(move |app, _, _, cx| {
                    // Held open by the search: a click must not flip the saved fold.
                    if holds_match {
                        return;
                    }
                    if let Some(i) = app.entry_index(&root) {
                        let entry = app.projects[i]
                            .screens
                            .threads
                            .folds
                            .entry(fold_key.clone())
                            .or_insert(default_open);
                        *entry = !*entry;
                        cx.notify();
                    }
                })),
        )
        .when(live, |row| row.child(Spinner::new().xsmall()))
        .into_any_element();
    let mut result = vec![(None, header)];
    if open {
        for idx in range {
            let child = render_thread_item(
                app,
                index,
                thread,
                &items[idx],
                search.active == Some(idx),
                cx,
            );
            let child = search.highlight(child, idx, cx);
            result.push((
                Some(idx),
                div().w_full().pl(px(16.0)).child(child).into_any_element(),
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests;
