//! Global Roles library: user-configured agent roles with first-install defaults.

use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{error_text, widgets};
use crate::app::SaioApp;
use crate::error::Error;
use crate::model::{AgentRole, RoleInput, SkillActivation};
use crate::theme::{self, Tone};

#[derive(Default)]
enum View {
    #[default]
    List,
    Form(Option<String>),
}

#[derive(Default)]
struct Form {
    name: String,
    description: String,
}

impl Form {
    fn from_role(role: &AgentRole) -> Self {
        Self {
            name: role.name.to_lowercase(),
            description: role.description.clone(),
        }
    }

    fn to_input(&self) -> RoleInput {
        RoleInput {
            name: self.name.clone(),
            description: self.description.clone(),
        }
    }
}

struct FormInputs {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    view: View,
    form: Form,
    inputs: Option<FormInputs>,
    pub(crate) confirm_delete: Option<(String, String)>,
}

impl State {
    pub fn open_new(&mut self) {
        self.form = Form::default();
        self.view = View::Form(None);
        self.inputs = None;
    }

    pub fn open_edit(&mut self, role: &AgentRole) {
        self.form = Form::from_role(role);
        self.view = View::Form(Some(role.id.clone()));
        self.inputs = None;
    }

    pub fn open_list(&mut self) {
        self.view = View::List;
        self.inputs = None;
    }

    pub fn dismiss_confirm(&mut self) {
        self.confirm_delete = None;
    }
}

pub(crate) fn render_confirm(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> Option<AnyElement> {
    let (id, name) = app.roles_ui.confirm_delete.clone()?;
    let locale = app.locale;
    let usage_count = role_usage_count(app, &name);
    let extra = (usage_count > 0).then(|| {
        theme::notice(
            Tone::Warning,
            locale.format(
                "roles.delete_in_use",
                &[("count", &usage_count.to_string())],
            ),
            cx,
        )
        .into_any_element()
    });
    Some(confirm::dialog(
        Confirm {
            id: "role-delete-confirm",
            title: locale.text("roles.delete_title").to_owned(),
            prompt: locale.text("roles.delete_prompt").to_owned(),
            subject: Some(name),
            extra,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("common.delete").to_owned(),
            blocked: false,
        },
        |app| app.roles_ui.confirm_delete = None,
        move |app, _| {
            let res = match &app.app_store {
                Some(store) => store.delete_role(&id),
                None => Err(Error::Validation("app_db_unavailable")),
            };
            match res {
                Ok(()) => {
                    app.toasts
                        .push(app.locale.text("roles.deleted"), Tone::Success);
                    app.global_config_changed();
                }
                Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
            }
        },
        cx,
    ))
}

fn role_usage_count(app: &SaioApp, role_name: &str) -> usize {
    let agents = app.agents().unwrap_or_default();
    let skills = app.skills().unwrap_or_default();
    let instructions = app.instructions().unwrap_or_default();
    role_usage_count_in(&agents, &skills, &instructions, role_name)
}

fn role_usage_count_in(
    agents: &[crate::model::AgentProfile],
    skills: &[crate::model::Skill],
    instructions: &[crate::model::AgentInstruction],
    role_name: &str,
) -> usize {
    let agent_hits = agents
        .iter()
        .filter(|a| a.role.eq_ignore_ascii_case(role_name))
        .count();
    let skill_hits = skills
        .iter()
        .filter(|sk| {
            matches!(&sk.activation, SkillActivation::ByRole { roles } if roles.iter().any(|r| r.eq_ignore_ascii_case(role_name)))
        })
        .count();
    let instruction_hits = instructions
        .iter()
        .filter(|ins| {
            matches!(&ins.activation, SkillActivation::ByRole { roles } if roles.iter().any(|r| r.eq_ignore_ascii_case(role_name)))
        })
        .count();
    agent_hits + skill_hits + instruction_hits
}

fn ensure_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.roles_ui.inputs.is_some() {
        return;
    }
    let f = &app.roles_ui.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let mut subs = Vec::new();
    subs.push(
        cx.subscribe_in(&name, window, |app, inp, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = inp.read(cx).value();
                let lowercase = value.to_lowercase();
                if lowercase != value.as_ref() {
                    // A single-line input places its caret at the end after set_value.
                    inp.update(cx, |input, cx| {
                        input.set_value(lowercase.clone(), window, cx)
                    });
                }
                app.roles_ui.form.name = lowercase;
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe_in(&description, window, |app, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                app.roles_ui.form.description = inp.read(cx).value().to_string();
                cx.notify();
            }
        }),
    );
    app.roles_ui.inputs = Some(FormInputs {
        name,
        description,
        _subs: subs,
    });
}

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    match app.roles_ui.view {
        View::List => render_list(app, cx),
        View::Form(ref edit) => render_form(app, edit.clone(), window, cx),
    }
}

