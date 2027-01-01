//! Triggers: one sentence each, a switch, a menu, and one form to create and to edit.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;

use super::*;
use crate::i18n::Locale;
use crate::model::{
    INTERVAL_SECONDS, ProjectTrigger, RunTriggerKind, RunTriggerMeta, TriggerSpec, TriggerState,
};
use crate::run::logs::plain;
use crate::run::{RunTaskSource, StartRequest};
use crate::theme::px;

/// The kinds offered, by their stored name.
const KINDS: [&str; 5] = [
    "schedule",
    "file_watch",
    "task_event",
    "git_event",
    "flow_completed",
];

/// The values the store accepts for the event or status of `kind`, the default first.
fn events(kind: &str) -> &'static [&'static str] {
    match kind {
        "task_event" => &["any", "created", "status_changed"],
        "git_event" => &["any", "branch_changed", "head_changed"],
        "flow_completed" => &["any", "succeeded", "failed"],
        _ => &[],
    }
}

pub(super) struct Editor {
    /// Empty for a new trigger.
    pub(super) id: String,
    pub(super) kind: &'static str,
    pub(super) flow: String,
    pub(super) source: String,
    pub(super) event: String,
    pub(super) name: Entity<InputState>,
    pub(super) interval: Entity<InputState>,
    pub(super) directory: Entity<InputState>,
    pub(super) pattern: Entity<InputState>,
    pub(super) error: Option<String>,
    /// The choices and texts the form opened with.
    opened: Vec<String>,
}

impl Editor {
    fn values(&self, cx: &App) -> Vec<String> {
        let mut values = vec![
            self.kind.to_owned(),
            self.flow.clone(),
            self.source.clone(),
            self.event.clone(),
        ];
        values.extend(
            [&self.name, &self.interval, &self.directory, &self.pattern]
                .map(|input| input.read(cx).value().to_string()),
        );
        values
    }

    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.values(cx) != self.opened
    }
}

pub(super) fn open_editor(
    app: &mut SaioApp,
    root: &Path,
    id: Option<&str>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let locale = app.locale;
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let Some(list) = &app.projects[i].screens.runs.page.list else {
        return;
    };
    let found = id.and_then(|id| list.triggers.iter().find(|t| t.id == id));
    let first = |not: &str| {
        list.flows
            .iter()
            .find(|(id, _)| id != not)
            .map_or_else(String::new, |(id, _)| id.clone())
    };
    let flow = found.map_or_else(|| first(""), |t| t.flow_id.clone());
    let mut source = first(&flow);
    let (mut interval, mut directory, mut pattern, mut event) = (
        "300".to_owned(),
        String::new(),
        "*.csv".to_owned(),
        String::new(),
    );
    match found.map(|t| &t.spec) {
        Some(TriggerSpec::Schedule { interval_seconds }) => interval = interval_seconds.to_string(),
        Some(TriggerSpec::FileWatch {
            directory: d,
            pattern: p,
            ..
        }) => (directory, pattern) = (d.clone(), p.clone()),
        Some(TriggerSpec::TaskEvent { event: e } | TriggerSpec::GitEvent { event: e }) => {
            event = e.clone();
        }
        Some(TriggerSpec::FlowCompleted {
            source_flow_id,
            on_status,
        }) => (source, event) = (source_flow_id.clone(), on_status.clone()),
        None => {}
    }
    if event.is_empty() {
        event = "any".into();
    }
    let kind = found.map_or(KINDS[0], |t| t.spec.kind_key());
    let id = found.map_or_else(String::new, |t| t.id.clone());
    let name = found.map_or_else(String::new, |t| t.name.clone());
    let mut input = |value: String, placeholder: &str| {
        let placeholder = placeholder.to_owned();
        cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
        })
    };
    let mut editor = Editor {
        id,
        kind,
        flow,
        source,
        event,
        name: input(name, locale.text("runs.triggers.name_placeholder")),
        interval: input(interval, ""),
        directory: input(directory, "data/input"),
        pattern: input(pattern, "*.csv"),
        error: None,
        opened: Vec::new(),
    };
    editor.opened = editor.values(cx);
    app.projects[i].screens.runs.page.editor = Some(editor);
    cx.notify();
}

