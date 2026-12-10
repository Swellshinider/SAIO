//! Instruction selectors for new and existing conversations.
use super::*;

fn instruction_inherited(item: &crate::model::AgentInstruction, profile: &AgentProfile) -> bool {
    crate::instructions::profile_instruction_source(item, profile).is_some()
}

fn instruction_selected(overrides: &ThreadSkillOverrides, id: &str, inherited: bool) -> bool {
    !overrides.exclude.iter().any(|entry| entry == id)
        && (inherited || overrides.include.iter().any(|entry| entry == id))
}

pub(super) fn render_new_instructions_selector(
    app: &SaioApp,
    index: usize,
    profile: &AgentProfile,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let all_instructions = app.instructions().unwrap_or_default();
    let enabled_instructions: Vec<crate::model::AgentInstruction> = all_instructions
        .into_iter()
        .filter(|sk| sk.enabled)
        .collect();
    let overrides = app.projects[index]
        .screens
        .threads
        .draft_instruction_overrides
        .clone();
    let resolved =
        crate::instructions::resolve_instructions(&enabled_instructions, profile, Some(&overrides));
    let label = if resolved.items.is_empty() {
        locale.text("instructions.title").to_owned()
    } else {
        locale.format(
            "instructions.selector",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let profile_clone = profile.clone();

    Button::new("thread-composer-instructions")
        .debug_selector(|| "thread-composer-instructions".into())
        .ghost()
        .xsmall()
        .icon(theme::icon::SKILLS)
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if enabled_instructions.is_empty() {
                menu = menu.label(locale.text("instructions.none_available").to_owned());
            } else {
                for sk in &enabled_instructions {
                    let inherited = instruction_inherited(sk, &profile_clone);
                    let active_now = instruction_selected(&overrides, &sk.id, inherited);
                    let stats =
                        crate::skills::skill_token_stats(&sk.name, &sk.description, &sk.content);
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
                                        .draft_instruction_overrides
                                        .set_active(&sid, inherited, !active_now);
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
            }
            if !overrides.is_empty() {
                let h = app_handle.clone();
                let r = root.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(locale.text("instructions.reset").to_owned()).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i]
                                        .screens
                                        .threads
                                        .draft_instruction_overrides
                                        .clear();
                                    cx.notify();
                                }
                            });
                        },
                    ),
                );
            }
            let h = app_handle.clone();
            menu.separator().item(
                PopupMenuItem::new(locale.text("instructions.manage").to_owned()).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| app.open_instructions(cx));
                    },
                ),
            )
        })
        .into_any_element()
}

pub(super) fn render_reply_instructions_selector(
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
    let all_instructions = app.instructions().unwrap_or_default();
    let enabled_instructions: Vec<crate::model::AgentInstruction> = all_instructions
        .into_iter()
        .filter(|sk| sk.enabled)
        .collect();
    let resolved = crate::instructions::resolve_instructions(
        &enabled_instructions,
        &profile,
        Some(&thread.instruction_overrides),
    );
    let label = if resolved.items.is_empty() {
        locale.text("instructions.title").to_owned()
    } else {
        locale.format(
            "instructions.selector",
            &[
                ("count", &resolved.items.len().to_string()),
                (
                    "tokens",
                    &crate::skills::format_tokens(resolved.total_tokens),
                ),
            ],
        )
    };
    let app_handle = cx.entity().clone();
    let root = app.projects[index].root.clone();
    let tid = thread.id.clone();
    let current_overrides = thread.instruction_overrides.clone();

    Some(
        Button::new("thread-reply-instructions")
            .debug_selector(|| "thread-reply-instructions".into())
            .ghost()
            .xsmall()
            .icon(theme::icon::SKILLS)
            .label(label)
            .dropdown_caret(true)
            .disabled(active)
            .dropdown_menu(move |mut menu, _, _| {
                if enabled_instructions.is_empty() {
                    menu = menu.label(locale.text("instructions.none_available").to_owned());
                } else {
                    for sk in &enabled_instructions {
                        let inherited = instruction_inherited(sk, &profile);
                        let active_now =
                            instruction_selected(&current_overrides, &sk.id, inherited);
                        let stats = crate::skills::skill_token_stats(
                            &sk.name,
                            &sk.description,
                            &sk.content,
                        );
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
                                                sup.send(ThreadCommand::UpdateInstructions {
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
                }
                if !current_overrides.is_empty() {
                    let h = app_handle.clone();
                    let r = root.clone();
                    let tid_reset = tid.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(locale.text("instructions.reset").to_owned()).on_click(
                            move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r)
                                        && let Some(sup) = &app.projects[i].threads
                                    {
                                        sup.send(ThreadCommand::UpdateInstructions {
                                            thread_id: tid_reset.clone(),
                                            overrides: ThreadSkillOverrides::default(),
                                        });
                                        app.schedule_poll_if_needed(cx);
                                        cx.notify();
                                    }
                                });
                            },
                        ),
                    );
                }
                let h = app_handle.clone();
                menu.separator().item(
                    PopupMenuItem::new(locale.text("instructions.manage").to_owned()).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| app.open_instructions(cx));
                        },
                    ),
                )
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn selection_is_independent_of_context_omissions_and_exclusions_win() {
        let mut overrides = ThreadSkillOverrides::default();
        assert!(instruction_selected(&overrides, "omitted-inherited", true));
        overrides.set_active("omitted-inherited", true, false);
        assert!(!instruction_selected(&overrides, "omitted-inherited", true));
        overrides.include.push("omitted-inherited".into());
        assert!(!instruction_selected(&overrides, "omitted-inherited", true));
        overrides.clear();
        overrides.set_active("assigned", false, true);
        assert!(instruction_selected(&overrides, "assigned", false));
    }
}
