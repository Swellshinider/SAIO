//! Agents → Agents: app-wide agent profiles. A list, a read-only detail
//! with the version history, and one form for create, edit and duplicate.

use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{error_text, widgets};
use crate::app::{AgentsHubTab, SaioApp};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{
    AgentInput, AgentLimits, AgentPermissions, AgentRole, Instructions, ModelPolicy, NetworkMode,
    Provider, ReasoningEffort, SecretsMode,
};
use crate::providers;
use crate::run::report;
use crate::theme::{self, Tone};

mod detail;
mod form;
mod list;
mod prompt_content;
#[cfg(test)]
mod tests;

use detail::render_detail;
use form::render_form;
use list::render_list;

const SPLIT_WIDTH: f32 = 980.0;
const SCHEMA_HELP_WIDTH: f32 = 360.0;
const SCHEMA_PREVIEW_MAX_HEIGHT: f32 = 200.0;
const OUTPUT_SCHEMAS: [&str; 5] = [
    "",
    report::PLAN,
    report::WORKER,
    report::REVIEW,
    report::DECISION,
];

#[derive(Default)]
enum View {
    #[default]
    List,
    Detail(String),
    Form(Option<String>),
}

struct FormInputs {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    instructions: Entity<TextareaState>,
    paths: Entity<TextareaState>,
    max_turns: Entity<InputState>,
    max_runtime: Entity<InputState>,
    max_tool_calls: Entity<InputState>,
    max_instances: Entity<InputState>,
    max_questions: Entity<InputState>,
    writable_roots: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    view: View,
    form: Form,
    inputs: Option<FormInputs>,
    hovered_agent: Option<String>,
    pub(crate) confirm_delete: Option<(String, String)>,
}

impl State {
    pub fn open_new(&mut self, providers: &[Provider], roles: &[AgentRole]) {
        self.form = Form::from_input_in(&blank_input(providers, roles), providers);
        self.view = View::Form(None);
        self.inputs = None;
    }

    pub fn dismiss_confirm(&mut self) {
        self.confirm_delete = None;
    }
}

