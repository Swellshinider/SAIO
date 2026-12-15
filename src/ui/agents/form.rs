//! The create, edit and duplicate form for agent profiles.

use super::*;
use crate::theme::px;

/// Returns the default model suggestion for `new_provider` when switching providers away from
/// `old_provider` if `current_model` is empty or matches a suggested model for `old_provider`.
/// Custom model identifiers entered by the operator are left untouched.
pub(super) fn model_after_provider_change(
    old_provider: &str,
    new_provider: &str,
    current_model: &str,
) -> Option<String> {
    if old_provider == new_provider {
        return None;
    }
    let trimmed = current_model.trim();
    let replaces = trimmed.is_empty()
        || providers::models_for(old_provider)
            .iter()
            .any(|m| m.name == trimmed);
    if !replaces {
        return None;
    }
    Some(
        providers::models_for(new_provider)
            .first()
            .map(|m| m.name)
            .unwrap_or("")
            .to_owned(),
    )
}

fn render_instruction_assignments(app: &SaioApp, index: usize, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let form = &app.projects[index].screens.agents.form;
    let mut body = v_flex().w_full().gap(px(8.0));
    match app.instructions() {
        Err(err) => body = body.child(theme::notice(Tone::Danger, error_text(locale, &err), cx)),
        Ok(items) => {
            for (idx, item) in items.into_iter().filter(|item| item.enabled).enumerate() {
                let inherited =
                    crate::skills::activation_matches_role(&item.activation, &form.role_name())
                        .is_some();
                let active = !form.excluded_instruction_ids.contains(&item.id)
                    && (inherited || form.instruction_ids.contains(&item.id));
                let stats =
                    crate::skills::skill_token_stats(&item.name, &item.description, &item.content);
                let label = format!(
                    "{} ({} tok)",
                    item.name,
                    crate::skills::format_tokens(stats.total_tokens)
                );
                let id = item.id;
                let root = root.clone();
                body = body.child(widgets::checkbox(
                    ("agent-instruction", idx),
                    label,
                    active,
                    cx.listener(move |app, checked: &bool, _, cx| {
                        if let Some(index) = app.entry_index(&root) {
                            let form = &mut app.projects[index].screens.agents.form;
                            form.instruction_ids.retain(|entry| entry != &id);
                            form.excluded_instruction_ids.retain(|entry| entry != &id);
                            if *checked && !inherited {
                                form.instruction_ids.push(id.clone());
                            } else if !*checked && inherited {
                                form.excluded_instruction_ids.push(id.clone());
                            }
                            cx.notify();
                        }
                    }),
                ));
            }
        }
    }
    theme::section(
        locale.text("instructions.title").to_owned(),
        Some(locale.text("instructions.profile_hint").to_owned().into()),
        body,
        cx,
    )
}

