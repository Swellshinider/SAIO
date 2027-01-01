//! Inspector "Subagents" tab: lists every subagent spawned in the active conversation
//! and renders the selected subagent's live metadata and complete transcript.

use super::subagent_card::{format_metrics, subagent_tone};
use super::*;
use crate::theme::px;

pub(super) fn render_subagents_inspector(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();

    let state = &app.projects[index].screens.threads;
    let mut ordered: Vec<SubagentRun> = state
        .cached_subagent_order
        .iter()
        .filter_map(|id| state.cached_subagents.get(id).cloned())
        .collect();
    // Active subagents first, then newest finished first.
    ordered.sort_by(|a, b| {
        b.status
            .is_active()
            .cmp(&a.status.is_active())
            .then_with(|| b.created_at.cmp(&a.created_at))
    });

    if ordered.is_empty() {
        return v_flex()
            .size_full()
            .p(px(16.0))
            .bg(s.sidebar)
            .border_l_1()
            .border_color(s.border)
            .child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("threads.subagent.empty").to_owned()),
            )
            .into_any_element();
    }

    let selected_id = state
        .focused_subagent
        .as_deref()
        .filter(|id| state.cached_subagents.contains_key(*id))
        .map(str::to_owned)
        .unwrap_or_else(|| ordered[0].id.clone());
    let selected = state.cached_subagents.get(&selected_id).cloned();
    let selected_items = state
        .cached_subagent_items
        .get(&selected_id)
        .cloned()
        .unwrap_or_default();

    let list_section = v_flex()
        .w_full()
        .gap(px(6.0))
        .children(ordered.iter().map(|sub| {
            let is_selected = sub.id == selected_id;
            let tone = subagent_tone(sub.status);
            let active = sub.status.is_active();
            let r_sel = root.clone();
            let sid = sub.id.clone();
            let r_stop = root.clone();
            let tid_stop = thread.id.clone();
            let sid_stop = sub.id.clone();
            let metrics = format_metrics(sub, locale);

            h_flex()
                .id(SharedString::from(format!("inspector-sub-row-{}", sub.id)))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(if is_selected {
                    s.accent_soft
                } else {
                    s.surface
                })
                .border_1()
                .border_color(if is_selected { s.accent } else { s.border })
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|st| st.bg(if is_selected { s.accent_soft } else { s.hover }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_sel) {
                        app.projects[i].screens.threads.focused_subagent = Some(sid.clone());
                        cx.notify();
                    }
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(if active {
                                    Spinner::new().xsmall().into_any_element()
                                } else {
                                    theme::status_dot(tone, cx).into_any_element()
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(sub.title.clone()),
                                ),
                        )
                        .child(div().text_xs().text_color(s.muted).truncate().child(
                            if metrics.is_empty() {
                                format!("{} / {}", sub.provider_id, sub.model)
                            } else {
                                format!("{} / {} · {metrics}", sub.provider_id, sub.model)
                            },
                        )),
                )
                .when(active, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("inspector-sub-stop-{}", sub.id)))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::CLOSE)
                            .tooltip(locale.text("threads.subagent.stop").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_stop)
                                    && let Some(sup) = &app.projects[i].threads
                                {
                                    sup.send(ThreadCommand::StopSubagent {
                                        thread_id: tid_stop.clone(),
                                        subagent_id: sid_stop.clone(),
                                    });
                                    app.schedule_poll_if_needed(cx);
                                    cx.notify();
                                }
                            })),
                    )
                })
        }));

    let detail_section = selected.map(|sub| {
        let tone = subagent_tone(sub.status);
        let status_label = locale
            .text(&format!("threads.subagent.status.{}", sub.status.key()))
            .to_owned();
        let access_label = locale
            .text(&format!("threads.subagent.access.{}", sub.access.key()))
            .to_owned();
        let ws_label = locale
            .text(&format!(
                "threads.subagent.workspace.{}",
                sub.workspace.key()
            ))
            .to_owned();

        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(6.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .truncate()
                                    .child(sub.title.clone()),
                            )
                            .child(div().flex_shrink_0().child(theme::tone_chip(
                                tone,
                                status_label,
                                cx,
                            ))),
                    )
                    .child(meta_pair(
                        locale.text("threads.inspector.provider"),
                        &sub.provider_id,
                        cx,
                    ))
                    .child(meta_pair(
                        locale.text("threads.inspector.model"),
                        &sub.model,
                        cx,
                    ))
                    .child(meta_pair(
                        locale.text("threads.subagent.access_label"),
                        &access_label,
                        cx,
                    ))
                    .child(meta_pair(
                        locale.text("threads.subagent.workspace_label"),
                        &ws_label,
                        cx,
                    ))
                    .when_some(sub.worktree_branch.as_deref(), |col, branch| {
                        col.child(meta_pair(
                            locale.text("threads.inspector.branch"),
                            branch,
                            cx,
                        ))
                    })
                    .when(!sub.changed_files.is_empty(), |col| {
                        col.child(
                            h_flex().flex_wrap().gap(px(4.0)).pt(px(4.0)).children(
                                sub.changed_files
                                    .iter()
                                    .map(|p| theme::mono_chip(p.clone(), cx)),
                            ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.muted)
                            .child(locale.text("threads.subagent.transcript").to_owned()),
                    )
                    .children(
                        selected_items
                            .iter()
                            .map(|item| render_subagent_transcript_item(item, locale, cx)),
                    ),
            )
    });

    v_flex()
        .debug_selector(|| "thread-inspector-subagents".into())
        .size_full()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .overflow_y_scrollbar()
        .p(px(14.0))
        .gap(px(14.0))
        .child(list_section)
        .when_some(detail_section, |col, detail| col.child(detail))
        .into_any_element()
}

