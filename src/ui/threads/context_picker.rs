//! Inline slash command, skill, and instruction selection for conversation context.
use super::actions::{set_chat_mode, set_plan_mode};
use super::*;
use crate::theme::px;

#[derive(Default)]
pub(super) struct ContextPicker {
    pub start: Option<usize>,
    query: String,
    selected: usize,
    scroll: ScrollHandle,
    dismissed: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Command,
    Skill,
    Instruction,
}

#[derive(Clone)]
struct Entry {
    id: String,
    name: String,
    description: String,
    kind: EntryKind,
    active: bool,
    inherited: bool,
}

fn active_slash(text: &str) -> Option<(usize, &str)> {
    let start = text.rfind('/')?;
    if start > 0 && !text[..start].ends_with(char::is_whitespace) {
        return None;
    }
    let query = &text[start + 1..];
    (!query.chars().any(char::is_whitespace)).then_some((start, query))
}

pub(super) fn sync(app: &mut SaioApp, index: usize, text: &str) {
    let picker = &mut app.projects[index].screens.threads.context_picker;
    if let Some((start, query)) = active_slash(text) {
        if picker.dismissed == Some(start) {
            return;
        }
        if picker.start != Some(start) || picker.query != query {
            picker.selected = 0;
            picker.scroll.scroll_to_item(0);
        }
        picker.start = Some(start);
        picker.query = query.to_owned();
    } else {
        *picker = ContextPicker::default();
    }
}

impl ContextPicker {
    pub fn dismiss(&mut self) {
        self.dismissed = self.start;
        self.start = None;
    }
}

pub(super) fn context_open(app: &SaioApp, index: usize) -> bool {
    let state = &app.projects[index].screens.threads;
    state.editing_queue.is_none() && state.context_picker.start.is_some()
}

fn entries(app: &SaioApp, index: usize) -> Vec<Entry> {
    let state = &app.projects[index].screens.threads;
    let locale = app.locale;
    let thread = state.cached_thread.as_ref().map(|(t, _, _)| t);
    let chat_mode = thread.map_or(state.draft_chat_mode, |t| t.chat_mode);
    let in_plan = thread.map_or(state.draft_plan_mode, |t| {
        t.permission_mode == PermissionMode::Plan
    });
    let mut list = vec![
        Entry {
            id: "plan".to_owned(),
            name: "/plan".to_owned(),
            description: locale.text("threads.plan.command_plan_desc").to_owned(),
            kind: EntryKind::Command,
            active: chat_mode == ChatMode::Project && in_plan,
            inherited: false,
        },
        Entry {
            id: "build".to_owned(),
            name: "/build".to_owned(),
            description: locale.text("threads.plan.command_build_desc").to_owned(),
            kind: EntryKind::Command,
            active: chat_mode == ChatMode::Project && !in_plan,
            inherited: false,
        },
        Entry {
            id: "config".to_owned(),
            name: "/config".to_owned(),
            description: locale
                .text("threads.chat_mode.command_config_desc")
                .to_owned(),
            kind: EntryKind::Command,
            active: chat_mode == ChatMode::Config,
            inherited: false,
        },
        Entry {
            id: "help".to_owned(),
            name: "/help".to_owned(),
            description: locale
                .text("threads.chat_mode.command_help_desc")
                .to_owned(),
            kind: EntryKind::Command,
            active: chat_mode == ChatMode::Help,
            inherited: false,
        },
    ];
    let profile = inputs::effective_chat_profile(state, &app.registry, thread);
    let Some(profile) = profile else {
        return list;
    };
    let skills = state.cached_skills.as_deref().unwrap_or(&[]);
    let instructions = state.cached_instructions.as_deref().unwrap_or(&[]);
    let skill_overrides = thread.map_or(&state.draft_skill_overrides, |t| &t.skill_overrides);
    let instruction_overrides = thread.map_or(&state.draft_instruction_overrides, |t| {
        &t.instruction_overrides
    });
    let resolved_skills = crate::skills::resolve_skills(skills, &profile, Some(skill_overrides));
    list.extend(skills.iter().filter(|s| s.enabled).map(|s| Entry {
        id: s.id.clone(),
        name: s.name.clone(),
        description: s.description.clone(),
        kind: EntryKind::Skill,
        active: resolved_skills.items.iter().any(|r| r.id == s.id),
        inherited: crate::skills::profile_skill_source(s, &profile).is_some(),
    }));
    list.extend(instructions.iter().filter(|s| s.enabled).map(|s| Entry {
        id: s.id.clone(),
        name: s.name.clone(),
        description: s.description.clone(),
        kind: EntryKind::Instruction,
        active: instructions_context::instruction_selected(
            instruction_overrides,
            &s.id,
            crate::instructions::profile_instruction_source(s, &profile).is_some(),
        ),
        inherited: crate::instructions::profile_instruction_source(s, &profile).is_some(),
    }));
    list
}

