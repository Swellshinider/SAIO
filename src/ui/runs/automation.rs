//! Collapsible per-project Task Automation card on the Runs screen.

use super::*;
use crate::store::{MAX_AUTOMATION_INTERVAL_MINUTES, MIN_AUTOMATION_INTERVAL_MINUTES};
use crate::theme::px;

const MAX_VISIBLE_LOGS: usize = 8;

/// Lightweight UI state for the Runs Task Automation card.
///
/// Never queries SQLite per frame; refreshes only when entering Runs, on
/// `AutomationNotice::Changed`, or after saving settings.
pub(crate) struct UiState {
    pub(crate) open: bool,
    stale: bool,
    loaded: bool,
    saved: AutomationConfig,
    pub(crate) draft: AutomationConfig,
    pub(crate) logs: Vec<AutomationLogEntry>,
    workflows: Vec<(String, String)>,
    agents: Vec<(String, String)>,
    interval_input: Option<(Entity<InputState>, [Subscription; 2])>,
    prompt_input: Option<(Entity<TextareaState>, Subscription)>,
    #[cfg(test)]
    status_override: Option<AutomationStatus>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            open: false,
            stale: true,
            loaded: false,
            saved: AutomationConfig::default(),
            draft: AutomationConfig::default(),
            logs: Vec::new(),
            workflows: Vec::new(),
            agents: Vec::new(),
            interval_input: None,
            prompt_input: None,
            #[cfg(test)]
            status_override: None,
        }
    }
}

impl UiState {
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub(super) fn invalidate_inputs(&mut self) {
        self.interval_input = None;
        self.prompt_input = None;
    }

    pub(super) fn refresh(&mut self, store: &Store, app_store: Option<&Store>) {
        if self.loaded && !self.stale {
            return;
        }
        self.stale = false;
        let dirty = self.loaded && self.draft != self.saved;
        if let Ok(cfg) = store.automation_config() {
            if !dirty {
                let reset_interval = self.draft.interval_minutes != cfg.interval_minutes;
                let reset_prompt = self.draft.picker_prompt != cfg.picker_prompt;
                self.draft = cfg.clone();
                if reset_interval {
                    self.interval_input = None;
                }
                if reset_prompt {
                    self.prompt_input = None;
                }
            }
            self.saved = cfg;
        }
        if let Ok(logs) = store.automation_logs() {
            self.logs = logs;
        }
        if let Some(app_store) = app_store {
            if let Ok(flows) = app_store.flows() {
                self.workflows = flows.into_iter().map(|f| (f.id, f.name)).collect();
            }
            if let Ok(agents) = app_store.agents() {
                self.agents = agents
                    .into_iter()
                    .filter(|a| a.enabled)
                    .map(|a| (a.id, a.name))
                    .collect();
            }
        }
        self.loaded = true;
    }

    #[cfg(test)]
    pub(crate) fn set_open_for_test(&mut self, open: bool) {
        self.open = open;
    }

    #[cfg(test)]
    pub(crate) fn set_status_override_for_test(&mut self, status: Option<AutomationStatus>) {
        self.status_override = status;
    }

    #[cfg(test)]
    pub(crate) fn set_draft_for_test(&mut self, draft: AutomationConfig) {
        self.draft = draft;
        self.interval_input = None;
        self.prompt_input = None;
    }

    #[cfg(test)]
    pub(crate) fn set_logs_for_test(&mut self, logs: Vec<AutomationLogEntry>) {
        self.logs = logs;
    }
}

