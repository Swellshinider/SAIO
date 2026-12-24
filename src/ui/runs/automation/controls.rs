//! What the settings form and the task picker step share: the pick menus and saving one setting.

use super::*;

impl UiState {
    pub(in crate::ui) fn saved(&self) -> &AutomationConfig {
        &self.saved
    }

    pub(in crate::ui) fn agents(&self) -> &[(String, String)] {
        &self.agents
    }

    /// The interval of the task picker step this project runs for `workflow_id`, if it has one.
    pub(in crate::ui) fn card_seconds(&self, workflow_id: &str) -> Option<u32> {
        self.card_seconds.get(workflow_id).copied()
    }
}

/// Applies one change to the stored settings and tells the worker. The settings form's unsaved edits
/// stay unsaved.
pub(in crate::ui) fn update_config(
    app: &mut SaioApp,
    root: &Path,
    change: impl Fn(&mut AutomationConfig),
    cx: &mut Context<SaioApp>,
) -> bool {
    let locale = app.locale;
    let Some(idx) = app.entry_index(root) else {
        return false;
    };
    let entry = &mut app.projects[idx];
    let Mode::Project(ws) = &entry.mode else {
        return false;
    };
    let saved = ws.store.automation_config().and_then(|mut config| {
        change(&mut config);
        ws.store.save_automation_config(&config)
    });
    cx.notify();
    match saved {
        Ok(saved) => {
            let ui = &mut entry.screens.runs.automation;
            let prompt = ui.draft.picker_prompt.clone();
            // A draft without edits takes what was stored, which the store may have cleaned.
            if ui.draft == ui.saved {
                ui.draft = saved.clone();
            } else {
                change(&mut ui.draft);
            }
            if ui.draft.picker_prompt != prompt {
                ui.prompt_input = None;
            }
            ui.saved = saved;
            if let Some(handle) = &entry.automation {
                handle.reload_config();
            }
            true
        }
        Err(err) => {
            app.toasts
                .push(crate::ui::error_text(locale, &err), Tone::Danger);
            false
        }
    }
}

/// Makes `workflow_id` the project's task picker and starts checking.
pub(in crate::ui) fn activate(
    app: &mut SaioApp,
    root: &Path,
    workflow_id: &str,
    cx: &mut Context<SaioApp>,
) {
    let change = |config: &mut AutomationConfig| {
        config.enabled = true;
        config.workflow_id = workflow_id.to_owned();
    };
    if update_config(app, root, change, cx) {
        resume(app, root);
    }
}

pub(in crate::ui) fn resume(app: &SaioApp, root: &Path) {
    if let Some(handle) = app.entry(root).and_then(|e| e.automation.as_ref()) {
        handle.start_loop();
    }
}

pub(in crate::ui) fn deactivate(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    // Pausing first cancels an AI pick in progress, which would otherwise still start a run.
    if let Some(handle) = app.entry(root).and_then(|e| e.automation.as_ref()) {
        handle.pause_loop();
    }
    update_config(app, root, |config| config.enabled = false, cx);
}

/// The dropdown of how the next task is picked.
pub(in crate::ui) fn mode_menu(
    id: &'static str,
    current: TaskPickerMode,
    locale: Locale,
    set: impl Fn(&mut SaioApp, TaskPickerMode, &mut Context<SaioApp>) + Clone + 'static,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let h = cx.entity().clone();
    let label = move |mode: TaskPickerMode| {
        locale
            .text(&format!("runs.automation.picker.{}", mode.key()))
            .to_owned()
    };
    Button::new(id)
        .debug_selector(move || id.into())
        .secondary()
        .small()
        .label(label(current))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in TaskPickerMode::ALL {
                let (h, set) = (h.clone(), set.clone());
                menu = menu.item(
                    PopupMenuItem::new(label(mode))
                        .checked(current == mode)
                        .on_click(move |_, _, cx| h.update(cx, |app, cx| set(app, mode, cx))),
                );
            }
            menu
        })
        .into_any_element()
}

/// The dropdown of the agent profile an AI pick runs as.
pub(in crate::ui) fn agent_menu(
    id: &'static str,
    current: String,
    agents: &[(String, String)],
    locale: Locale,
    set: impl Fn(&mut SaioApp, String, &mut Context<SaioApp>) + Clone + 'static,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let h = cx.entity().clone();
    let label = if current.is_empty() {
        locale.text("workflows.profile_choose").to_owned()
    } else {
        agents
            .iter()
            .find(|(agent, _)| *agent == current)
            .map_or_else(|| current.clone(), |(_, name)| name.clone())
    };
    let agents = agents.to_vec();
    Button::new(id)
        .debug_selector(move || id.into())
        .secondary()
        .small()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if agents.is_empty() {
                menu = menu.label(locale.text("workflows.no_agents").to_owned());
            }
            for (agent, name) in &agents {
                let (h, set, pick) = (h.clone(), set.clone(), agent.clone());
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(current == *agent)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| set(app, pick.clone(), cx))
                        }),
                );
            }
            menu
        })
        .into_any_element()
}
