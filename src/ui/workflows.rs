//! Settings → Workflows: a grid of workflow cards (status, steps, agents) and a resizable
//! GPU canvas + side inspector editor.
mod canvas;
mod catalog;
#[cfg(test)]
mod clarity_tests;
mod clipboard;
mod condition_inspector;
mod data_picker;
mod editor;
#[cfg(test)]
pub(crate) use editor::workflow_in_use;
mod execution_tab;
mod flow_inspector;
mod form;
mod handoff;
mod history;
mod inputs;
mod inspector_tabs;
#[cfg(test)]
mod inspector_tests;
mod list;
mod node_inspector;
mod publish_panel;
mod run_options;
mod selection;
#[cfg(test)]
mod selection_tests;
mod step_inspector;
mod task_picker_inspector;
#[cfg(test)]
mod task_picker_tests;

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, ResizableState, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{error_text, widgets};
use crate::app::{Mode, SaioApp};
use crate::error::Error;
use crate::flow::{self, FlowIssue, IssueCode, Severity};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, AutomationPhase, ConditionMode, ConditionRule, ConflictPolicy, FailureAction,
    FlowInput, FlowMode, FlowNode, FlowSettings, MergeMethod, NodeConfig, NodeKind, ReworkEdge,
    SourceControlAction, Spawn, SpawnPolicy, StartWhen, TaskPickerMode, WorkflowDefinition,
    clamp_position,
};
use crate::store::Store;
use crate::theme::{self, Tone};

pub(crate) use editor::render_confirm;
use editor::*;
use flow_inspector::*;
use form::*;
use inputs::*;
use list::*;
use step_inspector::*;

const PANEL_WIDTH: f32 = 380.0;
const MIN_PANEL: f32 = 260.0;
const MIN_CANVAS: f32 = 280.0;

// ---- Editor State ----------------------------------------------------------

struct FlowInputs {
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    max_concurrency: Entity<InputState>,
    max_loops: Entity<InputState>,
    budget_usd: Entity<InputState>,
    _subs: Vec<Subscription>,
}

pub(super) struct BranchInputs {
    pub(super) label: Entity<InputState>,
    pub(super) when: Entity<InputState>,
}

pub(super) struct StepInputs {
    pub(super) node_id: String,
    pub(super) id: Entity<InputState>,
    pub(super) id_invalid: bool,
    pub(super) min_instances: Entity<InputState>,
    pub(super) max_instances: Entity<InputState>,
    pub(super) concurrency_cap: Entity<InputState>,
    pub(super) timeout: Entity<InputState>,
    pub(super) max_retries: Entity<InputState>,
    pub(super) expiry: Entity<InputState>,
    pub(super) ci_poll_seconds: Entity<InputState>,
    pub(super) ci_timeout_minutes: Entity<InputState>,
    picker_interval: Entity<InputState>,
    /// The project the task picker criteria are read from and saved to.
    picker_root: Option<std::path::PathBuf>,
    picker_prompt: Entity<TextareaState>,
    /// The stored instructions `picker_prompt` was built from or last saved.
    picker_stored: String,
    pub(super) commands: Entity<TextareaState>,
    pub(super) options: Entity<TextareaState>,
    pub(super) criteria: Entity<TextareaState>,
    pub(super) branch_inputs: Vec<BranchInputs>,
    /// Whether the operator chose to write the expression of a loop or a condition by hand.
    raw_expr: bool,
    node_cfg: node_inspector::NodeConfigInputs,
    _subs: Vec<Subscription>,
}

pub(super) struct Editing {
    pub(super) id: Option<String>,
    pub(super) form: Tracked,
    history: history::History,
    baseline: FlowInput,
    saved: Option<(u32, String)>,
    layout_saved: BTreeMap<String, [f32; 2]>,
    pub(super) selected: selection::Selection,
    pub(super) focus: Option<String>,
    pub(super) canvas: canvas::State,
    pub(super) confirm_leave: bool,
    warnings_open: bool,
    /// The chosen tabs, kept while the selection, the history or a name changes.
    step_tab: inspector_tabs::StepTab,
    flow_tab: inspector_tabs::FlowTab,
    split_state: Option<Entity<ResizableState>>,
    flow_inputs: Option<FlowInputs>,
    pub(super) step_inputs: Option<StepInputs>,
    /// The global agents the workflow is checked against, read again after `agents_changed`.
    agents: Option<Rc<Vec<AgentProfile>>>,
    agents_gen: u64,
    /// The validation of the form, redone only after an edit or a change of agents.
    checked: Option<Checked>,
}

