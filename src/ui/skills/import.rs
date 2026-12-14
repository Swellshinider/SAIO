//! Starter templates and `SKILL.md` import.

use super::*;
use crate::theme::px;

pub(super) fn render_templates(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let templates = skills::starter_templates(locale);
    let existing = app.skills().unwrap_or_default();

    let mut list = v_flex().w_full().gap(px(12.0));
    for tpl in templates {
        let already = existing
            .iter()
            .any(|sk| sk.name.eq_ignore_ascii_case(&tpl.input.name));
        let input_add = tpl.input.clone();
        let preview_skill = Skill {
            id: tpl.id.into(),
            name: tpl.input.name.clone(),
            description: tpl.input.description.clone(),
            category: tpl.input.category.clone(),
            tags: tpl.input.tags.clone(),
            content: tpl.input.content.clone(),
            activation: tpl.input.activation.clone(),
            enabled: true,
            priority: tpl.input.priority,
            version: 1,
            created_at: String::new(),
            updated_at: String::new(),
            versions: Vec::new(),
        };
        list = list.child(
            v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(theme::CARD_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(tpl.input.name.clone()),
                                )
                                .child(activation_badge(&preview_skill, locale, cx))
                                .child(weight_badge(tpl.stats, locale, cx)),
                        )
                        .child(
                            Button::new(SharedString::from(format!("skill-tpl-add-{}", tpl.id)))
                                .debug_selector(move || format!("skill-tpl-add-{}", tpl.id))
                                .small()
                                .when(!already, |b| b.primary())
                                .when(already, |b| b.secondary())
                                .label(
                                    locale
                                        .text(if already {
                                            "skills.tpl_add_again"
                                        } else {
                                            "skills.tpl_add"
                                        })
                                        .to_owned(),
                                )
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let res = match &app.app_store {
                                        Some(store) => store
                                            .create_skill(input_add.clone(), SkillChange::Created),
                                        None => Err(Error::Validation("app_db_unavailable")),
                                    };
                                    match res {
                                        Ok(_) => {
                                            app.toasts.push(
                                                app.locale.text("skills.tpl_added"),
                                                Tone::Success,
                                            );
                                        }
                                        Err(err) => {
                                            app.toasts
                                                .push(error_text(app.locale, &err), Tone::Danger);
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(tpl.input.description.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(s.secondary)
                        .child(tpl.input.content.clone()),
                ),
        );
    }

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            Button::new("skills-tpl-back")
                .ghost()
                .small()
                .icon(theme::icon::ARROW_LEFT)
                .label(locale.text("common.back").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_list();
                    cx.notify();
                })),
        )
        .child(list);

    theme::page(
        locale.text("skills.templates").to_owned(),
        Some(locale.text("skills.templates_hint").to_owned().into()),
        None,
        body,
        cx,
    )
    .into_any_element()
}

// ---- Import SKILL.md -------------------------------------------------------

fn ensure_import_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.import_inputs.is_some() {
        return;
    }
    let initial = app.skills_ui.import_text.clone();
    let markdown = cx.new(|cx| TextareaState::new(window, cx).default_value(initial));
    let sub = cx.subscribe_in(&markdown, window, |app, inp, ev: &InputEvent, _, cx| {
        if matches!(ev, InputEvent::Change) {
            app.skills_ui.import_text = inp.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.skills_ui.import_inputs = Some(ImportInputs {
        markdown,
        _subs: vec![sub],
    });
}

pub(super) fn render_import(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_import_inputs(app, window, cx);
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let Some(inputs) = &app.skills_ui.import_inputs else {
        return div().into_any_element();
    };
    let parsed = skills::parse_skill_markdown(
        &app.skills_ui.import_text,
        app.skills_ui.import_filename.as_deref(),
    );
    let can_import = parsed.is_ok();

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skills-import-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_list();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-import-confirm")
                .debug_selector(|| "skills-import-confirm".into())
                .primary()
                .small()
                .disabled(!can_import)
                .label(locale.text("skills.import_confirm").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    let parsed = skills::parse_skill_markdown(
                        &app.skills_ui.import_text,
                        app.skills_ui.import_filename.as_deref(),
                    );
                    let res = parsed.and_then(|input| match &app.app_store {
                        Some(store) => store.create_skill(input, SkillChange::Imported),
                        None => Err(Error::Validation("app_db_unavailable")),
                    });
                    match res {
                        Ok(saved) => {
                            app.skills_ui.open_detail(saved.id);
                            app.toasts
                                .push(app.locale.text("skills.imported"), Tone::Success);
                        }
                        Err(err) => {
                            app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                        }
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    let preview_card = match &parsed {
        Ok(input) => {
            let stats = skills::skill_token_stats(&input.name, &input.description, &input.content);
            let dummy = Skill {
                id: "preview".into(),
                name: input.name.clone(),
                description: input.description.clone(),
                category: input.category.clone(),
                tags: input.tags.clone(),
                content: input.content.clone(),
                activation: input.activation.clone(),
                enabled: true,
                priority: input.priority,
                version: 1,
                created_at: String::new(),
                updated_at: String::new(),
                versions: Vec::new(),
            };
            theme::section(
                locale.text("skills.import_preview").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(input.name.clone()),
                            )
                            .child(activation_badge(&dummy, locale, cx))
                            .child(weight_badge(stats, locale, cx)),
                    )
                    .when(!input.description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(s.secondary)
                                .child(input.description.clone()),
                        )
                    }),
                cx,
            )
            .into_any_element()
        }
        Err(_) if app.skills_ui.import_text.trim().is_empty() => theme::notice(
            Tone::Neutral,
            locale.text("skills.import_empty_hint").to_owned(),
            cx,
        )
        .into_any_element(),
        Err(err) => theme::notice(Tone::Warning, error_text(locale, err), cx).into_any_element(),
    };

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("skills-import-file")
                        .secondary()
                        .small()
                        .icon(theme::icon::FOLDER_OPEN)
                        .label(locale.text("skills.import_choose_file").to_owned())
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.prompt_import_skill_file(window, cx);
                        })),
                )
                .when_some(app.skills_ui.import_filename.clone(), |row, fname| {
                    row.child(theme::mono_chip(fname, cx))
                }),
        )
        .child(theme::section(
            locale.text("skills.import_paste").to_owned(),
            Some(locale.text("skills.import_paste_hint").to_owned().into()),
            Textarea::new(&inputs.markdown).h(px(240.0)),
            cx,
        ))
        .child(preview_card);

    theme::page(
        locale.text("skills.import").to_owned(),
        Some(locale.text("skills.import_subtitle").to_owned().into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}
