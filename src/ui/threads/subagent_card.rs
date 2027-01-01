//! Inline expandable Subagent cards, background wakeup notices, and the
//! "Waiting for subagent..." status banner inside the parent conversation stream.

use super::*;
use crate::theme::px;

pub(crate) fn subagent_tone(status: SubagentStatus) -> Tone {
    match status {
        SubagentStatus::Opening | SubagentStatus::Running => Tone::Info,
        SubagentStatus::AwaitingApproval => Tone::Warning,
        SubagentStatus::Completed => Tone::Success,
        SubagentStatus::Failed => Tone::Danger,
        SubagentStatus::Cancelled | SubagentStatus::Interrupted => Tone::Neutral,
    }
}

pub(crate) fn format_metrics(sub: &SubagentRun, locale: Locale) -> String {
    let mut parts = Vec::new();
    if sub.usage.runtime_seconds > 0 {
        parts.push(format!("{}s", sub.usage.runtime_seconds));
    }
    if sub.tool_calls_count > 0 {
        parts.push(locale.format(
            "threads.subagent.tools_count",
            &[("count", &sub.tool_calls_count.to_string())],
        ));
    }
    if sub.usage.total_tokens > 0 {
        parts.push(format!(
            "{} tok",
            crate::skills::format_tokens(u32::try_from(sub.usage.total_tokens).unwrap_or(u32::MAX))
        ));
    }
    if let Some(usd) = sub.usage.cost_usd {
        parts.push(runs::format_money(usd));
    }
    parts.join(" · ")
}

fn model_badge_label(app: &SaioApp, index: usize, sub: &SubagentRun) -> String {
    let model_name = app.projects[index]
        .screens
        .threads
        .cached_providers
        .as_deref()
        .and_then(|list| providers::find_model(list, &sub.provider_id, &sub.model))
        .map(|m| m.display_name)
        .unwrap_or_else(|| sub.model.clone());
    if sub.is_profile_backed() && !sub.profile_name.is_empty() {
        format!("{} · {model_name}", sub.profile_name)
    } else {
        model_name
    }
}

