//! What a run waits for: approvals and questions.

use super::*;
use crate::theme::px;

pub(super) fn render_approvals(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let data = app.projects[index].screens.runs.data.as_ref().unwrap();
    let mut approvals: Vec<Approval> = data
        .approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .cloned()
        .collect();
    for node in run.nodes.iter().filter(|node| {
        node.status == NodeStatus::Blocked
            && node.failure.as_deref() == Some("approval_rejected")
            && crate::run::revision::can_request(run, &node.node_id)
    }) {
        if let Some(approval) = data
            .approvals
            .iter()
            .filter(|approval| {
                approval.status == ApprovalStatus::Rejected
                    && approval.action == ApprovalAction::Gate
                    && approval.node_id.as_deref() == Some(node.node_id.as_str())
            })
            .max_by(|a, b| a.requested_at.cmp(&b.requested_at))
        {
            approvals.push(approval.clone());
        }
    }
    if approvals.is_empty() {
        return Vec::new();
    }

    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let mut cards = Vec::with_capacity(approvals.len());

    for approval in approvals {
        let rejected = approval.status == ApprovalStatus::Rejected;
        let action = lookup(locale, "runs.approval", approval.action.key());
        let heading = match &approval.node_id {
            Some(node) => locale.format(
                "runs.approvals.for_node",
                &[("action", &action), ("node", node)],
            ),
            None => action,
        };
        let subject = build_approval_subject(locale, run, &approval);

        let mut card = v_flex()
            .w_full()
            .p(px(16.0))
            .gap(px(10.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(Icon::new(theme::icon::WARNING).small().text_color(warn.fg))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(warn.fg)
                            .child(locale.text("runs.approvals.title").to_owned()),
                    ),
            )
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child(heading),
            );

        if let Some(branch) = &approval.branch {
            let text = locale.format("runs.approvals.branch", &[("branch", branch)]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(at) = &approval.expires_at
            && !rejected
        {
            let text = locale.format("runs.approvals.expires", &[("at", &minute(at))]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(pr_title) = subject.pr_title {
            card = card.child(div().text_sm().text_color(s.secondary).child(pr_title));
        }
        if let Some(step_line) = subject.step_line {
            card = card.child(div().text_sm().text_color(s.secondary).child(step_line));
        }

        if !subject.blocks.is_empty() || subject.no_output.is_some() {
            let mut scroll_body = v_flex().w_full().gap(px(8.0)).p(px(10.0));
            for block in subject.blocks {
                match block {
                    ApprovalBlock::Plan {
                        heading,
                        summary,
                        items,
                        more_items,
                    } => {
                        scroll_body = scroll_body.child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        );
                        if let Some(summary) = summary {
                            scroll_body = scroll_body
                                .child(div().text_sm().text_color(s.secondary).child(summary));
                        }
                        for item in items {
                            let open = app.projects[index]
                                .screens
                                .runs
                                .fold_open(&item.fold_key, true);
                            let root_fold = root.to_path_buf();
                            let key_fold = item.fold_key.clone();
                            let mut fold = v_flex()
                                .w_full()
                                .rounded(px(theme::WIDGET_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .p(px(8.0))
                                .gap(px(6.0))
                                .child(
                                    h_flex()
                                        .id(ElementId::Name(
                                            format!("fold-{}", item.fold_key).into(),
                                        ))
                                        .items_center()
                                        .gap(px(6.0))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(idx) = app.entry_index(&root_fold) {
                                                app.projects[idx]
                                                    .screens
                                                    .runs
                                                    .toggle_fold(key_fold.clone(), true);
                                                cx.notify();
                                            }
                                        }))
                                        .child(
                                            Icon::new(if open {
                                                theme::icon::CHEVRON_DOWN
                                            } else {
                                                theme::icon::CHEVRON_RIGHT
                                            })
                                            .xsmall()
                                            .text_color(s.muted),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(s.text)
                                                .truncate()
                                                .child(item.title),
                                        ),
                                );
                            if open {
                                fold = fold.child(
                                    div()
                                        .pl(px(18.0))
                                        .text_xs()
                                        .text_color(s.secondary)
                                        .child(item.description),
                                );
                                if let Some(note) = item.cut_note {
                                    fold = fold.child(
                                        div()
                                            .pl(px(18.0))
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(note),
                                    );
                                }
                                if let Some(paths_line) = item.paths_line {
                                    fold = fold.child(
                                        div()
                                            .pl(px(18.0))
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(paths_line),
                                    );
                                }
                            }
                            scroll_body = scroll_body.child(fold);
                        }
                        if let Some(more) = more_items {
                            scroll_body =
                                scroll_body.child(div().text_xs().text_color(s.muted).child(more));
                        }
                    }
                    ApprovalBlock::RawReport {
                        node_heading,
                        fold_key,
                        raw_label,
                        raw_text,
                    } => {
                        // Folded by default: raw JSON is neither parsed nor drawn until opened.
                        let open = app.projects[index].screens.runs.fold_open(&fold_key, false);
                        let root_fold = root.to_path_buf();
                        let key_fold = fold_key.clone();
                        let mut fold = v_flex()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(node_heading),
                            )
                            .child(
                                h_flex()
                                    .id(ElementId::Name(format!("raw-{fold_key}").into()))
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(idx) = app.entry_index(&root_fold) {
                                            app.projects[idx]
                                                .screens
                                                .runs
                                                .toggle_fold(key_fold.clone(), false);
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        Icon::new(if open {
                                            theme::icon::CHEVRON_DOWN
                                        } else {
                                            theme::icon::CHEVRON_RIGHT
                                        })
                                        .xsmall()
                                        .text_color(s.muted),
                                    )
                                    .child(
                                        div().text_xs().text_color(s.secondary).child(raw_label),
                                    ),
                            );
                        if open {
                            let (lines, cut) = format_raw_report_lines(&raw_text);
                            let mut box_el = v_flex()
                                .w_full()
                                .p(px(8.0))
                                .rounded(px(theme::WIDGET_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.secondary)
                                .gap(px(2.0));
                            for line in lines {
                                box_el = box_el.child(div().child(line));
                            }
                            if cut {
                                box_el =
                                    box_el.child(div().text_color(s.muted).child(
                                        locale.text("runs.approvals.report_cut").to_owned(),
                                    ));
                            }
                            fold = fold.child(box_el);
                        }
                        scroll_body = scroll_body.child(fold);
                    }
                    ApprovalBlock::MoreReports(text) => {
                        scroll_body =
                            scroll_body.child(div().text_xs().text_color(s.muted).child(text));
                    }
                }
            }
            if let Some(no_output) = subject.no_output {
                scroll_body =
                    scroll_body.child(div().text_xs().text_color(s.muted).child(no_output));
            }
            card = card.child(
                div()
                    .w_full()
                    .max_h(px(APPROVAL_HEIGHT))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .overflow_y_scrollbar()
                    .child(scroll_body),
            );
        }

        if let Some(budget_used) = subject.budget_used {
            card = card.child(div().text_xs().text_color(s.secondary).child(budget_used));
        }

        // Approve & Reject buttons always come AFTER the subject preview.
        let allowed = can_decide(run, &approval);
        let root_ok = root.to_path_buf();
        let root_no = root.to_path_buf();
        let ap_ok = approval.id.clone();
        let ap_no = approval.id.clone();

        if !rejected && approval.action == ApprovalAction::ResolveFileConflict {
            let r_rep = root.to_path_buf();
            let r_keep = root.to_path_buf();
            let r_both = root.to_path_buf();
            let ap_rep = approval.id.clone();
            let ap_keep = approval.id.clone();
            let ap_both = approval.id.clone();
            card = card.child(
                h_flex()
                    .pt(px(4.0))
                    .gap(px(8.0))
                    .child(
                        Button::new(ElementId::Name(format!("replace-{}", approval.id).into()))
                            .danger()
                            .small()
                            .disabled(!allowed)
                            .label(locale.text("runs.file.replace").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &r_rep,
                                    Act::Send(Command::ResolveFileConflict {
                                        approval_id: ap_rep.clone(),
                                        resolution: FileConflictResolution::Replace,
                                    }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(ElementId::Name(format!("keep-both-{}", approval.id).into()))
                            .primary()
                            .small()
                            .disabled(!allowed)
                            .label(locale.text("runs.file.keep_both").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &r_both,
                                    Act::Send(Command::ResolveFileConflict {
                                        approval_id: ap_both.clone(),
                                        resolution: FileConflictResolution::KeepBoth,
                                    }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(ElementId::Name(format!("keep-cur-{}", approval.id).into()))
                            .outline()
                            .small()
                            .disabled(!allowed)
                            .label(locale.text("runs.file.keep_current").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &r_keep,
                                    Act::Send(Command::ResolveFileConflict {
                                        approval_id: ap_keep.clone(),
                                        resolution: FileConflictResolution::KeepCurrent,
                                    }),
                                    cx,
                                );
                            })),
                    ),
            );
        } else if !rejected {
            card = card.child(
                h_flex()
                    .pt(px(4.0))
                    .gap(px(8.0))
                    .child(
                        Button::new(ElementId::Name(format!("approve-{}", approval.id).into()))
                            .primary()
                            .small()
                            .disabled(!allowed)
                            .label(locale.text("runs.action.approve").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &root_ok,
                                    Act::Send(Command::Approve(ap_ok.clone())),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(ElementId::Name(format!("reject-{}", approval.id).into()))
                            .danger()
                            .small()
                            .disabled(!allowed)
                            .label(locale.text("runs.action.reject").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &root_no,
                                    Act::Send(Command::Reject(ap_no.clone())),
                                    cx,
                                );
                            })),
                    ),
            );
        } else if let Some(node) = &approval.node_id {
            let root_retry = root.to_path_buf();
            let run_id = run.id.clone();
            let node_id = node.clone();
            card = card
                .child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(locale.text("runs.approvals.rejected_hint").to_owned()),
                )
                .child(
                    Button::new(ElementId::Name(
                        format!("rejected-gate-retry-{}", approval.id).into(),
                    ))
                    .debug_selector(|| "rejected-gate-retry".into())
                    .secondary()
                    .small()
                    .label(locale.text("runs.action.retry").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        dispatch_act(
                            app,
                            &root_retry,
                            Act::Send(Command::Retry {
                                run: run_id.clone(),
                                node: node_id.clone(),
                            }),
                            cx,
                        );
                    })),
                );
        }

        if let Some(node) = &approval.node_id {
            card = card.child(crate::ui::plan_revision::render_run(
                app, index, run, node, cx,
            ));
        }
        cards.push(card.into_any_element());
    }

    cards
}

