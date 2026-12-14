//! Settings → Agents: the project's agent profiles. A list, a read-only detail
//! with the version history, and one form for create, edit and duplicate.

use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{error_text, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::i18n::Locale;
use crate::model::{
    AgentInput, AgentLimits, AgentPermissions, Instructions, ModelPolicy, NetworkMode, Provider,
    STANDARD_ROLES, SecretsMode, Tool,
};
use crate::providers;
use crate::theme::{self, Tone};

mod detail;
mod form;
mod list;
#[cfg(test)]
mod tests;

use detail::render_detail;
use form::render_form;
use list::render_list;

const SPLIT_WIDTH: f32 = 980.0;

#[derive(Default)]
enum View {
    #[default]
    List,
    Detail(String),
    Form(Option<String>),
}

struct FormInputs {
    name: Entity<InputState>,
    custom_role: Entity<InputState>,
    description: Entity<TextareaState>,
    model: Entity<InputState>,
    fallbacks: Entity<TextareaState>,
    preset: Entity<InputState>,
    instructions: Entity<TextareaState>,
    paths: Entity<TextareaState>,
    max_turns: Entity<InputState>,
    max_runtime: Entity<InputState>,
    max_tool_calls: Entity<InputState>,
    max_instances: Entity<InputState>,
    max_questions: Entity<InputState>,
    writable_roots: Entity<TextareaState>,
    schema: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    view: View,
    form: Form,
    inputs: Option<FormInputs>,
}

impl State {
    pub fn open_new(&mut self, providers: &[Provider]) {
        self.form = Form::from_input(&blank_input(providers));
        self.view = View::Form(None);
        self.inputs = None;
    }
}

struct Form {
    name: String,
    description: String,
    role: usize,
    custom_role: String,
    provider: String,
    model: String,
    fallbacks: String,
    preset: String,
    instructions: String,
    permissions: AgentPermissions,
    paths: String,
    writable_roots: String,
    limits: AgentLimits,
    schema: String,
    skill_ids: Vec<String>,
    excluded_skill_ids: Vec<String>,
    instruction_ids: Vec<String>,
    excluded_instruction_ids: Vec<String>,
}

impl Default for Form {
    fn default() -> Self {
        Self::from_input(&blank_input(&[]))
    }
}

impl Form {
    fn from_input(input: &AgentInput) -> Self {
        let standard = STANDARD_ROLES.iter().position(|r| *r == input.role);
        Self {
            name: input.name.clone(),
            description: input.description.clone(),
            role: standard.unwrap_or(STANDARD_ROLES.len()),
            custom_role: if standard.is_some() {
                String::new()
            } else {
                input.role.clone()
            },
            provider: input.model_policy.provider.clone(),
            model: input.model_policy.model.clone(),
            fallbacks: widgets::join(&input.model_policy.fallbacks),
            preset: input.instructions.preset.clone(),
            instructions: input.instructions.custom.clone().unwrap_or_default(),
            permissions: input.permissions.clone(),
            paths: widgets::join(&input.permissions.filesystem.allowed_paths),
            writable_roots: widgets::join(&input.permissions.writable_roots),
            limits: input.limits.clone(),
            schema: input.output_schema.clone(),
            skill_ids: input.skill_ids.clone(),
            excluded_skill_ids: input.excluded_skill_ids.clone(),
            instruction_ids: input.instruction_ids.clone(),
            excluded_instruction_ids: input.excluded_instruction_ids.clone(),
        }
    }

    fn role_name(&self) -> String {
        STANDARD_ROLES
            .get(self.role)
            .map_or_else(|| self.custom_role.trim().to_owned(), |r| (*r).to_owned())
    }

    fn to_input(&self) -> AgentInput {
        let role = self.role_name();
        let mut permissions = self.permissions.clone();
        permissions.filesystem.allowed_paths = widgets::lines(&self.paths);
        permissions.writable_roots = widgets::lines(&self.writable_roots);
        let preset = self.preset.trim();
        let custom = self.instructions.trim();
        AgentInput {
            name: self.name.clone(),
            description: self.description.clone(),
            model_policy: ModelPolicy {
                provider: self.provider.clone(),
                model: self.model.clone(),
                fallbacks: widgets::lines(&self.fallbacks),
            },
            instructions: Instructions {
                preset: if preset.is_empty() {
                    role.clone()
                } else {
                    preset.to_owned()
                },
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

fn blank_input(providers: &[Provider]) -> AgentInput {
    let provider = providers
        .iter()
        .find(|p| p.enabled)
        .or_else(|| providers.first())
        .map_or_else(String::new, |p| p.id.clone());
    let model = providers::models_for(&provider)
        .first()
        .map_or_else(String::new, |m| m.name.to_owned());
    AgentInput {
        name: String::new(),
        description: String::new(),
        role: STANDARD_ROLES[0].to_owned(),
        model_policy: ModelPolicy {
            provider,
            model,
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
    if STANDARD_ROLES.contains(&role) {
        locale.text(&format!("agents.role.{role}")).to_owned()
    } else {
        role.to_owned()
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

fn tool_names(locale: Locale, perms: &AgentPermissions, tools: &[Tool]) -> String {
    let names: Vec<String> = tools
        .iter()
        .filter(|t| perms.tools.contains(&t.id))
        .map(|t| {
            if t.enabled {
                t.name.clone()
            } else {
                format!("{} ({})", t.name, locale.text("agents.tool_disabled"))
            }
        })
        .collect();
    or_none(locale, &names.join(", "))
}

fn enabled_badge(locale: Locale, enabled: bool, cx: &App) -> Div {
    let (tone, key) = if enabled {
        (Tone::Success, "common.enabled")
    } else {
        (Tone::Neutral, "common.disabled")
    };
    theme::badge(tone, locale.text(key).to_owned(), cx)
}

fn two_columns(wide: bool, left: impl IntoElement, right: impl IntoElement) -> Div {
    if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(theme::SECTION_GAP))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::SECTION_GAP))
                    .child(left),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::SECTION_GAP))
                    .child(right),
            )
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(left)
            .child(right)
    }
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let view = match &app.projects[index].screens.agents.view {
        View::List => return render_list(app, index, window, cx),
        View::Detail(id) => Some(id.clone()),
        View::Form(edit) => return render_form(app, index, edit.clone(), window, cx),
    };
    render_detail(app, index, &view.unwrap(), window, cx)
}