pub(super) fn render_subagent_card(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    item_id: &str,
    subagent_id: &str,
    force_expanded: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let Some(sub) = app.projects[index]
        .screens
        .threads
        .cached_subagents
        .get(subagent_id)
        .cloned()
    else {
        return theme::notice(
            Tone::Neutral,
            locale.format("threads.subagent.export_card", &[("id", subagent_id)]),
            cx,
        )
        .into_any_element();
    };

    let fold_key = format!("subagent-card:{subagent_id}");
    let default_open = sub.status == SubagentStatus::Failed;
    let expanded = force_expanded
        || app.projects[index]
            .screens
            .threads
            .folds
            .get(&fold_key)
            .copied()
            .unwrap_or(default_open);

    let tone = subagent_tone(sub.status);
    let tc = theme::tone_colors(tone, cx);
    let active = sub.status.is_active();
    let status_label = locale
        .text(&format!("threads.subagent.status.{}", sub.status.key()))
        .to_owned();
    let access_label = locale
        .text(&format!("threads.subagent.access.{}", sub.access.key()))
        .to_owned();
    let model_label = model_badge_label(app, index, &sub);
    let metrics = format_metrics(&sub, locale);

    let r_fold = root.clone();
    let k_fold = fold_key.clone();
    let r_inspect = root.clone();
    let sid_inspect = sub.id.clone();
    let r_stop = root.clone();
    let tid_stop = thread.id.clone();
    let sid_stop = sub.id.clone();
    let card_sel = format!("subagent-card-{}", sub.id);

    // Latest streaming or completed output snippet for expanded inline preview.
    let live_output = app.projects[index]
        .screens
        .threads
        .cached_subagent_items
        .get(subagent_id)
        .and_then(|items| {
            items.iter().rev().find_map(|it| match &it.kind {
                ThreadItemKind::AgentMessage { text, .. } if !text.trim().is_empty() => {
                    Some(text.clone())
                }
                _ => None,
            })
        })
        .or_else(|| sub.result_summary.clone());

    v_flex()
        .debug_selector(move || card_sel.clone())
        .w_full()
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(if active { tc.border } else { s.border })
        .child(
            h_flex()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("subagent-toggle-{item_id}")))
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if force_expanded {
                                return;
                            }
                            if let Some(i) = app.entry_index(&r_fold) {
                                let entry = app.projects[i]
                                    .screens
                                    .threads
                                    .folds
                                    .entry(k_fold.clone())
                                    .or_insert(default_open);
                                *entry = !*entry;
                                cx.notify();
                            }
                        }))
                        .child(
                            Icon::new(if expanded {
                                theme::icon::CHEVRON_DOWN
                            } else {
                                theme::icon::CHEVRON_RIGHT
                            })
                            .xsmall()
                            .text_color(s.muted),
                        )
                        .child(if active {
                            Spinner::new().xsmall().into_any_element()
                        } else {
                            theme::status_dot(tone, cx).into_any_element()
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .truncate()
                                .child(sub.title.clone()),
                        )
                        .child(theme::mono_chip(model_label, cx))
                        .child(theme::tone_chip(
                            if sub.access == SubagentAccess::ReadWrite {
                                Tone::Warning
                            } else {
                                Tone::Neutral
                            },
                            access_label,
                            cx,
                        ))
                        .when(sub.workspace == SubagentWorkspace::Worktree, |row| {
                            row.child(theme::tone_chip(
                                Tone::Info,
                                locale
                                    .text("threads.subagent.workspace.worktree")
                                    .to_owned(),
                                cx,
                            ))
                        })
                        .when(sub.background, |row| {
                            row.child(theme::tone_chip(
                                Tone::Neutral,
                                locale.text("threads.subagent.background").to_owned(),
                                cx,
                            ))
                        })
                        .when(!metrics.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(s.muted)
                                    .flex_shrink_0()
                                    .child(metrics),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(theme::tone_chip(tone, status_label, cx))
                        .child(
                            Button::new(SharedString::from(format!("subagent-inspect-{}", sub.id)))
                                .ghost()
                                .xsmall()
                                .label(locale.text("threads.subagent.inspect").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_inspect) {
                                        app.projects[i]
                                            .screens
                                            .threads
                                            .focus_subagent(&sid_inspect);
                                        app.inspector_open = true;
                                        cx.notify();
                                    }
                                })),
                        )
                        .when(active, |row| {
                            row.child(
                                Button::new(SharedString::from(format!(
                                    "subagent-stop-{}",
                                    sub.id
                                )))
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::CLOSE)
                                .tooltip(locale.text("threads.subagent.stop").to_owned())
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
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
                                    },
                                )),
                            )
                        }),
                ),
        )
        .when(expanded, |col| {
            col.child(
                v_flex()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .gap(px(10.0))
                    .border_t_1()
                    .border_color(s.border)
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(s.muted)
                                    .child(locale.text("threads.subagent.task").to_owned()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .p(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(s.elevated)
                                    .text_xs()
                                    .text_color(s.secondary)
                                    .child(sub.task.clone()),
                            ),
                    )
                    .when_some(sub.worktree_branch.clone(), |inner, branch| {
                        inner.child(
                            h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(s.muted)
                                        .child(locale.text("threads.inspector.branch").to_owned()),
                                )
                                .child(theme::mono_chip(branch, cx)),
                        )
                    })
                    .when(!sub.changed_files.is_empty(), |inner| {
                        inner.child(
                            h_flex().items_center().flex_wrap().gap(px(4.0)).children(
                                sub.changed_files
                                    .iter()
                                    .take(12)
                                    .map(|path| theme::mono_chip(path.clone(), cx)),
                            ),
                        )
                    })
                    .when_some(sub.error_code.clone(), |inner, code| {
                        let key = format!("error.{code}");
                        let base = locale.text(&key);
                        let msg = match sub.error_detail.as_deref().filter(|d| !d.is_empty()) {
                            Some(d) => format!("{base} ({d})"),
                            None => base.to_owned(),
                        };
                        inner.child(theme::notice(Tone::Danger, msg, cx))
                    })
                    .when_some(live_output, |inner, output| {
                        inner.child(
                            v_flex()
                                .w_full()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.muted)
                                        .child(locale.text("threads.subagent.output").to_owned()),
                                )
                                .child(div().w_full().min_w_0().child(markdown::render(
                                    &format!("sub-preview-{}", sub.id),
                                    &output,
                                    false,
                                    locale,
                                    cx,
                                ))),
                        )
                    }),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_subagent_notification(
    app: &mut SaioApp,
    index: usize,
    item_id: &str,
    subagent_id: &str,
    title: &str,
    status: SubagentStatus,
    summary: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let tone = subagent_tone(status);
    let root = app.projects[index].root.clone();
    let sid = subagent_id.to_owned();
    let status_label = locale
        .text(&format!("threads.subagent.status.{}", status.key()))
        .to_owned();
    let heading = locale.format(
        "threads.subagent.wakeup_notice",
        &[("title", title), ("status", &status_label)],
    );

    let notice_sel = format!("subagent-notification-{subagent_id}");
    h_flex()
        .debug_selector(move || notice_sel.clone())
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(theme::WIDGET_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(theme::status_dot(tone, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .truncate()
                                .child(heading),
                        ),
                )
                .when(!summary.trim().is_empty(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .truncate()
                            .child(summary.to_owned()),
                    )
                }),
        )
        .child(
            Button::new(SharedString::from(format!("sub-wakeup-open-{item_id}")))
                .ghost()
                .xsmall()
                .label(locale.text("threads.subagent.inspect").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&root) {
                        app.projects[i].screens.threads.focus_subagent(&sid);
                        app.inspector_open = true;
                        cx.notify();
                    }
                })),
        )
        .into_any_element()
}