fn meta_pair(label: &str, value: &str, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(s.muted)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_right()
                .text_xs()
                .text_color(s.text)
                .truncate()
                .child(value.to_owned()),
        )
}

fn render_subagent_transcript_item(
    item: &ThreadItem,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    match &item.kind {
        ThreadItemKind::OperatorMessage { text, .. } => v_flex()
            .w_full()
            .p(px(8.0))
            .gap(px(4.0))
            .rounded(px(6.0))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(s.muted)
                    .child(locale.text("threads.subagent.task").to_owned()),
            )
            .child(div().text_xs().text_color(s.text).child(text.clone()))
            .into_any_element(),

        ThreadItemKind::AgentMessage { text, streaming } => v_flex()
            .w_full()
            .p(px(10.0))
            .gap(px(4.0))
            .rounded(px(6.0))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .when(*streaming, |col| {
                col.child(h_flex().gap(px(6.0)).child(Spinner::new().xsmall()))
            })
            .child(div().w_full().min_w_0().child(markdown::render(
                &format!("sub-item-{}", item.id),
                text,
                false,
                locale,
                cx,
            )))
            .into_any_element(),

        ThreadItemKind::Reasoning { summary, .. } => v_flex()
            .w_full()
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .child(div().text_xs().text_color(s.muted).child(summary.clone()))
            .into_any_element(),

        ThreadItemKind::ToolCall {
            name,
            summary,
            state,
            ..
        } => {
            let tone = match state {
                ToolItemState::Running => Tone::Info,
                ToolItemState::Done => Tone::Success,
                ToolItemState::Failed => Tone::Danger,
            };
            h_flex()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(if *state == ToolItemState::Running {
                            Spinner::new().xsmall().into_any_element()
                        } else {
                            theme::status_dot(tone, cx).into_any_element()
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .child(name.clone()),
                        )
                        .when(!summary.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(s.muted)
                                    .truncate()
                                    .child(summary.clone()),
                            )
                        }),
                )
                .into_any_element()
        }

        ThreadItemKind::FileChange { path, kind, .. } => h_flex()
            .w_full()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(s.text)
                    .truncate()
                    .child(path.clone()),
            )
            .child(
                div().flex_shrink_0().child(theme::tone_chip(
                    Tone::Info,
                    locale
                        .text(&format!("threads.file.{}", kind.key()))
                        .to_owned(),
                    cx,
                )),
            )
            .into_any_element(),

        ThreadItemKind::Error { code, detail } => {
            let key = format!("error.{code}");
            let base = locale.text(&key);
            let msg = match detail.as_deref().filter(|d| !d.is_empty()) {
                Some(d) => format!("{base} ({d})"),
                None => base.to_owned(),
            };
            theme::notice(Tone::Danger, msg, cx).into_any_element()
        }

        ThreadItemKind::TurnSummary { usage, interrupted } => div()
            .w_full()
            .text_xs()
            .text_color(s.muted)
            .child(items::turn_summary(locale, usage, *interrupted))
            .into_any_element(),

        _ => div().into_any_element(),
    }
}