fn render_list(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let action = Button::new("role-new-btn")
        .debug_selector(|| "role-new-btn".into())
        .primary()
        .small()
        .icon(theme::icon::PLUS)
        .label(locale.text("roles.new").to_owned())
        .on_click(cx.listener(|app, _, _, cx| {
            app.roles_ui.open_new();
            cx.notify();
        }))
        .into_any_element();

    let body: AnyElement = match app.roles() {
        Err(err) => theme::notice(Tone::Danger, error_text(locale, &err), cx).into_any_element(),
        Ok(list) if list.is_empty() => theme::empty_state(
            theme::icon::ROLES,
            locale.text("roles.empty_title").to_owned(),
            locale.text("roles.empty_body").to_owned(),
            Some(
                Button::new("role-empty-new")
                    .primary()
                    .icon(theme::icon::PLUS)
                    .label(locale.text("roles.new").to_owned())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.roles_ui.open_new();
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            cx,
        )
        .into_any_element(),
        Ok(list) => {
            let agents = app.agents().unwrap_or_default();
            let skills = app.skills().unwrap_or_default();
            let instructions = app.instructions().unwrap_or_default();
            let mut stack = v_flex().w_full().gap(px(10.0));
            for (idx, role) in list.into_iter().enumerate() {
                let usage = role_usage_count_in(&agents, &skills, &instructions, &role.name);
                let role_edit = role.clone();
                let del_id = role.id.clone();
                let del_name = role.name.clone();
                stack = stack.child(
                    theme::card(cx)
                        .id(("role-card", idx))
                        .w_full()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(15.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .truncate()
                                                .child(role.name.clone()),
                                        )
                                        .when(usage > 0, |row| {
                                            row.child(theme::chip(
                                                locale.format(
                                                    "roles.usage_count",
                                                    &[("count", &usage.to_string())],
                                                ),
                                                cx,
                                            ))
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            Button::new(("role-edit", idx))
                                                .secondary()
                                                .xsmall()
                                                .label(locale.text("common.edit").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.roles_ui.open_edit(&role_edit);
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(("role-delete", idx))
                                                .ghost()
                                                .xsmall()
                                                .icon(theme::icon::TRASH)
                                                .tooltip(locale.text("common.delete").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.roles_ui.confirm_delete =
                                                        Some((del_id.clone(), del_name.clone()));
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .when(!role.description.is_empty(), |card| {
                            card.child(
                                div()
                                    .max_w(px(theme::TEXT_WIDTH))
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(role.description),
                            )
                        }),
                );
            }
            stack.into_any_element()
        }
    };

    theme::page(
        locale.text("roles.title").to_owned(),
        Some(locale.text("roles.subtitle").to_owned().into()),
        Some(action),
        body,
        cx,
    )
    .into_any_element()
}

fn render_form(
    app: &mut SaioApp,
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_inputs(app, window, cx);
    let locale = app.locale;
    let Some(inputs) = &app.roles_ui.inputs else {
        return div().into_any_element();
    };
    let save_id = edit.clone();
    let title = locale
        .text(if edit.is_some() {
            "roles.edit_title"
        } else {
            "roles.new"
        })
        .to_owned();
    let subtitle = edit
        .is_some()
        .then(|| locale.text("roles.rename_note").to_owned().into());

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("role-form-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.roles_ui.open_list();
                    cx.notify();
                })),
        )
        .child(
            Button::new("role-form-save")
                .debug_selector(|| "role-form-save".into())
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let input = app.roles_ui.form.to_input();
                    let res = match (&app.app_store, &save_id) {
                        (Some(store), Some(id)) => store.update_role(id, input),
                        (Some(store), None) => store.create_role(input),
                        (None, _) => Err(Error::Validation("app_db_unavailable")),
                    };
                    match res {
                        Ok(_) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.roles_ui.open_list();
                            app.global_config_changed();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    let body = theme::section(
        locale.text("roles.details").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(widgets::field(
                locale.text("roles.name").to_owned(),
                Some(locale.text("roles.name_hint").to_owned().into()),
                Input::new(&inputs.name).small(),
                cx,
            ))
            .child(widgets::field(
                locale.text("roles.description").to_owned(),
                None,
                Textarea::new(&inputs.description).h(px(90.0)),
                cx,
            )),
        cx,
    );

    theme::page(title, subtitle, Some(actions), body, cx).into_any_element()
}
