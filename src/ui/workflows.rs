//! Settings > Workflows: a grid of workflow cards (status, steps, agents) and an editor that
//! draws the flow on a movable canvas (`canvas`), with the form of the selected step, or the
//! flow's own settings, in a side panel.
//! The editor works on a `FlowForm` (a `FlowInput` plus the text buffers the
//! form needs and the canvas positions); the pure edit operations on it are unit-tested below.

mod canvas;

use std::collections::BTreeMap;

use eframe::egui::{self, Align, RichText};

use super::Ctx;
use super::widgets::{
    check, enum_select, float_field, int_field, join, lines, pick_id, text_area, text_field,
};
use crate::flow::{self, FlowIssue, PROJECT_CONCURRENCY_CAP, Severity};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, FailureAction, FlowInput, FlowMode, FlowNode, FlowSettings, NodeConfig, NodeKind,
    READ_ONLY_ROLES, ReworkEdge, SpawnPolicy, WorkflowDefinition, clamp_position,
};
use crate::theme::{self, Tone, icon};

// ---- Form model (pure) -----------------------------------------------------

/// A node plus the text the kind-specific fields are edited as.
#[derive(Clone, Debug, PartialEq)]
struct NodeForm {
    node: FlowNode,
    /// Approval expiry in hours, 0 for none.
    expiry: u32,
    commands: String,
    options: String,
}

#[derive(Clone, Debug, PartialEq)]
struct FlowForm {
    name: String,
    description: String,
    nodes: Vec<NodeForm>,
    edges: Vec<ReworkEdge>,
    settings: FlowSettings,
    /// Where the canvas draws each step. Not part of the input: moving a step is no new version.
    layout: BTreeMap<String, [f32; 2]>,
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
                    commands: join(&node.config.commands),
                    options: join(&node.config.options),
                    node: node.clone(),
                })
                .collect(),
            edges: input.rework_edges.clone(),
            settings: input.settings.clone(),
            layout: BTreeMap::new(),
        }
    }

    /// The input the store receives. Config that does not belong to a node's kind is dropped.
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
                        lines(&form.commands)
                    } else {
                        vec![]
                    },
                    options: if node.kind == NodeKind::OrchestratorDecision {
                        lines(&form.options)
                    } else {
                        vec![]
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

    fn flow_nodes(&self) -> Vec<FlowNode> {
        self.nodes.iter().map(|n| n.node.clone()).collect()
    }

    /// Ids are unique and non-empty. `validate` does not check this.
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

    /// Renames node `index` and every reference to it. False (and no change) for an empty or taken id.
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

    /// Removes node `index` and every dependency and rework edge that points at it.
    fn remove_node(&mut self, index: usize) {
        let gone = self.nodes.remove(index).node.id;
        for form in &mut self.nodes {
            form.node.depends_on.retain(|d| *d != gone);
        }
        self.edges.retain(|e| e.from != gone && e.to != gone);
        self.layout.remove(&gone);
    }

    /// Swaps node `index` with its neighbour (`delta` is -1 or 1). False at either end. The
    /// order matters to a run: when several steps are ready and the agent limit is reached,
    /// the earlier one starts first.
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

    /// Makes `to` wait for `from`. False (and no change) for a link to itself, an unknown step
    /// or one that is already there. A cycle is allowed: `flow::validate` reports it.
    fn connect(&mut self, from: &str, to: &str) -> bool {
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

    /// Removes the wait of `to` for `from`. False when there was none.
    fn disconnect(&mut self, from: &str, to: &str) -> bool {
        let Some(n) = self.nodes.iter_mut().find(|n| n.node.id == to) else {
            return false;
        };
        let before = n.node.depends_on.len();
        n.node.depends_on.retain(|d| d != from);
        n.node.depends_on.len() != before
    }

    /// `base`, or `base-2`, `base-3`, ... when taken.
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

    /// Appends a node of `kind` with a fresh id, drawn at `at` (or just below if a step is
    /// already there); returns the id.
    fn add_node(&mut self, kind: NodeKind, profile_id: Option<String>, at: [f32; 2]) -> String {
        let id = self.fresh_id(kind.key());
        let mut at = clamp_position(at).unwrap_or([0.0; 2]);
        // Step down and right until the place is free. A canvas full of cards just gets
        // the last try.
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
        });
        id
    }

    /// A back edge from the last node to the first. Needs two nodes.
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

// ---- Screen state ----------------------------------------------------------

struct Editing {
    /// `None` until the first save of a new flow.
    id: Option<String>,
    form: FlowForm,
    baseline: FlowInput,
    /// Version and last update of the saved flow.
    saved: Option<(u32, String)>,
    /// An id being typed: (node index, text). Applied when the field loses focus.
    id_draft: Option<(usize, String)>,
    /// The saved positions, once every step has one.
    layout_saved: BTreeMap<String, [f32; 2]>,
    /// The step whose form the side panel shows. `None` shows the flow's own settings.
    selected: Option<String>,
    /// A step the canvas centres on once.
    focus: Option<String>,
    canvas: canvas::State,
    confirm_leave: bool,
}

impl Editing {
    fn new(mut form: FlowForm, id: Option<String>, saved: Option<(u32, String)>) -> Self {
        // A step without a position (a flow saved before they existed) is drawn at its
        // automatic place. That does not count as a change: positions are stored by the first
        // save after a step is moved, added, removed or laid out again.
        let nodes = form.flow_nodes();
        canvas::fill_missing(&mut form.layout, &nodes);
        Self {
            baseline: form.to_input(),
            layout_saved: form.layout.clone(),
            id,
            form,
            saved,
            id_draft: None,
            selected: None,
            focus: None,
            canvas: canvas::State::default(),
            confirm_leave: false,
        }
    }

    /// Keeps the view and the selection of `old` (a save or a revert rebuilds the editor).
    fn carry(&mut self, old: &Editing) {
        self.canvas.view = old.canvas.view;
        self.selected = old
            .selected
            .clone()
            .filter(|id| self.form.nodes.iter().any(|n| n.node.id == *id));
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

    fn dirty(&self) -> bool {
        self.form.to_input() != self.baseline || self.form.layout != self.layout_saved
    }
}

#[derive(Default)]
pub struct State {
    editing: Option<Editing>,
}

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    match &mut state.editing {
        None => list(state, ui, cx),
        Some(_) => editor(state, ui, cx),
    }
}

/// `2026-05-01T12:30:00Z` as `2026-05-01 12:30`.
fn date(iso: &str) -> String {
    iso.chars().take(16).collect::<String>().replace('T', " ")
}

/// Space between the cells of a grid of labeled fields.
const FIELD_SPACING: [f32; 2] = [24.0, 12.0];

// ---- List ------------------------------------------------------------------

fn list(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let loc = cx.locale;
    let flows = cx.ws.store.flows();
    // ponytail: every card validates its flow and the agents are queried on every frame;
    // cache both if lists get long.
    let agents = cx
        .ws
        .store
        .agents()
        .map_err(|error| super::error_text(loc, &error));
    let (mut edit, mut copy, mut create) = (None, None, false);
    theme::page(
        ui,
        theme::PAGE_WIDE,
        loc.text("workflows.title"),
        None,
        |ui| {
            let new = theme::labeled(icon::PLUS, loc.text("workflows.new"));
            create = ui.add(theme::primary_button(ui, new)).clicked();
        },
        |ui| match &flows {
            Err(error) => {
                theme::notice(ui, Tone::Danger, &super::error_text(loc, error));
            }
            Ok(flows) if flows.is_empty() => theme::empty_state(
                ui,
                icon::ARROW_CLOCKWISE,
                loc.text("workflows.title"),
                loc.text("workflows.empty"),
            ),
            Ok(flows) => {
                // Without the agents a card cannot say whether its flow is valid.
                if let Err(text) = &agents {
                    theme::notice(ui, Tone::Danger, text);
                    ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
                }
                theme::card_grid(ui, 340.0, flows, |ui, flow| {
                    match flow_card(ui, loc, flow, agents.as_deref().ok()) {
                        Some(true) => edit = Some(flow),
                        Some(false) => copy = Some(flow),
                        None => {}
                    }
                });
            }
        },
    );
    if let Some(flow) = edit {
        state.editing = Some(Editing::from_definition(flow));
    } else if let Some(flow) = copy {
        state.editing = Some(duplicate(flow, loc));
    } else if create {
        state.editing = Some(Editing::blank());
    }
}

