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

use super::{error_text, markdown, widgets};
use crate::app::{Mode, SaioApp};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, STANDARD_ROLES, Skill, SkillActivation, SkillBudgetConfig, SkillChange,
    SkillInput,
};
use crate::skills::{self, MAX_SINGLE_SKILL_CHARS, SkillTokenStats};
use crate::theme::{self, Tone};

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

    fn from_skill(skill: &Skill) -> Self {
        let (activation_mode, selected_roles, custom_roles) = match &skill.activation {
            SkillActivation::Global => (0, Vec::new(), String::new()),
            SkillActivation::ByRole { roles } => {
                let mut std_roles = Vec::new();
                let mut extra = Vec::new();
                for r in roles {
                    if STANDARD_ROLES.iter().any(|s| s.eq_ignore_ascii_case(r)) {
                        std_roles.push(r.to_ascii_lowercase());
                    } else {
                        extra.push(r.clone());
                    }
                }
                (1, std_roles, extra.join(", "))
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

    pub fn open_edit(&mut self, skill: &Skill) {
        self.form = Form::from_skill(skill);
        self.form_inputs = None;
        self.view = View::Form(Some(skill.id.clone()));
        self.confirm_delete = None;
    }

    pub fn open_duplicate(&mut self, skill: &Skill, locale: Locale) {
        let mut form = Form::from_skill(skill);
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
    app.current()
        .and_then(|entry| match &entry.mode {
            Mode::Project(ws) => ws.store.agents().ok(),
            _ => None,
        })
        .unwrap_or_default()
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

// ---- List + Token Footprint Dashboard --------------------------------------

fn ensure_search_input(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.search_input.is_some() {
        return;
    }
    let placeholder = app.locale.text("skills.search_placeholder").to_owned();
    let initial = app.skills_ui.search.clone();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(initial)
    });
    let sub = cx.subscribe_in(&input, window, |app, inp, ev: &InputEvent, _, cx| {
        if matches!(ev, InputEvent::Change) {
            app.skills_ui.search = inp.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.skills_ui.search_input = Some((input, sub));
}

fn ensure_budget_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.budget_inputs.is_some() {
        return;
    }
    let b = app.skills_ui.budget_draft.clone();
    let target = cx
        .new(|cx| InputState::new(window, cx).default_value(b.target_tokens_per_agent.to_string()));
    let reference = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.reference_context_tokens.to_string())
    });
    let warn_pct = cx.new(|cx| {
        InputState::new(window, cx).default_value(b.warning_threshold_percent.to_string())
    });
    let mut subs = Vec::new();
    macro_rules! bind_u32 {
        ($inp:expr, $field:ident, $step:expr, $range:expr) => {{
            subs.push(
                cx.subscribe_in(
                    &$inp,
                    window,
                    |app, inp, ev: &InputEvent, window, cx| match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                app.skills_ui.budget_draft.$field = v;
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                app.skills_ui.budget_draft.$field = v;
                            } else {
                                let canonical = app.skills_ui.budget_draft.$field.to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    },
                ),
            );
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    let cur = app.skills_ui.budget_draft.$field;
                    let next = widgets::step_u32(cur, action, $step, $range);
                    app.skills_ui.budget_draft.$field = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                },
            ));
        }};
    }
    bind_u32!(target, target_tokens_per_agent, 500, 100..=200_000);
    bind_u32!(
        reference,
        reference_context_tokens,
        16_000,
        4_000..=2_000_000
    );
    bind_u32!(warn_pct, warning_threshold_percent, 5, 10..=100);

    app.skills_ui.budget_inputs = Some(BudgetInputs {
        target,
        reference,
        warn_pct,
        _subs: subs,
    });
}

