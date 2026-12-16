//! The create/edit form with the live token meter.

use super::*;
use crate::theme::px;

fn ensure_form_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.form_inputs.is_some() {
        return;
    }
    let f = &app.skills_ui.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description = cx.new(|cx| InputState::new(window, cx).default_value(f.description.clone()));
    let category = cx.new(|cx| InputState::new(window, cx).default_value(f.category.clone()));
    let tags = cx.new(|cx| InputState::new(window, cx).default_value(f.tags.clone()));
    let custom_roles =
        cx.new(|cx| InputState::new(window, cx).default_value(f.custom_roles.clone()));
    let priority = cx.new(|cx| InputState::new(window, cx).default_value(f.priority.to_string()));
    let content = cx.new(|cx| TextareaState::new(window, cx).default_value(f.content.clone()));

    let mut subs = Vec::new();
    macro_rules! bind_str {
        ($inp:expr, $field:ident) => {{
            subs.push(
                cx.subscribe_in(&$inp, window, |app, inp, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        app.skills_ui.form.$field = inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }),
            );
        }};
    }
    bind_str!(name, name);
    bind_str!(description, description);
    bind_str!(category, category);
    bind_str!(tags, tags);
    bind_str!(custom_roles, custom_roles);
    bind_str!(content, content);

    subs.push(cx.subscribe_in(
        &priority,
        window,
        |app, inp, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                if let Ok(v) = inp.read(cx).value().trim().parse::<i32>() {
                    app.skills_ui.form.priority = v.clamp(-100, 1000);
                    cx.notify();
                }
            }
            InputEvent::Blur => {
                let raw = inp.read(cx).value().to_string();
                if let Ok(v) = raw.trim().parse::<i32>() {
                    app.skills_ui.form.priority = v.clamp(-100, 1000);
                } else {
                    let canonical = app.skills_ui.form.priority.to_string();
                    inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                }
                cx.notify();
            }
            _ => {}
        },
    ));
    subs.push(cx.subscribe_in(
        &priority,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            let cur = app.skills_ui.form.priority;
            let next = match action {
                gpui_kit::component::input::StepAction::Increment => cur.saturating_add(5),
                gpui_kit::component::input::StepAction::Decrement => cur.saturating_sub(5),
            }
            .clamp(-100, 1000);
            app.skills_ui.form.priority = next;
            inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
            cx.notify();
        },
    ));

    app.skills_ui.form_inputs = Some(FormInputs {
        name,
        description,
        category,
        tags,
        custom_roles,
        priority,
        content,
        _subs: subs,
    });
}