/// Stores the form over the trigger as it is stored now, or says why not in the form.
pub(super) fn save(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let locale = app.locale;
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let entry = &mut app.projects[i];
    let Mode::Project(ws) = &entry.mode else {
        return;
    };
    let page = &mut entry.screens.runs.page;
    let Some(form) = &mut page.editor else {
        return;
    };
    let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
    let interval = read(&form.interval)
        .parse::<u64>()
        .ok()
        .filter(|seconds| u32::try_from(*seconds).is_ok_and(|s| INTERVAL_SECONDS.contains(&s)));
    let stored = ws
        .store
        .triggers()
        .ok()
        .and_then(|list| list.into_iter().find(|t| t.id == form.id));
    let known_flow = |id: &str| {
        !page.list.as_ref().is_some_and(|list| list.flows_loaded)
            || page
                .list
                .as_ref()
                .is_some_and(|list| list.flows.iter().any(|(fid, _)| fid == id))
    };
    let refused = if form.kind == "schedule" && interval.is_none() {
        Some(locale.format(
            "runs.page.triggers.interval_invalid",
            &[
                ("min", &INTERVAL_SECONDS.start().to_string()),
                ("max", &INTERVAL_SECONDS.end().to_string()),
            ],
        ))
    } else if form.flow.is_empty() {
        Some(locale.text("runs.page.triggers.flow_required").to_owned())
    } else if !known_flow(&form.flow) {
        Some(locale.text("error.workflow_not_found").to_owned())
    } else if form.kind == "flow_completed" && form.source.is_empty() {
        Some(locale.text("runs.page.triggers.source_required").to_owned())
    } else if form.kind == "flow_completed" && !known_flow(&form.source) {
        Some(locale.text("error.workflow_not_found").to_owned())
    } else if !form.id.is_empty() && stored.is_none() {
        Some(locale.text("error.not_found").to_owned())
    } else {
        None
    };
    if let Some(text) = refused {
        form.error = Some(text);
        cx.notify();
        return;
    }
    let mut trigger = stored.unwrap_or_else(|| ProjectTrigger {
        enabled: true,
        ..ProjectTrigger::default()
    });
    let debounce_ms = match trigger.spec {
        TriggerSpec::FileWatch { debounce_ms, .. } => debounce_ms,
        _ => 500,
    };
    let event = form.event.clone();
    trigger.name = read(&form.name);
    trigger.flow_id = form.flow.clone();
    trigger.spec = match form.kind {
        "file_watch" => TriggerSpec::FileWatch {
            directory: read(&form.directory),
            pattern: read(&form.pattern),
            debounce_ms,
        },
        "task_event" => TriggerSpec::TaskEvent { event },
        "git_event" => TriggerSpec::GitEvent { event },
        "flow_completed" => TriggerSpec::FlowCompleted {
            source_flow_id: form.source.clone(),
            on_status: event,
        },
        _ => TriggerSpec::Schedule {
            interval_seconds: interval.unwrap_or_default(),
        },
    };
    match ws
        .store
        .save_usable_trigger(app.app_store.as_ref(), &trigger)
    {
        Ok(_) => {
            let key = if form.id.is_empty() {
                "runs.triggers.created"
            } else {
                "runs.triggers.saved"
            };
            app.toasts.push(locale.text(key), Tone::Success);
            page.editor = None;
            page.mark_stale();
            app.schedule_poll_if_needed(cx);
        }
        Err(error) => form.error = Some(error_text(locale, &error)),
    }
    cx.notify();
}

