//! Settings → Workflows: a grid of workflow cards (status, steps, agents) and a resizable
//! GPU canvas + side inspector editor.

mod canvas;

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, ResizableState, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Ctx, error_text, widgets};
use crate::app::{Mode, ProjectEntry, SaioApp};
use crate::flow::{self, FlowIssue, PROJECT_CONCURRENCY_CAP, Severity};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, FailureAction, FlowInput, FlowMode, FlowNode, FlowSettings, NodeConfig, NodeKind,
    READ_ONLY_ROLES, ReworkEdge, SpawnPolicy, WorkflowDefinition, clamp_position,
};
use crate::run::guide;
use crate::theme::{self, Tone};

const PANEL_WIDTH: f32 = 380.0;
const MIN_PANEL: f32 = 260.0;
const MIN_CANVAS: f32 = 280.0;

// ---- Form model (pure) -----------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(super) struct NodeForm {
    pub(super) node: FlowNode,
    pub(super) expiry: u32,
    pub(super) commands: String,
    pub(super) options: String,
    pub(super) brief: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FlowForm {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) nodes: Vec<NodeForm>,
    pub(super) edges: Vec<ReworkEdge>,
    pub(super) settings: FlowSettings,
    pub(super) layout: BTreeMap<String, [f32; 2]>,
}

impl FlowForm {
    fn from_input(input: &FlowInput) -> Self {
        Self {
            name: input.name.clone(),
            description: input.description.clone(),
            nodes: input
                .nodes
                .iter()
                .map(|node| NodeForm {
                    expiry: node.config.expiry_hours.unwrap_or(0),
                    commands: widgets::join(&node.config.commands),
                    options: widgets::join(&node.config.options),
                    brief: node.config.brief.clone(),
                    node: node.clone(),
                })
                .collect(),
            edges: input.rework_edges.clone(),
            settings: input.settings.clone(),
            layout: BTreeMap::new(),
        }
    }

    fn to_input(&self) -> FlowInput {
        let nodes = self
            .nodes
            .iter()
            .map(|form| {
                let mut node = form.node.clone();
                node.config = NodeConfig {
                    expiry_hours: (node.kind == NodeKind::HumanApproval && form.expiry > 0)
                        .then_some(form.expiry),
                    commands: if node.kind == NodeKind::TestPipeline {
                        widgets::lines(&form.commands)
                    } else {
                        vec![]
                    },
                    options: if node.kind == NodeKind::OrchestratorDecision {
                        widgets::lines(&form.options)
                    } else {
                        vec![]
                    },
                    brief: if matches!(node.kind, NodeKind::Agent | NodeKind::HumanApproval) {
                        form.brief.trim().to_owned()
                    } else {
                        String::new()
                    },
                };
                if node.kind != NodeKind::Agent {
                    node.profile_id = None;
                }
                node
            })
            .collect();
        FlowInput {
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            nodes,
            rework_edges: self.edges.clone(),
            settings: self.settings.clone(),
        }
    }

