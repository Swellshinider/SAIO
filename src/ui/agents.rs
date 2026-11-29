//! Settings → Agents: the project's agent profiles. A list, a read-only detail
//! with the version history, and one form for create, edit and duplicate. The detail
//! and the form share their sections, so reading a profile looks like editing it.

use eframe::egui;

use super::{Ctx, error_text, widgets};
use crate::error::Result;
use crate::model::{
    AgentInput, AgentLimits, AgentPermissions, AgentProfile, Instructions, ModelPolicy,
    NetworkMode, Provider, READ_ONLY_ROLES, STANDARD_ROLES, SecretsMode, Tool,
};
use crate::providers;
use crate::theme::{self, Tone, icon};

#[derive(Default)]
enum View {
    #[default]
    List,
    Detail(String),
    /// `Some(id)` edits that profile, `None` creates one (also used to duplicate).
    Form(Option<String>),
}

#[derive(Default)]
pub struct State {
    view: View,
    form: Form,
}

/// The form's editable text and flags. `to_input` turns it into what the store saves.
struct Form {
    name: String,
    description: String,
    /// Index into `STANDARD_ROLES`; `STANDARD_ROLES.len()` means a custom role.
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
        }
    }
}

/// A new profile's starting values: the first enabled provider (else the first) and its first model.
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
    }
}

/// True when a read-only role is given permission to change anything.
fn read_only_conflict(input: &AgentInput) -> bool {
    READ_ONLY_ROLES.contains(&input.role.as_str()) && input.permissions.can_write()
}

/// `YYYY-MM-DD HH:MM` from an ISO 8601 timestamp.
fn short_date(iso: &str) -> String {
    iso.replace('T', " ").chars().take(16).collect()
}

fn provider_name(providers: &[Provider], id: &str) -> String {
    providers
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.to_owned(), |p| p.name.clone())
}

/// Names of the granted permissions, or `none` when there are none.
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

fn tr(cx: &Ctx, key: String) -> String {
    cx.t(&key).to_owned()
}

/// Catalog name of a standard role; custom roles show as typed.
fn role_label(cx: &Ctx, role: &str) -> String {
    if STANDARD_ROLES.contains(&role) {
        tr(cx, format!("agents.role.{role}"))
    } else {
        role.to_owned()
    }
}

fn copy_name(cx: &Ctx, name: &str) -> String {
    cx.locale.format("agents.copy_of", &[("name", name)])
}

/// Unwraps a load, drawing the error in place instead of toasting on every frame.
fn load<T>(ui: &mut egui::Ui, cx: &Ctx, result: Result<T>) -> Option<T> {
    result
        .map_err(|e| theme::notice(ui, Tone::Danger, &error_text(cx.locale, &e)))
        .ok()
}

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    match &state.view {
        View::List => list(state, ui, cx),
        View::Detail(id) => {
            let id = id.clone();
            detail(state, &id, ui, cx);
        }
        View::Form(edit) => {
            let edit = edit.clone();
            form(state, edit, ui, cx);
        }
    }
}

/// The text of a catalog key as an owned string, for page titles and buttons built before
/// the page closures borrow the context.
fn owned(cx: &Ctx, key: &str) -> String {
    cx.t(key).to_owned()
}

// ---- List ------------------------------------------------------------------

fn list(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let mut open = None;
    let mut create = false;
    let title = owned(cx, "settings.agents");
    let new = theme::labeled(icon::PLUS, cx.t("agents.new"));
    let cx_ref: &Ctx = cx;
    let providers = theme::page(
        ui,
        theme::PAGE_FORM,
        &title,
        None,
        |ui| {
            create = ui.add(theme::primary_button(ui, new)).clicked();
        },
        |ui| {
            let agents = load(ui, cx_ref, cx_ref.ws.store.agents())?;
            let providers = load(ui, cx_ref, cx_ref.ws.store.providers()).unwrap_or_default();
            if agents.is_empty() {
                theme::empty_state(
                    ui,
                    icon::ROBOT,
                    cx_ref.t("settings.agents"),
                    cx_ref.t("agents.empty"),
                );
            }
            theme::card_grid(ui, 320.0, &agents, |ui, agent| {
                let (_, response) = theme::selectable_card(
                    ui,
                    egui::Id::unique(("agent", &agent.id)),
                    false,
                    egui::Sense::click(),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.label(theme::semibold(&agent.name, 16.0));
                            enabled_badge(ui, cx_ref, agent.enabled);
                        });
                        ui.label(theme::muted(
                            ui,
                            format!(
                                "{} · {} / {} · v{}",
                                role_label(cx_ref, &agent.role),
                                provider_name(&providers, &agent.model_policy.provider),
                                agent.model_policy.model,
                                agent.version
                            ),
                        ));
                        if !agent.description.is_empty() {
                            ui.add(
                                egui::Label::new(theme::muted(ui, &agent.description)).truncate(),
                            );
                        }
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, &agent.name)
                });
                if response.clicked() {
                    open = Some(agent.id.clone());
                }
            });
            Some(providers)
        },
    );
    if create {
        state.form = Form::from_input(&blank_input(&providers.unwrap_or_default()));
        state.view = View::Form(None);
    } else if let Some(id) = open {
        state.view = View::Detail(id);
    }
}

