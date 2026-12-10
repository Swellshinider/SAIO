//! Collapsible thread inspector and its skills selectors.

use super::overview::render_thread_overview;
use super::*;

// ---- Collapsible Thread Inspector ------------------------------------------

pub(super) fn render_thread_inspector(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let changes_open = app.projects[index].screens.threads.changes.open;
    let tab_bar = TabBar::new("thread-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(usize::from(changes_open))
        .children([
            UiTab::new().label(locale.text("threads.changes.overview").to_owned()),
            UiTab::new().label(locale.text("threads.changes.title").to_owned()),
        ])
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(index) = app.entry_index(&root) {
                changes::select_tab(app, index, *selected == 1, cx);
            }
        }));
    let body = if changes_open {
        changes::render(app, index, thread, items, window, cx)
    } else {
        let profile = app.projects[index]
            .screens
            .threads
            .cached_agents
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|a| a.id == thread.profile_id)
            .cloned();
        let policy = app.projects[index].screens.threads.cached_policy.clone();
        let linked_task = thread.task_id.as_deref().and_then(|tid| {
            app.projects[index]
                .screens
                .threads
                .cached_tasks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|t| t.id == tid)
                .cloned()
        });
        let all_skills = app.skills().unwrap_or_default();
        let all_instructions = app.instructions().unwrap_or_default();
        let skill_budget = app.skill_budget();
        render_thread_overview(
            thread,
            profile.as_ref(),
            policy.as_ref(),
            linked_task.as_ref(),
            &all_skills,
            &all_instructions,
            &skill_budget,
            &app.projects[index].root,
            locale,
            cx,
        )
    };
    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .child(
            div()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .child(tab_bar),
        )
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}

pub(super) fn render_new_skills_selector(
    app: &SaioApp,
    index: usize,
    profile: &AgentProfile,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let all_skills = app.skills().unwrap_or_default();
    let enabled_skills: Vec<Skill> = all_skills.into_iter().filter(|sk| sk.enabled).collect();
    let budget = app.skill_budget();
    let overrides = app.projects[index]
        .screens
        .threads
        .draft_skill_overrides
        .clone();
    let resolved = crate::skills::resolve_skills(&enabled_skills, profile, Some(&overrides));
    let label = if resolved.items.is_empty() {
        locale.text("threads.skills.button_empty").to_owned()
    } else {
        locale.format(
            "threads.skills.button_count",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let tone = crate::skills::budget_tone(resolved.total_tokens, &budget);
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let profile_clone = profile.clone();

    Button::new("thread-composer-skills")
        .debug_selector(|| "thread-composer-skills".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::SKILLS)
        .label(label)
        .when(matches!(tone, Tone::Warning | Tone::Danger), |b| {
            b.text_color(theme::tone_colors(tone, cx).fg)
        })
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if enabled_skills.is_empty() {
                menu = menu.label(locale.text("threads.skills.none_available").to_owned());
            } else {
                for sk in &enabled_skills {
                    let inherited =
                        crate::skills::profile_skill_source(sk, &profile_clone).is_some();
                    let active_now = resolved.items.iter().any(|r| r.id == sk.id);
                    let stats = crate::skills::stats_for_skill(sk);
                    let item_label = format!(
                        "{} ({} tok)",
                        sk.name,
                        crate::skills::format_tokens(stats.total_tokens)
                    );
                    let h = app_handle.clone();
                    let r = root.clone();
                    let sid = sk.id.clone();
                    menu = menu.item(PopupMenuItem::new(item_label).checked(active_now).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .draft_skill_overrides
                                        .set_active(&sid, inherited, !active_now);
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
                if !overrides.is_empty() {
                    let h = app_handle.clone();
                    let r = root.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(locale.text("threads.skills.reset").to_owned())
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .threads
                                            .draft_skill_overrides
                                            .clear();
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
            }
            let h = app_handle.clone();
            menu.separator().item(
                PopupMenuItem::new(locale.text("agents.skills_manage").to_owned()).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| app.open_skills(cx));
                    },
                ),
            )
        })
        .into_any_element()
}

pub(super) fn render_reply_skills_selector(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let profile = app.projects[index]
        .screens
        .threads
        .cached_agents
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .find(|a| a.id == thread.profile_id)?
        .clone();
    let locale = app.locale;
    let active = thread.status.is_active();
    let all_skills = app.skills().unwrap_or_default();
    let enabled_skills: Vec<Skill> = all_skills.into_iter().filter(|sk| sk.enabled).collect();
    let budget = app.skill_budget();
    let resolved =
        crate::skills::resolve_skills(&enabled_skills, &profile, Some(&thread.skill_overrides));
    let label = if resolved.items.is_empty() {
        locale.text("threads.skills.button_empty").to_owned()
    } else {
        locale.format(
            "threads.skills.button_count",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let tone = crate::skills::budget_tone(resolved.total_tokens, &budget);
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let tid = thread.id.clone();
    let current_overrides = thread.skill_overrides.clone();

    Some(
        Button::new("thread-reply-skills")
            .debug_selector(|| "thread-reply-skills".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::SKILLS)
            .label(label)
            .when(matches!(tone, Tone::Warning | Tone::Danger), |b| {
                b.text_color(theme::tone_colors(tone, cx).fg)
            })
            .dropdown_caret(true)
            .disabled(active)
            .dropdown_menu(move |mut menu, _, _| {
                if enabled_skills.is_empty() {
                    menu = menu.label(locale.text("threads.skills.none_available").to_owned());
                } else {
                    for sk in &enabled_skills {
                        let inherited = crate::skills::profile_skill_source(sk, &profile).is_some();
                        let active_now = resolved.items.iter().any(|r| r.id == sk.id);
                        let stats = crate::skills::stats_for_skill(sk);
                        let item_label = format!(
                            "{} ({} tok)",
                            sk.name,
                            crate::skills::format_tokens(stats.total_tokens)
                        );
                        let h = app_handle.clone();
                        let r = root.clone();
                        let tid_item = tid.clone();
                        let sid = sk.id.clone();
                        let mut next_ov = current_overrides.clone();
                        next_ov.set_active(&sid, inherited, !active_now);
                        menu =
                            menu.item(PopupMenuItem::new(item_label).checked(active_now).on_click(
                                move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            if let Some(sup) = &app.projects[i].threads {
                                                sup.send(ThreadCommand::UpdateSkills {
                                                    thread_id: tid_item.clone(),
                                                    overrides: next_ov.clone(),
                                                });
                                                app.schedule_poll_if_needed(cx);
                                            }
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    if !current_overrides.is_empty() {
                        let h = app_handle.clone();
                        let r = root.clone();
                        let tid_reset = tid.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(locale.text("threads.skills.reset").to_owned())
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r)
                                            && let Some(sup) = &app.projects[i].threads
                                        {
                                            sup.send(ThreadCommand::UpdateSkills {
                                                thread_id: tid_reset.clone(),
                                                overrides: ThreadSkillOverrides::default(),
                                            });
                                            app.schedule_poll_if_needed(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                }
                let h = app_handle.clone();
                menu.separator().item(
                    PopupMenuItem::new(locale.text("agents.skills_manage").to_owned()).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| app.open_skills(cx));
                        },
                    ),
                )
            })
            .into_any_element(),
    )
}