fn render_list(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    ensure_search_input(app, window, cx);
    if app.skills_ui.budget_open {
        ensure_budget_inputs(app, window, cx);
    }

    let locale = app.locale;
    let s = theme::surfaces(cx);
    let skills_res = app.skills();
    let budget = app.skill_budget();
    let project_agents = current_project_agents(app);

    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skills-templates-btn")
                .debug_selector(|| "skills-templates-btn".into())
                .secondary()
                .small()
                .label(locale.text("skills.templates").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_templates();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-import-btn")
                .debug_selector(|| "skills-import-btn".into())
                .secondary()
                .small()
                .label(locale.text("skills.import").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_import();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-new-btn")
                .debug_selector(|| "skills-new-btn".into())
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(locale.text("skills.new").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_new();
                    cx.notify();
                })),
        )
        .into_any_element();

    let body: AnyElement = match skills_res {
        Err(err) => theme::notice(Tone::Danger, error_text(locale, &err), cx).into_any_element(),
        Ok(all_skills) => {
            let dashboard = render_token_dashboard(app, &all_skills, &budget, &project_agents, cx);
            let toolbar = render_toolbar(app, &all_skills, cx);

            let query = app.skills_ui.search.trim().to_ascii_lowercase();
            let filter = app.skills_ui.filter;
            let sort = app.skills_ui.sort;

            let mut visible: Vec<(Skill, SkillTokenStats)> = all_skills
                .iter()
                .filter(|sk| match filter {
                    Filter::All => true,
                    Filter::Enabled => sk.enabled,
                    Filter::Global => matches!(sk.activation, SkillActivation::Global),
                    Filter::ByRole => matches!(sk.activation, SkillActivation::ByRole { .. }),
                    Filter::Assigned => matches!(sk.activation, SkillActivation::Assigned),
                    Filter::Disabled => !sk.enabled,
                })
                .filter(|sk| {
                    if query.is_empty() {
                        return true;
                    }
                    sk.name.to_ascii_lowercase().contains(&query)
                        || sk.description.to_ascii_lowercase().contains(&query)
                        || sk.category.to_ascii_lowercase().contains(&query)
                        || sk
                            .tags
                            .iter()
                            .any(|t| t.to_ascii_lowercase().contains(&query))
                })
                .map(|sk| {
                    let st = skills::stats_for_skill(sk);
                    (sk.clone(), st)
                })
                .collect();

            match sort {
                SortBy::Priority => visible.sort_by(|a, b| {
                    a.0.priority
                        .cmp(&b.0.priority)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::TokensDesc => visible.sort_by(|a, b| {
                    b.1.total_tokens
                        .cmp(&a.1.total_tokens)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::TokensAsc => visible.sort_by(|a, b| {
                    a.1.total_tokens
                        .cmp(&b.1.total_tokens)
                        .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
                }),
                SortBy::Name => visible.sort_by_key(|a| a.0.name.to_lowercase()),
                SortBy::Updated => visible.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at)),
            }

            let list_content: AnyElement = if all_skills.is_empty() {
                theme::empty_state(
                    theme::icon::SKILLS,
                    locale.text("skills.empty_title").to_owned(),
                    locale.text("skills.empty_hint").to_owned(),
                    Some(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("skills-empty-templates")
                                    .secondary()
                                    .small()
                                    .label(locale.text("skills.browse_templates").to_owned())
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.skills_ui.open_templates();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("skills-empty-new")
                                    .primary()
                                    .small()
                                    .icon(theme::icon::PLUS)
                                    .label(locale.text("skills.new").to_owned())
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.skills_ui.open_new();
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    ),
                    cx,
                )
                .into_any_element()
            } else if visible.is_empty() {
                theme::notice(
                    Tone::Neutral,
                    locale.text("skills.no_matches").to_owned(),
                    cx,
                )
                .into_any_element()
            } else {
                let avail: f32 = window.viewport_size().width.into();
                let cols = theme::grid_columns((avail - 320.0).max(340.0), 360.0, 14.0);
                let mut rows = v_flex().w_full().gap(px(14.0));
                for chunk in visible.chunks(cols) {
                    let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                    for (skill, stats) in chunk {
                        row = row.child(render_skill_card(skill, *stats, &budget, locale, cx));
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(div().flex_1().min_w_0());
                    }
                    rows = rows.child(row);
                }
                rows.into_any_element()
            };

            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(dashboard)
                .child(toolbar)
                .child(list_content)
                .into_any_element()
        }
    };

    let _ = s;
    theme::page(
        locale.text("skills.title").to_owned(),
        Some(locale.text("skills.subtitle").to_owned().into()),
        Some(header_actions),
        body,
        cx,
    )
    .into_any_element()
}

fn render_token_dashboard(
    app: &SaioApp,
    all_skills: &[Skill],
    budget: &SkillBudgetConfig,
    project_agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let enabled_count = all_skills.iter().filter(|sk| sk.enabled).count();
    let total_library_tokens: u32 = all_skills
        .iter()
        .filter(|sk| sk.enabled)
        .map(|sk| skills::stats_for_skill(sk).total_tokens)
        .fold(0, u32::saturating_add);
    let global_only = skills::resolve_for_role(all_skills, None);

    // Resolve simulated breakdown according to selected SimScope.
    let (sim_label, sim_instructions_tok, sim_resolved) = match &app.skills_ui.sim_scope {
        SimScope::GlobalOnly => (
            locale.text("skills.sim.global_only").to_owned(),
            0u32,
            global_only.clone(),
        ),
        SimScope::Role(role) => (
            locale.format("skills.sim.role", &[("role", role)]),
            0u32,
            skills::resolve_for_role(all_skills, Some(role)),
        ),
        SimScope::Profile(pid) => {
            if let Some(prof) = project_agents.iter().find(|p| &p.id == pid) {
                let breakdown = skills::profile_prompt_overhead(prof, all_skills, None);
                (
                    locale.format("skills.sim.agent", &[("name", &prof.name)]),
                    breakdown.instructions_tokens,
                    breakdown.resolved,
                )
            } else {
                (
                    locale.text("skills.sim.global_only").to_owned(),
                    0u32,
                    global_only.clone(),
                )
            }
        }
    };

    let sim_skills_tok = sim_resolved.total_tokens;
    let target = budget.target_tokens_per_agent.max(1);
    let tone = skills::budget_tone(sim_skills_tok, budget);
    let budget_pct = skills::percent_of(sim_skills_tok, target);
    let ctx_pct = skills::percent_of(
        sim_skills_tok.saturating_add(sim_instructions_tok),
        budget.reference_context_tokens,
    );
    let overflow = sim_skills_tok > target;

    // Sort segments largest-first for visual clarity.
    let mut by_size = sim_resolved.items.clone();
    by_size.sort_by_key(|a| std::cmp::Reverse(a.estimated_tokens));
    let bar_denom = (target.max(sim_skills_tok) as f32).max(1.0);
    let segments: Vec<(f32, Hsla)> = by_size
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();

    let app_handle = cx.entity().clone();
    let agents_for_menu: Vec<(String, String)> = project_agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let cur_scope = app.skills_ui.sim_scope.clone();
    let sim_picker = Button::new("skills-sim-picker")
        .secondary()
        .xsmall()
        .label(format!(
            "{}: {}",
            locale.text("skills.sim.label"),
            sim_label
        ))
        .icon(theme::icon::CHEVRON_DOWN)
        .dropdown_menu(move |mut menu, _, _| {
            let h = app_handle.clone();
            menu = menu.item(
                PopupMenuItem::new(locale.text("skills.sim.global_only").to_owned())
                    .checked(cur_scope == SimScope::GlobalOnly)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.skills_ui.sim_scope = SimScope::GlobalOnly;
                            cx.notify();
                        });
                    }),
            );
            menu = menu.separator();
            menu = menu.label(locale.text("skills.sim.by_role").to_owned());
            for role in ["planner", "worker", "reviewer", "explorer"] {
                let h = app_handle.clone();
                let r_owned = role.to_owned();
                let checked = cur_scope == SimScope::Role(r_owned.clone());
                menu = menu.item(
                    PopupMenuItem::new(locale.format("skills.sim.role", &[("role", role)]))
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.skills_ui.sim_scope = SimScope::Role(r_owned.clone());
                                cx.notify();
                            });
                        }),
                );
            }
            if !agents_for_menu.is_empty() {
                menu = menu.separator();
                menu = menu.label(locale.text("skills.sim.project_agents").to_owned());
                for (aid, aname) in &agents_for_menu {
                    let h = app_handle.clone();
                    let id = aid.clone();
                    let checked = cur_scope == SimScope::Profile(id.clone());
                    menu = menu.item(PopupMenuItem::new(aname.clone()).checked(checked).on_click(
                        move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.skills_ui.sim_scope = SimScope::Profile(id.clone());
                                cx.notify();
                            });
                        },
                    ));
                }
            }
            menu
        });

    let kpi_box = |label: String, value: String, sub: String, highlight: Option<Tone>| {
        let val_color = highlight.map_or(s.text, |t| theme::tone_colors(t, cx).fg);
        v_flex()
            .flex_1()
            .min_w(px(140.0))
            .p(px(12.0))
            .gap(px(3.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border)
            .child(div().text_xs().text_color(s.muted).child(label))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(val_color)
                    .child(value),
            )
            .child(div().text_xs().text_color(s.secondary).child(sub))
    };

    let budget_open = app.skills_ui.budget_open;
    let budget_clone = budget.clone();
    let header = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("skills.tokens.dashboard_title").to_owned()),
                )
                .child(theme::badge(
                    tone,
                    format!(
                        "{} / {} tok ({:.0}%)",
                        skills::format_tokens(sim_skills_tok),
                        skills::format_tokens(target),
                        budget_pct
                    ),
                    cx,
                )),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(sim_picker)
                .child(
                    Button::new("skills-budget-toggle")
                        .debug_selector(|| "skills-budget-toggle".into())
                        .ghost()
                        .xsmall()
                        .icon(theme::icon::POLICY)
                        .label(locale.text("skills.budget.configure").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.skills_ui.budget_open = !app.skills_ui.budget_open;
                            if app.skills_ui.budget_open {
                                app.skills_ui.budget_draft = budget_clone.clone();
                                app.skills_ui.budget_inputs = None;
                            }
                            cx.notify();
                        })),
                ),
        );

    let kpis = h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_box(
            locale.text("skills.tokens.active_skills").to_owned(),
            format!("{enabled_count} / {}", all_skills.len()),
            locale.format(
                "skills.tokens.in_scope",
                &[("count", &sim_resolved.items.len().to_string())],
            ),
            None,
        ))
        .child(kpi_box(
            locale.text("skills.tokens.global_overhead").to_owned(),
            format!("{} tok", skills::format_tokens(global_only.total_tokens)),
            locale.format(
                "skills.tokens.global_count",
                &[("count", &global_only.items.len().to_string())],
            ),
            None,
        ))
        .child(kpi_box(
            locale.text("skills.tokens.simulated_load").to_owned(),
            format!("{} tok", skills::format_tokens(sim_skills_tok)),
            if sim_instructions_tok > 0 {
                locale.format(
                    "skills.tokens.with_instructions",
                    &[
                        ("base", &skills::format_tokens(sim_instructions_tok)),
                        (
                            "total",
                            &skills::format_tokens(sim_skills_tok + sim_instructions_tok),
                        ),
                    ],
                )
            } else {
                locale.format(
                    "skills.tokens.context_share",
                    &[
                        ("pct", &format!("{ctx_pct:.2}")),
                        (
                            "ctx",
                            &skills::format_tokens(budget.reference_context_tokens),
                        ),
                    ],
                )
            },
            Some(tone),
        ))
        .child(kpi_box(
            locale.text("skills.tokens.library_total").to_owned(),
            format!("{} tok", skills::format_tokens(total_library_tokens)),
            locale.text("skills.tokens.estimate_note").to_owned(),
            None,
        ));

    // Legend pills for each slice in the stacked bar.
    let legend = if by_size.is_empty() {
        div()
            .text_xs()
            .text_color(s.muted)
            .child(locale.text("skills.tokens.none_in_scope").to_owned())
    } else {
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.0))
            .children(by_size.iter().enumerate().map(|(i, item)| {
                let pct = skills::percent_of(item.estimated_tokens, target);
                let sid = item.id.clone();
                h_flex()
                    .id(("skill-legend", i))
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .cursor_pointer()
                    .hover(|st| st.bg(s.hover))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.open_detail(sid.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(theme::segment_color(i, cx))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(item.name.clone()),
                    )
                    .child(div().text_xs().text_color(s.muted).child(format!(
                        "{} tok ({pct:.0}%)",
                        skills::format_tokens(item.estimated_tokens)
                    )))
            }))
    };

    let budget_editor = budget_open.then(|| {
        let Some(inputs) = &app.skills_ui.budget_inputs else {
            return div();
        };
        v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(10.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border_strong)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                        locale.text("skills.budget.target").to_owned(),
                        None,
                        NumberInput::new(&inputs.target).small(),
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                        locale.text("skills.budget.reference").to_owned(),
                        None,
                        NumberInput::new(&inputs.reference).small(),
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(140.0)).child(widgets::field(
                        locale.text("skills.budget.warn_pct").to_owned(),
                        None,
                        NumberInput::new(&inputs.warn_pct).small(),
                        cx,
                    ))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("skills-budget-cancel")
                            .secondary()
                            .xsmall()
                            .label(locale.text("common.cancel").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.skills_ui.budget_open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("skills-budget-save")
                            .debug_selector(|| "skills-budget-save".into())
                            .primary()
                            .xsmall()
                            .label(locale.text("common.save").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                let draft = app.skills_ui.budget_draft.clone();
                                let saved = match &app.app_store {
                                    Some(store) => store.save_skill_budget(draft),
                                    None => Err(Error::Validation("app_db_unavailable")),
                                };
                                match saved {
                                    Ok(_) => {
                                        app.skills_ui.budget_open = false;
                                        app.toasts.push(
                                            app.locale.text("skills.budget.saved"),
                                            Tone::Success,
                                        );
                                    }
                                    Err(err) => {
                                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
    });

    let alert = if tone == Tone::Danger {
        Some(theme::notice(
            Tone::Danger,
            locale.text("skills.tokens.over_budget_hint").to_owned(),
            cx,
        ))
    } else if tone == Tone::Warning {
        Some(theme::notice(
            Tone::Warning,
            locale.text("skills.tokens.near_budget_hint").to_owned(),
            cx,
        ))
    } else {
        None
    };

    v_flex()
        .w_full()
        .p(px(16.0))
        .gap(px(12.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .child(header)
        .child(kpis)
        .child(theme::token_bar(&segments, 10.0, overflow, cx))
        .child(legend)
        .when_some(alert, |col, banner| col.child(banner))
        .when_some(budget_editor, |col, ed| col.child(ed))
}

fn render_toolbar(app: &SaioApp, all_skills: &[Skill], cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let active_filter = app.skills_ui.filter;
    let active_sort = app.skills_ui.sort;

    let search_box = if let Some((input, _)) = &app.skills_ui.search_input {
        h_flex()
            .w(px(240.0))
            .h(px(30.0))
            .px(px(8.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border_strong)
            .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(input).xsmall().appearance(false).bordered(false)),
            )
    } else {
        div()
    };

    let pills =
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .children(Filter::ALL.into_iter().map(|flt| {
                let selected = active_filter == flt;
                let count = match flt {
                    Filter::All => all_skills.len(),
                    Filter::Enabled => all_skills.iter().filter(|sk| sk.enabled).count(),
                    Filter::Global => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::Global))
                        .count(),
                    Filter::ByRole => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::ByRole { .. }))
                        .count(),
                    Filter::Assigned => all_skills
                        .iter()
                        .filter(|sk| matches!(sk.activation, SkillActivation::Assigned))
                        .count(),
                    Filter::Disabled => all_skills.iter().filter(|sk| !sk.enabled).count(),
                };
                h_flex()
                    .id(SharedString::from(format!("skills-filter-{flt:?}")))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .gap(px(5.0))
                    .items_center()
                    .cursor_pointer()
                    .bg(if selected {
                        s.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.filter = flt;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if selected {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected { s.text } else { s.secondary })
                            .child(locale.text(flt.key()).to_owned()),
                    )
                    .child(div().text_xs().text_color(s.muted).child(count.to_string()))
            }));

    let app_handle = cx.entity().clone();
    let sort_btn = Button::new("skills-sort-btn")
        .secondary()
        .xsmall()
        .label(format!(
            "{}: {}",
            locale.text("skills.sort.label"),
            locale.text(active_sort.key())
        ))
        .icon(theme::icon::CHEVRON_DOWN)
        .dropdown_menu(move |mut menu, _, _| {
            for opt in SortBy::ALL {
                let h = app_handle.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale.text(opt.key()).to_owned())
                        .checked(active_sort == opt)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                app.skills_ui.sort = opt;
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });

    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(search_box)
                .child(pills),
        )
        .child(sort_btn)
}

