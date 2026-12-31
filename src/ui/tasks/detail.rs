//! The slide-in task detail drawer.

use super::*;
use crate::theme::px;

pub(super) fn render_detail_drawer(
    app: &mut SaioApp,
    index: usize,
    root: &Path,
    task: &Task,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;

    let (blocked_reason, flows, picked_index, linked_threads) = {
        let app_store = app.app_store.as_ref();
        let ProjectEntry {
            root: entry_root,
            runner,
            mode: Mode::Project(ws),
            screens,
            ..
        } = &mut app.projects[index]
        else {
            return div().into_any_element();
        };
        let run = screens.tasks.run.as_ref().expect("run info initialized");
        let ctx = Ctx {
            ws,
            app_store,
            locale: app.locale,
            toasts: &mut app.toasts,
            root: entry_root,
            runner: runner.as_ref(),
        };
        let blocked = run_blocked(&ctx, task, run);
        let idx = runs::pick(&screens.tasks.flow, &run.flows);
        (blocked, run.flows.clone(), idx, run.linked_threads.clone())
    };

    // Status dropdown.
    let app_h1 = cx.entity().clone();
    let r_status = root.to_path_buf();
    let tid_status = task.id.clone();
    let current_status = task.status;
    let status_select = Button::new("task-detail-status")
        .secondary()
        .small()
        .label(label(locale, "tasks.status", current_status.key()))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for st in TaskStatus::ALL {
                let h = app_h1.clone();
                let r = r_status.clone();
                let tid = tid_status.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(locale, "tasks.status", st.key()))
                        .checked(current_status == st)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                move_task_action(app, &r, &tid, st, cx);
                            });
                        }),
                );
            }
            menu
        });

    let r_close_bg = root.to_path_buf();
    let r_close_btn = root.to_path_buf();

    let footer: AnyElement = {
        let r_ask_del = root.to_path_buf();
        let r_edit = root.to_path_buf();
        let r_thread = root.to_path_buf();
        let task_for_edit = task.clone();
        let task_for_thread = task.clone();
        let r_run = root.to_path_buf();
        let tid_run = task.id.clone();
        let picked_flow = flows.get(picked_index).cloned();

        let flow_chooser = (flows.len() > 1).then(|| {
            let app_h2 = cx.entity().clone();
            let r_flow = root.to_path_buf();
            let current_id = picked_flow
                .as_ref()
                .map(|(id, _)| id.clone())
                .unwrap_or_default();
            let current_name = picked_flow
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            let flows_menu = flows.clone();
            Button::new("task-run-flow")
                .secondary()
                .small()
                .label(current_name)
                .tooltip(locale.text("runs.start.workflow").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (fid, fname) in &flows_menu {
                        let h = app_h2.clone();
                        let r = r_flow.clone();
                        let id = fid.clone();
                        menu = menu.item(
                            PopupMenuItem::new(fname.clone())
                                .checked(*fid == current_id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            app.projects[i].screens.tasks.flow = Some(id.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                })
        });

        let run_btn = {
            let mut b = Button::new("task-run-start")
                .primary()
                .small()
                .icon(theme::icon::PLAY)
                .label(locale.text("runs.task.run").to_owned())
                .disabled(blocked_reason.is_some());
            if let Some(reason) = blocked_reason {
                b = b.tooltip(locale.text(reason).to_owned());
            }
            b.on_click(cx.listener(move |app, _, _, cx| {
                let Some((flow_id, _)) = picked_flow.as_ref() else {
                    return;
                };
                let Some(i) = app.entry_index(&r_run) else {
                    return;
                };
                let (go_to_runs, go_to_threads) = {
                    let app_store = app.app_store.as_ref();
                    let ProjectEntry {
                        root: entry_root,
                        runner,
                        mode: Mode::Project(ws),
                        screens,
                        ..
                    } = &mut app.projects[i]
                    else {
                        return;
                    };
                    let mut ctx = Ctx {
                        ws,
                        app_store,
                        locale: app.locale,
                        toasts: &mut app.toasts,
                        root: entry_root,
                        runner: runner.as_ref(),
                    };
                    let dirty = start_run(&mut screens.tasks, &mut ctx, &tid_run, flow_id);
                    if dirty {
                        screens.tasks.tasks = None;
                    }
                    (
                        std::mem::take(&mut screens.tasks.go_to_runs),
                        std::mem::take(&mut screens.tasks.go_to_threads),
                    )
                };
                if go_to_threads {
                    app.open_threads_following_run(&r_run);
                    app.schedule_poll_if_needed(cx);
                } else if go_to_runs {
                    app.open_runs_following(&r_run);
                    app.schedule_poll_if_needed(cx);
                }
                cx.notify();
            }))
        };

        v_flex()
            .w_full()
            .gap(px(8.0))
            .when_some(blocked_reason, |col, reason| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text(reason).to_owned()),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        Button::new("task-delete-ask")
                            .danger()
                            .small()
                            .icon(theme::icon::TRASH)
                            .label(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_ask_del) {
                                    app.projects[i].screens.tasks.confirm_delete = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("task-edit-open")
                                    .secondary()
                                    .small()
                                    .label(locale.text("common.edit").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_edit) {
                                            app.projects[i].screens.tasks.form =
                                                Some(Form::from_task(&task_for_edit));
                                            app.projects[i].screens.tasks.inputs = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("task-start-thread")
                                    .secondary()
                                    .small()
                                    .icon(theme::icon::ROBOT)
                                    .label(locale.text("tasks.detail.start_thread").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_thread_from_task(
                                            r_thread.clone(),
                                            task_for_thread.clone(),
                                            cx,
                                        );
                                    })),
                            )
                            .when_some(flow_chooser, |row, chooser| row.child(chooser))
                            .child(run_btn),
                    ),
            )
            .into_any_element()
    };

    let drawer_problem = app.projects[index].screens.tasks.problem.clone();
    let r_dismiss_drawer = root.to_path_buf();

    div()
        .id("task-detail-backdrop")
        .absolute()
        .inset_0()
        .bg(overlay_bg)
        .flex()
        .justify_end()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_close_bg) {
                    app.projects[i].screens.tasks.selected = None;
                    cx.notify();
                }
            }),
        )
        .child(
            v_flex()
                .id("task-detail-sheet")
                .w(px(540.0))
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
                        .items_start()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(task.title.clone()),
                        )
                        .child(
                            Button::new("task-detail-close")
                                .ghost()
                                .small()
                                .icon(theme::icon::CLOSE)
                                .tooltip(locale.text("tasks.close").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_close_btn) {
                                        app.projects[i].screens.tasks.selected = None;
                                        app.projects[i].screens.tasks.confirm_delete = false;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(20.0))
                        .gap(px(16.0))
                        .when_some(drawer_problem, |col, refusal| {
                            col.child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().min_w_0().child(theme::notice(
                                        Tone::Danger,
                                        refusal.text(locale),
                                        cx,
                                    )))
                                    .child(
                                        Button::new("task-drawer-dismiss-problem")
                                            .ghost()
                                            .xsmall()
                                            .label(locale.text("runs.dismiss").to_owned())
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(i) = app.entry_index(&r_dismiss_drawer)
                                                {
                                                    app.projects[i].screens.tasks.problem = None;
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            )
                        })
                        .child(widgets::field(
                            locale.text("tasks.detail.status").to_owned(),
                            None,
                            status_select,
                            cx,
                        ))
                        .child(theme::kv_grid(
                            &[
                                (
                                    locale.text("tasks.form.priority"),
                                    label(locale, "tasks.priority", task.priority.key()),
                                ),
                                (locale.text("tasks.detail.created"), date(&task.created_at)),
                                (locale.text("tasks.detail.updated"), date(&task.updated_at)),
                            ],
                            cx,
                        ))
                        .child(
                            v_flex()
                                .gap(px(6.0))
                                .child(theme::subheading(
                                    locale.text("tasks.form.description").to_owned(),
                                    cx,
                                ))
                                .child(if task.description.is_empty() {
                                    div().text_sm().text_color(s.muted).child(
                                        locale.text("tasks.detail.no_description").to_owned(),
                                    )
                                } else {
                                    div()
                                        .text_sm()
                                        .text_color(s.text)
                                        .child(task.description.clone())
                                }),
                        )
                        .when(!task.acceptance_criteria.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.form.criteria").to_owned(),
                                        cx,
                                    ))
                                    .children(task.acceptance_criteria.iter().map(|c| {
                                        div()
                                            .text_sm()
                                            .text_color(s.secondary)
                                            .child(format!("• {c}"))
                                    })),
                            )
                        })
                        .when(!task.labels.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.form.labels").to_owned(),
                                        cx,
                                    ))
                                    .child(h_flex().flex_wrap().gap(px(6.0)).children(
                                        task.labels.iter().map(|l| theme::chip(l.clone(), cx)),
                                    )),
                            )
                        })
                        .when(!linked_threads.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap(px(6.0))
                                    .child(theme::subheading(
                                        locale.text("tasks.detail.linked_threads").to_owned(),
                                        cx,
                                    ))
                                    .children(linked_threads.iter().enumerate().map(
                                        |(idx, th)| {
                                            let r_open = root.to_path_buf();
                                            let tid = th.id.clone();
                                            let title = if th.title.is_empty() {
                                                locale.text("threads.untitled").to_owned()
                                            } else {
                                                th.title.clone()
                                            };
                                            h_flex()
                                                .id(("task-linked-thread", idx))
                                                .w_full()
                                                .px(px(10.0))
                                                .py(px(8.0))
                                                .rounded(px(theme::WIDGET_RADIUS))
                                                .bg(s.elevated)
                                                .border_1()
                                                .border_color(s.border)
                                                .hover(|st| st.bg(s.hover))
                                                .cursor_pointer()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.open_thread(
                                                        r_open.clone(),
                                                        tid.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    h_flex()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(theme::status_dot(
                                                            threads::thread_tone(th.status),
                                                            cx,
                                                        ))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(s.text)
                                                                .truncate()
                                                                .child(title),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(s.muted)
                                                        .flex_shrink_0()
                                                        .child(th.profile_name.clone()),
                                                )
                                        },
                                    )),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t_1()
                        .border_color(s.border)
                        .child(footer),
                ),
        )
        .into_any_element()
}