pub(crate) fn render_confirm(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> Option<AnyElement> {
    let (id, name) = app.agents_ui.confirm_delete.clone()?;
    let locale = app.locale;
    let usage_count = agent_workflow_usage_count(app, &id);
    let extra = (usage_count > 0).then(|| {
        theme::notice(
            Tone::Warning,
            locale.format(
                "agents.delete_in_use",
                &[("count", &usage_count.to_string())],
            ),
            cx,
        )
        .into_any_element()
    });
    Some(confirm::dialog(
        Confirm {
            id: "agent-delete",
            title: locale.text("agents.delete_title").to_owned(),
            prompt: locale.text("agents.delete_prompt").to_owned(),
            subject: Some(name),
            extra,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("common.delete").to_owned(),
            blocked: false,
        },
        |app| app.agents_ui.dismiss_confirm(),
        move |app, _| {
            let res = match &app.app_store {
                Some(store) => store.delete_agent(&id),
                None => Err(Error::Validation("app_db_unavailable")),
            };
            match res {
                Ok(()) => {
                    let viewing_deleted = matches!(
                        &app.agents_ui.view,
                        View::Detail(shown) | View::Form(Some(shown)) if shown == &id
                    );
                    if viewing_deleted {
                        app.agents_ui.view = View::List;
                        app.agents_ui.inputs = None;
                    }
                    if app.agents_ui.hovered_agent.as_deref() == Some(id.as_str()) {
                        app.agents_ui.hovered_agent = None;
                    }
                    app.toasts
                        .push(app.locale.text("agents.deleted"), Tone::Success);
                    app.global_config_changed();
                }
                Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
            }
        },
        cx,
    ))
}

fn agent_workflow_usage_count(app: &SaioApp, agent_id: &str) -> usize {
    let flows = app.flows().unwrap_or_default();
    flows
        .iter()
        .filter(|flow| {
            flow.nodes.iter().any(|n| {
                n.profile_id.as_deref() == Some(agent_id)
                    || n.config.conflict_profile_id.as_deref() == Some(agent_id)
            })
        })
        .count()
}

struct Form {
    name: String,
    description: String,
    role: String,
    provider: String,
    model: String,
    effort: ReasoningEffort,
    fallbacks: Vec<String>,
    instructions: String,
    permissions: AgentPermissions,
    paths: String,
    writable_roots: String,
    limits: AgentLimits,
    schema: String,
    stored_schema: Option<String>,
    skill_ids: Vec<String>,
    excluded_skill_ids: Vec<String>,
    instruction_ids: Vec<String>,
    excluded_instruction_ids: Vec<String>,
}

impl Default for Form {
    fn default() -> Self {
        Self::from_input(&blank_input(&[], &[]))
    }
}

impl Form {
    fn from_input(input: &AgentInput) -> Self {
        Self::from_input_in(input, &[])
    }

    fn from_input_in(input: &AgentInput, providers: &[Provider]) -> Self {
        let mut fallbacks = Vec::new();
        for fb in &input.model_policy.fallbacks {
            let trimmed = fb.trim();
            if providers::is_known_model_in(providers, &input.model_policy.provider, trimmed)
                && trimmed != input.model_policy.model.trim()
                && !fallbacks.iter().any(|existing| existing == trimmed)
            {
                fallbacks.push(trimmed.to_owned());
            }
        }
        let role = input.role.trim().to_lowercase();
        let instructions = input.instructions.editable_text(&role);
        Self {
            name: input.name.clone(),
            description: input.description.clone(),
            role,
            provider: input.model_policy.provider.clone(),
            model: input.model_policy.model.clone(),
            effort: input.model_policy.effort,
            fallbacks,
            instructions,
            permissions: input.permissions.clone(),
            paths: widgets::join(&input.permissions.filesystem.allowed_paths),
            writable_roots: widgets::join(&input.permissions.writable_roots),
            limits: input.limits.clone(),
            schema: input.output_schema.clone(),
            stored_schema: (!OUTPUT_SCHEMAS.contains(&input.output_schema.as_str()))
                .then(|| input.output_schema.clone()),
            skill_ids: input.skill_ids.clone(),
            excluded_skill_ids: input.excluded_skill_ids.clone(),
            instruction_ids: input.instruction_ids.clone(),
            excluded_instruction_ids: input.excluded_instruction_ids.clone(),
        }
    }

    fn role_name(&self) -> String {
        self.role.trim().to_owned()
    }

    fn output_schema_options(&self) -> Vec<&str> {
        OUTPUT_SCHEMAS
            .into_iter()
            .chain(self.stored_schema.as_deref())
            .collect()
    }

    fn to_input(&self) -> AgentInput {
        self.to_input_in(&[])
    }

    fn to_input_in(&self, providers: &[Provider]) -> AgentInput {
        let role = self.role_name();
        let mut permissions = self.permissions.clone();
        permissions.filesystem.allowed_paths = widgets::lines(&self.paths);
        permissions.writable_roots = widgets::lines(&self.writable_roots);
        let custom = self.instructions.trim();
        let mut fallbacks = Vec::new();
        for fb in &self.fallbacks {
            let trimmed = fb.trim();
            if providers::is_known_model_in(providers, &self.provider, trimmed)
                && trimmed != self.model.trim()
                && !fallbacks.iter().any(|existing| existing == trimmed)
            {
                fallbacks.push(trimmed.to_owned());
            }
        }
        AgentInput {
            name: self.name.clone(),
            description: self.description.clone(),
            model_policy: ModelPolicy {
                provider: self.provider.clone(),
                model: self.model.clone(),
                effort: self.effort,
                fallbacks,
            },
            instructions: Instructions {
                preset: role.clone(),
                custom: (!custom.is_empty()).then(|| custom.to_owned()),
            },
            role,
            permissions,
            limits: self.limits.clone(),
            output_schema: self.schema.clone(),
            skill_ids: self.skill_ids.clone(),
            excluded_skill_ids: self.excluded_skill_ids.clone(),
            instruction_ids: self.instruction_ids.clone(),
            excluded_instruction_ids: self.excluded_instruction_ids.clone(),
        }
    }

    fn set_inherited_skill(&mut self, skill_id: &str, keep_active: bool) {
        self.excluded_skill_ids.retain(|id| id != skill_id);
        if !keep_active {
            self.skill_ids.retain(|id| id != skill_id);
            self.excluded_skill_ids.push(skill_id.to_owned());
        }
    }

    fn set_assigned_skill(&mut self, skill_id: &str, assigned: bool) {
        self.skill_ids.retain(|id| id != skill_id);
        if assigned {
            self.excluded_skill_ids.retain(|id| id != skill_id);
            self.skill_ids.push(skill_id.to_owned());
        }
    }
}

fn blank_input(providers: &[Provider], roles: &[AgentRole]) -> AgentInput {
    let provider = providers
        .iter()
        .find(|p| p.enabled)
        .or_else(|| providers.first())
        .map_or_else(String::new, |p| p.id.clone());
    let model = providers::model_names(providers, &provider)
        .into_iter()
        .next()
        .unwrap_or_default();
    let role = roles.first().map(|r| r.name.clone()).unwrap_or_default();
    AgentInput {
        name: String::new(),
        description: String::new(),
        role,
        model_policy: ModelPolicy {
            provider,
            model,
            effort: ReasoningEffort::Default,
            fallbacks: Vec::new(),
        },
        instructions: Instructions {
            preset: String::new(),
            custom: None,
        },
        permissions: AgentPermissions::read_only(),
        limits: AgentLimits::default(),
        output_schema: String::new(),
        skill_ids: Vec::new(),
        excluded_skill_ids: Vec::new(),
        instruction_ids: Vec::new(),
        excluded_instruction_ids: Vec::new(),
    }
}

fn short_date(iso: &str) -> String {
    iso.replace('T', " ").chars().take(16).collect()
}

fn provider_name(providers: &[Provider], id: &str) -> String {
    providers
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.to_owned(), |p| p.name.clone())
}

