//! The skill list: search, toolbar and skill cards.

use super::*;
use crate::theme::px;

fn ensure_search_input(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.search_input.is_some() {
        return;
    }
    let placeholder = app.locale.text("skills.search_placeholder").to_owned();
    let initial = app.skills_ui.search.clone();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe_in(&input, window, |app, inp, ev: &InputEvent, _, cx| {
        if matches!(ev, InputEvent::Change) {
            app.skills_ui.search = inp.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.skills_ui.search_input = Some((input, sub));
}

pub(super) fn render_list(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_search_input(app, window, cx);
    if app.skills_ui.budget_open {
        ensure_budget_inputs(app, window, cx);
    }

    let locale = app.locale;
    let s = theme::surfaces(cx);
    let skills_res = app.skills();
    let budget = app.skill_budget();
    let project_agents = current_project_agents(app);

    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skills-templates-btn")
                .debug_selector(|| "skills-templates-btn".into())
                .secondary()
                .small()
                .label(locale.text("skills.templates").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_templates();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-import-btn")
                .debug_selector(|| "skills-import-btn".into())
                .secondary()
                .small()
                .label(locale.text("skills.import").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_import();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-new-btn")
                .debug_selector(|| "skills-new-btn".into())
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(locale.text("skills.new").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_new();
                    cx.notify();
                })),
        )
        .into_any_element();

    let body: AnyElement = match skills_res {
        Err(err) => theme::notice(Tone::Danger, error_text(locale, &err), cx).into_any_element(),
        Ok(all_skills) => {
            let dashboard = render_token_dashboard(app, &all_skills, &budget, &project_agents, cx);
            let toolbar = render_toolbar(app, &all_skills, cx);

            let query = app.skills_ui.search.trim().to_ascii_lowercase();
            let filter = app.skills_ui.filter;
            let sort = app.skills_ui.sort;

            let mut visible: Vec<(Skill, SkillTokenStats)> = all_skills
                .iter()
                .filter(|sk| match filter {
                    Filter::All => true,
                    Filter::Enabled => sk.enabled,
                    Filter::Global => matches!(sk.activation, SkillActivation::Global),
                    Filter::ByRole => matches!(sk.activation, SkillActivation::ByRole { .. }),
                    Filter::Assigned => matches!(sk.activation, SkillActivation::Assigned),
                    Filter::Disabled => !sk.enabled,
                })
                .filter(|sk| {
                    if query.is_empty() {
                        return true;
                    }
                    sk.name.to_ascii_lowercase().contains(&query)
                        || sk.description.to_ascii_lowercase().contains(&query)
                        || sk.category.to_ascii_lowercase().contains(&query)
                        || sk
                            .tags
                            .iter()
                            .any(|t| t.to_ascii_lowercase().contains(&query))
                })
                .map(|sk| {
                    let st = skills::stats_for_skill(sk);
                    (sk.clone(), st)
                })
                .collect();

            match sort {
                SortBy::Priority => visible.sort_by(|a, b| {
                    a.0.priority
                        .cmp(&b.0.priority)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::TokensDesc => visible.sort_by(|a, b| {
                    b.1.total_tokens
                        .cmp(&a.1.total_tokens)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::TokensAsc => visible.sort_by(|a, b| {
                    a.1.total_tokens
                        .cmp(&b.1.total_tokens)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::Name => visible.sort_by_key(|a| a.0.name.to_lowercase()),
                SortBy::Updated => visible.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at)),
            }

            let list_content: AnyElement = if all_skills.is_empty() {
                theme::empty_state(
                    theme::icon::SKILLS,
                    locale.text("skills.empty_title").to_owned(),
                    locale.text("skills.empty_hint").to_owned(),
                    Some(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("skills-empty-templates")
                                    .secondary()
                                    .small()
                                    .label(locale.text("skills.browse_templates").to_owned())
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.skills_ui.open_templates();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("skills-empty-new")
                                    .primary()
                                    .small()
                                    .icon(theme::icon::PLUS)
                                    .label(locale.text("skills.new").to_owned())
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.skills_ui.open_new();
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    ),
                    cx,
                )
                .into_any_element()
            } else if visible.is_empty() {
                theme::notice(
                    Tone::Neutral,
                    locale.text("skills.no_matches").to_owned(),
                    cx,
                )
                .into_any_element()
            } else {
                let avail = theme::viewport_width(window, cx);
                let cols = theme::grid_columns((avail - 320.0).max(340.0), 360.0, 14.0);
                let mut rows = v_flex().w_full().gap(px(14.0));
                for chunk in visible.chunks(cols) {
                    let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                    for (skill, stats) in chunk {
                        row = row.child(render_skill_card(skill, *stats, &budget, locale, cx));
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(div().flex_1().min_w_0());
                    }
                    rows = rows.child(row);
                }
                rows.into_any_element()
            };

            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(dashboard)
                .child(toolbar)
                .child(list_content)
                .into_any_element()
        }
    };

    let _ = s;
    theme::page(
        locale.text("skills.title").to_owned(),
        Some(locale.text("skills.subtitle").to_owned().into()),
        Some(header_actions),
        body,
        cx,
    )
    .into_any_element()
}

fn render_toolbar(app: &SaioApp, all_skills: &[Skill], cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let active_filter = app.skills_ui.filter;
    let active_sort = app.skills_ui.sort;

    let search_box = if let Some((input, _)) = &app.skills_ui.search_input {
        h_flex()
            .w(px(240.0))
            .h(px(30.0))
            .px(px(8.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border_strong)
            .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(input).xsmall().appearance(false).bordered(false)),
            )
    } else {
        div()
    };

    let pills =
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .children(Filter::ALL.into_iter().map(|flt| {
                let selected = active_filter == flt;
                let count = match flt {
                    Filter::All => all_skills.len(),
                    Filter::Enabled => all_skills.iter().filter(|sk| sk.enabled).count(),
                    Filter::Global => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::Global))
                        .count(),
                    Filter::ByRole => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::ByRole { .. }))
                        .count(),
                    Filter::Assigned => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::Assigned))
                        .count(),
                    Filter::Disabled => all_skills.iter().filter(|sk| !sk.enabled).count(),
                };
                h_flex()
                    .id(SharedString::from(format!("skills-filter-{flt:?}")))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .gap(px(5.0))
                    .items_center()
                    .cursor_pointer()
                    .bg(if selected {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.filter = flt;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if selected {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected { s.text } else { s.secondary })
                            .child(locale.text(flt.key()).to_owned()),
                    )
                    .child(div().text_xs().text_color(s.muted).child(count.to_string()))
            }));

    let app_handle = cx.entity().clone();
    let sort_btn = Button::new("skills-sort-btn")
        .secondary()
        .xsmall()
        .label(format!(
            "{}: {}",
            locale.text("skills.sort.label"),
            locale.text(active_sort.key())
        ))
        .icon(theme::icon::CHEVRON_DOWN)
        .dropdown_menu(move |mut menu, _, _| {
            for opt in SortBy::ALL {
                let h = app_handle.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale.text(opt.key()).to_owned())
                        .checked(active_sort == opt)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.skills_ui.sort = opt;
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });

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
                .gap(px(10.0))
                .child(search_box)
                .child(pills),
        )
        .child(sort_btn)
}