pub(super) fn sync_entities(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let open = app.projects[index].screens.runs.automation.open;
    if !open {
        return;
    }
    let root = app.projects[index].root.clone();

    if app.projects[index]
        .screens
        .runs
        .automation
        .interval_input
        .is_none()
    {
        let initial = app.projects[index]
            .screens
            .runs
            .automation
            .draft
            .interval_minutes
            .to_string();
        let entity = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let r_change = root.clone();
        let sub_change = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &InputEvent, window, cx| {
                let Some(idx) = app.entry_index(&r_change) else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        let raw = input.read(cx).value().to_string();
                        if let Ok(parsed) = raw.trim().parse::<u32>() {
                            let clamped = parsed.clamp(
                                MIN_AUTOMATION_INTERVAL_MINUTES,
                                MAX_AUTOMATION_INTERVAL_MINUTES,
                            );
                            app.projects[idx]
                                .screens
                                .runs
                                .automation
                                .draft
                                .interval_minutes = clamped;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let stored = app.projects[idx]
                            .screens
                            .runs
                            .automation
                            .draft
                            .interval_minutes;
                        let raw = input.read(cx).value().to_string();
                        let next = raw
                            .trim()
                            .parse::<u32>()
                            .map(|v| {
                                v.clamp(
                                    MIN_AUTOMATION_INTERVAL_MINUTES,
                                    MAX_AUTOMATION_INTERVAL_MINUTES,
                                )
                            })
                            .unwrap_or(stored);
                        app.projects[idx]
                            .screens
                            .runs
                            .automation
                            .draft
                            .interval_minutes = next;
                        let canonical = next.to_string();
                        if raw != canonical {
                            input.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let r_step = root.clone();
        let sub_step = cx.subscribe_in(
            &entity,
            window,
            move |app, input, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *event;
                let Some(idx) = app.entry_index(&r_step) else {
                    return;
                };
                let cur = app.projects[idx]
                    .screens
                    .runs
                    .automation
                    .draft
                    .interval_minutes;
                let next = widgets::step_u32(
                    cur,
                    action,
                    5,
                    MIN_AUTOMATION_INTERVAL_MINUTES..=MAX_AUTOMATION_INTERVAL_MINUTES,
                );
                app.projects[idx]
                    .screens
                    .runs
                    .automation
                    .draft
                    .interval_minutes = next;
                input.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                cx.notify();
            },
        );
        app.projects[index].screens.runs.automation.interval_input =
            Some((entity, [sub_change, sub_step]));
    }

    if app.projects[index]
        .screens
        .runs
        .automation
        .prompt_input
        .is_none()
    {
        let initial = app.projects[index]
            .screens
            .runs
            .automation
            .draft
            .picker_prompt
            .clone();
        let placeholder = app
            .locale
            .text("runs.automation.picker_prompt_placeholder")
            .to_owned();
        let entity = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let r_sub = root;
        let sub = cx.subscribe(&entity, move |app, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(idx) = app.entry_index(&r_sub)
            {
                app.projects[idx]
                    .screens
                    .runs
                    .automation
                    .draft
                    .picker_prompt = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        app.projects[index].screens.runs.automation.prompt_input = Some((entity, sub));
    }
}

fn save_settings(
    app: &mut SaioApp,
    root: &Path,
    enabled_override: Option<bool>,
    show_toast: bool,
    cx: &mut Context<SaioApp>,
) -> bool {
    let Some(idx) = app.entry_index(root) else {
        return false;
    };
    let locale = app.locale;
    let entry = &mut app.projects[idx];
    let Mode::Project(ws) = &entry.mode else {
        return false;
    };
    let persisted_enabled = enabled_override.unwrap_or_else(|| {
        ws.store
            .automation_config()
            .map(|c| c.enabled)
            .unwrap_or(entry.screens.runs.automation.saved.enabled)
    });
    let mut to_save = entry.screens.runs.automation.draft.clone();
    to_save.enabled = persisted_enabled;
    match ws.store.save_automation_config(&to_save) {
        Ok(saved) => {
            let ui = &mut entry.screens.runs.automation;
            if ui.draft.interval_minutes != saved.interval_minutes {
                ui.interval_input = None;
            }
            if ui.draft.picker_prompt != saved.picker_prompt {
                ui.prompt_input = None;
            }
            ui.saved = saved.clone();
            ui.draft = saved;
            ui.stale = false;
            if let Some(handle) = &entry.automation {
                handle.reload_config();
            }
            if show_toast {
                app.toasts
                    .push(locale.text("runs.automation.saved"), Tone::Success);
            }
            cx.notify();
            true
        }
        Err(err) => {
            app.toasts
                .push(super::super::error_text(locale, &err), Tone::Danger);
            cx.notify();
            false
        }
    }
}

pub(super) fn status_badge(locale: Locale, phase: &AutomationPhase) -> (Tone, String) {
    match phase {
        AutomationPhase::Stopped => (
            Tone::Neutral,
            locale.text("runs.automation.status.stopped").to_owned(),
        ),
        AutomationPhase::Waiting { next_check_in_secs } => {
            let label = if *next_check_in_secs >= 60 {
                let min = next_check_in_secs.div_ceil(60).to_string();
                locale.format("runs.automation.status.waiting_min", &[("min", &min)])
            } else if *next_check_in_secs > 0 {
                let sec = next_check_in_secs.to_string();
                locale.format("runs.automation.status.waiting_sec", &[("sec", &sec)])
            } else {
                locale
                    .text("runs.automation.status.waiting_soon")
                    .to_owned()
            };
            (Tone::Info, label)
        }
        AutomationPhase::Picking => (
            Tone::Info,
            locale.text("runs.automation.status.picking").to_owned(),
        ),
        AutomationPhase::Running { .. } => (
            Tone::Success,
            locale.text("runs.automation.status.running").to_owned(),
        ),
        AutomationPhase::Paused { .. } => (
            Tone::Warning,
            locale.text("runs.automation.status.paused").to_owned(),
        ),
    }
}

pub(super) fn reason_text(locale: Locale, reason: &str) -> String {
    if let Some(priority) = reason.strip_prefix("priority:") {
        let p_key = format!("tasks.priority.{priority}");
        let p_label = locale.text(&p_key);
        let p_display = if p_label == p_key {
            logs::plain(priority)
        } else {
            p_label.to_owned()
        };
        return locale.format(
            "runs.automation.reason.priority",
            &[("priority", &p_display)],
        );
    }
    let auto_key = format!("runs.automation.reason.{reason}");
    let auto_text = locale.text(&auto_key);
    if auto_text != auto_key {
        return auto_text.to_owned();
    }
    let code_key = format!("runs.code.{reason}");
    let code_text = locale.text(&code_key);
    if code_text != code_key {
        return code_text.to_owned();
    }
    let err_key = format!("error.{reason}");
    let err_text = locale.text(&err_key);
    if err_text != err_key {
        return err_text.to_owned();
    }
    logs::plain(reason)
}

pub(super) fn paused_notice(locale: Locale, reason: &str) -> String {
    let key = match reason {
        "reopened" => Some("runs.automation.paused.reopened"),
        "run_failed" => Some("runs.automation.paused.run_failed"),
        "run_awaiting_approval" => Some("runs.automation.paused.run_awaiting_approval"),
        "run_cancelled" => Some("runs.automation.paused.run_cancelled"),
        "run_interrupted" => Some("runs.automation.paused.run_interrupted"),
        "operator" => Some("runs.automation.paused.operator"),
        _ => None,
    };
    if let Some(key) = key {
        locale.text(key).to_owned()
    } else {
        let detail = reason_text(locale, reason);
        locale.format("runs.automation.paused.reason", &[("reason", &detail)])
    }
}

pub(super) fn outcome_badge(locale: Locale, outcome: &str) -> (Tone, String) {
    let (tone, key) = match outcome {
        "started" => (Tone::Info, "runs.automation.outcome.started"),
        "done" => (Tone::Success, "runs.automation.outcome.done"),
        "none_ready" => (Tone::Neutral, "runs.automation.outcome.none_ready"),
        "paused" => (Tone::Warning, "runs.automation.outcome.paused"),
        "error" => (Tone::Danger, "runs.automation.outcome.error"),
        _ => return (Tone::Neutral, logs::plain(outcome)),
    };
    (tone, locale.text(key).to_owned())
}

fn current_status(entry: &ProjectEntry) -> AutomationStatus {
    #[cfg(test)]
    if let Some(status) = &entry.screens.runs.automation.status_override {
        return status.clone();
    }
    entry
        .automation
        .as_ref()
        .map(crate::run::automation::AutomationHandle::status)
        .unwrap_or_default()
}

pub(super) fn render_card(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let entry = &app.projects[index];
    let has_handle = entry.automation.is_some();
    let status = current_status(entry);
    let ui = &entry.screens.runs.automation;
    let open = ui.open;
    let (badge_tone, badge_label) = status_badge(locale, &status.phase);
    let is_picking = matches!(status.phase, AutomationPhase::Picking);
    let is_running_or_picking = matches!(
        status.phase,
        AutomationPhase::Picking | AutomationPhase::Running { .. }
    );
    let is_active_loop = matches!(
        status.phase,
        AutomationPhase::Waiting { .. }
            | AutomationPhase::Picking
            | AutomationPhase::Running { .. }
    );
    let is_paused = matches!(status.phase, AutomationPhase::Paused { .. });

    let r_toggle = root.to_path_buf();
    let r_toggle_btn = root.to_path_buf();
    let r_start = root.to_path_buf();
    let r_pause = root.to_path_buf();
    let r_check = root.to_path_buf();

    let header_left = h_flex()
        .id("runs-auto-header-toggle")
        .debug_selector(|| "runs-auto-card".into())
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(idx) = app.entry_index(&r_toggle) {
                app.projects[idx].screens.runs.automation.open =
                    !app.projects[idx].screens.runs.automation.open;
                cx.notify();
            }
        }))
        .child(
            Icon::new(if open {
                theme::icon::CHEVRON_DOWN
            } else {
                theme::icon::CHEVRON_RIGHT
            })
            .xsmall()
            .text_color(s.muted),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("runs.automation.title").to_owned()),
        )
        .when(is_picking, |row| row.child(Spinner::new().xsmall()))
        .child(
            div()
                .debug_selector(|| "runs-auto-status-badge".into())
                .child(theme::badge(badge_tone, badge_label, cx)),
        );

    let mut controls = h_flex().flex_shrink_0().items_center().gap(px(6.0));
    if is_active_loop {
        controls = controls.child(
            Button::new("runs-auto-pause")
                .debug_selector(|| "runs-auto-pause".into())
                .secondary()
                .xsmall()
                .disabled(!has_handle)
                .label(locale.text("runs.automation.action.pause").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(idx) = app.entry_index(&r_pause)
                        && let Some(handle) = &app.projects[idx].automation
                    {
                        handle.pause_loop();
                        cx.notify();
                    }
                })),
        );
    } else {
        let btn_label = if is_paused {
            locale.text("runs.automation.action.resume")
        } else {
            locale.text("runs.automation.action.start")
        }
        .to_owned();
        controls = controls.child(
            Button::new("runs-auto-start")
                .debug_selector(|| "runs-auto-start".into())
                .primary()
                .xsmall()
                .disabled(!has_handle)
                .icon(theme::icon::PLAY)
                .label(btn_label)
                .on_click(cx.listener(move |app, _, _, cx| {
                    let Some(idx) = app.entry_index(&r_start) else {
                        return;
                    };
                    let missing_flow = app.projects[idx]
                        .screens
                        .runs
                        .automation
                        .draft
                        .workflow_id
                        .trim()
                        .is_empty();
                    if missing_flow {
                        app.projects[idx].screens.runs.automation.open = true;
                    }
                    let dirty = app.projects[idx].screens.runs.automation.draft
                        != app.projects[idx].screens.runs.automation.saved;
                    if dirty {
                        let _ = save_settings(app, &r_start, Some(true), false, cx);
                    }
                    if let Some(idx) = app.entry_index(&r_start)
                        && let Some(handle) = &app.projects[idx].automation
                    {
                        handle.start_loop();
                        cx.notify();
                    }
                })),
        );
    }

    controls = controls
        .child(
            Button::new("runs-auto-check-now")
                .debug_selector(|| "runs-auto-check-now".into())
                .ghost()
                .xsmall()
                .icon(theme::icon::REFRESH)
                .disabled(!has_handle || is_running_or_picking)
                .label(locale.text("runs.automation.action.check_now").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let Some(idx) = app.entry_index(&r_check) else {
                        return;
                    };
                    let dirty = app.projects[idx].screens.runs.automation.draft
                        != app.projects[idx].screens.runs.automation.saved;
                    if dirty {
                        let _ = save_settings(app, &r_check, None, false, cx);
                    }
                    if let Some(idx) = app.entry_index(&r_check)
                        && let Some(handle) = &app.projects[idx].automation
                    {
                        handle.check_now();
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("runs-auto-toggle")
                .debug_selector(|| "runs-auto-toggle".into())
                .ghost()
                .xsmall()
                .icon(if open {
                    theme::icon::CHEVRON_DOWN
                } else {
                    theme::icon::CHEVRON_RIGHT
                })
                .tooltip(
                    locale
                        .text(if open {
                            "runs.automation.collapse"
                        } else {
                            "runs.automation.expand"
                        })
                        .to_owned(),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(idx) = app.entry_index(&r_toggle_btn) {
                        app.projects[idx].screens.runs.automation.open =
                            !app.projects[idx].screens.runs.automation.open;
                        cx.notify();
                    }
                })),
        );

    let mut card = v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(s.border)
        .bg(s.surface)
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(header_left)
                .child(controls),
        );

    if let AutomationPhase::Paused { reason } = &status.phase {
        card = card.child(
            div()
                .debug_selector(|| "runs-auto-paused-notice".into())
                .child(theme::notice(
                    Tone::Warning,
                    paused_notice(locale, reason),
                    cx,
                )),
        );
    }

    if let Some(err) = &status.last_error {
        let text = locale.format(
            "runs.automation.last_error",
            &[("error", &reason_text(locale, err))],
        );
        card = card.child(
            div()
                .debug_selector(|| "runs-auto-error-notice".into())
                .child(theme::notice(Tone::Danger, text, cx)),
        );
    }

    if open {
        card = card.child(render_expanded_body(app, index, root, locale, cx));
    }

    card.into_any_element()
}