fn enabled_badge(ui: &mut egui::Ui, cx: &Ctx, enabled: bool) {
    let (tone, key) = if enabled {
        (Tone::Success, "common.enabled")
    } else {
        (Tone::Neutral, "common.disabled")
    };
    theme::badge(ui, tone, cx.t(key));
}

// ---- Detail ----------------------------------------------------------------

enum Action {
    Back,
    Edit,
    Toggle,
    Duplicate,
}

/// The ghost "Back" button that leads every detail page.
fn back_button(ui: &mut egui::Ui, cx: &Ctx) -> bool {
    ui.add(theme::ghost_button(theme::labeled(
        icon::ARROW_LEFT,
        cx.t("common.back"),
    )))
    .clicked()
}

fn detail(state: &mut State, id: &str, ui: &mut egui::Ui, cx: &mut Ctx) {
    let agent = match cx.ws.store.agent(id) {
        Ok(agent) => agent,
        Err(e) => {
            let (title, text) = (owned(cx, "settings.agents"), error_text(cx.locale, &e));
            let mut back = false;
            let cx_ref: &Ctx = cx;
            theme::page(
                ui,
                theme::PAGE_FORM,
                &title,
                None,
                |_| {},
                |ui| {
                    back = back_button(ui, cx_ref);
                    theme::notice(ui, Tone::Danger, &text);
                },
            );
            if back {
                state.view = View::List;
            }
            return;
        }
    };
    let (mut action, mut back) = (None, false);
    let subtitle = format!(
        "{} · v{} · {}",
        role_label(cx, &agent.role),
        agent.version,
        cx.locale.format(
            "agents.updated",
            &[("date", &short_date(&agent.updated_at))]
        )
    );
    let (edit, duplicate) = (owned(cx, "common.edit"), owned(cx, "agents.duplicate"));
    let toggle = owned(
        cx,
        if agent.enabled {
            "agents.disable"
        } else {
            "agents.enable"
        },
    );
    let cx_ref: &Ctx = cx;
    theme::page(
        ui,
        theme::PAGE_FORM,
        &agent.name,
        Some(&subtitle),
        |ui| {
            // Laid out right to left: the first button added is the rightmost.
            if ui.add(theme::secondary_button(edit)).clicked() {
                action = Some(Action::Edit);
            }
            if ui.add(theme::secondary_button(duplicate)).clicked() {
                action = Some(Action::Duplicate);
            }
            if ui.add(theme::secondary_button(toggle)).clicked() {
                action = Some(Action::Toggle);
            }
        },
        |ui| {
            ui.horizontal(|ui| {
                back = back_button(ui, cx_ref);
                enabled_badge(ui, cx_ref, agent.enabled);
            });
            let providers = load(ui, cx_ref, cx_ref.ws.store.providers()).unwrap_or_default();
            let tools = load(ui, cx_ref, cx_ref.ws.store.tool_policy())
                .map(|p| p.tools)
                .unwrap_or_default();
            detail_sections(ui, cx_ref, &agent, &providers, &tools);
        },
    );
    match if back { Some(Action::Back) } else { action } {
        Some(Action::Edit) => {
            state.form = Form::from_input(&AgentInput::from_profile(&agent));
            state.view = View::Form(Some(agent.id));
        }
        Some(Action::Duplicate) => {
            let mut input = AgentInput::from_profile(&agent);
            input.name = copy_name(cx, &agent.name);
            state.form = Form::from_input(&input);
            state.view = View::Form(None);
        }
        Some(Action::Toggle) => {
            if cx
                .handle(cx.ws.store.set_agent_enabled(&agent.id, !agent.enabled))
                .is_some()
            {
                cx.ok("common.saved");
            }
        }
        Some(Action::Back) => state.view = View::List,
        None => {}
    }
}