/// Asks before deleting the open task.
pub(crate) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let state = &app.projects[index].screens.tasks;
    if !state.confirm_delete || state.form.is_some() {
        return None;
    }
    let id = state.selected.clone()?;
    let task = state.tasks.as_ref()?.iter().find(|t| t.id == id)?;
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let ask = Confirm {
        id: "task-delete",
        title: locale.text("tasks.delete_title").to_owned(),
        prompt: locale.format("tasks.delete_confirm", &[("title", &task.title)]),
        subject: None,
        extra: None,
        back: locale.text("common.cancel").to_owned(),
        accept: locale.text("common.delete").to_owned(),
        blocked: false,
    };
    let r_close = root.clone();
    Some(confirm::dialog(
        ask,
        move |app| {
            if let Some(i) = app.entry_index(&r_close) {
                app.projects[i].screens.tasks.confirm_delete = false;
            }
        },
        move |app, _| {
            let Some(i) = app.entry_index(&root) else {
                return;
            };
            let ProjectEntry {
                mode: Mode::Project(ws),
                screens,
                ..
            } = &mut app.projects[i]
            else {
                return;
            };
            match ws.store.delete_task(&id) {
                Ok(()) => {
                    app.toasts
                        .push(app.locale.text("common.deleted"), Tone::Success);
                    screens.tasks.selected = None;
                    screens.tasks.tasks = None;
                    screens.threads.refresh();
                    app.refresh_project_summary(&root);
                }
                Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
            }
        },
        cx,
    ))
}