fn render_expanded_body(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let ui = &app.projects[index].screens.runs.automation;
    let draft = &ui.draft;

    // Workflow dropdown.
    let cur_wf = draft.workflow_id.clone();
    let wf_label = if cur_wf.is_empty() {
        locale.text("runs.automation.workflow_choose").to_owned()
    } else {
        ui.workflows
            .iter()
            .find(|(id, _)| *id == cur_wf)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| cur_wf.clone())
    };
    let workflows_menu = ui.workflows.clone();
    let h_wf = cx.entity().clone();
    let r_wf = root.to_path_buf();
    let workflow_select = Button::new("runs-auto-workflow")
        .debug_selector(|| "runs-auto-workflow".into())
        .secondary()
        .small()
        .label(wf_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if workflows_menu.is_empty() {
                menu = menu.label(locale.text("runs.start.no_flows").to_owned());
            } else {
                for (id, name) in &workflows_menu {
                    let h = h_wf.clone();
                    let r = r_wf.clone();
                    let pick_id = id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(cur_wf == *id)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(idx) = app.entry_index(&r) {
                                        app.projects[idx]
                                            .screens
                                            .runs
                                            .automation
                                            .draft
                                            .workflow_id = pick_id.clone();
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
            }
            menu
        });

    // Picker mode dropdown.
    let cur_mode = draft.picker_mode;
    let h_mode = cx.entity().clone();
    let r_mode = root.to_path_buf();
    let picker_mode_select = Button::new("runs-auto-picker-mode")
        .debug_selector(|| "runs-auto-picker-mode".into())
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("runs.automation.picker.{}", cur_mode.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in TaskPickerMode::ALL {
                let h = h_mode.clone();
                let r = r_mode.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        locale
                            .text(&format!("runs.automation.picker.{}", mode.key()))
                            .to_owned(),
                    )
                    .checked(cur_mode == mode)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(idx) = app.entry_index(&r) {
                                app.projects[idx].screens.runs.automation.draft.picker_mode = mode;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    let interval_control: AnyElement = match &ui.interval_input {
        Some((entity, _)) => NumberInput::new(entity).small().into_any_element(),
        None => div().into_any_element(),
    };

    let top_grid = h_flex()
        .w_full()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().child(widgets::field(
            locale.text("runs.automation.workflow").to_owned(),
            None,
            workflow_select,
            cx,
        )))
        .child(div().w(px(160.0)).flex_shrink_0().child(widgets::field(
            locale.text("runs.automation.interval").to_owned(),
            None,
            interval_control,
            cx,
        )))
        .child(div().flex_1().min_w_0().child(widgets::field(
            locale.text("runs.automation.picker_mode").to_owned(),
            None,
            picker_mode_select,
            cx,
        )));

    let agent_section = (cur_mode == TaskPickerMode::Agent).then(|| {
        let cur_agent = draft.picker_profile_id.clone().unwrap_or_default();
        let agent_label = if cur_agent.is_empty() {
            locale.text("workflows.profile_choose").to_owned()
        } else {
            ui.agents
                .iter()
                .find(|(id, _)| *id == cur_agent)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| cur_agent.clone())
        };
        let agents_menu = ui.agents.clone();
        let h_agent = cx.entity().clone();
        let r_agent = root.to_path_buf();
        let agent_select = Button::new("runs-auto-picker-agent")
            .debug_selector(|| "runs-auto-picker-agent".into())
            .secondary()
            .small()
            .label(agent_label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                if agents_menu.is_empty() {
                    menu = menu.label(locale.text("workflows.no_agents").to_owned());
                } else {
                    for (id, name) in &agents_menu {
                        let h = h_agent.clone();
                        let r = r_agent.clone();
                        let aid = id.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(cur_agent == *id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(idx) = app.entry_index(&r) {
                                            app.projects[idx]
                                                .screens
                                                .runs
                                                .automation
                                                .draft
                                                .picker_profile_id = Some(aid.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                }
                menu
            });

        let prompt_control: AnyElement = match &ui.prompt_input {
            Some((entity, _)) => div()
                .debug_selector(|| "runs-auto-picker-prompt".into())
                .child(Textarea::new(entity).h(px(64.0)))
                .into_any_element(),
            None => div().into_any_element(),
        };

        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(widgets::field(
                locale.text("runs.automation.picker_agent").to_owned(),
                None,
                agent_select,
                cx,
            ))
            .child(widgets::field(
                locale.text("runs.automation.picker_prompt").to_owned(),
                None,
                prompt_control,
                cx,
            ))
    });

    let r_chain = root.to_path_buf();
    let r_done = root.to_path_buf();
    let r_pause = root.to_path_buf();
    let r_save = root.to_path_buf();

    let checkboxes = h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(14.0))
        .child(widgets::checkbox(
            "runs-auto-chain",
            locale.text("runs.automation.chain_on_success").to_owned(),
            draft.chain_on_success,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(idx) = app.entry_index(&r_chain) {
                    app.projects[idx]
                        .screens
                        .runs
                        .automation
                        .draft
                        .chain_on_success = *next;
                    cx.notify();
                }
            }),
        ))
        .child(widgets::checkbox(
            "runs-auto-mark-done",
            locale
                .text("runs.automation.mark_task_done_on_success")
                .to_owned(),
            draft.mark_task_done_on_success,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(idx) = app.entry_index(&r_done) {
                    app.projects[idx]
                        .screens
                        .runs
                        .automation
                        .draft
                        .mark_task_done_on_success = *next;
                    cx.notify();
                }
            }),
        ))
        .child(widgets::checkbox(
            "runs-auto-pause-fail",
            locale.text("runs.automation.pause_on_failure").to_owned(),
            draft.pause_on_failure,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(idx) = app.entry_index(&r_pause) {
                    app.projects[idx]
                        .screens
                        .runs
                        .automation
                        .draft
                        .pause_on_failure = *next;
                    cx.notify();
                }
            }),
        ));

    let save_row = h_flex().w_full().justify_end().child(
        Button::new("runs-auto-save")
            .debug_selector(|| "runs-auto-save".into())
            .primary()
            .small()
            .label(locale.text("runs.automation.save").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                let _ = save_settings(app, &r_save, None, true, cx);
            })),
    );

    let activity_section = render_activity(&ui.logs, locale, cx);

    v_flex()
        .id("runs-auto-body")
        .debug_selector(|| "runs-auto-body".into())
        .w_full()
        .max_h(px(420.0))
        .overflow_y_scrollbar()
        .pt(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .gap(px(10.0))
        .child(top_grid)
        .when_some(agent_section, |col, sec| col.child(sec))
        .child(checkboxes)
        .child(save_row)
        .child(activity_section)
        .into_any_element()
}

