//! Settings → Limits and tools: the project's budget and tool policy.
//! Each form keeps a draft next to the saved value; Save writes it, Revert drops it.

use eframe::egui::{self, DragValue};

use super::{Ctx, widgets};
use crate::defaults::TOOL_EXAMPLES;
use crate::error::Error;
use crate::model::{Budget, BudgetAction, Escalation, NetworkMode, Tool, ToolPolicy};
use crate::store::Store;
use crate::theme::{self, Tone};

/// Space between the cells of a label and field grid.
const FIELD_SPACING: [f32; 2] = [24.0, 12.0];

/// The tool policy as the text fields edit it: one list entry per line.
#[derive(Clone, Debug, PartialEq)]
struct PolicyForm {
    network_mode: NetworkMode,
    allowlist: String,
    denied_paths: String,
    denied_commands: String,
    escalation_default: Escalation,
    tools: Vec<Tool>,
}

impl PolicyForm {
    fn from_policy(policy: &ToolPolicy) -> Self {
        Self {
            network_mode: policy.network_mode,
            allowlist: widgets::join(&policy.allowlist),
            denied_paths: widgets::join(&policy.denied_paths),
            denied_commands: widgets::join(&policy.denied_commands),
            escalation_default: policy.escalation_default,
            tools: policy.tools.clone(),
        }
    }

    fn to_policy(&self) -> ToolPolicy {
        ToolPolicy {
            network_mode: self.network_mode,
            allowlist: widgets::lines(&self.allowlist),
            denied_paths: widgets::lines(&self.denied_paths),
            denied_commands: widgets::lines(&self.denied_commands),
            escalation_default: self.escalation_default,
            tools: self.tools.clone(),
        }
    }
}

/// A saved value, the draft being edited and the last save error code.
struct Edit<S, D> {
    saved: S,
    draft: D,
    error: Option<&'static str>,
}

#[derive(Default)]
pub struct State {
    budget: Option<Edit<Budget, Budget>>,
    policy: Option<Edit<ToolPolicy, PolicyForm>>,
}