/// The text of an optional value, or `none`.
fn or_none(cx: &Ctx, text: &str) -> String {
    if text.is_empty() {
        owned(cx, "common.none")
    } else {
        text.to_owned()
    }
}

/// A muted caption and a block of text under it, for values too long for a grid cell.
fn text_block(ui: &mut egui::Ui, caption: &str, text: &str, monospace: bool) {
    ui.add_space(8.0);
    ui.label(theme::muted(ui, caption));
    if monospace {
        ui.label(egui::RichText::new(text).monospace());
    } else {
        ui.label(text);
    }
}

/// Below this width the two columns of the detail and the form stack.
const SPLIT_WIDTH: f32 = 1000.0;

/// Draws the profile's sections: the same ones the form edits. Identity and model on the
/// left, permissions and limits on the right, then the long ones across the width.
fn detail_sections(
    ui: &mut egui::Ui,
    cx: &Ctx,
    agent: &AgentProfile,
    providers: &[Provider],
    tools: &[Tool],
) {
    theme::split(ui, SPLIT_WIDTH, |ui, column| {
        if column == 0 {
            identity_view(ui, cx, agent);
            model_view(ui, cx, agent, providers);
        } else {
            permissions_view(ui, cx, agent, tools);
            limits_view(ui, cx, agent);
        }
    });
    instructions_view(ui, cx, agent);
    theme::split(ui, SPLIT_WIDTH, |ui, column| {
        if column == 0 {
            schema_view(ui, cx, agent);
        } else {
            versions_view(ui, cx, agent);
        }
    });
}

fn identity_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile) {
    theme::section(ui, cx.t("agents.identity"), None, |ui| {
        theme::kv_grid(
            ui,
            "agents_identity",
            &[
                (cx.t("agents.name"), agent.name.clone()),
                (cx.t("agents.role"), role_label(cx, &agent.role)),
                (cx.t("agents.description"), or_none(cx, &agent.description)),
            ],
        );
    });
}

fn model_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile, providers: &[Provider]) {
    let policy = &agent.model_policy;
    theme::section(ui, cx.t("agents.model_policy"), None, |ui| {
        theme::kv_grid(
            ui,
            "agents_model",
            &[
                (
                    cx.t("agents.provider"),
                    provider_name(providers, &policy.provider),
                ),
                (cx.t("agents.model"), policy.model.clone()),
                (
                    cx.t("agents.fallbacks"),
                    or_none(cx, &policy.fallbacks.join(", ")),
                ),
            ],
        );
    });
}

fn instructions_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile) {
    theme::section(ui, cx.t("agents.instructions"), None, |ui| {
        theme::kv_grid(
            ui,
            "agents_instr",
            &[(cx.t("agents.preset"), agent.instructions.preset.clone())],
        );
        let custom = or_none(cx, agent.instructions.custom.as_deref().unwrap_or_default());
        text_block(ui, cx.t("agents.custom_instructions"), &custom, false);
    });
}

fn permissions_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile, tools: &[Tool]) {
    let perms = &agent.permissions;
    theme::section(ui, cx.t("agents.permissions"), None, |ui| {
        let none = cx.t("common.none");
        let fs = &perms.filesystem;
        let yes_no = if perms.shell_execute {
            cx.t("agents.allowed")
        } else {
            cx.t("agents.denied")
        };
        theme::kv_grid(
            ui,
            "agents_perms",
            &[
                (
                    cx.t("agents.filesystem"),
                    granted(
                        &[
                            (fs.read, cx.t("agents.read")),
                            (fs.write, cx.t("agents.write")),
                            (fs.delete, cx.t("agents.delete")),
                        ],
                        none,
                    ),
                ),
                (
                    cx.t("agents.paths"),
                    or_none(cx, &fs.allowed_paths.join(", ")),
                ),
                (cx.t("agents.shell"), yes_no.to_owned()),
                (cx.t("agents.tools"), tool_names(cx, perms, tools)),
                (
                    cx.t("agents.git"),
                    granted(
                        &[
                            (perms.git.read, cx.t("agents.read")),
                            (perms.git.commit, cx.t("agents.commit")),
                            (perms.git.push, cx.t("agents.push")),
                        ],
                        none,
                    ),
                ),
                (
                    cx.t("agents.network"),
                    tr(cx, format!("network.{}", perms.network.key())),
                ),
                (
                    cx.t("agents.secrets"),
                    tr(cx, format!("agents.secrets.{}", perms.secrets.key())),
                ),
                (
                    cx.t("agents.can_ask"),
                    cx.t(if perms.can_ask {
                        "agents.allowed"
                    } else {
                        "agents.denied"
                    })
                    .to_owned(),
                ),
            ],
        );
    });
}

