//! Settings → Agents: the project's agent profiles. A list, a read-only detail
//! with the version history, and one form for create, edit and duplicate.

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
    READ_ONLY_ROLES, STANDARD_ROLES, SecretsMode, Tool,
};
use crate::providers;
use crate::theme::{self, Tone};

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
    limits: AgentLimits,
    schema: String,
    skill_ids: Vec<String>,
    excluded_skill_ids: Vec<String>,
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
            limits: input.limits.clone(),
            schema: input.output_schema.clone(),
            skill_ids: input.skill_ids.clone(),
            excluded_skill_ids: input.excluded_skill_ids.clone(),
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
    }
}

fn read_only_conflict(input: &AgentInput) -> bool {
    READ_ONLY_ROLES.contains(&input.role.as_str()) && input.permissions.can_write()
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

// ---- List ------------------------------------------------------------------

fn render_list(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let providers_res = app.providers();
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };
    let agents_res = ws.store.agents();
    let providers_for_new = providers_res.as_ref().ok().cloned().unwrap_or_default();

    let r_new = root.clone();
    let action_btn = Button::new("agents-new")
        .primary()
        .small()
        .icon(theme::icon::PLUS)
        .label(locale.text("agents.new").to_owned())
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = app.entry_index(&r_new) {
                app.projects[i].screens.agents.open_new(&providers_for_new);
                cx.notify();
            }
        }))
        .into_any_element();

    let body: AnyElement = match agents_res {
        Err(e) => theme::notice(Tone::Danger, error_text(locale, &e), cx).into_any_element(),
        Ok(agents) => {
            let providers = providers_res.unwrap_or_default();
            if agents.is_empty() {
                theme::empty_state(
                    theme::icon::ROBOT,
                    locale.text("settings.agents").to_owned(),
                    locale.text("agents.empty").to_owned(),
                    None,
                    cx,
                )
                .into_any_element()
            } else {
                let avail: f32 = window.viewport_size().width.into();
                let cols = theme::grid_columns((avail - 320.0).max(320.0), 320.0, 14.0);
                let mut rows = v_flex().w_full().gap(px(14.0));
                for chunk in agents.chunks(cols) {
                    let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                    for agent in chunk {
                        let aid = agent.id.clone();
                        let r_open = root.clone();
                        let meta = format!(
                            "{} · {} / {} · v{}",
                            role_label(locale, &agent.role),
                            provider_name(&providers, &agent.model_policy.provider),
                            agent.model_policy.model,
                            agent.version
                        );
                        row = row.child(
                            v_flex()
                                .id(SharedString::from(format!("agent-card-{}", agent.id)))
                                .flex_1()
                                .min_w_0()
                                .p(px(16.0))
                                .rounded(px(theme::CARD_RADIUS))
                                .bg(s.surface)
                                .border_1()
                                .border_color(s.border)
                                .hover(|st| st.bg(s.elevated).border_color(s.border_strong))
                                .cursor_pointer()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_open) {
                                        app.projects[i].screens.agents.view =
                                            View::Detail(aid.clone());
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(15.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .truncate()
                                                .child(agent.name.clone()),
                                        )
                                        .child(enabled_badge(locale, agent.enabled, cx)),
                                )
                                .child(div().text_xs().text_color(s.muted).truncate().child(meta))
                                .when(!agent.description.is_empty(), |card| {
                                    card.child(
                                        div()
                                            .text_sm()
                                            .text_color(s.secondary)
                                            .truncate()
                                            .child(agent.description.clone()),
                                    )
                                }),
                        );
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(div().flex_1());
                    }
                    rows = rows.child(row);
                }
                rows.into_any_element()
            }
        }
    };

    theme::page(
        locale.text("settings.agents").to_owned(),
        None,
        Some(action_btn),
        body,
        cx,
    )
    .into_any_element()
}

// ---- Detail ----------------------------------------------------------------