fn ensure_form_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.agents.inputs.is_some() {
        return;
    }
    let root = app.projects[index].root.clone();
    let f = &app.projects[index].screens.agents.form;

    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let custom_role = cx.new(|cx| InputState::new(window, cx).default_value(f.custom_role.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let model = cx.new(|cx| InputState::new(window, cx).default_value(f.model.clone()));
    let fallbacks = cx.new(|cx| TextareaState::new(window, cx).default_value(f.fallbacks.clone()));
    let preset = cx.new(|cx| InputState::new(window, cx).default_value(f.preset.clone()));
    let instructions =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.instructions.clone()));
    let paths = cx.new(|cx| TextareaState::new(window, cx).default_value(f.paths.clone()));
    let max_turns =
        cx.new(|cx| InputState::new(window, cx).default_value(f.limits.max_turns.to_string()));
    let max_runtime = cx.new(|cx| {
        InputState::new(window, cx).default_value(f.limits.max_runtime_seconds.to_string())
    });
    let max_tool_calls =
        cx.new(|cx| InputState::new(window, cx).default_value(f.limits.max_tool_calls.to_string()));
    let max_instances =
        cx.new(|cx| InputState::new(window, cx).default_value(f.limits.max_instances.to_string()));
    let max_questions =
        cx.new(|cx| InputState::new(window, cx).default_value(f.limits.max_questions.to_string()));
    let writable_roots =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.writable_roots.clone()));
    let schema = cx.new(|cx| TextareaState::new(window, cx).default_value(f.schema.clone()));

    let mut subs = Vec::new();
    macro_rules! bind_str {
        ($inp:expr, $field:ident) => {{
            let r = root.clone();
            subs.push(
                cx.subscribe_in(&$inp, window, move |app, inp, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change)
                        && let Some(i) = app.entry_index(&r)
                    {
                        app.projects[i].screens.agents.form.$field =
                            inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }),
            );
        }};
    }
    bind_str!(name, name);
    bind_str!(custom_role, custom_role);
    bind_str!(description, description);
    bind_str!(model, model);
    bind_str!(fallbacks, fallbacks);
    bind_str!(preset, preset);
    bind_str!(instructions, instructions);
    bind_str!(paths, paths);
    bind_str!(writable_roots, writable_roots);
    bind_str!(schema, schema);

    macro_rules! bind_lim {
        ($inp:expr, $field:ident, $step:expr, $range:expr) => {{
            let r = root.clone();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    let Some(i) = app.entry_index(&r) else {
                        return;
                    };
                    match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                app.projects[i].screens.agents.form.limits.$field = v;
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                app.projects[i].screens.agents.form.limits.$field = v;
                            } else {
                                let canonical = app.projects[i]
                                    .screens
                                    .agents
                                    .form
                                    .limits
                                    .$field
                                    .to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                },
            ));
            let r = root.clone();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(i) = app.entry_index(&r) {
                        let cur = app.projects[i].screens.agents.form.limits.$field;
                        let next = widgets::step_u32(cur, action, $step, $range);
                        app.projects[i].screens.agents.form.limits.$field = next;
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }
    bind_lim!(max_turns, max_turns, 5, 1..=1_000_000);
    bind_lim!(max_runtime, max_runtime_seconds, 60, 1..=1_000_000);
    bind_lim!(max_tool_calls, max_tool_calls, 10, 1..=1_000_000);
    bind_lim!(max_instances, max_instances, 1, 1..=1_000_000);
    bind_lim!(max_questions, max_questions, 1, 1..=20);

    app.projects[index].screens.agents.inputs = Some(FormInputs {
        name,
        custom_role,
        description,
        model,
        fallbacks,
        preset,
        instructions,
        paths,
        max_turns,
        max_runtime,
        max_tool_calls,
        max_instances,
        max_questions,
        writable_roots,
        schema,
        _subs: subs,
    });
}