    fn ids(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.node.id.clone()).collect()
    }

    pub(super) fn flow_nodes(&self) -> Vec<FlowNode> {
        self.nodes.iter().map(|n| n.node.clone()).collect()
    }

    fn ids_valid(&self) -> bool {
        let ids = self.ids();
        ids.iter()
            .enumerate()
            .all(|(i, id)| !id.is_empty() && !ids[..i].contains(id))
    }

    fn id_taken(&self, id: &str, except: usize) -> bool {
        self.nodes
            .iter()
            .enumerate()
            .any(|(i, n)| i != except && n.node.id == id)
    }

    fn rename_node(&mut self, index: usize, new_id: &str) -> bool {
        let new_id = new_id.trim();
        if new_id.is_empty() || self.id_taken(new_id, index) {
            return false;
        }
        let old = std::mem::replace(&mut self.nodes[index].node.id, new_id.to_owned());
        let swap = |id: &mut String| {
            if *id == old {
                *id = new_id.to_owned();
            }
        };
        for form in &mut self.nodes {
            form.node.depends_on.iter_mut().for_each(swap);
        }
        for edge in &mut self.edges {
            swap(&mut edge.from);
            swap(&mut edge.to);
        }
        if let Some(at) = self.layout.remove(&old) {
            self.layout.insert(new_id.to_owned(), at);
        }
        true
    }

    pub(super) fn remove_node(&mut self, index: usize) {
        let gone = self.nodes.remove(index).node.id;
        for form in &mut self.nodes {
            form.node.depends_on.retain(|d| *d != gone);
        }
        self.edges.retain(|e| e.from != gone && e.to != gone);
        self.layout.remove(&gone);
    }

    fn move_node(&mut self, index: usize, delta: isize) -> bool {
        let Some(target) = index
            .checked_add_signed(delta)
            .filter(|t| *t < self.nodes.len())
        else {
            return false;
        };
        self.nodes.swap(index, target);
        true
    }

    pub(super) fn connect(&mut self, from: &str, to: &str) -> bool {
        if from == to || !self.nodes.iter().any(|n| n.node.id == from) {
            return false;
        }
        match self.nodes.iter_mut().find(|n| n.node.id == to) {
            Some(n) if !n.node.depends_on.iter().any(|d| d == from) => {
                n.node.depends_on.push(from.to_owned());
                true
            }
            _ => false,
        }
    }

    pub(super) fn disconnect(&mut self, from: &str, to: &str) -> bool {
        let Some(n) = self.nodes.iter_mut().find(|n| n.node.id == to) else {
            return false;
        };
        let before = n.node.depends_on.len();
        n.node.depends_on.retain(|d| d != from);
        n.node.depends_on.len() != before
    }

    fn fresh_id(&self, base: &str) -> String {
        let ids = self.ids();
        (1..)
            .map(|n| {
                if n == 1 {
                    base.to_owned()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| !ids.contains(id))
            .expect("unbounded range")
    }

    pub(super) fn add_node(
        &mut self,
        kind: NodeKind,
        profile_id: Option<String>,
        at: [f32; 2],
    ) -> String {
        let id = self.fresh_id(kind.key());
        let mut at = clamp_position(at).unwrap_or([0.0; 2]);
        for _ in 0..self.nodes.len() + 1 {
            if !self.layout.values().any(|p| *p == at) {
                break;
            }
            at = clamp_position([at[0] + 24.0, at[1] + 24.0]).unwrap_or(at);
        }
        self.layout.insert(id.clone(), at);
        let mut node = FlowNode::new(id.clone(), kind);
        node.profile_id = profile_id;
        node.on_failure.action = self.settings.default_on_failure;
        self.nodes.push(NodeForm {
            node,
            expiry: 0,
            commands: String::new(),
            options: String::new(),
            brief: String::new(),
        });
        id
    }

    fn add_edge(&mut self) {
        if let (Some(first), Some(last)) = (self.nodes.first(), self.nodes.last()) {
            self.edges.push(ReworkEdge {
                from: last.node.id.clone(),
                to: first.node.id.clone(),
                max_loops: 1,
            });
        }
    }
}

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

// ---- Input Sync Helpers ----------------------------------------------------

fn ensure_flow_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    let needs = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .is_some_and(|ed| ed.flow_inputs.is_none());
    if !needs {
        return;
    }
    let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
        return;
    };
    let f = &ed.form;
    let name = cx.new(|cx| InputState::new(window, cx).default_value(f.name.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(f.description.clone()));
    let max_concurrency = cx.new(|cx| {
        InputState::new(window, cx).default_value(f.settings.max_concurrency.to_string())
    });
    let max_loops = cx.new(|cx| {
        InputState::new(window, cx).default_value(f.settings.max_rework_loops.to_string())
    });
    let budget_usd = cx.new(|cx| {
        InputState::new(window, cx).default_value(format!("{:.2}", f.settings.budget_usd))
    });

    let mut subs = Vec::new();
    {
        let r = root.to_path_buf();
        subs.push(
            cx.subscribe_in(&name, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.name = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &description,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.description = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_concurrency,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                            ed.form.settings.max_concurrency = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<u32>() {
                            ed.form.settings.max_concurrency = v;
                        } else {
                            let canonical = ed.form.settings.max_concurrency.to_string();
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_concurrency,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next = widgets::step_u32(
                        ed.form.settings.max_concurrency,
                        action,
                        1,
                        1..=PROJECT_CONCURRENCY_CAP,
                    );
                    ed.form.settings.max_concurrency = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_loops,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                            ed.form.settings.max_rework_loops = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<u32>() {
                            ed.form.settings.max_rework_loops = v;
                        } else {
                            let canonical = ed.form.settings.max_rework_loops.to_string();
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &max_loops,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next =
                        widgets::step_u32(ed.form.settings.max_rework_loops, action, 1, 1..=10);
                    ed.form.settings.max_rework_loops = next;
                    inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &budget_usd,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                    return;
                };
                match ev {
                    InputEvent::Change => {
                        if let Ok(v) = inp.read(cx).value().trim().parse::<f64>()
                            && v.is_finite()
                        {
                            ed.form.settings.budget_usd = v;
                            cx.notify();
                        }
                    }
                    InputEvent::Blur => {
                        let raw = inp.read(cx).value().to_string();
                        if let Ok(v) = raw.trim().parse::<f64>()
                            && v.is_finite()
                        {
                            ed.form.settings.budget_usd = v;
                        } else {
                            let canonical = format!("{:.2}", ed.form.settings.budget_usd);
                            inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
        let r = root;
        subs.push(cx.subscribe_in(
            &budget_usd,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                if let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    let next = widgets::step_f64(
                        ed.form.settings.budget_usd,
                        action,
                        1.0,
                        0.01..=1_000_000.0,
                    );
                    ed.form.settings.budget_usd = next;
                    inp.update(cx, |s, cx| s.set_value(format!("{next:.2}"), window, cx));
                    cx.notify();
                }
            },
        ));
    }

    if let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() {
        ed.flow_inputs = Some(FlowInputs {
            name,
            description,
            max_concurrency,
            max_loops,
            budget_usd,
            _subs: subs,
        });
    }
}

fn ensure_step_inputs(
    app: &mut SaioApp,
    index: usize,
    node_id: &str,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let root = app.projects[index].root.clone();
    let already = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .and_then(|ed| ed.step_inputs.as_ref())
        .is_some_and(|si| si.node_id == node_id);
    if already {
        return;
    }
    let nf = {
        let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
            return;
        };
        let Some(nf) = ed.form.nodes.iter().find(|n| n.node.id == node_id) else {
            return;
        };
        nf.clone()
    };

    let id_input = cx.new(|cx| InputState::new(window, cx).default_value(nf.node.id.clone()));
    let min_instances = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.min_instances.to_string())
    });
    let max_instances = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.max_instances.to_string())
    });
    let concurrency_cap = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.spawn.concurrency_cap.to_string())
    });
    let timeout =
        cx.new(|cx| InputState::new(window, cx).default_value(nf.node.timeout_seconds.to_string()));
    let max_retries = cx.new(|cx| {
        InputState::new(window, cx).default_value(nf.node.on_failure.max_retries.to_string())
    });
    let expiry = cx.new(|cx| InputState::new(window, cx).default_value(nf.expiry.to_string()));
    let commands = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.commands.clone()));
    let options = cx.new(|cx| TextareaState::new(window, cx).default_value(nf.options.clone()));
    let brief_placeholder = app.locale.text("workflows.brief_placeholder").to_owned();
    let brief = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder(brief_placeholder)
            .default_value(nf.brief.clone())
    });

    let mut subs = Vec::new();
    // Step ID: validate live on Change, commit rename on Blur / PressEnter (guarded by entity identity).
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &id_input,
            window,
            move |app, inp, ev: &InputEvent, window, cx| {
                let Some(i) = app.entry_index(&r) else {
                    return;
                };
                let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                    return;
                };
                let Some(cur_id) = ed
                    .step_inputs
                    .as_ref()
                    .filter(|si| si.id == *inp)
                    .map(|si| si.node_id.clone())
                else {
                    return;
                };
                let Some(pos) = ed.form.nodes.iter().position(|n| n.node.id == cur_id) else {
                    return;
                };
                let typed = inp.read(cx).value().to_string();
                let trimmed = typed.trim();
                let invalid = trimmed.is_empty() || ed.form.id_taken(trimmed, pos);
                match ev {
                    InputEvent::Change => {
                        if let Some(si) = ed.step_inputs.as_mut() {
                            si.id_invalid = invalid;
                        }
                        cx.notify();
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        if !invalid && trimmed != cur_id && ed.form.rename_node(pos, trimmed) {
                            let new_id = trimmed.to_owned();
                            ed.renamed(&cur_id, &new_id);
                            if let Some(si) = ed.step_inputs.as_mut() {
                                si.node_id = new_id;
                                si.id_invalid = false;
                            }
                        } else if invalid {
                            inp.update(cx, |s, cx| s.set_value(cur_id.clone(), window, cx));
                            if let Some(si) = ed.step_inputs.as_mut() {
                                si.id_invalid = false;
                            }
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        ));
    }

    macro_rules! bind_node_u32 {
        ($field:ident, $inp:expr, $step:expr, $range:expr, $get:expr, $set:expr) => {{
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &InputEvent, window, cx| {
                    let Some(i) = app.entry_index(&r) else {
                        return;
                    };
                    let Some(ed) = app.projects[i].screens.workflows.editing.as_mut() else {
                        return;
                    };
                    let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.$field == *inp)
                        .map(|si| si.node_id.clone())
                    else {
                        return;
                    };
                    let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur) else {
                        return;
                    };
                    match ev {
                        InputEvent::Change => {
                            if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                                ($set)(nf, v);
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            let raw = inp.read(cx).value().to_string();
                            if let Ok(v) = raw.trim().parse::<u32>() {
                                ($set)(nf, v);
                            } else {
                                let canonical = ($get)(nf).to_string();
                                inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                },
            ));
            let r = root.to_path_buf();
            subs.push(cx.subscribe_in(
                &$inp,
                window,
                move |app, inp, ev: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(action) = *ev;
                    if let Some(i) = app.entry_index(&r)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        && let Some(cur) = ed
                            .step_inputs
                            .as_ref()
                            .filter(|si| si.$field == *inp)
                            .map(|si| si.node_id.clone())
                        && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        let next = widgets::step_u32(($get)(nf), action, $step, $range);
                        ($set)(nf, next);
                        inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                        cx.notify();
                    }
                },
            ));
        }};
    }

    bind_node_u32!(
        min_instances,
        min_instances,
        1,
        1..=32,
        |n: &NodeForm| n.node.spawn.min_instances,
        |n: &mut NodeForm, v| n.node.spawn.min_instances = v
    );
    bind_node_u32!(
        max_instances,
        max_instances,
        1,
        1..=32,
        |n: &NodeForm| n.node.spawn.max_instances,
        |n: &mut NodeForm, v| n.node.spawn.max_instances = v
    );
    bind_node_u32!(
        concurrency_cap,
        concurrency_cap,
        1,
        1..=PROJECT_CONCURRENCY_CAP,
        |n: &NodeForm| n.node.spawn.concurrency_cap,
        |n: &mut NodeForm, v| n.node.spawn.concurrency_cap = v
    );
    bind_node_u32!(
        timeout,
        timeout,
        30,
        1..=86_400,
        |n: &NodeForm| n.node.timeout_seconds,
        |n: &mut NodeForm, v| n.node.timeout_seconds = v
    );
    bind_node_u32!(
        max_retries,
        max_retries,
        1,
        0..=10,
        |n: &NodeForm| n.node.on_failure.max_retries,
        |n: &mut NodeForm, v| n.node.on_failure.max_retries = v
    );
    bind_node_u32!(
        expiry,
        expiry,
        1,
        0..=720,
        |n: &NodeForm| n.expiry,
        |n: &mut NodeForm, v| n.expiry = v
    );

    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &commands,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.commands == *inp)
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    nf.commands = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(
            cx.subscribe_in(&options, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.options == *inp)
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    nf.options = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }
    {
        let r = root;
        subs.push(
            cx.subscribe_in(&brief, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed
                        .step_inputs
                        .as_ref()
                        .filter(|si| si.brief == *inp)
                        .map(|si| si.node_id.clone())
                    && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    nf.brief = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }

    if let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() {
        ed.step_inputs = Some(StepInputs {
            node_id: nf.node.id,
            id: id_input,
            id_invalid: false,
            min_instances,
            max_instances,
            concurrency_cap,
            timeout,
            max_retries,
            expiry,
            commands,
            options,
            brief,
            _subs: subs,
        });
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

// ---- List ------------------------------------------------------------------

fn render_list(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let (flows_res, agents_res) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return div().into_any_element();
        };
        (
            ws.store.flows(),
            ws.store.agents().map_err(|e| error_text(loc, &e)),
        )
    };

    let r_guided = root.to_path_buf();
    let r_new = root.to_path_buf();
    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("workflows-new-guided")
                .secondary()
                .small()
                .icon(theme::icon::WORKFLOW)
                .label(loc.text("workflows.new_guided").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_guided) {
                        let loc = app.locale;
                        let agents = match &app.projects[i].mode {
                            Mode::Project(ws) => ws.store.agents().unwrap_or_default(),
                            _ => Vec::new(),
                        };
                        app.projects[i].screens.workflows.editing =
                            Some(Editing::guided_template(&agents, loc));
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("workflows-new")
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.new").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_new) {
                        app.projects[i].screens.workflows.open_new();
                        cx.notify();
                    }
                })),
        )
        .into_any_element();

    let body: AnyElement = match flows_res {
        Err(err) => theme::notice(Tone::Danger, error_text(loc, &err), cx).into_any_element(),
        Ok(flows) if flows.is_empty() => theme::empty_state(
            theme::icon::WORKFLOW,
            loc.text("workflows.title").to_owned(),
            loc.text("workflows.empty").to_owned(),
            None,
            cx,
        )
        .into_any_element(),
        Ok(flows) => {
            let mut wrap = v_flex().w_full().gap(px(theme::SECTION_GAP));
            if let Err(err_text) = &agents_res {
                wrap = wrap.child(theme::notice(Tone::Danger, err_text.clone(), cx));
            }
            let agents_ok = agents_res.as_deref().ok();
            let avail: f32 = window.viewport_size().width.into();
            let cols = theme::grid_columns((avail - 320.0).max(340.0), 340.0, 14.0);
            for chunk in flows.chunks(cols) {
                let mut row = h_flex().w_full().items_stretch().gap(px(14.0));
                for flow in chunk {
                    let is_guided =
                        agents_ok.is_some_and(|agents| guide::guided_stages(flow, agents).is_ok());
                    let badge = agents_ok.map(|agents| {
                        let issues = flow::validate(&FlowInput::from_definition(flow), agents);
                        let (tone, key) = status_of(&issues);
                        theme::badge(tone, loc.text(key).to_owned(), cx)
                    });
                    let mut summary =
                        format!("{} {}", loc.text("workflows.steps"), flow.nodes.len());
                    let ch = chain(&flow.nodes);
                    if !ch.is_empty() {
                        summary = format!("{summary} \u{b7} {ch}");
                    }
                    let agent_chips = agents_ok.map(|agents| {
                        let mut used: Vec<&str> = Vec::new();
                        for id in flow.nodes.iter().filter_map(|n| n.profile_id.as_deref()) {
                            if !used.contains(&id) {
                                used.push(id);
                            }
                        }
                        if used.is_empty() {
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .child(loc.text("workflows.no_agents").to_owned())
                                .into_any_element()
                        } else {
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(used.into_iter().map(|id| {
                                    let name = match agents.iter().find(|a| a.id == id) {
                                        Some(a) if a.enabled => a.name.clone(),
                                        Some(a) => loc.format(
                                            "workflows.profile_disabled",
                                            &[("name", &a.name)],
                                        ),
                                        None => loc.text("workflows.agent_missing").to_owned(),
                                    };
                                    theme::chip(name, cx)
                                }))
                                .into_any_element()
                        }
                    });
                    let updated =
                        loc.format("workflows.updated", &[("date", &date(&flow.updated_at))]);
                    let flow_edit = flow.clone();
                    let flow_dup = flow.clone();
                    let r_edit = root.to_path_buf();
                    let r_dup = root.to_path_buf();

                    row = row.child(
                        theme::card(cx)
                            .flex_1()
                            .min_w_0()
                            .gap(px(10.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(theme::mono_chip(
                                                format!("v{}", flow.version),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(15.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(s.text)
                                                    .truncate()
                                                    .child(flow.name.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .flex_shrink_0()
                                            .when(is_guided, |r| {
                                                r.child(theme::tone_chip(
                                                    Tone::Info,
                                                    loc.text("workflows.guided.badge").to_owned(),
                                                    cx,
                                                ))
                                            })
                                            .when_some(badge, |r, b| r.child(b)),
                                    ),
                            )
                            .when(!flow.description.is_empty(), |card| {
                                card.child(
                                    div()
                                        .text_sm()
                                        .text_color(s.secondary)
                                        .truncate()
                                        .child(flow.description.clone()),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(s.muted)
                                    .truncate()
                                    .child(summary),
                            )
                            .when_some(agent_chips, |card, chips| card.child(chips))
                            .child(
                                h_flex()
                                    .w_full()
                                    .pt(px(4.0))
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_xs().text_color(s.muted).child(updated))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "wf-dup-{}",
                                                    flow.id
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label(loc.text("workflows.duplicate").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    if let Some(i) = app.entry_index(&r_dup) {
                                                        let loc = app.locale;
                                                        app.projects[i].screens.workflows.editing =
                                                            Some(duplicate(&flow_dup, loc));
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "wf-edit-{}",
                                                    flow.id
                                                )))
                                                .secondary()
                                                .xsmall()
                                                .label(loc.text("common.edit").to_owned())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    if let Some(i) = app.entry_index(&r_edit) {
                                                        app.projects[i].screens.workflows.editing =
                                                            Some(Editing::from_definition(
                                                                &flow_edit,
                                                            ));
                                                        cx.notify();
                                                    }
                                                })),
                                            ),
                                    ),
                            ),
                    );
                }
                for _ in chunk.len()..cols {
                    row = row.child(div().flex_1());
                }
                wrap = wrap.child(row);
            }
            wrap.into_any_element()
        }
    };

    theme::page(
        loc.text("workflows.title").to_owned(),
        None,
        Some(header_actions),
        body,
        cx,
    )
    .into_any_element()
}

