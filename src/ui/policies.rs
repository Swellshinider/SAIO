//! Settings → Limits and tools: the project's budget and tool policy.
//! Each form keeps a draft next to the saved value; Save writes it, Revert drops it.

use std::collections::HashMap;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Ctx, error_text, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::defaults::TOOL_EXAMPLES;
use crate::error::Error;
use crate::model::{Budget, BudgetAction, Escalation, NetworkMode, Tool, ToolPolicy};
use crate::store::Store;
use crate::theme::{self, Tone};

/// The tool policy as the text fields edit it: one list entry per line.
#[derive(Clone, Debug, PartialEq)]
struct PolicyForm {
    network_mode: NetworkMode,
    allowlist: String,
    denied_paths: String,
    denied_commands: String,
    escalation_default: Escalation,
    tools: Vec<Tool>,
    /// A key for each tool, fixed when the row appears, that names its widgets. Only the
    /// draft has them.
    tool_keys: Vec<u64>,
    next_key: u64,
    /// The last example the operator picked was already in the list.
    example_present: bool,
}

impl PolicyForm {
    fn add_tool(&mut self, tool: Tool) {
        self.tools.push(tool);
        self.tool_keys.push(self.next_key);
        self.next_key += 1;
    }

    fn from_policy(policy: &ToolPolicy) -> Self {
        Self {
            network_mode: policy.network_mode,
            allowlist: widgets::join(&policy.allowlist),
            denied_paths: widgets::join(&policy.denied_paths),
            denied_commands: widgets::join(&policy.denied_commands),
            escalation_default: policy.escalation_default,
            tools: policy.tools.clone(),
            tool_keys: (0..policy.tools.len() as u64).collect(),
            next_key: policy.tools.len() as u64,
            example_present: false,
        }
    }

    fn to_policy(&self) -> ToolPolicy {
        ToolPolicy {
            network_mode: self.network_mode,
            allowlist: widgets::lines(&self.allowlist),
            denied_paths: widgets::lines(&self.denied_paths),
            denied_commands: widgets::lines(&self.denied_commands),
            escalation_default: self.escalation_default,
            tools: self.tools.clone(),
        }
    }
}

/// A saved value, the draft being edited and the last save error code.
struct Edit<S, D> {
    saved: S,
    draft: D,
    error: Option<&'static str>,
}

