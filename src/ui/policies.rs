//! Settings → Limits and tools: the project's budget and tool policy.
//! Each form keeps a draft next to the saved value; Save writes it, Revert drops it.

use crate::theme::px;
use std::collections::HashMap;

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::{Ctx, error_text, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::error::Error;
use crate::model::{Budget, Escalation, NetworkMode, Tool, ToolPolicy};
use crate::store::Store;
use crate::theme::{self, Tone};

mod budget;
mod destinations;
mod policy;

/// The tool policy as the text fields edit it: one list entry per line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PolicyForm {
    pub(super) network_mode: NetworkMode,
    pub(super) allowlist: String,
    pub(super) denied_paths: String,
    pub(super) denied_commands: String,
    pub(super) escalation_default: Escalation,
    pub(super) tools: Vec<Tool>,
    pub(super) codex_features: String,
    pub(super) inherit_env: String,
    pub(super) git_hooks: bool,
    pub(super) git_signing: bool,
    pub(super) remote: String,
    /// A key for each tool, fixed when the row appears, that names its widgets. Only the
    /// draft has them.
    pub(super) tool_keys: Vec<u64>,
    pub(super) next_key: u64,
    /// The last example the operator picked was already in the list.
    pub(super) example_present: bool,
}

impl PolicyForm {
    pub(super) fn add_tool(&mut self, tool: Tool) {
        self.tools.push(tool);
        self.tool_keys.push(self.next_key);
        self.next_key += 1;
    }

    pub(super) fn from_policy(policy: &ToolPolicy) -> Self {
        Self {
            network_mode: policy.network_mode,
            allowlist: widgets::join(&policy.allowlist),
            denied_paths: widgets::join(&policy.denied_paths),
            denied_commands: widgets::join(&policy.denied_commands),
            escalation_default: policy.escalation_default,
            tools: policy.tools.clone(),
            codex_features: widgets::join(&policy.codex_features),
            inherit_env: widgets::join(&policy.inherit_env),
            git_hooks: policy.git_hooks,
            git_signing: policy.git_signing,
            remote: policy.remote.clone(),
            tool_keys: (0..policy.tools.len() as u64).collect(),
            next_key: policy.tools.len() as u64,
            example_present: false,
        }
    }

    pub(super) fn to_policy(&self) -> ToolPolicy {
        ToolPolicy {
            network_mode: self.network_mode,
            allowlist: widgets::lines(&self.allowlist),
            denied_paths: widgets::lines(&self.denied_paths),
            denied_commands: widgets::lines(&self.denied_commands),
            escalation_default: self.escalation_default,
            tools: self.tools.clone(),
            codex_features: widgets::lines(&self.codex_features),
            inherit_env: widgets::lines(&self.inherit_env),
            git_hooks: self.git_hooks,
            git_signing: self.git_signing,
            remote: self.remote.trim().to_owned(),
        }
    }
}

/// A saved value, the draft being edited and the last save error code.
pub(super) struct Edit<S, D> {
    pub(super) saved: S,
    pub(super) draft: D,
    pub(super) error: Option<&'static str>,
}

pub(super) struct BudgetInputs {
    pub(super) max_cost: Entity<InputState>,
    pub(super) max_runs: Entity<InputState>,
    pub(super) max_tokens: Entity<InputState>,
    pub(super) max_minutes: Entity<InputState>,
    pub(super) threshold: Entity<InputState>,
    pub(super) max_concurrency: Entity<InputState>,
    pub(super) max_concurrent_runs: Entity<InputState>,
    pub(super) max_plan_items: Entity<InputState>,
    pub(super) _subs: Vec<Subscription>,
}

pub(super) struct ToolRowInputs {
    pub(super) name: Entity<InputState>,
    pub(super) description: Entity<InputState>,
    pub(super) command: Entity<InputState>,
    pub(super) _subs: Vec<Subscription>,
}

pub(super) struct PolicyInputs {
    pub(super) allowlist: Entity<TextareaState>,
    pub(super) denied_paths: Entity<TextareaState>,
    pub(super) denied_commands: Entity<TextareaState>,
    pub(super) codex_features: Entity<TextareaState>,
    pub(super) inherit_env: Entity<TextareaState>,
    pub(super) remote: Entity<InputState>,
    pub(super) tools: HashMap<u64, ToolRowInputs>,
    pub(super) _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct State {
    pub(super) budget: Option<Edit<Budget, Budget>>,
    pub(super) policy: Option<Edit<ToolPolicy, PolicyForm>>,
    pub(super) budget_inputs: Option<BudgetInputs>,
    pub(super) policy_inputs: Option<PolicyInputs>,
    destinations: destinations::DestinationsState,
}

impl State {
    /// Drops cached budget/policy snapshots when the operator has no unsaved edits, so external
    /// updates (for example from `/config`) reload automatically on the next render.
    pub fn reload_if_clean(&mut self) {
        if let Some(edit) = &self.budget
            && edit.draft == edit.saved
        {
            self.budget = None;
            self.budget_inputs = None;
        }
        if let Some(edit) = &self.policy
            && edit.draft == PolicyForm::from_policy(&edit.saved)
        {
            self.policy = None;
            self.policy_inputs = None;
        }
    }
}

pub(crate) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    destinations::render_confirm(app, index, cx)
}

pub(super) fn save_budget(edit: &mut Edit<Budget, Budget>, cx: &mut Ctx) {
    match cx.ws.store.save_budget(&edit.draft) {
        Ok(()) => {
            edit.saved = edit.draft.clone();
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

pub(super) fn save_policy(edit: &mut Edit<ToolPolicy, PolicyForm>, cx: &mut Ctx) {
    let policy = edit.draft.to_policy();
    match cx.ws.store.save_tool_policy(&policy) {
        Ok(saved) => {
            edit.draft = PolicyForm::from_policy(&saved);
            edit.saved = saved;
            edit.error = None;
            cx.ok("common.saved");
        }
        Err(error) => fail(&mut edit.error, &error, cx),
    }
}

pub(super) fn fail(slot: &mut Option<&'static str>, error: &Error, cx: &mut Ctx) {
    *slot = matches!(error, Error::Validation(_)).then(|| error.code());
    cx.fail(error);
}

pub(super) fn load(state: &mut State, store: &Store) -> Result<(), Error> {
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

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let title = locale.text("settings.policies").to_owned();

    let load_err = {
        let ProjectEntry {
            mode: Mode::Project(ws),
            screens,
            ..
        } = &mut app.projects[index]
        else {
            return div().into_any_element();
        };
        load(&mut screens.policies, &ws.store).err()
    };

    if let Some(err) = load_err {
        return theme::page(
            title,
            None,
            None,
            theme::notice(Tone::Danger, error_text(locale, &err), cx),
            cx,
        )
        .into_any_element();
    }

    budget::ensure_budget_inputs(app, index, window, cx);
    budget::sync_placeholders(app, index, window, cx);
    policy::ensure_policy_inputs(app, index, window, cx);
    destinations::ensure_inputs(app, index, window, cx);

    let budget_section = budget::render_budget_section(app, index, &root, cx);
    let policy_section = policy::render_policy_section(app, index, &root, cx);
    let dest_section = destinations::render_destinations_section(app, index, cx);

    theme::page(
        title,
        None,
        None,
        v_flex()
            .w_full()
            .gap(px(theme::SECTION_GAP))
            .child(budget_section)
            .child(policy_section)
            .child(dest_section),
        cx,
    )
    .into_any_element()
}

#[cfg(test)]
mod tests;