fn render_detail(
    app: &mut SaioApp,
    index: usize,
    id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };

    let agent = match ws.store.agent(id) {
        Ok(agent) => agent,
        Err(e) => {
            let r_back = root.clone();
            return theme::page(
                locale.text("settings.agents").to_owned(),
                None,
                None,
                v_flex()
                    .w_full()
                    .gap(px(12.0))
                    .child(
                        Button::new("agent-missing-back")
                            .ghost()
                            .small()
                            .icon(theme::icon::ARROW_LEFT)
                            .label(locale.text("common.back").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_back) {
                                    app.projects[i].screens.agents.view = View::List;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(theme::notice(Tone::Danger, error_text(locale, &e), cx)),
                cx,
            )
            .into_any_element();
        }
    };

    let providers = app.providers().unwrap_or_default();
    let tools = ws.store.tool_policy().map(|p| p.tools).unwrap_or_default();

    let subtitle = format!(
        "{} · v{} · {}",
        role_label(locale, &agent.role),
        agent.version,
        locale.format(
            "agents.updated",
            &[("date", &short_date(&agent.updated_at))]
        )
    );

    let r_back = root.clone();
    let r_toggle = root.clone();
    let r_dup = root.clone();
    let r_edit = root.clone();
    let agent_toggle_id = agent.id.clone();
    let next_enabled = !agent.enabled;
    let agent_for_dup = agent.clone();
    let agent_for_edit = agent.clone();

    let actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("agent-toggle")
                .secondary()
                .small()
                .label(
                    locale
                        .text(if agent.enabled {
                            "agents.disable"
                        } else {
                            "agents.enable"
                        })
                        .to_owned(),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let Some(i) = app.entry_index(&r_toggle) else {
                        return;
                    };
                    let ProjectEntry {
                        mode: Mode::Project(ws),
                        ..
                    } = &app.projects[i]
                    else {
                        return;
                    };
                    match ws.store.set_agent_enabled(&agent_toggle_id, next_enabled) {
                        Ok(_) => {
                            app.toasts
                                .push(app.locale.text("common.saved"), Tone::Success);
                            app.projects[i].screens.threads.refresh();
                        }
                        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
                    }
                    cx.notify();
                })),
        )
        .child(
            Button::new("agent-duplicate")
                .secondary()
                .small()
                .icon(theme::icon::COPY)
                .label(locale.text("agents.duplicate").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_dup) {
                        let mut input = AgentInput::from_profile(&agent_for_dup);
                        input.name = copy_name(app.locale, &agent_for_dup.name);
                        app.projects[i].screens.agents.form = Form::from_input(&input);
                        app.projects[i].screens.agents.view = View::Form(None);
                        app.projects[i].screens.agents.inputs = None;
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("agent-edit")
                .primary()
                .small()
                .label(locale.text("common.edit").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_edit) {
                        app.projects[i].screens.agents.form =
                            Form::from_input(&AgentInput::from_profile(&agent_for_edit));
                        app.projects[i].screens.agents.view =
                            View::Form(Some(agent_for_edit.id.clone()));
                        app.projects[i].screens.agents.inputs = None;
                        cx.notify();
                    }
                })),
        )
        .into_any_element();

    let viewport_w: f32 = window.viewport_size().width.into();
    let wide = viewport_w >= SPLIT_WIDTH;
    let none = locale.text("common.none");
    let perms = &agent.permissions;
    let fs = &perms.filesystem;

    let identity_card = theme::section(
        locale.text("agents.identity").to_owned(),
        None,
        theme::kv_grid(
            &[
                (locale.text("agents.name"), agent.name.clone()),
                (locale.text("agents.role"), role_label(locale, &agent.role)),
                (
                    locale.text("agents.description"),
                    or_none(locale, &agent.description),
                ),
            ],
            cx,
        ),
        cx,
    );

    let model_card = theme::section(
        locale.text("agents.model_policy").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.provider"),
                    provider_name(&providers, &agent.model_policy.provider),
                ),
                (
                    locale.text("agents.model"),
                    agent.model_policy.model.clone(),
                ),
                (
                    locale.text("agents.fallbacks"),
                    or_none(locale, &agent.model_policy.fallbacks.join(", ")),
                ),
            ],
            cx,
        ),
        cx,
    );

    let perms_card = theme::section(
        locale.text("agents.permissions").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.filesystem"),
                    granted(
                        &[
                            (fs.read, locale.text("agents.read")),
                            (fs.write, locale.text("agents.write")),
                            (fs.delete, locale.text("agents.delete")),
                        ],
                        none,
                    ),
                ),
                (
                    locale.text("agents.paths"),
                    or_none(locale, &fs.allowed_paths.join(", ")),
                ),
                (
                    locale.text("agents.shell"),
                    locale
                        .text(if perms.shell_execute {
                            "agents.allowed"
                        } else {
                            "agents.denied"
                        })
                        .to_owned(),
                ),
                (
                    locale.text("agents.tools"),
                    tool_names(locale, perms, &tools),
                ),
                (
                    locale.text("agents.git"),
                    granted(
                        &[
                            (perms.git.read, locale.text("agents.read")),
                            (perms.git.commit, locale.text("agents.commit")),
                            (perms.git.push, locale.text("agents.push")),
                        ],
                        none,
                    ),
                ),
                (
                    locale.text("agents.network"),
                    locale
                        .text(&format!("network.{}", perms.network.key()))
                        .to_owned(),
                ),
                (
                    locale.text("agents.secrets"),
                    locale
                        .text(&format!("agents.secrets.{}", perms.secrets.key()))
                        .to_owned(),
                ),
                (
                    locale.text("agents.can_ask"),
                    locale
                        .text(if perms.can_ask {
                            "agents.allowed"
                        } else {
                            "agents.denied"
                        })
                        .to_owned(),
                ),
            ],
            cx,
        ),
        cx,
    );

    let seconds = agent.limits.max_runtime_seconds.to_string();
    let limits_card = theme::section(
        locale.text("agents.limits").to_owned(),
        None,
        theme::kv_grid(
            &[
                (
                    locale.text("agents.max_turns"),
                    agent.limits.max_turns.to_string(),
                ),
                (
                    locale.text("agents.max_runtime"),
                    locale.format("agents.seconds", &[("count", &seconds)]),
                ),
                (
                    locale.text("agents.max_tool_calls"),
                    agent.limits.max_tool_calls.to_string(),
                ),
                (
                    locale.text("agents.max_instances"),
                    agent.limits.max_instances.to_string(),
                ),
            ],
            cx,
        ),
        cx,
    );

    let instructions_card = theme::section(
        locale.text("agents.instructions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(theme::kv_grid(
                &[(
                    locale.text("agents.preset"),
                    agent.instructions.preset.clone(),
                )],
                cx,
            ))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(locale.text("agents.custom_instructions").to_owned()),
                    )
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .text_sm()
                            .text_color(s.text)
                            .child(or_none(
                                locale,
                                agent.instructions.custom.as_deref().unwrap_or_default(),
                            )),
                    ),
            ),
        cx,
    );

    let all_skills = app.skills().unwrap_or_default();
    let skill_budget = app.skill_budget();
    let overhead = crate::skills::profile_prompt_overhead(&agent, &all_skills, None);
    let target = skill_budget.target_tokens_per_agent.max(1);
    let bar_denom = (target.max(overhead.skills_tokens) as f32).max(1.0);
    let skill_segments: Vec<(f32, Hsla)> = overhead
        .resolved
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.estimated_tokens as f32 / bar_denom,
                theme::segment_color(i, cx),
            )
        })
        .collect();
    let skill_tone = crate::skills::budget_tone(overhead.skills_tokens, &skill_budget);

    let skills_card = theme::section(
        locale.text("agents.skills").to_owned(),
        Some(
            locale
                .format(
                    "agents.skills_overhead",
                    &[
                        (
                            "base",
                            &crate::skills::format_tokens(overhead.instructions_tokens),
                        ),
                        (
                            "skills",
                            &crate::skills::format_tokens(overhead.skills_tokens),
                        ),
                        (
                            "total",
                            &crate::skills::format_tokens(overhead.total_tokens),
                        ),
                    ],
                )
                .into(),
        ),
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(theme::badge(
                        skill_tone,
                        format!(
                            "{} / {} tok",
                            crate::skills::format_tokens(overhead.skills_tokens),
                            crate::skills::format_tokens(target)
                        ),
                        cx,
                    ))
                    .child(
                        Button::new("agent-detail-manage-skills")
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
                &skill_segments,
                7.0,
                overhead.skills_tokens > target,
                cx,
            ))
            .when(overhead.resolved.items.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text("agents.skills_none_active").to_owned()),
                )
            })
            .when(!overhead.resolved.items.is_empty(), |col| {
                col.child(v_flex().w_full().gap(px(4.0)).children(
                    overhead.resolved.items.iter().enumerate().map(|(i, sk)| {
                        h_flex()
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(theme::segment_color(i, cx))
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(s.text)
                                            .truncate()
                                            .child(sk.name.clone()),
                                    )
                                    .child(theme::chip(
                                        locale
                                            .text(&format!("skills.source.{}", sk.source.key()))
                                            .to_owned(),
                                        cx,
                                    )),
                            )
                            .child(theme::mono_chip(
                                format!(
                                    "{} tok",
                                    crate::skills::format_tokens(sk.estimated_tokens)
                                ),
                                cx,
                            ))
                    }),
                ))
            }),
        cx,
    );

    let schema_card = theme::section(
        locale.text("agents.output_schema").to_owned(),
        None,
        div()
            .p(px(10.0))
            .rounded(px(6.0))
            .bg(s.elevated)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(s.secondary)
            .child(or_none(locale, &agent.output_schema)),
        cx,
    );

    let versions_card = theme::section(
        locale.text("agents.versions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(4.0))
            .children(agent.versions.iter().rev().enumerate().map(|(i, v)| {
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
                                .text(&format!("agents.change.{}", v.change.key()))
                                .to_owned(),
                        ),
                    )
            })),
        cx,
    );

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("agent-detail-back")
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(locale.text("common.back").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_back) {
                                app.projects[i].screens.agents.view = View::List;
                                cx.notify();
                            }
                        })),
                )
                .child(enabled_badge(locale, agent.enabled, cx)),
        )
        .child(two_columns(
            wide,
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(identity_card)
                .child(model_card),
            v_flex()
                .w_full()
                .gap(px(theme::SECTION_GAP))
                .child(perms_card)
                .child(limits_card),
        ))
        .child(instructions_card)
        .child(skills_card)
        .child(two_columns(wide, schema_card, versions_card));

    theme::page(
        agent.name.clone(),
        Some(subtitle.into()),
        Some(actions),
        body,
        cx,
    )
    .into_any_element()
}