/// The badge for a flow's validation issues.
fn status_of(issues: &[FlowIssue]) -> (Tone, &'static str) {
    if flow::has_errors(issues) {
        (Tone::Danger, "workflows.status.errors")
    } else if issues.is_empty() {
        (Tone::Success, "workflows.status.ready")
    } else {
        (Tone::Warning, "workflows.status.warnings")
    }
}

/// One workflow as a card. Returns `Some(true)` when Edit was clicked and `Some(false)` for
/// Duplicate. `agents` is `None` when they could not be loaded, which leaves out the status
/// and the agent chips.
fn flow_card(
    ui: &mut egui::Ui,
    loc: Locale,
    flow: &WorkflowDefinition,
    agents: Option<&[AgentProfile]>,
) -> Option<bool> {
    let mut clicked = None;
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::chip(ui, &format!("v{}", flow.version));
            ui.add(egui::Label::new(theme::semibold(&flow.name, 16.0)).truncate());
        });
        if !flow.description.is_empty() {
            ui.add(egui::Label::new(theme::muted(ui, &flow.description)).truncate());
        }
        if let Some(agents) = agents {
            let issues = flow::validate(&FlowInput::from_definition(flow), agents);
            let (tone, status) = status_of(&issues);
            theme::badge(ui, tone, loc.text(status));
        }
        let mut summary = format!("{} {}", loc.text("workflows.steps"), flow.nodes.len());
        let chain = chain(&flow.nodes);
        if !chain.is_empty() {
            summary = format!("{summary} \u{b7} {chain}");
        }
        ui.add(egui::Label::new(&summary).truncate())
            .on_hover_text(&summary);
        if let Some(agents) = agents {
            ui.horizontal_wrapped(|ui| {
                let mut used: Vec<&str> = Vec::new();
                for id in flow.nodes.iter().filter_map(|n| n.profile_id.as_deref()) {
                    if !used.contains(&id) {
                        used.push(id);
                    }
                }
                for id in &used {
                    let name = match agents.iter().find(|a| a.id == *id) {
                        Some(agent) if agent.enabled => agent.name.clone(),
                        Some(agent) => {
                            loc.format("workflows.profile_disabled", &[("name", &agent.name)])
                        }
                        None => loc.text("workflows.agent_missing").to_owned(),
                    };
                    theme::chip(ui, &name);
                }
                if used.is_empty() {
                    ui.label(theme::muted(ui, loc.text("workflows.no_agents")));
                }
            });
        }
        let updated = loc.format("workflows.updated", &[("date", &date(&flow.updated_at))]);
        ui.label(theme::muted(ui, updated).small());
        ui.horizontal(|ui| {
            let label = |key: &str| format!("{} {}", loc.text(key), flow.name);
            let edit = ui.add(theme::secondary_button(loc.text("common.edit")));
            edit.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, label("common.edit"))
            });
            let copy = ui.add(theme::ghost_button(loc.text("workflows.duplicate")));
            copy.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, label("workflows.duplicate"))
            });
            if edit.clicked() {
                clicked = Some(true);
            } else if copy.clicked() {
                clicked = Some(false);
            }
        });
    });
    clicked
}

/// The steps grouped by depth: a step sits one stage after the latest step it waits for.
/// Unknown dependencies are ignored, and a cycle stops after `nodes.len()` passes. Stages
/// with no step are left out.
fn stages(nodes: &[FlowNode]) -> Vec<Vec<&str>> {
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

/// `plan \u{2192} build, review \u{2192} gate`: the stages, the steps of one stage comma separated.
fn chain(nodes: &[FlowNode]) -> String {
    let stages: Vec<String> = stages(nodes).iter().map(|s| s.join(", ")).collect();
    stages.join(" \u{2192} ")
}

/// An unsaved copy of `def` for the editor: nothing is written until the operator saves.
fn duplicate(def: &WorkflowDefinition, loc: Locale) -> Editing {
    let mut form = FlowForm::from_input(&FlowInput::from_definition(def));
    form.name = loc.format("workflows.copy_of", &[("name", &def.name)]);
    form.layout.clone_from(&def.layout);
    Editing::new(form, None, None)
}

// ---- Editor ----------------------------------------------------------------

/// Everything a node card reads but does not edit.
struct Env<'a> {
    locale: Locale,
    ids: &'a [String],
    agents: &'a [AgentProfile],
}

impl Editing {
    /// A step's id changed: the selection and the canvas follow it.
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

/// The side panel is this wide unless the operator drags it.
const PANEL_WIDTH: f32 = 400.0;
const MIN_PANEL: f32 = 240.0;
/// The canvas keeps at least this much of the window.
const MIN_CANVAS: f32 = 280.0;

fn editor(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let Some(ed) = state.editing.as_mut() else {
        return;
    };
    let loc = cx.locale;
    let (agents, agents_error) = match cx.ws.store.agents() {
        Ok(agents) => (agents, None),
        Err(error) => (vec![], Some(super::error_text(loc, &error))),
    };
    let input = ed.form.to_input();
    let issues = flow::validate(&input, &agents);
    let has_errors = flow::has_errors(&issues);
    let dirty = ed.dirty();
    let can_save =
        !has_errors && ed.form.ids_valid() && !input.name.is_empty() && (dirty || ed.id.is_none());
    let (mut back, mut save, mut revert) = (false, false, false);

    ui.horizontal(|ui| {
        let label = theme::labeled(icon::ARROW_LEFT, loc.text("common.back"));
        back = ui.add(theme::ghost_button(label)).clicked();
        let title = if input.name.is_empty() {
            loc.text("workflows.new_title")
        } else {
            &input.name
        };
        ui.label(theme::semibold(title, 20.0));
        if let Some((version, updated)) = &ed.saved {
            let (version, updated) = (version.to_string(), date(updated));
            let info = loc.format(
                "workflows.version_info",
                &[("version", &version), ("updated", &updated)],
            );
            ui.label(theme::muted(ui, info));
        }
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            save = ui
                .add_enabled(can_save, theme::primary_button(ui, loc.text("common.save")))
                .clicked();
            revert = ui
                .add_enabled(dirty, theme::secondary_button(loc.text("workflows.revert")))
                .clicked();
            if dirty {
                theme::badge(ui, Tone::Warning, loc.text("workflows.unsaved"));
            }
            let reason = if has_errors {
                Some("workflows.blocked")
            } else if input.name.is_empty() {
                Some("workflows.canvas.name_needed")
            } else if !ed.form.ids_valid() {
                Some("workflows.id_invalid")
            } else {
                None
            };
            if let Some(reason) = reason {
                ui.label(theme::muted(ui, loc.text(reason)));
            }
        });
    });
    ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
    if let Some(text) = &agents_error {
        theme::notice(ui, Tone::Danger, text);
        ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
    }
    // The panel never takes so much that the canvas is left with less than `MIN_CANVAS`.
    let room = ui.available_width();
    let widest = (room * 0.6).min(room - MIN_CANVAS).max(MIN_PANEL);
    egui::Panel::right("workflow-panel")
        .resizable(true)
        .default_size(PANEL_WIDTH.min(room * 0.5))
        .size_range(MIN_PANEL..=widest)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 16,
            ..Default::default()
        }))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| side_panel(ui, ed, &issues, &agents, loc));
        });
    let mut done = canvas::CanvasAction::default();
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            done = canvas::show_canvas(ui, ed, &issues, &agents, loc);
        });
    if done.copied {
        cx.ok("workflows.canvas.mermaid_copied");
    }
    if done.refused {
        cx.toasts
            .push(loc.text("workflows.canvas.refused"), Tone::Warning);
    }

    if revert {
        revert_edits(ed);
    }
    if save {
        save_edits(ed, cx);
    }
    if back {
        if dirty {
            ed.confirm_leave = true;
        } else {
            state.editing = None;
            return;
        }
    }
    if ed.confirm_leave {
        match leave_dialog(ui.ctx(), loc) {
            Some(true) => state.editing = None,
            Some(false) => ed.confirm_leave = false,
            None => {}
        }
    }
}

