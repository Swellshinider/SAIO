//! App-wide reusable instructions, managed independently of agent skills.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{error_text, markdown, widgets};
use crate::app::SaioApp;
use crate::error::Error;
use crate::model::{AgentInstruction, AgentInstructionInput, SkillActivation};
use crate::skills;
use crate::theme::{self, Tone};

mod form;
#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
enum View {
    #[default]
    List,
    Detail(String),
    Form(Option<String>),
}

#[derive(Default)]
pub struct State {
    view: View,
    search: String,
    filter: usize,
    search_input: Option<(Entity<InputState>, Subscription)>,
    form: form::Form,
    inputs: Option<form::Inputs>,
    confirm_delete: bool,
}

impl State {
    pub fn open_list(&mut self) {
        self.view = View::List;
        self.confirm_delete = false;
    }

    pub fn open_new(&mut self) {
        self.form = form::Form::default();
        self.inputs = None;
        self.view = View::Form(None);
    }

    pub fn open_detail(&mut self, id: String) {
        self.view = View::Detail(id);
        self.confirm_delete = false;
    }

    pub fn open_edit(&mut self, instruction: &AgentInstruction) {
        self.form = form::Form::from_instruction(instruction);
        self.inputs = None;
        self.view = View::Form(Some(instruction.id.clone()));
    }

    pub fn invalidate_inputs(&mut self) {
        self.search_input = None;
    }
}

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    match app.instructions_ui.view.clone() {
        View::List => render_list(app, window, cx),
        View::Detail(id) => render_detail(app, &id, cx),
        View::Form(id) => form::render(app, id, window, cx),
    }
}

pub(crate) fn resolved_card(
    resolved: &skills::ResolvedSkills,
    locale: crate::i18n::Locale,
    cx: &App,
) -> Div {
    let s = theme::surfaces(cx);
    let mut body = v_flex().w_full().gap(px(8.0)).child(theme::mono_chip(
        format!("{} tok", skills::format_tokens(resolved.total_tokens)),
        cx,
    ));
    if resolved.items.is_empty() {
        body = body.child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.text("instructions.none_active").to_owned()),
        );
    }
    for item in &resolved.items {
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(3.0))
                .child(div().text_sm().text_color(s.text).child(item.name.clone()))
                .child(div().text_xs().text_color(s.secondary).child(format!(
                    "{} · {} tok",
                    locale.text(&format!("skills.source.{}", item.source.key())),
                    skills::format_tokens(item.estimated_tokens)
                ))),
        );
    }
    if resolved.omitted_count > 0 {
        body = body.child(theme::notice(
            Tone::Warning,
            locale.format(
                "instructions.omitted",
                &[("count", &resolved.omitted_count.to_string())],
            ),
            cx,
        ));
    }
    theme::section(locale.text("instructions.title").to_owned(), None, body, cx)
}

fn render_list(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    if app.instructions_ui.search_input.is_none() {
        let initial = app.instructions_ui.search.clone();
        let placeholder = app.locale.text("instructions.search").to_owned();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial)
                .placeholder(placeholder)
        });
        let sub = cx.subscribe_in(&input, window, |app, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                app.instructions_ui.search = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        app.instructions_ui.search_input = Some((input, sub));
    }
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let filter = app.instructions_ui.filter;
    let query = app.instructions_ui.search.to_lowercase();
    let actions = Button::new("instructions-new")
        .primary()
        .small()
        .label(locale.text("instructions.new").to_owned())
        .on_click(cx.listener(|app, _, _, cx| {
            app.instructions_ui.open_new();
            cx.notify();
        }));
    let filter_labels = [
        "all", "enabled", "global", "by_role", "assigned", "disabled",
    ];
    let toolbar = h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            div()
                .w(px(260.0))
                .child(Input::new(&app.instructions_ui.search_input.as_ref().unwrap().0).small()),
        )
        .children(filter_labels.into_iter().enumerate().map(|(idx, key)| {
            Button::new(("instructions-filter", idx))
                .small()
                .label(
                    locale
                        .text(&format!("instructions.filter.{key}"))
                        .to_owned(),
                )
                .when(filter == idx, |b| b.primary())
                .when(filter != idx, |b| b.secondary())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.instructions_ui.filter = idx;
                    cx.notify();
                }))
        }));
    let body = match app.instructions() {
        Err(err) => theme::notice(Tone::Danger, error_text(locale, &err), cx).into_any_element(),
        Ok(mut list) => {
            list.retain(|item| {
                let matches_filter = match filter {
                    1 => item.enabled,
                    2 => matches!(item.activation, SkillActivation::Global),
                    3 => matches!(item.activation, SkillActivation::ByRole { .. }),
                    4 => matches!(item.activation, SkillActivation::Assigned),
                    5 => !item.enabled,
                    _ => true,
                };
                matches_filter
                    && (item.name.to_lowercase().contains(&query)
                        || item.description.to_lowercase().contains(&query))
            });
            list.sort_by(|a, b| {
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.id.cmp(&b.id))
            });
            let mut rows = v_flex().w_full().gap(px(10.0));
            if list.is_empty() {
                rows = rows.child(theme::notice(
                    Tone::Neutral,
                    locale.text("instructions.empty").to_owned(),
                    cx,
                ));
            }
            for item in list {
                let stats = skills::skill_token_stats(&item.name, &item.description, &item.content);
                let id = item.id.clone();
                rows = rows.child(
                    h_flex()
                        .id(SharedString::from(format!("instruction-{}", item.id)))
                        .w_full()
                        .p(px(14.0))
                        .gap(px(12.0))
                        .items_center()
                        .rounded(px(theme::CARD_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .cursor_pointer()
                        .when(!item.enabled, |el| el.opacity(0.65))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.instructions_ui.open_detail(id.clone());
                            cx.notify();
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.0))
                                .child(div().text_sm().text_color(s.text).child(item.name))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(s.secondary)
                                        .child(item.description),
                                ),
                        )
                        .child(theme::chip(
                            locale
                                .text(&format!(
                                    "instructions.activation.{}",
                                    item.activation.key()
                                ))
                                .to_owned(),
                            cx,
                        ))
                        .child(theme::mono_chip(
                            format!("{} tok", skills::format_tokens(stats.total_tokens)),
                            cx,
                        )),
                );
            }
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(toolbar)
                .child(rows)
                .into_any_element()
        }
    };
    theme::page(
        locale.text("instructions.title").to_owned(),
        Some(locale.text("instructions.subtitle").to_owned().into()),
        Some(actions.into_any_element()),
        body,
        cx,
    )
    .into_any_element()
}

