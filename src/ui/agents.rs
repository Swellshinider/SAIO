//! Settings → Agents: the project's agent profiles. A list, a read-only detail
//! with the version history, and one form for create, edit and duplicate.

use eframe::egui::{self, RichText};

use super::{Ctx, error_text, widgets};
use crate::error::Result;
use crate::model::{
    AgentInput, AgentLimits, AgentPermissions, AgentProfile, Instructions, ModelPolicy,
    NetworkMode, Provider, READ_ONLY_ROLES, STANDARD_ROLES, SecretsMode,
};
use crate::providers;
use crate::theme::{self, Tone};

const COLUMN: f32 = 640.0;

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
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(COLUMN);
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
        });
}

// ---- List ------------------------------------------------------------------

fn list(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let mut open = None;
    let mut create = false;
    ui.horizontal(|ui| {
        theme::heading(ui, cx.t("settings.agents"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            create = ui
                .add(theme::primary_button(ui, cx.t("agents.new")))
                .clicked();
        });
    });
    ui.add_space(8.0);
    let Some(agents) = load(ui, cx, cx.ws.store.agents()) else {
        return;
    };
    if agents.is_empty() {
        theme::notice(ui, Tone::Info, cx.t("agents.empty"));
    }
    let providers = cx.ws.store.providers().unwrap_or_default();
    for agent in &agents {
        theme::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let name = egui::Button::new(RichText::new(&agent.name).strong()).frame(false);
                if ui.add(name).clicked() {
                    open = Some(agent.id.clone());
                }
                enabled_badge(ui, cx, agent.enabled);
            });
            ui.label(theme::muted(
                ui,
                format!(
                    "{} · {} / {} · v{}",
                    role_label(cx, &agent.role),
                    provider_name(&providers, &agent.model_policy.provider),
                    agent.model_policy.model,
                    agent.version
                ),
            ));
        });
        ui.add_space(6.0);
    }
    if create {
        state.form = Form::from_input(&blank_input(&providers));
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

fn kv(ui: &mut egui::Ui, key: &str, value: impl Into<String>) {
    ui.label(theme::muted(ui, key));
    ui.label(value.into());
    ui.end_row();
}

fn section(ui: &mut egui::Ui, title: &str, id: &str, rows: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(8.0);
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong());
        ui.add_space(4.0);
        egui::Grid::new(id)
            .num_columns(2)
            .spacing([16.0, 4.0])
            .show(ui, rows);
    });
}

