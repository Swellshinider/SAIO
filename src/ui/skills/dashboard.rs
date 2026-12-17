//! The Token Footprint Dashboard and its budget simulation inputs.

use super::*;
use crate::theme::px;

pub(super) fn ensure_budget_inputs(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.skills_ui.budget_inputs.is_some() {
        return;
    }
    let b = app.skills_ui.budget_draft.clone();
    let target = cx
        .new(|cx| InputState::new(window, cx).default_value(b.target_tokens_per_agent.to_string()));
    let reference = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.reference_context_tokens.to_string())
    });
    let warn_pct = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.warning_threshold_percent.to_string())
    });
    let mut subs = Vec::new();
    macro_rules! bind_u32 {
        ($inp:expr, $field:ident, $step:expr, $range:expr) => {{
            subs.push(
                cx.subscribe_in(
                    &$inp,
                    window,
                    |app, inp, ev: &InputEvent, window, cx| match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                app.skills_ui.budget_draft.$field = v;
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                app.skills_ui.budget_draft.$field = v;
                            } else {
                                let canonical = app.skills_ui.budget_draft.$field.to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    },
                ),
            );
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    let cur = app.skills_ui.budget_draft.$field;
                    let next = widgets::step_u32(cur, action, $step, $range);
                    app.skills_ui.budget_draft.$field = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                },
            ));
        }};
    }
    bind_u32!(target, target_tokens_per_agent, 500, 100..=200_000);
    bind_u32!(
        reference,
        reference_context_tokens,
        16_000,
        4_000..=2_000_000
    );
    bind_u32!(warn_pct, warning_threshold_percent, 5, 10..=100);

    app.skills_ui.budget_inputs = Some(BudgetInputs {
        target,
        reference,
        warn_pct,
        _subs: subs,
    });
}

/// The fixed prompt text of a profile: runtime, its own instructions and the resolved reusable
/// instructions, as the agent editor counts them. Skills stay apart for the skills budget.
fn profile_base_tokens(breakdown: &skills::PromptTokenBreakdown, reusable_tokens: u32) -> u32 {
    breakdown
        .runtime_tokens
        .saturating_add(breakdown.instructions_tokens)
        .saturating_add(reusable_tokens)
}