fn save_budget(edit: &mut Edit<Budget, Budget>, cx: &mut Ctx) {
    match cx.ws.store.save_budget(&edit.draft) {
        Ok(()) => {
            edit.saved = edit.draft.clone();
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

fn save_policy(edit: &mut Edit<ToolPolicy, PolicyForm>, cx: &mut Ctx) {
    let policy = edit.draft.to_policy();
    match cx.ws.store.save_tool_policy(&policy) {
        Ok(saved) => {
            // The store gives new tools their ids and trims what was typed.
            edit.draft = PolicyForm::from_policy(&saved);
            edit.saved = saved;
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

/// Validation errors also stay visible inline, under the form's buttons.
fn fail(slot: &mut Option<&'static str>, error: &Error, cx: &mut Ctx) {
    *slot = matches!(error, Error::Validation(_)).then(|| error.code());
    cx.fail(error);
}

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let title = cx.t("settings.policies");
    if let Err(error) = load(state, &cx.ws.store) {
        let text = super::error_text(cx.locale, &error);
        theme::page(
            ui,
            theme::PAGE_FORM,
            title,
            None,
            |_| {},
            |ui| theme::notice(ui, Tone::Danger, &text),
        );
        return;
    }
    let (Some(budget), Some(policy)) = (&mut state.budget, &mut state.policy) else {
        return;
    };
    theme::page(
        ui,
        theme::PAGE_FORM,
        title,
        None,
        |_| {},
        |ui| {
            budget_form(ui, cx, budget);
            policy_form(ui, cx, policy);
        },
    );
}

/// Reads the saved budget and policy the first time. A failure is drawn in place by the
/// caller, and the read is tried again on the next frame.
fn load(state: &mut State, store: &Store) -> Result<(), Error> {
    if state.budget.is_none() {
        let saved = store.budget()?;
        state.budget = Some(Edit {
            draft: saved.clone(),
            saved,
            error: None,
        });
    }
    if state.policy.is_none() {
        let saved = store.tool_policy()?;
        state.policy = Some(Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        });
    }
    Ok(())
}

/// Save and Revert with the unsaved marker, then the last save error. Returns `(save, revert)`.
fn buttons(ui: &mut egui::Ui, cx: &Ctx, dirty: bool, error: Option<&str>) -> (bool, bool) {
    ui.add_space(4.0);
    let labels = (
        cx.t("common.save"),
        cx.t("policies.revert"),
        cx.t("policies.unsaved"),
    );
    let clicks = theme::save_bar(ui, dirty, dirty, labels);
    if let Some(code) = error {
        ui.add_space(4.0);
        theme::notice(ui, Tone::Danger, cx.t(&format!("error.{code}")));
    }
    clicks
}

fn budget_form(ui: &mut egui::Ui, cx: &mut Ctx, edit: &mut Edit<Budget, Budget>) {
    let loc = cx.locale;
    let (save, revert) = theme::section(
        ui,
        loc.text("policies.budget.title"),
        Some(loc.text("policies.budget.hint")),
        |ui| {
            let b = &mut edit.draft;
            egui::Grid::new("policies-budget")
                .num_columns(2)
                .spacing(FIELD_SPACING)
                .show(ui, |ui| {
                    widgets::float_field(
                        ui,
                        loc.text("policies.max_cost"),
                        &mut b.max_cost_per_task,
                        0.01..=1e9,
                    );
                    ui.end_row();
                    widgets::int_field(
                        ui,
                        loc.text("policies.max_runs"),
                        &mut b.max_agent_runs,
                        1..=u32::MAX,
                    );
                    ui.end_row();
                    let label = ui.label(loc.text("policies.max_tokens"));
                    ui.add(DragValue::new(&mut b.max_total_tokens).range(1..=1_000_000_000_000u64))
                        .labelled_by(label.id);
                    ui.end_row();
                    widgets::int_field(
                        ui,
                        loc.text("policies.max_minutes"),
                        &mut b.max_runtime_minutes,
                        1..=u32::MAX,
                    );
                    ui.end_row();
                    widgets::int_field(
                        ui,
                        loc.text("policies.threshold"),
                        &mut b.warning_threshold_percent,
                        1..=100,
                    );
                    ui.end_row();
                    widgets::enum_select(
                        ui,
                        loc,
                        "policies.on_threshold",
                        &mut b.on_threshold,
                        (
                            &BudgetAction::ALL,
                            "policies.budget_action",
                            BudgetAction::key,
                        ),
                    );
                    ui.end_row();
                });
            let dirty = edit.draft != edit.saved;
            buttons(ui, cx, dirty, edit.error)
        },
    );
    if revert {
        edit.draft = edit.saved.clone();
        edit.error = None;
    } else if save {
        save_budget(edit, cx);
    }
}

/// A line under a field saying what its entries look like.
fn hint(ui: &mut egui::Ui, cx: &Ctx, key: &str) {
    ui.label(theme::muted(ui, cx.t(key)).small());
}

fn policy_form(ui: &mut egui::Ui, cx: &mut Ctx, edit: &mut Edit<ToolPolicy, PolicyForm>) {
    let loc = cx.locale;
    let (save, revert) = theme::section(
        ui,
        loc.text("policies.tools.title"),
        Some(loc.text("policies.tools.hint")),
        |ui| {
            let f = &mut edit.draft;
            egui::Grid::new("policies-network")
                .num_columns(2)
                .spacing(FIELD_SPACING)
                .show(ui, |ui| {
                    widgets::enum_select(
                        ui,
                        loc,
                        "policies.network",
                        &mut f.network_mode,
                        (&NetworkMode::ALL, "network", NetworkMode::key),
                    );
                    ui.end_row();
                });
            if f.network_mode == NetworkMode::Allowlist {
                widgets::lines_field(ui, loc.text("policies.allowlist"), &mut f.allowlist);
                hint(ui, cx, "policies.allowlist_hint");
            }
            widgets::lines_field(ui, loc.text("policies.denied_paths"), &mut f.denied_paths);
            hint(ui, cx, "policies.denied_paths_hint");
            widgets::lines_field(
                ui,
                loc.text("policies.denied_commands"),
                &mut f.denied_commands,
            );
            hint(ui, cx, "policies.denied_commands_hint");
            tools_editor(ui, cx, &mut f.tools);
            egui::Grid::new("policies-escalation")
                .num_columns(2)
                .spacing(FIELD_SPACING)
                .show(ui, |ui| {
                    widgets::enum_select(
                        ui,
                        loc,
                        "policies.escalation_title",
                        &mut f.escalation_default,
                        (&Escalation::ALL, "policies.escalation", Escalation::key),
                    );
                    ui.end_row();
                });
            let dirty = edit.draft.to_policy() != edit.saved;
            buttons(ui, cx, dirty, edit.error)
        },
    );
    if revert {
        edit.draft = PolicyForm::from_policy(&edit.saved);
        edit.error = None;
    } else if save {
        save_policy(edit, cx);
    }
}

/// The custom tools: a block for each, then the buttons that add one. They are saved with the
/// policy, which checks them.
fn tools_editor(ui: &mut egui::Ui, cx: &Ctx, tools: &mut Vec<Tool>) {
    let loc = cx.locale;
    theme::subheading(ui, loc.text("policies.custom.title"));
    hint(ui, cx, "policies.custom.hint");
    if tools.is_empty() {
        hint(ui, cx, "policies.custom.empty");
    }
    let mut remove = None;
    for (i, tool) in tools.iter_mut().enumerate() {
        ui.push_id(("policies-tool", i), |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::text_field(ui, loc.text("policies.custom.name"), &mut tool.name);
                widgets::text_field(
                    ui,
                    loc.text("policies.custom.description"),
                    &mut tool.description,
                );
                let label = ui.label(loc.text("policies.custom.command"));
                ui.add(
                    egui::TextEdit::singleline(&mut tool.command)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
                hint(ui, cx, "policies.custom.command_hint");
                ui.horizontal(|ui| {
                    theme::switch(ui, loc.text("policies.custom.enabled"), &mut tool.enabled);
                    if ui
                        .add(theme::danger_button(ui, loc.text("policies.custom.delete")))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
        });
    }
    if let Some(i) = remove {
        tools.remove(i);
    }
    let mut added = None;
    ui.horizontal(|ui| {
        if ui
            .add(theme::secondary_button(loc.text("policies.custom.add")))
            .clicked()
        {
            added = Some(Tool {
                id: String::new(),
                name: String::new(),
                description: String::new(),
                command: String::new(),
                enabled: true,
            });
        }
        egui::ComboBox::from_id_salt("policies-tool-example")
            .selected_text(loc.text("policies.custom.add_example"))
            .show_ui(ui, |ui| {
                for (id, command) in TOOL_EXAMPLES {
                    let name = loc.text(&format!("policies.example.{id}.name")).to_owned();
                    if ui.selectable_label(false, &name).clicked() {
                        added = Some(Tool {
                            id: String::new(),
                            name: name.clone(),
                            description: loc
                                .text(&format!("policies.example.{id}.description"))
                                .to_owned(),
                            command: command.to_owned(),
                            enabled: true,
                        });
                    }
                }
            });
    });
    // An example whose name is already there is not added twice.
    if let Some(tool) = added
        && !tools
            .iter()
            .any(|t| !tool.name.is_empty() && t.name.trim().eq_ignore_ascii_case(&tool.name))
    {
        tools.push(tool);
    }
}

/// One checkbox for each of the project's tools, over the ids an agent is assigned. A tool
/// that is switched off is marked: it is kept on the agent but never given to a run.
pub fn tool_picker(ui: &mut egui::Ui, cx: &Ctx, tools: &[Tool], selected: &mut Vec<String>) {
    // An id with no tool behind it cannot be saved, so it is dropped.
    if !tools.is_empty() {
        selected.retain(|id| tools.iter().any(|t| &t.id == id));
    }
    ui.label(cx.t("agents.tools"));
    if tools.is_empty() {
        hint(ui, cx, "agents.tools_none");
    }
    for tool in tools {
        let mut on = selected.contains(&tool.id);
        let label = if tool.enabled {
            tool.name.clone()
        } else {
            format!("{} ({})", tool.name, cx.t("agents.tool_disabled"))
        };
        if ui.checkbox(&mut on, label).changed() {
            if on {
                selected.push(tool.id.clone());
            } else {
                selected.retain(|id| id != &tool.id);
            }
        }
    }
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::{self, CreateRequest, Workspace, tests::Scratch};
    use crate::ui::Toasts;

    #[test]
    fn labels_exist_for_every_variant() {
        for locale in Locale::ALL {
            let keys = BudgetAction::ALL
                .map(|a| format!("policies.budget_action.{}", a.key()))
                .into_iter()
                .chain(Escalation::ALL.map(|e| format!("policies.escalation.{}", e.key())))
                .chain(NetworkMode::ALL.map(|m| format!("network.{}", m.key())));
            for key in keys {
                assert_ne!(locale.text(&key), key);
            }
        }
    }

    #[test]
    fn form_and_policy_convert_both_ways() {
        let policy = ToolPolicy {
            network_mode: NetworkMode::Allowlist,
            allowlist: vec!["api.example.com".into(), "*.example.com:443".into()],
            denied_paths: vec!["**/.env".into()],
            denied_commands: vec![],
            escalation_default: Escalation::AutoDeny,
            tools: vec![Tool {
                id: "t-1".into(),
                name: "Tests".into(),
                description: String::new(),
                command: "cargo test".into(),
                enabled: false,
            }],
        };
        let mut form = PolicyForm::from_policy(&policy);
        assert_eq!(form.allowlist, "api.example.com\n*.example.com:443");
        assert_eq!(form.to_policy(), policy);

        form.denied_paths = "  a \n\n b  \n".into();
        form.denied_commands = "sudo *".into();
        let edited = form.to_policy();
        assert_eq!(edited.denied_paths, ["a", "b"]);
        assert_eq!(edited.denied_commands, ["sudo *"]);
        // Blank lines and spacing alone are not a change.
        form.denied_paths = "\n**/.env  \n".into();
        form.denied_commands = String::new();
        assert_eq!(form.to_policy(), policy);
    }

    fn workspace(label: &str) -> (Scratch, Workspace) {
        let dir = Scratch::new(label);
        let ws = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
                defaults: false,
            },
        )
        .unwrap();
        (dir, ws)
    }

    #[test]
    fn save_writes_valid_drafts_and_keeps_invalid_ones_inline() {
        let (_dir, ws) = workspace("policies-save");
        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };

        let saved = ws.store.budget().unwrap();
        let mut budget = Edit {
            draft: Budget {
                max_agent_runs: 3,
                ..saved.clone()
            },
            saved,
            error: None,
        };
        save_budget(&mut budget, &mut cx);
        assert_eq!(ws.store.budget().unwrap().max_agent_runs, 3);
        assert_eq!(budget.saved, budget.draft);
        budget.draft.warning_threshold_percent = 0;
        save_budget(&mut budget, &mut cx);
        assert_eq!(budget.error, Some("budget_invalid"));
        assert_eq!(ws.store.budget().unwrap().warning_threshold_percent, 80);

        let saved = ws.store.tool_policy().unwrap();
        let mut policy = Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        };
        policy.draft.denied_paths = "a\na".into();
        save_policy(&mut policy, &mut cx);
        assert_eq!(policy.error, Some("policy_invalid"));
        policy.draft.denied_paths = "a".into();
        save_policy(&mut policy, &mut cx);
        assert_eq!(policy.error, None);
        assert_eq!(ws.store.tool_policy().unwrap().denied_paths, ["a"]);
    }

    #[test]
    fn tools_are_saved_with_ids_and_a_bad_one_stays_inline() {
        let (_dir, ws) = workspace("policies-tools");
        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: std::path::Path::new(""),
            runner: None,
        };
        let saved = ws.store.tool_policy().unwrap();
        let mut edit = Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        };
        let blank = |name: &str, command: &str| Tool {
            id: String::new(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            enabled: true,
        };
        edit.draft.tools.push(blank(" Tests ", "pipe | me"));
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, Some("tool_command_invalid"));
        assert!(ws.store.tool_policy().unwrap().tools.is_empty());

        edit.draft.tools[0].command = "cargo test".into();
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, None);
        // The draft now carries what was saved: trimmed, with an id.
        let tool = &edit.draft.tools[0];
        assert_eq!(tool.name, "Tests");
        assert!(!tool.id.is_empty());
        assert_eq!(edit.draft.to_policy(), edit.saved);
        assert_eq!(ws.store.tool_policy().unwrap().tools[0].id, tool.id);

        // Two tools of one name stay in the draft with the error beside them.
        edit.draft.tools.push(blank("tests", "git status"));
        save_policy(&mut edit, &mut cx);
        assert_eq!(edit.error, Some("tool_name_taken"));
    }

    #[test]
    fn the_picker_edits_the_ids_and_drops_the_ones_without_a_tool() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let tool = |id: &str, enabled: bool| Tool {
            id: id.into(),
            name: format!("Tool {id}"),
            description: String::new(),
            command: "git status".into(),
            enabled,
        };
        let tools = [tool("a", true), tool("b", false)];
        let mut selected = vec!["b".to_owned(), "gone".to_owned()];
        let mut toasts = Toasts::default();
        let (_dir, ws) = workspace("policies-picker");
        for locale in Locale::ALL {
            let cx = Ctx {
                ws: &ws,
                locale,
                toasts: &mut toasts,
                root: std::path::Path::new(""),
                runner: None,
            };
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                tool_picker(ui, &cx, &tools, &mut selected);
                tool_picker(ui, &cx, &[], &mut Vec::new());
            });
            output.textures_delta.clear();
        }
        assert_eq!(selected, ["b"]);
    }

    #[test]
    fn renders_in_every_language() {
        let (_dir, ws) = workspace("policies-render");
        ws.store
            .save_tool_policy(&ToolPolicy {
                network_mode: NetworkMode::Allowlist,
                allowlist: vec!["api.example.com".into()],
                tools: vec![Tool {
                    id: String::new(),
                    name: "Tests".into(),
                    description: "Runs them".into(),
                    command: "cargo test".into(),
                    enabled: false,
                }],
                ..ToolPolicy::default()
            })
            .unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        for locale in Locale::ALL {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 900.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let mut cx = Ctx {
                        ws: &ws,
                        locale,
                        toasts: &mut toasts,
                        root: std::path::Path::new(""),
                        runner: None,
                    };
                    show(&mut state, ui, &mut cx);
                });
                output.textures_delta.clear();
            }
        }
        assert!(toasts.is_empty());
    }
}
