//! Settings > Workflows: a grid of workflow cards (status, steps, agents) and a form/table
//! editor.
//! The editor works on a `FlowForm` (a `FlowInput` plus the text buffers the
//! form needs); the pure edit operations on it are unit-tested below.

use eframe::egui::{self, Align, RichText};

use super::Ctx;
use super::widgets::{
    check, enum_select, float_field, int_field, join, lines, pick_id, text_area, text_field,
};
use crate::flow::{self, FlowIssue, PROJECT_CONCURRENCY_CAP, Severity};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, FailureAction, FlowInput, FlowMode, FlowNode, FlowSettings, NodeConfig, NodeKind,
    READ_ONLY_ROLES, ReworkEdge, SpawnPolicy, WorkflowDefinition,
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
        true
    }

    /// Removes node `index` and every dependency and rework edge that points at it.
    fn remove_node(&mut self, index: usize) {
        let gone = self.nodes.remove(index).node.id;
        for form in &mut self.nodes {
            form.node.depends_on.retain(|d| *d != gone);
        }
        self.edges.retain(|e| e.from != gone && e.to != gone);
    }

    /// Swaps node `index` with its neighbour (`delta` is -1 or 1). False at either end.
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

    /// Appends an agent node with a fresh id; returns the id.
    fn add_node(&mut self, profile_id: Option<String>) -> String {
        let id = self.fresh_id(NodeKind::Agent.key());
        let mut node = FlowNode::new(id.clone(), NodeKind::Agent);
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
    highlight: Option<String>,
    scroll_to: Option<String>,
    confirm_leave: bool,
}

impl Editing {
    fn new(form: FlowForm, id: Option<String>, saved: Option<(u32, String)>) -> Self {
        Self {
            baseline: form.to_input(),
            id,
            form,
            saved,
            id_draft: None,
            highlight: None,
            scroll_to: None,
            confirm_leave: false,
        }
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
        let form = FlowForm::from_input(&FlowInput::from_definition(def));
        Self::new(
            form,
            Some(def.id.clone()),
            Some((def.version, def.updated_at.clone())),
        )
    }

    fn dirty(&self) -> bool {
        self.form.to_input() != self.baseline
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
    Editing::new(form, None, None)
}

// ---- Editor ----------------------------------------------------------------

/// Everything a node card reads but does not edit.
struct Env<'a> {
    locale: Locale,
    ids: &'a [String],
    agents: &'a [AgentProfile],
}

enum Move {
    Up,
    Down,
    Remove,
}