// ---- Editor ----------------------------------------------------------------

fn render_editor(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();

    let (agents, agents_error) = {
        let Mode::Project(ws) = &app.projects[index].mode else {
            return div().into_any_element();
        };
        match ws.store.agents() {
            Ok(a) => (a, None),
            Err(e) => (Vec::new(), Some(error_text(loc, &e))),
        }
    };

    ensure_flow_inputs(app, index, window, cx);
    let selected_step_id = app.projects[index]
        .screens
        .workflows
        .editing
        .as_ref()
        .and_then(|ed| ed.selected.clone());
    if let Some(sid) = &selected_step_id {
        ensure_step_inputs(app, index, sid, window, cx);
    }

    let (input, dirty, is_new, ids_valid, id_input_invalid, saved_info, confirm_leave, split_state) = {
        let Some(ed) = app.projects[index].screens.workflows.editing.as_mut() else {
            return div().into_any_element();
        };
        let split = ed
            .split_state
            .get_or_insert_with(|| cx.new(|_| ResizableState::default()))
            .clone();
        let pending_id_dirty = ed.step_inputs.as_ref().is_some_and(|si| {
            let typed = si.id.read(cx).value();
            typed.trim() != si.node_id
        });
        let id_invalid = ed.step_inputs.as_ref().is_some_and(|si| si.id_invalid);
        (
            ed.form.to_input(),
            ed.dirty() || pending_id_dirty,
            ed.id.is_none(),
            ed.form.ids_valid(),
            id_invalid,
            ed.saved.clone(),
            ed.confirm_leave,
            split,
        )
    };

    let issues = flow::validate(&input, &agents);
    let has_errors = flow::has_errors(&issues);
    let can_save = !has_errors
        && ids_valid
        && !id_input_invalid
        && !input.name.is_empty()
        && (dirty || is_new);
    let reason = if has_errors {
        Some("workflows.blocked")
    } else if input.name.is_empty() {
        Some("workflows.canvas.name_needed")
    } else if !ids_valid || id_input_invalid {
        Some("workflows.id_invalid")
    } else {
        None
    };

    let title = if input.name.is_empty() {
        loc.text("workflows.new_title").to_owned()
    } else {
        input.name.clone()
    };

    let r_back = root.to_path_buf();
    let r_rev = root.to_path_buf();
    let r_save = root.to_path_buf();

    let header = h_flex()
        .w_full()
        .px(px(20.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(s.border)
        .bg(s.surface)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(10.0))
                .child(
                    Button::new("wf-editor-back")
                        .ghost()
                        .small()
                        .icon(theme::icon::ARROW_LEFT)
                        .label(loc.text("common.back").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_back)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            {
                                if ed.dirty() {
                                    ed.confirm_leave = true;
                                } else {
                                    app.projects[i].screens.workflows.editing = None;
                                }
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .truncate()
                        .child(title),
                )
                .when_some(saved_info, |row, (ver, updated)| {
                    let v = ver.to_string();
                    let u = date(&updated);
                    row.child(div().text_xs().text_color(s.muted).child(loc.format(
                        "workflows.version_info",
                        &[("version", &v), ("updated", &u)],
                    )))
                }),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .when_some(reason, |row, key| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(loc.text(key).to_owned()),
                    )
                })
                .when(dirty, |row| {
                    row.child(theme::badge(
                        Tone::Warning,
                        loc.text("workflows.unsaved").to_owned(),
                        cx,
                    ))
                })
                .child(
                    Button::new("wf-editor-revert")
                        .secondary()
                        .small()
                        .label(loc.text("workflows.revert").to_owned())
                        .disabled(!dirty)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_rev)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            {
                                revert_edits(ed);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new("wf-editor-save")
                        .primary()
                        .small()
                        .label(loc.text("common.save").to_owned())
                        .disabled(!can_save)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let Some(i) = app.entry_index(&r_save) else {
                                return;
                            };
                            let pending_rename = app.projects[i]
                                .screens
                                .workflows
                                .editing
                                .as_ref()
                                .and_then(|ed| ed.step_inputs.as_ref())
                                .map(|si| (si.node_id.clone(), si.id.read(cx).value().to_string()));
                            let ProjectEntry {
                                root: entry_root,
                                runner,
                                mode: Mode::Project(ws),
                                screens,
                                ..
                            } = &mut app.projects[i]
                            else {
                                return;
                            };
                            if let Some(ed) = screens.workflows.editing.as_mut() {
                                // Commit any pending step ID edit before saving; block if invalid.
                                if let Some((cur_id, typed)) = pending_rename {
                                    let trimmed = typed.trim();
                                    if trimmed != cur_id
                                        && let Some(pos) =
                                            ed.form.nodes.iter().position(|n| n.node.id == cur_id)
                                    {
                                        if ed.form.rename_node(pos, trimmed) {
                                            let new_id = trimmed.to_owned();
                                            ed.renamed(&cur_id, &new_id);
                                            if let Some(si) = ed.step_inputs.as_mut() {
                                                si.node_id = new_id;
                                                si.id_invalid = false;
                                            }
                                        } else {
                                            if let Some(si) = ed.step_inputs.as_mut() {
                                                si.id_invalid = true;
                                            }
                                            cx.notify();
                                            return;
                                        }
                                    }
                                }
                                let mut ctx = Ctx {
                                    ws,
                                    locale: app.locale,
                                    toasts: &mut app.toasts,
                                    root: entry_root,
                                    runner: runner.as_ref(),
                                };
                                save_edits(ed, &mut ctx);
                            }
                            cx.notify();
                        })),
                ),
        );

    let canvas_el = canvas::render(app, index, &root, &issues, &agents, cx);
    let inspector_el = render_inspector(app, index, &root, &issues, &agents, cx);

    let room: f32 = window.viewport_size().width.into();
    let max_panel = (room * 0.55).min(room - MIN_CANVAS).max(MIN_PANEL);
    let default_panel = PANEL_WIDTH.min(max_panel);

    let leave_overlay = confirm_leave.then(|| {
        let overlay_bg = cx.theme().overlay;
        let r_keep = root.to_path_buf();
        let r_keep_bg = root.to_path_buf();
        let r_leave = root.to_path_buf();
        div()
            .id("wf-leave-backdrop")
            .absolute()
            .inset_0()
            .bg(overlay_bg)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r_keep_bg)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    {
                        ed.confirm_leave = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                theme::card(cx)
                    .w(px(400.0))
                    .gap(px(14.0))
                    .shadow_xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(loc.text("workflows.leave_title").to_owned()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(s.secondary)
                            .child(loc.text("workflows.leave_body").to_owned()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .pt(px(8.0))
                            .border_t_1()
                            .border_color(s.border)
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new("wf-leave-keep")
                                    .secondary()
                                    .small()
                                    .label(loc.text("workflows.keep_editing").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_keep)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
                                        {
                                            ed.confirm_leave = false;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("wf-leave-discard")
                                    .danger()
                                    .small()
                                    .label(loc.text("workflows.leave").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_leave) {
                                            app.projects[i].screens.workflows.editing = None;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    });

    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .size_full()
                .child(header)
                .when_some(agents_error, |col, err| {
                    col.child(div().px(px(16.0)).pt(px(10.0)).child(theme::notice(
                        Tone::Danger,
                        err,
                        cx,
                    )))
                })
                .child(
                    div().flex_1().min_h_0().w_full().p(px(12.0)).child(
                        h_resizable("wf-editor-split")
                            .with_state(&split_state)
                            .child(
                                resizable_panel()
                                    .size_range(px(MIN_CANVAS)..px(4000.0))
                                    .child(canvas_el),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(default_panel))
                                    .size_range(px(MIN_PANEL)..px(max_panel))
                                    .child(div().size_full().pl(px(10.0)).child(inspector_el)),
                            ),
                    ),
                ),
        )
        .when_some(leave_overlay, |wrap, ov| wrap.child(ov))
        .into_any_element()
}

// ---- Side Inspector --------------------------------------------------------

fn render_inspector(
    app: &SaioApp,
    index: usize,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let Some(ed) = app.projects[index].screens.workflows.editing.as_ref() else {
        return div().into_any_element();
    };
    let selected_pos = ed
        .selected
        .as_ref()
        .and_then(|id| ed.form.nodes.iter().position(|n| n.node.id == *id));

    let content: AnyElement = match selected_pos {
        Some(pos) => render_step_inspector(app, ed, pos, root, issues, agents, cx),
        None => render_flow_inspector(app, ed, root, issues, agents, cx),
    };

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(4.0))
        .gap(px(12.0))
        .child(content)
        .into_any_element()
}