/// The form of the selected step, or else the flow's issues, name, settings and rework edges.
fn side_panel(
    ui: &mut egui::Ui,
    ed: &mut Editing,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    loc: Locale,
) {
    let selected = ed
        .selected
        .as_ref()
        .and_then(|id| ed.form.nodes.iter().position(|n| n.node.id == *id));
    match selected {
        Some(index) => step_panel(ui, ed, index, issues, agents, loc),
        None => {
            validation(ui, ed, issues, loc);
            step_list(ui, ed, loc);
            general(ui, loc, &mut ed.form);
            settings(ui, loc, &mut ed.form.settings);
            rework(ui, &mut ed.form, loc);
        }
    }
}

/// Every step as a button, so the steps can be reached without the canvas.
fn step_list(ui: &mut egui::Ui, ed: &mut Editing, loc: Locale) {
    theme::section(ui, loc.text("workflows.steps"), None, |ui| {
        if ed.form.nodes.is_empty() {
            ui.label(theme::muted(ui, loc.text("workflows.steps_empty")));
        }
        for node in &ed.form.nodes {
            let key = format!("workflows.kind.{}", node.node.kind.key());
            let kind = loc.text(&key);
            let label = format!("{} \u{b7} {kind}", node.node.id);
            if ui.add(theme::ghost_button(label)).clicked() {
                ed.selected = Some(node.node.id.clone());
                ed.focus = ed.selected.clone();
                ed.canvas.edge = None;
            }
        }
    });
}

fn step_panel(
    ui: &mut egui::Ui,
    ed: &mut Editing,
    index: usize,
    issues: &[FlowIssue],
    agents: &[AgentProfile],
    loc: Locale,
) {
    let id = ed.form.nodes[index].node.id.clone();
    let label = theme::labeled(icon::ARROW_LEFT, loc.text("workflows.canvas.flow_panel"));
    if ui.add(theme::ghost_button(label)).clicked() {
        ed.selected = None;
    }
    // The flow's own issues are on the other panel, so say that there are some.
    let flow_level: Vec<&FlowIssue> = issues.iter().filter(|i| i.node_id.is_none()).collect();
    if !flow_level.is_empty() {
        let tone = if flow_level.iter().any(|i| i.severity == Severity::Error) {
            Tone::Danger
        } else {
            Tone::Warning
        };
        let count = flow_level.len().to_string();
        theme::notice(
            ui,
            tone,
            &loc.format("workflows.canvas.flow_issues", &[("count", &count)]),
        );
    }
    for issue in issues.iter().filter(|i| i.node_id.as_deref() == Some(&id)) {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        theme::notice(ui, tone, &issue_text(loc, issue));
    }
    let ids = ed.form.ids();
    let env = Env {
        locale: loc,
        ids: &ids,
        agents,
    };
    let (step, rename) = node_card(ui, &env, index, &mut ed.form.nodes[index], &mut ed.id_draft);
    if let Some(new_id) = rename
        && ed.form.rename_node(index, &new_id)
    {
        ed.renamed(&id, &new_id);
    }
    match step {
        Some(Step::Earlier) => {
            ed.form.move_node(index, -1);
        }
        Some(Step::Later) => {
            ed.form.move_node(index, 1);
        }
        Some(Step::Remove) => {
            ed.form.remove_node(index);
            ed.selected = None;
        }
        None => {}
    }
}

/// Goes back to the saved flow and positions.
fn revert_edits(ed: &mut Editing) {
    let (id, saved) = (ed.id.take(), ed.saved.take());
    let mut form = FlowForm::from_input(&ed.baseline);
    form.layout.clone_from(&ed.layout_saved);
    let mut fresh = Editing::new(form, id, saved);
    fresh.carry(ed);
    *ed = fresh;
}

/// Saves the flow, then the positions if they changed (or the flow is new).
fn save_edits(ed: &mut Editing, cx: &mut Ctx) {
    let input = ed.form.to_input();
    let was_new = ed.id.is_none();
    let result = match &ed.id {
        Some(id) => cx.ws.store.save_flow(id, input),
        None => cx.ws.store.create_flow(input),
    };
    let Some(def) = cx.handle(result) else { return };
    // The flow exists now, so a second Save updates it even if the positions below fail.
    ed.id = Some(def.id.clone());
    ed.saved = Some((def.version, def.updated_at.clone()));
    ed.baseline = FlowInput::from_definition(&def);
    // ponytail: the positions are a second write, so a failure between the two keeps the flow
    // and the unsaved positions (Save tries them again). One transaction if that ever matters.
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

/// The unsaved-changes dialog: `Some(true)` to leave, `Some(false)` to keep editing.
fn leave_dialog(ctx: &egui::Context, loc: Locale) -> Option<bool> {
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::unique("workflows-leave")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(theme::semibold(loc.text("workflows.leave_title"), 19.0));
        ui.label(loc.text("workflows.leave_body"));
        theme::dialog_actions(ui, |ui| {
            if ui
                .add(theme::danger_button(ui, loc.text("workflows.leave")))
                .clicked()
            {
                choice = Some(true);
            }
            if ui
                .add(theme::secondary_button(loc.text("workflows.keep_editing")))
                .clicked()
            {
                choice = Some(false);
            }
        });
    });
    choice.or(modal.should_close().then_some(false))
}

/// Name and description.
fn general(ui: &mut egui::Ui, loc: Locale, form: &mut FlowForm) {
    theme::section(ui, "", None, |ui| {
        text_field(ui, loc.text("workflows.name"), &mut form.name);
        text_area(
            ui,
            loc.text("workflows.description"),
            &mut form.description,
            2,
        );
    });
}

fn settings(ui: &mut egui::Ui, loc: Locale, s: &mut FlowSettings) {
    theme::section(ui, loc.text("workflows.settings"), None, |ui| {
        egui::Grid::new("flow-settings")
            .num_columns(2)
            .spacing(FIELD_SPACING)
            .show(ui, |ui| {
                int_field(
                    ui,
                    loc.text("workflows.max_concurrency"),
                    &mut s.max_concurrency,
                    1..=PROJECT_CONCURRENCY_CAP,
                );
                ui.end_row();
                int_field(
                    ui,
                    loc.text("workflows.max_loops"),
                    &mut s.max_rework_loops,
                    1..=10,
                );
                ui.end_row();
                float_field(
                    ui,
                    loc.text("workflows.budget"),
                    &mut s.budget_usd,
                    0.01..=1_000_000.0,
                );
                ui.end_row();
                enum_select(
                    ui,
                    loc,
                    "workflows.mode",
                    &mut s.mode,
                    (&FlowMode::ALL, "workflows.mode", FlowMode::key),
                );
                ui.end_row();
                enum_select(
                    ui,
                    loc,
                    "workflows.default_failure",
                    &mut s.default_on_failure,
                    (&FailureAction::ALL, "workflows.failure", FailureAction::key),
                );
                ui.end_row();
            });
        let cap = PROJECT_CONCURRENCY_CAP.to_string();
        ui.label(theme::muted(ui, loc.format("workflows.cap_hint", &[("cap", &cap)])).small());
    });
}

/// Translated issue text. Raw params that are codes get their own translation.
fn issue_text(loc: Locale, issue: &FlowIssue) -> String {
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

/// Errors in a card, always open. Warnings alone in a collapsed one-line summary with their
/// count. Nothing to report is a single badge.
fn validation(ui: &mut egui::Ui, ed: &mut Editing, issues: &[FlowIssue], loc: Locale) {
    if issues.is_empty() {
        theme::badge(ui, Tone::Success, loc.text("workflows.no_issues"));
        ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
    } else if flow::has_errors(issues) {
        theme::section(ui, loc.text("workflows.validation"), None, |ui| {
            issue_list(ui, ed, issues, loc);
        });
    } else {
        let count = issues.len().to_string();
        let title = loc.format("workflows.validation_warnings", &[("count", &count)]);
        theme::section(ui, "", None, |ui| {
            egui::CollapsingHeader::new(theme::semibold(title, 15.0))
                .id_salt("flow-validation")
                .default_open(false)
                .show(ui, |ui| issue_list(ui, ed, issues, loc));
        });
    }
}

fn issue_list(ui: &mut egui::Ui, ed: &mut Editing, issues: &[FlowIssue], loc: Locale) {
    for (n, issue) in issues.iter().enumerate() {
        let tone = match issue.severity {
            Severity::Error => Tone::Danger,
            Severity::Warning => Tone::Warning,
        };
        let text = issue_text(loc, issue);
        let shown = match &issue.node_id {
            Some(id) => format!("{id}: {text}"),
            None => text,
        };
        let rect = ui.scope(|ui| theme::notice(ui, tone, &shown)).response.rect;
        let Some(node) = &issue.node_id else { continue };
        let go_to = loc.format("workflows.go_to", &[("id", node)]);
        let response = ui
            .interact(rect, ui.scope_id().with(("issue", n)), egui::Sense::click())
            .on_hover_text(&go_to)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &go_to));
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                8.0,
                egui::Stroke::new(2.0, theme::palette(ui).primary),
                egui::StrokeKind::Outside,
            );
        }
        if response.clicked() {
            ed.selected = Some(node.clone());
            ed.focus = Some(node.clone());
            ed.canvas.edge = None;
        }
    }
}

