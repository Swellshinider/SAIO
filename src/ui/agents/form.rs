//! The create, edit and duplicate form for app-wide agent profiles.

use std::convert::identity;

use super::*;
use crate::theme::px;

mod assignments;
mod permissions;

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

fn ensure_form_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.agents_ui.inputs.is_some() {
        return;
    }
    let f = &app.agents_ui.form;

    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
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
    bind_str!(instructions, instructions);
    bind_str!(paths, paths);
    bind_str!(writable_roots, writable_roots);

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
        instructions,
        paths,
        max_turns,
        max_runtime,
        max_tool_calls,
        max_instances,
        max_questions,
        writable_roots,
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

    let wide = theme::viewport_width(window, cx) >= SPLIT_WIDTH;
    let permissions_section =
        permissions::render_permissions(locale, &f.permissions, inputs, wide, cx);
    let custom_instructions = theme::section(
        locale.text("agents.custom_instructions"),
        None,
        Textarea::new(&inputs.instructions).h(px(220.0)),
        cx,
    );
    let (instruction_assignments, global_skills) = assignments::render_assignments(app, cx);

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(two_columns(wide, identity_section, model_section))
        .child(permissions_section)
        .child(custom_instructions)
        .child(instruction_assignments)
        .child(global_skills)
        .child(render_output_schema(locale, f, cx));

    theme::page(title, subtitle, Some(actions), body, cx).into_any_element()
}

fn render_output_schema(locale: Locale, form: &Form, cx: &mut Context<SaioApp>) -> Div {
    let current = form.schema.clone();
    let options: Vec<String> = form
        .output_schema_options()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let app = cx.entity().clone();
    let label = move |schema: &str| {
        if schema.is_empty() {
            locale.text("agents.schema_free_text").to_owned()
        } else {
            schema.to_owned()
        }
    };
    let select = Button::new("agent-schema-select")
        .debug_selector(|| "agent-schema-select".into())
        .secondary()
        .small()
        .label(label(&current))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for schema in &options {
                let app = app.clone();
                let selected = schema == &current;
                let name = label(schema);
                let schema = schema.clone();
                menu = menu.item(PopupMenuItem::new(name).checked(selected).on_click(
                    move |_, _, cx| {
                        app.update(cx, |app, cx| {
                            app.agents_ui.form.schema = schema.clone();
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
    let s = theme::surfaces(cx);
    theme::section(
        "",
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(locale.text("agents.output_schema").to_owned()),
                    )
                    .child(
                        Button::new("agent-schema-help")
                            .ghost()
                            .xsmall()
                            .label("(?)")
                            .tooltip(locale.text("agents.schema_help").to_owned()),
                    ),
            )
            .child(div().child(select)),
        cx,
    )
}
