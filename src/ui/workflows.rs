//! Settings → Workflows: a grid of workflow cards (status, steps, agents) and a resizable
//! GPU canvas + side inspector editor.
mod canvas;
mod editor;
mod flow_inspector;
mod form;
mod inputs;
mod list;
mod step_inspector;

use std::collections::BTreeMap;
use std::path::Path;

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
use super::{Ctx, error_text, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::flow::{self, FlowIssue, Severity};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, FailureAction, FlowInput, FlowMode, FlowNode, FlowSettings, MergeMethod,
    NodeConfig, NodeKind, ReworkEdge, SpawnPolicy, WorkflowDefinition, clamp_position,
};
use crate::run::guide;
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

pub(super) struct StepInputs {
    node_id: String,
    id: Entity<InputState>,
    id_invalid: bool,
    min_instances: Entity<InputState>,
    max_instances: Entity<InputState>,
    concurrency_cap: Entity<InputState>,
    timeout: Entity<InputState>,
    max_retries: Entity<InputState>,
    expiry: Entity<InputState>,
    commands: Entity<TextareaState>,
    options: Entity<TextareaState>,
    brief: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

pub(super) struct Editing {
    pub(super) id: Option<String>,
    pub(super) form: FlowForm,
    baseline: FlowInput,
    saved: Option<(u32, String)>,
    layout_saved: BTreeMap<String, [f32; 2]>,
    pub(super) selected: Option<String>,
    pub(super) focus: Option<String>,
    pub(super) canvas: canvas::State,
    pub(super) confirm_leave: bool,
    warnings_open: bool,
    split_state: Option<Entity<ResizableState>>,
    flow_inputs: Option<FlowInputs>,
    pub(super) step_inputs: Option<StepInputs>,
}

impl Editing {
    fn new(mut form: FlowForm, id: Option<String>, saved: Option<(u32, String)>) -> Self {
        let nodes = form.flow_nodes();
        canvas::fill_missing(&mut form.layout, &nodes);
        Self {
            baseline: form.to_input(),
            layout_saved: form.layout.clone(),
            id,
            form,
            saved,
            selected: None,
            focus: None,
            canvas: canvas::State::default(),
            confirm_leave: false,
            warnings_open: false,
            split_state: None,
            flow_inputs: None,
            step_inputs: None,
        }
    }

    fn carry(&mut self, old: &Editing) {
        self.canvas.copy_camera_from(&old.canvas);
        self.selected = old
            .selected
            .clone()
            .filter(|id| self.form.nodes.iter().any(|n| n.node.id == *id));
        self.warnings_open = old.warnings_open;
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

    fn guided_template(agents: &[AgentProfile], loc: Locale) -> Self {
        let pick_role = |role: &str| {
            agents
                .iter()
                .find(|a| a.enabled && a.role == role)
                .or_else(|| agents.iter().find(|a| a.enabled))
                .map(|a| a.id.clone())
        };
        let step =
            |id: &str, kind: NodeKind, profile: Option<String>, dep: Option<&str>, brief: &str| {
                let mut n = FlowNode::new(id, kind);
                n.profile_id = profile;
                if let Some(d) = dep {
                    n.depends_on.push(d.to_owned());
                }
                n.config.brief = brief.to_owned();
                n
            };
        let nodes = vec![
            step(
                "plan",
                NodeKind::Agent,
                pick_role("planner"),
                None,
                "Read the task and the code it touches, then write a short plan: what to change, in which files, and how to check it. Do not change any files in this stage.",
            ),
            step(
                "approve_plan",
                NodeKind::HumanApproval,
                None,
                Some("plan"),
                "",
            ),
            step(
                "build",
                NodeKind::Agent,
                pick_role("worker"),
                Some("approve_plan"),
                "Carry out the approved plan and nothing else. Keep the change small, follow the conventions of the repository and run the project's checks. Do not commit.",
            ),
            step(
                "review",
                NodeKind::Agent,
                pick_role("reviewer"),
                Some("build"),
                "Review the change against the task and the plan. Report only real defects or missing requirements, one finding per problem, with the path it concerns. Do not change any files in this stage.",
            ),
        ];
        let input = FlowInput {
            name: loc.text("workflows.guided.template_name").to_owned(),
            description: loc.text("workflows.guided.template_description").to_owned(),
            nodes,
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

    fn dirty(&self) -> bool {
        self.form.to_input() != self.baseline || self.form.layout != self.layout_saved
    }

    fn renamed(&mut self, old: &str, new: &str) {
        let new = new.trim().to_owned();
        for slot in [
            &mut self.selected,
            &mut self.focus,
            &mut self.canvas.connecting,
        ] {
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

    pub fn open_new(&mut self) {
        self.editing = Some(Editing::blank());
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Dismisses the unsaved-changes confirmation modal on Escape.
    pub fn dismiss_overlay(&mut self) -> bool {
        if let Some(ed) = self.editing.as_mut()
            && ed.confirm_leave
        {
            ed.confirm_leave = false;
            return true;
        }
        false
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
    let params: Vec<(&str, String)> = issue
        .params
        .iter()
        .map(|(name, value)| {
            let text = match *name {
                "missing" => loc.text(&format!("workflows.missing.{value}")).to_owned(),
                "field" => loc.text(&format!("workflows.field.{value}")).to_owned(),
                "profile" if value.is_empty() => loc.text("common.none").to_owned(),
                _ => value.clone(),
            };
            (*name, text)
        })
        .collect();
    let params: Vec<(&str, &str)> = params.iter().map(|(n, v)| (*n, v.as_str())).collect();
    loc.format(&format!("flow.issue.{}", issue.code.key()), &params)
}

fn revert_edits(ed: &mut Editing) {
    let (id, saved) = (ed.id.take(), ed.saved.take());
    let mut form = FlowForm::from_input(&ed.baseline);
    form.layout.clone_from(&ed.layout_saved);
    let mut fresh = Editing::new(form, id, saved);
    fresh.carry(ed);
    *ed = fresh;
}

fn save_edits(ed: &mut Editing, cx: &mut Ctx) {
    let input = ed.form.to_input();
    let was_new = ed.id.is_none();
    let result = match &ed.id {
        Some(id) => cx.ws.store.save_flow(id, input),
        None => cx.ws.store.create_flow(input),
    };
    let Some(def) = cx.handle(result) else { return };
    ed.id = Some(def.id.clone());
    ed.saved = Some((def.version, def.updated_at.clone()));
    ed.baseline = FlowInput::from_definition(&def);
    let def = if was_new || ed.form.layout != ed.layout_saved {
        cx.handle(cx.ws.store.save_flow_layout(&def.id, &ed.form.layout))
    } else {
        Some(def)
    };
    if let Some(def) = def {
        cx.ok("common.saved");
        let mut fresh = Editing::from_definition(&def);
        fresh.carry(ed);
        *ed = fresh;
    }
}

// ---- Render Entry ----------------------------------------------------------

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    if app.projects[index].screens.workflows.editing.is_some() {
        render_editor(app, index, window, cx)
    } else {
        render_list(app, index, window, cx)
    }
}

#[cfg(test)]
mod tests;
