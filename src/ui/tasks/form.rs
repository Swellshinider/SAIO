//! The slide-in create/edit form drawer.

use super::*;
use crate::theme::px;

pub(super) fn render_form_drawer(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;
    let state = &app.projects[index].screens.tasks;
    let (Some(form), Some(inputs)) = (&state.form, &state.inputs) else {
        return div().into_any_element();
    };

    let heading = locale
        .text(if form.id.is_some() {
            "tasks.form.edit_title"
        } else {
            "tasks.form.new_title"
        })
        .to_owned();
    let priority = form.priority;

    let app_h = cx.entity().clone();
    let r_prio = root.to_path_buf();
    let prio_select = Button::new("task-form-priority")
        .secondary()
        .small()
        .label(label(locale, "tasks.priority", priority.key()))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for p in Priority::ALL {
                let h = app_h.clone();
                let r = r_prio.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(locale, "tasks.priority", p.key()))
                        .checked(priority == p)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                                {
                                    form.priority = p;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let r_cancel_bg = root.to_path_buf();
    let r_cancel_btn = root.to_path_buf();
    let r_save = root.to_path_buf();

    div()
        .id("task-form-backdrop")
        .absolute()
        .inset_0()
        .bg(overlay_bg)
        .flex()
        .justify_end()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_cancel_bg) {
                    app.projects[i].screens.tasks.form = None;
                    app.projects[i].screens.tasks.inputs = None;
                    cx.notify();
                }
            }),
        )
        .child(
            v_flex()
                .id("task-form-sheet")
                .w(px(520.0))
                .h_full()
                .bg(s.surface)
                .border_l_1()
                .border_color(s.border_strong)
                .shadow_xl()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(s.border)
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(heading),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(20.0))
                        .gap(px(14.0))
                        .child(widgets::field(
                            locale.text("tasks.form.title").to_owned(),
                            None,
                            Input::new(&inputs.title).small(),
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("tasks.form.description").to_owned(),
                            None,
                            Textarea::new(&inputs.description).h(px(108.0)),
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("tasks.form.criteria").to_owned(),
                            Some(locale.text("tasks.form.criteria_hint").to_owned().into()),
                            Textarea::new(&inputs.criteria).h(px(88.0)),
                            cx,
                        ))
                        .child(
                            h_flex()
                                .w_full()
                                .items_start()
                                .gap(px(12.0))
                                .child(widgets::field(
                                    locale.text("tasks.form.priority").to_owned(),
                                    None,
                                    prio_select,
                                    cx,
                                ))
                                .child(widgets::field(
                                    locale.text("tasks.form.labels").to_owned(),
                                    Some(locale.text("tasks.form.labels_hint").to_owned().into()),
                                    Input::new(&inputs.labels).small(),
                                    cx,
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t_1()
                        .border_color(s.border)
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("task-form-cancel")
                                .secondary()
                                .small()
                                .label(locale.text("common.cancel").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_cancel_btn) {
                                        app.projects[i].screens.tasks.form = None;
                                        app.projects[i].screens.tasks.inputs = None;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("task-form-save")
                                .primary()
                                .small()
                                .label(locale.text("common.save").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    save_form_action(app, &r_save, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}
