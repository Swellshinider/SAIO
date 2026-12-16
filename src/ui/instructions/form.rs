use super::*;
use crate::theme::px;

pub(super) struct Form {
    pub name: String,
    description: String,
    content: String,
    roles: String,
    priority: String,
    activation: usize,
    pub(super) preview: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            content: String::new(),
            roles: String::new(),
            priority: "0".into(),
            activation: 2,
            preview: false,
        }
    }
}

impl Form {
    pub fn from_instruction(item: &AgentInstruction) -> Self {
        let (activation, roles) = match &item.activation {
            SkillActivation::Global => (0, String::new()),
            SkillActivation::ByRole { roles } => (1, roles.join(", ")),
            SkillActivation::Assigned => (2, String::new()),
        };
        Self {
            name: item.name.clone(),
            description: item.description.clone(),
            content: item.content.clone(),
            roles,
            priority: item.priority.to_string(),
            activation,
            preview: false,
        }
    }

    fn to_input(&self) -> Result<AgentInstructionInput, Error> {
        Ok(AgentInstructionInput {
            name: self.name.clone(),
            description: self.description.clone(),
            content: self.content.clone(),
            priority: self
                .priority
                .trim()
                .parse()
                .map_err(|_| Error::Validation("instruction_priority_invalid"))?,
            activation: match self.activation {
                0 => SkillActivation::Global,
                1 => SkillActivation::ByRole {
                    roles: self
                        .roles
                        .split(',')
                        .map(|r| r.trim().to_owned())
                        .filter(|r| !r.is_empty())
                        .collect(),
                },
                _ => SkillActivation::Assigned,
            },
        })
    }
}

pub(super) struct Inputs {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    content: Entity<TextareaState>,
    roles: Entity<InputState>,
    priority: Entity<InputState>,
    _subs: Vec<Subscription>,
}

fn ensure_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.instructions_ui.inputs.is_some() {
        return;
    }
    let f = &app.instructions_ui.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let content = cx.new(|cx| TextareaState::new(window, cx).default_value(f.content.clone()));
    let roles = cx.new(|cx| InputState::new(window, cx).default_value(f.roles.clone()));
    let priority = cx.new(|cx| InputState::new(window, cx).default_value(f.priority.clone()));
    let mut subs = Vec::new();
    macro_rules! bind {
        ($input:ident, $field:ident) => {
            subs.push(
                cx.subscribe_in(&$input, window, |app, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        app.instructions_ui.form.$field = input.read(cx).value().to_string();
                        cx.notify();
                    }
                }),
            );
        };
    }
    bind!(name, name);
    bind!(description, description);
    bind!(content, content);
    bind!(roles, roles);
    bind!(priority, priority);
    app.instructions_ui.inputs = Some(Inputs {
        name,
        description,
        content,
        roles,
        priority,
        _subs: subs,
    });
}