fn effort_label(locale: Locale, effort: ReasoningEffort) -> String {
    locale
        .text(&format!("threads.effort.{}", effort.key()))
        .to_owned()
}

fn granted(flags: &[(bool, &str)], none: &str) -> String {
    let names: Vec<&str> = flags
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    if names.is_empty() {
        none.to_owned()
    } else {
        names.join(", ")
    }
}

fn role_label(locale: Locale, role: &str) -> String {
    let trimmed = role.trim();
    if trimmed.is_empty() {
        locale.text("common.none").to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn copy_name(locale: Locale, name: &str) -> String {
    locale.format("agents.copy_of", &[("name", name)])
}

fn or_none(locale: Locale, text: &str) -> String {
    if text.is_empty() {
        locale.text("common.none").to_owned()
    } else {
        text.to_owned()
    }
}

fn enabled_badge(locale: Locale, enabled: bool, cx: &App) -> Div {
    let (tone, key) = if enabled {
        (Tone::Success, "common.enabled")
    } else {
        (Tone::Neutral, "common.disabled")
    };
    theme::badge(tone, locale.text(key).to_owned(), cx)
}

fn two_columns(wide: bool, left: Div, right: Div) -> Div {
    if wide {
        h_flex()
            .w_full()
            .items_stretch()
            .gap(px(theme::SECTION_GAP))
            .child(left.flex_1().min_w_0())
            .child(right.flex_1().min_w_0())
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(left)
            .child(right)
    }
}

fn schema_label(locale: Locale, schema: &str) -> String {
    if schema.is_empty() {
        locale.text("agents.schema_free_text").to_owned()
    } else {
        schema.to_owned()
    }
}

fn schema_section(locale: Locale, schema: &str, body: impl IntoElement, cx: &App) -> Div {
    let help = locale.text("agents.schema_help").to_owned();
    let preview =
        report::schema(schema).and_then(|contract| serde_json::to_string_pretty(&contract).ok());
    let s = theme::surfaces(cx);
    theme::card(cx)
        .w_full()
        .gap(px(12.0))
        .debug_selector(|| "agent-output-schema".into())
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    theme::subheading(locale.text("agents.output_schema"), cx).text_size(px(15.0)),
                )
                .child(
                    Popover::new("agent-schema-help-popover")
                        .trigger(
                            Button::new("agent-schema-help")
                                .debug_selector(|| "agent-schema-help".into())
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::INFO)
                                .accessibility_label(help.clone()),
                        )
                        .content(move |_, _, _| {
                            div()
                                .max_w(px(SCHEMA_HELP_WIDTH))
                                .debug_selector(|| "agent-schema-help-text".into())
                                .child(help.clone())
                        }),
                ),
        )
        .child(
            div()
                .debug_selector(|| "agent-schema-value".into())
                .child(body),
        )
        .when_some(preview, |card, preview| {
            card.child(
                div()
                    .w_full()
                    .max_h(px(SCHEMA_PREVIEW_MAX_HEIGHT))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("agent-schema-preview-{schema}")))
                    .child(
                        div()
                            .debug_selector(|| "agent-schema-content".into())
                            .w_full()
                            .p(px(10.0))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(s.secondary)
                            .child(preview),
                    ),
            )
        })
}

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let view = match &app.agents_ui.view {
        View::List => return render_list(app, window, cx),
        View::Detail(id) => Some(id.clone()),
        View::Form(edit) => return render_form(app, edit.clone(), window, cx),
    };
    render_detail(app, &view.unwrap(), window, cx)
}
