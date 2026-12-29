//! Inline Plan mode toggle and Plan Proposal approval card.

use std::path::PathBuf;

use gpui_kit::component::Selectable;

use super::actions::{set_chat_mode, set_plan_mode};
use super::*;
use crate::theme::px;

/// Compact Plan mode toggle pill for the launcher and active conversation composer toolbars.
pub(super) fn render_plan_toggle(
    id: &'static str,
    active: bool,
    disabled: bool,
    locked_tip: Option<String>,
    root: PathBuf,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let info = theme::tone_colors(Tone::Info, cx);
    let mut tip = locale
        .text(if active {
            "threads.plan.tooltip_active"
        } else {
            "threads.plan.tooltip_inactive"
        })
        .to_owned();
    if let Some(extra) = locked_tip {
        tip.push('\n');
        tip.push_str(&extra);
    }

    let btn = Button::new(id)
        .debug_selector(move || id.to_owned())
        .ghost()
        .xsmall()
        .selected(active)
        .toggled(active)
        .icon(theme::icon::MEMORY)
        .label(locale.text("threads.plan.toggle").to_owned())
        .tooltip(tip)
        .disabled(disabled)
        .when(active, |b| b.text_color(info.fg))
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root) {
                set_plan_mode(app, i, !active, cx);
            }
        }));

    div()
        .rounded(px(6.0))
        .when(active, |pill| {
            pill.bg(info.bg).border_1().border_color(info.border)
        })
        .child(btn)
        .into_any_element()
}

/// Compact active-mode indicator pill for SAIO Config (`/config`) and SAIO Help (`/help`).
/// Clicking exits back to normal project chat (`ChatMode::Project`).
pub(super) fn render_chat_mode_pill(
    id: &'static str,
    mode: ChatMode,
    disabled: bool,
    locked_tip: Option<String>,
    root: PathBuf,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if !mode.is_saio_assistant() {
        return None;
    }
    let (icon, label_key, tip_key) = match mode {
        ChatMode::Config => (
            theme::icon::SETTINGS,
            "threads.chat_mode.config_pill",
            "threads.chat_mode.config_tooltip",
        ),
        ChatMode::Help => (
            theme::icon::INFO,
            "threads.chat_mode.help_pill",
            "threads.chat_mode.help_tooltip",
        ),
        ChatMode::Project => return None,
    };
    let info = theme::tone_colors(Tone::Info, cx);
    let mut tip = locale.text(tip_key).to_owned();
    if let Some(extra) = locked_tip {
        tip.push('\n');
        tip.push_str(&extra);
    }

    let btn = Button::new(id)
        .debug_selector(move || id.to_owned())
        .ghost()
        .xsmall()
        .selected(true)
        .toggled(true)
        .icon(icon)
        .label(locale.text(label_key).to_owned())
        .tooltip(tip)
        .disabled(disabled)
        .text_color(info.fg)
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&root) {
                set_chat_mode(app, i, ChatMode::Project, cx);
            }
        }));

    Some(
        div()
            .rounded(px(6.0))
            .bg(info.bg)
            .border_1()
            .border_color(info.border)
            .child(btn)
            .into_any_element(),
    )
}

