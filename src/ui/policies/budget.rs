use crate::theme::px;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, NumberInput, NumberInputEvent};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{BudgetInputs, save_budget};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::model::BudgetAction;
use crate::theme::{self, Tone};
use crate::ui::{Ctx, widgets};

fn show<T: ToString>(limit: Option<T>) -> String {
    limit.map(|value| value.to_string()).unwrap_or_default()
}

fn show_usd(limit: Option<f64>) -> String {
    show(limit.map(|usd| format!("{usd:.2}")))
}

/// Says on each optional budget limit that empty means no limit.
pub(super) fn sync_placeholders(app: &SaioApp, index: usize, window: &mut Window, cx: &mut App) {
    let Some(inputs) = &app.projects[index].screens.policies.budget_inputs else {
        return;
    };
    for input in [
        &inputs.max_cost,
        &inputs.max_runs,
        &inputs.max_tokens,
        &inputs.max_minutes,
    ] {
        widgets::placeholder(input, app.locale.text("common.no_limit"), window, cx);
    }
}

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

    let max_cost =
        cx.new(|cx| InputState::new(window, cx).default_value(show_usd(b.max_cost_per_task)));
    let max_runs = cx.new(|cx| InputState::new(window, cx).default_value(show(b.max_agent_runs)));
    let max_tokens =
        cx.new(|cx| InputState::new(window, cx).default_value(show(b.max_total_tokens)));
    let max_minutes =
        cx.new(|cx| InputState::new(window, cx).default_value(show(b.max_runtime_minutes)));
    let threshold = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.warning_threshold_percent.to_string())
    });
    let max_concurrency =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_concurrency.to_string()));
    let max_concurrent_runs =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_concurrent_runs.to_string()));
    let max_plan_items =
        cx.new(|cx| InputState::new(window, cx).default_value(b.max_plan_items.to_string()));

    let mut subs = Vec::new();
    // A limit that an empty field turns off. Stepping up from empty starts at `$start`.
    macro_rules! bind_limit {
        ($input:expr, $field:ident, $ty:ty, $start:expr, $show:expr, $step:expr) => {{
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$input,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    if !matches!(ev, InputEvent::Change | InputEvent::Blur) {
                        return;
                    }
                    let Some(i) = app.entry_index(&r) else {
                        return;
                    };
                    let Some(edit) = &mut app.projects[i].screens.policies.budget else {
                        return;
                    };
                    let raw = inp.read(cx).value();
                    let raw = raw.trim();
                    // `parse::<f64>` accepts "inf" and "nan".
                    let typed = raw
                        .parse::<$ty>()
                        .ok()
                        .filter(|_| raw.chars().all(|c| c.is_ascii_digit() || c == '.'));
                    if raw.is_empty() {
                        edit.draft.$field = None;
                    } else if typed.is_some() {
                        edit.draft.$field = typed;
                    } else if matches!(ev, InputEvent::Blur) {
                        let canonical = ($show)(edit.draft.$field);
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                    }
                    cx.notify();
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
                        let next = edit
                            .draft
                            .$field
                            .map_or($start, |value| ($step)(value, action));
                        edit.draft.$field = Some(next);
                        inp.update(cx, |s, cx| s.set_value(($show)(Some(next)), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }
    bind_limit!(max_cost, max_cost_per_task, f64, 10.0, show_usd, |v, a| {
        widgets::step_f64(v, a, 1.0, 0.01..=1e9)
    });
    bind_limit!(max_runs, max_agent_runs, u32, 10, show, |v, a| {
        widgets::step_u32(v, a, 1, 1..=u32::MAX)
    });
    bind_limit!(max_tokens, max_total_tokens, u64, 500_000, show, |v, a| {
        widgets::step_u64(v, a, 10_000, 1..=1_000_000_000_000)
    });
    bind_limit!(max_minutes, max_runtime_minutes, u32, 60, show, |v, a| {
        widgets::step_u32(v, a, 5, 1..=u32::MAX)
    });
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
    bind_u32!(threshold, warning_threshold_percent, 5, 1..=100);
    bind_u32!(max_concurrency, max_concurrency, 1, 1..=64);
    bind_u32!(max_concurrent_runs, max_concurrent_runs, 1, 1..=16);
    bind_u32!(max_plan_items, max_plan_items, 1, 1..=256);

    app.projects[index].screens.policies.budget_inputs = Some(BudgetInputs {
        max_cost,
        max_runs,
        max_tokens,
        max_minutes,
        threshold,
        max_concurrency,
        max_concurrent_runs,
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
        .child(widgets::field_row(
            widgets::field(
                locale.text("policies.max_cost").to_owned(),
                None,
                NumberInput::new(&inputs.max_cost).small(),
                cx,
            ),
            widgets::field(
                locale.text("policies.max_runs").to_owned(),
                None,
                NumberInput::new(&inputs.max_runs).small(),
                cx,
            ),
        ))
        .child(widgets::field_row(
            widgets::field(
                locale.text("policies.max_tokens").to_owned(),
                None,
                NumberInput::new(&inputs.max_tokens).small(),
                cx,
            ),
            widgets::field(
                locale.text("policies.max_minutes").to_owned(),
                None,
                NumberInput::new(&inputs.max_minutes).small(),
                cx,
            ),
        ))
        .child(widgets::field_row(
            widgets::field(
                locale.text("policies.threshold").to_owned(),
                None,
                NumberInput::new(&inputs.threshold).small(),
                cx,
            ),
            widgets::field(
                locale.text("policies.on_threshold").to_owned(),
                None,
                action_select,
                cx,
            ),
        ))
        .child(widgets::field_row(
            widgets::field(
                locale.text("policies.max_concurrency").to_owned(),
                None,
                NumberInput::new(&inputs.max_concurrency).small(),
                cx,
            ),
            widgets::field(
                locale.text("policies.max_concurrent_runs").to_owned(),
                None,
                NumberInput::new(&inputs.max_concurrent_runs).small(),
                cx,
            ),
        ))
        .child(widgets::field(
            locale.text("policies.max_plan_items").to_owned(),
            None,
            NumberInput::new(&inputs.max_plan_items).small(),
            cx,
        ))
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