fn filtered_entries(app: &SaioApp, index: usize) -> Vec<Entry> {
    let query = app.projects[index]
        .screens
        .threads
        .context_picker
        .query
        .to_lowercase();
    entries(app, index)
        .into_iter()
        .filter(|e| e.name.to_lowercase().contains(&query))
        .collect()
}

fn locked(app: &SaioApp, index: usize) -> bool {
    let state = &app.projects[index].screens.threads;
    state.pending_start
        || state
            .cached_thread
            .as_ref()
            .is_some_and(|(t, _, _)| t.status.is_active() || t.archived)
}

pub(super) fn move_context_selection(
    app: &mut SaioApp,
    index: usize,
    delta: isize,
    cx: &mut Context<SaioApp>,
) {
    let rows = filtered_entries(app, index);
    let count = rows.len();
    let picker = &mut app.projects[index].screens.threads.context_picker;
    picker.selected = if count == 0 {
        0
    } else {
        (picker.selected as isize + delta).rem_euclid(count as isize) as usize
    };
    if count > 0 {
        let headers = (0..=picker.selected)
            .filter(|&i| i == 0 || rows[i - 1].kind != rows[i].kind)
            .count();
        picker.scroll.scroll_to_item(picker.selected + headers);
    }
    cx.notify();
}

pub(super) fn confirm_context_selection(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if locked(app, index) {
        return;
    }
    let selected = app.projects[index].screens.threads.context_picker.selected;
    let Some(entry) = filtered_entries(app, index).get(selected).cloned() else {
        return;
    };
    let Some(start) = app.projects[index].screens.threads.context_picker.start else {
        return;
    };
    match entry.kind {
        EntryKind::Command => {
            let ok = match entry.id.as_str() {
                "plan" => set_plan_mode(app, index, true, cx),
                "build" => set_plan_mode(app, index, false, cx),
                "config" => set_chat_mode(app, index, ChatMode::Config, cx),
                "help" => set_chat_mode(app, index, ChatMode::Help, cx),
                _ => false,
            };
            if !ok {
                return;
            }
        }
        EntryKind::Skill | EntryKind::Instruction => {
            let instruction = entry.kind == EntryKind::Instruction;
            let state = &mut app.projects[index].screens.threads;
            let thread = state.cached_thread.as_mut().map(|(t, _, _)| t);
            let overrides = match (instruction, thread.as_ref()) {
                (true, Some(t)) => &t.instruction_overrides,
                (false, Some(t)) => &t.skill_overrides,
                (true, None) => &state.draft_instruction_overrides,
                (false, None) => &state.draft_skill_overrides,
            };
            let mut next = overrides.clone();
            if instruction {
                next.set_active(&entry.id, entry.inherited, !entry.active);
            } else {
                next.exclude.retain(|id| id != &entry.id);
                if !next.include.contains(&entry.id) {
                    next.include.push(entry.id.clone());
                }
            }
            apply_overrides(app, index, instruction, next, cx);
        }
    }
    let state = &mut app.projects[index].screens.threads;
    let (text, input) = if let Some(id) = state.selected.clone() {
        (
            state.reply_drafts.entry(id).or_default(),
            state.reply_input.as_ref().map(|(e, _)| e.clone()),
        )
    } else {
        (
            &mut state.prompt,
            state.prompt_input.as_ref().map(|(e, _)| e.clone()),
        )
    };
    text.truncate(start);
    let updated = text.clone();
    state.context_picker = ContextPicker::default();
    if let Some(input) = input {
        input.update(cx, |input, cx| {
            input.set_value(updated, window, cx);
            input.focus(window, cx);
        });
    }
    cx.notify();
}