/// Renders an inline `ThreadItemKind::PlanProposal` item in the conversation stream.
#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    _item_id: &str,
    proposal_id: &str,
    status: PlanProposalStatus,
    recorded_build_profile_id: Option<&str>,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let sel_pid = proposal_id.to_owned();

    if status != PlanProposalStatus::Pending {
        let tone = match status {
            PlanProposalStatus::Approved => Tone::Success,
            PlanProposalStatus::Dismissed | PlanProposalStatus::Superseded => Tone::Neutral,
            PlanProposalStatus::Pending => unreachable!(),
        };
        let status_key = format!("threads.plan.status.{}", status.key());
        let status_label = locale.text(&status_key);
        let plan_label = locale.text("threads.permission.plan");
        let agent_suffix = if status == PlanProposalStatus::Approved {
            recorded_build_profile_id.and_then(|pid| {
                app.projects[index]
                    .screens
                    .threads
                    .cached_agents
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .find(|a| a.id == pid)
                    .map(|a| a.name.clone())
            })
        } else {
            None
        };
        let chip_text = match agent_suffix {
            Some(name) => format!("{plan_label} · {status_label} · {name}"),
            None => format!("{plan_label} · {status_label}"),
        };
        return h_flex()
            .debug_selector(move || format!("plan-proposal-{sel_pid}"))
            .w_full()
            .items_center()
            .gap(px(8.0))
            .py(px(2.0))
            .child(div().flex_1().h(px(1.0)).bg(s.border))
            .child(theme::badge(tone, chip_text, cx))
            .child(div().flex_1().h(px(1.0)).bg(s.border))
            .into_any_element();
    }

    let info = theme::tone_colors(Tone::Info, cx);
    let root = app.projects[index].root.clone();
    let agents = app.projects[index]
        .screens
        .threads
        .cached_agents
        .as_deref()
        .unwrap_or(&[]);
    let current_can_write = thread.is_direct_chat()
        || agents
            .iter()
            .find(|a| a.id == thread.profile_id)
            .is_some_and(|p| p.permissions.can_write());

    let writable_profiles: Vec<(String, String)> = if current_can_write {
        Vec::new()
    } else {
        agents
            .iter()
            .filter(|a| a.enabled && a.permissions.can_write())
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect()
    };

    let saved_choice = app.projects[index]
        .screens
        .threads
        .plan_build_profile
        .get(proposal_id)
        .cloned();
    let chosen_build: Option<(String, String)> = if current_can_write {
        None
    } else {
        saved_choice
            .as_deref()
            .and_then(|id| writable_profiles.iter().find(|(aid, _)| aid == id).cloned())
            .or_else(|| writable_profiles.first().cloned())
    };

    let has_sup = app.projects[index].threads.is_some();
    let can_transition = !thread.status.is_active()
        && !thread.archived
        && thread.status == ThreadStatus::Idle
        && has_sup;
    let approve_disabled = !can_transition || (!current_can_write && chosen_build.is_none());
    let dismiss_disabled = !can_transition;
    let revise_disabled = thread.archived;

    let build_agent_row: Option<AnyElement> = if current_can_write {
        None
    } else if let Some((chosen_id, chosen_name)) = chosen_build.clone() {
        let dropdown_id = format!("plan-build-profile-{proposal_id}");
        let sel_dropdown = dropdown_id.clone();
        let app_handle = cx.entity().clone();
        let root_pick = root.clone();
        let pid_pick = proposal_id.to_owned();
        let items = writable_profiles;
        let selector = Button::new(SharedString::from(dropdown_id))
            .debug_selector(move || sel_dropdown.clone())
            .secondary()
            .xsmall()
            .icon(theme::icon::ROBOT)
            .label(chosen_name)
            .dropdown_caret(true)
            .disabled(dismiss_disabled)
            .dropdown_menu(move |mut menu, _, _| {
                for (aid, name) in &items {
                    let h = app_handle.clone();
                    let r = root_pick.clone();
                    let pid = pid_pick.clone();
                    let id = aid.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(*aid == chosen_id)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .threads
                                            .plan_build_profile
                                            .insert(pid.clone(), id.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        Some(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(locale.text("threads.plan.build_agent").to_owned()),
                )
                .child(selector)
                .into_any_element(),
        )
    } else {
        Some(
            theme::notice(
                Tone::Warning,
                locale.text("threads.plan.no_writable_agent").to_owned(),
                cx,
            )
            .into_any_element(),
        )
    };

    let dismiss_id = format!("plan-dismiss-{proposal_id}");
    let sel_dismiss = dismiss_id.clone();
    let r_dismiss = root.clone();
    let tid_dismiss = thread.id.clone();
    let pid_dismiss = proposal_id.to_owned();

    let revise_id = format!("plan-revise-{proposal_id}");
    let sel_revise = revise_id.clone();
    let r_revise = root.clone();

    let approve_id = format!("plan-approve-{proposal_id}");
    let sel_approve = approve_id.clone();
    let r_approve = root;
    let tid_approve = thread.id.clone();
    let pid_approve = proposal_id.to_owned();
    let build_profile_id = chosen_build.map(|(id, _)| id);

    theme::card(cx)
        .debug_selector(move || format!("plan-proposal-{sel_pid}"))
        .w_full()
        .p(px(14.0))
        .gap(px(10.0))
        .border_color(info.border)
        .border_l_2()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(theme::badge(
                            Tone::Info,
                            locale.text("threads.permission.plan").to_owned(),
                            cx,
                        ))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(locale.text("threads.plan.ready_title").to_owned()),
                        ),
                )
                .child(theme::tone_chip(
                    Tone::Info,
                    locale.text("threads.plan.status.pending").to_owned(),
                    cx,
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.text("threads.plan.ready_hint").to_owned()),
        )
        .when_some(build_agent_row, |col, row| col.child(row))
        .child(
            h_flex()
                .w_full()
                .pt(px(8.0))
                .border_t_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    Button::new(SharedString::from(dismiss_id))
                        .debug_selector(move || sel_dismiss.clone())
                        .ghost()
                        .small()
                        .label(locale.text("threads.plan.dismiss").to_owned())
                        .disabled(dismiss_disabled)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_dismiss)
                                && let Some(sup) = &app.projects[i].threads
                            {
                                sup.send(ThreadCommand::DismissPlan {
                                    thread_id: tid_dismiss.clone(),
                                    proposal_id: pid_dismiss.clone(),
                                });
                                app.schedule_poll_if_needed(cx);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new(SharedString::from(revise_id))
                                .debug_selector(move || sel_revise.clone())
                                .secondary()
                                .small()
                                .label(locale.text("threads.plan.request_changes").to_owned())
                                .disabled(revise_disabled)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if let Some(i) = app.entry_index(&r_revise) {
                                        focus_active_composer(app, i, window, cx);
                                    }
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(approve_id))
                                .debug_selector(move || sel_approve.clone())
                                .primary()
                                .small()
                                .icon(theme::icon::CHECK)
                                .label(locale.text("threads.plan.approve").to_owned())
                                .disabled(approve_disabled)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_approve)
                                        && let Some(sup) = &app.projects[i].threads
                                    {
                                        sup.send(ThreadCommand::ApprovePlan {
                                            thread_id: tid_approve.clone(),
                                            proposal_id: pid_approve.clone(),
                                            build_profile_id: build_profile_id.clone(),
                                            note: None,
                                        });
                                        app.schedule_poll_if_needed(cx);
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .into_any_element()
}