fn render_activity(logs: &[AutomationLogEntry], locale: Locale, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    let mut section = v_flex()
        .w_full()
        .pt(px(8.0))
        .border_t_1()
        .border_color(s.border)
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.secondary)
                .child(locale.text("runs.automation.activity.title").to_owned()),
        );

    if logs.is_empty() {
        return section.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("runs.automation.activity.empty").to_owned()),
        );
    }

    for entry in logs.iter().take(MAX_VISIBLE_LOGS) {
        let mode_chip = match entry.mode {
            TaskPickerMode::Priority => locale.text("runs.automation.mode_chip.priority"),
            TaskPickerMode::Agent => locale.text("runs.automation.mode_chip.agent"),
        }
        .to_owned();
        let title = entry
            .task_title
            .as_deref()
            .map(logs::plain)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| locale.text("runs.automation.activity.no_task").to_owned());
        let reason = reason_text(locale, &entry.reason);
        let (out_tone, out_label) = outcome_badge(locale, &entry.outcome);

        section = section.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(s.elevated)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.muted)
                                .child(minute(&entry.at)),
                        )
                        .child(theme::chip(mode_chip, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .truncate()
                                .child(title),
                        )
                        .when(!reason.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(s.muted)
                                    .truncate()
                                    .child(reason),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .child(theme::badge(out_tone, out_label, cx)),
                ),
        );
    }

    section
}