fn render_skill_card(
    skill: &Skill,
    stats: SkillTokenStats,
    budget: &SkillBudgetConfig,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Stateful<Div> {
    let s = theme::surfaces(cx);
    let sid_open = skill.id.clone();
    let sid_toggle = skill.id.clone();
    let sid_edit = skill.clone();
    let sid_copy = skill.clone();
    let enabled = skill.enabled;

    let target = budget.target_tokens_per_agent.max(1);
    let share = (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0);
    let pct = skills::percent_of(stats.total_tokens, target);
    let bar_color = theme::tone_colors(stats.weight.tone(), cx).fg;

    let mut card = v_flex()
        .id(SharedString::from(format!("skill-card-{}", skill.id)))
        .flex_1()
        .min_w_0()
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(theme::CARD_RADIUS))
        .bg(s.surface)
        .border_1()
        .border_color(s.border)
        .when(!enabled, |el| el.opacity(0.68));

    // Top row: clickable title + toggle switch.
    card = card.child(
        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(
                v_flex()
                    .id(SharedString::from(format!("skill-open-{}", skill.id)))
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.skills_ui.open_detail(sid_open.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .truncate()
                            .child(skill.name.clone()),
                    )
                    .when(!skill.description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(s.secondary)
                                .truncate()
                                .child(skill.description.clone()),
                        )
                    }),
            )
            .child(widgets::toggle_switch(
                SharedString::from(format!("skill-toggle-{}", skill.id)),
                "",
                enabled,
                false,
                cx.listener(move |app, next: &bool, _, cx| {
                    let res = match &app.app_store {
                        Some(store) => store.set_skill_enabled(&sid_toggle, *next),
                        None => Err(Error::Validation("app_db_unavailable")),
                    };
                    if let Err(err) = res {
                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    }
                    cx.notify();
                }),
            )),
    );

    // Badges row: activation + category + priority.
    let mut badges = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(activation_badge(skill, locale, cx));
    if !skill.category.is_empty() {
        badges = badges.child(theme::chip(skill.category.clone(), cx));
    }
    if skill.priority != 0 {
        badges = badges.child(theme::mono_chip(format!("p{}", skill.priority), cx));
    }
    card = card.child(badges);

    // Token meter block: visual bar + exact estimated count & budget share.
    card = card.child(
        v_flex()
            .w_full()
            .gap(px(5.0))
            .p(px(9.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(weight_badge(stats, locale, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(format!("{pct:.0}% · {}L", stats.lines)),
                    ),
            )
            .child(theme::token_bar(
                &[(share, bar_color)],
                5.0,
                pct > 100.0,
                cx,
            )),
    );

    // Tags + footer quick actions.
    let tags_row = h_flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .gap(px(4.0))
        .children(skill.tags.iter().take(4).map(|tag| {
            div()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(s.elevated)
                .text_xs()
                .text_color(s.muted)
                .child(format!("#{tag}"))
        }));

    card = card.child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(tags_row)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Button::new(SharedString::from(format!("skill-copy-md-{}", skill.id)))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::COPY)
                            .tooltip(locale.text("skills.copy_md").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let md = skills::export_skill_markdown(&sid_copy);
                                cx.write_to_clipboard(ClipboardItem::new_string(md));
                                app.toasts
                                    .push(app.locale.text("skills.copied_md"), Tone::Success);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("skill-edit-{}", skill.id)))
                            .ghost()
                            .xsmall()
                            .label(locale.text("common.edit").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.skills_ui.open_edit(&sid_edit);
                                cx.notify();
                            })),
                    ),
            ),
    );

    card
}