fn detail(state: &mut State, id: &str, ui: &mut egui::Ui, cx: &mut Ctx) {
    let mut action = None;
    if ui.button(cx.t("common.back")).clicked() {
        action = Some(Action::Back);
    }
    ui.add_space(8.0);
    if let Some(agent) = load(ui, cx, cx.ws.store.agent(id)) {
        let providers = cx.ws.store.providers().unwrap_or_default();
        action = action.or(detail_body(ui, cx, &agent, &providers));
        match action {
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
    } else if action.is_some() {
        state.view = View::List;
    }
}

/// Draws the profile and returns the action the operator picked.
fn detail_body(
    ui: &mut egui::Ui,
    cx: &Ctx,
    agent: &AgentProfile,
    providers: &[Provider],
) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        theme::heading(ui, &agent.name);
        enabled_badge(ui, cx, agent.enabled);
    });
    ui.label(theme::muted(
        ui,
        format!(
            "{} · v{} · {}",
            role_label(cx, &agent.role),
            agent.version,
            cx.locale.format(
                "agents.updated",
                &[("date", &short_date(&agent.updated_at))]
            )
        ),
    ));
    if !agent.description.is_empty() {
        ui.add_space(4.0);
        ui.label(&agent.description);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .add(theme::primary_button(ui, cx.t("common.edit")))
            .clicked()
        {
            action = Some(Action::Edit);
        }
        let toggle = if agent.enabled {
            "agents.disable"
        } else {
            "agents.enable"
        };
        if ui.button(cx.t(toggle)).clicked() {
            action = Some(Action::Toggle);
        }
        if ui.button(cx.t("agents.duplicate")).clicked() {
            action = Some(Action::Duplicate);
        }
    });

    let policy = &agent.model_policy;
    section(ui, cx.t("agents.model_policy"), "agents_model", |ui| {
        kv(
            ui,
            cx.t("agents.provider"),
            provider_name(providers, &policy.provider),
        );
        kv(ui, cx.t("agents.model"), policy.model.clone());
        let fallbacks = if policy.fallbacks.is_empty() {
            cx.t("common.none").to_owned()
        } else {
            policy.fallbacks.join(", ")
        };
        kv(ui, cx.t("agents.fallbacks"), fallbacks);
    });

    section(ui, cx.t("agents.instructions"), "agents_instr", |ui| {
        kv(ui, cx.t("agents.preset"), agent.instructions.preset.clone());
        let custom = agent
            .instructions
            .custom
            .clone()
            .unwrap_or_else(|| cx.t("common.none").to_owned());
        kv(ui, cx.t("agents.custom_instructions"), custom);
    });

    let perms = &agent.permissions;
    let (allowed, denied) = (cx.t("agents.allowed"), cx.t("agents.denied"));
    section(ui, cx.t("agents.permissions"), "agents_perms", |ui| {
        let none = cx.t("common.none");
        let fs = &perms.filesystem;
        kv(
            ui,
            cx.t("agents.filesystem"),
            granted(
                &[
                    (fs.read, cx.t("agents.read")),
                    (fs.write, cx.t("agents.write")),
                    (fs.delete, cx.t("agents.delete")),
                ],
                none,
            ),
        );
        let paths = if fs.allowed_paths.is_empty() {
            none.to_owned()
        } else {
            fs.allowed_paths.join(", ")
        };
        kv(ui, cx.t("agents.paths"), paths);
        kv(
            ui,
            cx.t("agents.shell"),
            if perms.shell_execute { allowed } else { denied },
        );
        kv(
            ui,
            cx.t("agents.git"),
            granted(
                &[
                    (perms.git.read, cx.t("agents.read")),
                    (perms.git.commit, cx.t("agents.commit")),
                    (perms.git.push, cx.t("agents.push")),
                ],
                none,
            ),
        );
        kv(
            ui,
            cx.t("agents.network"),
            tr(cx, format!("network.{}", perms.network.key())),
        );
        kv(
            ui,
            cx.t("agents.secrets"),
            tr(cx, format!("agents.secrets.{}", perms.secrets.key())),
        );
    });

    let limits = &agent.limits;
    section(ui, cx.t("agents.limits"), "agents_limits", |ui| {
        kv(ui, cx.t("agents.max_turns"), limits.max_turns.to_string());
        let seconds = limits.max_runtime_seconds.to_string();
        kv(
            ui,
            cx.t("agents.max_runtime"),
            cx.locale.format("agents.seconds", &[("count", &seconds)]),
        );
        kv(
            ui,
            cx.t("agents.max_tool_calls"),
            limits.max_tool_calls.to_string(),
        );
        kv(
            ui,
            cx.t("agents.max_instances"),
            limits.max_instances.to_string(),
        );
    });

    section(ui, cx.t("agents.output_schema"), "agents_schema", |ui| {
        let schema = if agent.output_schema.is_empty() {
            cx.t("common.none").to_owned()
        } else {
            agent.output_schema.clone()
        };
        kv(ui, cx.t("agents.schema"), schema);
    });

    ui.add_space(8.0);
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(cx.t("agents.versions")).strong());
        ui.add_space(4.0);
        egui::Grid::new("agents_versions")
            .num_columns(4)
            .spacing([16.0, 4.0])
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
    action
}

// ---- Form ------------------------------------------------------------------