// ---- Form ------------------------------------------------------------------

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
    bind_str!(schema, schema);

    macro_rules! bind_lim {
        ($inp:expr, $field:ident, $step:expr) => {{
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
                        let next = widgets::step_u32(cur, action, $step, 1..=1_000_000);
                        app.projects[i].screens.agents.form.limits.$field = next;
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }
    bind_lim!(max_turns, max_turns, 5);
    bind_lim!(max_runtime, max_runtime_seconds, 60);
    bind_lim!(max_tool_calls, max_tool_calls, 10);
    bind_lim!(max_instances, max_instances, 1);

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
        schema,
        _subs: subs,
    });
}

fn render_form(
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
    let conflict = read_only_conflict(&f.to_input());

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
                menu = menu.item(
                    PopupMenuItem::new(p.name.clone())
                        .checked(cur_prov == p.id)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r) {
                                    app.projects[i].screens.agents.form.provider = pid.clone();
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    let suggestions = providers::models_for(&current_provider);
    let model_input_entity = inputs.model.clone();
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
                    |p: &mut AgentPermissions, v| p.shell_execute = v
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
                    "perm-git-commit",
                    "agents.git_commit",
                    perms.git.commit,
                    |p: &mut AgentPermissions, v| p.git.commit = v
                ))),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(16.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-git-push",
                    "agents.git_push",
                    perms.git.push,
                    |p: &mut AgentPermissions, v| p.git.push = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-can-ask",
                    "agents.can_ask",
                    perms.can_ask,
                    |p: &mut AgentPermissions, v| p.can_ask = v
                ))),
        );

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
            .child(tools_picker)
            .child(widgets::field(
                locale.text("agents.paths_hint").to_owned(),
                None,
                Textarea::new(&inputs.paths).h(px(72.0)),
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
            )
            .when(conflict, |col| {
                col.child(theme::notice(
                    Tone::Warning,
                    locale.text("agents.read_only_warning").to_owned(),
                    cx,
                ))
            }),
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
            ),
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
        updated_at: String::new(),
        versions: Vec::new(),
    };
    let draft_overhead = crate::skills::profile_prompt_overhead(&draft_profile, &all_skills, None);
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
                    "agents.skills_overhead",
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
                            "total",
                            &crate::skills::format_tokens(draft_overhead.total_tokens),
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

    let viewport_w: f32 = window.viewport_size().width.into();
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
        .child(schema_section);

    theme::page(title, subtitle, Some(actions), body, cx).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentChange;
    use crate::project::{
        self,
        tests::{Scratch, plain},
    };
    use crate::store::tests::agent_input;
    use core::prelude::v1::test;

    fn sample() -> AgentInput {
        let mut input = agent_input("Reviewer", "reviewer");
        input.description = "Reads code".into();
        input.model_policy.fallbacks = vec!["opus".into(), "haiku".into()];
        input.instructions.custom = Some("Be terse.\nCite files.".into());
        input.permissions.filesystem.allowed_paths = vec!["src/**".into(), "docs/**".into()];
        input
    }

    #[test]
    fn form_round_trips_the_input() {
        let mut input = sample();
        input.permissions.tools = vec!["tests-1".into(), "lint-2".into()];
        assert_eq!(Form::from_input(&input).to_input(), input);
    }

    #[test]
    fn assigning_skill_clears_stale_exclusion_after_role_change() {
        let dir = Scratch::new("agent-skill-excl");
        let ws = project::create(&dir.0, plain("Proj")).unwrap();
        let mut form = Form::from_input(&sample());
        // Exclude a role-matched skill, then switch role and explicitly assign it.
        form.set_inherited_skill("sk-review", false);
        assert_eq!(form.excluded_skill_ids, vec!["sk-review"]);

        form.role = 0; // switch role away from reviewer
        form.set_assigned_skill("sk-review", true);
        assert_eq!(form.skill_ids, vec!["sk-review"]);
        assert!(form.excluded_skill_ids.is_empty());

        let saved = ws.store.create_agent(form.to_input()).unwrap();
        assert_eq!(saved.skill_ids, vec!["sk-review"]);
        assert!(saved.excluded_skill_ids.is_empty());
    }

    #[test]
    fn tool_names_mark_a_disabled_tool_and_say_none_for_no_tool() {
        let tool = |id: &str, enabled| Tool {
            id: id.into(),
            name: id.to_uppercase(),
            description: String::new(),
            command: "git status".into(),
            enabled,
        };
        let tools = [tool("a", true), tool("b", false), tool("c", true)];
        let mut permissions = AgentPermissions::read_only();
        assert_eq!(tool_names(Locale::English, &permissions, &tools), "None");
        permissions.tools = vec!["a".into(), "b".into(), "zz".into()];
        assert_eq!(
            tool_names(Locale::English, &permissions, &tools),
            "A, B (disabled)"
        );
    }

    #[test]
    fn custom_roles_use_the_text_field() {
        let mut input = sample();
        input.role = "security_auditor".into();
        let mut form = Form::from_input(&input);
        assert_eq!(form.role, STANDARD_ROLES.len());
        assert_eq!(form.custom_role, "security_auditor");
        form.custom_role = "  auditor ".into();
        assert_eq!(form.to_input().role, "auditor");
        form.role = 0;
        assert_eq!(form.to_input().role, STANDARD_ROLES[0]);
    }

    #[test]
    fn lists_blanks_and_presets_are_cleaned() {
        let mut form = Form::from_input(&sample());
        form.fallbacks = " a \n\n b ".into();
        form.paths = "x/**\n  ".into();
        form.instructions = "  \n ".into();
        form.preset = "  ".into();
        let input = form.to_input();
        assert_eq!(input.model_policy.fallbacks, vec!["a", "b"]);
        assert_eq!(input.permissions.filesystem.allowed_paths, vec!["x/**"]);
        assert_eq!(input.instructions.custom, None);
        assert_eq!(input.instructions.preset, "reviewer");
    }

    #[test]
    fn blank_input_prefers_an_enabled_provider() {
        let mut list = providers::catalog();
        assert_eq!(blank_input(&list).model_policy.provider, "claude-code");
        list[2].enabled = true;
        let blank = blank_input(&list);
        assert_eq!(blank.model_policy.provider, "anthropic");
        assert_eq!(blank.model_policy.model, "claude-opus-5-5");
        assert_eq!(blank_input(&[]).model_policy.provider, "");
    }

    #[test]
    fn read_only_roles_with_write_access_conflict() {
        let mut input = sample();
        assert!(!read_only_conflict(&input));
        input.permissions.git.push = true;
        assert!(read_only_conflict(&input));
        input.role = "worker".into();
        assert!(!read_only_conflict(&input));
    }

    #[test]
    fn helpers_format_dates_and_permissions() {
        assert_eq!(short_date("2026-11-26T14:05:12Z"), "2026-11-26 14:05");
        assert_eq!(short_date("2026-11-26"), "2026-11-26");
        assert_eq!(
            granted(&[(true, "Read"), (false, "Write"), (true, "Delete")], "-"),
            "Read, Delete"
        );
        assert_eq!(granted(&[(false, "Read")], "-"), "-");
        let list = providers::catalog();
        assert_eq!(provider_name(&list, "codex"), "Codex");
        assert_eq!(provider_name(&list, "gone"), "gone");
    }

    #[test]
    fn enum_labels_are_translated() {
        let keys = STANDARD_ROLES
            .iter()
            .map(|r| format!("agents.role.{r}"))
            .chain(
                [
                    AgentChange::Created,
                    AgentChange::Edited,
                    AgentChange::Enabled,
                    AgentChange::Disabled,
                ]
                .map(|c| format!("agents.change.{}", c.key())),
            )
            .chain(SecretsMode::ALL.map(|m| format!("agents.secrets.{}", m.key())))
            .chain(NetworkMode::ALL.map(|m| format!("network.{}", m.key())));
        for key in keys {
            for locale in Locale::ALL {
                assert_ne!(locale.text(&key), key, "missing {key}");
            }
        }
    }

    #[test]
    fn duplicate_is_saved_as_a_new_profile() {
        let dir = Scratch::new("agents-dup");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let original = ws.store.create_agent(sample()).unwrap();
        let mut input = AgentInput::from_profile(&original);
        input.name = copy_name(Locale::English, &original.name);
        assert_eq!(input.name, "Copy of Reviewer");
        let copy = ws
            .store
            .create_agent(Form::from_input(&input).to_input())
            .unwrap();
        assert_ne!(copy.id, original.id);
        assert_eq!(copy.version, 1);
        assert_eq!(ws.store.agents().unwrap().len(), 2);
    }
}