// ---- Detail ----------------------------------------------------------------

fn render_detail(
    app: &mut SaioApp,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let budget = app.skill_budget();
    let skill_res = match &app.app_store {
        Some(store) => store.skill(id),
        None => Err(Error::Validation("app_db_unavailable")),
    };
    let skill = match skill_res {
        Ok(sk) => sk,
        Err(err) => {
            return theme::page(
                locale.text("skills.title").to_owned(),
                None,
                None,
                theme::notice(Tone::Danger, error_text(locale, &err), cx),
                cx,
            )
            .into_any_element();
        }
    };

    let stats = skills::stats_for_skill(&skill);
    let target = budget.target_tokens_per_agent.max(1);
    let pct_budget = skills::percent_of(stats.total_tokens, target);
    let pct_ctx = skills::percent_of(stats.total_tokens, budget.reference_context_tokens);
    let confirming_delete = app.skills_ui.confirm_delete.as_deref() == Some(skill.id.as_str());

    let sk_edit = skill.clone();
    let sk_dup = skill.clone();
    let sk_copy = skill.clone();
    let sk_export = skill.clone();
    let sk_toggle_id = skill.id.clone();
    let sk_del_id = skill.id.clone();
    let sk_confirm_id = skill.id.clone();
    let enabled = skill.enabled;

    let actions = h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            Button::new("skill-detail-copy")
                .secondary()
                .small()
                .icon(theme::icon::COPY)
                .label(locale.text("skills.copy_md").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let md = skills::export_skill_markdown(&sk_copy);
                    cx.write_to_clipboard(ClipboardItem::new_string(md));
                    app.toasts
                        .push(app.locale.text("skills.copied_md"), Tone::Success);
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-export")
                .secondary()
                .small()
                .label(locale.text("skills.export_md").to_owned())
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.prompt_export_skill_file(&sk_export, window, cx);
                })),
        )
        .child(
            Button::new("skill-detail-duplicate")
                .secondary()
                .small()
                .label(locale.text("skills.duplicate").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.open_duplicate(&sk_dup, app.locale);
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-toggle")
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
                    let res = match &app.app_store {
                        Some(store) => store.set_skill_enabled(&sk_toggle_id, !enabled),
                        None => Err(Error::Validation("app_db_unavailable")),
                    };
                    if let Err(err) = res {
                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-detail-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.open_edit(&sk_edit);
                    cx.notify();
                })),
        )
        .into_any_element();

    let token_card = theme::section(
        locale.text("skills.tokens.breakdown").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(weight_badge(stats, locale, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(format!("{pct_budget:.1}% · {pct_ctx:.2}% ctx")),
                    ),
            )
            .child(theme::token_bar(
                &[(
                    (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0),
                    theme::tone_colors(stats.weight.tone(), cx).fg,
                )],
                8.0,
                pct_budget > 100.0,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(16.0))
                    .child(metric_pair(
                        locale.text("skills.tokens.body"),
                        &format!("{} tok", skills::format_tokens(stats.body_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.wrapper"),
                        &format!("{} tok", skills::format_tokens(stats.wrapper_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.chars"),
                        &format!("{} / {MAX_SINGLE_SKILL_CHARS}", stats.chars),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.lines"),
                        &stats.lines.to_string(),
                        cx,
                    )),
            ),
        cx,
    );

    let meta_card = theme::section(
        locale.text("skills.metadata").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(activation_badge(&skill, locale, cx))
                    .when(!skill.category.is_empty(), |row| {
                        row.child(theme::chip(skill.category.clone(), cx))
                    })
                    .child(theme::mono_chip(format!("v{}", skill.version), cx))
                    .child(theme::mono_chip(
                        format!("{} {}", locale.text("skills.priority"), skill.priority),
                        cx,
                    )),
            )
            .when(!skill.description.is_empty(), |col| {
                col.child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(skill.description.clone()),
                )
            })
            .when(!skill.tags.is_empty(), |col| {
                col.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(skill.tags.iter().map(|t| theme::chip(format!("#{t}"), cx))),
                )
            }),
        cx,
    );

    let content_card = theme::section(
        locale.text("skills.content").to_owned(),
        None,
        div()
            .w_full()
            .p(px(12.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .child(markdown::render(
                &format!("skill-md-{}", skill.id),
                &skill.content,
                false,
                locale,
                cx,
            )),
        cx,
    );

    let versions_card = theme::section(
        locale.text("skills.versions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(4.0))
            .children(skill.versions.iter().rev().enumerate().map(|(i, v)| {
                h_flex()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(if i % 2 == 0 {
                        s.elevated
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .items_center()
                    .gap(px(14.0))
                    .child(theme::mono_chip(format!("v{}", v.version), cx))
                    .child(
                        div()
                            .w(px(120.0))
                            .text_xs()
                            .text_color(s.muted)
                            .child(short_date(&v.created_at)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(s.secondary)
                            .truncate()
                            .child(v.actor.clone()),
                    )
                    .child(
                        div().text_xs().text_color(s.text).child(
                            locale
                                .text(&format!("skills.change.{}", v.change.key()))
                                .to_owned(),
                        ),
                    )
            })),
        cx,
    );

    let danger_row = if confirming_delete {
        h_flex()
            .w_full()
            .p(px(12.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(theme::tone_colors(Tone::Danger, cx).bg)
            .border_1()
            .border_color(theme::tone_colors(Tone::Danger, cx).border)
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme::tone_colors(Tone::Danger, cx).fg)
                    .child(locale.text("skills.delete_confirm").to_owned()),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        Button::new("skill-delete-cancel")
                            .secondary()
                            .xsmall()
                            .label(locale.text("common.cancel").to_owned())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.skills_ui.confirm_delete = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("skill-delete-confirm")
                            .debug_selector(|| "skill-delete-confirm".into())
                            .danger()
                            .xsmall()
                            .label(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let res = match &app.app_store {
                                    Some(store) => store.delete_skill(&sk_confirm_id),
                                    None => Err(Error::Validation("app_db_unavailable")),
                                };
                                match res {
                                    Ok(()) => {
                                        app.skills_ui.open_list();
                                        app.toasts
                                            .push(app.locale.text("skills.deleted"), Tone::Success);
                                    }
                                    Err(err) => {
                                        app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
    } else {
        h_flex().w_full().justify_end().child(
            Button::new("skill-delete-ask")
                .debug_selector(|| "skill-delete-ask".into())
                .ghost()
                .small()
                .icon(theme::icon::TRASH)
                .label(locale.text("common.delete").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.confirm_delete = Some(sk_del_id.clone());
                    cx.notify();
                })),
        )
    };

    let wide = f32::from(window.viewport_size().width) >= SPLIT_WIDTH;
    let top_row = if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(theme::SECTION_GAP))
            .child(div().flex_1().min_w_0().child(meta_card))
            .child(div().flex_1().min_w_0().child(token_card))
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(meta_card)
            .child(token_card)
    };

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("skill-detail-back")
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(locale.text("common.back").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.skills_ui.open_list();
                            cx.notify();
                        })),
                )
                .child(theme::badge(
                    if skill.enabled {
                        Tone::Success
                    } else {
                        Tone::Neutral
                    },
                    locale
                        .text(if skill.enabled {
                            "common.enabled"
                        } else {
                            "common.disabled"
                        })
                        .to_owned(),
                    cx,
                )),
        )
        .child(top_row)
        .child(content_card)
        .child(versions_card)
        .child(danger_row);

    theme::page(
        skill.name.clone(),
        Some(locale.text("skills.detail_subtitle").to_owned().into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}

fn metric_pair(label: &str, value: &str, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .gap(px(2.0))
        .child(div().text_xs().text_color(s.muted).child(label.to_owned()))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.text)
                .child(value.to_owned()),
        )
}

// ---- Form (Create / Edit with Live Token Meter) ----------------------------

fn ensure_form_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.form_inputs.is_some() {
        return;
    }
    let f = &app.skills_ui.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description = cx.new(|cx| InputState::new(window, cx).default_value(f.description.clone()));
    let category = cx.new(|cx| InputState::new(window, cx).default_value(f.category.clone()));
    let tags = cx.new(|cx| InputState::new(window, cx).default_value(f.tags.clone()));
    let custom_roles =
        cx.new(|cx| InputState::new(window, cx).default_value(f.custom_roles.clone()));
    let priority = cx.new(|cx| InputState::new(window, cx).default_value(f.priority.to_string()));
    let content = cx.new(|cx| TextareaState::new(window, cx).default_value(f.content.clone()));

    let mut subs = Vec::new();
    macro_rules! bind_str {
        ($inp:expr, $field:ident) => {{
            subs.push(
                cx.subscribe_in(&$inp, window, |app, inp, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        app.skills_ui.form.$field = inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }),
            );
        }};
    }
    bind_str!(name, name);
    bind_str!(description, description);
    bind_str!(category, category);
    bind_str!(tags, tags);
    bind_str!(custom_roles, custom_roles);
    bind_str!(content, content);

    subs.push(cx.subscribe_in(
        &priority,
        window,
        |app, inp, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                if let Ok(v) = inp.read(cx).value().trim().parse::<i32>() {
                    app.skills_ui.form.priority = v.clamp(-100, 1000);
                    cx.notify();
                }
            }
            InputEvent::Blur => {
                let raw = inp.read(cx).value().to_string();
                if let Ok(v) = raw.trim().parse::<i32>() {
                    app.skills_ui.form.priority = v.clamp(-100, 1000);
                } else {
                    let canonical = app.skills_ui.form.priority.to_string();
                    inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                }
                cx.notify();
            }
            _ => {}
        },
    ));
    subs.push(cx.subscribe_in(
        &priority,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            let cur = app.skills_ui.form.priority;
            let next = match action {
                gpui_kit::component::input::StepAction::Increment => cur.saturating_add(5),
                gpui_kit::component::input::StepAction::Decrement => cur.saturating_sub(5),
            }
            .clamp(-100, 1000);
            app.skills_ui.form.priority = next;
            inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
            cx.notify();
        },
    ));

    app.skills_ui.form_inputs = Some(FormInputs {
        name,
        description,
        category,
        tags,
        custom_roles,
        priority,
        content,
        _subs: subs,
    });
}

