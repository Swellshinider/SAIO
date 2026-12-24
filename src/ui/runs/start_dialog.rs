//! The start run dialog.

use super::*;
use crate::theme::px;

/// What the dialog offers, as (id, name) lists.
pub(super) struct Options {
    pub(super) tasks: Vec<(String, String)>,
    pub(super) flows: Vec<(String, String)>,
    /// Workflows that cannot start: how many, and the first of them with the reason.
    pub(super) hidden: usize,
    pub(super) hidden_reasons: Vec<(String, Refusal)>,
    /// The project is at its limit, so a start waits in the queue.
    will_queue: bool,
}

pub(super) fn load_options(store: &Store, app_store: Option<&Store>) -> Result<Options> {
    let (flows, hidden) = match app_store {
        Some(app_store) => startable_flows(app_store)?,
        None => (Vec::new(), Vec::new()),
    };
    let limit = store.budget()?.max_concurrent_runs.max(1) as usize;
    Ok(Options {
        tasks: store
            .tasks()?
            .into_iter()
            .filter(startable)
            .map(|t| (t.id, t.title))
            .collect(),
        flows: flows.into_iter().map(|f| (f.id, f.name)).collect(),
        hidden: hidden.len(),
        hidden_reasons: hidden.into_iter().take(MAX_HIDDEN_SHOWN).collect(),
        will_queue: store.active_runs()?.len() >= limit,
    })
}

/// Makes a pick valid: the stored id if it is still offered, else the first. An empty task
/// pick is "no task" and stays.
pub(super) fn keep_picks(state: &mut State, options: &Options) {
    let gone = state.task.as_ref().is_none_or(|current| {
        !current.is_empty() && !options.tasks.iter().any(|(id, _)| id == current)
    });
    if gone {
        state.task = options.tasks.first().map(|(id, _)| id.clone());
    }
    if !options.flows.is_empty() {
        state.flow = Some(options.flows[pick(&state.flow, &options.flows)].0.clone());
    }
}

pub(crate) fn render(
    app: &mut SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let entry = &mut app.projects[index];
    let runs = &mut entry.screens.runs;
    if !runs.start_open {
        return None;
    }
    if runs.start.is_none() {
        let Mode::Project(ws) = &entry.mode else {
            return None;
        };
        match load_options(&ws.store, app.app_store.as_ref()) {
            Ok(options) => runs.start = Some(options),
            Err(error) => {
                runs.start_open = false;
                runs.problem(error.code());
                app.toasts
                    .push(crate::ui::error_text(app.locale, &error), Tone::Danger);
                cx.notify();
                return None;
            }
        }
    }
    let options = runs.start.take()?;
    keep_picks(runs, &options);
    let locale = app.locale;
    let root = entry.root.clone();
    let has_runner = entry.runner.is_some();
    let starting = entry.runner.as_ref().is_some_and(Runner::starting);
    let dialog = render_card(
        app, index, &root, locale, starting, has_runner, &options, cx,
    );
    app.projects[index].screens.runs.start = Some(options);
    Some(dialog)
}