struct BudgetInputs {
    max_cost: Entity<InputState>,
    max_runs: Entity<InputState>,
    max_tokens: Entity<InputState>,
    max_minutes: Entity<InputState>,
    threshold: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct ToolRowInputs {
    name: Entity<InputState>,
    description: Entity<InputState>,
    command: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct PolicyInputs {
    allowlist: Entity<TextareaState>,
    denied_paths: Entity<TextareaState>,
    denied_commands: Entity<TextareaState>,
    tools: HashMap<u64, ToolRowInputs>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    budget: Option<Edit<Budget, Budget>>,
    policy: Option<Edit<ToolPolicy, PolicyForm>>,
    budget_inputs: Option<BudgetInputs>,
    policy_inputs: Option<PolicyInputs>,
}

fn save_budget(edit: &mut Edit<Budget, Budget>, cx: &mut Ctx) {
    match cx.ws.store.save_budget(&edit.draft) {
        Ok(()) => {
            edit.saved = edit.draft.clone();
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

fn save_policy(edit: &mut Edit<ToolPolicy, PolicyForm>, cx: &mut Ctx) {
    let policy = edit.draft.to_policy();
    match cx.ws.store.save_tool_policy(&policy) {
        Ok(saved) => {
            edit.draft = PolicyForm::from_policy(&saved);
            edit.saved = saved;
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

fn fail(slot: &mut Option<&'static str>, error: &Error, cx: &mut Ctx) {
    *slot = matches!(error, Error::Validation(_)).then(|| error.code());
    cx.fail(error);
}

fn load(state: &mut State, store: &Store) -> Result<(), Error> {
    if state.budget.is_none() {
        let saved = store.budget()?;
        state.budget = Some(Edit {
            draft: saved.clone(),
            saved,
            error: None,
        });
    }
    if state.policy.is_none() {
        let saved = store.tool_policy()?;
        state.policy = Some(Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        });
    }
    Ok(())
}

fn ensure_budget_inputs(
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
        _subs: subs,
    });
}

fn ensure_policy_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    if app.projects[index].screens.policies.policy_inputs.is_none() {
        let Some(edit) = &app.projects[index].screens.policies.policy else {
            return;
        };
        let f = edit.draft.clone();
        let allowlist = cx.new(|cx| TextareaState::new(window, cx).default_value(f.allowlist));
        let denied_paths =
            cx.new(|cx| TextareaState::new(window, cx).default_value(f.denied_paths));
        let denied_commands =
            cx.new(|cx| TextareaState::new(window, cx).default_value(f.denied_commands));

        let mut subs = Vec::new();
        macro_rules! bind_area {
            ($area:expr, $field:ident) => {{
                let r = root.to_path_buf();
                subs.push(cx.subscribe_in(
                    &$area,
                    window,
                    move |app, inp, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Change)
                            && let Some(i) = app.entry_index(&r)
                            && let Some(edit) = &mut app.projects[i].screens.policies.policy
                        {
                            edit.draft.$field = inp.read(cx).value().to_string();
                            cx.notify();
                        }
                    },
                ));
            }};
        }
        bind_area!(allowlist, allowlist);
        bind_area!(denied_paths, denied_paths);
        bind_area!(denied_commands, denied_commands);

        app.projects[index].screens.policies.policy_inputs = Some(PolicyInputs {
            allowlist,
            denied_paths,
            denied_commands,
            tools: HashMap::new(),
            _subs: subs,
        });
    }

    // Ensure every current custom tool key has stable InputStates.
    let tool_entries: Vec<(u64, Tool)> = match &app.projects[index].screens.policies.policy {
        Some(edit) => edit
            .draft
            .tool_keys
            .iter()
            .copied()
            .zip(edit.draft.tools.iter().cloned())
            .collect(),
        None => return,
    };
    let active_keys: Vec<u64> = tool_entries.iter().map(|(k, _)| *k).collect();
    if let Some(pi) = &mut app.projects[index].screens.policies.policy_inputs {
        pi.tools.retain(|k, _| active_keys.contains(k));
    }
    for (key, tool) in tool_entries {
        let missing = app.projects[index]
            .screens
            .policies
            .policy_inputs
            .as_ref()
            .is_some_and(|pi| !pi.tools.contains_key(&key));
        if missing {
            let name = cx.new(|cx| InputState::new(window, cx).default_value(tool.name));
            let description =
                cx.new(|cx| InputState::new(window, cx).default_value(tool.description));
            let command = cx.new(|cx| InputState::new(window, cx).default_value(tool.command));
            let mut subs = Vec::new();
            macro_rules! bind_tool {
                ($inp:expr, $field:ident) => {{
                    let r = root.to_path_buf();
                    subs.push(cx.subscribe_in(
                        &$inp,
                        window,
                        move |app, inp, ev: &InputEvent, _, cx| {
                            if matches!(ev, InputEvent::Change)
                                && let Some(i) = app.entry_index(&r)
                                && let Some(edit) = &mut app.projects[i].screens.policies.policy
                                && let Some(pos) =
                                    edit.draft.tool_keys.iter().position(|k| *k == key)
                            {
                                edit.draft.tools[pos].$field = inp.read(cx).value().to_string();
                                cx.notify();
                            }
                        },
                    ));
                }};
            }
            bind_tool!(name, name);
            bind_tool!(description, description);
            bind_tool!(command, command);

            if let Some(pi) = &mut app.projects[index].screens.policies.policy_inputs {
                pi.tools.insert(
                    key,
                    ToolRowInputs {
                        name,
                        description,
                        command,
                        _subs: subs,
                    },
                );
            }
        }
    }
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let title = locale.text("settings.policies").to_owned();

    let load_err = {
        let ProjectEntry {
            mode: Mode::Project(ws),
            screens,
            ..
        } = &mut app.projects[index]
        else {
            return div().into_any_element();
        };
        load(&mut screens.policies, &ws.store).err()
    };

    if let Some(err) = load_err {
        return theme::page(
            title,
            None,
            None,
            theme::notice(Tone::Danger, error_text(locale, &err), cx),
            cx,
        )
        .into_any_element();
    }

    ensure_budget_inputs(app, index, window, cx);
    ensure_policy_inputs(app, index, window, cx);

    let budget_section = render_budget_section(app, index, &root, cx);
    let policy_section = render_policy_section(app, index, &root, cx);

    theme::page(
        title,
        None,
        None,
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(budget_section)
            .child(policy_section),
        cx,
    )
    .into_any_element()
}

fn render_budget_section(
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

fn render_policy_section(
    app: &SaioApp,
    index: usize,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let state = &app.projects[index].screens.policies;
    let (Some(edit), Some(inputs)) = (&state.policy, &state.policy_inputs) else {
        return div();
    };
    let dirty = edit.draft.to_policy() != edit.saved;
    let error = edit.error;
    let network_mode = edit.draft.network_mode;
    let escalation = edit.draft.escalation_default;
    let example_present = edit.draft.example_present;

    let app_handle = cx.entity().clone();
    let r_net = root.to_path_buf();
    let net_select = Button::new("policies-network")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("network.{}", network_mode.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in NetworkMode::ALL {
                let h = app_handle.clone();
                let r = r_net.clone();
                let label = locale.text(&format!("network.{}", mode.key())).to_owned();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(network_mode == mode)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(edit) = &mut app.projects[i].screens.policies.policy
                                {
                                    edit.draft.network_mode = mode;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let app_handle2 = cx.entity().clone();
    let r_esc = root.to_path_buf();
    let esc_select = Button::new("policies-escalation")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("policies.escalation.{}", escalation.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for esc in Escalation::ALL {
                let h = app_handle2.clone();
                let r = r_esc.clone();
                let label = locale
                    .text(&format!("policies.escalation.{}", esc.key()))
                    .to_owned();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(escalation == esc)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(edit) = &mut app.projects[i].screens.policies.policy
                                {
                                    edit.draft.escalation_default = esc;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Custom tools cards.
    let mut tools_list = v_flex().w_full().gap(px(10.0));
    if edit.draft.tools.is_empty() {
        tools_list = tools_list.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("policies.custom.empty").to_owned()),
        );
    } else {
        for (tool, key) in edit.draft.tools.iter().zip(&edit.draft.tool_keys) {
            let Some(row_inputs) = inputs.tools.get(key) else {
                continue;
            };
            let key_val = *key;
            let r_toggle = root.to_path_buf();
            let r_del = root.to_path_buf();
            tools_list = tools_list.child(
                v_flex()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(8.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .gap(px(10.0))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(12.0))
                            .child(widgets::field(
                                locale.text("policies.custom.name").to_owned(),
                                None,
                                Input::new(&row_inputs.name).small(),
                                cx,
                            ))
                            .child(widgets::field(
                                locale.text("policies.custom.description").to_owned(),
                                None,
                                Input::new(&row_inputs.description).small(),
                                cx,
                            )),
                    )
                    .child(widgets::field(
                        locale.text("policies.custom.command").to_owned(),
                        Some(
                            locale
                                .text("policies.custom.command_hint")
                                .to_owned()
                                .into(),
                        ),
                        div()
                            .w_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(Input::new(&row_inputs.command).small()),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(widgets::toggle_switch(
                                ("policy-tool-enabled", key_val as usize),
                                locale.text("policies.custom.enabled").to_owned(),
                                tool.enabled,
                                false,
                                cx.listener(move |app, next: &bool, _, cx| {
                                    if let Some(i) = app.entry_index(&r_toggle)
                                        && let Some(edit) =
                                            &mut app.projects[i].screens.policies.policy
                                        && let Some(pos) =
                                            edit.draft.tool_keys.iter().position(|k| *k == key_val)
                                    {
                                        edit.draft.tools[pos].enabled = *next;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(
                                Button::new(("policy-tool-del", key_val as usize))
                                    .danger()
                                    .xsmall()
                                    .icon(theme::icon::TRASH)
                                    .label(locale.text("policies.custom.delete").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_del)
                                            && let Some(edit) =
                                                &mut app.projects[i].screens.policies.policy
                                            && let Some(pos) = edit
                                                .draft
                                                .tool_keys
                                                .iter()
                                                .position(|k| *k == key_val)
                                        {
                                            edit.draft.tools.remove(pos);
                                            edit.draft.tool_keys.remove(pos);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            );
        }
    }

    let r_add = root.to_path_buf();
    let app_handle3 = cx.entity().clone();
    let r_ex = root.to_path_buf();
    let add_row = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("policies-tool-add")
                .secondary()
                .small()
                .icon(theme::icon::PLUS)
                .label(locale.text("policies.custom.add").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_add)
                        && let Some(edit) = &mut app.projects[i].screens.policies.policy
                    {
                        edit.draft.example_present = false;
                        edit.draft.add_tool(Tool {
                            id: String::new(),
                            name: String::new(),
                            description: String::new(),
                            command: String::new(),
                            enabled: true,
                        });
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("policies-tool-example")
                .secondary()
                .small()
                .label(locale.text("policies.custom.add_example").to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, command) in TOOL_EXAMPLES {
                        let name = locale
                            .text(&format!("policies.example.{id}.name"))
                            .to_owned();
                        let description = locale
                            .text(&format!("policies.example.{id}.description"))
                            .to_owned();
                        let cmd = command.to_owned();
                        let h = app_handle3.clone();
                        let r = r_ex.clone();
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r)
                                        && let Some(edit) =
                                            &mut app.projects[i].screens.policies.policy
                                    {
                                        let present = edit
                                            .draft
                                            .tools
                                            .iter()
                                            .any(|t| t.name.trim().eq_ignore_ascii_case(&name));
                                        edit.draft.example_present = present;
                                        if !present {
                                            edit.draft.add_tool(Tool {
                                                id: String::new(),
                                                name: name.clone(),
                                                description: description.clone(),
                                                command: cmd.clone(),
                                                enabled: true,
                                            });
                                        }
                                        cx.notify();
                                    }
                                });
                            },
                        ));
                    }
                    menu
                }),
        );

    let r_save = root.to_path_buf();
    let r_rev = root.to_path_buf();

    let body = v_flex()
        .w_full()
        .gap(px(14.0))
        .child(widgets::field(
            locale.text("policies.network").to_owned(),
            None,
            net_select,
            cx,
        ))
        .when(network_mode == NetworkMode::Allowlist, |col| {
            col.child(widgets::field(
                locale.text("policies.allowlist").to_owned(),
                Some(locale.text("policies.allowlist_hint").to_owned().into()),
                Textarea::new(&inputs.allowlist).h(px(80.0)),
                cx,
            ))
        })
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.denied_paths").to_owned(),
                    Some(locale.text("policies.denied_paths_hint").to_owned().into()),
                    Textarea::new(&inputs.denied_paths).h(px(86.0)),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.denied_commands").to_owned(),
                    Some(
                        locale
                            .text("policies.denied_commands_hint")
                            .to_owned()
                            .into(),
                    ),
                    Textarea::new(&inputs.denied_commands).h(px(86.0)),
                    cx,
                )),
        )
        .child(
            v_flex()
                .w_full()
                .pt(px(6.0))
                .gap(px(8.0))
                .child(theme::subheading(
                    locale.text("policies.custom.title").to_owned(),
                    cx,
                ))
                .child(
                    div()
                        .max_w(px(theme::TEXT_WIDTH))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("policies.custom.hint").to_owned()),
                )
                .child(tools_list)
                .child(add_row)
                .when(example_present, |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("policies.custom.example_present").to_owned()),
                    )
                }),
        )
        .child(widgets::field(
            locale.text("policies.escalation_title").to_owned(),
            None,
            esc_select,
            cx,
        ))
        .child(div().pt(px(6.0)).child(theme::save_bar(
            "policies-tools-save",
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
                if let Some(edit) = &mut screens.policies.policy {
                    let mut ctx = Ctx {
                        ws,
                        locale: app.locale,
                        toasts: &mut app.toasts,
                        root,
                        runner: runner.as_ref(),
                    };
                    save_policy(edit, &mut ctx);
                    if edit.error.is_none() {
                        screens.policies.policy_inputs = None;
                    }
                }
                cx.notify();
            }),
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_rev)
                    && let Some(edit) = &mut app.projects[i].screens.policies.policy
                {
                    edit.draft = PolicyForm::from_policy(&edit.saved);
                    edit.error = None;
                    app.projects[i].screens.policies.policy_inputs = None;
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
        locale.text("policies.tools.title").to_owned(),
        Some(locale.text("policies.tools.hint").to_owned().into()),
        body,
        cx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::{self, CreateRequest, Workspace, tests::Scratch};
    use crate::ui::Toasts;
    use core::prelude::v1::test;

    #[test]
    fn labels_exist_for_every_variant() {
        for locale in Locale::ALL {
            let keys = BudgetAction::ALL
                .map(|a| format!("policies.budget_action.{}", a.key()))
                .into_iter()
                .chain(Escalation::ALL.map(|e| format!("policies.escalation.{}", e.key())))
                .chain(NetworkMode::ALL.map(|m| format!("network.{}", m.key())));
            for key in keys {
                assert_ne!(locale.text(&key), key);
            }
        }
    }

    #[test]
    fn form_and_policy_convert_both_ways() {
        let policy = ToolPolicy {
            network_mode: NetworkMode::Allowlist,
            allowlist: vec!["api.example.com".into(), "*.example.com:443".into()],
            denied_paths: vec!["**/.env".into()],
            denied_commands: vec![],
            escalation_default: Escalation::AutoDeny,
            tools: vec![Tool {
                id: "t-1".into(),
                name: "Tests".into(),
                description: String::new(),
                command: "cargo test".into(),
                enabled: false,
            }],
        };
        let mut form = PolicyForm::from_policy(&policy);
        assert_eq!(form.allowlist, "api.example.com\n*.example.com:443");
        assert_eq!(form.to_policy(), policy);

        form.denied_paths = "  a \n\n b  \n".into();
        form.denied_commands = "sudo *".into();
        let edited = form.to_policy();
        assert_eq!(edited.denied_paths, ["a", "b"]);
        assert_eq!(edited.denied_commands, ["sudo *"]);
        form.denied_paths = "\n**/.env  \n".into();
        form.denied_commands = String::new();
        assert_eq!(form.to_policy(), policy);
    }

    fn workspace(label: &str) -> (Scratch, Workspace) {
        let dir = Scratch::new(label);
        let ws = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
                defaults: false,
            },
        )
        .unwrap();
        (dir, ws)
    }

    #[test]
    fn save_writes_valid_drafts_and_keeps_invalid_ones_inline() {
        let (_dir, ws) = workspace("policies-save");
        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };

        let saved = ws.store.budget().unwrap();
        let mut budget = Edit {
            draft: Budget {
                max_agent_runs: 3,
                ..saved.clone()
            },
            saved,
            error: None,
        };
        save_budget(&mut budget, &mut cx);
        assert_eq!(ws.store.budget().unwrap().max_agent_runs, 3);
        assert_eq!(budget.saved, budget.draft);
        budget.draft.warning_threshold_percent = 0;
        save_budget(&mut budget, &mut cx);
        assert_eq!(budget.error, Some("budget_invalid"));
        assert_eq!(ws.store.budget().unwrap().warning_threshold_percent, 80);

        let saved = ws.store.tool_policy().unwrap();
        let mut policy = Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        };
        policy.draft.denied_paths = "a\na".into();
        save_policy(&mut policy, &mut cx);
        assert_eq!(policy.error, Some("policy_invalid"));
        policy.draft.denied_paths = "a".into();
        save_policy(&mut policy, &mut cx);
        assert_eq!(policy.error, None);
        assert_eq!(ws.store.tool_policy().unwrap().denied_paths, ["a"]);
    }

    #[test]
    fn tools_are_saved_with_ids_and_a_bad_one_stays_inline() {
        let (_dir, ws) = workspace("policies-tools");
        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };
        let saved = ws.store.tool_policy().unwrap();
        let mut edit = Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        };
        let blank = |name: &str, command: &str| Tool {
            id: String::new(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            enabled: true,
        };
        edit.draft.add_tool(blank(" Tests ", "pipe | me"));
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, Some("tool_command_invalid"));
        assert!(ws.store.tool_policy().unwrap().tools.is_empty());

        edit.draft.tools[0].command = "cargo test".into();
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, None);
        let tool = &edit.draft.tools[0];
        assert_eq!(tool.name, "Tests");
        assert!(!tool.id.is_empty());
        assert_eq!(edit.draft.to_policy(), edit.saved);
        assert_eq!(ws.store.tool_policy().unwrap().tools[0].id, tool.id);

        edit.draft.add_tool(blank("tests", "git status"));
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, Some("tool_name_taken"));
    }

    #[test]
    fn tool_picker_drops_missing_tool_ids() {
        let tool = |id: &str, enabled: bool| Tool {
            id: id.into(),
            name: format!("Tool {id}"),
            description: String::new(),
            command: "git status".into(),
            enabled,
        };
        let tools = [tool("a", true), tool("b", false)];
        let mut selected = vec!["b".to_owned(), "gone".to_owned()];
        widgets::prune_missing_tools(&tools, &mut selected);
        assert_eq!(selected, ["b"]);
    }
}
