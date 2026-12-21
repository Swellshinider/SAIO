//! The start run dialog.

use super::*;
use crate::theme::px;

// ---- Start Run modal -------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn render_start_dialog(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    starting: bool,
    has_runner: bool,
    tasks: &Options,
    flows: &Options,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let runs = &app.projects[index].screens.runs;
    let data = runs.data.as_ref().unwrap();
    let s = theme::surfaces(cx);

    let will_queue = data.active_runs.len() >= data.max_concurrent_runs.max(1) as usize;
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

    if data.hidden_flows > 0 {
        let count = data.hidden_flows.to_string();
        let mut hidden_box = v_flex().w_full().gap(px(4.0)).child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.format("runs.start.hidden", &[("count", &count)])),
        );
        for (name, refusal) in &data.hidden_reasons {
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