fn render_form(
    app: &mut SaioApp,
    edit: Option<String>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    ensure_form_inputs(app, window, cx);
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let budget = app.skill_budget();
    let existing_skills = app.skills().unwrap_or_default();

    let Some(inputs) = &app.skills_ui.form_inputs else {
        return div().into_any_element();
    };
    let f = &app.skills_ui.form;
    let stats = f.stats();
    let mode = f.activation_mode;
    let preview_md = f.preview_markdown;
    let content_preview = f.content.clone();
    let selected_roles = f.selected_roles.clone();

    // Calculate live global overhead delta if saving as Global.
    let current_global_tok: u32 = existing_skills
        .iter()
        .filter(|sk| sk.enabled && matches!(sk.activation, SkillActivation::Global))
        .map(|sk| skills::stats_for_skill(sk).total_tokens)
        .fold(0, u32::saturating_add);
    let prev_self_global = edit
        .as_deref()
        .and_then(|eid| existing_skills.iter().find(|sk| sk.id == eid))
        .filter(|sk| sk.enabled && matches!(sk.activation, SkillActivation::Global))
        .map_or(0, |sk| skills::stats_for_skill(sk).total_tokens);
    let next_self_global = if mode == 0 { stats.total_tokens } else { 0 };
    let projected_global_tok = current_global_tok
        .saturating_sub(prev_self_global)
        .saturating_add(next_self_global);

    let edit_cancel = edit.clone();
    let edit_save = edit.clone();
    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skill-form-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(id) = edit_cancel.clone() {
                        app.skills_ui.open_detail(id);
                    } else {
                        app.skills_ui.open_list();
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("skill-form-save")
                .debug_selector(|| "skill-form-save".into())
                .primary()
                .small()
                .label(locale.text("common.save").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    let input = app.skills_ui.form.to_input();
                    let res = match (&app.app_store, edit_save.as_deref()) {
                        (Some(store), Some(id)) => store.update_skill(id, input),
                        (Some(store), None) => store.create_skill(input, SkillChange::Created),
                        (None, _) => Err(Error::Validation("app_db_unavailable")),
                    };
                    match res {
                        Ok(saved) => {
                            app.skills_ui.open_detail(saved.id);
                            app.toasts
                                .push(app.locale.text("skills.saved"), Tone::Success);
                        }
                        Err(err) => {
                            app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                        }
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    let activation_buttons = h_flex().flex_wrap().gap(px(6.0)).children(
        [
            (0usize, "skills.activation.global"),
            (1usize, "skills.activation.by_role"),
            (2usize, "skills.activation.assigned"),
        ]
        .into_iter()
        .map(|(idx, key)| {
            let active = mode == idx;
            Button::new(SharedString::from(format!("skill-act-{idx}")))
                .small()
                .label(locale.text(key).to_owned())
                .when(active, |b| b.primary())
                .when(!active, |b| b.secondary())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.skills_ui.form.activation_mode = idx;
                    cx.notify();
                }))
        }),
    );

    let roles_picker = (mode == 1).then(|| {
        v_flex()
            .w_full()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(theme::WIDGET_RADIUS))
            .bg(s.elevated)
            .child(h_flex().w_full().flex_wrap().gap(px(10.0)).children(
                STANDARD_ROLES.into_iter().enumerate().map(|(i, role)| {
                    let checked = selected_roles.iter().any(|r| r.eq_ignore_ascii_case(role));
                    let role_owned = role.to_owned();
                    widgets::checkbox(
                        ("skill-role-cb", i),
                        locale.text(&format!("agents.role.{role}")).to_owned(),
                        checked,
                        cx.listener(move |app, next: &bool, _, cx| {
                            let list = &mut app.skills_ui.form.selected_roles;
                            list.retain(|r| !r.eq_ignore_ascii_case(&role_owned));
                            if *next {
                                list.push(role_owned.clone());
                            }
                            cx.notify();
                        }),
                    )
                }),
            ))
            .child(widgets::field(
                locale.text("skills.custom_roles").to_owned(),
                Some(locale.text("skills.custom_roles_hint").to_owned().into()),
                Input::new(&inputs.custom_roles).small(),
                cx,
            ))
    });

    let form_left = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(theme::section(
            locale.text("skills.section.identity").to_owned(),
            None,
            v_flex()
                .w_full()
                .gap(px(12.0))
                .child(widgets::field(
                    locale.text("skills.name").to_owned(),
                    None,
                    Input::new(&inputs.name).small(),
                    cx,
                ))
                .child(widgets::field(
                    locale.text("skills.description").to_owned(),
                    Some(locale.text("skills.description_hint").to_owned().into()),
                    Input::new(&inputs.description).small(),
                    cx,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(div().flex_1().min_w(px(160.0)).child(widgets::field(
                            locale.text("skills.category").to_owned(),
                            None,
                            Input::new(&inputs.category).small(),
                            cx,
                        )))
                        .child(div().flex_1().min_w(px(180.0)).child(widgets::field(
                            locale.text("skills.tags").to_owned(),
                            None,
                            Input::new(&inputs.tags).small(),
                            cx,
                        )))
                        .child(div().w(px(130.0)).child(widgets::field(
                            locale.text("skills.priority").to_owned(),
                            None,
                            NumberInput::new(&inputs.priority).small(),
                            cx,
                        ))),
                ),
            cx,
        ))
        .child(theme::section(
            locale.text("skills.section.activation").to_owned(),
            Some(locale.text("skills.activation_hint").to_owned().into()),
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(activation_buttons)
                .when_some(roles_picker, |col, rp| col.child(rp)),
            cx,
        ))
        .child(theme::section(
            locale.text("skills.content").to_owned(),
            Some(locale.text("skills.content_hint").to_owned().into()),
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(
                            Button::new("skill-tab-write")
                                .xsmall()
                                .label(locale.text("skills.tab.write").to_owned())
                                .when(!preview_md, |b| b.primary())
                                .when(preview_md, |b| b.secondary())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.skills_ui.form.preview_markdown = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("skill-tab-preview")
                                .xsmall()
                                .label(locale.text("skills.tab.preview").to_owned())
                                .when(preview_md, |b| b.primary())
                                .when(!preview_md, |b| b.secondary())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.skills_ui.form.preview_markdown = true;
                                    cx.notify();
                                })),
                        ),
                )
                .child(if preview_md {
                    div()
                        .w_full()
                        .min_h(px(220.0))
                        .p(px(12.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .border_1()
                        .border_color(s.border)
                        .child(markdown::render(
                            "skill-form-preview",
                            &content_preview,
                            false,
                            locale,
                            cx,
                        ))
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .min_h(px(220.0))
                        .child(Textarea::new(&inputs.content).h(px(260.0)))
                        .into_any_element()
                }),
            cx,
        ));

    // Right live token meter sidebar.
    let target = budget.target_tokens_per_agent.max(1);
    let pct_budget = skills::percent_of(stats.total_tokens, target);
    let pct_ctx = skills::percent_of(stats.total_tokens, budget.reference_context_tokens);
    let bar_frac = (stats.total_tokens as f32 / target as f32).clamp(0.0, 1.0);
    let bar_color = theme::tone_colors(stats.weight.tone(), cx).fg;
    let delta: i64 = i64::from(projected_global_tok) - i64::from(current_global_tok);
    let delta_str = if delta > 0 {
        format!("+{}", skills::format_tokens(delta as u32))
    } else if delta < 0 {
        format!("-{}", skills::format_tokens((-delta) as u32))
    } else {
        "±0".to_owned()
    };

    let live_meter = theme::section(
        locale.text("skills.tokens.live_title").to_owned(),
        Some(locale.text("skills.tokens.estimate_note").to_owned().into()),
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(24.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bar_color)
                            .child(format!("{} tok", skills::format_tokens(stats.total_tokens))),
                    )
                    .child(weight_badge(stats, locale, cx)),
            )
            .child(theme::token_bar(
                &[(bar_frac, bar_color)],
                8.0,
                pct_budget > 100.0,
                cx,
            ))
            .child(div().text_xs().text_color(s.secondary).child(locale.format(
                "skills.tokens.budget_share",
                &[
                    ("pct", &format!("{pct_budget:.1}")),
                    ("target", &skills::format_tokens(target)),
                    ("ctx_pct", &format!("{pct_ctx:.2}")),
                ],
            )))
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(6.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .child(metric_pair(
                        locale.text("skills.tokens.body"),
                        &format!("{} tok", skills::format_tokens(stats.body_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.wrapper"),
                        &format!("{} tok", skills::format_tokens(stats.wrapper_tokens)),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.chars"),
                        &format!("{} / {MAX_SINGLE_SKILL_CHARS}", stats.chars),
                        cx,
                    ))
                    .child(metric_pair(
                        locale.text("skills.tokens.lines"),
                        &stats.lines.to_string(),
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .gap(px(4.0))
                    .rounded(px(theme::WIDGET_RADIUS))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(locale.text("skills.tokens.global_impact").to_owned()),
                    )
                    .child(div().text_xs().text_color(s.secondary).child(format!(
                        "{} → {} tok ({delta_str})",
                        skills::format_tokens(current_global_tok),
                        skills::format_tokens(projected_global_tok)
                    ))),
            )
            .when(stats.chars > MAX_SINGLE_SKILL_CHARS, |col| {
                col.child(theme::notice(
                    Tone::Danger,
                    locale.text("error.skill_content_too_long").to_owned(),
                    cx,
                ))
            }),
        cx,
    );

    let wide = f32::from(window.viewport_size().width) >= SPLIT_WIDTH;
    let body = if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(theme::SECTION_GAP))
            .child(div().flex_1().min_w_0().child(form_left))
            .child(div().w(px(310.0)).flex_shrink_0().child(live_meter))
    } else {
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(live_meter)
            .child(form_left)
    };

    let title = locale
        .text(if edit.is_some() {
            "skills.edit_title"
        } else {
            "skills.new"
        })
        .to_owned();

    theme::page(title, None, Some(actions), body, cx).into_any_element()
}

