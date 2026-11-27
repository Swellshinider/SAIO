//! Settings → Limits and tools: the project's budget and tool policy.
//! Each form keeps a draft next to the saved value; Save writes it, Revert drops it.

use eframe::egui::{self, DragValue};

use super::{Ctx, widgets};
use crate::error::Error;
use crate::i18n::Locale;
use crate::model::{Budget, BudgetAction, Escalation, NetworkMode, ToolPolicy};
use crate::theme::{self, Tone};

const COLUMN: f32 = 560.0;

/// The tool policy as the text fields edit it: one list entry per line.
#[derive(Clone, Debug, PartialEq)]
struct PolicyForm {
    network_mode: NetworkMode,
    allowlist: String,
    denied_paths: String,
    denied_commands: String,
    escalation_default: Escalation,
}

impl PolicyForm {
    fn from_policy(policy: &ToolPolicy) -> Self {
        Self {
            network_mode: policy.network_mode,
            allowlist: widgets::join(&policy.allowlist),
            denied_paths: widgets::join(&policy.denied_paths),
            denied_commands: widgets::join(&policy.denied_commands),
            escalation_default: policy.escalation_default,
        }
    }

    fn to_policy(&self) -> ToolPolicy {
        ToolPolicy {
            network_mode: self.network_mode,
            allowlist: widgets::lines(&self.allowlist),
            denied_paths: widgets::lines(&self.denied_paths),
            denied_commands: widgets::lines(&self.denied_commands),
            escalation_default: self.escalation_default,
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
        Ok(()) => {
            edit.saved = policy;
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
    let store = &cx.ws.store;
    if state.budget.is_none() {
        let Some(saved) = cx.handle(store.budget()) else {
            return;
        };
        state.budget = Some(Edit {
            draft: saved.clone(),
            saved,
            error: None,
        });
    }
    if state.policy.is_none() {
        let Some(saved) = cx.handle(store.tool_policy()) else {
            return;
        };
        state.policy = Some(Edit {
            draft: PolicyForm::from_policy(&saved),
            saved,
            error: None,
        });
    }
    let (Some(budget), Some(policy)) = (&mut state.budget, &mut state.policy) else {
        return;
    };
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            ui.set_max_width(COLUMN);
            theme::card(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                budget_form(ui, cx, budget);
            });
            ui.add_space(12.0);
            theme::card(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                policy_form(ui, cx, policy);
            });
        });
}

/// Unsaved marker, Save and Revert. Returns `(save, revert)` clicks.
fn buttons(ui: &mut egui::Ui, cx: &Ctx, dirty: bool, error: Option<&str>) -> (bool, bool) {
    ui.add_space(8.0);
    let mut clicks = (false, false);
    ui.horizontal(|ui| {
        let save = theme::primary_button(ui, cx.t("common.save"));
        clicks.0 = ui.add_enabled(dirty, save).clicked();
        clicks.1 = ui
            .add_enabled(dirty, egui::Button::new(cx.t("policies.revert")))
            .clicked();
        if dirty {
            ui.label(theme::muted(ui, cx.t("policies.unsaved")));
        }
    });
    if let Some(code) = error {
        ui.add_space(4.0);
        theme::notice(ui, Tone::Danger, cx.t(&format!("error.{code}")));
    }
    clicks
}

fn budget_form(ui: &mut egui::Ui, cx: &mut Ctx, edit: &mut Edit<Budget, Budget>) {
    let b = &mut edit.draft;
    let t = |key| cx.locale.text(key);
    theme::heading(ui, t("policies.budget.title"));
    ui.label(theme::muted(ui, t("policies.budget.hint")));
    ui.add_space(4.0);
    widgets::float_field(
        ui,
        t("policies.max_cost"),
        &mut b.max_cost_per_task,
        0.01..=1e9,
    );
    widgets::int_field(
        ui,
        t("policies.max_runs"),
        &mut b.max_agent_runs,
        1..=u32::MAX,
    );
    let label = ui.label(t("policies.max_tokens"));
    ui.add(DragValue::new(&mut b.max_total_tokens).range(1..=1_000_000_000_000u64))
        .labelled_by(label.id);
    widgets::int_field(
        ui,
        t("policies.max_minutes"),
        &mut b.max_runtime_minutes,
        1..=u32::MAX,
    );
    widgets::int_field(
        ui,
        t("policies.threshold"),
        &mut b.warning_threshold_percent,
        1..=100,
    );
    pick(
        ui,
        cx.locale,
        "policies.on_threshold",
        "policies-on-threshold",
        &mut b.on_threshold,
        (
            &BudgetAction::ALL,
            "policies.budget_action",
            BudgetAction::key,
        ),
    );
    let dirty = edit.draft != edit.saved;
    let (save, revert) = buttons(ui, cx, dirty, edit.error);
    if revert {
        edit.draft = edit.saved.clone();
        edit.error = None;
    } else if save {
        save_budget(edit, cx);
    }
}

/// A select over an enum whose labels are `<prefix>.<key>`.
fn pick<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    locale: Locale,
    label: &str,
    id: &str,
    current: &mut T,
    (all, prefix, key): (&[T], &str, fn(T) -> &'static str),
) {
    let texts: Vec<_> = all
        .iter()
        .map(|v| (*v, locale.text(&format!("{prefix}.{}", key(*v))).to_owned()))
        .collect();
    let options: Vec<_> = texts.iter().map(|(v, t)| (*v, t.as_str())).collect();
    widgets::select(ui, locale.text(label), id, current, &options);
}

fn hint(ui: &mut egui::Ui, cx: &Ctx, key: &str) {
    ui.label(theme::muted(ui, cx.t(key)).small());
}

fn policy_form(ui: &mut egui::Ui, cx: &mut Ctx, edit: &mut Edit<ToolPolicy, PolicyForm>) {
    let f = &mut edit.draft;
    let t = |key| cx.locale.text(key);
    theme::heading(ui, t("policies.tools.title"));
    ui.label(theme::muted(ui, t("policies.tools.hint")));
    ui.add_space(4.0);
    pick(
        ui,
        cx.locale,
        "policies.network",
        "policies-network",
        &mut f.network_mode,
        (&NetworkMode::ALL, "network", NetworkMode::key),
    );
    if f.network_mode == NetworkMode::Allowlist {
        widgets::lines_field(ui, t("policies.allowlist"), &mut f.allowlist);
        hint(ui, cx, "policies.allowlist_hint");
    }
    widgets::lines_field(ui, t("policies.denied_paths"), &mut f.denied_paths);
    hint(ui, cx, "policies.denied_paths_hint");
    widgets::lines_field(ui, t("policies.denied_commands"), &mut f.denied_commands);
    hint(ui, cx, "policies.denied_commands_hint");
    pick(
        ui,
        cx.locale,
        "policies.escalation_title",
        "policies-escalation",
        &mut f.escalation_default,
        (&Escalation::ALL, "policies.escalation", Escalation::key),
    );
    let dirty = edit.draft.to_policy() != edit.saved;
    let (save, revert) = buttons(ui, cx, dirty, edit.error);
    if revert {
        edit.draft = PolicyForm::from_policy(&edit.saved);
        edit.error = None;
    } else if save {
        save_policy(edit, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn renders_in_every_language() {
        let (_dir, ws) = workspace("policies-render");
        ws.store
            .save_tool_policy(&ToolPolicy {
                network_mode: NetworkMode::Allowlist,
                allowlist: vec!["api.example.com".into()],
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