fn render_detail(app: &mut SaioApp, id: &str, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let item = match app
        .app_store
        .as_ref()
        .ok_or(Error::Validation("app_db_unavailable"))
        .and_then(|store| store.instruction(id))
    {
        Ok(item) => item,
        Err(err) => {
            return theme::page(
                locale.text("instructions.title").to_owned(),
                None,
                None,
                theme::notice(Tone::Danger, error_text(locale, &err), cx),
                cx,
            )
            .into_any_element();
        }
    };
    let edit_item = item.clone();
    let duplicate = item.clone();
    let toggle_id = item.id.clone();
    let enabled = item.enabled;
    let actions = h_flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            Button::new("instruction-back")
                .secondary()
                .small()
                .label(locale.text("common.back").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.instructions_ui.open_list();
                    cx.notify();
                })),
        )
        .child(
            Button::new("instruction-duplicate")
                .secondary()
                .small()
                .label(locale.text("instructions.duplicate").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.instructions_ui.form = form::Form::from_instruction(&duplicate);
                    app.instructions_ui.form.name = app
                        .locale
                        .format("instructions.duplicate_name", &[("name", &duplicate.name)]);
                    app.instructions_ui.inputs = None;
                    app.instructions_ui.view = View::Form(None);
                    cx.notify();
                })),
        )
        .child(
            Button::new("instruction-toggle")
                .secondary()
                .small()
                .label(
                    locale
                        .text(if enabled {
                            "common.disable"
                        } else {
                            "common.enable"
                        })
                        .to_owned(),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let result = app
                        .app_store
                        .as_ref()
                        .ok_or(Error::Validation("app_db_unavailable"))
                        .and_then(|store| store.set_instruction_enabled(&toggle_id, !enabled));
                    if let Err(err) = result {
                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    }
                    app.bump_search_revision();
                    cx.notify();
                })),
        )
        .child(
            Button::new("instruction-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.instructions_ui.open_edit(&edit_item);
                    cx.notify();
                })),
        );
    let stats = skills::skill_token_stats(&item.name, &item.description, &item.content);
    let roles = match &item.activation {
        SkillActivation::ByRole { roles } => roles.join(", "),
        activation => locale
            .text(&format!("instructions.activation.{}", activation.key()))
            .to_owned(),
    };
    let delete_id = item.id.clone();
    let mut body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .gap(px(10.0))
                .child(theme::chip(roles, cx))
                .child(theme::mono_chip(
                    format!("{} tok", skills::format_tokens(stats.total_tokens)),
                    cx,
                )),
        )
        .child(theme::section(
            locale.text("instructions.content").to_owned(),
            None,
            markdown::render("instruction-detail", &item.content, false, locale, cx),
            cx,
        ));
    body = if app.instructions_ui.confirm_delete {
        body.child(theme::notice(
            Tone::Warning,
            locale.text("instructions.delete_confirm").to_owned(),
            cx,
        ))
        .child(
            h_flex()
                .gap(px(8.0))
                .child(
                    Button::new("instruction-delete-cancel")
                        .secondary()
                        .small()
                        .label(locale.text("common.cancel").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.instructions_ui.confirm_delete = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("instruction-delete-confirm")
                        .danger()
                        .small()
                        .label(locale.text("common.delete").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let result = app
                                .app_store
                                .as_ref()
                                .ok_or(Error::Validation("app_db_unavailable"))
                                .and_then(|store| store.delete_instruction(&delete_id));
                            match result {
                                Ok(()) => {
                                    app.instructions_ui.open_list();
                                    app.bump_search_revision();
                                }
                                Err(err) => {
                                    app.toasts.push(error_text(app.locale, &err), Tone::Danger)
                                }
                            }
                            cx.notify();
                        })),
                ),
        )
    } else {
        body.child(
            Button::new("instruction-delete")
                .danger()
                .small()
                .label(locale.text("common.delete").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.instructions_ui.confirm_delete = true;
                    cx.notify();
                })),
        )
    };
    theme::page(
        item.name,
        Some(item.description.into()),
        Some(actions.into_any_element()),
        body,
        cx,
    )
    .into_any_element()
}
