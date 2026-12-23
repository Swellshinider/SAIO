//! How a step runs: how many agents, when it starts and what happens when agents' work
//! conflicts.

use gpui_kit::component::radio::Radio;

use super::data_picker::edit_step;
use super::publish_panel::agent_button;
use super::*;
use crate::run::dynamic::loops;
use crate::theme::px;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExecMode {
    Single,
    PerPlanItem,
    MultipleFixed,
    Orchestrator,
    Conditional,
}

impl ExecMode {
    const ALL: [Self; 5] = [
        Self::Single,
        Self::PerPlanItem,
        Self::MultipleFixed,
        Self::Orchestrator,
        Self::Conditional,
    ];

    pub(super) fn from_node(node: &FlowNode) -> Self {
        match node.spawn.policy {
            SpawnPolicy::Fixed
                if node.spawn.min_instances <= 1 && node.spawn.max_instances <= 1 =>
            {
                Self::Single
            }
            SpawnPolicy::Fixed => Self::MultipleFixed,
            SpawnPolicy::PerPlanItem => Self::PerPlanItem,
            SpawnPolicy::Orchestrator => Self::Orchestrator,
            SpawnPolicy::Conditional => Self::Conditional,
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::PerPlanItem => "per_plan_item",
            Self::MultipleFixed => "multiple_fixed",
            Self::Orchestrator => "orchestrator",
            Self::Conditional => "conditional",
        }
    }

    /// The choices for the step `id`: the two that read an orchestrator decision only when
    /// such a step comes before it, or when the step already uses one.
    pub(super) fn offered(form: &FlowForm, node: &FlowNode) -> Vec<Self> {
        let before = handoff::form_ancestors(form, &node.id);
        let decides = form
            .nodes
            .iter()
            .any(|n| n.node.kind == NodeKind::OrchestratorDecision && before.contains(&n.node.id));
        let current = Self::from_node(node);
        Self::ALL
            .into_iter()
            .filter(|mode| {
                !matches!(mode, Self::Orchestrator | Self::Conditional)
                    || decides
                    || *mode == current
            })
            .collect()
    }

    pub(super) fn apply(self, node: &mut FlowNode, profile_limit: Option<u32>) {
        let cap_hint = profile_limit.map_or(4, |l| l.clamp(1, 4));
        match self {
            Self::Single => {
                node.spawn.policy = SpawnPolicy::Fixed;
                node.spawn.min_instances = 1;
                node.spawn.max_instances = 1;
                node.spawn.concurrency_cap = 1;
            }
            Self::PerPlanItem => {
                node.spawn.policy = SpawnPolicy::PerPlanItem;
                if node.spawn.max_instances <= 1 {
                    node.spawn.min_instances = 1;
                    node.spawn.max_instances = cap_hint;
                    node.spawn.concurrency_cap = cap_hint;
                }
            }
            Self::MultipleFixed => {
                node.spawn.policy = SpawnPolicy::Fixed;
                if node.spawn.max_instances <= 1 {
                    let target = profile_limit.map_or(2, |l| l.clamp(1, 2));
                    node.spawn.min_instances = 1;
                    node.spawn.max_instances = target;
                    node.spawn.concurrency_cap = target;
                }
            }
            Self::Orchestrator => {
                node.spawn.policy = SpawnPolicy::Orchestrator;
            }
            Self::Conditional => {
                node.spawn.policy = SpawnPolicy::Conditional;
            }
        }
    }
}

impl FlowForm {
    /// What the operator's new connection from `from` to `to` answers. A step split into plan
    /// items gives the agent after it one item each, unless its execution was already chosen.
    pub(super) fn connected(&mut self, from: &str, to: &str, agents: &[AgentProfile], loc: Locale) {
        self.fill_from(from, to, agents, loc);
        let splits = self
            .nodes
            .iter()
            .any(|n| n.node.id == from && n.node.kind == NodeKind::DynamicFanout);
        if splits
            && let Some(n) = self.nodes.iter_mut().find(|n| n.node.id == to)
            && n.node.kind == NodeKind::Agent
            && ExecMode::from_node(&n.node) == ExecMode::Single
        {
            let limit = agents
                .iter()
                .find(|a| Some(&a.id) == n.node.profile_id.as_ref())
                .map(|a| a.limits.max_instances);
            ExecMode::PerPlanItem.apply(&mut n.node, limit);
        }
    }
}

