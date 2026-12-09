//! The read-only skill detail.

use super::*;

pub(super) fn render_detail(
    app: &mut SaioApp,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let budget = app.skill_budget();
    let skill_res = match &app.app_store {
        Some(store) => store.skill(id),
        None => Err(Error::Validation("app_db_unavailable")),
    };
    let skill = match skill_res {
        Ok(sk) => sk,
        Err(err) => {
            return theme::page(
                locale.text("skills.title").to_owned(),
                None,
                None,
                theme::notice(Tone::Danger, error_text(locale, &err), cx),
                cx,
            )
            .into_any_element();
        }
    };

    let stats = skills::stats_for_skill(&skill);
    let target = budget.target_tokens_per_agent.max(1);
    let pct_budget = skills::percent_of(stats.total_tokens, target);
    let pct_ctx = skills::percent_of(stats.total_tokens, budget.reference_context_tokens);
    let confirming_delete = app.skills_ui.confirm_delete.as_deref() == Some(skill.id.as_str());

    let sk_edit = skill.clone();
    let sk_dup = skill.clone();
    let sk_copy = skill.clone();
    let sk_export = skill.clone();
    let sk_toggle_id = skill.id.clone();
    let sk_del_id = skill.id.clone();
    let sk_confirm_id = skill.id.clone();
    let enabled = skill.enabled;

    let actions = h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            Button::new("skill-detail-copy")
                .secondary()
                .small()
                .icon(theme::icon::COPY)
                .label(locale.text("skills.copy_md").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let md = skills::export_skill_markdown(&sk_copy);
                    cx.write_to_clipboard(ClipboardItem::new_string(md));
                    app.toasts
                        .push(app.locale.text("skills.copied_md"), Tone::Success);
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-export")
                .secondary()
                .small()
                .label(locale.text("skills.export_md").to_owned())
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.prompt_export_skill_file(&sk_export, window, cx);
                })),
        )
        .child(
            Button::new("skill-detail-duplicate")
                .secondary()
                .small()
                .label(locale.text("skills.duplicate").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.open_duplicate(&sk_dup, app.locale);
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-toggle")
                .secondary()
                .small()
                .label(
                    locale
                        .text(if enabled {
                            "common.disable"
                        } else {
                            "common.enable"
                        })
                        .to_owned(),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let res = match &app.app_store {
                        Some(store) => store.set_skill_enabled(&sk_toggle_id, !enabled),
                        None => Err(Error::Validation("app_db_unavailable")),
                    };
                    if let Err(err) = res {
                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.open_edit(&sk_edit);
                    cx.notify();
                })),
        )
        .into_any_element();

    let token_card = theme::section(
        locale.text("skills.tokens.breakdown").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(weight_badge(stats, locale, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(format!("{pct_budget:.1}% · {pct_ctx:.2}% ctx")),
                    ),
            )
            .child(theme::token_bar(
                &[(
                    (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0),
                    theme::tone_colors(stats.weight.tone(), cx).fg,
                )],
                8.0,
                pct_budget > 100.0,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(16.0))
                    .child(metric_pair(
                        locale.text("skills.tokens.body"),
                        &format!("{} tok", skills::format_tokens(stats.body_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.wrapper"),
                        &format!("{} tok", skills::format_tokens(stats.wrapper_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.chars"),
                        &format!("{} / {MAX_SINGLE_SKILL_CHARS}", stats.chars),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.lines"),
                        &stats.lines.to_string(),
                        cx,
                    )),
            ),
        cx,
    );

    let meta_card = theme::section(
        locale.text("skills.metadata").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(activation_badge(&skill, locale, cx))
                    .when(!skill.category.is_empty(), |row| {
                        row.child(theme::chip(skill.category.clone(), cx))
                    })
                    .child(theme::mono_chip(format!("v{}", skill.version), cx))
                    .child(theme::mono_chip(
                        format!("{} {}", locale.text("skills.priority"), skill.priority),
                        cx,
                    )),
            )
            .when(!skill.description.is_empty(), |col| {
                col.child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(skill.description.clone()),
                )
            })
            .when(!skill.tags.is_empty(), |col| {
                col.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(skill.tags.iter().map(|t| theme::chip(format!("#{t}"), cx))),
                )
            }),
        cx,
    );

    let content_card = theme::section(
        locale.text("skills.content").to_owned(),
        None,
        div()
            .w_full()
            .p(px(12.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .child(markdown::render(
                &format!("skill-md-{}", skill.id),
                &skill.content,
                false,
                locale,
                cx,
            )),
        cx,
    );

    let versions_card = theme::section(
        locale.text("skills.versions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(4.0))
            .children(skill.versions.iter().rev().enumerate().map(|(i, v)| {
                h_flex()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(if i % 2 == 0 {
                        s.elevated
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .items_center()
                    .gap(px(14.0))
                    .child(theme::mono_chip(format!("v{}", v.version), cx))
                    .child(
                        div()
                            .w(px(120.0))
                            .text_xs()
                            .text_color(s.muted)
                            .child(short_date(&v.created_at)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(s.secondary)
                            .truncate()
                            .child(v.actor.clone()),
                    )
                    .child(
                        div().text_xs().text_color(s.text).child(
                            locale
                                .text(&format!("skills.change.{}", v.change.key()))
                                .to_owned(),
                        ),
                    )
            })),
        cx,
    );

    let danger_row = if confirming_delete {
        h_flex()
            .w_full()
            .p(px(12.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(theme::tone_colors(Tone::Danger, cx).bg)
            .border_1()
            .border_color(theme::tone_colors(Tone::Danger, cx).border)
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme::tone_colors(Tone::Danger, cx).fg)
                    .child(locale.text("skills.delete_confirm").to_owned()),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        Button::new("skill-delete-cancel")
                            .secondary()
                            .xsmall()
                            .label(locale.text("common.cancel").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.skills_ui.confirm_delete = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("skill-delete-confirm")
                            .debug_selector(|| "skill-delete-confirm".into())
                            .danger()
                            .xsmall()
                            .label(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let res = match &app.app_store {
                                    Some(store) => store.delete_skill(&sk_confirm_id),
                                    None => Err(Error::Validation("app_db_unavailable")),
                                };
                                match res {
                                    Ok(()) => {
                                        app.skills_ui.open_list();
                                        app.toasts
                                            .push(app.locale.text("skills.deleted"), Tone::Success);
                                    }
                                    Err(err) => {
                                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
    } else {
        h_flex().w_full().justify_end().child(
            Button::new("skill-delete-ask")
                .debug_selector(|| "skill-delete-ask".into())
                .ghost()
                .small()
                .icon(theme::icon::TRASH)
                .label(locale.text("common.delete").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.confirm_delete = Some(sk_del_id.clone());
                    cx.notify();
                })),
        )
    };

    let wide = f32::from(window.viewport_size().width) >= SPLIT_WIDTH;
    let top_row = if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(theme::SECTION_GAP))
            .child(div().flex_1().min_w_0().child(meta_card))
            .child(div().flex_1().min_w_0().child(token_card))
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(meta_card)
            .child(token_card)
    };

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("skill-detail-back")
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(locale.text("common.back").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.skills_ui.open_list();
                            cx.notify();
                        })),
                )
                .child(theme::badge(
                    if skill.enabled {
                        Tone::Success
                    } else {
                        Tone::Neutral
                    },
                    locale
                        .text(if skill.enabled {
                            "common.enabled"
                        } else {
                            "common.disabled"
                        })
                        .to_owned(),
                    cx,
                )),
        )
        .child(top_row)
        .child(content_card)
        .child(versions_card)
        .child(danger_row);

    theme::page(
        skill.name.clone(),
        Some(locale.text("skills.detail_subtitle").to_owned().into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}

pub(super) fn metric_pair(label: &str, value: &str, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .gap(px(2.0))
        .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.text)
                .child(value.to_owned()),
        )
}
