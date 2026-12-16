//! Global Skills workspace: app-wide reusable instructions for agents, stored in
//! `<config_dir>/saio.db`, with live token footprint visualization, budget simulation,
//! `SKILL.md` import/export, and optional starter templates.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{error_text, markdown, widgets};
use crate::app::SaioApp;
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, Skill, SkillActivation, SkillBudgetConfig, SkillChange, SkillInput,
};
use crate::skills::{self, MAX_SINGLE_SKILL_CHARS, SkillTokenStats};
use crate::theme::{self, Tone};

mod dashboard;
mod detail;
mod form;
mod import;
mod list;
#[cfg(test)]
mod tests;

use dashboard::{ensure_budget_inputs, render_token_dashboard};
pub(crate) use detail::render_confirm;
use detail::{metric_pair, render_detail};
use form::render_form;
use import::{render_import, render_templates};
use list::render_list;

const SPLIT_WIDTH: f32 = 980.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    List,
    Detail(String),
    Form(Option<String>),
    Templates,
    Import,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Enabled,
    Global,
    ByRole,
    Assigned,
    Disabled,
}

impl Filter {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Enabled,
        Self::Global,
        Self::ByRole,
        Self::Assigned,
        Self::Disabled,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::All => "skills.filter.all",
            Self::Enabled => "skills.filter.enabled",
            Self::Global => "skills.filter.global",
            Self::ByRole => "skills.filter.by_role",
            Self::Assigned => "skills.filter.assigned",
            Self::Disabled => "skills.filter.disabled",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SortBy {
    #[default]
    Priority,
    TokensDesc,
    TokensAsc,
    Name,
    Updated,
}

impl SortBy {
    const ALL: [Self; 5] = [
        Self::Priority,
        Self::TokensDesc,
        Self::TokensAsc,
        Self::Name,
        Self::Updated,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::Priority => "skills.sort.priority",
            Self::TokensDesc => "skills.sort.tokens_desc",
            Self::TokensAsc => "skills.sort.tokens_asc",
            Self::Name => "skills.sort.name",
            Self::Updated => "skills.sort.updated",
        }
    }
}

/// What the top Token Dashboard simulates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum SimScope {
    #[default]
    GlobalOnly,
    Role(String),
    Profile(String),
}

struct Form {
    name: String,
    description: String,
    category: String,
    tags: String,
    content: String,
    activation_mode: usize, // 0 = Global, 1 = ByRole, 2 = Assigned
    selected_roles: Vec<String>,
    custom_roles: String,
    priority: i32,
    preview_markdown: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self::blank()
    }
}