// ---- Templates -------------------------------------------------------------

fn render_templates(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let templates = skills::starter_templates(locale);
    let existing = app.skills().unwrap_or_default();

    let mut list = v_flex().w_full().gap(px(12.0));
    for tpl in templates {
        let already = existing
            .iter()
            .any(|sk| sk.name.eq_ignore_ascii_case(&tpl.input.name));
        let input_add = tpl.input.clone();
        let preview_skill = Skill {
            id: tpl.id.into(),
            name: tpl.input.name.clone(),
            description: tpl.input.description.clone(),
            category: tpl.input.category.clone(),
            tags: tpl.input.tags.clone(),
            content: tpl.input.content.clone(),
            activation: tpl.input.activation.clone(),
            enabled: true,
            priority: tpl.input.priority,
            version: 1,
            created_at: String::new(),
            updated_at: String::new(),
            versions: Vec::new(),
        };
        list = list.child(
            v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(theme::CARD_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(tpl.input.name.clone()),
                                )
                                .child(activation_badge(&preview_skill, locale, cx))
                                .child(weight_badge(tpl.stats, locale, cx)),
                        )
                        .child(
                            Button::new(SharedString::from(format!("skill-tpl-add-{}", tpl.id)))
                                .debug_selector(move || format!("skill-tpl-add-{}", tpl.id))
                                .small()
                                .when(!already, |b| b.primary())
                                .when(already, |b| b.secondary())
                                .label(
                                    locale
                                        .text(if already {
                                            "skills.tpl_add_again"
                                        } else {
                                            "skills.tpl_add"
                                        })
                                        .to_owned(),
                                )
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let res = match &app.app_store {
                                        Some(store) => store
                                            .create_skill(input_add.clone(), SkillChange::Created),
                                        None => Err(Error::Validation("app_db_unavailable")),
                                    };
                                    match res {
                                        Ok(_) => {
                                            app.toasts.push(
                                                app.locale.text("skills.tpl_added"),
                                                Tone::Success,
                                            );
                                        }
                                        Err(err) => {
                                            app.toasts
                                                .push(error_text(app.locale, &err), Tone::Danger);
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(tpl.input.description.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(s.secondary)
                        .child(tpl.input.content.clone()),
                ),
        );
    }

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            Button::new("skills-tpl-back")
                .ghost()
                .small()
                .icon(theme::icon::ARROW_LEFT)
                .label(locale.text("common.back").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_list();
                    cx.notify();
                })),
        )
        .child(list);

    theme::page(
        locale.text("skills.templates").to_owned(),
        Some(locale.text("skills.templates_hint").to_owned().into()),
        None,
        body,
        cx,
    )
    .into_any_element()
}

