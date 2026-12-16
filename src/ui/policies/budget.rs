use crate::theme::px;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, NumberInput, NumberInputEvent};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{BudgetInputs, save_budget};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::model::BudgetAction;
use crate::theme::{self, Tone};
use crate::ui::{Ctx, widgets};

pub(super) fn ensure_budget_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.policies.budget_inputs.is_some() {
        return;
    }
    let Some(edit) = &app.projects[index].screens.policies.budget else {
        return;
    };
    let b = edit.draft.clone();
    let root = app.projects[index].root.clone();

    let max_cost = cx
        .new(|cx| InputState::new(window, cx).default_value(format!("{:.2}", b.max_cost_per_task)));
    let max_runs =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_agent_runs.to_string()));
    let max_tokens =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_total_tokens.to_string()));
    let max_minutes =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_runtime_minutes.to_string()));
    let threshold = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.warning_threshold_percent.to_string())
    });
    let max_concurrency =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_concurrency.to_string()));
    let max_plan_items =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_plan_items.to_string()));

    let mut subs = Vec::new();
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_cost,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(edit) = &mut app.projects[i].screens.policies.budget else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<f64>()
                            && v.is_finite()
                        {
                            edit.draft.max_cost_per_task = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<f64>()
                            && v.is_finite()
                        {
                            edit.draft.max_cost_per_task = v;
                        } else {
                            let canonical = format!("{:.2}", edit.draft.max_cost_per_task);
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_cost,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(edit) = &mut app.projects[i].screens.policies.budget
                {
                    let next =
                        widgets::step_f64(edit.draft.max_cost_per_task, action, 1.0, 0.01..=1e9);
                    edit.draft.max_cost_per_task = next;
                    inp.update(cx, |s, cx| s.set_value(format!("{next:.2}"), window, cx));
                    cx.notify();
                }
            },
        ));
    }
    macro_rules! bind_u32 {
        ($input:expr, $field:ident, $step:expr, $range:expr) => {{
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$input,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    let Some(i) = app.entry_index(&r) else {
                        return;
                    };
                    let Some(edit) = &mut app.projects[i].screens.policies.budget else {
                        return;
                    };
                    match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                edit.draft.$field = v;
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                edit.draft.$field = v;
                            } else {
                                let canonical = edit.draft.$field.to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                },
            ));
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$input,
                window,
                move |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(i) = app.entry_index(&r)
                        && let Some(edit) = &mut app.projects[i].screens.policies.budget
                    {
                        let next = widgets::step_u32(edit.draft.$field, action, $step, $range);
                        edit.draft.$field = next;
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }
    bind_u32!(max_runs, max_agent_runs, 1, 1..=u32::MAX);
    bind_u32!(max_minutes, max_runtime_minutes, 5, 1..=u32::MAX);
    bind_u32!(threshold, warning_threshold_percent, 5, 1..=100);
    bind_u32!(max_concurrency, max_concurrency, 1, 1..=64);
    bind_u32!(max_plan_items, max_plan_items, 1, 1..=256);

    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_tokens,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(edit) = &mut app.projects[i].screens.policies.budget else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<u64>() {
                            edit.draft.max_total_tokens = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<u64>() {
                            edit.draft.max_total_tokens = v;
                        } else {
                            let canonical = edit.draft.max_total_tokens.to_string();
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root;
        subs.push(cx.subscribe_in(
            &max_tokens,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(edit) = &mut app.projects[i].screens.policies.budget
                {
                    let next = widgets::step_u64(
                        edit.draft.max_total_tokens,
                        action,
                        10_000,
                        1..=1_000_000_000_000,
                    );
                    edit.draft.max_total_tokens = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                }
            },
        ));
    }

    app.projects[index].screens.policies.budget_inputs = Some(BudgetInputs {
        max_cost,
        max_runs,
        max_tokens,
        max_minutes,
        threshold,
        max_concurrency,
        max_plan_items,
        _subs: subs,
    });
}

pub(super) fn render_budget_section(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let state = &app.projects[index].screens.policies;
    let (Some(edit), Some(inputs)) = (&state.budget, &state.budget_inputs) else {
        return div();
    };
    let dirty = edit.draft != edit.saved;
    let error = edit.error;
    let on_threshold = edit.draft.on_threshold;

    let app_handle = cx.entity().clone();
    let r_menu = root.to_path_buf();
    let threshold_label = locale
        .text(&format!("policies.budget_action.{}", on_threshold.key()))
        .to_owned();

    let action_select = Button::new("policies-on-threshold")
        .secondary()
        .small()
        .label(threshold_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for action in BudgetAction::ALL {
                let h = app_handle.clone();
                let r = r_menu.clone();
                let label = locale
                    .text(&format!("policies.budget_action.{}", action.key()))
                    .to_owned();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(on_threshold == action)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(edit) = &mut app.projects[i].screens.policies.budget
                                {
                                    edit.draft.on_threshold = action;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let r_save = root.to_path_buf();
    let r_rev = root.to_path_buf();

    let grid = v_flex()
        .w_full()
        .gap(px(12.0))
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.max_cost").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_cost).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.max_runs").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_runs).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.max_tokens").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_tokens).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.max_minutes").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_minutes).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.threshold").to_owned(),
                    None,
                    NumberInput::new(&inputs.threshold).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.on_threshold").to_owned(),
                    None,
                    action_select,
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.max_concurrency").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_concurrency).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.max_plan_items").to_owned(),
                    None,
                    NumberInput::new(&inputs.max_plan_items).small(),
                    cx,
                )),
        )
        .child(div().pt(px(6.0)).child(theme::save_bar(
            "policies-budget-save",
            dirty,
            dirty,
            (
                locale.text("common.save"),
                locale.text("policies.revert"),
                locale.text("policies.unsaved"),
            ),
            cx.listener(move |app, _, _, cx| {
                let Some(i) = app.entry_index(&r_save) else {
                    return;
                };
                let app_store = app.app_store.as_ref();
                let ProjectEntry {
                    root,
                    runner,
                    mode: Mode::Project(ws),
                    screens,
                    ..
                } = &mut app.projects[i]
                else {
                    return;
                };
                if let Some(edit) = &mut screens.policies.budget {
                    let mut ctx = Ctx {
                        ws,
                        app_store,
                        locale: app.locale,
                        toasts: &mut app.toasts,
                        root,
                        runner: runner.as_ref(),
                    };
                    save_budget(edit, &mut ctx);
                    if edit.error.is_none() {
                        screens.policies.budget_inputs = None;
                    }
                }
                cx.notify();
            }),
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_rev)
                    && let Some(edit) = &mut app.projects[i].screens.policies.budget
                {
                    edit.draft = edit.saved.clone();
                    edit.error = None;
                    app.projects[i].screens.policies.budget_inputs = None;
                    cx.notify();
                }
            }),
            cx,
        )))
        .when_some(error, |col, code| {
            col.child(theme::notice(
                Tone::Danger,
                locale.text(&format!("error.{code}")).to_owned(),
                cx,
            ))
        });

    theme::section(
        locale.text("policies.budget.title").to_owned(),
        Some(locale.text("policies.budget.hint").to_owned().into()),
        grid,
        cx,
    )
}