/// Writes to the project's store, says a failure, and reads the lists again.
fn write(
    app: &mut SaioApp,
    root: &Path,
    cx: &mut Context<SaioApp>,
    change: impl FnOnce(&crate::store::Store, Option<&crate::store::Store>) -> crate::error::Result<()>,
) -> bool {
    let Some(i) = app.entry_index(root) else {
        return false;
    };
    let entry = &mut app.projects[i];
    let Mode::Project(ws) = &entry.mode else {
        return false;
    };
    let done = change(&ws.store, app.app_store.as_ref());
    entry.screens.runs.page.mark_stale();
    if let Err(error) = &done {
        app.toasts.push(error_text(app.locale, error), Tone::Danger);
    }
    app.schedule_poll_if_needed(cx);
    cx.notify();
    done.is_ok()
}

pub(super) fn delete(app: &mut SaioApp, root: &Path, id: &str, cx: &mut Context<SaioApp>) {
    if write(app, root, cx, |store, _| store.delete_trigger(id)) {
        app.toasts
            .push(app.locale.text("runs.triggers.deleted"), Tone::Success);
    }
}

/// Starts the trigger's workflow as the operator's own start, so its conversation opens. It
/// carries none of the inputs a real firing would.
pub(super) fn run_now(app: &mut SaioApp, root: &Path, id: &str, cx: &mut Context<SaioApp>) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let entry = &mut app.projects[i];
    let Some(trigger) = entry
        .screens
        .runs
        .page
        .list
        .as_ref()
        .and_then(|list| list.triggers.iter().find(|t| t.id == id))
    else {
        return;
    };
    let request = StartRequest {
        flow_id: trigger.flow_id.clone(),
        flow_version: None,
        task: RunTaskSource::None {
            inputs: Default::default(),
            trigger: RunTriggerMeta {
                kind: RunTriggerKind::Manual,
                label: trigger.name.clone(),
                source_run_id: None,
                chain: vec![trigger.flow_id.clone()],
            },
        },
        thread_target: None,
        queue_if_full: true,
        from_queue_id: None,
    };
    let started = match &entry.runner {
        Some(runner) => runner.start_request(request),
        None => Err(crate::error::Error::Validation("invalid_state")),
    };
    match started {
        Ok(()) => {
            entry.screens.runs.dismiss_problem();
            entry.screens.runs.follow_next();
        }
        Err(error) => {
            entry.screens.runs.problem(error.code());
            app.toasts
                .push(error_text(app.locale, &error), Tone::Danger);
        }
    }
    app.schedule_poll_if_needed(cx);
    cx.notify();
}

/// "When ... → workflow".
pub(super) fn sentence(
    locale: Locale,
    spec: &TriggerSpec,
    flow_id: &str,
    flows: &[(String, String)],
    flows_loaded: bool,
) -> String {
    let name = |id: &str| {
        plain(flows.iter().find(|(flow, _)| flow == id).map_or_else(
            || {
                if flows_loaded {
                    locale.text("runs.page.deleted_workflow")
                } else {
                    id
                }
            },
            |(_, name)| name.as_str(),
        ))
    };
    let or_any = |event: &str| {
        if event.is_empty() {
            "any".to_owned()
        } else {
            event.to_owned()
        }
    };
    let when = match spec {
        TriggerSpec::Schedule { interval_seconds } => locale.format(
            "runs.page.triggers.when.schedule",
            &[("every", &super::tasks::every(*interval_seconds))],
        ),
        TriggerSpec::FileWatch {
            directory, pattern, ..
        } => {
            let pattern = if pattern.is_empty() { "*" } else { pattern };
            let directory = if directory.is_empty() {
                locale.text("runs.page.triggers.project_folder").to_owned()
            } else {
                plain(directory)
            };
            locale.format(
                "runs.page.triggers.when.file_watch",
                &[("pattern", &plain(pattern)), ("directory", &directory)],
            )
        }
        TriggerSpec::TaskEvent { event } => locale
            .text(&format!("runs.page.triggers.when.task.{}", or_any(event)))
            .to_owned(),
        TriggerSpec::GitEvent { event } => locale
            .text(&format!("runs.page.triggers.when.git.{}", or_any(event)))
            .to_owned(),
        TriggerSpec::FlowCompleted {
            source_flow_id,
            on_status,
        } => locale.format(
            &format!("runs.page.triggers.when.flow.{}", or_any(on_status)),
            &[("source", &name(source_flow_id))],
        ),
    };
    format!("{when} → {}", name(flow_id))
}