fn render_skill_card(
    skill: &Skill,
    stats: SkillTokenStats,
    budget: &SkillBudgetConfig,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let sid_open = skill.id.clone();
    let sid_toggle = skill.id.clone();
    let sid_edit = skill.clone();
    let sid_copy = skill.clone();
    let enabled = skill.enabled;

    let target = budget.target_tokens_per_agent.max(1);
    let share = (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0);
    let pct = skills::percent_of(stats.total_tokens, target);
    let bar_color = theme::tone_colors(stats.weight.tone(), cx).fg;

    let mut card = v_flex()
        .id(SharedString::from(format!("skill-card-{}", skill.id)))
        .flex_1()
        .min_w_0()
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .when(!enabled, |el| el.opacity(0.68));

    // Top row: clickable title + toggle switch.
    card = card.child(
        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(
                v_flex()
                    .id(SharedString::from(format!("skill-open-{}", skill.id)))
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.open_detail(sid_open.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .truncate()
                            .child(skill.name.clone()),
                    )
                    .when(!skill.description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(s.secondary)
                                .truncate()
                                .child(skill.description.clone()),
                        )
                    }),
            )
            .child(widgets::toggle_switch(
                SharedString::from(format!("skill-toggle-{}", skill.id)),
                "",
                enabled,
                false,
                cx.listener(move |app, next: &bool, _, cx| {
                    let res = match &app.app_store {
                        Some(store) => store.set_skill_enabled(&sid_toggle, *next),
                        None => Err(Error::Validation("app_db_unavailable")),
                    };
                    if let Err(err) = res {
                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    }
                    cx.notify();
                }),
            )),
    );

    // Badges row: activation + category + priority.
    let mut badges = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(activation_badge(skill, locale, cx));
    if !skill.category.is_empty() {
        badges = badges.child(theme::chip(skill.category.clone(), cx));
    }
    if skill.priority != 0 {
        badges = badges.child(theme::mono_chip(format!("p{}", skill.priority), cx));
    }
    card = card.child(badges);

    // Token meter block: visual bar + exact estimated count & budget share.
    card = card.child(
        v_flex()
            .w_full()
            .gap(px(5.0))
            .p(px(9.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(weight_badge(stats, locale, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(format!("{pct:.0}% · {}L", stats.lines)),
                    ),
            )
            .child(theme::token_bar(
                &[(share, bar_color)],
                5.0,
                pct > 100.0,
                cx,
            )),
    );

    // Tags + footer quick actions.
    let tags_row = h_flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .gap(px(4.0))
        .children(skill.tags.iter().take(4).map(|tag| {
            div()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(s.elevated)
                .text_xs()
                .text_color(s.muted)
                .child(format!("#{tag}"))
        }));

    card = card.child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(tags_row)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Button::new(SharedString::from(format!("skill-copy-md-{}", skill.id)))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::COPY)
                            .tooltip(locale.text("skills.copy_md").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let md = skills::export_skill_markdown(&sid_copy);
                                cx.write_to_clipboard(ClipboardItem::new_string(md));
                                app.toasts
                                    .push(app.locale.text("skills.copied_md"), Tone::Success);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("skill-edit-{}", skill.id)))
                            .ghost()
                            .xsmall()
                            .label(locale.text("common.edit").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.skills_ui.open_edit(&sid_edit);
                                cx.notify();
                            })),
                    ),
            ),
    );

    card
}
