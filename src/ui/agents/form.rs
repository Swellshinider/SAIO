//! The create, edit and duplicate form for app-wide agent profiles.

use std::convert::identity;

use super::*;
use crate::theme::px;

/// Returns the default available model for `new_provider` when switching away from `old_provider`.
pub(super) fn model_after_provider_change(
    old_provider: &str,
    new_provider: &str,
) -> Option<String> {
    if old_provider == new_provider {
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

fn render_instruction_assignments(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let form = &app.agents_ui.form;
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
                body = body.child(widgets::checkbox(
                    ("agent-instruction", idx),
                    label,
                    active,
                    cx.listener(move |app, checked: &bool, _, cx| {
                        let form = &mut app.agents_ui.form;
                        form.instruction_ids.retain(|entry| entry != &id);
                        form.excluded_instruction_ids.retain(|entry| entry != &id);
                        if *checked && !inherited {
                            form.instruction_ids.push(id.clone());
                        } else if !*checked && inherited {
                            form.excluded_instruction_ids.push(id.clone());
                        }
                        cx.notify();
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

fn ensure_form_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.agents_ui.inputs.is_some() {
        return;
    }
    let f = &app.agents_ui.form;

    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let preset = cx.new(|cx| InputState::new(window, cx).default_value(f.preset.clone()));
    let instructions =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.instructions.clone()));
    let paths = cx.new(|cx| TextareaState::new(window, cx).default_value(f.paths.clone()));
    let limit_text = |limit: Option<u32>| limit.map(|value| value.to_string()).unwrap_or_default();
    let max_turns =
        cx.new(|cx| InputState::new(window, cx).default_value(limit_text(f.limits.max_turns)));
    let max_runtime = cx.new(|cx| {
        InputState::new(window, cx).default_value(limit_text(f.limits.max_runtime_seconds))
    });
    let max_tool_calls =
        cx.new(|cx| InputState::new(window, cx).default_value(limit_text(f.limits.max_tool_calls)));
    let max_instances =
        cx.new(|cx| InputState::new(window, cx).default_value(f.limits.max_instances.to_string()));
    let max_questions =
        cx.new(|cx| InputState::new(window, cx).default_value(limit_text(f.limits.max_questions)));
    let writable_roots =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.writable_roots.clone()));
    let schema = cx.new(|cx| TextareaState::new(window, cx).default_value(f.schema.clone()));

    let mut subs = Vec::new();
    macro_rules! bind_str {
        ($inp:expr, $field:ident) => {{
            subs.push(
                cx.subscribe_in(&$inp, window, |app, inp, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        app.agents_ui.form.$field = inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }),
            );
        }};
    }
    bind_str!(name, name);
    bind_str!(description, description);
    bind_str!(preset, preset);
    bind_str!(instructions, instructions);
    bind_str!(paths, paths);
    bind_str!(writable_roots, writable_roots);
    bind_str!(schema, schema);

    let parse_optional = |raw: &str| {
        if raw.is_empty() {
            Some(None)
        } else {
            raw.parse::<u32>().ok().map(Some)
        }
    };
    let parse_required = |raw: &str| raw.parse::<u32>().ok();
    macro_rules! bind_lim {
        (optional $inp:ident, $field:ident, $step:expr, $range:expr) => {
            bind_lim!(@bind $inp, $field, $step, $range, parse_optional, identity, Some)
        };
        (required $inp:ident, $field:ident, $step:expr, $range:expr) => {
            bind_lim!(@bind $inp, $field, $step, $range, parse_required, Some, identity)
        };
        (@bind $inp:ident, $field:ident, $step:expr, $range:expr, $parse:expr, $view:expr, $wrap:expr) => {{
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    if !matches!(ev, InputEvent::Change | InputEvent::Blur) {
                        return;
                    }
                    if let Some(v) = ($parse)(inp.read(cx).value().trim()) {
                        app.agents_ui.form.limits.$field = v;
                        cx.notify();
                    } else if matches!(ev, InputEvent::Blur) {
                        let canonical = limit_text(($view)(app.agents_ui.form.limits.$field));
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        cx.notify();
                    }
                },
            ));
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    let cur: Option<u32> = ($view)(app.agents_ui.form.limits.$field);
                    let next = cur.map_or_else(
                        || ($view)(AgentLimits::default().$field).unwrap_or(1),
                        |value| widgets::step_u32(value, action, $step, $range),
                    );
                    app.agents_ui.form.limits.$field = ($wrap)(next);
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                },
            ));
        }};
    }
    bind_lim!(optional max_turns, max_turns, 5, 1..=1_000_000);
    bind_lim!(optional max_runtime, max_runtime_seconds, 60, 1..=1_000_000);
    bind_lim!(optional max_tool_calls, max_tool_calls, 10, 1..=1_000_000);
    bind_lim!(required max_instances, max_instances, 1, 1..=1_000_000);
    bind_lim!(optional max_questions, max_questions, 1, 1..=20);

    app.agents_ui.inputs = Some(FormInputs {
        name,
        description,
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
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let providers = app.providers().unwrap_or_default();
    let configured_roles = app.roles().unwrap_or_default();
    ensure_form_inputs(app, window, cx);

    let Some(inputs) = &app.agents_ui.inputs else {
        return div().into_any_element();
    };
    let f = &app.agents_ui.form;
    let current_role = f.role.clone();
    let current_provider = f.provider.clone();
    let current_model = f.model.clone();
    let current_fallbacks = f.fallbacks.clone();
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

    let edit_cancel = edit.clone();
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
                    app.agents_ui.view = edit_cancel.clone().map_or(View::List, View::Detail);
                    app.agents_ui.inputs = None;
                    cx.notify();
                })),
        )
        .child(
            Button::new("agent-form-save")
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let input = app.agents_ui.form.to_input();
                    let result = match (&app.app_store, &edit_save) {
                        (Some(store), Some(id)) => store.update_agent(id, input),
                        (Some(store), None) => store.create_agent(input),
                        (None, _) => Err(Error::Validation("app_db_unavailable")),
                    };
                    match result {
                        Ok(agent) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.agents_ui.view = View::Detail(agent.id);
                            app.agents_ui.inputs = None;
                            app.global_config_changed();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    // Dynamic role combobox from user-configured roles.
    let role_text = if current_role.trim().is_empty() {
        locale.text("agents.role_choose").to_owned()
    } else {
        current_role.clone()
    };
    let app_h1 = cx.entity().clone();
    let roles_menu = configured_roles.clone();
    let cur_role_for_menu = current_role.clone();
    let role_select = h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("agent-role-select")
                .debug_selector(|| "agent-role-select".into())
                .secondary()
                .small()
                .label(role_text)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    if roles_menu.is_empty() {
                        return menu.label(locale.text("roles.empty_title").to_owned());
                    }
                    for role in &roles_menu {
                        let h = app_h1.clone();
                        let rname = role.name.clone();
                        let checked = cur_role_for_menu.eq_ignore_ascii_case(&role.name);
                        menu = menu.item(
                            PopupMenuItem::new(role.name.clone())
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        app.agents_ui.form.role = rname.clone();
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
        .child(
            Button::new("agent-manage-roles")
                .ghost()
                .xsmall()
                .icon(theme::icon::ROLES)
                .label(locale.text("agents.roles_manage").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_agents_hub(AgentsHubTab::Roles, cx);
                })),
        );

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
                configured_roles
                    .is_empty()
                    .then(|| locale.text("agents.roles_empty_hint").to_owned().into()),
                role_select,
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.description").to_owned(),
                None,
                Textarea::new(&inputs.description).h(px(64.0)),
                cx,
            )),
        cx,
    );

    // Provider combobox + strict available-model combobox + fallback model checkboxes.
    let prov_label = if current_provider.is_empty() {
        locale.text("common.none").to_owned()
    } else {
        provider_name(&providers, &current_provider)
    };
    let app_h2 = cx.entity().clone();
    let prov_list = providers.clone();
    let cur_prov = current_provider.clone();
    let prov_select = Button::new("agent-provider-select")
        .debug_selector(|| "agent-provider-select".into())
        .secondary()
        .small()
        .label(prov_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for p in &prov_list {
                let h = app_h2.clone();
                let pid = p.id.clone();
                menu = menu.item(
                    PopupMenuItem::new(p.name.clone())
                        .checked(cur_prov == p.id)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                let form = &mut app.agents_ui.form;
                                if let Some(next_model) =
                                    model_after_provider_change(&form.provider, &pid)
                                {
                                    form.model = next_model;
                                    form.fallbacks.clear();
                                }
                                form.provider = pid.clone();
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });

    let available_models = providers::models_for(&current_provider);
    let model_label = if current_model.trim().is_empty() {
        locale.text("agents.model_choose").to_owned()
    } else {
        current_model.clone()
    };
    let app_h_model = cx.entity().clone();
    let model_names: Vec<String> = available_models.iter().map(|m| m.name.to_owned()).collect();
    let cur_model_menu = current_model.clone();
    let model_select = Button::new("agent-model-select")
        .debug_selector(|| "agent-model-select".into())
        .secondary()
        .small()
        .label(model_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            if model_names.is_empty() {
                return menu.label(locale.text("providers.models_none").to_owned());
            }
            for name in &model_names {
                let h = app_h_model.clone();
                let chosen = name.clone();
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(cur_model_menu == *name)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.agents_ui.form.model = chosen.clone();
                                app.agents_ui.form.fallbacks.retain(|fb| fb != &chosen);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });

    let fallback_candidates: Vec<String> = available_models
        .iter()
        .map(|m| m.name.to_owned())
        .filter(|name| name != &current_model)
        .collect();
    let fallbacks_control: AnyElement = if fallback_candidates.is_empty() {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("agents.fallbacks_none").to_owned())
            .into_any_element()
    } else {
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(10.0))
            .children(
                fallback_candidates
                    .into_iter()
                    .enumerate()
                    .map(|(fi, name)| {
                        let checked = current_fallbacks.contains(&name);
                        let fb_name = name.clone();
                        widgets::checkbox(
                            ("agent-fallback", fi),
                            name,
                            checked,
                            cx.listener(move |app, next: &bool, _, cx| {
                                let list = &mut app.agents_ui.form.fallbacks;
                                list.retain(|entry| entry != &fb_name);
                                if *next {
                                    list.push(fb_name.clone());
                                }
                                cx.notify();
                            }),
                        )
                    }),
            )
            .into_any_element()
    };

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
                model_select,
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.fallbacks").to_owned(),
                None,
                fallbacks_control,
                cx,
            )),
        cx,
    );

    // Permissions section.
    macro_rules! perm_switch {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            widgets::toggle_switch(
                $id,
                locale.text($key).to_owned(),
                $val,
                false,
                cx.listener(move |app, next: &bool, _, cx| {
                    ($set)(&mut app.agents_ui.form.permissions, *next);
                    cx.notify();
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

    macro_rules! git_mode {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            let h = cx.entity().clone();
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
                        let h = h.clone();
                        menu = menu.item(
                            PopupMenuItem::new(locale.text(mode(on)).to_owned())
                                .checked($val == on)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        ($set)(&mut app.agents_ui.form.permissions, on);
                                        cx.notify();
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

    macro_rules! perm_check {
        ($id:expr, $key:expr, $hint:expr, $val:expr, $set:expr) => {{
            v_flex()
                .w_full()
                .gap(px(4.0))
                .child(widgets::checkbox(
                    $id,
                    locale.text($key).to_owned(),
                    $val,
                    cx.listener(move |app, next: &bool, _, cx| {
                        ($set)(&mut app.agents_ui.form.permissions, *next);
                        cx.notify();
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

    let tools_note = v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(locale.text("agents.tools").to_owned()),
        )
        .child(
            div()
                .max_w(px(theme::TEXT_WIDTH))
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("agents.tools_project_hint").to_owned()),
        );

    let app_h4 = cx.entity().clone();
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
                let label = locale.text(&format!("network.{}", mode.key())).to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_net == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.agents_ui.form.permissions.network = mode;
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });

    let app_h5 = cx.entity().clone();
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
                let label = locale
                    .text(&format!("agents.secrets.{}", mode.key()))
                    .to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_sec == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.agents_ui.form.permissions.secrets = mode;
                            cx.notify();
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
            .child(tools_note)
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
    let draft_input = app.agents_ui.form.to_input();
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
                                    app.agents_ui.form.set_inherited_skill(&sid, *checked);
                                    cx.notify();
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
                                    app.agents_ui.form.set_assigned_skill(&sid, *checked);
                                    cx.notify();
                                }),
                            )
                        })),
                )
            }),
        cx,
    );

    let reusable_instructions_section = render_instruction_assignments(app, cx);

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