fn form(state: &mut State, edit: Option<String>, ui: &mut egui::Ui, cx: &mut Ctx) {
    let providers = cx.ws.store.providers().unwrap_or_default();
    let f = &mut state.form;
    let title = if edit.is_some() {
        "agents.edit_title"
    } else {
        "agents.new"
    };
    theme::heading(ui, cx.t(title));
    if edit.is_some() {
        ui.label(theme::muted(ui, cx.t("agents.versions_note")));
    }
    ui.add_space(8.0);

    widgets::text_field(ui, cx.t("agents.name"), &mut f.name);
    widgets::text_area(ui, cx.t("agents.description"), &mut f.description, 2);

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

    ui.add_space(8.0);
    ui.label(RichText::new(cx.t("agents.model_policy")).strong());
    let name = ui.label(cx.t("agents.provider"));
    egui::ComboBox::from_id_salt("agents_provider")
        .selected_text(provider_name(&providers, &f.provider))
        .show_ui(ui, |ui| {
            for p in &providers {
                ui.selectable_value(&mut f.provider, p.id.clone(), &p.name);
            }
        })
        .response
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

    ui.add_space(8.0);
    ui.label(RichText::new(cx.t("agents.instructions")).strong());
    widgets::text_field(ui, cx.t("agents.preset"), &mut f.preset);
    ui.label(theme::muted(ui, cx.t("agents.preset_hint")));
    widgets::text_area(
        ui,
        cx.t("agents.custom_instructions"),
        &mut f.instructions,
        6,
    );

    ui.add_space(8.0);
    ui.label(RichText::new(cx.t("agents.permissions")).strong());
    let p = &mut f.permissions;
    ui.horizontal_wrapped(|ui| {
        widgets::check(ui, cx.t("agents.fs_read"), &mut p.filesystem.read);
        widgets::check(ui, cx.t("agents.fs_write"), &mut p.filesystem.write);
        widgets::check(ui, cx.t("agents.fs_delete"), &mut p.filesystem.delete);
    });
    widgets::lines_field(ui, cx.t("agents.paths_hint"), &mut f.paths);
    widgets::check(ui, cx.t("agents.shell_run"), &mut p.shell_execute);
    ui.horizontal_wrapped(|ui| {
        widgets::check(ui, cx.t("agents.git_read"), &mut p.git.read);
        widgets::check(ui, cx.t("agents.git_commit"), &mut p.git.commit);
        widgets::check(ui, cx.t("agents.git_push"), &mut p.git.push);
    });
    let modes: Vec<(NetworkMode, String)> = NetworkMode::ALL
        .iter()
        .map(|m| (*m, tr(cx, format!("network.{}", m.key()))))
        .collect();
    let modes: Vec<(NetworkMode, &str)> = modes.iter().map(|(m, s)| (*m, s.as_str())).collect();
    widgets::select(
        ui,
        cx.t("agents.network"),
        "agents_net",
        &mut p.network,
        &modes,
    );
    let secrets: Vec<(SecretsMode, String)> = SecretsMode::ALL
        .iter()
        .map(|m| (*m, tr(cx, format!("agents.secrets.{}", m.key()))))
        .collect();
    let secrets: Vec<(SecretsMode, &str)> = secrets.iter().map(|(m, s)| (*m, s.as_str())).collect();
    widgets::select(
        ui,
        cx.t("agents.secrets"),
        "agents_sec",
        &mut p.secrets,
        &secrets,
    );
    if read_only_conflict(&f.to_input()) {
        ui.add_space(4.0);
        theme::notice(ui, Tone::Warning, cx.t("agents.read_only_warning"));
    }

    ui.add_space(8.0);
    ui.label(RichText::new(cx.t("agents.limits")).strong());
    let limits = &mut f.limits;
    ui.horizontal_wrapped(|ui| {
        widgets::int_field(
            ui,
            cx.t("agents.max_turns"),
            &mut limits.max_turns,
            1..=1_000_000,
        );
        widgets::int_field(
            ui,
            cx.t("agents.max_runtime"),
            &mut limits.max_runtime_seconds,
            1..=1_000_000,
        );
        widgets::int_field(
            ui,
            cx.t("agents.max_tool_calls"),
            &mut limits.max_tool_calls,
            1..=1_000_000,
        );
        widgets::int_field(
            ui,
            cx.t("agents.max_instances"),
            &mut limits.max_instances,
            1..=1_000_000,
        );
    });
    ui.add_space(8.0);
    widgets::text_field(ui, cx.t("agents.output_schema"), &mut f.schema);

    ui.add_space(12.0);
    let mut save = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        save = ui
            .add(theme::primary_button(ui, cx.t("common.save")))
            .clicked();
        cancel = ui.button(cx.t("common.cancel")).clicked();
    });
    if save {
        let input = f.to_input();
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
        let input = sample();
        assert_eq!(Form::from_input(&input).to_input(), input);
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
        let agent = ws.store.create_agent(sample()).unwrap();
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
                for _ in 0..2 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1200.0, 800.0),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| show(&mut state, ui, &mut cx));
                    output.textures_delta.clear();
                }
            }
        }
        assert!(toasts.is_empty());
    }
}
