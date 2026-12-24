//! Local triggers strip on the Runs screen: shows active trigger count, fail-closed Resume
//! button on reopen, toggleable inline create form, enable/disable toggle, and modal delete.

use gpui_kit::component::input::Input;

use super::*;
use crate::model::{ProjectTrigger, TriggerSpec, TriggerState};
use crate::theme::px;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TriggerKindOpt {
    #[default]
    Schedule,
    FileWatch,
    TaskEvent,
    GitEvent,
    FlowCompleted,
}

impl TriggerKindOpt {
    const ALL: [Self; 5] = [
        Self::Schedule,
        Self::FileWatch,
        Self::TaskEvent,
        Self::GitEvent,
        Self::FlowCompleted,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::FileWatch => "file_watch",
            Self::TaskEvent => "task_event",
            Self::GitEvent => "git_event",
            Self::FlowCompleted => "flow_completed",
        }
    }
}

pub(super) struct TriggerInputs {
    name: Entity<InputState>,
    interval: Entity<InputState>,
    directory: Entity<InputState>,
    pattern: Entity<InputState>,
    event: Entity<InputState>,
}

#[derive(Default)]
pub(super) struct TriggerUiState {
    pub(super) create_open: bool,
    pub(super) kind: TriggerKindOpt,
    pub(super) flow_id: Option<String>,
    pub(super) source_flow_id: Option<String>,
    pub(super) confirm_delete: Option<(String, String)>,
    inputs: Option<TriggerInputs>,
}

pub(super) fn ensure_trigger_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let needs = app.projects[index].screens.runs.triggers.create_open
        && app.projects[index].screens.runs.triggers.inputs.is_none();
    if !needs {
        return;
    }
    let placeholder = app.locale.text("runs.triggers.name_placeholder").to_owned();
    let name = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    let interval = cx.new(|cx| InputState::new(window, cx).default_value("300"));
    let directory = cx.new(|cx| InputState::new(window, cx).placeholder("data/input"));
    let pattern = cx.new(|cx| InputState::new(window, cx).default_value("*.csv"));
    let event = cx.new(|cx| InputState::new(window, cx).default_value("any"));
    app.projects[index].screens.runs.triggers.inputs = Some(TriggerInputs {
        name,
        interval,
        directory,
        pattern,
        event,
    });
}

pub(super) fn render_delete_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let (id, name) = app.projects[index]
        .screens
        .runs
        .triggers
        .confirm_delete
        .clone()?;
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let root_cancel = root.clone();
    let ask = Confirm {
        id: "runs-trigger-delete",
        title: locale.text("runs.triggers.delete_title").to_owned(),
        prompt: locale.text("runs.triggers.delete_body").to_owned(),
        subject: Some(name),
        extra: None,
        back: locale.text("common.cancel").to_owned(),
        accept: locale.text("common.delete").to_owned(),
        blocked: false,
    };
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&root_cancel) {
                app.projects[i].screens.runs.triggers.confirm_delete = None;
            }
        },
        move |app, cx| {
            if let Some(i) = app.entry_index(&root) {
                app.projects[i].screens.runs.triggers.confirm_delete = None;
                if let Mode::Project(ws) = &app.projects[i].mode {
                    match ws.store.delete_trigger(&id) {
                        Ok(()) => app
                            .toasts
                            .push(app.locale.text("runs.triggers.deleted"), Tone::Success),
                        Err(e) => app
                            .toasts
                            .push(super::super::error_text(app.locale, &e), Tone::Danger),
                    }
                    cx.notify();
                }
            }
        },
        cx,
    ))
}