pub(super) fn section(app: &SaioApp, index: usize, root: &Path, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let Some(list) = &app.projects[index].screens.runs.page.list else {
        return div();
    };
    // With no triggers there is nothing to resume.
    let paused = (list.triggers_paused && !list.triggers.is_empty()).then(|| {
        h_flex()
            .items_center()
            .gap(px(8.0))
            .child(theme::badge(
                Tone::Warning,
                locale.text("runs.page.triggers.paused").to_owned(),
                cx,
            ))
            .child(
                Button::new("runs-triggers-resume")
                    .debug_selector(|| "runs-triggers-resume".into())
                    .primary()
                    .small()
                    .label(locale.text("runs.triggers.resume").to_owned())
                    .on_click(click(root, cx, |app, root, _, cx| {
                        write(app, root, cx, |store, _| {
                            store.set_trigger_state(&TriggerState::default())
                        });
                    })),
            )
            .into_any_element()
    });

    let mut found = Vec::new();
    for trigger in &list.triggers {
        let id = trigger.id.clone();
        let fired = trigger.last_fired_at.as_deref().map_or_else(
            || locale.text("runs.page.triggers.never").to_owned(),
            |at| {
                locale.format(
                    "runs.page.triggers.last_fired",
                    &[("at", &runs::format_minute(at))],
                )
            },
        );
        let (r_toggle, t_toggle) = (root.to_path_buf(), id.clone());
        let toggle = Switch::new(SharedString::from(format!("trigger-on-{id}")))
            .small()
            .checked(trigger.enabled)
            .on_change(cx.listener(move |app, on: &bool, _, cx| {
                let (on, id) = (*on, t_toggle.clone());
                write(app, &r_toggle, cx, |store, app_store| {
                    let mut trigger = store
                        .triggers()?
                        .into_iter()
                        .find(|t| t.id == id)
                        .ok_or(crate::error::Error::Validation("not_found"))?;
                    trigger.enabled = on;
                    store.save_usable_trigger(app_store, &trigger).map(drop)
                });
            }));

        let missing_target_flow =
            list.flows_loaded && !list.flows.iter().any(|(fid, _)| fid == &trigger.flow_id);
        let missing_flow = missing_target_flow
            || (list.flows_loaded
                && matches!(
                    &trigger.spec,
                    TriggerSpec::FlowCompleted { source_flow_id, .. }
                        if !list.flows.iter().any(|(fid, _)| fid == source_flow_id)
                ));
        let view = cx.entity().clone();
        let (r_menu, t_menu, name) = (root.to_path_buf(), id.clone(), trigger.name.clone());
        let menu_selector = format!("trigger-menu-{id}");
        let menu = Button::new(SharedString::from(menu_selector.clone()))
            .debug_selector(move || menu_selector.clone())
            .ghost()
            .small()
            .label("⋯")
            .tooltip(locale.text("runs.page.triggers.more").to_owned())
            .dropdown_menu(move |menu, _, _| {
                let (view_edit, root_edit, id_edit) =
                    (view.clone(), r_menu.clone(), t_menu.clone());
                let (view_run, root_run, id_run) = (view.clone(), r_menu.clone(), t_menu.clone());
                let (view_del, root_del, id_del) = (view.clone(), r_menu.clone(), t_menu.clone());
                let name = name.clone();
                menu.item(
                    PopupMenuItem::new(locale.text("runs.page.triggers.edit").to_owned()).on_click(
                        move |_, window, cx| {
                            view_edit.update(cx, |app, cx| {
                                open_editor(app, &root_edit, Some(&id_edit), window, cx);
                            });
                        },
                    ),
                )
                .item(
                    PopupMenuItem::new(locale.text("runs.page.triggers.run_now").to_owned())
                        .disabled(missing_target_flow)
                        .on_click(move |_, _, cx| {
                            view_run.update(cx, |app, cx| run_now(app, &root_run, &id_run, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new(locale.text("common.delete").to_owned()).on_click(
                        move |_, _, cx| {
                            view_del.update(cx, |app, cx| {
                                let ask = Ask::DeleteTrigger(id_del.clone(), plain(&name));
                                update(app, &root_del, cx, |page| page.confirm = Some(ask));
                            });
                        },
                    ),
                )
            });

        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(s.text)
                    .truncate()
                    .child(plain(&trigger.name)),
            )
            .child(div().text_sm().text_color(s.secondary).child(sentence(
                locale,
                &trigger.spec,
                &trigger.flow_id,
                &list.flows,
                list.flows_loaded,
            )))
            .when(missing_flow, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme::tone_colors(Tone::Warning, cx).fg)
                        .child(locale.text("runs.triggers.workflow_deleted").to_owned()),
                )
            })
            .child(div().text_xs().text_color(s.muted).child(fired));
        found.push(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(10.0))
                .child(text)
                .child(toggle)
                .child(menu)
                .into_any_element(),
        );
    }

    let body = rows(found, locale.text("runs.page.triggers.empty"), cx);
    super::section(locale.text("runs.page.triggers.title"), paused, body, cx)
}