/// What an agent asked, in the warning tone like an approval, with a box for the answer. The
/// question is the agent's text: drawn as plain labels, cleaned and bounded, never as Markdown.
pub(super) fn render_questions(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let runs = &app.projects[index].screens.runs;
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let danger = theme::tone_colors(Tone::Danger, cx);
    let mut cards = Vec::new();

    for node in run
        .nodes
        .iter()
        .filter(|node| node.status == NodeStatus::AwaitingAnswer)
    {
        for (i, instance) in node.agent_instances.iter().enumerate() {
            let Some(question) = instance.question.as_deref() else {
                continue;
            };
            let target = QuestionTarget {
                instance: i as u32,
                round: node.round,
                question: instance.question_id,
            };
            let key = (run.id.clone(), node.node_id.clone(), target);
            let draft = runs.answers.get(&key).cloned().unwrap_or_default();
            let too_long = draft.trim().chars().count() > report::MAX_ANSWER;
            let ready = is_live(run) && !draft.trim().is_empty() && !too_long;

            let inst_num = (target.instance + 1).to_string();
            let for_instance = locale.format(
                "runs.questions.for_instance",
                &[("node", &node.node_id), ("instance", &inst_num)],
            );

            // A line at a time: `plain` turns a line break into a space.
            let mut q_lines = v_flex().w_full().gap(px(4.0)).p(px(10.0));
            for line in question.lines() {
                q_lines =
                    q_lines.child(div().text_sm().text_color(s.text).child(logs::plain(line)));
            }

            let mut card = theme::composer_card(cx)
                .border_color(warn.border)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(theme::status_dot(Tone::Warning, cx))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(warn.fg)
                                        .child(locale.text("runs.questions.title").to_owned()),
                                ),
                        )
                        .child(div().text_xs().text_color(s.muted).child(for_instance)),
                )
                .child(
                    div()
                        .w_full()
                        .max_h(px(200.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .overflow_y_scrollbar()
                        .child(q_lines),
                );

            if let Some((input_entity, _)) = runs.answer_inputs.get(&key) {
                card = card.child(Textarea::new(input_entity));
            }

            if too_long {
                let max = report::MAX_ANSWER.to_string();
                let text = locale.format("runs.questions.too_long", &[("max", &max)]);
                card = card.child(div().text_xs().text_color(danger.fg).child(text));
            }

            let root_ans = root.to_path_buf();
            let root_dec = root.to_path_buf();
            let run_id_ans = run.id.clone();
            let run_id_dec = run.id.clone();
            let node_id_ans = node.node_id.clone();
            let node_id_dec = node.node_id.clone();
            let key_ans = key.clone();

            card = card.child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        Button::new(ElementId::Name(
                            format!(
                                "answer-{}-{}-{}",
                                node.node_id, target.instance, target.question
                            )
                            .into(),
                        ))
                        .primary()
                        .small()
                        .disabled(!ready)
                        .label(locale.text("runs.action.answer").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let text = app
                                .entry_index(&root_ans)
                                .and_then(|idx| {
                                    app.projects[idx].screens.runs.answers.get(&key_ans)
                                })
                                .map(|s| s.trim().to_owned())
                                .unwrap_or_default();
                            if text.is_empty() || text.chars().count() > report::MAX_ANSWER {
                                return;
                            }
                            dispatch_act(
                                app,
                                &root_ans,
                                Act::Send(Command::Answer {
                                    run: run_id_ans.clone(),
                                    node: node_id_ans.clone(),
                                    target,
                                    text,
                                }),
                                cx,
                            );
                        })),
                    )
                    .child(
                        Button::new(ElementId::Name(
                            format!(
                                "decline-{}-{}-{}",
                                node.node_id, target.instance, target.question
                            )
                            .into(),
                        ))
                        .outline()
                        .small()
                        .disabled(!is_live(run))
                        .label(locale.text("runs.action.decline").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            dispatch_act(
                                app,
                                &root_dec,
                                Act::Send(Command::Decline {
                                    run: run_id_dec.clone(),
                                    node: node_id_dec.clone(),
                                    target,
                                }),
                                cx,
                            );
                        })),
                    ),
            );

            cards.push(card.into_any_element());
        }
    }

    cards
}