impl Form {
    fn blank() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            category: String::new(),
            tags: String::new(),
            content: String::new(),
            activation_mode: 0,
            selected_roles: Vec::new(),
            custom_roles: String::new(),
            priority: 0,
            preview_markdown: false,
        }
    }

    fn from_skill(skill: &Skill, known_roles: &[crate::model::AgentRole]) -> Self {
        let (activation_mode, selected_roles, custom_roles) = match &skill.activation {
            SkillActivation::Global => (0, Vec::new(), String::new()),
            SkillActivation::ByRole { roles } => {
                let mut selected = Vec::new();
                let mut custom = Vec::new();
                for role in roles {
                    let trimmed = role.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(known) = known_roles
                        .iter()
                        .find(|r| r.name.eq_ignore_ascii_case(trimmed))
                    {
                        if !selected
                            .iter()
                            .any(|s: &String| s.eq_ignore_ascii_case(&known.name))
                        {
                            selected.push(known.name.clone());
                        }
                    } else if !custom
                        .iter()
                        .any(|c: &String| c.eq_ignore_ascii_case(trimmed))
                    {
                        custom.push(trimmed.to_owned());
                    }
                }
                (1, selected, custom.join(", "))
            }
            SkillActivation::Assigned => (2, Vec::new(), String::new()),
        };
        Self {
            name: skill.name.clone(),
            description: skill.description.clone(),
            category: skill.category.clone(),
            tags: skill.tags.join(", "),
            content: skill.content.clone(),
            activation_mode,
            selected_roles,
            custom_roles,
            priority: skill.priority,
            preview_markdown: false,
        }
    }

    fn to_input(&self) -> SkillInput {
        let tags: Vec<String> = self
            .tags
            .split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let activation = match self.activation_mode {
            0 => SkillActivation::Global,
            1 => {
                let mut roles = self.selected_roles.clone();
                roles.extend(
                    self.custom_roles
                        .split([',', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
                SkillActivation::ByRole { roles }
            }
            _ => SkillActivation::Assigned,
        };
        SkillInput {
            name: self.name.clone(),
            description: self.description.clone(),
            category: self.category.clone(),
            tags,
            content: self.content.clone(),
            activation,
            priority: self.priority,
        }
    }

    fn stats(&self) -> SkillTokenStats {
        skills::skill_token_stats(&self.name, &self.description, &self.content)
    }
}

struct FormInputs {
    name: Entity<InputState>,
    description: Entity<InputState>,
    category: Entity<InputState>,
    tags: Entity<InputState>,
    custom_roles: Entity<InputState>,
    priority: Entity<InputState>,
    content: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

struct BudgetInputs {
    target: Entity<InputState>,
    reference: Entity<InputState>,
    warn_pct: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct ImportInputs {
    markdown: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    pub(crate) view: View,
    filter: Filter,
    sort: SortBy,
    sim_scope: SimScope,
    search: String,
    search_input: Option<(Entity<InputState>, Subscription)>,
    form: Form,
    form_inputs: Option<FormInputs>,
    confirm_delete: Option<String>,
    budget_open: bool,
    budget_draft: SkillBudgetConfig,
    budget_inputs: Option<BudgetInputs>,
    import_text: String,
    import_filename: Option<String>,
    import_inputs: Option<ImportInputs>,
}

impl State {
    pub fn dismiss_confirm(&mut self) {
        self.confirm_delete = None;
    }

    pub fn open_list(&mut self) {
        self.view = View::List;
        self.confirm_delete = None;
    }

    pub fn open_detail(&mut self, id: String) {
        self.view = View::Detail(id);
        self.confirm_delete = None;
    }

    pub fn open_new(&mut self) {
        self.form = Form::blank();
        self.form_inputs = None;
        self.view = View::Form(None);
        self.confirm_delete = None;
    }

    pub fn open_edit(&mut self, skill: &Skill, known_roles: &[crate::model::AgentRole]) {
        self.form = Form::from_skill(skill, known_roles);
        self.form_inputs = None;
        self.view = View::Form(Some(skill.id.clone()));
        self.confirm_delete = None;
    }

    pub fn open_duplicate(
        &mut self,
        skill: &Skill,
        known_roles: &[crate::model::AgentRole],
        locale: Locale,
    ) {
        let mut form = Form::from_skill(skill, known_roles);
        form.name = locale.format("skills.copy_of", &[("name", &skill.name)]);
        self.form = form;
        self.form_inputs = None;
        self.view = View::Form(None);
        self.confirm_delete = None;
    }

    pub fn open_templates(&mut self) {
        self.view = View::Templates;
        self.confirm_delete = None;
    }

    pub fn open_import(&mut self) {
        self.import_text.clear();
        self.import_filename = None;
        self.import_inputs = None;
        self.view = View::Import;
        self.confirm_delete = None;
    }

    pub fn set_imported_file(&mut self, filename: Option<String>, raw: String) {
        self.import_filename = filename;
        self.import_text = raw;
        self.import_inputs = None;
        self.view = View::Import;
    }
}

fn short_date(iso: &str) -> String {
    iso.replace('T', " ").chars().take(16).collect()
}

fn activation_badge(skill: &Skill, locale: Locale, cx: &App) -> Div {
    match &skill.activation {
        SkillActivation::Global => theme::tone_chip(
            Tone::Info,
            locale.text("skills.activation.global").to_owned(),
            cx,
        ),
        SkillActivation::ByRole { roles } => {
            let label = if roles.len() <= 2 {
                locale.format(
                    "skills.activation.by_role_list",
                    &[("roles", &roles.join(", "))],
                )
            } else {
                locale.format(
                    "skills.activation.by_role_count",
                    &[("count", &roles.len().to_string())],
                )
            };
            theme::tone_chip(Tone::Warning, label, cx)
        }
        SkillActivation::Assigned => {
            theme::chip(locale.text("skills.activation.assigned").to_owned(), cx)
        }
    }
}

fn weight_badge(stats: SkillTokenStats, locale: Locale, cx: &App) -> Div {
    let tok = skills::format_tokens(stats.total_tokens);
    let tier_key = format!("skills.weight.{}", stats.weight.key());
    let tier = locale.text(&tier_key);
    theme::badge(stats.weight.tone(), format!("{tok} tok · {tier}"), cx)
}

fn current_project_agents(app: &SaioApp) -> Vec<AgentProfile> {
    app.agents().unwrap_or_default()
}

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let view = app.skills_ui.view.clone();
    match view {
        View::List => render_list(app, window, cx),
        View::Detail(id) => render_detail(app, &id, window, cx),
        View::Form(edit) => render_form(app, edit, window, cx),
        View::Templates => render_templates(app, cx),
        View::Import => render_import(app, window, cx),
    }
}