pub(super) fn render_token_dashboard(
    app: &SaioApp,
    all_skills: &[Skill],
    budget: &SkillBudgetConfig,
    project_agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let enabled_count = all_skills.iter().filter(|sk| sk.enabled).count();
    let total_library_tokens: u32 = all_skills
        .iter()
        .filter(|sk| sk.enabled)
        .map(|sk| skills::stats_for_skill(sk).total_tokens)
        .fold(0, u32::saturating_add);
    let global_only = skills::resolve_for_role(all_skills, None);

    // Resolve simulated breakdown according to selected SimScope.
    let (sim_label, sim_instructions_tok, sim_resolved) = match &app.skills_ui.sim_scope {
        SimScope::GlobalOnly => (
            locale.text("skills.sim.global_only").to_owned(),
            0u32,
            global_only.clone(),
        ),
        SimScope::Role(role) => (
            locale.format("skills.sim.role", &[("role", role)]),
            0u32,
            skills::resolve_for_role(all_skills, Some(role)),
        ),
        SimScope::Profile(pid) => {
            if let Some(prof) = project_agents.iter().find(|p| &p.id == pid) {
                let breakdown = skills::profile_prompt_overhead(prof, all_skills, None);
                let reusable = match app.instructions() {
                    Ok(items) => {
                        crate::instructions::resolve_instructions(&items, prof, None).total_tokens
                    }
                    Err(_) => 0,
                };
                (
                    locale.format("skills.sim.agent", &[("name", &prof.name)]),
                    profile_base_tokens(&breakdown, reusable),
                    breakdown.resolved,
                )
            } else {
                (
                    locale.text("skills.sim.global_only").to_owned(),
                    0u32,
                    global_only.clone(),
                )
            }
        }
    };

    let sim_skills_tok = sim_resolved.total_tokens;
    let target = budget.target_tokens_per_agent.max(1);
    let tone = skills::budget_tone(sim_skills_tok, budget);
    let budget_pct = skills::percent_of(sim_skills_tok, target);
    let sim_total_tok = sim_skills_tok.saturating_add(sim_instructions_tok);
    let ctx_pct = skills::percent_of(sim_total_tok, budget.reference_context_tokens);
    let overflow = sim_skills_tok > target;

    // Sort segments largest-first for visual clarity.
    let mut by_size = sim_resolved.items.clone();
    by_size.sort_by_key(|a| std::cmp::Reverse(a.estimated_tokens));
    let bar_denom = (target.max(sim_skills_tok) as f32).max(1.0);
    let segments: Vec<(f32, Hsla)> = by_size
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();

    let app_handle = cx.entity().clone();
    let roles_for_menu: Vec<String> = app
        .roles()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.name)
        .collect();
    let agents_for_menu: Vec<(String, String)> = project_agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let cur_scope = app.skills_ui.sim_scope.clone();
    let sim_picker = Button::new("skills-sim-picker")
        .secondary()
        .xsmall()
        .label(format!(
            "{}: {}",
            locale.text("skills.sim.label"),
            sim_label
        ))
        .icon(theme::icon::CHEVRON_DOWN)
        .dropdown_menu(move |mut menu, _, _| {
            let h = app_handle.clone();
            menu = menu.item(
                PopupMenuItem::new(locale.text("skills.sim.global_only").to_owned())
                    .checked(cur_scope == SimScope::GlobalOnly)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.skills_ui.sim_scope = SimScope::GlobalOnly;
                            cx.notify();
                        });
                    }),
            );
            if !roles_for_menu.is_empty() {
                menu = menu.separator();
                menu = menu.label(locale.text("skills.sim.by_role").to_owned());
                for role in &roles_for_menu {
                    let h = app_handle.clone();
                    let r_owned = role.clone();
                    let checked = cur_scope == SimScope::Role(r_owned.clone());
                    menu = menu.item(
                        PopupMenuItem::new(locale.format("skills.sim.role", &[("role", role)]))
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    app.skills_ui.sim_scope = SimScope::Role(r_owned.clone());
                                    cx.notify();
                                });
                            }),
                    );
                }
            }
            if !agents_for_menu.is_empty() {
                menu = menu.separator();
                menu = menu.label(locale.text("skills.sim.project_agents").to_owned());
                for (aid, aname) in &agents_for_menu {
                    let h = app_handle.clone();
                    let id = aid.clone();
                    let checked = cur_scope == SimScope::Profile(id.clone());
                    menu = menu.item(PopupMenuItem::new(aname.clone()).checked(checked).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.skills_ui.sim_scope = SimScope::Profile(id.clone());
                                cx.notify();
                            });
                        },
                    ));
                }
            }
            menu
        });

    let kpi_box = |label: String, value: String, sub: String, highlight: Option<Tone>| {
        let val_color = highlight.map_or(s.text, |t| theme::tone_colors(t, cx).fg);
        v_flex()
            .flex_1()
            .min_w(px(140.0))
            .p(px(12.0))
            .gap(px(3.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border)
            .child(div().text_xs().text_color(s.muted).child(label))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(val_color)
                    .child(value),
            )
            .child(div().text_xs().text_color(s.secondary).child(sub))
    };

    let budget_open = app.skills_ui.budget_open;
    let budget_clone = budget.clone();
    let header = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("skills.tokens.dashboard_title").to_owned()),
                )
                .child(theme::badge(
                    tone,
                    format!(
                        "{} / {} tok ({:.0}%)",
                        skills::format_tokens(sim_skills_tok),
                        skills::format_tokens(target),
                        budget_pct
                    ),
                    cx,
                )),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(sim_picker)
                .child(
                    Button::new("skills-budget-toggle")
                        .debug_selector(|| "skills-budget-toggle".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::POLICY)
                        .label(locale.text("skills.budget.configure").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.skills_ui.budget_open = !app.skills_ui.budget_open;
                            if app.skills_ui.budget_open {
                                app.skills_ui.budget_draft = budget_clone.clone();
                                app.skills_ui.budget_inputs = None;
                            }
                            cx.notify();
                        })),
                ),
        );

    let kpis = h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_box(
            locale.text("skills.tokens.active_skills").to_owned(),
            format!("{enabled_count} / {}", all_skills.len()),
            locale.format(
                "skills.tokens.in_scope",
                &[("count", &sim_resolved.items.len().to_string())],
            ),
            None,
        ))
        .child(kpi_box(
            locale.text("skills.tokens.global_overhead").to_owned(),
            format!("{} tok", skills::format_tokens(global_only.total_tokens)),
            locale.format(
                "skills.tokens.global_count",
                &[("count", &global_only.items.len().to_string())],
            ),
            None,
        ))
        .child(kpi_box(
            locale.text("skills.tokens.simulated_load").to_owned(),
            format!("{} tok", skills::format_tokens(sim_skills_tok)),
            if sim_instructions_tok > 0 {
                locale.format(
                    "skills.tokens.with_instructions",
                    &[
                        ("base", &skills::format_tokens(sim_instructions_tok)),
                        ("total", &skills::format_tokens(sim_total_tok)),
                    ],
                )
            } else {
                locale.format(
                    "skills.tokens.context_share",
                    &[
                        ("pct", &format!("{ctx_pct:.2}")),
                        (
                            "ctx",
                            &skills::format_tokens(budget.reference_context_tokens),
                        ),
                    ],
                )
            },
            Some(tone),
        ))
        .child(kpi_box(
            locale.text("skills.tokens.library_total").to_owned(),
            format!("{} tok", skills::format_tokens(total_library_tokens)),
            locale.text("skills.tokens.estimate_note").to_owned(),
            None,
        ));

    // Legend pills for each slice in the stacked bar.
    let legend = if by_size.is_empty() {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("skills.tokens.none_in_scope").to_owned())
    } else {
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.0))
            .children(by_size.iter().enumerate().map(|(i, item)| {
                let pct = skills::percent_of(item.estimated_tokens, target);
                let sid = item.id.clone();
                h_flex()
                    .id(("skill-legend", i))
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .cursor_pointer()
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.open_detail(sid.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(theme::segment_color(i, cx))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(item.name.clone()),
                    )
                    .child(div().text_xs().text_color(s.muted).child(format!(
                        "{} tok ({pct:.0}%)",
                        skills::format_tokens(item.estimated_tokens)
                    )))
            }))
    };

    let budget_editor = budget_open.then(|| {
        let Some(inputs) = &app.skills_ui.budget_inputs else {
            return div();
        };
        v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(10.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border_strong)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                        locale.text("skills.budget.target").to_owned(),
                        None,
                        NumberInput::new(&inputs.target).small(),
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                        locale.text("skills.budget.reference").to_owned(),
                        None,
                        NumberInput::new(&inputs.reference).small(),
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(140.0)).child(widgets::field(
                        locale.text("skills.budget.warn_pct").to_owned(),
                        None,
                        NumberInput::new(&inputs.warn_pct).small(),
                        cx,
                    ))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("skills-budget-cancel")
                            .secondary()
                            .xsmall()
                            .label(locale.text("common.cancel").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.skills_ui.budget_open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("skills-budget-save")
                            .debug_selector(|| "skills-budget-save".into())
                            .primary()
                            .xsmall()
                            .label(locale.text("common.save").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                let draft = app.skills_ui.budget_draft.clone();
                                let saved = match &app.app_store {
                                    Some(store) => store.save_skill_budget(draft),
                                    None => Err(Error::Validation("app_db_unavailable")),
                                };
                                match saved {
                                    Ok(_) => {
                                        app.skills_ui.budget_open = false;
                                        app.toasts.push(
                                            app.locale.text("skills.budget.saved"),
                                            Tone::Success,
                                        );
                                    }
                                    Err(err) => {
                                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
    });

    let alert = if tone == Tone::Danger {
        Some(theme::notice(
            Tone::Danger,
            locale.text("skills.tokens.over_budget_hint").to_owned(),
            cx,
        ))
    } else if tone == Tone::Warning {
        Some(theme::notice(
            Tone::Warning,
            locale.text("skills.tokens.near_budget_hint").to_owned(),
            cx,
        ))
    } else {
        None
    };

    v_flex()
        .w_full()
        .p(px(16.0))
        .gap(px(12.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .child(header)
        .child(kpis)
        .child(theme::token_bar(&segments, 10.0, overflow, cx))
        .child(legend)
        .when_some(alert, |col, banner| col.child(banner))
        .when_some(budget_editor, |col, ed| col.child(ed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn profile_base_counts_runtime_instructions_and_reusable_with_saturation() {
        let breakdown = skills::PromptTokenBreakdown {
            runtime_tokens: 100,
            instructions_tokens: 20,
            skills_tokens: 500,
            ..Default::default()
        };
        // Skills are not part of Base, so the skills-only budget target is unchanged.
        assert_eq!(profile_base_tokens(&breakdown, 30), 150);
        let huge = skills::PromptTokenBreakdown {
            runtime_tokens: u32::MAX,
            instructions_tokens: 1,
            ..Default::default()
        };
        assert_eq!(profile_base_tokens(&huge, 1), u32::MAX);
    }
}