/// What the header of a step's form asks for.
enum Step {
    Earlier,
    Later,
    Remove,
}

/// One node's fields. Returns a requested move or removal and a committed id edit.
fn node_card(
    ui: &mut egui::Ui,
    env: &Env,
    index: usize,
    form: &mut NodeForm,
    draft: &mut Option<(usize, String)>,
) -> (Option<Step>, Option<String>) {
    let loc = env.locale;
    let t = |key: &'static str| loc.text(key);
    let (mut step, mut rename) = (None, None);
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().combo_width = 160.0;
        let node = &mut form.node;

        ui.horizontal(|ui| {
            let kind = format!("workflows.kind.{}", node.kind.key());
            theme::chip(ui, loc.text(&kind));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(ui, icon::TRASH, t("workflows.remove_step"), true).clicked() {
                    step = Some(Step::Remove);
                }
                let last = index + 1 >= env.ids.len();
                if theme::icon_button(ui, icon::ARROW_DOWN, t("workflows.move_down"), !last)
                    .clicked()
                {
                    step = Some(Step::Later);
                }
                if theme::icon_button(ui, icon::ARROW_UP, t("workflows.move_up"), index > 0)
                    .clicked()
                {
                    step = Some(Step::Earlier);
                }
            });
        });
        ui.add_space(4.0);

        let mut id_hint = false;
        egui::Grid::new("node-fields")
            .num_columns(2)
            .spacing(FIELD_SPACING)
            .show(ui, |ui| {
                let label = ui.label(t("workflows.step_id"));
                let mut text = match draft {
                    Some((i, text)) if *i == index => text.clone(),
                    _ => node.id.clone(),
                };
                let field = ui
                    .add(egui::TextEdit::singleline(&mut text).desired_width(160.0))
                    .labelled_by(label.id);
                let bad = text.trim().is_empty()
                    || env
                        .ids
                        .iter()
                        .enumerate()
                        .any(|(i, id)| i != index && *id == text.trim());
                if field.changed() {
                    *draft = Some((index, text.clone()));
                }
                if field.lost_focus() {
                    *draft = None;
                    rename = Some(text);
                } else {
                    id_hint = bad;
                }
                ui.end_row();

                let before = node.kind;
                enum_select(
                    ui,
                    loc,
                    "workflows.kind",
                    &mut node.kind,
                    (&NodeKind::ALL, "workflows.kind", NodeKind::key),
                );
                if node.kind != before && node.kind != NodeKind::Agent {
                    node.profile_id = None;
                    node.write_override = false;
                }
                ui.end_row();

                if node.kind == NodeKind::Agent {
                    let options: Vec<(String, String)> = env
                        .agents
                        .iter()
                        .map(|a| {
                            let name = if a.enabled {
                                a.name.clone()
                            } else {
                                loc.format("workflows.profile_disabled", &[("name", &a.name)])
                            };
                            (a.id.clone(), name)
                        })
                        .collect();
                    let mut current = node.profile_id.clone().unwrap_or_default();
                    let label = ui.label(t("workflows.profile"));
                    pick_id(
                        ui,
                        "profile",
                        &mut current,
                        &options,
                        t("workflows.profile_choose"),
                    )
                    .labelled_by(label.id);
                    if Some(&current) != node.profile_id.as_ref() && !current.is_empty() {
                        node.profile_id = Some(current);
                        node.write_override = false;
                    }
                    ui.end_row();
                }

                enum_select(
                    ui,
                    loc,
                    "workflows.spawn_policy",
                    &mut node.spawn.policy,
                    (&SpawnPolicy::ALL, "workflows.spawn", SpawnPolicy::key),
                );
                ui.end_row();
                int_field(
                    ui,
                    t("workflows.min_instances"),
                    &mut node.spawn.min_instances,
                    1..=PROJECT_CONCURRENCY_CAP,
                );
                ui.end_row();
                int_field(
                    ui,
                    t("workflows.max_instances"),
                    &mut node.spawn.max_instances,
                    1..=PROJECT_CONCURRENCY_CAP,
                );
                ui.end_row();
                int_field(
                    ui,
                    t("workflows.concurrency_cap"),
                    &mut node.spawn.concurrency_cap,
                    1..=PROJECT_CONCURRENCY_CAP,
                );
                ui.end_row();
                int_field(
                    ui,
                    t("workflows.timeout"),
                    &mut node.timeout_seconds,
                    1..=86_400,
                );
                ui.end_row();
                enum_select(
                    ui,
                    loc,
                    "workflows.on_failure",
                    &mut node.on_failure.action,
                    (&FailureAction::ALL, "workflows.failure", FailureAction::key),
                );
                ui.end_row();
                int_field(
                    ui,
                    t("workflows.max_retries"),
                    &mut node.on_failure.max_retries,
                    0..=10,
                );
                ui.end_row();
                if node.kind == NodeKind::HumanApproval {
                    int_field(ui, t("workflows.expiry"), &mut form.expiry, 0..=720);
                    ui.end_row();
                }
            });
        if id_hint {
            let danger = theme::palette(ui).danger;
            ui.label(
                RichText::new(t("workflows.id_invalid"))
                    .small()
                    .color(danger),
            );
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(theme::muted(ui, t("workflows.depends_on")));
            let others: Vec<&String> = env.ids.iter().filter(|id| **id != node.id).collect();
            if others.is_empty() {
                ui.label(theme::muted(ui, t("workflows.depends_none")));
            }
            for id in others {
                let mut on = node.depends_on.contains(id);
                if ui.checkbox(&mut on, id).changed() {
                    if on {
                        node.depends_on.push(id.clone());
                    } else {
                        node.depends_on.retain(|d| d != id);
                    }
                }
            }
        });

        let role = node
            .profile_id
            .as_ref()
            .filter(|_| node.kind == NodeKind::Agent)
            .and_then(|id| env.agents.iter().find(|a| a.id == *id))
            .map(|a| a.role.as_str())
            .filter(|role| READ_ONLY_ROLES.contains(role));
        ui.horizontal_wrapped(|ui| {
            check(ui, t("workflows.approval"), &mut node.approval_required);
            if let Some(role) = role {
                check(
                    ui,
                    &loc.format("workflows.write_override", &[("role", role)]),
                    &mut node.write_override,
                );
            }
        });

        match node.kind {
            NodeKind::TestPipeline => {
                text_area(ui, t("workflows.commands"), &mut form.commands, 3);
            }
            NodeKind::OrchestratorDecision => {
                text_area(ui, t("workflows.options"), &mut form.options, 3);
            }
            _ => {}
        }
    });
    ui.add_space(4.0);
    (step, rename)
}