/// What the editor derives from the form for every frame.
struct Checked {
    key: (u64, u64),
    policy_key: Option<(std::path::PathBuf, u64)>,
    input: FlowInput,
    issues: Rc<Vec<FlowIssue>>,
    ids_valid: bool,
    input_dirty: bool,
}

impl Editing {
    fn new(mut form: FlowForm, id: Option<String>, saved: Option<(u32, String)>) -> Self {
        let nodes = form.flow_nodes();
        canvas::fill_missing(&mut form.layout, &nodes);
        Self {
            baseline: form.to_input(),
            layout_saved: form.layout.clone(),
            id,
            history: history::History::new(&form),
            form: Tracked::new(form),
            agents: None,
            agents_gen: 0,
            checked: None,
            saved,
            selected: Default::default(),
            focus: None,
            canvas: canvas::State::default(),
            confirm_leave: false,
            warnings_open: false,
            step_tab: Default::default(),
            flow_tab: Default::default(),
            split_state: None,
            flow_inputs: None,
            step_inputs: None,
        }
    }

    fn carry(&mut self, old: &mut Editing) {
        std::mem::swap(&mut self.history, &mut old.history);
        self.history.forget_revision();
        self.canvas.copy_camera_from(&old.canvas);
        self.selected = std::mem::take(&mut old.selected);
        self.selected
            .retain(|id| self.form.nodes.iter().any(|n| n.node.id == id));
        self.warnings_open = old.warnings_open;
        self.step_tab = old.step_tab;
        self.flow_tab = old.flow_tab;
    }