fn limits_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile) {
    let limits = &agent.limits;
    theme::section(ui, cx.t("agents.limits"), None, |ui| {
        let seconds = limits.max_runtime_seconds.to_string();
        theme::kv_grid(
            ui,
            "agents_limits",
            &[
                (cx.t("agents.max_turns"), limits.max_turns.to_string()),
                (
                    cx.t("agents.max_runtime"),
                    cx.locale.format("agents.seconds", &[("count", &seconds)]),
                ),
                (
                    cx.t("agents.max_tool_calls"),
                    limits.max_tool_calls.to_string(),
                ),
                (
                    cx.t("agents.max_instances"),
                    limits.max_instances.to_string(),
                ),
            ],
        );
    });
}

fn schema_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile) {
    theme::section(ui, cx.t("agents.output_schema"), None, |ui| {
        let schema = or_none(cx, &agent.output_schema);
        ui.label(egui::RichText::new(schema).monospace());
    });
}

fn versions_view(ui: &mut egui::Ui, cx: &Ctx, agent: &AgentProfile) {
    theme::section(ui, cx.t("agents.versions"), None, |ui| {
        egui::Grid::new("agents_versions")
            .num_columns(4)
            .striped(true)
            .spacing([24.0, 8.0])
            .show(ui, |ui| {
                for v in agent.versions.iter().rev() {
                    ui.label(format!("v{}", v.version));
                    ui.label(theme::muted(ui, short_date(&v.created_at)));
                    ui.label(&v.actor);
                    ui.label(tr(cx, format!("agents.change.{}", v.change.key())));
                    ui.end_row();
                }
            });
    });
}

// ---- Form ------------------------------------------------------------------

fn form(state: &mut State, edit: Option<String>, ui: &mut egui::Ui, cx: &mut Ctx) {
    let title = owned(
        cx,
        if edit.is_some() {
            "agents.edit_title"
        } else {
            "agents.new"
        },
    );
    let subtitle = edit.is_some().then(|| owned(cx, "agents.versions_note"));
    let (save_label, cancel_label) = (owned(cx, "common.save"), owned(cx, "common.cancel"));
    let (mut save, mut cancel) = (false, false);
    let cx_ref: &Ctx = cx;
    let f = &mut state.form;
    theme::page(
        ui,
        theme::PAGE_FORM,
        &title,
        subtitle.as_deref(),
        |ui| {
            // Laid out right to left: the primary action first, so it reads Cancel, Save.
            save = ui.add(theme::primary_button(ui, save_label)).clicked();
            cancel = ui.add(theme::secondary_button(cancel_label)).clicked();
        },
        |ui| {
            let providers = load(ui, cx_ref, cx_ref.ws.store.providers()).unwrap_or_default();
            let tools = load(ui, cx_ref, cx_ref.ws.store.tool_policy())
                .map(|p| p.tools)
                .unwrap_or_default();
            form_sections(ui, cx_ref, f, &providers, &tools);
        },
    );
    if save {
        let input = state.form.to_input();
        let result = match &edit {
            Some(id) => cx.ws.store.update_agent(id, input),
            None => cx.ws.store.create_agent(input),
        };
        if let Some(agent) = cx.handle(result) {
            cx.ok("common.saved");
            state.view = View::Detail(agent.id);
        }
    } else if cancel {
        state.view = edit.map_or(View::List, View::Detail);
    }
}