// ---- Import SKILL.md -------------------------------------------------------

fn ensure_import_inputs(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    if app.skills_ui.import_inputs.is_some() {
        return;
    }
    let initial = app.skills_ui.import_text.clone();
    let markdown = cx.new(|cx| TextareaState::new(window, cx).default_value(initial));
    let sub = cx.subscribe_in(&markdown, window, |app, inp, ev: &InputEvent, _, cx| {
        if matches!(ev, InputEvent::Change) {
            app.skills_ui.import_text = inp.read(cx).value().to_string();
            cx.notify();
        }
    });
    app.skills_ui.import_inputs = Some(ImportInputs {
        markdown,
        _subs: vec![sub],
    });
}

fn render_import(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    ensure_import_inputs(app, window, cx);
    let locale = app.locale;
    let s = theme::surfaces(cx);

    let Some(inputs) = &app.skills_ui.import_inputs else {
        return div().into_any_element();
    };
    let parsed = skills::parse_skill_markdown(
        &app.skills_ui.import_text,
        app.skills_ui.import_filename.as_deref(),
    );
    let can_import = parsed.is_ok();

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("skills-import-cancel")
                .secondary()
                .small()
                .label(locale.text("common.cancel").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.skills_ui.open_list();
                    cx.notify();
                })),
        )
        .child(
            Button::new("skills-import-confirm")
                .debug_selector(|| "skills-import-confirm".into())
                .primary()
                .small()
                .disabled(!can_import)
                .label(locale.text("skills.import_confirm").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    let parsed = skills::parse_skill_markdown(
                        &app.skills_ui.import_text,
                        app.skills_ui.import_filename.as_deref(),
                    );
                    let res = parsed.and_then(|input| match &app.app_store {
                        Some(store) => store.create_skill(input, SkillChange::Imported),
                        None => Err(Error::Validation("app_db_unavailable")),
                    });
                    match res {
                        Ok(saved) => {
                            app.skills_ui.open_detail(saved.id);
                            app.toasts
                                .push(app.locale.text("skills.imported"), Tone::Success);
                        }
                        Err(err) => {
                            app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                        }
                    }
                    cx.notify();
                })),
        )
        .into_any_element();

    let preview_card = match &parsed {
        Ok(input) => {
            let stats = skills::skill_token_stats(&input.name, &input.description, &input.content);
            let dummy = Skill {
                id: "preview".into(),
                name: input.name.clone(),
                description: input.description.clone(),
                category: input.category.clone(),
                tags: input.tags.clone(),
                content: input.content.clone(),
                activation: input.activation.clone(),
                enabled: true,
                priority: input.priority,
                version: 1,
                created_at: String::new(),
                updated_at: String::new(),
                versions: Vec::new(),
            };
            theme::section(
                locale.text("skills.import_preview").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.text)
                                    .child(input.name.clone()),
                            )
                            .child(activation_badge(&dummy, locale, cx))
                            .child(weight_badge(stats, locale, cx)),
                    )
                    .when(!input.description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(s.secondary)
                                .child(input.description.clone()),
                        )
                    }),
                cx,
            )
            .into_any_element()
        }
        Err(_) if app.skills_ui.import_text.trim().is_empty() => theme::notice(
            Tone::Neutral,
            locale.text("skills.import_empty_hint").to_owned(),
            cx,
        )
        .into_any_element(),
        Err(err) => theme::notice(Tone::Warning, error_text(locale, err), cx).into_any_element(),
    };

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("skills-import-file")
                        .secondary()
                        .small()
                        .icon(theme::icon::FOLDER_OPEN)
                        .label(locale.text("skills.import_choose_file").to_owned())
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.prompt_import_skill_file(window, cx);
                        })),
                )
                .when_some(app.skills_ui.import_filename.clone(), |row, fname| {
                    row.child(theme::mono_chip(fname, cx))
                }),
        )
        .child(theme::section(
            locale.text("skills.import_paste").to_owned(),
            Some(locale.text("skills.import_paste_hint").to_owned().into()),
            Textarea::new(&inputs.markdown).h(px(240.0)),
            cx,
        ))
        .child(preview_card);

    theme::page(
        locale.text("skills.import").to_owned(),
        Some(locale.text("skills.import_subtitle").to_owned().into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{BackendFactory, GlobalView, SaioApp};
    use crate::project::{Registry, ThemePreference, tests::Scratch};
    use crate::run::fake::{Scripted, ready_app_db_at};
    use core::prelude::v1::test;
    use gpui_kit::TestAppContext;
    use gpui_kit::component::Root;
    use std::sync::Arc;

    #[gpui_kit::test]
    fn skills_screen_renders_all_views_across_locales_and_themes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            crate::app::bind_keys(cx);
        });
        let dir = Scratch::new("ui-skills");
        let app_db = ready_app_db_at(&dir.0);
        let store = crate::store::Store::open_app(&app_db).unwrap();
        let created = store
            .create_skill(
                SkillInput {
                    name: "Clean Code".into(),
                    description: "Keep diffs small.".into(),
                    category: "Engineering".into(),
                    tags: vec!["clean".into()],
                    content: "## Rules\n- Keep patches minimal.".into(),
                    activation: SkillActivation::Global,
                    priority: 10,
                },
                SkillChange::Created,
            )
            .unwrap();

        let fake = Arc::new(Scripted::default());
        let factory: BackendFactory = Arc::new(move |_| fake.clone());
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                dir.0.clone(),
                None,
                Locale::English,
                Registry::default(),
                factory,
                app_db.clone(),
                cx,
            )
        });
        let (_window, visual_cx) =
            cx.add_window_view(|window, cx| Root::new(app.clone(), window, cx));

        for loc in Locale::ALL {
            for pref in [ThemePreference::Dark, ThemePreference::Light] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_locale(loc);
                        app.set_theme(pref, Some(window), cx);
                        app.open_skills(cx);
                        app.skills_ui.open_list();
                    });
                });
                visual_cx.run_until_parked();
                assert_eq!(
                    visual_cx.update(|_, cx| app.read(cx).global_view),
                    GlobalView::Skills
                );

                // Exercise Detail, Form, Templates, and Import views.
                visual_cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.skills_ui.open_detail(created.id.clone());
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();

                visual_cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.skills_ui.open_edit(&created);
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();

                visual_cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.skills_ui.open_templates();
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();

                visual_cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.skills_ui.open_import();
                        app.skills_ui.set_imported_file(
                            Some("demo".into()),
                            "# Demo Skill\n\nFollow the demo instructions.".into(),
                        );
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
            }
        }
    }
}