/// Live status bar shown right above the reply composer whenever one or more subagents
/// are actively running (either blocking the parent turn or running in the background).
pub(super) fn render_waiting_banner(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let state = &app.projects[index].screens.threads;
    let active: Vec<SubagentRun> = state
        .cached_subagent_order
        .iter()
        .filter_map(|id| state.cached_subagents.get(id))
        .filter(|sub| sub.status.is_active())
        .cloned()
        .collect();
    if active.is_empty() {
        return None;
    }

    let s = theme::surfaces(cx);
    let info = theme::tone_colors(Tone::Info, cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let label = if active.len() == 1 {
        let sub = &active[0];
        if sub.background && !thread.status.is_active() {
            locale.format(
                "threads.subagent.running_background_one",
                &[("title", &sub.title)],
            )
        } else {
            locale.format("threads.subagent.waiting_one", &[("title", &sub.title)])
        }
    } else {
        let count = active.len().to_string();
        if !thread.status.is_active() {
            locale.format(
                "threads.subagent.running_background_many",
                &[("count", &count)],
            )
        } else {
            locale.format("threads.subagent.waiting_many", &[("count", &count)])
        }
    };

    let first_id = active[0].id.clone();
    let r_open = root.clone();
    let r_stop = root.clone();
    let tid = thread.id.clone();

    Some(
        div()
            .w_full()
            .px(px(28.0))
            .pb(px(6.0))
            .flex()
            .justify_center()
            .child(
                h_flex()
                    .debug_selector(|| "thread-waiting-subagents-banner".into())
                    .w_full()
                    .max_w(px(theme::STREAM_MAX_WIDTH))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(info.border)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(Spinner::new().xsmall())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(s.text)
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(
                                Button::new("thread-subagent-banner-inspect")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("threads.subagent.inspect").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_open) {
                                            app.projects[i]
                                                .screens
                                                .threads
                                                .focus_subagent(&first_id);
                                            app.inspector_open = true;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("thread-subagent-banner-stop")
                                    .secondary()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .label(locale.text("threads.subagent.stop").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_stop)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Stop {
                                                thread_id: tid.clone(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element(),
    )
}