/// The editable sections, in the arrangement and with the titles of `detail_sections`.
fn form_sections(
    ui: &mut egui::Ui,
    cx: &Ctx,
    f: &mut Form,
    providers: &[Provider],
    tools: &[Tool],
) {
    theme::split(ui, SPLIT_WIDTH, |ui, column| {
        if column == 0 {
            identity_form(ui, cx, f);
            model_form(ui, cx, f, providers);
        } else {
            permissions_section(ui, cx, f, tools);
            limits_form(ui, cx, f);
        }
    });
    instructions_form(ui, cx, f);
    schema_form(ui, cx, f);
}

fn identity_form(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form) {
    theme::section(ui, cx.t("agents.identity"), None, |ui| {
        widgets::text_field(ui, cx.t("agents.name"), &mut f.name);
        let mut roles: Vec<(usize, String)> = STANDARD_ROLES
            .iter()
            .enumerate()
            .map(|(i, r)| (i, tr(cx, format!("agents.role.{r}"))))
            .collect();
        roles.push((STANDARD_ROLES.len(), cx.t("agents.role_custom").to_owned()));
        let roles: Vec<(usize, &str)> = roles.iter().map(|(i, s)| (*i, s.as_str())).collect();
        widgets::select(ui, cx.t("agents.role"), "agents_role", &mut f.role, &roles);
        if f.role == STANDARD_ROLES.len() {
            widgets::text_field(ui, cx.t("agents.role_custom_name"), &mut f.custom_role);
        }
        widgets::text_area(ui, cx.t("agents.description"), &mut f.description, 2);
    });
}

fn model_form(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form, providers: &[Provider]) {
    theme::section(ui, cx.t("agents.model_policy"), None, |ui| {
        let name = ui.label(cx.t("agents.provider"));
        let options: Vec<(String, String)> = providers
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        widgets::pick_id(
            ui,
            "agents_provider",
            &mut f.provider,
            &options,
            cx.t("common.none"),
        )
        .labelled_by(name.id);
        widgets::text_field(ui, cx.t("agents.model"), &mut f.model);
        let suggestions = providers::models_for(&f.provider);
        if !suggestions.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted(ui, cx.t("agents.suggestions")));
                for m in suggestions {
                    if ui.small_button(m.name).clicked() {
                        f.model = m.name.to_owned();
                    }
                }
            });
        }
        widgets::lines_field(ui, cx.t("agents.fallbacks"), &mut f.fallbacks);
    });
}

fn instructions_form(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form) {
    theme::section(ui, cx.t("agents.instructions"), None, |ui| {
        widgets::text_field(ui, cx.t("agents.preset"), &mut f.preset);
        ui.label(theme::muted(ui, cx.t("agents.preset_hint")).small());
        widgets::text_area(
            ui,
            cx.t("agents.custom_instructions"),
            &mut f.instructions,
            14,
        );
    });
}

fn limits_form(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form) {
    theme::section(ui, cx.t("agents.limits"), None, |ui| {
        let limits = &mut f.limits;
        egui::Grid::new("agents_limits_form")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                widgets::int_field(
                    ui,
                    cx.t("agents.max_turns"),
                    &mut limits.max_turns,
                    1..=1_000_000,
                );
                ui.end_row();
                widgets::int_field(
                    ui,
                    cx.t("agents.max_runtime"),
                    &mut limits.max_runtime_seconds,
                    1..=1_000_000,
                );
                ui.end_row();
                widgets::int_field(
                    ui,
                    cx.t("agents.max_tool_calls"),
                    &mut limits.max_tool_calls,
                    1..=1_000_000,
                );
                ui.end_row();
                widgets::int_field(
                    ui,
                    cx.t("agents.max_instances"),
                    &mut limits.max_instances,
                    1..=1_000_000,
                );
                ui.end_row();
            });
    });
}

fn schema_form(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form) {
    theme::section(ui, cx.t("agents.output_schema"), None, |ui| {
        widgets::text_area(ui, cx.t("agents.schema"), &mut f.schema, 8);
    });
}

/// The names of the tools the profile lists, a disabled one marked, or "None".
fn tool_names(cx: &Ctx, perms: &AgentPermissions, tools: &[Tool]) -> String {
    let names: Vec<String> = tools
        .iter()
        .filter(|t| perms.tools.contains(&t.id))
        .map(|t| {
            if t.enabled {
                t.name.clone()
            } else {
                format!("{} ({})", t.name, cx.t("agents.tool_disabled"))
            }
        })
        .collect();
    or_none(cx, &names.join(", "))
}