    fn blank() -> Self {
        let input = FlowInput {
            name: String::new(),
            description: String::new(),
            nodes: vec![],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        Self::new(FlowForm::from_input(&input), None, None)
    }

    fn from_definition(def: &WorkflowDefinition) -> Self {
        let mut form = FlowForm::from_input(&FlowInput::from_definition(def));
        form.layout = def.layout.clone();
        Self::new(
            form,
            Some(def.id.clone()),
            Some((def.version, def.updated_at.clone())),
        )
    }

    /// The validation of the form against `agents` and `policy`, redone only when any changed.
    fn checked(
        &mut self,
        agents: &[AgentProfile],
        policy: Option<&crate::model::ToolPolicy>,
        policy_key: Option<(std::path::PathBuf, u64)>,
    ) -> &Checked {
        let key = (self.form.edits(), self.agents_gen);
        if self
            .checked
            .as_ref()
            .is_none_or(|c| c.key != key || c.policy_key != policy_key)
        {
            let input = self.form.to_input();
            self.checked = Some(Checked {
                key,
                policy_key,
                issues: Rc::new(flow::validate_with_policy(&input, agents, policy)),
                ids_valid: self.form.ids_valid(),
                input_dirty: input != self.baseline,
                input,
            });
        }
        self.checked.as_ref().expect("checked above")
    }

    fn dirty(&self) -> bool {
        self.form.to_input() != self.baseline || self.form.layout != self.layout_saved
    }

    fn renamed(&mut self, old: &str, new: &str) {
        let new = new.trim().to_owned();
        self.selected.rename(old, &new);
        if let Some(canvas::geometry::DragMode::Node { grabbed, from, .. }) = &mut self.canvas.drag
        {
            let ids = from.iter_mut().map(|(id, _)| id).chain([grabbed]);
            for id in ids.filter(|id| *id == old) {
                id.clone_from(&new);
            }
        }
        if let Some(canvas::geometry::DragMode::Marquee { base, .. }) = &mut self.canvas.drag
            && base.remove(old)
        {
            base.insert(new.clone());
        }
        for slot in [&mut self.focus, &mut self.canvas.connecting] {
            if slot.as_deref() == Some(old) {
                *slot = Some(new.clone());
            }
        }
        if let Some((from, to)) = &mut self.canvas.edge {
            for id in [from, to] {
                if id == old {
                    id.clone_from(&new);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct State {
    pub(super) editing: Option<Editing>,
    /// The workflow card under the pointer, which shows its duplicate and delete buttons.
    hovered_flow: Option<String>,
    /// The workflow (id, name, in_use) the delete confirmation asks about.
    pub(crate) confirm_delete: Option<(String, String, bool)>,
    /// A workflow waiting to replace the one the project's task picker runs.
    confirm_picker: Option<String>,
    /// The copied steps, pasted into any workflow opened afterwards.
    clipboard: Option<clipboard::Clipboard>,
}

impl State {
    /// Drops the editor split so it takes its sizes again.
    pub(crate) fn reset_split(&mut self) {
        if let Some(editing) = &mut self.editing {
            editing.split_state = None;
        }
    }

    pub(crate) fn canvas_contains(&self, at: Point<Pixels>) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|editing| editing.canvas.viewport_bounds.contains(&at))
    }

    #[cfg(test)]
    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// The global agents changed: the open editor reads them again.
    pub(crate) fn agents_changed(&mut self) {
        if let Some(editing) = &mut self.editing {
            editing.agents = None;
        }
    }

    /// How often the open editor's form was edited, to check that rendering does not edit it.
    #[cfg(test)]
    pub(crate) fn form_edits(&self) -> Option<u64> {
        self.editing.as_ref().map(|ed| ed.form.edits())
    }

    pub fn open_new(&mut self) {
        self.editing = Some(Editing::blank());
    }

    pub fn open_template(&mut self, input: FlowInput) {
        self.editing = Some(Editing::new(FlowForm::from_input(&input), None, None));
    }

    /// Dismisses the delete modal, unsaved-changes modal, or step catalog picker on Escape.
    pub fn dismiss_overlay(&mut self) -> bool {
        if self.confirm_delete.take().is_some() || self.confirm_picker.take().is_some() {
            return true;
        }
        if let Some(ed) = self.editing.as_mut() {
            if ed.confirm_leave {
                ed.confirm_leave = false;
                return true;
            }
            if ed.canvas.picker_open {
                ed.canvas.picker_open = false;
                return true;
            }
        }
        false
    }

    pub(crate) fn picker_open(&self) -> bool {
        self.confirm_delete.is_none()
            && self.confirm_picker.is_none()
            && self
                .editing
                .as_ref()
                .is_some_and(|ed| !ed.confirm_leave && ed.canvas.picker_open)
    }

    pub(crate) fn finish_picker_dismiss(
        &mut self,
        window: &mut Window,
        cx: &mut Context<SaioApp>,
    ) -> Option<FocusHandle> {
        let ed = self.editing.as_mut()?;
        if let Some(q) = &ed.canvas.picker_query {
            q.update(cx, |inp, cx| inp.set_value("", window, cx));
        }
        ed.canvas.focus_handle()
    }
}

fn date(iso: &str) -> String {
    iso.chars().take(16).collect::<String>().replace('T', " ")
}

fn status_of(issues: &[FlowIssue]) -> (Tone, &'static str) {
    if flow::has_errors(issues) {
        (Tone::Danger, "workflows.status.errors")
    } else if issues.is_empty() {
        (Tone::Success, "workflows.status.ready")
    } else {
        (Tone::Warning, "workflows.status.warnings")
    }
}

pub(super) fn stages(nodes: &[FlowNode]) -> Vec<Vec<&str>> {
    let index = |id: &str| nodes.iter().position(|n| n.id == id);
    let mut depth = vec![0usize; nodes.len()];
    for _ in 0..nodes.len() {
        for (i, node) in nodes.iter().enumerate() {
            depth[i] = node
                .depends_on
                .iter()
                .filter_map(|d| index(d))
                .map(|j| depth[j] + 1)
                .max()
                .unwrap_or(0);
        }
    }
    let mut stages = vec![Vec::new(); depth.iter().max().map_or(0, |d| d + 1)];
    for (node, d) in nodes.iter().zip(&depth) {
        stages[*d].push(node.id.as_str());
    }
    stages.retain(|stage| !stage.is_empty());
    stages
}

fn chain(nodes: &[FlowNode]) -> String {
    let stages: Vec<String> = stages(nodes).iter().map(|s| s.join(", ")).collect();
    stages.join(" \u{2192} ")
}

fn duplicate(def: &WorkflowDefinition, loc: Locale) -> Editing {
    let mut form = FlowForm::from_input(&FlowInput::from_definition(def));
    form.name = loc.format("workflows.copy_of", &[("name", &def.name)]);
    form.layout.clone_from(&def.layout);
    Editing::new(form, None, None)
}

pub(super) fn issue_text(loc: Locale, issue: &FlowIssue) -> String {
    if issue.code == IssueCode::PermissionNotEnforceable
        && let Some((_, reason)) = issue.params.iter().find(|(name, _)| *name == "reason")
    {
        let node = issue.node_id.as_deref().unwrap_or_default();
        let agent = issue
            .params
            .iter()
            .find(|(name, _)| *name == "agent")
            .map(|(_, v)| v.as_str())
            .unwrap_or_default();
        let provider = issue
            .params
            .iter()
            .find(|(name, _)| *name == "provider")
            .map(|(_, v)| v.as_str())
            .unwrap_or_default();
        return loc.format(
            &format!("runs.refusal.permission.{reason}"),
            &[("node", node), ("agent", agent), ("provider", provider)],
        );
    }
    if issue.params.iter().any(|(name, _)| *name == "writer") {
        return loc.text("flow.issue.no_writer").to_owned();
    }
    let params: Vec<(&str, String)> = issue
        .params
        .iter()
        .map(|(name, value)| {
            let text = match *name {
                "field" => loc.text(&format!("workflows.field.{value}")).to_owned(),
                "rule" => loc.format(
                    &format!("runs.refusal.rule.{value}"),
                    &[("node", issue.node_id.as_deref().unwrap_or_default())],
                ),
                "profile" if value.is_empty() => loc.text("common.none").to_owned(),
                _ => value.clone(),
            };
            (*name, text)
        })
        .collect();
    let params: Vec<(&str, &str)> = params.iter().map(|(n, v)| (*n, v.as_str())).collect();
    // What to do about one field of a step says more than that the step is incomplete.
    let field = issue.params.iter().find(|(name, _)| *name == "field");
    if let Some((_, field)) = field
        && matches!(
            issue.code,
            IssueCode::InvalidNodeConfig | IssueCode::InvalidCondition
        )
    {
        return loc.text(&format!("flow.issue.field.{field}")).to_owned();
    }
    loc.format(&format!("flow.issue.{}", issue.code.key()), &params)
}

fn revert_edits(ed: &mut Editing) {
    ed.record();
    let (id, saved) = (ed.id.take(), ed.saved.take());
    let mut form = FlowForm::from_input(&ed.baseline);
    form.layout.clone_from(&ed.layout_saved);
    let mut fresh = Editing::new(form, id, saved);
    fresh.carry(ed);
    *ed = fresh;
}

fn save_edits(ed: &mut Editing, store: &Store, locale: Locale, toasts: &mut super::Toasts) -> bool {
    ed.record();
    let input = ed.form.to_input();
    let was_new = ed.id.is_none();
    let result = match &ed.id {
        Some(id) => store.save_flow(id, input),
        None => store.create_flow(input),
    };
    let def = match result {
        Ok(def) => def,
        Err(err) => {
            toasts.push(error_text(locale, &err), Tone::Danger);
            return false;
        }
    };
    ed.id = Some(def.id.clone());
    ed.saved = Some((def.version, def.updated_at.clone()));
    ed.baseline = FlowInput::from_definition(&def);
    let def = if was_new || ed.form.layout != ed.layout_saved {
        match store.save_flow_layout(&def.id, &ed.form.layout) {
            Ok(def) => def,
            Err(err) => {
                toasts.push(error_text(locale, &err), Tone::Danger);
                return false;
            }
        }
    } else {
        def
    };
    toasts.push(locale.text("common.saved"), Tone::Success);
    let mut fresh = Editing::from_definition(&def);
    fresh.carry(ed);
    fresh.history.rebase(&fresh.form);
    *ed = fresh;
    true
}

// ---- Render Entry ----------------------------------------------------------

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    if app.workflows_ui.editing.is_some() {
        render_editor(app, window, cx)
    } else {
        render_list(app, window, cx)
    }
}

#[cfg(test)]
mod tests;