/// A scrolling column, centered and at most `width` wide (infinity fills the window), like
/// `theme::page` but with the caller's own header row.
fn centered(ui: &mut egui::Ui, width: f32, body: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let column = ui.available_width().min(width);
            let side = (ui.available_width() - column) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(column);
                    ui.spacing_mut().item_spacing.x = 10.0;
                    body(ui);
                    ui.add_space(theme::SECTION_GAP);
                });
            });
        });
}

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

    centered(ui, theme::PAGE_WIDE, |ui| {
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
                if has_errors {
                    ui.label(theme::muted(ui, loc.text("workflows.blocked")));
                }
            });
        });
        ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
        if let Some(text) = &agents_error {
            theme::notice(ui, Tone::Danger, text);
            ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
        }
        validation(ui, ed, &issues, loc);
        general(ui, loc, &mut ed.form);
        settings(ui, loc, &mut ed.form.settings);
        steps(ui, ed, &agents, loc);
        rework(ui, &mut ed.form, loc);
    });

    if revert {
        let (id, saved) = (ed.id.take(), ed.saved.take());
        *ed = Editing::new(FlowForm::from_input(&ed.baseline), id, saved);
    }
    if save {
        let input = ed.form.to_input();
        let result = match &ed.id {
            Some(id) => cx.ws.store.save_flow(id, input),
            None => cx.ws.store.create_flow(input),
        };
        if let Some(def) = cx.handle(result) {
            cx.ok("common.saved");
            *ed = Editing::from_definition(&def);
        }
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

/// Ends the grid row after every second field.
fn next_cell(ui: &mut egui::Ui, count: &mut usize) {
    *count += 1;
    if (*count).is_multiple_of(2) {
        ui.end_row();
    }
}

fn settings(ui: &mut egui::Ui, loc: Locale, s: &mut FlowSettings) {
    theme::section(ui, loc.text("workflows.settings"), None, |ui| {
        let mut n = 0;
        egui::Grid::new("flow-settings")
            .num_columns(4)
            .spacing(FIELD_SPACING)
            .show(ui, |ui| {
                int_field(
                    ui,
                    loc.text("workflows.max_concurrency"),
                    &mut s.max_concurrency,
                    1..=PROJECT_CONCURRENCY_CAP,
                );
                next_cell(ui, &mut n);
                int_field(
                    ui,
                    loc.text("workflows.max_loops"),
                    &mut s.max_rework_loops,
                    1..=10,
                );
                next_cell(ui, &mut n);
                float_field(
                    ui,
                    loc.text("workflows.budget"),
                    &mut s.budget_usd,
                    0.01..=1_000_000.0,
                );
                next_cell(ui, &mut n);
                enum_select(
                    ui,
                    loc,
                    "workflows.mode",
                    &mut s.mode,
                    (&FlowMode::ALL, "workflows.mode", FlowMode::key),
                );
                next_cell(ui, &mut n);
                enum_select(
                    ui,
                    loc,
                    "workflows.default_failure",
                    &mut s.default_on_failure,
                    (&FailureAction::ALL, "workflows.failure", FailureAction::key),
                );
                next_cell(ui, &mut n);
                if n % 2 == 1 {
                    ui.end_row();
                }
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
            ed.highlight = Some(node.clone());
            ed.scroll_to = Some(node.clone());
        }
    }
}

fn steps(ui: &mut egui::Ui, ed: &mut Editing, agents: &[AgentProfile], loc: Locale) {
    let mut add = false;
    ui.horizontal(|ui| {
        ui.label(theme::semibold(loc.text("workflows.steps"), 17.0));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let label = theme::labeled(icon::PLUS, loc.text("workflows.add_step"));
            add = ui.add(theme::secondary_button(label)).clicked();
        });
    });
    if add {
        let profile = agents.iter().find(|a| a.enabled).map(|a| a.id.clone());
        let id = ed.form.add_node(profile);
        ed.scroll_to = Some(id.clone());
        ed.highlight = Some(id);
    }
    if ed.form.nodes.is_empty() {
        theme::empty_state(
            ui,
            icon::PLUS,
            loc.text("workflows.steps"),
            loc.text("workflows.steps_empty"),
        );
    }
    let ids = ed.form.ids();
    let env = Env {
        locale: loc,
        ids: &ids,
        agents,
    };
    let mut action = None;
    for (index, id) in ids.iter().enumerate() {
        let highlighted = ed.highlight.as_deref() == Some(id);
        let (rect, row, rename) = ui
            .push_id(index, |ui| {
                node_card(
                    ui,
                    &env,
                    index,
                    &mut ed.form.nodes[index],
                    &mut ed.id_draft,
                    highlighted,
                )
            })
            .inner;
        if ed.scroll_to.as_deref() == Some(id) {
            ui.scroll_to_rect(rect, Some(Align::Center));
            ed.scroll_to = None;
        }
        if let Some(new_id) = rename
            && ed.form.rename_node(index, &new_id)
        {
            for slot in [&mut ed.highlight, &mut ed.scroll_to] {
                if slot.as_deref() == Some(id) {
                    *slot = Some(new_id.trim().to_owned());
                }
            }
        }
        if let Some(row) = row {
            action = Some((index, row));
        }
    }
    match action {
        Some((i, Move::Up)) => {
            ed.form.move_node(i, -1);
        }
        Some((i, Move::Down)) => {
            ed.form.move_node(i, 1);
        }
        Some((i, Move::Remove)) => ed.form.remove_node(i),
        None => {}
    }
    ui.add_space(theme::SECTION_GAP - ui.spacing().item_spacing.y);
}

/// One node's fields. Returns its rect, a requested move and a committed id edit.
fn node_card(
    ui: &mut egui::Ui,
    env: &Env,
    index: usize,
    form: &mut NodeForm,
    draft: &mut Option<(usize, String)>,
    highlighted: bool,
) -> (egui::Rect, Option<Move>, Option<String>) {
    let loc = env.locale;
    let t = |key: &'static str| loc.text(key);
    let mut frame = theme::card(ui);
    if highlighted {
        frame = frame.stroke(egui::Stroke::new(2.0, theme::palette(ui).primary));
    }
    let (mut mv, mut rename) = (None, None);
    let rect = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().combo_width = 200.0;
            let node = &mut form.node;

            ui.horizontal(|ui| {
                ui.label(theme::muted(ui, format!("{}.", index + 1)));
                ui.label(theme::semibold(&node.id, 16.0));
                let kind = format!("workflows.kind.{}", node.kind.key());
                theme::chip(ui, loc.text(&kind));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if theme::icon_button(ui, icon::TRASH, t("workflows.remove_step"), true)
                        .clicked()
                    {
                        mv = Some(Move::Remove);
                    }
                    let last = index + 1 >= env.ids.len();
                    if theme::icon_button(ui, icon::ARROW_DOWN, t("workflows.move_down"), !last)
                        .clicked()
                    {
                        mv = Some(Move::Down);
                    }
                    if theme::icon_button(ui, icon::ARROW_UP, t("workflows.move_up"), index > 0)
                        .clicked()
                    {
                        mv = Some(Move::Up);
                    }
                });
            });
            ui.add_space(4.0);

            let mut id_hint = false;
            let mut n = 0;
            egui::Grid::new("node-fields")
                .num_columns(4)
                .spacing(FIELD_SPACING)
                .show(ui, |ui| {
                    let label = ui.label(t("workflows.step_id"));
                    let mut text = match draft {
                        Some((i, text)) if *i == index => text.clone(),
                        _ => node.id.clone(),
                    };
                    let field = ui
                        .add(egui::TextEdit::singleline(&mut text).desired_width(200.0))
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
                    next_cell(ui, &mut n);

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
                    next_cell(ui, &mut n);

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
                        next_cell(ui, &mut n);
                    }

                    enum_select(
                        ui,
                        loc,
                        "workflows.spawn_policy",
                        &mut node.spawn.policy,
                        (&SpawnPolicy::ALL, "workflows.spawn", SpawnPolicy::key),
                    );
                    next_cell(ui, &mut n);
                    int_field(
                        ui,
                        t("workflows.min_instances"),
                        &mut node.spawn.min_instances,
                        1..=PROJECT_CONCURRENCY_CAP,
                    );
                    next_cell(ui, &mut n);
                    int_field(
                        ui,
                        t("workflows.max_instances"),
                        &mut node.spawn.max_instances,
                        1..=PROJECT_CONCURRENCY_CAP,
                    );
                    next_cell(ui, &mut n);
                    int_field(
                        ui,
                        t("workflows.concurrency_cap"),
                        &mut node.spawn.concurrency_cap,
                        1..=PROJECT_CONCURRENCY_CAP,
                    );
                    next_cell(ui, &mut n);
                    int_field(
                        ui,
                        t("workflows.timeout"),
                        &mut node.timeout_seconds,
                        1..=86_400,
                    );
                    next_cell(ui, &mut n);
                    enum_select(
                        ui,
                        loc,
                        "workflows.on_failure",
                        &mut node.on_failure.action,
                        (&FailureAction::ALL, "workflows.failure", FailureAction::key),
                    );
                    next_cell(ui, &mut n);
                    int_field(
                        ui,
                        t("workflows.max_retries"),
                        &mut node.on_failure.max_retries,
                        0..=10,
                    );
                    next_cell(ui, &mut n);
                    if node.kind == NodeKind::HumanApproval {
                        int_field(ui, t("workflows.expiry"), &mut form.expiry, 0..=720);
                        next_cell(ui, &mut n);
                    }
                    if n % 2 == 1 {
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
        })
        .response
        .rect;
    ui.add_space(4.0);
    (rect, mv, rename)
}