#[allow(clippy::too_many_arguments)]
fn render_card(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    starting: bool,
    has_runner: bool,
    options: &Options,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let (tasks, flows) = (&options.tasks, &options.flows);
    let runs = &app.projects[index].screens.runs;
    let s = theme::surfaces(cx);

    let will_queue = options.will_queue;
    let reason = if !has_runner {
        Some("runs.start.unavailable")
    } else if flows.is_empty() {
        Some("runs.start.no_flows")
    } else {
        None
    };

    let mut card = theme::card(cx)
        .id("runs-start-modal-card")
        .w(px(480.0))
        .max_w(px(520.0))
        .gap(px(14.0))
        .shadow_xl()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(s.text)
                .child(locale.text("runs.start.title").to_owned()),
        );

    {
        let current_id = runs.task.clone().unwrap_or_default();
        let current_name = if current_id.is_empty() {
            locale.text("runs.start.no_task_option").to_owned()
        } else {
            tasks.iter().find(|(id, _)| *id == current_id).map_or_else(
                || locale.text("runs.start.no_task_option").to_owned(),
                |(_, name)| name.clone(),
            )
        };
        let opts = tasks.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        let no_task_label = locale.text("runs.start.no_task_option").to_owned();
        card = card.child(widgets::field(
            locale.text("runs.start.task").to_owned(),
            None,
            Button::new("runs-start-task-select")
                .outline()
                .small()
                .w_full()
                .dropdown_caret(true)
                .label(current_name)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    let root_none = root_menu.clone();
                    let view_none = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(no_task_label.clone())
                            .checked(current_id.is_empty())
                            .on_click(move |_, _, cx| {
                                view_none.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&root_none) {
                                        app.projects[i].screens.runs.task = Some(String::new());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                    for (id, name) in &opts {
                        let checked = *id == current_id;
                        let picked = id.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                                move |_, _, cx| {
                                    view_item.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&root_item) {
                                            app.projects[i].screens.runs.task =
                                                Some(picked.clone());
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    menu
                }),
            cx,
        ));
    }

    if !flows.is_empty() {
        let idx = pick(&runs.flow, flows);
        let current_name = flows[idx].1.clone();
        let current_id = flows[idx].0.clone();
        let opts = flows.clone();
        let root_menu = root.to_path_buf();
        let view = cx.entity().clone();
        card = card.child(widgets::field(
            locale.text("runs.start.workflow").to_owned(),
            None,
            Button::new("runs-start-flow-select")
                .outline()
                .small()
                .w_full()
                .dropdown_caret(true)
                .label(current_name)
                .dropdown_menu(move |mut menu, _win, _cx| {
                    for (id, name) in &opts {
                        let checked = *id == current_id;
                        let picked = id.clone();
                        let root_item = root_menu.clone();
                        let view_item = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                                move |_, _, cx| {
                                    view_item.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&root_item) {
                                            app.projects[i].screens.runs.flow =
                                                Some(picked.clone());
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                    }
                    menu
                }),
            cx,
        ));
    }

    if starting {
        card = card.child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(Spinner::new().xsmall())
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(locale.text("runs.starting").to_owned()),
                ),
        );
    } else if let Some(reason_key) = reason {
        card = card.child(theme::notice(
            Tone::Warning,
            locale.text(reason_key).to_owned(),
            cx,
        ));
    } else if will_queue {
        card = card.child(theme::notice(
            Tone::Info,
            locale.text("runs.start.will_queue").to_owned(),
            cx,
        ));
    }

    if options.hidden > 0 {
        let count = options.hidden.to_string();
        let mut hidden_box = v_flex().w_full().gap(px(4.0)).child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.format("runs.start.hidden", &[("count", &count)])),
        );
        for (name, refusal) in &options.hidden_reasons {
            let why = refusal.text(locale);
            let text = locale.format("runs.start.hidden_why", &[("flow", name), ("why", &why)]);
            hidden_box = hidden_box.child(div().text_xs().text_color(s.muted).child(text));
        }
        card = card.child(hidden_box);
    }

    let root_cancel = root.to_path_buf();
    let root_bg = root.to_path_buf();
    let root_go = root.to_path_buf();
    card = card.child(
        h_flex()
            .w_full()
            .justify_end()
            .gap(px(8.0))
            .pt(px(4.0))
            .child(
                Button::new("runs-start-cancel")
                    .outline()
                    .small()
                    .label(locale.text("common.cancel").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_cancel) {
                            app.projects[idx].screens.runs.start_open = false;
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("runs-start-submit")
                    .primary()
                    .small()
                    .disabled(reason.is_some())
                    .label(locale.text("runs.start.button").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(idx) = app.entry_index(&root_go) {
                            app.projects[idx].screens.runs.start_open = false;
                        }
                        dispatch_act(app, &root_go, Act::Start, cx);
                    })),
            ),
    );

    div()
        .id("runs-start-backdrop")
        .debug_selector(|| "runs-start-modal".into())
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().overlay)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(idx) = app.entry_index(&root_bg) {
                    app.projects[idx].screens.runs.start_open = false;
                    cx.notify();
                }
            }),
        )
        .child(card)
        .into_any_element()
}