pub(super) fn render(
    app: &mut SaioApp,
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_inputs(app, window, cx);
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let save_id = edit.clone();
    let actions = h_flex()
        .gap(px(8.0))
        .child(
            Button::new("instruction-form-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    match &edit {
                        Some(id) => app.instructions_ui.open_detail(id.clone()),
                        None => app.instructions_ui.open_list(),
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("instruction-form-save")
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let result = app.instructions_ui.form.to_input().and_then(|input| {
                        let store = app
                            .app_store
                            .as_ref()
                            .ok_or(Error::Validation("app_db_unavailable"))?;
                        match &save_id {
                            Some(id) => store.update_instruction(id, input),
                            None => store.create_instruction(input),
                        }
                    });
                    match result {
                        Ok(item) => {
                            app.instructions_ui.open_detail(item.id);
                            app.instructions_ui.inputs = None;
                            app.bump_search_revision();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        );
    let configured_roles: Vec<String> = app
        .roles()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.name)
        .collect();
    let f = &app.instructions_ui.form;
    let current_roles: Vec<String> = f
        .roles
        .split(',')
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty())
        .collect();
    let inputs = app.instructions_ui.inputs.as_ref().unwrap();
    let roles_input_for_cb = inputs.roles.clone();
    let activation = f.activation;
    let stats = skills::skill_token_stats(&f.name, &f.description, &f.content);
    let mut body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(widgets::field(
            locale.text("instructions.name").to_owned(),
            None,
            Input::new(&inputs.name).small(),
            cx,
        ))
        .child(widgets::field(
            locale.text("instructions.description").to_owned(),
            None,
            Textarea::new(&inputs.description).h(px(72.0)),
            cx,
        ))
        .child(widgets::field(
            locale.text("instructions.priority").to_owned(),
            Some(locale.text("instructions.priority_hint").to_owned().into()),
            div()
                .w(px(130.0))
                .child(Input::new(&inputs.priority).small()),
            cx,
        ))
        .child(theme::section(
            locale.text("instructions.activation").to_owned(),
            None,
            h_flex().gap(px(8.0)).children(
                ["global", "by_role", "assigned"]
                    .into_iter()
                    .enumerate()
                    .map(|(idx, key)| {
                        Button::new(("instruction-activation", idx))
                            .small()
                            .label(
                                locale
                                    .text(&format!("instructions.activation.{key}"))
                                    .to_owned(),
                            )
                            .when(activation == idx, |b| b.primary())
                            .when(activation != idx, |b| b.secondary())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.instructions_ui.form.activation = idx;
                                cx.notify();
                            }))
                    }),
            ),
            cx,
        ))
        .when(activation == 1, |col| {
            col.when(!configured_roles.is_empty(), |col| {
                col.child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .children(configured_roles.into_iter().enumerate().map(|(i, role)| {
                            let checked =
                                current_roles.iter().any(|r| r.eq_ignore_ascii_case(&role));
                            let role_owned = role.clone();
                            let roles_inp = roles_input_for_cb.clone();
                            widgets::checkbox(
                                ("instruction-role-cb", i),
                                role,
                                checked,
                                cx.listener(move |app, next: &bool, window, cx| {
                                    let mut list: Vec<String> = app
                                        .instructions_ui
                                        .form
                                        .roles
                                        .split(',')
                                        .map(|r| r.trim().to_owned())
                                        .filter(|r| !r.is_empty())
                                        .collect();
                                    list.retain(|r| !r.eq_ignore_ascii_case(&role_owned));
                                    if *next {
                                        list.push(role_owned.clone());
                                    }
                                    let joined = list.join(", ");
                                    app.instructions_ui.form.roles = joined.clone();
                                    roles_inp.update(cx, |st, cx| st.set_value(joined, window, cx));
                                    cx.notify();
                                }),
                            )
                        })),
                )
            })
            .child(widgets::field(
                locale.text("instructions.roles").to_owned(),
                Some(locale.text("instructions.roles_hint").to_owned().into()),
                Input::new(&inputs.roles).small(),
                cx,
            ))
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("instruction-write")
                        .secondary()
                        .small()
                        .label(locale.text("instructions.write").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.instructions_ui.form.preview = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("instruction-preview")
                        .secondary()
                        .small()
                        .label(locale.text("instructions.preview").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.instructions_ui.form.preview = true;
                            cx.notify();
                        })),
                )
                .child(theme::mono_chip(
                    format!(
                        "{} tok · {} / 16000",
                        skills::format_tokens(stats.total_tokens),
                        stats.chars
                    ),
                    cx,
                )),
        )
        .child(if f.preview {
            div()
                .w_full()
                .min_h(px(260.0))
                .p(px(12.0))
                .bg(s.surface)
                .child(markdown::render(
                    "instruction-preview-content",
                    &f.content,
                    false,
                    locale,
                    cx,
                ))
                .into_any_element()
        } else {
            Textarea::new(&inputs.content)
                .h(px(300.0))
                .into_any_element()
        })
        .child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.text("instructions.tokens_note").to_owned()),
        );
    if stats.chars > 16_000 {
        body = body.child(theme::notice(
            Tone::Danger,
            locale.text("error.instruction_content_too_long").to_owned(),
            cx,
        ));
    }
    theme::page(
        locale.text("instructions.title").to_owned(),
        None,
        Some(actions.into_any_element()),
        body,
        cx,
    )
    .into_any_element()
}
