use crate::theme::px;
use std::collections::HashMap;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Edit, PolicyForm, PolicyInputs, ToolRowInputs, save_policy};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::defaults::TOOL_EXAMPLES;
use crate::i18n::Locale;
use crate::model::{Escalation, NetworkMode, Tool, ToolPolicy};
use crate::theme::{self, Tone};
use crate::ui::{Ctx, widgets};

pub(super) fn ensure_policy_inputs(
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
        let codex_features =
            cx.new(|cx| TextareaState::new(window, cx).default_value(f.codex_features));
        let inherit_env = cx.new(|cx| TextareaState::new(window, cx).default_value(f.inherit_env));
        let remote = cx.new(|cx| InputState::new(window, cx).default_value(f.remote));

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
        bind_area!(codex_features, codex_features);
        bind_area!(inherit_env, inherit_env);
        bind_area!(remote, remote);

        app.projects[index].screens.policies.policy_inputs = Some(PolicyInputs {
            allowlist,
            denied_paths,
            denied_commands,
            codex_features,
            inherit_env,
            remote,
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

pub(super) fn render_policy_section(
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
    let global_agents = app.agents().unwrap_or_default();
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
            let agents_control: AnyElement = if global_agents.is_empty() {
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(locale.text("policies.custom.agents_empty").to_owned())
                    .into_any_element()
            } else {
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.0))
                    .children(global_agents.iter().enumerate().map(|(agent_idx, agent)| {
                        let checked = tool.agent_ids.contains(&agent.id);
                        let agent_id = agent.id.clone();
                        let r_agent = root.to_path_buf();
                        widgets::checkbox(
                            ("policy-tool-agent", (key_val as usize) * 1024 + agent_idx),
                            agent.name.clone(),
                            checked,
                            cx.listener(move |app, next: &bool, _, cx| {
                                if let Some(i) = app.entry_index(&r_agent)
                                    && let Some(edit) = &mut app.projects[i].screens.policies.policy
                                    && let Some(pos) =
                                        edit.draft.tool_keys.iter().position(|k| *k == key_val)
                                {
                                    let ids = &mut edit.draft.tools[pos].agent_ids;
                                    if *next {
                                        if !ids.contains(&agent_id) {
                                            ids.push(agent_id.clone());
                                        }
                                    } else {
                                        ids.retain(|id| id != &agent_id);
                                    }
                                    cx.notify();
                                }
                            }),
                        )
                    }))
                    .into_any_element()
            };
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
                    .child(widgets::field(
                        locale.text("policies.custom.agents").to_owned(),
                        None,
                        agents_control,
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
                            agent_ids: Vec::new(),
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
                                                agent_ids: Vec::new(),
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
        .child(clients_and_git(edit, inputs, locale, root, cx))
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
                if let Some(edit) = &mut screens.policies.policy {
                    let mut ctx = Ctx {
                        ws,
                        app_store,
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

/// The Clients and Git groups: Codex features kept on, extra environment variables, the remote
/// and whether SAIO's own Git runs hooks and signs.
fn clients_and_git(
    edit: &Edit<ToolPolicy, PolicyForm>,
    inputs: &PolicyInputs,
    locale: Locale,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Div {
    let git_check = |id: &'static str, key: &str, checked: bool, set: fn(&mut PolicyForm, bool)| {
        let r = root.to_path_buf();
        widgets::checkbox(
            id,
            locale.text(key).to_owned(),
            checked,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(i) = app.entry_index(&r)
                    && let Some(edit) = &mut app.projects[i].screens.policies.policy
                {
                    set(&mut edit.draft, *next);
                    cx.notify();
                }
            }),
        )
    };
    let hooks = git_check(
        "policies-git-hooks",
        "policies.git_hooks",
        edit.draft.git_hooks,
        |d, on| d.git_hooks = on,
    );
    let signing = git_check(
        "policies-git-signing",
        "policies.git_signing",
        edit.draft.git_signing,
        |d, on| d.git_signing = on,
    );
    v_flex()
        .w_full()
        .pt(px(6.0))
        .gap(px(12.0))
        .child(theme::subheading(
            locale.text("policies.clients.title").to_owned(),
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(16.0))
                .child(widgets::field(
                    locale.text("policies.codex_features").to_owned(),
                    Some(
                        locale
                            .text("policies.codex_features_hint")
                            .to_owned()
                            .into(),
                    ),
                    Textarea::new(&inputs.codex_features).h(px(86.0)),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("policies.inherit_env").to_owned(),
                    Some(locale.text("policies.inherit_env_hint").to_owned().into()),
                    Textarea::new(&inputs.inherit_env).h(px(86.0)),
                    cx,
                )),
        )
        .child(theme::subheading(
            locale.text("policies.git.title").to_owned(),
            cx,
        ))
        .child(widgets::field(
            locale.text("policies.remote").to_owned(),
            Some(locale.text("policies.remote_hint").to_owned().into()),
            div()
                .max_w(px(260.0))
                .child(Input::new(&inputs.remote).small()),
            cx,
        ))
        .child(hooks)
        .child(signing)
}