/// A dropdown that sets one choice of the open form.
fn select(
    id: &'static str,
    current: &str,
    options: Vec<(String, String)>,
    empty: &str,
    set: impl Fn(&mut Editor, &str) + Clone + 'static,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let label = options
        .iter()
        .find(|(value, _)| value == current)
        .map_or_else(|| empty.to_owned(), |(_, name)| name.clone());
    let current = current.to_owned();
    let view = cx.entity().clone();
    let root = root.to_path_buf();
    Button::new(id)
        .debug_selector(move || id.into())
        .outline()
        .small()
        .w_full()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for (value, name) in &options {
                let (view, root, set) = (view.clone(), root.clone(), set.clone());
                let picked = value.clone();
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(current == *value)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |app, cx| {
                                update(app, &root, cx, |page| {
                                    if let Some(form) = &mut page.editor {
                                        set(form, &picked);
                                        form.error = None;
                                    }
                                });
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

pub(super) fn modal(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let page = &app.projects[index].screens.runs.page;
    let form = page.editor.as_ref()?;
    let flows_loaded = page.list.as_ref().is_some_and(|list| list.flows_loaded);
    let flows: Vec<(String, String)> = page
        .list
        .as_ref()
        .map(|list| list.flows.clone())
        .unwrap_or_default();
    let choose = locale.text("runs.triggers.choose_flow").to_owned();
    let deleted_label = locale.text("runs.page.deleted_workflow").to_owned();
    let flow_missing =
        flows_loaded && !form.flow.is_empty() && !flows.iter().any(|(id, _)| *id == form.flow);
    let source_missing = form.kind == "flow_completed"
        && flows_loaded
        && !form.source.is_empty()
        && !flows.iter().any(|(id, _)| *id == form.source);
    let labelled = |label: &str, control: AnyElement, cx: &App| {
        widgets::field(locale.text(label).to_owned(), None, control, cx).min_w_0()
    };
    let text = |input: &Entity<InputState>| Input::new(input).small().into_any_element();
    let part = |key: &str| {
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(s.text)
            .child(locale.text(key).to_owned())
    };

    let kinds = KINDS
        .iter()
        .map(|kind| {
            let key = format!("runs.triggers.kind.{kind}");
            ((*kind).to_owned(), locale.text(&key).to_owned())
        })
        .collect();
    let kind = select(
        "automations-trigger-kind",
        form.kind,
        kinds,
        "",
        |form, picked| {
            if let Some(kind) = KINDS.into_iter().find(|k| *k == picked)
                && kind != form.kind
            {
                form.kind = kind;
                form.event = "any".into();
            }
        },
        root,
        cx,
    );
    let mut body = v_flex()
        .w_full()
        .gap(px(10.0))
        .child(part("runs.page.triggers.part_when"))
        .child(labelled("runs.triggers.type", kind, cx));

    let event_select = |cx: &mut Context<SaioApp>| {
        let options = events(form.kind)
            .iter()
            .map(|event| {
                let key = format!("runs.page.triggers.event.{event}");
                ((*event).to_owned(), locale.text(&key).to_owned())
            })
            .collect();
        select(
            "automations-trigger-event",
            &form.event,
            options,
            "",
            |form, picked| form.event = picked.to_owned(),
            root,
            cx,
        )
    };
    match form.kind {
        "schedule" => {
            body = body.child(labelled(
                "runs.triggers.interval_seconds",
                text(&form.interval),
                cx,
            ));
        }
        "file_watch" => {
            body = body.child(widgets::field_row(
                labelled("runs.triggers.directory", text(&form.directory), cx),
                labelled("runs.triggers.pattern", text(&form.pattern), cx),
            ));
        }
        "flow_completed" => {
            let source_empty = if source_missing {
                &deleted_label
            } else {
                &choose
            };
            let source = select(
                "automations-trigger-source",
                &form.source,
                flows.clone(),
                source_empty,
                |form, picked| form.source = picked.to_owned(),
                root,
                cx,
            );
            let status = event_select(cx);
            body = body.child(widgets::field_row(
                labelled("runs.triggers.source_flow", source, cx),
                labelled("runs.triggers.on_status", status, cx),
            ));
        }
        _ => {
            let event = event_select(cx);
            body = body.child(labelled("runs.triggers.event", event, cx));
        }
    }

    let flow_empty = if flow_missing {
        &deleted_label
    } else {
        &choose
    };
    let flow = select(
        "automations-trigger-flow",
        &form.flow,
        flows,
        flow_empty,
        |form, picked| form.flow = picked.to_owned(),
        root,
        cx,
    );
    let name = div()
        .debug_selector(|| "automations-trigger-name".into())
        .w_full()
        .min_w_0()
        .child(Input::new(&form.name).small())
        .into_any_element();
    body = body
        .child(part("runs.page.triggers.part_then"))
        .child(labelled("runs.triggers.workflow", flow, cx))
        .when(flow_missing || source_missing, |col| {
            col.child(
                div()
                    .debug_selector(|| "automations-trigger-workflow-deleted-hint".into())
                    .child(theme::notice(
                        Tone::Warning,
                        locale
                            .text("runs.automation.workflow_deleted_hint")
                            .to_owned(),
                        cx,
                    )),
            )
        })
        .child(labelled("runs.triggers.name", name, cx));
    if let Some(error) = &form.error {
        body = body.child(
            div()
                .debug_selector(|| "automations-trigger-error".into())
                .child(theme::notice(Tone::Danger, error.clone(), cx)),
        );
    }

    let title = if form.id.is_empty() {
        "runs.triggers.new"
    } else {
        "runs.page.triggers.edit_title"
    };
    let footer = h_flex()
        .w_full()
        .justify_end()
        .gap(px(8.0))
        .child(
            Button::new("automations-trigger-cancel")
                .debug_selector(|| "automations-trigger-cancel".into())
                .outline()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(click(root, cx, |app, root, _, cx| {
                    if let Some(i) = app.entry_index(root) {
                        leave(app, i, Then::Close, cx);
                    }
                })),
        )
        .child(
            Button::new("automations-trigger-save")
                .debug_selector(|| "automations-trigger-save".into())
                .primary()
                .small()
                .label(locale.text("runs.page.triggers.save").to_owned())
                .on_click(click(root, cx, |app, root, _, cx| save(app, root, cx))),
        );
    Some(super::modal(
        locale.text(title).to_owned(),
        body,
        footer,
        root,
        cx,
    ))
}
