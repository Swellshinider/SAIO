//! What a run waits for: approvals and questions.

use super::*;
use crate::theme::px;

pub(super) fn render_approvals(
    app: &SaioApp,
    index: usize,
    run: &Run,
    all: &[Approval],
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let approvals = all;
    if approvals.is_empty() {
        return Vec::new();
    }

    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let events: &[RunEvent] = app.projects[index]
        .screens
        .runs
        .data
        .as_ref()
        .filter(|d| d.shown_id() == Some(run.id.as_str()))
        .map_or(&[], |d| d.events.as_slice());
    let mut cards = Vec::with_capacity(approvals.len());

    for approval in approvals.iter().cloned() {
        let action = lookup(locale, "runs.approval", approval.action.key());
        let heading = match &approval.node_id {
            Some(node) => locale.format(
                "runs.approvals.for_node",
                &[("action", &action), ("node", &logs::plain(node))],
            ),
            None => action,
        };
        let subject = build_approval_subject(locale, run, events, &approval);

        let mut header_row = h_flex()
            .items_center()
            .gap(px(6.0))
            .child(Icon::new(theme::icon::WARNING).small().text_color(warn.fg))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(warn.fg)
                    .child(locale.text("runs.approvals.title").to_owned()),
            );
        if let Some(badge) = subject.step_badge {
            let badge_id = format!("runs-approval-step-{}", approval.id);
            header_row = header_row.child(
                div()
                    .debug_selector(move || badge_id.clone())
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .text_xs()
                    .text_color(s.secondary)
                    .child(badge),
            );
        }

        let mut card = v_flex()
            .w_full()
            .p(px(16.0))
            .gap(px(10.0))
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(warn.border)
            .child(header_row)
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child(heading),
            );

        if let Some(branch) = &approval.branch {
            let text = locale.format("runs.approvals.branch", &[("branch", &logs::plain(branch))]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(at) = &approval.expires_at {
            let text = locale.format("runs.approvals.expires", &[("at", &minute(at))]);
            card = card.child(div().text_xs().text_color(s.secondary).child(text));
        }
        if let Some(pr_title) = subject.pr_title {
            card = card.child(div().text_sm().text_color(s.secondary).child(pr_title));
        }
        if let Some(step_line) = subject.step_line {
            card = card.child(div().text_sm().text_color(s.secondary).child(step_line));
        }
        for (label, text) in subject.publication {
            let test_id = format!("runs-publication-{}", approval.id);
            card = card.child(
                v_flex()
                    .debug_selector(move || test_id.clone())
                    .w_full()
                    .gap(px(2.0))
                    .child(div().text_xs().text_color(s.muted).child(label))
                    .child(
                        div()
                            .w_full()
                            .max_h(px(APPROVAL_HEIGHT))
                            .p(px(8.0))
                            .rounded(px(theme::WIDGET_RADIUS))
                            .bg(s.elevated)
                            .text_xs()
                            .text_color(s.text)
                            .overflow_y_scrollbar()
                            .child(text),
                    ),
            );
        }
        if let Some(note) = subject.next_step_note {
            let note_id = format!("runs-approval-next-{}", approval.id);
            card = card.child(
                div()
                    .debug_selector(move || note_id.clone())
                    .text_xs()
                    .text_color(s.muted)
                    .child(note),
            );
        }
        if approval.action == ApprovalAction::ReviewConflict {
            let hint = locale.text("runs.conflict.review_hint").to_owned();
            card = card
                .child(div().text_xs().text_color(s.secondary).child(hint))
                .child(super::conflict::render_changes(
                    app, index, run, &approval, root, locale, cx,
                ));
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

        if approval.action == ApprovalAction::ResolveFileConflict {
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
                            .debug_selector({
                                let id = format!("replace-{}", approval.id);
                                move || id
                            })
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
                            .debug_selector({
                                let id = format!("keep-both-{}", approval.id);
                                move || id
                            })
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
                            .debug_selector({
                                let id = format!("keep-cur-{}", approval.id);
                                move || id
                            })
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
        } else {
            card = card.child(
                h_flex()
                    .pt(px(4.0))
                    .gap(px(8.0))
                    .child(
                        Button::new(ElementId::Name(format!("approve-{}", approval.id).into()))
                            .debug_selector({
                                let id = format!("approve-{}", approval.id);
                                move || id
                            })
                            .primary()
                            .small()
                            .disabled(!allowed)
                            .label(approve_button_label(locale, approval.action))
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
                            .debug_selector({
                                let id = format!("reject-{}", approval.id);
                                move || id
                            })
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
