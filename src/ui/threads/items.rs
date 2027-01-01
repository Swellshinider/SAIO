//! Rendering of individual thread stream items.

use super::approvals::{approval_reason_text, approval_target};
use super::*;
use crate::theme::px;
use crate::ui::activity::OUTPUT_MAX_HEIGHT;

fn render_tool_output(
    app: &mut SaioApp,
    index: usize,
    item: &ThreadItem,
    output: &str,
    search_match: bool,
    cx: &App,
) -> AnyElement {
    let state = &mut app.projects[index].screens.threads;
    let scroll = state
        .tool_output_scrolls
        .entry(item.id.clone())
        .or_default()
        .clone();
    if search_match && state.search_scroll_pending {
        let terms: Vec<_> = state
            .search_query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let lines: Vec<_> = output.split('\n').map(str::to_lowercase).collect();
        let line = lines
            .iter()
            .position(|line| terms.iter().all(|term| line.contains(term)))
            .or_else(|| {
                lines
                    .iter()
                    .position(|line| terms.iter().any(|term| line.contains(term)))
            });
        if let Some(line) = line {
            scroll.scroll_to_item(line);
        }
    }
    let s = theme::surfaces(cx);
    let area = v_flex()
        .id(SharedString::from(format!(
            "thread-tool-output-{}",
            item.id
        )))
        .debug_selector({
            let id = item.id.clone();
            move || format!("thread-tool-output-{id}")
        })
        .w_full()
        .max_h(px(OUTPUT_MAX_HEIGHT))
        .track_scroll(&scroll)
        .overflow_y_scroll()
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(s.elevated)
        .text_xs()
        .text_color(s.secondary)
        .children(output.split('\n').enumerate().map(|(line, text)| {
            let selector = format!("thread-tool-output-line-{}-{line}", item.id);
            div()
                .w_full()
                .flex_shrink_0()
                .debug_selector(move || selector.clone())
                .child(if text.is_empty() { " " } else { text }.to_owned())
        }));
    // The wheel over overflowing output does not also move the conversation.
    widgets::scroll_area(
        SharedString::from(format!("thread-tool-output-bounce-{}", item.id)),
        &scroll,
        area,
    )
    .w_full()
    .into_any_element()
}