pub(super) fn render_form(
    app: &mut SaioApp,
    index: usize,
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();

    let providers = app.providers().unwrap_or_default();
    let tools = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return div().into_any_element();
        };
        ws.store.tool_policy().map(|p| p.tools).unwrap_or_default()
    };
    widgets::prune_missing_tools(
        &tools,
        &mut app.projects[index].screens.agents.form.permissions.tools,
    );
    ensure_form_inputs(app, index, window, cx);

    let Some(inputs) = &app.projects[index].screens.agents.inputs else {
        return div().into_any_element();
    };
    let f = &app.projects[index].screens.agents.form;
    let role_idx = f.role;
    let current_provider = f.provider.clone();
    let perms = f.permissions.clone();

    let title = locale
        .text(if edit.is_some() {
            "agents.edit_title"
        } else {
            "agents.new"
        })
        .to_owned();
    let subtitle = edit
        .is_some()
        .then(|| locale.text("agents.versions_note").to_owned().into());

    let r_cancel = root.clone();
    let edit_cancel = edit.clone();
    let r_save = root.clone();
    let edit_save = edit;

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("agent-form-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_cancel) {
                        app.projects[i].screens.agents.view =
                            edit_cancel.clone().map_or(View::List, View::Detail);
                        app.projects[i].screens.agents.inputs = None;
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("agent-form-save")
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let Some(i) = app.entry_index(&r_save) else {
                        return;
                    };
                    let input = app.projects[i].screens.agents.form.to_input();
                    let result = {
                        let Mode::Project(ws) = &app.projects[i].mode else {
                            return;
                        };
                        match &edit_save {
                            Some(id) => ws.store.update_agent(id, input),
                            None => ws.store.create_agent(input),
                        }
                    };
                    match result {
                        Ok(agent) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.projects[i].screens.agents.view = View::Detail(agent.id);
                            app.projects[i].screens.agents.inputs = None;
                            app.projects[i].screens.threads.refresh();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    // Role dropdown.
    let role_text = STANDARD_ROLES.get(role_idx).map_or_else(
        || locale.text("agents.role_custom").to_owned(),
        |r| locale.text(&format!("agents.role.{r}")).to_owned(),
    );
    let app_h1 = cx.entity().clone();
    let r_role = root.clone();
    let role_select = Button::new("agent-role-select")
        .secondary()
        .small()
        .label(role_text)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for (idx, r_name) in STANDARD_ROLES.iter().enumerate() {
                let h = app_h1.clone();
                let r = r_role.clone();
                let label = locale.text(&format!("agents.role.{r_name}")).to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(role_idx == idx).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.agents.form.role = idx;
                                cx.notify();
                            }
                        });
                    },
                ));
            }
            let custom_idx = STANDARD_ROLES.len();
            let h = app_h1.clone();
            let r = r_role.clone();
            menu = menu.item(
                PopupMenuItem::new(locale.text("agents.role_custom").to_owned())
                    .checked(role_idx == custom_idx)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.agents.form.role = custom_idx;
                                cx.notify();
                            }
                        });
                    }),
            );
            menu
        });

    let identity_section = theme::section(
        locale.text("agents.identity").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(widgets::field(
                locale.text("agents.name").to_owned(),
                None,
                Input::new(&inputs.name).small(),
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.role").to_owned(),
                None,
                role_select,
                cx,
            ))
            .when(role_idx == STANDARD_ROLES.len(), |col| {
                col.child(widgets::field(
                    locale.text("agents.role_custom_name").to_owned(),
                    None,
                    Input::new(&inputs.custom_role).small(),
                    cx,
                ))
            })
            .child(widgets::field(
                locale.text("agents.description").to_owned(),
                None,
                Textarea::new(&inputs.description).h(px(64.0)),
                cx,
            )),
        cx,
    );

    // Provider dropdown + suggestions.
    let prov_label = if current_provider.is_empty() {
        locale.text("common.none").to_owned()
    } else {
        provider_name(&providers, &current_provider)
    };
    let app_h2 = cx.entity().clone();
    let r_prov = root.clone();
    let prov_list = providers.clone();
    let cur_prov = current_provider.clone();
    let model_input_entity = inputs.model.clone();
    let model_input_for_prov = model_input_entity.clone();
    let prov_select = Button::new("agent-provider-select")
        .secondary()
        .small()
        .label(prov_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for p in &prov_list {
                let h = app_h2.clone();
                let r = r_prov.clone();
                let pid = p.id.clone();
                let model_input = model_input_for_prov.clone();
                menu = menu.item(
                    PopupMenuItem::new(p.name.clone())
                        .checked(cur_prov == p.id)
                        .on_click(move |_, window, cx| {
                            let next_model = h.update(cx, |app, cx| {
                                let i = app.entry_index(&r)?;
                                let form = &mut app.projects[i].screens.agents.form;
                                let next =
                                    model_after_provider_change(&form.provider, &pid, &form.model);
                                form.provider = pid.clone();
                                if let Some(ref model) = next {
                                    form.model = model.clone();
                                }
                                cx.notify();
                                next
                            });
                            if let Some(next_model) = next_model {
                                model_input.update(cx, |st, cx| {
                                    st.set_value(next_model, window, cx);
                                });
                            }
                        }),
                );
            }
            menu
        });

    let suggestions = providers::models_for(&current_provider);
    let model_section = theme::section(
        locale.text("agents.model_policy").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(widgets::field(
                locale.text("agents.provider").to_owned(),
                None,
                prov_select,
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.model").to_owned(),
                None,
                Input::new(&inputs.model).small(),
                cx,
            ))
            .when(!suggestions.is_empty(), |col| {
                let mut chips = h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("agents.suggestions").to_owned()),
                    );
                for (si, m) in suggestions.iter().enumerate() {
                    let r_sug = root.clone();
                    let name = m.name.to_owned();
                    let mi = model_input_entity.clone();
                    chips = chips.child(
                        Button::new(("agent-model-sug", si))
                            .secondary()
                            .xsmall()
                            .label(name.clone())
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if let Some(i) = app.entry_index(&r_sug) {
                                    app.projects[i].screens.agents.form.model = name.clone();
                                    mi.update(cx, |st, cx| st.set_value(name.clone(), window, cx));
                                    cx.notify();
                                }
                            })),
                    );
                }
                col.child(chips)
            })
            .child(widgets::field(
                locale.text("agents.fallbacks").to_owned(),
                None,
                Textarea::new(&inputs.fallbacks).h(px(74.0)),
                cx,
            )),
        cx,
    );

    // Permissions section.
    macro_rules! perm_switch {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            let r = root.clone();
            widgets::toggle_switch(
                $id,
                locale.text($key).to_owned(),
                $val,
                false,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r) {
                        ($set)(&mut app.projects[i].screens.agents.form.permissions, *next);
                        cx.notify();
                    }
                }),
            )
        }};
    }

    let switches = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-read",
                    "agents.fs_read",
                    perms.filesystem.read,
                    |p: &mut AgentPermissions, v| p.filesystem.read = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-write",
                    "agents.fs_write",
                    perms.filesystem.write,
                    |p: &mut AgentPermissions, v| p.filesystem.write = v
                ))),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-del",
                    "agents.fs_delete",
                    perms.filesystem.delete,
                    |p: &mut AgentPermissions, v| p.filesystem.delete = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-shell",
                    "agents.shell_run",
                    perms.shell_execute,
                    // A shell can delete files and reach the network whatever the other switches
                    // say, so turning it on grants deletion and best-effort rules. Turning it off
                    // takes the rules back, which would otherwise loosen the tools' commands, and deletion
                    // from an agent that cannot write.
                    |p: &mut AgentPermissions, v| {
                        p.shell_execute = v;
                        p.guarded_shell = v;
                        p.filesystem.delete = v || (p.filesystem.delete && p.filesystem.write);
                    }
                ))),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-git-read",
                    "agents.git_read",
                    perms.git.read,
                    |p: &mut AgentPermissions, v| p.git.read = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-can-ask",
                    "agents.can_ask",
                    perms.can_ask,
                    |p: &mut AgentPermissions, v| p.can_ask = v
                ))),
        );

    // Commit, push and pull request: Manual (the operator does it) or Autonomous (the agent).
    macro_rules! git_mode {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            let h = cx.entity().clone();
            let r = root.clone();
            let mode = |on: bool| {
                if on {
                    "agents.git_autonomous"
                } else {
                    "agents.git_manual"
                }
            };
            let select = Button::new($id)
                .secondary()
                .small()
                .label(locale.text(mode($val)).to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for on in [false, true] {
                        let (h, r) = (h.clone(), r.clone());
                        menu = menu.item(
                            PopupMenuItem::new(locale.text(mode(on)).to_owned())
                                .checked($val == on)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r) {
                                            let p = &mut app.projects[i].screens.agents.form;
                                            ($set)(&mut p.permissions, on);
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });
            widgets::field(locale.text($key).to_owned(), None, select, cx)
        }};
    }
    let git_modes = h_flex()
        .w_full()
        .gap(px(12.0))
        .child(git_mode!(
            "agent-git-commit",
            "agents.git_commit",
            perms.git.commit,
            |p: &mut AgentPermissions, v| p.git.commit = v
        ))
        .child(git_mode!(
            "agent-git-push",
            "agents.git_push",
            perms.git.push,
            |p: &mut AgentPermissions, v| p.git.push = v
        ))
        .child(git_mode!(
            "agent-git-pr",
            "agents.git_pull_request",
            perms.git.pull_request,
            |p: &mut AgentPermissions, v| p.git.pull_request = v
        ));

    // A checkbox with what it means underneath.
    macro_rules! perm_check {
        ($id:expr, $key:expr, $hint:expr, $val:expr, $set:expr) => {{
            let r = root.clone();
            v_flex()
                .w_full()
                .gap(px(4.0))
                .child(widgets::checkbox(
                    $id,
                    locale.text($key).to_owned(),
                    $val,
                    cx.listener(move |app, next: &bool, _, cx| {
                        if let Some(i) = app.entry_index(&r) {
                            ($set)(&mut app.projects[i].screens.agents.form.permissions, *next);
                            cx.notify();
                        }
                    }),
                ))
                .child(
                    div()
                        .max_w(px(theme::TEXT_WIDTH))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text($hint).to_owned()),
                )
        }};
    }
    let client_checks = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(perm_check!(
            "perm-guarded-shell",
            "agents.guarded_shell",
            "agents.guarded_shell_hint",
            perms.guarded_shell,
            |p: &mut AgentPermissions, v| p.guarded_shell = v
        ))
        .child(perm_check!(
            "perm-user-config",
            "agents.load_user_config",
            "agents.load_user_config_hint",
            perms.load_user_config,
            |p: &mut AgentPermissions, v| p.load_user_config = v
        ));

    let app_h3 = cx.entity().clone();
    let r_tools = root.clone();
    let tools_picker = widgets::tool_picker(
        "agent-tool",
        locale,
        &tools,
        &perms.tools,
        move |tool_id, on, _, cx| {
            app_h3.update(cx, |app, cx| {
                if let Some(i) = app.entry_index(&r_tools) {
                    let list = &mut app.projects[i].screens.agents.form.permissions.tools;
                    if on {
                        if !list.contains(&tool_id) {
                            list.push(tool_id);
                        }
                    } else {
                        list.retain(|id| id != &tool_id);
                    }
                    cx.notify();
                }
            });
        },
        cx,
    );

    let app_h4 = cx.entity().clone();
    let r_net = root.clone();
    let cur_net = perms.network;
    let net_select = Button::new("agent-net-select")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("network.{}", cur_net.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in NetworkMode::ALL {
                let h = app_h4.clone();
                let r = r_net.clone();
                let label = locale.text(&format!("network.{}", mode.key())).to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_net == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.agents.form.permissions.network = mode;
                                cx.notify();
                            }
                        });
                    },
                ));
            }
            menu
        });

    let app_h5 = cx.entity().clone();
    let r_sec = root.clone();
    let cur_sec = perms.secrets;
    let sec_select = Button::new("agent-sec-select")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("agents.secrets.{}", cur_sec.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in SecretsMode::ALL {
                let h = app_h5.clone();
                let r = r_sec.clone();
                let label = locale
                    .text(&format!("agents.secrets.{}", mode.key()))
                    .to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_sec == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r) {
                                app.projects[i].screens.agents.form.permissions.secrets = mode;
                                cx.notify();
                            }
                        });
                    },
                ));
            }
            menu
        });

    let perms_section = theme::section(
        locale.text("agents.permissions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(switches)
            .child(git_modes)
            .child(client_checks)
            .child(tools_picker)
            .child(widgets::field(
                locale.text("agents.paths_hint").to_owned(),
                None,
                Textarea::new(&inputs.paths).h(px(72.0)),
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.writable_roots").to_owned(),
                Some(locale.text("agents.writable_roots_hint").to_owned().into()),
                Textarea::new(&inputs.writable_roots).h(px(56.0)),
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(widgets::field(
                        locale.text("agents.network").to_owned(),
                        None,
                        net_select,
                        cx,
                    ))
                    .child(widgets::field(
                        locale.text("agents.secrets").to_owned(),
                        None,
                        sec_select,
                        cx,
                    )),
            ),
        cx,
    );

    let limits_section = theme::section(
        locale.text("agents.limits").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(widgets::field(
                        locale.text("agents.max_turns").to_owned(),
                        None,
                        NumberInput::new(&inputs.max_turns).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        locale.text("agents.max_runtime").to_owned(),
                        None,
                        NumberInput::new(&inputs.max_runtime).small(),
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(widgets::field(
                        locale.text("agents.max_tool_calls").to_owned(),
                        None,
                        NumberInput::new(&inputs.max_tool_calls).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        locale.text("agents.max_instances").to_owned(),
                        None,
                        NumberInput::new(&inputs.max_instances).small(),
                        cx,
                    )),
            )
            .child(widgets::field(
                locale.text("agents.max_questions").to_owned(),
                None,
                NumberInput::new(&inputs.max_questions).small(),
                cx,
            )),
        cx,
    );

    let instructions_section = theme::section(
        locale.text("agents.instructions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(widgets::field(
                locale.text("agents.preset").to_owned(),
                Some(locale.text("agents.preset_hint").to_owned().into()),
                Input::new(&inputs.preset).small(),
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.custom_instructions").to_owned(),
                None,
                Textarea::new(&inputs.instructions).h(px(220.0)),
                cx,
            )),
        cx,
    );

    let all_skills = app.skills().unwrap_or_default();
    let skill_budget = app.skill_budget();
    let draft_input = app.projects[index].screens.agents.form.to_input();
    let draft_profile = crate::model::AgentProfile {
        id: "draft".into(),
        name: draft_input.name.clone(),
        description: draft_input.description.clone(),
        role: draft_input.role.clone(),
        version: 1,
        enabled: true,
        model_policy: draft_input.model_policy.clone(),
        instructions: draft_input.instructions.clone(),
        permissions: draft_input.permissions.clone(),
        limits: draft_input.limits.clone(),
        output_schema: draft_input.output_schema.clone(),
        skill_ids: draft_input.skill_ids.clone(),
        excluded_skill_ids: draft_input.excluded_skill_ids.clone(),
        instruction_ids: draft_input.instruction_ids.clone(),
        excluded_instruction_ids: draft_input.excluded_instruction_ids.clone(),
        updated_at: String::new(),
        versions: Vec::new(),
    };
    let draft_overhead = crate::skills::profile_prompt_overhead(&draft_profile, &all_skills, None);
    let reusable_tokens = crate::instructions::resolve_instructions(
        &app.instructions().unwrap_or_default(),
        &draft_profile,
        None,
    )
    .total_tokens;
    let target = skill_budget.target_tokens_per_agent.max(1);
    let bar_denom = (target.max(draft_overhead.skills_tokens) as f32).max(1.0);
    let form_segments: Vec<(f32, Hsla)> = draft_overhead
        .resolved
        .items
        .iter()
        .enumerate()
        .map(|(i, sk)| {
            (
                sk.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();
    let form_skill_tone = crate::skills::budget_tone(draft_overhead.skills_tokens, &skill_budget);

    let enabled_skills: Vec<crate::model::Skill> =
        all_skills.into_iter().filter(|sk| sk.enabled).collect();
    let inherited_skills: Vec<crate::model::Skill> = enabled_skills
        .iter()
        .filter(|sk| {
            crate::skills::activation_matches_role(&sk.activation, &draft_profile.role).is_some()
        })
        .cloned()
        .collect();
    let assignable_skills: Vec<crate::model::Skill> = enabled_skills
        .iter()
        .filter(|sk| {
            crate::skills::activation_matches_role(&sk.activation, &draft_profile.role).is_none()
        })
        .cloned()
        .collect();

    let skills_section = theme::section(
        locale.text("agents.skills").to_owned(),
        Some(
            locale
                .format(
                    "instructions.overhead",
                    &[
                        (
                            "base",
                            &crate::skills::format_tokens(draft_overhead.instructions_tokens),
                        ),
                        (
                            "skills",
                            &crate::skills::format_tokens(draft_overhead.skills_tokens),
                        ),
                        (
                            "instructions",
                            &crate::skills::format_tokens(reusable_tokens),
                        ),
                        (
                            "total",
                            &crate::skills::format_tokens(
                                draft_overhead.total_tokens.saturating_add(reusable_tokens),
                            ),
                        ),
                    ],
                )
                .into(),
        ),
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(theme::badge(
                        form_skill_tone,
                        format!(
                            "{} / {} tok",
                            crate::skills::format_tokens(draft_overhead.skills_tokens),
                            crate::skills::format_tokens(target)
                        ),
                        cx,
                    ))
                    .child(
                        Button::new("agent-form-manage-skills")
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::SKILLS)
                            .label(locale.text("agents.skills_manage").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.open_skills(cx);
                            })),
                    ),
            )
            .child(theme::token_bar(
                &form_segments,
                7.0,
                draft_overhead.skills_tokens > target,
                cx,
            ))
            .when(enabled_skills.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("agents.skills_none_library").to_owned()),
                )
            })
            .when(!inherited_skills.is_empty(), |col| {
                col.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.secondary)
                                .child(locale.text("agents.skills_inherited").to_owned()),
                        )
                        .children(inherited_skills.into_iter().enumerate().map(|(idx, sk)| {
                            let is_excluded = draft_profile
                                .excluded_skill_ids
                                .iter()
                                .any(|id| id == &sk.id);
                            let stats = crate::skills::stats_for_skill(&sk);
                            let sid = sk.id.clone();
                            let r = root.clone();
                            let label = format!(
                                "{} ({} tok)",
                                sk.name,
                                crate::skills::format_tokens(stats.total_tokens)
                            );
                            widgets::checkbox(
                                ("agent-skill-inherited", idx),
                                label,
                                !is_excluded,
                                cx.listener(move |app, checked: &bool, _, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .agents
                                            .form
                                            .set_inherited_skill(&sid, *checked);
                                        cx.notify();
                                    }
                                }),
                            )
                        })),
                )
            })
            .when(!assignable_skills.is_empty(), |col| {
                col.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.secondary)
                                .child(locale.text("agents.skills_assigned").to_owned()),
                        )
                        .children(assignable_skills.into_iter().enumerate().map(|(idx, sk)| {
                            let is_assigned = draft_profile.skill_ids.iter().any(|id| id == &sk.id);
                            let stats = crate::skills::stats_for_skill(&sk);
                            let sid = sk.id.clone();
                            let r = root.clone();
                            let label = format!(
                                "{} ({} tok)",
                                sk.name,
                                crate::skills::format_tokens(stats.total_tokens)
                            );
                            widgets::checkbox(
                                ("agent-skill-assigned", idx),
                                label,
                                is_assigned,
                                cx.listener(move |app, checked: &bool, _, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .agents
                                            .form
                                            .set_assigned_skill(&sid, *checked);
                                        cx.notify();
                                    }
                                }),
                            )
                        })),
                )
            }),
        cx,
    );

    let reusable_instructions_section = render_instruction_assignments(app, index, cx);

    let schema_section = theme::section(
        locale.text("agents.output_schema").to_owned(),
        None,
        widgets::field(
            locale.text("agents.schema").to_owned(),
            None,
            div()
                .w_full()
                .font_family(cx.theme().mono_font_family.clone())
                .child(Textarea::new(&inputs.schema).h(px(150.0))),
            cx,
        ),
        cx,
    );

    let viewport_w = theme::viewport_width(window, cx);
    let wide = viewport_w >= SPLIT_WIDTH;

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(two_columns(
            wide,
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(identity_section)
                .child(model_section),
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(perms_section)
                .child(limits_section),
        ))
        .child(instructions_section)
        .child(skills_section)
        .child(reusable_instructions_section)
        .child(schema_section);

    theme::page(title, subtitle, Some(actions), body, cx).into_any_element()
}