/// How many connections of `node` can start it. A loop that repeats the step is what the step
/// runs inside of, not one of them.
pub(super) fn competing(form: &FlowForm, node: &FlowNode) -> usize {
    let nodes = form.flow_nodes();
    node.depends_on
        .iter()
        .filter(|dep| {
            !nodes
                .iter()
                .find(|n| n.id == **dep)
                .is_some_and(|owner| loops::body(&nodes, owner).contains(&node.id))
        })
        .count()
}

/// One of the exclusive choices of a setting.
fn option(
    name: String,
    label: &str,
    checked: bool,
    set: impl Fn(&mut FlowNode) + 'static,
    cx: &mut Context<SaioApp>,
) -> Div {
    let radio = Radio::new(SharedString::from(name.clone()))
        .small()
        .label(label.to_owned())
        .checked(checked)
        .on_click(cx.listener(move |app, _: &bool, _, cx| {
            edit_step(app, |n| set(n));
            cx.notify();
        }));
    div()
        .w_full()
        .debug_selector(move || name.clone())
        .child(radio)
}

pub(super) fn render_start_when(
    loc: Locale,
    form: &FlowForm,
    node: &FlowNode,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if competing(form, node) < 2 {
        return None;
    }
    let choices = v_flex().w_full().gap(px(6.0)).children(
        [(StartWhen::All, "all"), (StartWhen::First, "first")].map(|(when, key)| {
            option(
                format!("wf-start-{key}"),
                loc.text(&format!("workflows.start_when.{key}")),
                node.start_when == when,
                move |n| n.start_when = when,
                cx,
            )
        }),
    );
    let hint = (node.start_when == StartWhen::First)
        .then(|| loc.text("workflows.start_when.hint").to_owned().into());
    Some(
        widgets::field(
            loc.text("workflows.start_when").to_owned(),
            hint,
            choices,
            cx,
        )
        .into_any_element(),
    )
}

pub(super) fn render_conflicts(
    loc: Locale,
    form: &FlowForm,
    node: &FlowNode,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let joins = node.kind == NodeKind::Integration
        || (node.kind == NodeKind::SourceControl && node.config.commits());
    if !joins {
        return None;
    }
    let policy = node.config.on_conflict;
    let choices = v_flex().w_full().gap(px(6.0)).children(
        [
            (ConflictPolicy::Ask, "ask"),
            (ConflictPolicy::AgentReview, "agent_review"),
            (ConflictPolicy::AgentAuto, "agent_auto"),
        ]
        .map(|(value, key)| {
            option(
                format!("wf-conflict-{key}"),
                loc.text(&format!("workflows.on_conflict.{key}")),
                policy == value,
                move |n| n.config.on_conflict = value,
                cx,
            )
        }),
    );
    let agent = (policy != ConflictPolicy::Ask).then(|| {
        let writers = agents
            .iter()
            .filter(|a| a.permissions.filesystem.write || a.permissions.filesystem.delete)
            .cloned()
            .collect();
        let picker = agent_button(
            "wf-conflict-agent",
            loc,
            writers,
            node.config.conflict_profile_id.clone().unwrap_or_default(),
            Some("workflows.on_conflict.author"),
            |app, id| edit_step(app, |n| n.config.conflict_profile_id = id),
            cx,
        );
        widgets::field(
            loc.text("workflows.on_conflict.agent").to_owned(),
            (form.settings.mode == FlowMode::Manual)
                .then(|| loc.text("workflows.on_conflict.manual").to_owned().into()),
            picker,
            cx,
        )
    });
    Some(
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(widgets::field(
                loc.text("workflows.on_conflict").to_owned(),
                None,
                choices,
                cx,
            ))
            .children(agent)
            .into_any_element(),
    )
}