pub(super) fn render_thread_item(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    item: &ThreadItem,
    force_expanded: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let fold_key = item.id.clone();
    let expanded = force_expanded
        || app.projects[index]
            .screens
            .threads
            .folds
            .get(&fold_key)
            .copied()
            .unwrap_or(false);

    match &item.kind {
        ThreadItemKind::OperatorMessage { text, attachments } => h_flex()
            .w_full()
            .justify_end()
            .child(
                v_flex()
                    .max_w(px(620.0))
                    .items_end()
                    .gap(px(6.0))
                    .when(!attachments.is_empty(), |col| {
                        let sel = format!("thread-op-attachments-{}", item.id);
                        col.child(
                            h_flex()
                                .debug_selector(move || sel.clone())
                                .flex_wrap()
                                .justify_end()
                                .gap(px(6.0))
                                .children(attachments.iter().map(|att| {
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(s.surface)
                                        .border_1()
                                        .border_color(s.border)
                                        .child(
                                            Icon::new(theme::icon::FILE)
                                                .xsmall()
                                                .text_color(s.muted),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(300.0))
                                                .text_xs()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(att.path.clone()),
                                        )
                                        .when(att.truncated, |chip| {
                                            chip.child(theme::tone_chip(
                                                Tone::Warning,
                                                locale.text("threads.files.truncated").to_owned(),
                                                cx,
                                            ))
                                        })
                                })),
                        )
                    })
                    .when(!text.trim().is_empty(), |col| {
                        col.child(
                            div()
                                .max_w(px(620.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .rounded(px(theme::CARD_RADIUS))
                                .bg(s.elevated)
                                .border_1()
                                .border_color(s.border_strong)
                                .text_sm()
                                .text_color(s.text)
                                .child(text.clone()),
                        )
                    }),
            )
            .into_any_element(),

        ThreadItemKind::AgentMessage { text, streaming } => {
            let copy_btn = (!*streaming && !text.trim().is_empty()).then(|| {
                let payload = text.clone();
                Button::new(SharedString::from(format!("thread-msg-copy-{}", item.id)))
                    .ghost()
                    .xsmall()
                    .icon(theme::icon::COPY)
                    .tooltip(locale.text("threads.copy_response").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
                        app.toasts
                            .push(app.locale.text("common.copied"), Tone::Success);
                        cx.notify();
                    }))
            });
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(Icon::new(theme::icon::ROBOT).xsmall().text_color(s.muted))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.secondary)
                                        .child(if thread.is_direct_chat() {
                                            app.projects[index]
                                                .screens
                                                .threads
                                                .cached_providers
                                                .as_deref()
                                                .and_then(|list| {
                                                    providers::find_model(
                                                        list,
                                                        &thread.provider_id,
                                                        thread.effective_model(),
                                                    )
                                                })
                                                .map(|m| m.display_name)
                                                .unwrap_or_else(|| {
                                                    thread.effective_model().to_owned()
                                                })
                                        } else {
                                            thread.profile_name.clone()
                                        }),
                                )
                                .when(*streaming, |row| row.child(Spinner::new().xsmall())),
                        )
                        .when_some(copy_btn, |row, btn| row.child(btn)),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pl(px(22.0))
                        .child(markdown::render(&item.id, text, false, locale, cx)),
                )
                .into_any_element()
        }

        ThreadItemKind::Reasoning { summary, streaming } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-reason-{}", item.id)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if force_expanded {
                                return;
                            }
                            if let Some(i) = app.entry_index(&r_fold) {
                                let entry = app.projects[i]
                                    .screens
                                    .threads
                                    .folds
                                    .entry(k.clone())
                                    .or_insert(false);
                                *entry = !*entry;
                                cx.notify();
                            }
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(if expanded {
                                        theme::icon::CHEVRON_DOWN
                                    } else {
                                        theme::icon::CHEVRON_RIGHT
                                    })
                                    .xsmall()
                                    .text_color(s.muted),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.secondary)
                                        .child(locale.text("threads.item.reasoning").to_owned()),
                                )
                                .when(*streaming, |row| row.child(Spinner::new().xsmall())),
                        ),
                )
                .when(expanded, |col| {
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px(px(14.0))
                            .pb(px(12.0))
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(s.border)
                            .child(markdown::render(
                                &format!("{}-reason", item.id),
                                summary,
                                true,
                                locale,
                                cx,
                            )),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::ToolCall {
            name,
            summary,
            input,
            output,
            state,
            ..
        } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            let tool_state = *state;
            let expanded = force_expanded
                || tool_call_expanded(
                    &app.projects[index].screens.threads.folds,
                    &fold_key,
                    tool_state,
                );
            let tone = match state {
                ToolItemState::Running => Tone::Info,
                ToolItemState::Done => Tone::Success,
                ToolItemState::Failed => Tone::Danger,
            };
            let state_text = locale
                .text(&format!("threads.tool.{}", state.key()))
                .to_owned();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-tool-{}", item.id)))
                        .debug_selector({
                            let id = item.id.clone();
                            move || format!("thread-tool-{id}")
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(|st| st.bg(s.hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if force_expanded {
                                return;
                            }
                            if let Some(i) = app.entry_index(&r_fold) {
                                toggle_tool_call_fold(
                                    &mut app.projects[i].screens.threads.folds,
                                    &k,
                                    tool_state,
                                );
                                cx.notify();
                            }
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(if expanded {
                                        theme::icon::CHEVRON_DOWN
                                    } else {
                                        theme::icon::CHEVRON_RIGHT
                                    })
                                    .xsmall()
                                    .text_color(s.muted),
                                )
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
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(*state == ToolItemState::Running, |row| {
                                    row.child(Spinner::new().xsmall())
                                })
                                .child(theme::tone_chip(tone, state_text, cx)),
                        ),
                )
                .when(expanded, |col| {
                    col.child(
                        v_flex()
                            .debug_selector({
                                let id = item.id.clone();
                                move || format!("thread-tool-details-{id}")
                            })
                            .w_full()
                            .px(px(14.0))
                            .py(px(10.0))
                            .gap(px(8.0))
                            .border_t_1()
                            .border_color(s.border)
                            .when(!input.is_empty(), |inner| {
                                inner.child(
                                    v_flex()
                                        .gap(px(4.0))
                                        .child(
                                            div().text_xs().text_color(s.muted).child(
                                                locale.text("threads.tool.input").to_owned(),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .p(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(s.elevated)
                                                .text_xs()
                                                .text_color(s.text)
                                                .child(input.clone()),
                                        ),
                                )
                            })
                            .when_some(output.clone(), |inner, out| {
                                inner.child(
                                    v_flex()
                                        .gap(px(4.0))
                                        .child(
                                            div().text_xs().text_color(s.muted).child(
                                                locale.text("threads.tool.output").to_owned(),
                                            ),
                                        )
                                        .child(render_tool_output(
                                            app,
                                            index,
                                            item,
                                            &out,
                                            force_expanded,
                                            cx,
                                        )),
                                )
                            }),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::FileChange { path, kind, diff } => {
            let r_fold = root.clone();
            let k = fold_key.clone();
            let kind_tone = match kind {
                FileChangeKind::Created => Tone::Success,
                FileChangeKind::Modified => Tone::Info,
                FileChangeKind::Deleted => Tone::Danger,
            };
            let kind_label = locale
                .text(&format!("threads.file.{}", kind.key()))
                .to_owned();
            let has_diff = diff.is_some();
            v_flex()
                .w_full()
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("thread-file-{}", item.id)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .when(has_diff, |el| {
                            el.cursor_pointer()
                                .hover(|st| st.bg(s.hover))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if force_expanded {
                                        return;
                                    }
                                    if let Some(i) = app.entry_index(&r_fold) {
                                        let entry = app.projects[i]
                                            .screens
                                            .threads
                                            .folds
                                            .entry(k.clone())
                                            .or_insert(false);
                                        *entry = !*entry;
                                        cx.notify();
                                    }
                                }))
                        })
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .when(has_diff, |row| {
                                    row.child(
                                        Icon::new(if expanded {
                                            theme::icon::CHEVRON_DOWN
                                        } else {
                                            theme::icon::CHEVRON_RIGHT
                                        })
                                        .xsmall()
                                        .text_color(s.muted),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(s.text)
                                        .truncate()
                                        .child(path.clone()),
                                ),
                        )
                        .child(theme::tone_chip(kind_tone, kind_label, cx)),
                )
                .when(expanded, |col| {
                    col.when_some(diff.clone(), |inner, diff_text| {
                        inner.child(
                            div()
                                .w_full()
                                .p(px(12.0))
                                .border_t_1()
                                .border_color(s.border)
                                .bg(s.elevated)
                                .text_xs()
                                .text_color(s.secondary)
                                .child(diff_text),
                        )
                    })
                })
                .into_any_element()
        }

        ThreadItemKind::Approval {
            request_id,
            action,
            description,
            status,
            reason,
            subagent_title,
            ..
        } => {
            let tone = match status {
                ThreadApprovalStatus::Pending => Tone::Warning,
                ThreadApprovalStatus::Approved => Tone::Success,
                ThreadApprovalStatus::Denied | ThreadApprovalStatus::PolicyDenied => Tone::Danger,
                ThreadApprovalStatus::Withdrawn => Tone::Neutral,
            };
            let tc = theme::tone_colors(tone, cx);
            let action_label = locale
                .text(&format!("threads.approval.action.{}", action.key()))
                .to_owned();
            let status_text = locale
                .text(&format!("threads.approval.status.{}", status.key()))
                .to_owned();
            let summary_target = approval_target(action);
            let reason_text = reason
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(|r| approval_reason_text(locale, r));
            let pending = *status == ThreadApprovalStatus::Pending;

            let r_deny = root.clone();
            let r_approve = root.clone();
            let tid_deny = thread.id.clone();
            let tid_approve = thread.id.clone();
            let req_deny = request_id.clone();
            let req_approve = request_id.clone();

            v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(theme::CARD_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(tc.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(theme::status_dot(tone, cx))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(action_label),
                                )
                                .when_some(subagent_title.as_deref(), |row, title| {
                                    row.child(theme::tone_chip(
                                        Tone::Info,
                                        locale.format(
                                            "threads.subagent.approval_badge",
                                            &[("title", title)],
                                        ),
                                        cx,
                                    ))
                                }),
                        )
                        .child(theme::tone_chip(tone, status_text, cx)),
                )
                .when(!summary_target.is_empty(), |col| {
                    col.child(theme::mono_chip(summary_target, cx))
                })
                .when(!description.is_empty(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(s.secondary)
                            .child(description.clone()),
                    )
                })
                .when_some(reason_text, |col, why| {
                    col.child(div().text_xs().text_color(tc.fg).child(why))
                })
                .when(pending, |col| {
                    col.child(
                        h_flex()
                            .w_full()
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(s.border)
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new(SharedString::from(format!("thread-deny-{}", item.id)))
                                    .secondary()
                                    .small()
                                    .label(locale.text("threads.approval.deny").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_deny)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Deny {
                                                thread_id: tid_deny.clone(),
                                                request_id: req_deny.clone(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "thread-approve-{}",
                                    item.id
                                )))
                                .primary()
                                .small()
                                .label(locale.text("threads.approval.approve").to_owned())
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_approve)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::Approve {
                                                thread_id: tid_approve.clone(),
                                                request_id: req_approve.clone(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                })
                .into_any_element()
        }

        ThreadItemKind::Error { code, detail } => {
            let key = format!("error.{code}");
            let base = locale.text(&key);
            let msg = match detail {
                Some(d) if !d.is_empty() => format!("{base} ({d})"),
                _ => base.to_owned(),
            };
            theme::notice(Tone::Danger, msg, cx).into_any_element()
        }

        ThreadItemKind::TurnSummary { usage, interrupted } => {
            let summary = turn_summary(locale, usage, *interrupted);
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .py(px(2.0))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .child(div().text_xs().text_color(s.muted).child(summary))
                .child(div().flex_1().h(px(1.0)).bg(s.border))
                .into_any_element()
        }

        ThreadItemKind::GitJob { .. } => {
            changes::render_job(app, index, thread, item, "stream", cx)
        }
        ThreadItemKind::RunCard { run_id } => run_card::render(app, index, &item.id, run_id, cx),
        ThreadItemKind::SubagentCard { subagent_id } => subagent_card::render_subagent_card(
            app,
            index,
            thread,
            &item.id,
            subagent_id,
            force_expanded,
            cx,
        ),
        ThreadItemKind::SubagentNotification {
            subagent_id,
            title,
            status,
            summary,
        } => subagent_card::render_subagent_notification(
            app,
            index,
            &item.id,
            subagent_id,
            title,
            *status,
            summary,
            cx,
        ),
        ThreadItemKind::PlanProposal {
            proposal_id,
            status,
            build_profile_id,
            ..
        } => plan_card::render(
            app,
            index,
            thread,
            &item.id,
            proposal_id,
            *status,
            build_profile_id.as_deref(),
            cx,
        ),
    }
}

/// The divider that closes a turn: what it used and what it cost.
pub(super) fn turn_summary(locale: Locale, usage: &ThreadUsage, interrupted: bool) -> String {
    // A turn stopped before the client reported anything did not cost zero.
    if interrupted && usage.total_tokens == 0 && usage.cost_usd.is_none() {
        return locale
            .text("threads.turn.interrupted_unreported")
            .to_owned();
    }
    let cost = match usage.cost_usd {
        Some(usd) => runs::format_money(usd),
        None => locale.text("threads.usage.cost_unavailable").to_owned(),
    };
    let tokens = usage.total_tokens.to_string();
    let key = if interrupted {
        "threads.turn.interrupted_summary"
    } else {
        "threads.turn.summary"
    };
    locale.format(key, &[("tokens", &tokens), ("cost", &cost)])
}