pub(super) fn render_form(
    app: &mut SaioApp,
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_form_inputs(app, window, cx);
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let budget = app.skill_budget();
    let existing_skills = app.skills().unwrap_or_default();

    let Some(inputs) = &app.skills_ui.form_inputs else {
        return div().into_any_element();
    };
    let f = &app.skills_ui.form;
    let stats = f.stats();
    let mode = f.activation_mode;
    let preview_md = f.preview_markdown;
    let content_preview = f.content.clone();
    let selected_roles = f.selected_roles.clone();

    // Calculate live global overhead delta if saving as Global.
    let current_global_tok: u32 = existing_skills
        .iter()
        .filter(|sk| sk.enabled && matches!(sk.activation, SkillActivation::Global))
        .map(|sk| skills::stats_for_skill(sk).total_tokens)
        .fold(0, u32::saturating_add);
    let prev_self_global = edit
        .as_deref()
        .and_then(|eid| existing_skills.iter().find(|sk| sk.id == eid))
        .filter(|sk| sk.enabled && matches!(sk.activation, SkillActivation::Global))
        .map_or(0, |sk| skills::stats_for_skill(sk).total_tokens);
    let next_self_global = if mode == 0 { stats.total_tokens } else { 0 };
    let projected_global_tok = current_global_tok
        .saturating_sub(prev_self_global)
        .saturating_add(next_self_global);

    let edit_cancel = edit.clone();
    let edit_save = edit.clone();
    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skill-form-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(id) = edit_cancel.clone() {
                        app.skills_ui.open_detail(id);
                    } else {
                        app.skills_ui.open_list();
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-form-save")
                .debug_selector(|| "skill-form-save".into())
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let input = app.skills_ui.form.to_input();
                    let res = match (&app.app_store, edit_save.as_deref()) {
                        (Some(store), Some(id)) => store.update_skill(id, input),
                        (Some(store), None) => store.create_skill(input, SkillChange::Created),
                        (None, _) => Err(Error::Validation("app_db_unavailable")),
                    };
                    match res {
                        Ok(saved) => {
                            app.skills_ui.open_detail(saved.id);
                            app.toasts
                                .push(app.locale.text("skills.saved"), Tone::Success);
                        }
                        Err(err) => {
                            app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                        }
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    let activation_buttons = h_flex().flex_wrap().gap(px(6.0)).children(
        [
            (0usize, "skills.activation.global"),
            (1usize, "skills.activation.by_role"),
            (2usize, "skills.activation.assigned"),
        ]
        .into_iter()
        .map(|(idx, key)| {
            let active = mode == idx;
            Button::new(SharedString::from(format!("skill-act-{idx}")))
                .small()
                .label(locale.text(key).to_owned())
                .when(active, |b| b.primary())
                .when(!active, |b| b.secondary())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.form.activation_mode = idx;
                    cx.notify();
                }))
        }),
    );

    let configured_roles: Vec<String> = app
        .roles()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.name)
        .collect();
    let roles_picker = (mode == 1).then(|| {
        v_flex()
            .w_full()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .when(!configured_roles.is_empty(), |col| {
                col.child(h_flex().w_full().flex_wrap().gap(px(10.0)).children(
                    configured_roles.into_iter().enumerate().map(|(i, role)| {
                        let checked = selected_roles.iter().any(|r| r.eq_ignore_ascii_case(&role));
                        let role_owned = role.clone();
                        widgets::checkbox(
                            ("skill-role-cb", i),
                            role,
                            checked,
                            cx.listener(move |app, next: &bool, _, cx| {
                                let list = &mut app.skills_ui.form.selected_roles;
                                list.retain(|r| !r.eq_ignore_ascii_case(&role_owned));
                                if *next {
                                    list.push(role_owned.clone());
                                }
                                cx.notify();
                            }),
                        )
                    }),
                ))
            })
            .child(widgets::field(
                locale.text("skills.custom_roles").to_owned(),
                Some(locale.text("skills.custom_roles_hint").to_owned().into()),
                Input::new(&inputs.custom_roles).small(),
                cx,
            ))
    });

    let form_left = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(theme::section(
            locale.text("skills.section.identity").to_owned(),
            None,
            v_flex()
                .w_full()
                .gap(px(12.0))
                .child(widgets::field(
                    locale.text("skills.name").to_owned(),
                    None,
                    Input::new(&inputs.name).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("skills.description").to_owned(),
                    Some(locale.text("skills.description_hint").to_owned().into()),
                    Input::new(&inputs.description).small(),
                    cx,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                            locale.text("skills.category").to_owned(),
                            None,
                            Input::new(&inputs.category).small(),
                            cx,
                        )))
                        .child(div().flex_1().min_w(px(180.0)).child(widgets::field(
                            locale.text("skills.tags").to_owned(),
                            None,
                            Input::new(&inputs.tags).small(),
                            cx,
                        )))
                        .child(div().w(px(130.0)).child(widgets::field(
                            locale.text("skills.priority").to_owned(),
                            None,
                            NumberInput::new(&inputs.priority).small(),
                            cx,
                        ))),
                ),
            cx,
        ))
        .child(theme::section(
            locale.text("skills.section.activation").to_owned(),
            Some(locale.text("skills.activation_hint").to_owned().into()),
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(activation_buttons)
                .when_some(roles_picker, |col, rp| col.child(rp)),
            cx,
        ))
        .child(theme::section(
            locale.text("skills.content").to_owned(),
            Some(locale.text("skills.content_hint").to_owned().into()),
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(
                            Button::new("skill-tab-write")
                                .xsmall()
                                .label(locale.text("skills.tab.write").to_owned())
                                .when(!preview_md, |b| b.primary())
                                .when(preview_md, |b| b.secondary())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.skills_ui.form.preview_markdown = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("skill-tab-preview")
                                .xsmall()
                                .label(locale.text("skills.tab.preview").to_owned())
                                .when(preview_md, |b| b.primary())
                                .when(!preview_md, |b| b.secondary())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.skills_ui.form.preview_markdown = true;
                                    cx.notify();
                                })),
                        ),
                )
                .child(if preview_md {
                    div()
                        .w_full()
                        .min_h(px(220.0))
                        .p(px(12.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .child(markdown::render(
                            "skill-form-preview",
                            &content_preview,
                            false,
                            locale,
                            cx,
                        ))
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .min_h(px(220.0))
                        .child(Textarea::new(&inputs.content).h(px(260.0)))
                        .into_any_element()
                }),
            cx,
        ));

    // Right live token meter sidebar.
    let target = budget.target_tokens_per_agent.max(1);
    let pct_budget = skills::percent_of(stats.total_tokens, target);
    let pct_ctx = skills::percent_of(stats.total_tokens, budget.reference_context_tokens);
    let bar_frac = (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0);
    let bar_color = theme::tone_colors(stats.weight.tone(), cx).fg;
    let delta: i64 = i64::from(projected_global_tok) - i64::from(current_global_tok);
    let delta_str = if delta > 0 {
        format!("+{}", skills::format_tokens(delta as u32))
    } else if delta < 0 {
        format!("-{}", skills::format_tokens((-delta) as u32))
    } else {
        "±0".to_owned()
    };

    let live_meter = theme::section(
        locale.text("skills.tokens.live_title").to_owned(),
        Some(locale.text("skills.tokens.estimate_note").to_owned().into()),
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(24.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bar_color)
                            .child(format!("{} tok", skills::format_tokens(stats.total_tokens))),
                    )
                    .child(weight_badge(stats, locale, cx)),
            )
            .child(theme::token_bar(
                &[(bar_frac, bar_color)],
                8.0,
                pct_budget > 100.0,
                cx,
            ))
            .child(div().text_xs().text_color(s.secondary).child(locale.format(
                "skills.tokens.budget_share",
                &[
                    ("pct", &format!("{pct_budget:.1}")),
                    ("target", &skills::format_tokens(target)),
                    ("ctx_pct", &format!("{pct_ctx:.2}")),
                ],
            )))
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(6.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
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
            )
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(4.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(locale.text("skills.tokens.global_impact").to_owned()),
                    )
                    .child(div().text_xs().text_color(s.secondary).child(format!(
                        "{} → {} tok ({delta_str})",
                        skills::format_tokens(current_global_tok),
                        skills::format_tokens(projected_global_tok)
                    ))),
            )
            .when(stats.chars > MAX_SINGLE_SKILL_CHARS, |col| {
                col.child(theme::notice(
                    Tone::Danger,
                    locale.text("error.skill_content_too_long").to_owned(),
                    cx,
                ))
            }),
        cx,
    );

    let wide = theme::viewport_width(window, cx) >= SPLIT_WIDTH;
    let body = if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(theme::SECTION_GAP))
            .child(div().flex_1().min_w_0().child(form_left))
            .child(div().w(px(310.0)).flex_shrink_0().child(live_meter))
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(live_meter)
            .child(form_left)
    };

    let title = locale
        .text(if edit.is_some() {
            "skills.edit_title"
        } else {
            "skills.new"
        })
        .to_owned();

    theme::page(title, None, Some(actions), body, cx).into_any_element()
}