fn render_flow_inspector(
    app: &SaioApp,
    ed: &Editing,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);

    // 1. Validation block.
    let validation_el: AnyElement = if issues.is_empty() {
        theme::badge(
            Tone::Success,
            loc.text("workflows.no_issues").to_owned(),
            cx,
        )
        .into_any_element()
    } else if flow::has_errors(issues) {
        theme::section(
            loc.text("workflows.validation").to_owned(),
            None,
            render_issue_list(issues, root, loc, cx),
            cx,
        )
        .into_any_element()
    } else {
        let count = issues.len().to_string();
        let title = loc.format("workflows.validation_warnings", &[("count", &count)]);
        let r_warn = root.to_path_buf();
        let open = ed.warnings_open;
        theme::card(cx)
            .w_full()
            .gap(px(8.0))
            .child(
                h_flex()
                    .id("wf-warnings-toggle")
                    .cursor_pointer()
                    .items_center()
                    .gap(px(6.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_warn)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
                            ed.warnings_open = !ed.warnings_open;
                            cx.notify();
                        }
                    }))
                    .child(
                        Icon::new(if open {
                            theme::icon::CHEVRON_DOWN
                        } else {
                            theme::icon::CHEVRON_RIGHT
                        })
                        .xsmall()
                        .text_color(s.muted),
                    )
                    .child(theme::subheading(title, cx)),
            )
            .when(open, |card| {
                card.child(render_issue_list(issues, root, loc, cx))
            })
            .into_any_element()
    };

    // 1b. Guided conversations eligibility & stage preview.
    let live_input = ed.form.to_input();
    let guided_el: AnyElement =
        match guide::check_guided_input(&live_input.nodes, &live_input.rework_edges, agents) {
            Ok(stages) => {
                let mut body = v_flex().w_full().gap(px(6.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(theme::badge(
                            Tone::Info,
                            loc.text("workflows.guided.ready").to_owned(),
                            cx,
                        )),
                );
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .child(loc.text("workflows.guided.stages_hint").to_owned()),
                );
                for (si, stage) in stages.iter().enumerate() {
                    let has_brief = ed
                        .form
                        .nodes
                        .iter()
                        .find(|n| n.node.id == stage.node_id)
                        .is_some_and(|n| !n.brief.trim().is_empty());
                    let meta_key = if stage.gate {
                        "workflows.guided.stage_gate"
                    } else if has_brief {
                        "workflows.guided.stage_custom"
                    } else {
                        "workflows.guided.stage_profile"
                    };
                    let nid = stage.node_id.clone();
                    let r_go = root.to_path_buf();
                    body = body.child(
                        h_flex()
                            .id(("wf-guided-stage", si))
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(s.elevated)
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|st| st.bg(s.hover))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_go)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    ed.selected = Some(nid.clone());
                                    ed.focus = Some(nid.clone());
                                    ed.canvas.edge = None;
                                    ed.step_inputs = None;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(s.text)
                                    .truncate()
                                    .child(format!("{}. {}", si + 1, stage.title)),
                            )
                            .child(theme::chip(loc.text(meta_key).to_owned(), cx)),
                    );
                }
                theme::section(
                    loc.text("workflows.guided.title").to_owned(),
                    None,
                    body,
                    cx,
                )
                .into_any_element()
            }
            Err(reason) => theme::section(
                loc.text("workflows.guided.title").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .child(theme::badge(
                        Tone::Neutral,
                        loc.text("workflows.guided.orchestrated_only").to_owned(),
                        cx,
                    ))
                    .child(
                        div().text_xs().text_color(s.muted).child(
                            loc.text(&format!("workflows.guided.reason.{}", reason.key()))
                                .to_owned(),
                        ),
                    ),
                cx,
            )
            .into_any_element(),
        };

    // 2. Keyboard-accessible steps list.
    let steps_list = (!ed.form.nodes.is_empty()).then(|| {
        let mut col = v_flex().w_full().gap(px(4.0));
        for (idx, nf) in ed.form.nodes.iter().enumerate() {
            let id = nf.node.id.clone();
            let kind = loc
                .text(&format!("workflows.kind.{}", nf.node.kind.key()))
                .to_owned();
            let r_go = root.to_path_buf();
            col = col.child(
                Button::new(("wf-step-jump", idx))
                    .ghost()
                    .xsmall()
                    .label(format!("{id} \u{b7} {kind}"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r_go)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
                            ed.selected = Some(id.clone());
                            ed.focus = Some(id.clone());
                            ed.canvas.edge = None;
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    })),
            );
        }
        theme::section(loc.text("workflows.steps").to_owned(), None, col, cx)
    });

    // 3. General (name & description) + Settings.
    let general_and_settings = ed.flow_inputs.as_ref().map(|fi| {
        let mode = ed.form.settings.mode;
        let def_fail = ed.form.settings.default_on_failure;
        let cap = PROJECT_CONCURRENCY_CAP.to_string();

        let h1 = cx.entity().clone();
        let r1 = root.to_path_buf();
        let mode_select = Button::new("wf-mode-select")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.mode.{}", mode.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for m in FlowMode::ALL {
                    let h = h1.clone();
                    let r = r1.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.mode.{}", m.key())).to_owned(),
                        )
                        .checked(mode == m)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    ed.form.settings.mode = m;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        let h2 = cx.entity().clone();
        let r2 = root.to_path_buf();
        let fail_select = Button::new("wf-def-fail-select")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.failure.{}", def_fail.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for fa in FailureAction::ALL {
                    let h = h2.clone();
                    let r = r2.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.failure.{}", fa.key()))
                                .to_owned(),
                        )
                        .checked(def_fail == fa)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                {
                                    ed.form.settings.default_on_failure = fa;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            });

        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(theme::section(
                "",
                None,
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(widgets::field(
                        loc.text("workflows.name").to_owned(),
                        None,
                        Input::new(&fi.name).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.description").to_owned(),
                        None,
                        Textarea::new(&fi.description).h(px(64.0)),
                        cx,
                    )),
                cx,
            ))
            .child(theme::section(
                loc.text("workflows.settings").to_owned(),
                None,
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(widgets::field(
                        loc.text("workflows.max_concurrency").to_owned(),
                        Some(loc.format("workflows.cap_hint", &[("cap", &cap)]).into()),
                        NumberInput::new(&fi.max_concurrency).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.max_loops").to_owned(),
                        None,
                        NumberInput::new(&fi.max_loops).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.budget").to_owned(),
                        None,
                        NumberInput::new(&fi.budget_usd).small(),
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.mode").to_owned(),
                        None,
                        mode_select,
                        cx,
                    ))
                    .child(widgets::field(
                        loc.text("workflows.default_failure").to_owned(),
                        None,
                        fail_select,
                        cx,
                    )),
                cx,
            ))
    });

    // 4. Rework edges.
    let ids = ed.form.ids();
    let mut rework_body = v_flex().w_full().gap(px(8.0));
    if ed.form.edges.is_empty() {
        rework_body = rework_body.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(loc.text("workflows.rework_empty").to_owned()),
        );
    } else {
        for (ei, edge) in ed.form.edges.iter().enumerate() {
            let h_from = cx.entity().clone();
            let r_from = root.to_path_buf();
            let ids_from = ids.clone();
            let cur_from = edge.from.clone();

            let h_to = cx.entity().clone();
            let r_to = root.to_path_buf();
            let ids_to = ids.clone();
            let cur_to = edge.to.clone();

            let r_dec = root.to_path_buf();
            let r_inc = root.to_path_buf();
            let r_rm = root.to_path_buf();

            rework_body = rework_body.child(
                v_flex()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(s.elevated)
                    .border_1()
                    .border_color(s.border)
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                Button::new(("wf-rw-from", ei))
                                    .secondary()
                                    .xsmall()
                                    .label(format!(
                                        "{}: {}",
                                        loc.text("workflows.rework_from"),
                                        cur_from
                                    ))
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for opt in &ids_from {
                                            let h = h_from.clone();
                                            let r = r_from.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_from)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(i) = app.entry_index(&r)
                                                                && let Some(ed) = app.projects[i]
                                                                    .screens
                                                                    .workflows
                                                                    .editing
                                                                    .as_mut()
                                                                && let Some(e) =
                                                                    ed.form.edges.get_mut(ei)
                                                            {
                                                                e.from = val.clone();
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            )
                            .child(
                                Button::new(("wf-rw-to", ei))
                                    .secondary()
                                    .xsmall()
                                    .label(format!(
                                        "{}: {}",
                                        loc.text("workflows.rework_to"),
                                        cur_to
                                    ))
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for opt in &ids_to {
                                            let h = h_to.clone();
                                            let r = r_to.clone();
                                            let val = opt.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(opt.clone())
                                                    .checked(*opt == cur_to)
                                                    .on_click(move |_, _, cx| {
                                                        h.update(cx, |app, cx| {
                                                            if let Some(i) = app.entry_index(&r)
                                                                && let Some(ed) = app.projects[i]
                                                                    .screens
                                                                    .workflows
                                                                    .editing
                                                                    .as_mut()
                                                                && let Some(e) =
                                                                    ed.form.edges.get_mut(ei)
                                                            {
                                                                e.to = val.clone();
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(s.muted)
                                            .child(loc.text("workflows.rework_loops").to_owned()),
                                    )
                                    .child(
                                        Button::new(("wf-rw-dec", ei))
                                            .secondary()
                                            .xsmall()
                                            .icon(theme::icon::MINUS)
                                            .disabled(edge.max_loops <= 1)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(i) = app.entry_index(&r_dec)
                                                    && let Some(ed) = app.projects[i]
                                                        .screens
                                                        .workflows
                                                        .editing
                                                        .as_mut()
                                                    && let Some(e) = ed.form.edges.get_mut(ei)
                                                {
                                                    e.max_loops =
                                                        e.max_loops.saturating_sub(1).max(1);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(theme::mono_chip(edge.max_loops.to_string(), cx))
                                    .child(
                                        Button::new(("wf-rw-inc", ei))
                                            .secondary()
                                            .xsmall()
                                            .icon(theme::icon::PLUS)
                                            .disabled(edge.max_loops >= 10)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(i) = app.entry_index(&r_inc)
                                                    && let Some(ed) = app.projects[i]
                                                        .screens
                                                        .workflows
                                                        .editing
                                                        .as_mut()
                                                    && let Some(e) = ed.form.edges.get_mut(ei)
                                                {
                                                    e.max_loops = (e.max_loops + 1).min(10);
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            )
                            .child(
                                Button::new(("wf-rw-rm", ei))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .tooltip(loc.text("common.remove").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_rm)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
                                            && ei < ed.form.edges.len()
                                        {
                                            ed.form.edges.remove(ei);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            );
        }
    }

    let r_add_edge = root.to_path_buf();
    rework_body = rework_body.child(
        Button::new("wf-rw-add")
            .secondary()
            .xsmall()
            .icon(theme::icon::PLUS)
            .label(loc.text("workflows.rework_add").to_owned())
            .disabled(ed.form.nodes.len() < 2)
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_add_edge)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.form.add_edge();
                    cx.notify();
                }
            })),
    );

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(validation_el)
        .child(guided_el)
        .when_some(steps_list, |col, el| col.child(el))
        .when_some(general_and_settings, |col, el| col.child(el))
        .child(theme::section(
            loc.text("workflows.rework").to_owned(),
            None,
            rework_body,
            cx,
        ))
        .into_any_element()
}

fn render_issue_list(
    issues: &[FlowIssue],
    root: &Path,
    loc: Locale,
    cx: &mut Context<SaioApp>,
) -> Div {
    let mut col = v_flex().w_full().gap(px(6.0));
    for (idx, issue) in issues.iter().enumerate() {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        let text = issue_text(loc, issue);
        let shown = match &issue.node_id {
            Some(id) => format!("{id}: {text}"),
            None => text,
        };
        if let Some(node_id) = &issue.node_id {
            let nid = node_id.clone();
            let r = root.to_path_buf();
            col = col.child(
                div()
                    .id(("wf-issue-go", idx))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&r)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        {
                            ed.selected = Some(nid.clone());
                            ed.focus = Some(nid.clone());
                            ed.canvas.edge = None;
                            ed.step_inputs = None;
                            cx.notify();
                        }
                    }))
                    .child(theme::notice(tone, shown, cx)),
            );
        } else {
            col = col.child(theme::notice(tone, shown, cx));
        }
    }
    col
}

fn render_step_inspector(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    root: &Path,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let nf = &ed.form.nodes[pos];
    let node = &nf.node;
    let node_id = node.id.clone();
    let Some(si) = ed.step_inputs.as_ref() else {
        return div().into_any_element();
    };

    let flow_level: Vec<&FlowIssue> = issues.iter().filter(|i| i.node_id.is_none()).collect();
    let step_issues: Vec<&FlowIssue> = issues
        .iter()
        .filter(|i| i.node_id.as_deref() == Some(&node_id))
        .collect();

    let r_back = root.to_path_buf();
    let r_up = root.to_path_buf();
    let r_down = root.to_path_buf();
    let r_rm = root.to_path_buf();
    let id_rm = node_id.clone();
    let total_nodes = ed.form.nodes.len();

    // Kind dropdown.
    let h_kind = cx.entity().clone();
    let r_kind = root.to_path_buf();
    let cur_kind = node.kind;
    let kind_select = Button::new("wf-step-kind")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.kind.{}", cur_kind.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for k in NodeKind::ALL {
                let h = h_kind.clone();
                let r = r_kind.clone();
                menu = menu.item(
                    PopupMenuItem::new(loc.text(&format!("workflows.kind.{}", k.key())).to_owned())
                        .checked(cur_kind == k)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r)
                                    && let Some(ed) =
                                        app.projects[i].screens.workflows.editing.as_mut()
                                    && let Some(cur) = ed.selected.clone()
                                    && let Some(n) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                {
                                    n.node.kind = k;
                                    if k != NodeKind::Agent {
                                        n.node.profile_id = None;
                                        n.node.write_override = false;
                                    }
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });

    // Agent profile dropdown (when Agent).
    let profile_field = (node.kind == NodeKind::Agent).then(|| {
        let cur_prof = node.profile_id.clone().unwrap_or_default();
        let prof_label = if cur_prof.is_empty() {
            loc.text("workflows.profile_choose").to_owned()
        } else {
            agents
                .iter()
                .find(|a| a.id == cur_prof)
                .map(|a| {
                    if a.enabled {
                        a.name.clone()
                    } else {
                        loc.format("workflows.profile_disabled", &[("name", &a.name)])
                    }
                })
                .unwrap_or_else(|| cur_prof.clone())
        };
        let h_prof = cx.entity().clone();
        let r_prof = root.to_path_buf();
        let agents_menu = agents.to_vec();
        widgets::field(
            loc.text("workflows.profile").to_owned(),
            None,
            Button::new("wf-step-profile")
                .secondary()
                .small()
                .label(prof_label)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for a in &agents_menu {
                        let h = h_prof.clone();
                        let r = r_prof.clone();
                        let aid = a.id.clone();
                        let label = if a.enabled {
                            a.name.clone()
                        } else {
                            loc.format("workflows.profile_disabled", &[("name", &a.name)])
                        };
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(cur_prof == a.id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(i) = app.entry_index(&r)
                                            && let Some(ed) =
                                                app.projects[i].screens.workflows.editing.as_mut()
                                            && let Some(cur) = ed.selected.clone()
                                            && let Some(n) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                        {
                                            n.node.profile_id = Some(aid.clone());
                                            n.node.write_override = false;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
            cx,
        )
    });

    // Spawn policy dropdown.
    let h_spawn = cx.entity().clone();
    let r_spawn = root.to_path_buf();
    let cur_spawn = node.spawn.policy;
    let spawn_select = Button::new("wf-step-spawn")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.spawn.{}", cur_spawn.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for sp in SpawnPolicy::ALL {
                let h = h_spawn.clone();
                let r = r_spawn.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.spawn.{}", sp.key()))
                            .to_owned(),
                    )
                    .checked(cur_spawn == sp)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                                && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                            {
                                n.node.spawn.policy = sp;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    // On failure dropdown.
    let h_fail = cx.entity().clone();
    let r_fail = root.to_path_buf();
    let cur_fail = node.on_failure.action;
    let fail_select = Button::new("wf-step-fail")
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.failure.{}", cur_fail.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for fa in FailureAction::ALL {
                let h = h_fail.clone();
                let r = r_fail.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.failure.{}", fa.key()))
                            .to_owned(),
                    )
                    .checked(cur_fail == fa)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            if let Some(i) = app.entry_index(&r)
                                && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                                && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                            {
                                n.node.on_failure.action = fa;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    // Dependencies checkboxes.
    let others: Vec<String> = ed
        .form
        .ids()
        .into_iter()
        .filter(|id| id != &node_id)
        .collect();
    let deps_block = v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(loc.text("workflows.depends_on").to_owned()),
        )
        .when(others.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child(loc.text("workflows.depends_none").to_owned()),
            )
        })
        .child(h_flex().w_full().flex_wrap().gap(px(10.0)).children(
            others.into_iter().enumerate().map(|(di, dep_id)| {
                let on = node.depends_on.contains(&dep_id);
                let r_dep = root.to_path_buf();
                let dep_clone = dep_id.clone();
                widgets::checkbox(
                    ("wf-dep", di),
                    dep_id,
                    on,
                    cx.listener(move |app, next: &bool, _, cx| {
                        if let Some(i) = app.entry_index(&r_dep)
                            && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                            && let Some(cur) = ed.selected.clone()
                            && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                        {
                            if *next {
                                if !n.node.depends_on.contains(&dep_clone) {
                                    n.node.depends_on.push(dep_clone.clone());
                                }
                            } else {
                                n.node.depends_on.retain(|d| d != &dep_clone);
                            }
                            cx.notify();
                        }
                    }),
                )
            }),
        ));

    // Read-only override role check.
    let ro_role = node
        .profile_id
        .as_ref()
        .filter(|_| node.kind == NodeKind::Agent)
        .and_then(|id| agents.iter().find(|a| a.id == *id))
        .map(|a| a.role.as_str())
        .filter(|role| READ_ONLY_ROLES.contains(role))
        .map(str::to_owned);

    let r_appr = root.to_path_buf();
    let r_ovr = root.to_path_buf();

    let card = theme::card(cx)
        .w_full()
        .gap(px(12.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(theme::chip(
                    loc.text(&format!("workflows.kind.{}", node.kind.key()))
                        .to_owned(),
                    cx,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new("wf-step-up")
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::ARROW_UP)
                                .tooltip(loc.text("workflows.move_up").to_owned())
                                .disabled(pos == 0)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_up)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        ed.form.move_node(pos, -1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("wf-step-down")
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::ARROW_DOWN)
                                .tooltip(loc.text("workflows.move_down").to_owned())
                                .disabled(pos + 1 >= total_nodes)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_down)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        ed.form.move_node(pos, 1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("wf-step-remove")
                                .danger()
                                .xsmall()
                                .icon(theme::icon::TRASH)
                                .tooltip(loc.text("workflows.remove_step").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&r_rm)
                                        && let Some(ed) =
                                            app.projects[i].screens.workflows.editing.as_mut()
                                    {
                                        canvas::remove_step_from_ed(ed, &id_rm);
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .child(widgets::field(
            loc.text("workflows.step_id").to_owned(),
            None,
            Input::new(&si.id).small(),
            cx,
        ))
        .when(si.id_invalid, |col| {
            col.child(theme::notice(
                Tone::Danger,
                loc.text("workflows.id_invalid").to_owned(),
                cx,
            ))
        })
        .child(widgets::field(
            loc.text("workflows.kind").to_owned(),
            None,
            kind_select,
            cx,
        ))
        .when_some(profile_field, |col, pf| col.child(pf))
        .child(widgets::field(
            loc.text("workflows.spawn_policy").to_owned(),
            None,
            spawn_select,
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.min_instances").to_owned(),
                    None,
                    NumberInput::new(&si.min_instances).small(),
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.max_instances").to_owned(),
                    None,
                    NumberInput::new(&si.max_instances).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.concurrency_cap").to_owned(),
                    None,
                    NumberInput::new(&si.concurrency_cap).small(),
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.timeout").to_owned(),
                    None,
                    NumberInput::new(&si.timeout).small(),
                    cx,
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(widgets::field(
                    loc.text("workflows.on_failure").to_owned(),
                    None,
                    fail_select,
                    cx,
                ))
                .child(widgets::field(
                    loc.text("workflows.max_retries").to_owned(),
                    None,
                    NumberInput::new(&si.max_retries).small(),
                    cx,
                )),
        )
        .when(node.kind == NodeKind::HumanApproval, |col| {
            col.child(widgets::field(
                loc.text("workflows.expiry").to_owned(),
                None,
                NumberInput::new(&si.expiry).small(),
                cx,
            ))
        })
        .child(deps_block)
        .child(widgets::checkbox(
            "wf-step-approval",
            loc.text("workflows.approval").to_owned(),
            node.approval_required,
            cx.listener(move |app, next: &bool, _, cx| {
                if let Some(i) = app.entry_index(&r_appr)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                    && let Some(cur) = ed.selected.clone()
                    && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                {
                    n.node.approval_required = *next;
                    cx.notify();
                }
            }),
        ))
        .when_some(ro_role, |col, role| {
            col.child(widgets::checkbox(
                "wf-step-override",
                loc.format("workflows.write_override", &[("role", &role)]),
                node.write_override,
                cx.listener(move |app, next: &bool, _, cx| {
                    if let Some(i) = app.entry_index(&r_ovr)
                        && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                        && let Some(cur) = ed.selected.clone()
                        && let Some(n) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        n.node.write_override = *next;
                        cx.notify();
                    }
                }),
            ))
        })
        .when(
            matches!(node.kind, NodeKind::Agent | NodeKind::HumanApproval),
            |col| {
                let hint_key = if node.kind == NodeKind::HumanApproval {
                    "workflows.brief_gate_hint"
                } else {
                    "workflows.brief_agent_hint"
                };
                col.child(widgets::field(
                    loc.text("workflows.brief").to_owned(),
                    Some(loc.text(hint_key).to_owned().into()),
                    Textarea::new(&si.brief).h(px(96.0)),
                    cx,
                ))
            },
        )
        .when(node.kind == NodeKind::TestPipeline, |col| {
            col.child(widgets::field(
                loc.text("workflows.commands").to_owned(),
                None,
                Textarea::new(&si.commands).h(px(80.0)),
                cx,
            ))
        })
        .when(node.kind == NodeKind::OrchestratorDecision, |col| {
            col.child(widgets::field(
                loc.text("workflows.options").to_owned(),
                None,
                Textarea::new(&si.options).h(px(80.0)),
                cx,
            ))
        });

    let mut panel = v_flex().w_full().gap(px(10.0)).child(
        Button::new("wf-back-to-flow")
            .ghost()
            .xsmall()
            .icon(theme::icon::ARROW_LEFT)
            .label(loc.text("workflows.canvas.flow_panel").to_owned())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&r_back)
                    && let Some(ed) = app.projects[i].screens.workflows.editing.as_mut()
                {
                    ed.selected = None;
                    ed.step_inputs = None;
                    cx.notify();
                }
            })),
    );
    if !flow_level.is_empty() {
        let tone = if flow_level.iter().any(|i| i.severity == Severity::Error) {
            Tone::Danger
        } else {
            Tone::Warning
        };
        let count = flow_level.len().to_string();
        panel = panel.child(theme::notice(
            tone,
            loc.format("workflows.canvas.flow_issues", &[("count", &count)]),
            cx,
        ));
    }
    for issue in step_issues {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        panel = panel.child(theme::notice(tone, issue_text(loc, issue), cx));
    }
    panel.child(card).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{
        self,
        tests::{Scratch, plain},
    };
    use crate::store::tests::agent_input;
    use crate::ui::Toasts;
    use core::prelude::v1::test;

    fn flow_input(name: &str, agent_id: &str) -> FlowInput {
        let mut step = FlowNode::new("step", NodeKind::Agent);
        step.profile_id = Some(agent_id.into());
        FlowInput {
            name: name.into(),
            description: String::new(),
            nodes: vec![step],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        }
    }

    fn sample() -> FlowForm {
        FlowForm::from_input(&flow_input("Build", "a1"))
    }

    #[test]
    fn rename_rewrites_dependencies_and_rework_edges() {
        let mut form = sample();
        form.edges.push(ReworkEdge {
            from: "step".into(),
            to: "step".into(),
            max_loops: 1,
        });
        let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
        assert!(form.connect("step", &second));
        assert!(form.rename_node(0, "  plan "));
        assert_eq!(form.nodes[0].node.id, "plan");
        assert_eq!(form.nodes[1].node.depends_on, ["plan"]);
        assert_eq!(form.edges[0].from, "plan");
        assert_eq!(form.edges[0].to, "plan");
    }

    #[test]
    fn rename_refuses_empty_and_taken_ids() {
        let mut form = sample();
        form.add_node(NodeKind::Join, None, [100.0, 0.0]);
        assert!(!form.rename_node(0, "   "));
        assert!(!form.rename_node(0, "join"));
        assert!(form.rename_node(0, "step"));
    }

    #[test]
    fn remove_cleans_dependencies_and_rework_edges() {
        let mut form = sample();
        let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
        form.connect("step", &second);
        form.add_edge();
        form.remove_node(0);
        assert!(form.nodes[0].node.depends_on.is_empty());
        assert!(form.edges.is_empty());
        assert!(!form.layout.contains_key("step"));
    }

    #[test]
    fn connecting_adds_a_dependency_and_refuses_links_that_make_no_sense() {
        let mut form = sample();
        let second = form.add_node(NodeKind::Join, None, [100.0, 0.0]);
        assert!(!form.connect("step", "step"));
        assert!(!form.connect("ghost", &second));
        assert!(form.connect("step", &second));
        assert!(!form.connect("step", &second));
        assert!(form.disconnect("step", &second));
        assert!(!form.disconnect("step", &second));
    }

    #[test]
    fn stages_group_steps_by_depth_and_stop_on_a_cycle() {
        let node = |id: &str, deps: &[&str]| {
            let mut n = FlowNode::new(id, NodeKind::Join);
            n.depends_on = deps.iter().map(|s| s.to_string()).collect();
            n
        };
        let nodes = [
            node("plan", &[]),
            node("build", &["plan"]),
            node("review", &["plan"]),
            node("gate", &["build", "review"]),
        ];
        assert_eq!(
            stages(&nodes),
            vec![vec!["plan"], vec!["build", "review"], vec!["gate"]]
        );
        assert_eq!(chain(&nodes), "plan \u{2192} build, review \u{2192} gate");

        let cycle = [node("a", &["b"]), node("b", &["a"])];
        assert_eq!(stages(&cycle).iter().map(Vec::len).sum::<usize>(), 2);
    }

    #[test]
    fn move_swaps_neighbours_and_stops_at_the_ends() {
        let mut form = sample();
        form.add_node(NodeKind::Join, None, [100.0, 0.0]);
        assert!(!form.move_node(0, -1));
        assert!(form.move_node(0, 1));
        assert_eq!(form.ids(), ["join", "step"]);
        assert!(!form.move_node(1, 1));
    }

    #[test]
    fn saving_stores_the_positions_and_a_move_alone_is_no_new_version() {
        let dir = Scratch::new("wf-layout");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let agent = ws
            .store
            .create_agent(agent_input("Planner", "planner"))
            .unwrap();
        let flow = ws
            .store
            .create_flow(flow_input("Build", &agent.id))
            .unwrap();
        assert_eq!(flow.version, 1);

        let mut ed = Editing::from_definition(&flow);
        assert!(!ed.dirty());
        ed.form.layout.insert("step".into(), [42.0, 88.0]);
        assert!(ed.dirty());

        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: &dir.0,
            runner: None,
        };
        save_edits(&mut ed, &mut cx);
        let saved = ws.store.flow(&flow.id).unwrap();
        assert_eq!(saved.version, 1, "moving a node creates no new version");
        assert_eq!(saved.layout.get("step"), Some(&[42.0, 88.0]));
    }

    #[test]
    fn duplicating_keeps_positions_and_starts_unsaved() {
        let dir = Scratch::new("wf-dup");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let agent = ws
            .store
            .create_agent(agent_input("Planner", "planner"))
            .unwrap();
        let flow = ws
            .store
            .create_flow(flow_input("Build", &agent.id))
            .unwrap();
        let flow = ws
            .store
            .save_flow_layout(&flow.id, &BTreeMap::from([("step".into(), [12.0, 34.0])]))
            .unwrap();
        let copy = duplicate(&flow, Locale::English);
        assert!(copy.id.is_none());
        assert_eq!(copy.form.name, "Copy of Build");
        assert_eq!(copy.form.layout.get("step"), Some(&[12.0, 34.0]));
    }

    #[test]
    fn dismiss_overlay_closes_confirm_leave_modal() {
        let mut state = State {
            editing: Some(Editing::blank()),
        };
        assert!(!state.dismiss_overlay());
        state.editing.as_mut().unwrap().confirm_leave = true;
        assert!(state.dismiss_overlay());
        assert!(!state.editing.as_ref().unwrap().confirm_leave);
        assert!(!state.dismiss_overlay());
    }

    #[test]
    fn editing_stage_brief_persists_bumps_version_and_reverts() {
        let dir = Scratch::new("wf-brief");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let agent = ws
            .store
            .create_agent(agent_input("Planner", "planner"))
            .unwrap();
        let flow = ws
            .store
            .create_flow(flow_input("Guided", &agent.id))
            .unwrap();
        assert_eq!(flow.version, 1);

        let mut ed = Editing::from_definition(&flow);
        assert!(!ed.dirty());
        ed.form.nodes[0].brief = "  Focus on tests only.  ".into();
        assert!(ed.dirty());

        // Revert restores the original blank brief.
        revert_edits(&mut ed);
        assert!(!ed.dirty());
        assert!(ed.form.nodes[0].brief.is_empty());

        // Editing and saving trims the brief and creates version 2.
        ed.form.nodes[0].brief = "  Focus on tests only.  ".into();
        let mut toasts = Toasts::default();
        let mut cx = Ctx {
            ws: &ws,
            locale: Locale::English,
            toasts: &mut toasts,
            root: &dir.0,
            runner: None,
        };
        save_edits(&mut ed, &mut cx);
        let saved = ws.store.flow(&flow.id).unwrap();
        assert_eq!(saved.version, 2);
        assert_eq!(saved.nodes[0].config.brief, "Focus on tests only.");
        assert!(!ed.dirty());
    }

    #[test]
    fn guided_template_is_valid_and_guided_ready() {
        let dir = Scratch::new("wf-guided-tpl");
        let ws = project::create(&dir.0, plain("Demo")).unwrap();
        let planner = ws
            .store
            .create_agent(agent_input("Planner", "planner"))
            .unwrap();
        let mut worker_in = agent_input("Builder", "worker");
        worker_in.permissions.filesystem.write = true;
        let worker = ws.store.create_agent(worker_in).unwrap();
        let reviewer = ws
            .store
            .create_agent(agent_input("Reviewer", "reviewer"))
            .unwrap();
        let agents = vec![planner, worker, reviewer];

        let ed = Editing::guided_template(&agents, Locale::English);
        let input = ed.form.to_input();
        assert!(ed.id.is_none());
        let issues = flow::validate(&input, &agents);
        assert!(!flow::has_errors(&issues), "{issues:?}");
        let stages = guide::check_guided_input(&input.nodes, &input.rework_edges, &agents).unwrap();
        let ids: Vec<&str> = stages.iter().map(|s| s.node_id.as_str()).collect();
        assert_eq!(ids, ["plan", "approve_plan", "build", "review"]);
    }
}