/// Stores new overrides on the open conversation, or on the launcher draft.
fn apply_overrides(
    app: &mut SaioApp,
    index: usize,
    instruction: bool,
    next: ThreadSkillOverrides,
    cx: &mut Context<SaioApp>,
) {
    let state = &mut app.projects[index].screens.threads;
    let Some((thread, _, _)) = state.cached_thread.as_mut() else {
        if instruction {
            state.draft_instruction_overrides = next;
        } else {
            state.draft_skill_overrides = next;
        }
        return;
    };
    let thread_id = thread.id.clone();
    let command = if instruction {
        thread.instruction_overrides = next.clone();
        ThreadCommand::UpdateInstructions {
            thread_id,
            overrides: next,
        }
    } else {
        thread.skill_overrides = next.clone();
        ThreadCommand::UpdateSkills {
            thread_id,
            overrides: next,
        }
    };
    if let Some(supervisor) = &app.projects[index].threads {
        supervisor.send(command);
    }
    app.schedule_poll_if_needed(cx);
}

/// Takes back a skill added to the conversation; the agent profile's own skills stay.
fn remove_skill(app: &mut SaioApp, index: usize, id: &str, cx: &mut Context<SaioApp>) {
    let state = &app.projects[index].screens.threads;
    let mut next = state
        .cached_thread
        .as_ref()
        .map_or(&state.draft_skill_overrides, |(thread, _, _)| {
            &thread.skill_overrides
        })
        .clone();
    next.include.retain(|entry| entry != id);
    apply_overrides(app, index, false, next, cx);
    cx.notify();
}