fn rework(ui: &mut egui::Ui, form: &mut FlowForm, loc: Locale) {
    theme::section(ui, loc.text("workflows.rework"), None, |ui| {
        let options: Vec<(String, String)> =
            form.ids().into_iter().map(|id| (id.clone(), id)).collect();
        let mut remove = None;
        if form.edges.is_empty() {
            ui.label(theme::muted(ui, loc.text("workflows.rework_empty")));
        }
        for (i, edge) in form.edges.iter_mut().enumerate() {
            egui::Grid::new(("flow-rework", i))
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    for (key, salt, value) in [
                        ("workflows.rework_from", "from", &mut edge.from),
                        ("workflows.rework_to", "to", &mut edge.to),
                    ] {
                        let label = ui.label(loc.text(key));
                        pick_id(ui, &format!("{salt}-{i}"), value, &options, "")
                            .labelled_by(label.id);
                        ui.end_row();
                    }
                    int_field(
                        ui,
                        loc.text("workflows.rework_loops"),
                        &mut edge.max_loops,
                        1..=10,
                    );
                    ui.end_row();
                });
            if theme::icon_button(ui, icon::X, loc.text("common.remove"), true).clicked() {
                remove = Some(i);
            }
            ui.separator();
        }
        if let Some(i) = remove {
            form.edges.remove(i);
        }
        let label = theme::labeled(icon::PLUS, loc.text("workflows.rework_add"));
        let enabled = form.nodes.len() >= 2;
        if ui
            .add_enabled(enabled, theme::secondary_button(label))
            .clicked()
        {
            form.add_edge();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FlowNode, NodeKind};
    use crate::project::{self, CreateRequest, tests::Scratch};
    use crate::store::tests::agent_input;
    use crate::ui::Toasts;

    fn node(id: &str, deps: &[&str]) -> NodeForm {
        let mut node = FlowNode::new(id, NodeKind::Join);
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        NodeForm {
            node,
            expiry: 0,
            commands: String::new(),
            options: String::new(),
        }
    }

    fn form(nodes: Vec<NodeForm>, edges: Vec<ReworkEdge>) -> FlowForm {
        FlowForm {
            name: "f".into(),
            description: String::new(),
            nodes,
            edges,
            settings: FlowSettings::default(),
            layout: BTreeMap::new(),
        }
    }

    fn edge(from: &str, to: &str) -> ReworkEdge {
        ReworkEdge {
            from: from.into(),
            to: to.into(),
            max_loops: 2,
        }
    }

    fn ids(form: &FlowForm) -> Vec<String> {
        form.ids()
    }

    #[test]
    fn rename_rewrites_dependencies_and_rework_edges() {
        let mut f = form(
            vec![node("a", &[]), node("b", &["a"]), node("c", &["a", "b"])],
            vec![edge("c", "a"), edge("c", "b")],
        );
        assert!(f.rename_node(0, " first "));
        assert_eq!(ids(&f), ["first", "b", "c"]);
        assert_eq!(f.nodes[1].node.depends_on, ["first"]);
        assert_eq!(f.nodes[2].node.depends_on, ["first", "b"]);
        assert_eq!(
            (f.edges[0].from.as_str(), f.edges[0].to.as_str()),
            ("c", "first")
        );
        assert_eq!(f.edges[1].to, "b");
    }

    #[test]
    fn rename_refuses_empty_and_taken_ids() {
        let mut f = form(vec![node("a", &[]), node("b", &["a"])], vec![]);
        assert!(!f.rename_node(0, "  "));
        assert!(!f.rename_node(0, "b"));
        assert_eq!(ids(&f), ["a", "b"]);
        assert!(f.rename_node(0, "a"), "keeping the own id is fine");
        f.nodes[1].node.id = "a".into();
        assert!(!f.ids_valid());
    }

    #[test]
    fn remove_cleans_dependencies_and_rework_edges() {
        let mut f = form(
            vec![node("a", &[]), node("b", &["a"]), node("c", &["b", "a"])],
            vec![edge("c", "b"), edge("c", "a")],
        );
        f.remove_node(1);
        assert_eq!(ids(&f), ["a", "c"]);
        assert_eq!(f.nodes[1].node.depends_on, ["a"]);
        assert_eq!(f.edges, vec![edge("c", "a")]);
    }

    #[test]
    fn connecting_adds_a_dependency_and_refuses_links_that_make_no_sense() {
        let mut f = form(vec![node("a", &[]), node("b", &[])], vec![]);
        assert!(!f.connect("a", "a"), "no link to itself");
        assert!(!f.connect("ghost", "b"));
        assert!(!f.connect("a", "ghost"));
        assert!(f.connect("a", "b"));
        assert!(!f.connect("a", "b"), "no duplicate");
        assert_eq!(f.nodes[1].node.depends_on, ["a"]);
        assert!(f.connect("b", "a"), "a cycle is drawn; validate reports it");
        assert!(f.disconnect("a", "b"));
        assert!(!f.disconnect("a", "b"));
        assert!(!f.disconnect("a", "ghost"));
        assert!(f.nodes[1].node.depends_on.is_empty());
    }

    #[test]
    fn positions_follow_renames_and_removals() {
        let mut f = form(vec![node("a", &[]), node("b", &["a"])], vec![]);
        f.layout.insert("a".into(), [1.0, 2.0]);
        f.layout.insert("b".into(), [3.0, 4.0]);
        assert!(f.rename_node(0, "first"));
        assert_eq!(f.layout["first"], [1.0, 2.0]);
        assert!(!f.layout.contains_key("a"));
        assert!(!f.rename_node(0, "b"), "a refused rename keeps the key");
        assert!(f.layout.contains_key("first"));
        f.remove_node(0);
        assert_eq!(f.layout.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn added_nodes_get_fresh_ids_and_the_default_failure_action() {
        let mut f = form(vec![], vec![]);
        f.settings.default_on_failure = FailureAction::Retry;
        let at = [10.0, 20.0];
        assert_eq!(f.add_node(NodeKind::Agent, Some("p".into()), at), "agent");
        assert_eq!(f.layout["agent"], at);
        assert_eq!(f.add_node(NodeKind::Agent, None, at), "agent-2");
        assert_ne!(f.layout["agent-2"], at, "a card is not put on another");
        f.nodes[0].node.id = "agent-3".into();
        assert_eq!(f.add_node(NodeKind::Agent, None, at), "agent");
        assert_eq!(f.add_node(NodeKind::Join, None, at), "join");
        assert_eq!(f.nodes[0].node.kind, NodeKind::Agent);
        assert_eq!(f.nodes[0].node.on_failure.action, FailureAction::Retry);
        assert_eq!(f.nodes[0].node.profile_id.as_deref(), Some("p"));
    }

    #[test]
    fn edges_need_two_nodes_and_run_from_last_to_first() {
        let mut f = form(vec![node("a", &[])], vec![]);
        f.add_node(NodeKind::Agent, None, [0.0, 0.0]);
        f.add_edge();
        assert_eq!(
            f.edges,
            vec![ReworkEdge {
                from: "agent".into(),
                to: "a".into(),
                max_loops: 1
            }]
        );
    }

    #[test]
    fn form_and_input_convert_and_dirty_tracks_edits() {
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.config.expiry_hours = Some(24);
        let mut tests = FlowNode::new("tests", NodeKind::TestPipeline);
        tests.config.commands = vec!["cargo test".into(), "cargo clippy".into()];
        let mut decide = FlowNode::new("decide", NodeKind::OrchestratorDecision);
        decide.config.options = vec!["ship".into()];
        let input = FlowInput {
            name: "Flow".into(),
            description: "d".into(),
            nodes: vec![gate, tests, decide],
            rework_edges: vec![edge("decide", "gate")],
            settings: FlowSettings::default(),
        };
        let mut ed = Editing::new(FlowForm::from_input(&input), None, None);
        assert_eq!(ed.form.to_input(), input, "lossless round trip");
        assert_eq!(ed.form.nodes[1].commands, "cargo test\ncargo clippy");
        assert!(!ed.dirty());

        ed.form.name = "  Flow  ".into();
        assert!(!ed.dirty(), "names are compared trimmed");
        ed.form.nodes[1].commands.push_str("\n\n  cargo fmt \n");
        assert!(ed.dirty());
        assert_eq!(ed.form.to_input().nodes[1].config.commands.len(), 3);
        ed.form.nodes[1].commands = "cargo test\ncargo clippy".into();
        assert!(!ed.dirty());
        ed.form.layout.get_mut("gate").unwrap()[0] += 5.0;
        assert!(ed.dirty(), "a moved step is an unsaved change");
        ed.form.layout.clone_from(&ed.layout_saved);
        assert!(!ed.dirty());

        // Config that does not match the kind is dropped, and non-agents lose their profile.
        ed.form.nodes[0].node.kind = NodeKind::Join;
        ed.form.nodes[0].node.profile_id = Some("p".into());
        let out = ed.form.to_input();
        assert_eq!(out.nodes[0].config, NodeConfig::default());
        assert_eq!(out.nodes[0].profile_id, None);
    }

    #[test]
    fn enum_labels_and_issue_params_are_translated() {
        let mut keys = Vec::new();
        keys.extend(NodeKind::ALL.map(|v| format!("workflows.kind.{}", v.key())));
        keys.extend(SpawnPolicy::ALL.map(|v| format!("workflows.spawn.{}", v.key())));
        keys.extend(FailureAction::ALL.map(|v| format!("workflows.failure.{}", v.key())));
        keys.extend(FlowMode::ALL.map(|v| format!("workflows.mode.{}", v.key())));
        for v in ["both", "approval", "planner"] {
            keys.push(format!("workflows.missing.{v}"));
        }
        for v in ["max_concurrency", "max_rework_loops", "budget_usd"] {
            keys.push(format!("workflows.field.{v}"));
        }
        for locale in Locale::ALL {
            for key in &keys {
                assert_ne!(locale.text(key), key, "missing {key}");
            }
        }
    }

    fn render(state: &mut State, ws: &crate::project::Workspace, frames: usize) {
        render_at(state, ws, frames, 1000.0);
    }

    fn render_at(state: &mut State, ws: &crate::project::Workspace, frames: usize, width: f32) {
        for locale in Locale::ALL {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut toasts = Toasts::default();
            for _ in 0..frames {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.0),
                    )),
                    ..Default::default()
                };
                let mut cx = Ctx {
                    ws,
                    locale,
                    toasts: &mut toasts,
                    root: std::path::Path::new(""),
                    runner: None,
                };
                let mut output = ctx.run_ui(input, |ui| show(state, ui, &mut cx));
                output.textures_delta.clear();
            }
        }
    }

    fn flow_node(id: &str, deps: &[&str]) -> FlowNode {
        let mut node = FlowNode::new(id, NodeKind::Join);
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        node
    }

    #[test]
    fn stages_group_steps_by_depth() {
        let chain = [
            flow_node("a", &[]),
            flow_node("b", &["a"]),
            flow_node("c", &["b"]),
        ];
        assert_eq!(stages(&chain), [vec!["a"], vec!["b"], vec!["c"]]);

        let parallel = [
            flow_node("plan", &[]),
            flow_node("build", &["plan"]),
            flow_node("review", &["plan"]),
            flow_node("gate", &["build", "review", "missing"]),
        ];
        assert_eq!(
            stages(&parallel),
            [vec!["plan"], vec!["build", "review"], vec!["gate"]]
        );
        assert!(stages(&[]).is_empty());
    }

    #[test]
    fn the_badge_follows_the_worst_issue() {
        let issue = |severity| FlowIssue {
            code: flow::IssueCode::MissingProfile,
            severity,
            node_id: None,
            params: vec![],
        };
        assert_eq!(status_of(&[]).1, "workflows.status.ready");
        let warning = [issue(Severity::Warning)];
        assert_eq!(status_of(&warning).1, "workflows.status.warnings");
        let both = [issue(Severity::Warning), issue(Severity::Error)];
        assert_eq!(status_of(&both).1, "workflows.status.errors");
    }

    #[test]
    fn stages_stop_on_a_cycle() {
        let cycle = [flow_node("a", &["b"]), flow_node("b", &["a"])];
        assert_eq!(stages(&cycle), [vec!["a"], vec!["b"]]);
        assert_eq!(chain(&cycle), "a \u{2192} b");
        assert_eq!(chain(&[]), "");
    }

    #[test]
    fn duplicating_makes_an_unsaved_copy() {
        let dir = Scratch::new("workflows-duplicate");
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
        let manager = ws
            .store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut step = FlowNode::new("plan", NodeKind::Agent);
        step.profile_id = Some(manager.id);
        let def = ws
            .store
            .create_flow(FlowInput {
                name: "Delivery".into(),
                description: String::new(),
                nodes: vec![step],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap();

        let copy = duplicate(&def, Locale::English);
        assert_eq!(copy.id, None);
        assert_eq!(copy.form.name, "Copy of Delivery");
        assert_eq!(copy.form.nodes.len(), 1);
        assert_eq!(ws.store.flows().unwrap().len(), 1, "nothing is saved");
    }

    #[test]
    fn the_list_renders_wide_and_narrow_with_a_disabled_agent() {
        let dir = Scratch::new("workflows-cards");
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
        let manager = ws
            .store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut step = FlowNode::new("plan", NodeKind::Agent);
        step.profile_id = Some(manager.id.clone());
        for name in ["Ready", "Other", "Third"] {
            ws.store
                .create_flow(FlowInput {
                    name: name.into(),
                    description: "A workflow with a rather long description ".repeat(6),
                    nodes: vec![step.clone()],
                    rework_edges: vec![],
                    settings: FlowSettings::default(),
                })
                .unwrap();
        }
        let mut state = State::default();
        render_at(&mut state, &ws, 2, 1800.0);
        render_at(&mut state, &ws, 2, 1000.0);
        // A disabled agent is a warning, so every card draws the Warning badge and a
        // disabled chip.
        ws.store.set_agent_enabled(&manager.id, false).unwrap();
        render_at(&mut state, &ws, 2, 1800.0);
        render_at(&mut state, &ws, 2, 600.0);
    }

    #[test]
    fn the_screen_renders_the_list_and_the_editor_headless() {
        let dir = Scratch::new("workflows");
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
        let mut state = State::default();
        render(&mut state, &ws, 2); // empty list

        let manager = ws
            .store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut planner = FlowNode::new("plan", NodeKind::Agent);
        planner.profile_id = Some(manager.id.clone());
        let mut broken = FlowNode::new("build", NodeKind::Agent);
        broken.depends_on = vec!["plan".into()];
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec!["build".into()];
        let input = FlowInput {
            name: "Delivery".into(),
            description: String::new(),
            nodes: vec![planner, broken, gate],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        assert!(flow::has_errors(&ws.store.validate_flow(&input).unwrap()));
        assert_eq!(
            ws.store.create_flow(input.clone()).unwrap_err().code(),
            "flow_invalid"
        );

        let mut fixed = input;
        fixed.nodes[1].profile_id = Some(manager.id);
        let def = ws.store.create_flow(fixed).unwrap();
        render(&mut state, &ws, 2); // list with one row

        state.editing = Some(Editing::from_definition(&def));
        render(&mut state, &ws, 2); // clean editor
        let ed = state.editing.as_mut().unwrap();
        ed.form.nodes[1].node.profile_id = None; // error issue with a node to jump to
        ed.form.add_edge();
        ed.selected = Some("build".into());
        ed.focus = Some("build".into());
        ed.confirm_leave = true;
        render(&mut state, &ws, 2);

        state.editing = Some(Editing::blank());
        render(&mut state, &ws, 2); // empty flow error, nothing saved
        assert_eq!(ws.store.flows().unwrap().len(), 1);
    }
    // ---- The canvas ----------------------------------------------------------

    fn scratch_workspace(name: &str) -> (Scratch, crate::project::Workspace) {
        let dir = Scratch::new(name);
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

    /// One egui context that keeps its state between frames, driven by hand.
    struct Sim {
        ctx: egui::Context,
        toasts: Toasts,
        time: f64,
        size: egui::Vec2,
    }

    impl Sim {
        fn new(size: egui::Vec2) -> Self {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            Self {
                ctx,
                toasts: Toasts::default(),
                time: 0.0,
                size,
            }
        }

        fn frame(
            &mut self,
            state: &mut State,
            ws: &crate::project::Workspace,
            locale: Locale,
            events: Vec<egui::Event>,
        ) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut cx = Ctx {
                ws,
                locale,
                toasts: &mut self.toasts,
                root: std::path::Path::new(""),
                runner: None,
            };
            let mut output = self.ctx.run_ui(input, |ui| show(state, ui, &mut cx));
            output.textures_delta.clear();
        }

        fn frames(&mut self, state: &mut State, ws: &crate::project::Workspace, count: usize) {
            for _ in 0..count {
                self.frame(state, ws, Locale::English, vec![]);
            }
        }

        /// From canvas points to screen points.
        fn to_global(&self) -> egui::emath::TSTransform {
            let layers: Vec<_> = self.ctx.memory(|m| m.layer_ids().collect());
            layers
                .into_iter()
                .find_map(|layer| self.ctx.layer_transform_to_global(layer))
                .expect("the canvas has a transformed layer")
        }

        fn mouse(
            &mut self,
            state: &mut State,
            ws: &crate::project::Workspace,
            events: Vec<egui::Event>,
        ) {
            for event in events {
                self.frame(state, ws, Locale::English, vec![event]);
            }
        }
    }

    fn pointer(at: egui::Pos2) -> egui::Event {
        egui::Event::PointerMoved(at)
    }

    fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Two steps, "join" at 0,0 and "join-2" to its right, not yet connected.
    fn two_steps() -> State {
        let mut ed = Editing::blank();
        ed.form.add_node(NodeKind::Join, None, [0.0, 0.0]);
        ed.form.add_node(NodeKind::Join, None, [260.0, 0.0]);
        State { editing: Some(ed) }
    }

    fn editing(state: &mut State) -> &mut Editing {
        state.editing.as_mut().unwrap()
    }

    #[test]
    fn dragging_a_card_moves_it_in_canvas_points_and_a_click_selects_it() {
        let (_dir, ws) = scratch_workspace("workflows-drag");
        let mut state = two_steps();
        let mut sim = Sim::new(egui::vec2(1400.0, 900.0));
        sim.frames(&mut state, &ws, 4);
        let g = sim.to_global();
        let start = g * egui::pos2(100.0, 38.0);

        // A click selects, and moves nothing.
        sim.mouse(
            &mut state,
            &ws,
            vec![pointer(start), button(start, true), button(start, false)],
        );
        assert_eq!(editing(&mut state).selected.as_deref(), Some("join"));
        assert_eq!(editing(&mut state).form.layout["join"], [0.0, 0.0]);

        let delta = egui::vec2(60.0, 40.0);
        sim.mouse(
            &mut state,
            &ws,
            vec![
                pointer(start),
                button(start, true),
                pointer(start + delta * 0.5),
                pointer(start + delta),
                button(start + delta, false),
            ],
        );
        let moved = editing(&mut state).form.layout["join"];
        let expected = delta / g.scaling;
        assert!(
            (moved[0] - expected.x).abs() < 3.0 && (moved[1] - expected.y).abs() < 3.0,
            "moved {moved:?}, expected about {expected:?}"
        );
        assert_eq!(
            editing(&mut state).form.layout["join-2"],
            [260.0, 0.0],
            "the other card stays"
        );
        assert!(editing(&mut state).dirty(), "a move is an unsaved change");
    }

    #[test]
    fn dragging_from_an_output_port_to_an_input_port_connects_and_delete_disconnects() {
        let (_dir, ws) = scratch_workspace("workflows-connect");
        let mut state = two_steps();
        let mut sim = Sim::new(egui::vec2(1400.0, 900.0));
        sim.frames(&mut state, &ws, 4);
        let g = sim.to_global();
        let out = g * egui::pos2(200.0, 38.0);
        let into = g * egui::pos2(260.0, 38.0);
        sim.mouse(
            &mut state,
            &ws,
            vec![
                pointer(out),
                button(out, true),
                pointer(out + egui::vec2(10.0, 4.0)),
                pointer(out + (into - out) * 0.5),
                pointer(into),
            ],
        );
        assert_eq!(
            editing(&mut state).canvas.connecting.as_deref(),
            Some("join")
        );
        sim.mouse(&mut state, &ws, vec![button(into, false)]);
        sim.frames(&mut state, &ws, 2);
        let ed = editing(&mut state);
        assert_eq!(ed.canvas.connecting, None);
        assert_eq!(ed.form.nodes[1].node.depends_on, ["join"]);
        assert!(ed.form.nodes[0].node.depends_on.is_empty());

        // A click on the arrow selects it, and Delete removes the connection.
        let middle = g * egui::pos2(230.0, 38.0);
        sim.mouse(
            &mut state,
            &ws,
            vec![pointer(middle), button(middle, true), button(middle, false)],
        );
        assert_eq!(
            editing(&mut state).canvas.edge,
            Some(("join".to_owned(), "join-2".to_owned()))
        );
        let delete = |pressed| egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: Some(egui::Key::Delete),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        sim.mouse(&mut state, &ws, vec![delete(true), delete(false)]);
        let ed = editing(&mut state);
        assert!(ed.form.nodes[1].node.depends_on.is_empty());
        assert_eq!(ed.canvas.edge, None);
    }

    #[test]
    fn the_canvas_renders_every_state_at_every_size_and_language() {
        let (_dir, ws) = scratch_workspace("workflows-canvas-render");
        let manager = ws
            .store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut plan = FlowNode::new("plan", NodeKind::Agent);
        plan.profile_id = Some(manager.id);
        let mut build = FlowNode::new("build", NodeKind::Agent); // no profile: an error
        build.depends_on = vec!["plan".into()];
        let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
        fan.depends_on = vec!["plan".into()];
        fan.spawn.policy = SpawnPolicy::PerPlanItem;
        fan.spawn.max_instances = 4;
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec!["build".into(), "fan".into()];
        let input = FlowInput {
            name: "Delivery".into(),
            description: String::new(),
            nodes: vec![plan, build, fan, gate],
            rework_edges: vec![edge("gate", "plan")],
            settings: FlowSettings::default(),
        };
        let mut state = State {
            editing: Some(Editing::new(FlowForm::from_input(&input), None, None)),
        };
        for size in [(800.0, 600.0), (1400.0, 900.0), (2560.0, 1440.0)] {
            let size = egui::vec2(size.0, size.1);
            for step in 0..6 {
                {
                    let ed = editing(&mut state);
                    ed.selected = None;
                    ed.canvas.edge = None;
                    ed.canvas.connecting = None;
                    match step {
                        1 => ed.selected = Some("build".into()),
                        2 => ed.canvas.edge = Some(("plan".into(), "build".into())),
                        3 => {}
                        4 => {
                            // A cycle: the arrows on it turn red, and the flow cannot be saved.
                            ed.form.connect("gate", "plan");
                            ed.selected = Some("gate".into());
                        }
                        5 => ed.form.nodes.clear(),
                        _ => {}
                    }
                }
                for locale in Locale::ALL {
                    let mut sim = Sim::new(size);
                    let at = egui::pos2(size.x / 3.0, size.y / 2.0);
                    if step == 3 {
                        editing(&mut state).canvas.connecting = Some("plan".into());
                    }
                    for n in 0..3 {
                        // A connection only lasts while the button is held.
                        let events = match (n, step) {
                            (0, 3) => vec![pointer(at), button(at, true)],
                            (2, 3) => vec![],
                            (2, _) => vec![pointer(at)],
                            _ => vec![],
                        };
                        sim.frame(&mut state, &ws, locale, events);
                    }
                    let ed = editing(&mut state);
                    assert!(ed.canvas.area.width() > 200.0, "{size:?} step {step}");
                    assert_eq!(ed.canvas.connecting.is_some(), step == 3);
                    assert_eq!(ed.form.nodes.is_empty(), step == 5);
                    let issues = flow::validate(&ed.form.to_input(), &[]);
                    assert_eq!(
                        canvas::cycle_edges(&issues).is_empty(),
                        step != 4,
                        "only step 4 has a cycle"
                    );
                }
            }
            editing(&mut state).form = FlowForm::from_input(&input);
            let ed = editing(&mut state);
            ed.form.layout.clear();
            ed.canvas.view = egui::Rect::ZERO;
        }
    }
    #[test]
    fn move_swaps_neighbours_and_stops_at_the_ends() {
        let mut f = form(vec![node("a", &[]), node("b", &[]), node("c", &[])], vec![]);
        assert!(!f.move_node(0, -1));
        assert!(!f.move_node(2, 1));
        assert!(f.move_node(0, 1));
        assert_eq!(ids(&f), ["b", "a", "c"]);
        assert!(f.move_node(2, -1));
        assert_eq!(ids(&f), ["b", "c", "a"]);
    }

    #[test]
    fn a_far_or_broken_position_is_kept_within_the_limit() {
        let mut f = form(vec![], vec![]);
        f.add_node(NodeKind::Join, None, [1e38, -1e38]);
        assert_eq!(
            f.layout["join"],
            [crate::model::LAYOUT_LIMIT, -crate::model::LAYOUT_LIMIT]
        );
        f.add_node(NodeKind::Join, None, [f32::NAN, 0.0]);
        assert_eq!(f.layout["join-2"], [0.0, 0.0]);
        f.add_node(NodeKind::Join, None, [f32::INFINITY, 0.0]);
        assert_eq!(
            f.layout["join-3"],
            [24.0, 24.0],
            "the free place next to the other"
        );
        // Even a full corner ends: the last try is used.
        for _ in 0..5 {
            f.add_node(NodeKind::Join, None, [1e38, -1e38]);
        }
        assert_eq!(f.layout.len(), 8);
    }

    fn save_context<'a>(ws: &'a crate::project::Workspace, toasts: &'a mut Toasts) -> Ctx<'a> {
        Ctx {
            ws,
            locale: Locale::English,
            toasts,
            root: std::path::Path::new(""),
            runner: None,
        }
    }

    #[test]
    fn saving_stores_the_positions_and_a_move_alone_is_no_new_version() {
        let (_dir, ws) = scratch_workspace("workflows-save-layout");
        let manager = ws
            .store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut plan = FlowNode::new("plan", NodeKind::Agent);
        plan.profile_id = Some(manager.id);
        let def = ws
            .store
            .create_flow(FlowInput {
                name: "Delivery".into(),
                description: String::new(),
                nodes: vec![plan],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap();
        let mut toasts = Toasts::default();
        let mut ed = Editing::from_definition(&def);
        assert!(!ed.dirty(), "the automatic place is not a change");

        ed.form.layout.get_mut("plan").unwrap()[0] = 50.0;
        assert!(ed.dirty());
        save_edits(&mut ed, &mut save_context(&ws, &mut toasts));
        let stored = ws.store.flow(&def.id).unwrap();
        assert_eq!(stored.version, 1, "moving a step makes no version");
        assert_eq!(stored.layout["plan"][0], 50.0);
        assert!(!ed.dirty());

        // Revert brings the saved positions back.
        ed.form.layout.get_mut("plan").unwrap()[0] = 99.0;
        assert!(ed.dirty());
        revert_edits(&mut ed);
        assert_eq!(ed.form.layout["plan"][0], 50.0);
        assert!(!ed.dirty());

        // A change to the flow itself is a version, and keeps the positions.
        ed.form.nodes[0].node.timeout_seconds += 1;
        save_edits(&mut ed, &mut save_context(&ws, &mut toasts));
        let stored = ws.store.flow(&def.id).unwrap();
        assert_eq!(stored.version, 2);
        assert_eq!(stored.layout["plan"][0], 50.0);
    }

    #[test]
    fn a_new_flow_is_created_once_and_its_positions_are_stored() {
        let (_dir, ws) = scratch_workspace("workflows-save-new");
        let mut toasts = Toasts::default();
        let mut ed = Editing::blank();
        ed.form.name = "Fresh".into();
        ed.form.add_node(NodeKind::Join, None, [10.0, 20.0]);
        save_edits(&mut ed, &mut save_context(&ws, &mut toasts));
        let flows = ws.store.flows().unwrap();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].layout["join"], [10.0, 20.0]);
        assert_eq!(ed.id.as_deref(), Some(flows[0].id.as_str()));

        // Saving again updates that flow, it does not make another.
        ed.form.layout.get_mut("join").unwrap()[1] = 30.0;
        save_edits(&mut ed, &mut save_context(&ws, &mut toasts));
        let flows = ws.store.flows().unwrap();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].layout["join"], [10.0, 30.0]);
    }

    #[test]
    fn a_duplicate_keeps_the_positions_of_its_source() {
        let input = FlowInput {
            name: "Delivery".into(),
            description: String::new(),
            nodes: vec![FlowNode::new("plan", NodeKind::Join)],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        let (_dir, ws) = scratch_workspace("workflows-duplicate-layout");
        let def = ws.store.create_flow(input).unwrap();
        let def = ws
            .store
            .save_flow_layout(&def.id, &BTreeMap::from([("plan".to_owned(), [7.0, 8.0])]))
            .unwrap();
        let copy = duplicate(&def, Locale::English);
        assert_eq!(copy.form.layout["plan"], [7.0, 8.0]);
    }

    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn click(at: egui::Pos2) -> Vec<egui::Event> {
        vec![pointer(at), button(at, true), button(at, false)]
    }

    #[test]
    fn delete_removes_the_selected_step_unless_a_menu_is_open() {
        let (_dir, ws) = scratch_workspace("workflows-delete");
        let mut state = two_steps();
        let mut sim = Sim::new(egui::vec2(1400.0, 900.0));
        sim.frames(&mut state, &ws, 4);
        let at = sim.to_global() * egui::pos2(100.0, 38.0);
        sim.mouse(&mut state, &ws, click(at));
        assert_eq!(editing(&mut state).selected.as_deref(), Some("join"));

        // A right click opens the menu of the card. Backspace then belongs to the menu.
        let secondary = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        sim.mouse(&mut state, &ws, vec![secondary(true), secondary(false)]);
        sim.frames(&mut state, &ws, 2);
        assert!(sim.ctx.any_popup_open(), "the context menu is open");
        sim.mouse(
            &mut state,
            &ws,
            vec![
                key_event(egui::Key::Backspace, true),
                key_event(egui::Key::Backspace, false),
            ],
        );
        assert_eq!(
            editing(&mut state).form.nodes.len(),
            2,
            "nothing was deleted"
        );

        // With the menu closed (Escape), Delete removes the selected step.
        sim.mouse(
            &mut state,
            &ws,
            vec![
                key_event(egui::Key::Escape, true),
                key_event(egui::Key::Escape, false),
            ],
        );
        sim.frames(&mut state, &ws, 2);
        assert!(!sim.ctx.any_popup_open());
        assert_eq!(
            editing(&mut state).selected.as_deref(),
            Some("join"),
            "Escape closed the menu and kept the selection"
        );
        sim.mouse(
            &mut state,
            &ws,
            vec![
                key_event(egui::Key::Delete, true),
                key_event(egui::Key::Delete, false),
            ],
        );
        let ed = editing(&mut state);
        assert_eq!(ed.form.ids(), ["join-2"]);
        assert_eq!(ed.selected, None);
        assert!(!ed.form.layout.contains_key("join"));
    }

    #[test]
    fn escape_clears_the_selection_when_nothing_else_wants_it() {
        let (_dir, ws) = scratch_workspace("workflows-escape");
        let mut state = two_steps();
        let mut sim = Sim::new(egui::vec2(1400.0, 900.0));
        sim.frames(&mut state, &ws, 4);
        let at = sim.to_global() * egui::pos2(100.0, 38.0);
        sim.mouse(&mut state, &ws, click(at));
        assert!(editing(&mut state).selected.is_some());
        sim.mouse(
            &mut state,
            &ws,
            vec![
                key_event(egui::Key::Escape, true),
                key_event(egui::Key::Escape, false),
            ],
        );
        assert_eq!(editing(&mut state).selected, None);
    }

    #[test]
    fn a_second_connection_between_the_same_steps_is_refused_with_a_message() {
        let (_dir, ws) = scratch_workspace("workflows-refused");
        let mut state = two_steps();
        editing(&mut state).form.connect("join", "join-2");
        let mut sim = Sim::new(egui::vec2(1400.0, 900.0));
        sim.frames(&mut state, &ws, 4);
        assert!(sim.toasts.is_empty());
        let g = sim.to_global();
        let out = g * egui::pos2(200.0, 38.0);
        let into = g * egui::pos2(260.0, 38.0);
        sim.mouse(
            &mut state,
            &ws,
            vec![
                pointer(out),
                button(out, true),
                pointer(out + egui::vec2(10.0, 4.0)),
                pointer(into),
                button(into, false),
            ],
        );
        sim.frames(&mut state, &ws, 2);
        assert_eq!(editing(&mut state).form.nodes[1].node.depends_on, ["join"]);
        assert!(!sim.toasts.is_empty());
    }

    #[test]
    fn the_side_panel_leaves_the_canvas_room_in_a_narrow_window() {
        let (_dir, ws) = scratch_workspace("workflows-narrow");
        for width in [600.0, 800.0, 1400.0] {
            let mut state = two_steps();
            let mut sim = Sim::new(egui::vec2(width, 600.0));
            sim.frames(&mut state, &ws, 4);
            let area = editing(&mut state).canvas.area;
            assert!(
                area.width() >= MIN_PANEL,
                "{width}: the canvas is only {} wide",
                area.width()
            );
            assert!(area.height() > 200.0);
        }
    }
}