/// Renders Step Over, Continue, and optional Send real once controls when a run is paused at a breakpoint.
pub(super) fn render_breakpoint_card(
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if !is_live(run) {
        return None;
    }
    let paused_node = run.debug.paused_at_node.clone()?;
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let run_id_step = run.id.clone();
    let run_id_cont = run.id.clone();
    let run_id_real = run.id.clone();
    let node_real = paused_node.clone();
    let root_step = root.to_path_buf();
    let root_cont = root.to_path_buf();
    let root_real = root.to_path_buf();
    let simulate_on = run.debug.simulate_external;
    let real_armed = run.debug.real_once_node.as_deref() == Some(paused_node.as_str());

    Some(
        v_flex()
            .w_full()
            .p(px(14.0))
            .gap(px(10.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(Icon::new(theme::icon::WARNING).small().text_color(warn.fg))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(warn.fg)
                            .child(
                                locale.format("runs.debug.paused_title", &[("node", &paused_node)]),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(s.secondary)
                    .child(locale.text("runs.debug.paused_body").to_owned()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        Button::new("runs-debug-step-over")
                            .primary()
                            .small()
                            .label(locale.text("runs.debug.step_over").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &root_step,
                                    Act::Send(Command::DebugStepOver(run_id_step.clone())),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("runs-debug-continue")
                            .secondary()
                            .small()
                            .label(locale.text("runs.debug.continue").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &root_cont,
                                    Act::Send(Command::DebugContinue(run_id_cont.clone())),
                                    cx,
                                );
                            })),
                    )
                    .when(simulate_on, |row| {
                        row.child(
                            Button::new("runs-debug-send-real-once")
                                .ghost()
                                .small()
                                .disabled(real_armed)
                                .label(if real_armed {
                                    locale.text("runs.debug.real_once_armed").to_owned()
                                } else {
                                    locale.text("runs.debug.send_real_once").to_owned()
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    dispatch_act(
                                        app,
                                        &root_real,
                                        Act::Send(Command::DebugSendRealOnce {
                                            run: run_id_real.clone(),
                                            node: node_real.clone(),
                                        }),
                                        cx,
                                    );
                                })),
                        )
                    }),
            )
            .into_any_element(),
    )
}