pub(super) fn render_triggers_strip(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let Mode::Project(ws) = &app.projects[index].mode else {
        return None;
    };
    let triggers: Vec<ProjectTrigger> = ws.store.triggers().unwrap_or_default();
    let state: TriggerState = ws.store.trigger_state().unwrap_or_default();
    let flows: Vec<(String, String)> = app
        .app_store
        .as_ref()
        .and_then(|s| s.flows().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|f| (f.id, f.name))
        .collect();
    let ui = &app.projects[index].screens.runs.triggers;
    let s = theme::surfaces(cx);
    let enabled_count = triggers.iter().filter(|t| t.enabled).count();
    let title = if state.paused {
        locale.format(
            "runs.triggers.paused_title",
            &[("count", &enabled_count.to_string())],
        )
    } else {
        locale.format(
            "runs.triggers.title",
            &[("count", &enabled_count.to_string())],
        )
    };
    let root_resume = root.to_path_buf();
    let root_toggle_new = root.to_path_buf();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if state.paused {
                    theme::tone_colors(Tone::Warning, cx).fg
                } else {
                    s.text
                })
                .child(title),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .when(state.paused, |row| {
                    row.child(
                        Button::new("runs-triggers-resume")
                            .primary()
                            .xsmall()
                            .label(locale.text("runs.triggers.resume").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&root_resume)
                                    && let Mode::Project(ws) = &app.projects[i].mode
                                {
                                    let _ = ws.store.set_trigger_state(&TriggerState {
                                        paused: false,
                                        paused_reason: None,
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                })
                .child(
                    Button::new("runs-triggers-new-toggle")
                        .secondary()
                        .xsmall()
                        .icon(theme::icon::PLUS)
                        .label(locale.text("runs.triggers.new").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&root_toggle_new) {
                                let ui = &mut app.projects[i].screens.runs.triggers;
                                ui.create_open = !ui.create_open;
                                cx.notify();
                            }
                        })),
                ),
        );

    let mut strip = v_flex()
        .w_full()
        .px(px(14.0))
        .py(px(8.0))
        .gap(px(6.0))
        .bg(s.surface)
        .border_b_1()
        .border_color(s.border)
        .child(header);

    if ui.create_open
        && let Some(inp) = ui.inputs.as_ref()
    {
        let cur_kind = ui.kind;
        let cur_flow_id = ui
            .flow_id
            .clone()
            .or_else(|| flows.first().map(|(id, _)| id.clone()))
            .unwrap_or_default();
        let cur_flow_name = flows
            .iter()
            .find(|(id, _)| *id == cur_flow_id)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| locale.text("runs.triggers.choose_flow").to_owned());
        let cur_src_id = ui
            .source_flow_id
            .clone()
            .or_else(|| flows.first().map(|(id, _)| id.clone()))
            .unwrap_or_default();
        let cur_src_name = flows
            .iter()
            .find(|(id, _)| *id == cur_src_id)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| locale.text("runs.triggers.choose_flow").to_owned());

        let view = cx.entity().clone();
        let root_kind = root.to_path_buf();
        let kind_btn = Button::new("runs-trig-kind")
            .secondary()
            .xsmall()
            .label(
                locale
                    .text(&format!("runs.triggers.kind.{}", cur_kind.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for opt in TriggerKindOpt::ALL {
                    let v = view.clone();
                    let r = root_kind.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            locale
                                .text(&format!("runs.triggers.kind.{}", opt.key()))
                                .to_owned(),
                        )
                        .checked(cur_kind == opt)
                        .on_click(move |_, _, cx| {
                            v.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.runs.triggers.kind = opt;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        let view_f = cx.entity().clone();
        let root_f = root.to_path_buf();
        let flows_menu = flows.clone();
        let flow_btn = Button::new("runs-trig-flow")
            .secondary()
            .xsmall()
            .label(cur_flow_name)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in &flows_menu {
                    let v = view_f.clone();
                    let r = root_f.clone();
                    let fid = id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(cur_flow_id == *id)
                            .on_click(move |_, _, cx| {
                                v.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i].screens.runs.triggers.flow_id =
                                            Some(fid.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });

        let view_sf = cx.entity().clone();
        let root_sf = root.to_path_buf();
        let src_flows = flows.clone();
        let src_flow_btn = Button::new("runs-trig-src-flow")
            .secondary()
            .xsmall()
            .label(cur_src_name)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (id, name) in &src_flows {
                    let v = view_sf.clone();
                    let r = root_sf.clone();
                    let fid = id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(cur_src_id == *id)
                            .on_click(move |_, _, cx| {
                                v.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i].screens.runs.triggers.source_flow_id =
                                            Some(fid.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });

        let root_save = root.to_path_buf();
        let first_flow_fallback = flows.first().map(|(id, _)| id.clone()).unwrap_or_default();
        let mut form = v_flex()
            .w_full()
            .p(px(10.0))
            .gap(px(8.0))
            .rounded(px(6.0))
            .bg(s.canvas)
            .border_1()
            .border_color(s.border)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .items_end()
                    .child(div().flex_1().child(widgets::field(
                        locale.text("runs.triggers.name").to_owned(),
                        None,
                        Input::new(&inp.name).small(),
                        cx,
                    )))
                    .child(widgets::field(
                        locale.text("runs.triggers.workflow").to_owned(),
                        None,
                        flow_btn,
                        cx,
                    ))
                    .child(widgets::field(
                        locale.text("runs.triggers.type").to_owned(),
                        None,
                        kind_btn,
                        cx,
                    )),
            );

        let extra_row = match cur_kind {
            TriggerKindOpt::Schedule => h_flex().w_full().gap(px(8.0)).child(widgets::field(
                locale.text("runs.triggers.interval_seconds").to_owned(),
                None,
                Input::new(&inp.interval).small(),
                cx,
            )),
            TriggerKindOpt::FileWatch => h_flex()
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().child(widgets::field(
                    locale.text("runs.triggers.directory").to_owned(),
                    None,
                    Input::new(&inp.directory).small(),
                    cx,
                )))
                .child(div().flex_1().child(widgets::field(
                    locale.text("runs.triggers.pattern").to_owned(),
                    None,
                    Input::new(&inp.pattern).small(),
                    cx,
                ))),
            TriggerKindOpt::TaskEvent | TriggerKindOpt::GitEvent => {
                h_flex().w_full().gap(px(8.0)).child(widgets::field(
                    locale.text("runs.triggers.event").to_owned(),
                    None,
                    Input::new(&inp.event).small(),
                    cx,
                ))
            }
            TriggerKindOpt::FlowCompleted => h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    locale.text("runs.triggers.source_flow").to_owned(),
                    None,
                    src_flow_btn,
                    cx,
                ))
                .child(widgets::field(
                    locale.text("runs.triggers.on_status").to_owned(),
                    None,
                    Input::new(&inp.event).small(),
                    cx,
                )),
        };

        form = form.child(
            h_flex()
                .w_full()
                .items_end()
                .justify_between()
                .gap(px(8.0))
                .child(div().flex_1().child(extra_row))
                .child(
                    Button::new("runs-trig-save")
                        .primary()
                        .small()
                        .label(locale.text("runs.triggers.add").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let Some(i) = app.entry_index(&root_save) else {
                                return;
                            };
                            let (
                                kind,
                                flow_id,
                                src_flow_id,
                                name_v,
                                interval_v,
                                dir_v,
                                pat_v,
                                ev_v,
                            ) = {
                                let ui = &app.projects[i].screens.runs.triggers;
                                let Some(inp) = ui.inputs.as_ref() else {
                                    return;
                                };
                                (
                                    ui.kind,
                                    ui.flow_id
                                        .clone()
                                        .unwrap_or_else(|| first_flow_fallback.clone()),
                                    ui.source_flow_id
                                        .clone()
                                        .unwrap_or_else(|| first_flow_fallback.clone()),
                                    inp.name.read(cx).value().to_string(),
                                    inp.interval.read(cx).value().to_string(),
                                    inp.directory.read(cx).value().to_string(),
                                    inp.pattern.read(cx).value().to_string(),
                                    inp.event.read(cx).value().to_string(),
                                )
                            };
                            let spec = match kind {
                                TriggerKindOpt::Schedule => TriggerSpec::Schedule {
                                    interval_seconds: interval_v.trim().parse().unwrap_or(300),
                                },
                                TriggerKindOpt::FileWatch => TriggerSpec::FileWatch {
                                    directory: dir_v.trim().to_owned(),
                                    pattern: pat_v.trim().to_owned(),
                                    debounce_ms: 500,
                                },
                                TriggerKindOpt::TaskEvent => TriggerSpec::TaskEvent {
                                    event: if ev_v.trim().is_empty() {
                                        "any".into()
                                    } else {
                                        ev_v.trim().to_owned()
                                    },
                                },
                                TriggerKindOpt::GitEvent => TriggerSpec::GitEvent {
                                    event: if ev_v.trim().is_empty() {
                                        "any".into()
                                    } else {
                                        ev_v.trim().to_owned()
                                    },
                                },
                                TriggerKindOpt::FlowCompleted => TriggerSpec::FlowCompleted {
                                    source_flow_id: src_flow_id,
                                    on_status: if ev_v.trim().is_empty() {
                                        "any".into()
                                    } else {
                                        ev_v.trim().to_owned()
                                    },
                                },
                            };
                            let trig = ProjectTrigger {
                                name: name_v,
                                flow_id,
                                enabled: true,
                                spec,
                                ..ProjectTrigger::default()
                            };
                            if let Mode::Project(ws) = &app.projects[i].mode {
                                match ws.store.save_usable_trigger(app.app_store.as_ref(), &trig) {
                                    Ok(_) => {
                                        app.projects[i].screens.runs.triggers.create_open = false;
                                        app.projects[i].screens.runs.triggers.inputs = None;
                                        app.toasts.push(
                                            app.locale.text("runs.triggers.created"),
                                            Tone::Success,
                                        );
                                    }
                                    Err(e) => app.toasts.push(
                                        super::super::error_text(app.locale, &e),
                                        Tone::Danger,
                                    ),
                                }
                                cx.notify();
                            }
                        })),
                ),
        );
        strip = strip.child(form);
    }

    for (ti, trig) in triggers.into_iter().take(12).enumerate() {
        let tid = trig.id.clone();
        let tid_del = trig.id.clone();
        let tname_del = trig.name.clone();
        let next_enabled = !trig.enabled;
        let root_t = root.to_path_buf();
        let root_del = root.to_path_buf();
        let kind_key = format!("runs.triggers.kind.{}", trig.spec.kind_key());
        let kind_label = locale.text(&kind_key);
        let label = format!("{} · {kind_label}", trig.name);
        strip = strip.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(s.muted)
                        .truncate()
                        .child(label),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new(("runs-trigger-toggle", ti))
                                .ghost()
                                .xsmall()
                                .label(if trig.enabled {
                                    locale.text("runs.triggers.disable").to_owned()
                                } else {
                                    locale.text("runs.triggers.enable").to_owned()
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&root_t)
                                        && let Mode::Project(ws) = &app.projects[i].mode
                                        && let Ok(list) = ws.store.triggers()
                                        && let Some(mut item) =
                                            list.into_iter().find(|t| t.id == tid)
                                    {
                                        item.enabled = next_enabled;
                                        if let Err(e) = ws
                                            .store
                                            .save_usable_trigger(app.app_store.as_ref(), &item)
                                        {
                                            app.toasts.push(
                                                super::super::error_text(app.locale, &e),
                                                Tone::Danger,
                                            );
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new(("runs-trigger-delete", ti))
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::TRASH)
                                .tooltip(locale.text("common.delete").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&root_del) {
                                        app.projects[i].screens.runs.triggers.confirm_delete =
                                            Some((tid_del.clone(), tname_del.clone()));
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        );
    }

    Some(strip.into_any_element())
}
