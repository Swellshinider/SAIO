//! The Kanban columns and task cards.

use super::*;
use crate::theme::px;

/// The search field and the priority filter above the columns.
pub(super) fn render_filters(
    app: &mut SaioApp,
    index: usize,
    root: &Path,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let input = ensure_search_input(app, index, root, window, cx);
    let priority = app.projects[index].screens.tasks.priority;
    let priority_label = move |p: Option<Priority>| match p {
        Some(p) => label(locale, "tasks.priority", p.key()),
        None => locale.text("tasks.filter.all_priorities").to_owned(),
    };
    let entity = cx.entity().clone();
    let r_filter = root.to_path_buf();
    let select = Button::new("tasks-filter-priority")
        .secondary()
        .small()
        .label(priority_label(priority))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for p in std::iter::once(None).chain(Priority::ALL.map(Some)) {
                let (h, r) = (entity.clone(), r_filter.clone());
                menu = menu.item(
                    PopupMenuItem::new(priority_label(p))
                        .checked(priority == p)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.tasks.priority = p;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            div()
                .w(px(260.0))
                .child(Input::new(&input).small().cleanable(true)),
        )
        .child(select)
        .into_any_element()
}

fn ensure_search_input(
    app: &mut SaioApp,
    index: usize,
    root: &Path,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Entity<InputState> {
    let placeholder = app.locale.text("tasks.search_placeholder").to_owned();
    let state = &mut app.projects[index].screens.tasks;
    if let Some((input, _)) = &state.search_input {
        return input.clone();
    }
    let initial = state.query.clone();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let root = root.to_path_buf();
    let sub = cx.subscribe(&input, move |app, input, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change)
            && let Some(i) = app.entry_index(&root)
        {
            app.projects[i].screens.tasks.query = input.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.projects[index].screens.tasks.search_input = Some((input.clone(), sub));
    input
}

pub(super) fn render_board(
    tasks: &[Task],
    filtering: bool,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> impl IntoElement {
    let groups = group(tasks);
    let empty = if filtering {
        "tasks.column_no_match"
    } else {
        "tasks.column_empty"
    };
    let s = theme::surfaces(cx);

    h_flex()
        .id("tasks-kanban-board")
        .size_full()
        .overflow_x_scrollbar()
        .items_stretch()
        .gap(px(COLUMN_GAP))
        .children(TaskStatus::ALL.into_iter().zip(groups).enumerate().map(
            |(col_idx, (status, cards))| {
                let r_drop = root.to_path_buf();
                let accent = s.accent;
                let accent_soft = s.accent_soft;

                v_flex()
                    .id(("task-col", col_idx))
                    .flex_1()
                    .min_w(px(COLUMN_MIN))
                    .h_full()
                    .p(px(12.0))
                    .rounded(px(theme::CARD_RADIUS))
                    .bg(s.sidebar)
                    .border_1()
                    .border_color(s.border)
                    .gap(px(10.0))
                    .drag_over::<DraggedTask>(move |style, _, _, _| {
                        style.bg(accent_soft).border_2().border_color(accent)
                    })
                    .on_drop::<DraggedTask>(cx.listener(
                        move |app, dragged: &DraggedTask, _, cx| {
                            move_task_action(app, &r_drop, &dragged.id, status, cx);
                        },
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .px(px(2.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(theme::status_dot(status_tone(status), cx))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(s.text)
                                            .child(label(locale, "tasks.status", status.key())),
                                    ),
                            )
                            .child(theme::chip(cards.len().to_string(), cx)),
                    )
                    .child(
                        v_flex()
                            .id(("task-col-scroll", col_idx))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scrollbar()
                            .gap(px(8.0))
                            .when(cards.is_empty(), |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .py(px(20.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_dashed()
                                        .border_color(s.border_strong)
                                        .text_center()
                                        .text_xs()
                                        .text_color(s.muted)
                                        .child(locale.text(empty).to_owned()),
                                )
                            })
                            .children(
                                cards
                                    .into_iter()
                                    .map(|task| render_card(task, root, locale, cx)),
                            ),
                    )
            },
        ))
}

fn render_card(
    task: &Task,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let task_id = task.id.clone();
    let r_open = root.to_path_buf();
    let drag_payload = DraggedTask {
        id: task.id.clone(),
        title: task.title.clone(),
        priority: task.priority,
    };
    let priority_text = label(locale, "tasks.priority", task.priority.key());
    let desc = task.description.trim();
    let desc_preview = if desc.chars().count() > 110 {
        let cut: String = desc.chars().take(110).collect();
        format!("{cut}…")
    } else {
        desc.to_owned()
    };

    v_flex()
        .id(SharedString::from(format!("task-card-{}", task.id)))
        .w_full()
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .hover(|st| st.border_color(s.border_strong).bg(s.hover))
        .cursor_pointer()
        .gap(px(8.0))
        .on_drag(drag_payload, move |drag, _, _, cx| {
            let p_label = label(locale, "tasks.priority", drag.priority.key());
            cx.new(|_| DragPreview {
                title: drag.title.clone(),
                priority: drag.priority,
                priority_label: p_label,
            })
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_open) {
                open_task(&mut app.projects[i].screens.tasks, task_id.clone());
                cx.notify();
            }
        }))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(task.title.clone()),
        )
        .when(!desc_preview.is_empty(), |card| {
            card.child(div().text_xs().text_color(s.muted).child(desc_preview))
        })
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(5.0))
                .child(theme::badge(
                    priority_tone(task.priority),
                    priority_text,
                    cx,
                ))
                .children(task.labels.iter().map(|lbl| theme::chip(lbl.clone(), cx))),
        )
}
