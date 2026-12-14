//! Inspector overview tab with metadata rows and budget meters.

use super::guide_stage::default_extend_delta;
use super::*;
use crate::theme::px;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_thread_overview(
    thread: &Thread,
    profile: Option<&AgentProfile>,
    policy: Option<&ToolPolicy>,
    linked_task: Option<&Task>,
    all_skills: &[Skill],
    all_instructions: &[crate::model::AgentInstruction],
    skill_budget: &SkillBudgetConfig,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let cost_display = match thread.usage.cost_usd {
        Some(usd) => format!(
            "{} / {}",
            runs::format_money(usd),
            runs::format_money(thread.budget.max_cost_usd)
        ),
        None => locale.text("threads.usage.cost_unavailable").to_owned(),
    };
    let cost_pct = thread
        .usage
        .cost_usd
        .map_or(0.0, |c| ratio_pct(c, thread.budget.max_cost_usd));
    let turns_pct = ratio_pct(
        f64::from(thread.usage.turns),
        f64::from(thread.budget.max_turns),
    );
    let tokens_pct = ratio_pct(
        thread.usage.total_tokens as f64,
        thread.budget.max_total_tokens as f64,
    );
    let max_secs = u64::from(thread.budget.max_runtime_minutes).saturating_mul(60);
    let time_pct = ratio_pct(thread.usage.runtime_seconds as f64, max_secs as f64);

    let r_ext = root.to_path_buf();
    let tid = thread.id.clone();
    let extend_dim = thread
        .budget
        .exhausted
        .or_else(|| thread.budget.hard_exceeded(&thread.usage))
        .unwrap_or(BudgetDimension::Turns);
    let delta = default_extend_delta(extend_dim);
    let resolved_skills = profile
        .map(|p| crate::skills::resolve_skills(all_skills, p, Some(&thread.skill_overrides)));
    let skills_card = resolved_skills.map(|resolved| {
        let target = skill_budget.target_tokens_per_agent.max(1);
        let denom = (target.max(resolved.total_tokens) as f32).max(1.0);
        let segs: Vec<(f32, Hsla)> = resolved
            .items
            .iter()
            .enumerate()
            .map(|(i, sk)| {
                (
                    sk.estimated_tokens as f32 / denom,
                    theme::segment_color(i, cx),
                )
            })
            .collect();
        let tone = crate::skills::budget_tone(resolved.total_tokens, skill_budget);
        v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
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
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(locale.text("threads.inspector.skills").to_owned()),
                    )
                    .child(theme::badge(
                        tone,
                        format!(
                            "{} tok",
                            crate::skills::format_tokens(resolved.total_tokens)
                        ),
                        cx,
                    )),
            )
            .child(theme::token_bar(
                &segs,
                6.0,
                resolved.total_tokens > target,
                cx,
            ))
            .when(resolved.items.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("agents.skills_none_active").to_owned()),
                )
            })
            .children(resolved.items.iter().enumerate().map(|(i, sk)| {
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme::segment_color(i, cx))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(s.text)
                                    .truncate()
                                    .child(sk.name.clone()),
                            ),
                    )
                    .child(div().text_xs().text_color(s.muted).child(format!(
                        "{} · {} tok",
                        locale.text(&format!("skills.source.{}", sk.source.key())),
                        crate::skills::format_tokens(sk.estimated_tokens)
                    )))
            }))
    });

    v_flex()
        .size_full()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .overflow_y_scrollbar()
        .p(px(16.0))
        .gap(px(16.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.muted)
                .child(locale.text("threads.inspector.title").to_owned()),
        )
        .child(
            v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(8.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(meta_row(
                    locale.text("threads.composer.agent"),
                    &thread.profile_name,
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.provider"),
                    &thread.provider_id,
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.model"),
                    thread.effective_model(),
                    cx,
                ))
                .child(meta_row(
                    locale.text("threads.inspector.permission"),
                    locale.text(&format!(
                        "threads.permission.{}",
                        thread.permission_mode.key()
                    )),
                    cx,
                ))
                .when_some(profile, |col, prof| {
                    let capabilities = format_profile_capabilities(prof, policy, locale);
                    col.child(meta_row(
                        locale.text("threads.inspector.capabilities"),
                        &capabilities,
                        cx,
                    ))
                })
                .child(meta_row(
                    locale.text("threads.inspector.location"),
                    locale.text(&format!("threads.location.{}", thread.location.key())),
                    cx,
                ))
                .when_some(thread.worktree_branch.as_deref(), |col, branch| {
                    let base = thread.base_commit.as_deref().unwrap_or_default();
                    col.child(meta_row(
                        locale.text("threads.inspector.branch"),
                        branch,
                        cx,
                    ))
                    .child(meta_row(
                        locale.text("threads.inspector.base"),
                        base.get(..7).unwrap_or(base),
                        cx,
                    ))
                    .child(meta_row(
                        locale.text("threads.inspector.worktree_folder"),
                        &format!(".saio/worktrees/{0}/{0}", thread.id),
                        cx,
                    ))
                }),
        )
        .when_some(skills_card, |col, card| col.child(card))
        .when_some(profile, |col, profile| {
            let resolved = crate::instructions::resolve_instructions(
                all_instructions,
                profile,
                Some(&thread.instruction_overrides),
            );
            col.child(crate::ui::instructions::resolved_card(
                &resolved, locale, cx,
            ))
        })
        .when_some(thread.guide.as_ref(), |col, guide| {
            let g_tone = match guide.status {
                GuideStatus::Running => Tone::Info,
                GuideStatus::Waiting | GuideStatus::Paused => Tone::Warning,
                GuideStatus::Done => Tone::Success,
                GuideStatus::Cancelled => Tone::Neutral,
            };
            let g_key = match guide.status {
                GuideStatus::Running => "running",
                GuideStatus::Waiting => "waiting",
                GuideStatus::Paused => "paused",
                GuideStatus::Done => "done",
                GuideStatus::Cancelled => "cancelled",
            };
            let mut stage_rows = v_flex().w_full().gap(px(5.0));
            for (si, st) in guide.stages.iter().enumerate() {
                let done = guide.status == GuideStatus::Done || si < guide.current;
                let is_current = guide.status != GuideStatus::Done && si == guide.current;
                let dot_tone = if done {
                    Tone::Success
                } else if is_current {
                    g_tone
                } else {
                    Tone::Neutral
                };
                let label_color = if is_current {
                    s.text
                } else if done {
                    s.secondary
                } else {
                    s.muted
                };
                stage_rows = stage_rows.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.0))
                                .child(theme::status_dot(dot_tone, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                        .text_color(label_color)
                                        .truncate()
                                        .child(format!("{}. {}", si + 1, st.title)),
                                ),
                        )
                        .when(st.gate, |row| {
                            row.child(theme::chip(
                                locale.text("threads.inspector.guide_gate").to_owned(),
                                cx,
                            ))
                        }),
                );
            }
            col.child(
                v_flex()
                    .debug_selector(|| "inspector-guide-card".into())
                    .w_full()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(locale.text("threads.inspector.guide").to_owned()),
                            )
                            .child(theme::tone_chip(
                                g_tone,
                                locale
                                    .text(&format!("threads.guide.status.{g_key}"))
                                    .to_owned(),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.secondary)
                            .truncate()
                            .child(guide.flow_name.clone()),
                    )
                    .child(stage_rows),
            )
        })
        .when_some(linked_task, |col, task| {
            let r_task = root.to_path_buf();
            let tid = task.id.clone();
            let status_tone = match task.status {
                TaskStatus::Open => Tone::Neutral,
                TaskStatus::InProgress => Tone::Info,
                TaskStatus::Blocked => Tone::Danger,
                TaskStatus::Done => Tone::Success,
            };
            let status_label = locale
                .text(&format!("tasks.status.{}", task.status.key()))
                .to_owned();
            let priority_label = locale
                .text(&format!("tasks.priority.{}", task.priority.key()))
                .to_owned();
            col.child(
                v_flex()
                    .w_full()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(locale.text("threads.linked_task").to_owned()),
                            )
                            .child(
                                Button::new("inspector-open-linked-task")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("threads.linked_task.open").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_task(r_task.clone(), tid.clone(), cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(task.title.clone()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(theme::badge(status_tone, status_label, cx))
                            .child(theme::chip(priority_label, cx)),
                    ),
            )
        })
        .child(
            v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(10.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(locale.text("threads.inspector.budget").to_owned()),
                        )
                        .when(!thread.archived, |row| {
                            row.child(
                                Button::new("inspector-extend-budget")
                                    .ghost()
                                    .xsmall()
                                    .label(locale.text("threads.budget.extend").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_ext)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::ExtendBudget {
                                                thread_id: tid.clone(),
                                                dimension: extend_dim,
                                                delta,
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                )
                .child(budget_meter(
                    "cost",
                    locale.text("threads.budget.dim.cost"),
                    &cost_display,
                    cost_pct,
                    cx,
                ))
                .child(budget_meter(
                    "turns",
                    locale.text("threads.budget.dim.turns"),
                    &format!("{} / {}", thread.usage.turns, thread.budget.max_turns),
                    turns_pct,
                    cx,
                ))
                .child(budget_meter(
                    "tokens",
                    locale.text("threads.budget.dim.tokens"),
                    &format!(
                        "{} / {}",
                        thread.usage.total_tokens, thread.budget.max_total_tokens
                    ),
                    tokens_pct,
                    cx,
                ))
                .child(budget_meter(
                    "runtime",
                    locale.text("threads.budget.dim.runtime"),
                    &format!(
                        "{}s / {}m",
                        thread.usage.runtime_seconds, thread.budget.max_runtime_minutes
                    ),
                    time_pct,
                    cx,
                )),
        )
        .into_any_element()
}

fn meta_row(label: &str, value: &str, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.text)
                .truncate()
                .child(value.to_owned()),
        )
        .into_any_element()
}

fn budget_meter(id: &'static str, label: &str, value: &str, pct: f32, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(label.to_owned()),
                )
                .child(div().text_xs().text_color(s.muted).child(value.to_owned())),
        )
        .child(Progress::new(SharedString::from(format!("thread-budget-{id}"))).value(pct))
        .into_any_element()
}

fn ratio_pct(used: f64, limit: f64) -> f32 {
    if limit <= 0.0 || !used.is_finite() {
        return 0.0;
    }
    ((used / limit) * 100.0).clamp(0.0, 100.0) as f32
}