fn rework(ui: &mut egui::Ui, form: &mut FlowForm, loc: Locale) {
    theme::section(ui, loc.text("workflows.rework"), None, |ui| {
        let options: Vec<(String, String)> =
            form.ids().into_iter().map(|id| (id.clone(), id)).collect();
        let mut remove = None;
        if form.edges.is_empty() {
            ui.label(theme::muted(ui, loc.text("workflows.rework_empty")));
        } else {
            egui::Grid::new("flow-rework")
                .num_columns(7)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    for (i, edge) in form.edges.iter_mut().enumerate() {
                        for (key, salt, value) in [
                            ("workflows.rework_from", "from", &mut edge.from),
                            ("workflows.rework_to", "to", &mut edge.to),
                        ] {
                            let label = ui.label(loc.text(key));
                            pick_id(ui, &format!("{salt}-{i}"), value, &options, "")
                                .labelled_by(label.id);
                        }
                        int_field(
                            ui,
                            loc.text("workflows.rework_loops"),
                            &mut edge.max_loops,
                            1..=10,
                        );
                        if theme::icon_button(ui, icon::X, loc.text("common.remove"), true)
                            .clicked()
                        {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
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
    fn added_nodes_get_fresh_ids_and_the_default_failure_action() {
        let mut f = form(vec![], vec![]);
        f.settings.default_on_failure = FailureAction::Retry;
        assert_eq!(f.add_node(Some("p".into())), "agent");
        assert_eq!(f.add_node(None), "agent-2");
        f.nodes[0].node.id = "agent-3".into();
        assert_eq!(f.add_node(None), "agent");
        assert_eq!(f.nodes[0].node.kind, NodeKind::Agent);
        assert_eq!(f.nodes[0].node.on_failure.action, FailureAction::Retry);
        assert_eq!(f.nodes[0].node.profile_id.as_deref(), Some("p"));
    }

    #[test]
    fn edges_need_two_nodes_and_run_from_last_to_first() {
        let mut f = form(vec![node("a", &[])], vec![]);
        f.add_node(None);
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
        ed.highlight = Some("build".into());
        ed.scroll_to = Some("build".into());
        ed.confirm_leave = true;
        render(&mut state, &ws, 2);

        state.editing = Some(Editing::blank());
        render(&mut state, &ws, 2); // empty flow error, nothing saved
        assert_eq!(ws.store.flows().unwrap().len(), 1);
    }
}