fn permissions_section(ui: &mut egui::Ui, cx: &Ctx, f: &mut Form, tools: &[Tool]) {
    theme::section(ui, cx.t("agents.permissions"), None, |ui| {
        let p = &mut f.permissions;
        egui::Grid::new("agents_switches")
            .num_columns(2)
            .spacing([24.0, 10.0])
            .show(ui, |ui| {
                theme::switch(ui, cx.t("agents.fs_read"), &mut p.filesystem.read);
                theme::switch(ui, cx.t("agents.fs_write"), &mut p.filesystem.write);
                ui.end_row();
                theme::switch(ui, cx.t("agents.fs_delete"), &mut p.filesystem.delete);
                theme::switch(ui, cx.t("agents.shell_run"), &mut p.shell_execute);
                ui.end_row();
                theme::switch(ui, cx.t("agents.git_read"), &mut p.git.read);
                theme::switch(ui, cx.t("agents.git_commit"), &mut p.git.commit);
                ui.end_row();
                theme::switch(ui, cx.t("agents.git_push"), &mut p.git.push);
                theme::switch(ui, cx.t("agents.can_ask"), &mut p.can_ask);
                ui.end_row();
            });
        ui.add_space(4.0);
        widgets::tool_picker(ui, cx, tools, &mut f.permissions.tools);
        widgets::lines_field(ui, cx.t("agents.paths_hint"), &mut f.paths);
        let modes: Vec<(NetworkMode, String)> = NetworkMode::ALL
            .iter()
            .map(|m| (*m, tr(cx, format!("network.{}", m.key()))))
            .collect();
        let modes: Vec<(NetworkMode, &str)> = modes.iter().map(|(m, s)| (*m, s.as_str())).collect();
        widgets::select(
            ui,
            cx.t("agents.network"),
            "agents_net",
            &mut f.permissions.network,
            &modes,
        );
        let secrets: Vec<(SecretsMode, String)> = SecretsMode::ALL
            .iter()
            .map(|m| (*m, tr(cx, format!("agents.secrets.{}", m.key()))))
            .collect();
        let secrets: Vec<(SecretsMode, &str)> =
            secrets.iter().map(|(m, s)| (*m, s.as_str())).collect();
        widgets::select(
            ui,
            cx.t("agents.secrets"),
            "agents_sec",
            &mut f.permissions.secrets,
            &secrets,
        );
        if read_only_conflict(&f.to_input()) {
            ui.add_space(4.0);
            theme::notice(ui, Tone::Warning, cx.t("agents.read_only_warning"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::model::AgentChange;
    use crate::project::{
        self,
        tests::{Scratch, plain},
    };
    use crate::store::tests::agent_input;
    use crate::ui::Toasts;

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
    fn tool_names_mark_a_disabled_tool_and_say_none_for_no_tool() {
        let ws_dir = Scratch::new("agents-tool-names");
        let ws = project::create(&ws_dir.0, plain("Demo")).unwrap();
        let mut toasts = Toasts::default();
        let cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };
        let tool = |id: &str, enabled| Tool {
            id: id.into(),
            name: id.to_uppercase(),
            description: String::new(),
            command: "git status".into(),
            enabled,
        };
        let tools = [tool("a", true), tool("b", false), tool("c", true)];
        let mut permissions = AgentPermissions::read_only();
        assert_eq!(tool_names(&cx, &permissions, &tools), "None");
        permissions.tools = vec!["a".into(), "b".into(), "zz".into()];
        assert_eq!(tool_names(&cx, &permissions, &tools), "A, B (disabled)");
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
        let mut toasts = Toasts::default();
        let cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };
        let mut input = AgentInput::from_profile(&original);
        input.name = copy_name(&cx, &original.name);
        assert_eq!(input.name, "Copy of Reviewer");
        let copy = ws
            .store
            .create_agent(Form::from_input(&input).to_input())
            .unwrap();
        assert_ne!(copy.id, original.id);
        assert_eq!(copy.version, 1);
        assert_eq!(ws.store.agents().unwrap().len(), 2);
    }

    #[test]
    fn screen_renders_every_view_in_every_language() {
        let dir = Scratch::new("agents-render");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let mut policy = ws.store.tool_policy().unwrap();
        policy.tools = ["Tests", "Lint"]
            .map(|name| Tool {
                id: String::new(),
                name: name.into(),
                description: String::new(),
                command: format!("cargo {}", name.to_lowercase()),
                enabled: name == "Tests",
            })
            .to_vec();
        let policy = ws.store.save_tool_policy(&policy).unwrap();
        let mut input = sample();
        input.permissions.tools = policy.tools.iter().map(|t| t.id.clone()).collect();
        let agent = ws.store.create_agent(input).unwrap();
        ws.store.set_agent_enabled(&agent.id, false).unwrap();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut toasts = Toasts::default();
        let mut state = State::default();
        for locale in Locale::ALL {
            let views = [
                View::List,
                View::Detail(agent.id.clone()),
                View::Detail("missing".into()),
                View::Form(None),
                View::Form(Some(agent.id.clone())),
            ];
            for view in views {
                state.view = view;
                state.form = Form::from_input(&AgentInput::from_profile(&agent));
                state.form.permissions.filesystem.write = true;
                let mut cx = Ctx {
                    ws: &ws,
                    locale,
                    toasts: &mut toasts,
                    root: std::path::Path::new(""),
                    runner: None,
                };
                // Wide enough for two columns, and narrow enough that they stack.
                for width in [1200.0, 600.0] {
                    for _ in 0..2 {
                        let input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.0),
                            )),
                            ..Default::default()
                        };
                        let mut output = ctx.run_ui(input, |ui| show(&mut state, ui, &mut cx));
                        output.textures_delta.clear();
                    }
                }
            }
        }
        assert!(toasts.is_empty());
    }

    /// Every section card drawn into `shape`, at its final place.
    fn cards(shape: &egui::epaint::Shape, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::epaint::Shape::Rect(r)
                if r.corner_radius == egui::CornerRadius::same(theme::CARD_RADIUS) =>
            {
                out.push(r.rect)
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|s| cards(s, out)),
            _ => {}
        }
    }

    #[test]
    fn sections_stay_on_screen_and_apart_at_every_width() {
        let dir = Scratch::new("agents-widths");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let mut policy = ws.store.tool_policy().unwrap();
        policy.tools = ["Tests", "Lint"]
            .map(|name| Tool {
                id: String::new(),
                name: name.into(),
                description: String::new(),
                command: format!("cargo {}", name.to_lowercase()),
                enabled: true,
            })
            .to_vec();
        let policy = ws.store.save_tool_policy(&policy).unwrap();
        let mut input = sample();
        input.permissions.tools = policy.tools.iter().map(|t| t.id.clone()).collect();
        let agent = ws.store.create_agent(input).unwrap();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut toasts = Toasts::default();
        let mut state = State::default();
        for locale in Locale::ALL {
            for width in [500.0, 760.0, 900.0, 1000.0, 1100.0, 1400.0, 1800.0] {
                for view in [
                    View::Detail(agent.id.clone()),
                    View::Form(Some(agent.id.clone())),
                ] {
                    state.view = view;
                    state.form = Form::from_input(&AgentInput::from_profile(&agent));
                    let mut cx = Ctx {
                        ws: &ws,
                        locale,
                        toasts: &mut toasts,
                        root: std::path::Path::new(""),
                        runner: None,
                    };
                    let mut found = Vec::new();
                    for _ in 0..2 {
                        let input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.0),
                            )),
                            ..Default::default()
                        };
                        let mut output = ctx.run_ui(input, |ui| show(&mut state, ui, &mut cx));
                        output.textures_delta.clear();
                        found.clear();
                        for clipped in &output.shapes {
                            cards(&clipped.shape, &mut found);
                        }
                    }
                    assert!(!found.is_empty(), "no sections at {width}");
                    for (i, a) in found.iter().enumerate() {
                        assert!(
                            a.left() >= 0.0 && a.right() <= width,
                            "{a:?} at {width} form={}",
                            matches!(state.view, View::Form(_))
                        );
                        for b in &found[i + 1..] {
                            assert!(!a.intersects(*b), "{a:?} overlaps {b:?} at {width}");
                        }
                    }
                }
            }
        }
    }
}