pub(super) fn handle_context_key(
    app: &mut SaioApp,
    index: usize,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> bool {
    if !context_open(app, index) || event.keystroke.modifiers.modified() {
        return false;
    }
    match event.keystroke.key.as_str() {
        "up" => move_context_selection(app, index, -1, cx),
        "down" => move_context_selection(app, index, 1, cx),
        "enter" | "tab" => confirm_context_selection(app, index, window, cx),
        "escape" => {
            app.projects[index].screens.threads.context_picker.dismiss();
            cx.notify();
        }
        _ => return false,
    }
    window.prevent_default();
    cx.stop_propagation();
    true
}

pub(super) fn render_context_picker(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if !context_open(app, index) {
        return None;
    }
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let rows = filtered_entries(app, index);
    let selected = app.projects[index].screens.threads.context_picker.selected;
    let is_locked = locked(app, index);
    let mut list = v_flex()
        .id("context-list")
        .debug_selector(|| "context-list".into())
        .w_full()
        .gap(px(2.0))
        .max_h(px(240.0))
        .track_scroll(&app.projects[index].screens.threads.context_picker.scroll)
        .overflow_y_scroll()
        .p(px(6.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border_strong)
        .shadow_md();
    for (idx, entry) in rows.iter().enumerate() {
        if idx == 0 || rows[idx - 1].kind != entry.kind {
            let group_key = match entry.kind {
                EntryKind::Command => "threads.context.commands",
                EntryKind::Skill => "threads.context.skills",
                EntryKind::Instruction => "threads.context.instructions",
            };
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text(group_key).to_owned()),
            );
        }
        let r_hover = root.clone();
        let r_pick = root.clone();
        let status = match entry.kind {
            EntryKind::Command => {
                if entry.active {
                    locale.text("threads.plan.active")
                } else {
                    ""
                }
            }
            EntryKind::Instruction => locale.text(if entry.active {
                "common.enabled"
            } else {
                "common.disabled"
            }),
            EntryKind::Skill => {
                if entry.active {
                    locale.text("threads.context.added")
                } else {
                    ""
                }
            }
        };
        list = list.child(
            h_flex()
                .id(("context-row", idx))
                .debug_selector(move || format!("context-row-{idx}"))
                .w_full()
                .flex_shrink_0()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .bg(if idx == selected {
                    s.active_row
                } else {
                    hsla(0., 0., 0., 0.)
                })
                .cursor_pointer()
                .on_hover(cx.listener(move |app, hovered: &bool, _, cx| {
                    if *hovered && let Some(i) = app.entry_index(&r_hover) {
                        app.projects[i].screens.threads.context_picker.selected = idx;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if let Some(i) = app.entry_index(&r_pick) {
                        app.projects[i].screens.threads.context_picker.selected = idx;
                        confirm_context_selection(app, i, window, cx);
                    }
                }))
                .child(div().text_sm().text_color(s.text).child(entry.name.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(if entry.active { s.text } else { s.muted })
                        .child(status.to_owned()),
                ),
        );
    }
    if rows.is_empty() {
        list = list.child(
            div()
                .p(px(10.0))
                .text_sm()
                .text_color(s.muted)
                .child(locale.text("threads.context.empty").to_owned()),
        );
    }
    let detail = if is_locked {
        locale.text("threads.context.locked").to_owned()
    } else {
        rows.get(selected)
            .map(|e| {
                if e.description.trim().is_empty() {
                    locale.text("threads.context.no_description").to_owned()
                } else {
                    e.description.clone()
                }
            })
            .unwrap_or_default()
    };
    Some(
        v_flex()
            .debug_selector(|| "composer-context-picker".into())
            .relative()
            .w_full()
            .child(widgets::scroll_area(
                "context-menu-scroll",
                &app.projects[index].screens.threads.context_picker.scroll,
                list,
            ))
            .when(!detail.is_empty(), |el| {
                el.child(
                    div()
                        .debug_selector(|| "context-description-tooltip".into())
                        .absolute()
                        .bottom_full()
                        .right_0()
                        .mb(px(6.0))
                        .w(px(280.0))
                        .p(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .text_xs()
                        .text_color(s.text)
                        .child(detail),
                )
            })
            .into_any_element(),
    )
}

pub(super) fn render_context_summary(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let state = &app.projects[index].screens.threads;
    let overrides = state
        .cached_thread
        .as_ref()
        .map_or(&state.draft_skill_overrides, |(thread, _, _)| {
            &thread.skill_overrides
        });
    let active: Vec<_> = entries(app, index)
        .into_iter()
        .filter(|e| e.kind == EntryKind::Skill && e.active && overrides.include.contains(&e.id))
        .collect();
    if active.is_empty() {
        return None;
    }
    let removable = !locked(app, index);
    let root = app.projects[index].root.clone();
    let remove_tip = app.locale.text("threads.skills.remove").to_owned();
    Some(
        h_flex()
            .debug_selector(|| "composer-selected-skills".into())
            .w_full()
            .flex_wrap()
            .gap(px(4.0))
            .px(px(12.0))
            .pt(px(8.0))
            .children(active.into_iter().enumerate().map(|(row, e)| {
                let name = e.name.clone();
                let remove_name = e.name.clone();
                let root = root.clone();
                h_flex()
                    .debug_selector(move || format!("composer-context-item-{name}"))
                    .items_center()
                    .gap(px(2.0))
                    .child(theme::chip(e.name, cx))
                    .when(removable, |chip| {
                        chip.child(
                            div()
                                .debug_selector(move || {
                                    format!("composer-context-remove-{remove_name}")
                                })
                                .child(
                                    Button::new(("composer-skill-remove", row))
                                        .ghost()
                                        .xsmall()
                                        .icon(theme::icon::CLOSE)
                                        .tooltip(remove_tip.clone())
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(i) = app.entry_index(&root) {
                                                remove_skill(app, i, &e.id, cx);
                                            }
                                        })),
                                ),
                        )
                    })
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::active_slash;
    #[test]
    fn slash_requires_a_separate_token() {
        assert_eq!(active_slash("/"), Some((0, "")));
        assert_eq!(active_slash("Check /review"), Some((6, "review")));
        assert_eq!(active_slash("src/main.rs"), None);
        assert_eq!(active_slash("https://example.com"), None);
        assert_eq!(active_slash("/review finished"), None);
    }
}
