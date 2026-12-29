//! The dynamic nodes: what a `DynamicFanout`, an `OrchestratorDecision` and the spawn
//! policies read, decide and refuse. See `docs/agents/dynamic-nodes.md`.
//!
//! The run's node set never changes. A fan-out records the items of a plan on its own
//! state and a decision records its choice, and the agent nodes that follow them run more
//! or fewer instances, or none. Everything here is a pure function of the run's snapshot
//! and the states of the nodes upstream, so the engine can ask again whenever a node is
//! about to start, and a resumed or retried node comes to the same answer. Plan items and
//! decisions are text an agent wrote: they are bounded here, and only ever reach prompts
//! and the screen, never a path, a branch name or a command.

use super::git::one_line;
use super::report::{self, Report};
use crate::model::*;

pub mod condition;
pub mod loops;
pub mod race;
pub use condition::*;

/// The most options a decision node can have, and the longest one.
const MAX_OPTIONS: usize = 32;
const MAX_OPTION_CHARS: usize = 64;
/// The bounds a plan item is cut to when it is recorded.
const MAX_TITLE: usize = 200;
const MAX_DESCRIPTION: usize = 8 * 1024;
const MAX_PATHS: usize = 16;
const MAX_PATH: usize = 300;

/// Why a node was left out without anyone asking: the decision did not choose it, or the step
/// it reads from was left out.
pub const NOT_CHOSEN: &str = "not_chosen";
pub const SOURCE_SKIPPED: &str = "source_skipped";
/// Why a step was stopped or left out: another connection finished first.
pub const OTHER_FIRST: &str = "other_first";

/// The option a decision may offer to say that none of the nodes it chooses between is wanted.
pub const NONE_OPTION: &str = "none";

/// The rules a workflow's dynamic steps can break, and the node that breaks one. The start
/// dialog has a message for each, so the operator is told which step to change and how.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub node: String,
    pub rule: &'static str,
}

/// Every rule `check` can refuse a workflow for.
#[cfg(test)]
pub const RULES: [&str; 14] = [
    "policy_not_agent",
    "per_item_fanout",
    "orchestrated_decision",
    "conditional_decision",
    "conditional_option",
    "fanout_source",
    "decision_source",
    "decision_options",
    "decision_unread",
    "decision_option_unread",
    "decision_shared",
    "condition_source",
    "merge_needs_publish",
    "publish_needs_writer",
];

/// The node nearest upstream of `from` that `wanted` accepts: by the fewest dependency
/// steps, and in flow order among those equally near. `from` itself is never a candidate.
pub fn nearest<'a>(
    nodes: &'a [FlowNode],
    from: &str,
    wanted: impl Fn(&FlowNode) -> bool,
) -> Option<&'a FlowNode> {
    let mut seen: Vec<&str> = vec![from];
    let mut layer: Vec<&str> = vec![from];
    while !layer.is_empty() {
        let next: Vec<&FlowNode> = nodes
            .iter()
            .filter(|n| !seen.contains(&n.id.as_str()))
            .filter(|n| {
                nodes
                    .iter()
                    .any(|m| layer.contains(&m.id.as_str()) && m.depends_on.contains(&n.id))
            })
            .collect();
        if let Some(found) = next.iter().find(|n| wanted(n)) {
            return Some(found);
        }
        layer = next.iter().map(|n| n.id.as_str()).collect();
        seen.extend(layer.iter().copied());
    }
    None
}

/// An agent node whose profile returns the report `schema`.
fn emits(profiles: &[AgentProfile], node: &FlowNode, schema: &str) -> bool {
    node.kind == NodeKind::Agent
        && profiles
            .iter()
            .any(|p| Some(&p.id) == node.profile_id.as_ref() && p.output_schema.trim() == schema)
}

/// The agent whose `PlanReport.v1` the fan-out `fanout` reads.
pub fn plan_source<'a>(
    nodes: &'a [FlowNode],
    profiles: &[AgentProfile],
    fanout: &str,
) -> Option<&'a FlowNode> {
    nearest(nodes, fanout, |n| emits(profiles, n, report::PLAN))
}

/// The agent whose `DecisionReport.v1` the decision node `decision` reads.
pub fn decision_source<'a>(
    nodes: &'a [FlowNode],
    profiles: &[AgentProfile],
    decision: &str,
) -> Option<&'a FlowNode> {
    nearest(nodes, decision, |n| emits(profiles, n, report::DECISION))
}

/// The fan-out whose items the node `from` works through.
fn fanout_of<'a>(nodes: &'a [FlowNode], from: &str) -> Option<&'a FlowNode> {
    nearest(nodes, from, |n| n.kind == NodeKind::DynamicFanout)
}

/// The decision node the node `from` follows.
fn decision_of<'a>(nodes: &'a [FlowNode], from: &str) -> Option<&'a FlowNode> {
    nearest(nodes, from, |n| n.kind == NodeKind::OrchestratorDecision)
}

fn options_fit(options: &[String]) -> bool {
    (1..=MAX_OPTIONS).contains(&options.len())
        && options.iter().enumerate().all(|(i, option)| {
            option.trim() == option
                && (1..=MAX_OPTION_CHARS).contains(&option.chars().count())
                && !option.chars().any(char::is_control)
                && !options[..i].contains(option)
        })
}

/// The agent nodes that read the decision `decision` with the policy `policy`.
fn readers<'a>(
    nodes: &'a [FlowNode],
    decision: &str,
    policy: SpawnPolicy,
) -> impl Iterator<Item = &'a FlowNode> {
    let decision = decision.to_owned();
    nodes.iter().filter(move |n| {
        n.kind == NodeKind::Agent
            && n.spawn.policy == policy
            && decision_of(nodes, &n.id).is_some_and(|d| d.id == decision)
    })
}

fn same_options(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|o| b.contains(o))
}

/// Whether every dynamic and source control step of a workflow is wired so it can run. Nothing
/// else about a workflow is looked at. The rule that fails is named, with the node that breaks it.
///
/// - A spawn policy other than `fixed` is for agent nodes only (`policy_not_agent`).
/// - `per_plan_item` needs a fan-out upstream (`per_item_fanout`), `orchestrator` a decision
///   (`orchestrated_decision`), and `conditional` a decision (`conditional_decision`) whose
///   options include the node's own id, or it could never run (`conditional_option`).
/// - A fan-out needs an agent upstream whose profile has the output schema exactly
///   `PlanReport.v1` (`fanout_source`).
/// - A decision needs one with exactly `DecisionReport.v1` (`decision_source`), plain,
///   distinct options, at most 32 of 64 characters (`decision_options`), and an agent after
///   it with the `orchestrator` or `conditional` policy (`decision_unread`).
/// - When conditional nodes read a decision, each of its options must be the id of one of
///   them or `none` (`decision_option_unread`), so a choice never leaves every one of them
///   out by accident.
/// - Two decisions that read the same agent must offer the same options
///   (`decision_shared`), because the agent gives one `choice` for both.
/// - A source control step that only merges needs one before it that publishes
///   (`merge_needs_publish`), and every one needs an agent before it that may change files
///   (`publish_needs_writer`).
pub fn check(nodes: &[FlowNode], profiles: &[AgentProfile]) -> Result<(), Refusal> {
    for node in nodes {
        let policy = node.spawn.policy;
        let refuse = |rule| {
            Err(Refusal {
                node: node.id.clone(),
                rule,
            })
        };
        match (node.kind, policy) {
            (NodeKind::Agent, SpawnPolicy::PerPlanItem) => {
                if fanout_of(nodes, &node.id).is_none() {
                    return refuse("per_item_fanout");
                }
            }
            (NodeKind::Agent, SpawnPolicy::Orchestrator) => {
                if decision_of(nodes, &node.id).is_none() {
                    return refuse("orchestrated_decision");
                }
            }
            (NodeKind::Agent, SpawnPolicy::Conditional) => match decision_of(nodes, &node.id) {
                None => return refuse("conditional_decision"),
                Some(d) if !d.config.options.contains(&node.id) => {
                    return refuse("conditional_option");
                }
                Some(_) => {}
            },
            (_, SpawnPolicy::Fixed) => match node.kind {
                NodeKind::DynamicFanout => {
                    if plan_source(nodes, profiles, &node.id).is_none() {
                        return refuse("fanout_source");
                    }
                }
                NodeKind::OrchestratorDecision => {
                    let options = &node.config.options;
                    if !options_fit(options) {
                        return refuse("decision_options");
                    }
                    let Some(source) = decision_source(nodes, profiles, &node.id) else {
                        return refuse("decision_source");
                    };
                    let orchestrated = readers(nodes, &node.id, SpawnPolicy::Orchestrator);
                    let chosen: Vec<&FlowNode> =
                        readers(nodes, &node.id, SpawnPolicy::Conditional).collect();
                    if orchestrated.count() + chosen.len() == 0 {
                        return refuse("decision_unread");
                    }
                    if !chosen.is_empty()
                        && options
                            .iter()
                            .any(|o| o != NONE_OPTION && !chosen.iter().any(|n| n.id == *o))
                    {
                        return refuse("decision_option_unread");
                    }
                    let shared = nodes.iter().any(|other| {
                        if other.id == node.id {
                            return false;
                        }
                        if other.kind == NodeKind::OrchestratorDecision
                            && decision_source(nodes, profiles, &other.id)
                                .is_some_and(|s| s.id == source.id)
                        {
                            return !same_options(&other.config.options, options);
                        }
                        if condition::reads_upstream_decision(other)
                            && decision_source(nodes, profiles, &other.id)
                                .is_some_and(|s| s.id == source.id)
                        {
                            let other_options = condition::condition_when_options(other);
                            return !same_options(&other_options, options);
                        }
                        false
                    });
                    if shared {
                        return refuse("decision_shared");
                    }
                }
                NodeKind::Condition => {
                    condition::check_condition(nodes, profiles, node)?;
                }
                _ => {}
            },
            _ => return refuse("policy_not_agent"),
        }
    }
    super::engine::check_publishing(nodes, profiles)
}

// ---- Deciding at run time ----------------------------------------------------

/// How many instances an agent node starts with, or why it cannot start.
#[derive(Debug, PartialEq, Eq)]
pub enum Instances {
    Run(u32),
    /// The node cannot start, with the code that blocks it.
    Block(&'static str),
}

/// Why a node is left out of the run, as the code to record, or `None` when it goes on. This
/// is asked before anything else about the node, so a node that is left out asks for no
/// approval and starts no agent.
///
/// - A fan-out or a decision whose source (the planner or orchestrator it reads) was skipped
///   is skipped itself, with `source_skipped`, and so are the `per_plan_item`, `orchestrator`
///   and `conditional` nodes that read one that was, so a path that was not taken ends
///   cleanly instead of blocking on a report that never came.
/// - A `conditional` node the decision did not choose is skipped with `not_chosen`.
/// - The repeated steps of a loop whose list is empty are skipped with `empty_list`.
pub fn left_out(run: &Run, node: &FlowNode) -> Option<&'static str> {
    let graph = race::graph(run);
    let nodes: &[FlowNode] = &graph;
    // A step that started on the first of its connections is judged by that one alone.
    let won = run.node(&node.id).is_some_and(|s| s.winner.is_some());
    let state = |n: Option<&FlowNode>| n.and_then(|n| run.node(&n.id));
    let skipped = |n: Option<&FlowNode>| state(n).is_some_and(|s| s.status == NodeStatus::Skipped);
    let auto_skipped = |s: &NodeState| {
        s.status == NodeStatus::Skipped
            && matches!(
                s.skip_reason.as_deref(),
                Some(NOT_CHOSEN | SOURCE_SKIPPED | OTHER_FIRST | loops::EMPTY_LIST)
            )
    };
    let because_of_source = |n: Option<&FlowNode>| {
        state(n).is_some_and(|s| s.skip_reason.as_deref() == Some(SOURCE_SKIPPED))
    };

    if let Some(reason) = loops::left_out(run, &node.id) {
        return Some(reason);
    }

    // Inspect incoming dependency edges for Condition routing and chain/diamond propagation.
    let mut deps_seen = 0usize;
    let mut inactive_deps = 0usize;
    let mut direct_condition_skip: Option<&'static str> = None;
    for dep_id in node.depends_on.iter().filter(|_| !won) {
        let Some(dep_node) = nodes.iter().find(|n| n.id == *dep_id) else {
            continue;
        };
        deps_seen += 1;
        if dep_node.kind == NodeKind::Condition {
            if let Some(reason) = condition::condition_edge_skip(run, dep_node, &node.id) {
                inactive_deps += 1;
                direct_condition_skip.get_or_insert(reason);
            }
        } else if run.node(dep_id).is_some_and(auto_skipped) {
            inactive_deps += 1;
        }
    }

    if node.kind == NodeKind::Join {
        return (deps_seen > 0 && inactive_deps == deps_seen).then_some(SOURCE_SKIPPED);
    }
    if let Some(reason) = direct_condition_skip {
        return Some(reason);
    }
    if deps_seen > 0 && inactive_deps == deps_seen {
        return Some(SOURCE_SKIPPED);
    }

    match node.kind {
        NodeKind::DynamicFanout => {
            skipped(plan_source(nodes, &run.profiles, &node.id)).then_some(SOURCE_SKIPPED)
        }
        NodeKind::OrchestratorDecision => {
            skipped(decision_source(nodes, &run.profiles, &node.id)).then_some(SOURCE_SKIPPED)
        }
        NodeKind::Condition => skipped(condition::condition_source(nodes, &run.profiles, node))
            .then_some(SOURCE_SKIPPED),
        NodeKind::Agent => {
            let decision = decision_of(nodes, &node.id);
            match node.spawn.policy {
                SpawnPolicy::Fixed => None,
                SpawnPolicy::PerPlanItem => {
                    because_of_source(fanout_of(nodes, &node.id)).then_some(SOURCE_SKIPPED)
                }
                SpawnPolicy::Orchestrator => because_of_source(decision).then_some(SOURCE_SKIPPED),
                SpawnPolicy::Conditional => {
                    let chosen = state(decision)
                        .and_then(|s| s.decision.as_ref())
                        .is_some_and(|d| d.choice == node.id);
                    if because_of_source(decision) {
                        Some(SOURCE_SKIPPED)
                    } else if chosen {
                        None
                    } else {
                        Some(NOT_CHOSEN)
                    }
                }
            }
        }
        _ => None,
    }
}

/// The instances of an agent node, from its policy and the states of the nodes upstream.
///
/// - `fixed`: `min_instances`.
/// - `per_plan_item`: one per item the fan-out recorded. No items blocks the node
///   (`no_plan_items`), and more than `max_instances` blocks it (`too_many_items`), because
///   `max_instances` is what the workflow's concurrency check counted. `min_instances` is not
///   a requirement here: a smaller plan runs fewer.
/// - `orchestrator`: the decision's count, between `min_instances` and `max_instances`, and
///   `min_instances` when it gave none.
/// - `conditional`: `min_instances` (the node was chosen, see `left_out`).
pub fn instances(run: &Run, node: &FlowNode) -> Instances {
    let graph = race::graph(run);
    let nodes: &[FlowNode] = &graph;
    let min = node.spawn.min_instances.max(1);
    let max = node.spawn.max_instances.max(min);
    match node.spawn.policy {
        SpawnPolicy::Fixed | SpawnPolicy::Conditional => Instances::Run(min),
        SpawnPolicy::PerPlanItem => match items_of(run, node).len() {
            0 => Instances::Block("no_plan_items"),
            n if n > max as usize => Instances::Block("too_many_items"),
            n => Instances::Run(n as u32),
        },
        SpawnPolicy::Orchestrator => {
            let asked = decision_of(nodes, &node.id)
                .and_then(|d| run.node(&d.id))
                .and_then(|state| state.decision.as_ref())
                .and_then(|d| d.count);
            Instances::Run(asked.unwrap_or(min).clamp(min, max))
        }
    }
}

/// The plan items a `per_plan_item` node works through: those of the fan-out it follows.
pub fn items_of<'a>(run: &'a Run, node: &FlowNode) -> &'a [WorkItem] {
    let graph = race::graph(run);
    if node.spawn.policy != SpawnPolicy::PerPlanItem {
        return &[];
    }
    fanout_of(&graph, &node.id)
        .and_then(|fanout| run.node(&fanout.id))
        .map_or(&[], |state| &state.items)
}

/// The nodes whose reports a `per_plan_item` instance is not shown: the agent that planned
/// the items, whose report holds every one, and the other `per_plan_item` nodes before it,
/// whose reports belong to items that are not tied to this instance's.
pub fn hidden_from_item(run: &Run, node: &FlowNode) -> Vec<String> {
    let graph = race::graph(run);
    let nodes: &[FlowNode] = &graph;
    let mut hidden: Vec<String> = fanout_of(nodes, &node.id)
        .and_then(|fanout| plan_source(nodes, &run.profiles, &fanout.id))
        .map(|n| n.id.clone())
        .into_iter()
        .collect();
    let before = super::engine::upstream(nodes, &node.id);
    hidden.extend(
        before
            .iter()
            .filter(|n| n.id != node.id && n.spawn.policy == SpawnPolicy::PerPlanItem)
            .map(|n| n.id.clone()),
    );
    hidden
}

/// The nodes a Retry of the blocked node `blocked` makes start over with it, so the plan or
/// the decision it could not use is made again: the planner behind a fan-out, the
/// orchestrator behind a decision, and, for a per-item node that has too many items or none,
/// its fan-out and that fan-out's planner. Only for a block these can mend (`invalid_report`,
/// `empty_plan`, `too_many_items`, `invalid_decision`, `no_plan_items`), and only a source that
/// finished or was skipped. A loop that could not use its list has the steps it reads run again.
pub fn sources_to_reset(run: &Run, blocked: &str) -> Vec<String> {
    let graph = race::graph(run);
    let nodes: &[FlowNode] = &graph;
    let (Some(node), Some(state)) = (run.flow_node(blocked), run.node(blocked)) else {
        return Vec::new();
    };
    let code = state.failure.as_deref().unwrap_or_default();
    let mut ids: Vec<&FlowNode> = Vec::new();
    match node.kind {
        NodeKind::DynamicFanout
            if ["invalid_report", "empty_plan", "too_many_items"].contains(&code) =>
        {
            ids.extend(plan_source(nodes, &run.profiles, &node.id));
        }
        NodeKind::OrchestratorDecision
            if ["invalid_report", "invalid_decision"].contains(&code) =>
        {
            ids.extend(decision_source(nodes, &run.profiles, &node.id));
        }
        NodeKind::Condition if ["invalid_report", "invalid_decision"].contains(&code) => {
            ids.extend(condition::condition_source(nodes, &run.profiles, node));
        }
        NodeKind::Loop if ["loop_too_many_items", "loop_not_a_list"].contains(&code) => {
            let read = super::expr::references(&node.config.loop_cfg.items_expr);
            for source in nodes.iter().filter(|n| read.contains(&n.id)) {
                ids.push(source);
                // A split only hands on its plan, so the plan is made again too.
                if source.kind == NodeKind::DynamicFanout {
                    ids.extend(plan_source(nodes, &run.profiles, &source.id));
                }
            }
        }
        NodeKind::Agent
            if node.spawn.policy == SpawnPolicy::PerPlanItem
                && ["too_many_items", "no_plan_items"].contains(&code) =>
        {
            if let Some(fanout) = fanout_of(nodes, &node.id) {
                ids.push(fanout);
                ids.extend(plan_source(nodes, &run.profiles, &fanout.id));
            }
        }
        _ => {}
    }
    // What lies between a source and the blocked node starts over too, or the blocked one
    // would start at once on the outputs that the reset emptied.
    let before = super::engine::upstream(nodes, blocked);
    let mut again: Vec<&str> = ids.iter().map(|n| n.id.as_str()).collect();
    for source in &ids {
        let after = super::engine::downstream(nodes, &source.id);
        again.extend(
            before
                .iter()
                .filter(|n| n.id != blocked && after.contains(&n.id))
                .map(|n| n.id.as_str()),
        );
    }
    // A condition that is evaluated again may choose the other way: what it left out before
    // is decided again with it.
    let conditions = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Condition && again.contains(&n.id.as_str()));
    let left: Vec<String> = conditions
        .flat_map(|n| super::engine::downstream(nodes, &n.id))
        .filter(|id| {
            let reason = run.node(id).and_then(|s| s.skip_reason.as_deref());
            matches!(reason, Some(NOT_CHOSEN | SOURCE_SKIPPED))
        })
        .collect();
    again.extend(left.iter().map(String::as_str));
    nodes
        .iter()
        .filter(|n| again.contains(&n.id.as_str()))
        .filter(|n| {
            run.node(&n.id)
                .is_some_and(|s| matches!(s.status, NodeStatus::Succeeded | NodeStatus::Skipped))
        })
        .map(|n| n.id.clone())
        .collect()
}

/// What the agent `node` may answer as `choice`: the options of the decision nodes that read
/// its report.
pub fn options_for(run: &Run, node: &FlowNode) -> Vec<String> {
    let graph = race::graph(run);
    let mut options: Vec<String> = Vec::new();
    for decision in graph
        .iter()
        .filter(|n| n.kind == NodeKind::OrchestratorDecision)
    {
        let source = decision_source(&graph, &run.profiles, &decision.id);
        if source.is_some_and(|s| s.id == node.id) {
            for option in &decision.config.options {
                if !options.contains(option) {
                    options.push(option.clone());
                }
            }
        }
    }
    for (when, _) in condition::condition_branches_for(run, node) {
        if !options.contains(&when) {
            options.push(when);
        }
    }
    options
}

/// The first report of the node `source` in this run, if it has one.
fn report_of<'a>(run: &'a Run, source: Option<&FlowNode>) -> Option<&'a str> {
    let state = run.node(&source?.id)?;
    state.reports.first().map(String::as_str)
}

/// The items of the plan the fan-out `node` reads, validated and cut to bounds. Fails with
/// `invalid_report` when there is no valid `PlanReport.v1`, `empty_plan` for a plan with no
/// item, and `too_many_items` for more than the project's `Budget::max_plan_items`. A
/// planner that ran several instances is read at its first report.
pub fn plan_items(run: &Run, node: &FlowNode) -> Result<Vec<WorkItem>, &'static str> {
    let graph = race::graph(run);
    let source = plan_source(&graph, &run.profiles, &node.id);
    let text = report_of(run, source).ok_or("invalid_report")?;
    let Report::Plan(plan) = report::validate(report::PLAN, text)? else {
        return Err("invalid_report");
    };
    if plan.items.is_empty() {
        return Err("empty_plan");
    }
    if plan.items.len() > run.budget.max_plan_items as usize {
        return Err("too_many_items");
    }
    Ok(plan
        .items
        .iter()
        .map(|item| WorkItem {
            title: one_line(&item.title, MAX_TITLE),
            description: item
                .description
                .chars()
                .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                .take(MAX_DESCRIPTION)
                .collect(),
            paths: item
                .paths
                .iter()
                .map(|path| one_line(path, MAX_PATH))
                .filter(|path| !path.is_empty())
                .take(MAX_PATHS)
                .collect(),
        })
        .collect())
}

/// What the decision node `node` reads from its orchestrator's `DecisionReport.v1`. Fails with
/// `invalid_report` when there is none, and `invalid_decision` when the choice is not one of
/// the node's options (compared exactly). A count of `0` is no count.
pub fn decision(run: &Run, node: &FlowNode) -> Result<NodeDecision, &'static str> {
    let graph = race::graph(run);
    let source = decision_source(&graph, &run.profiles, &node.id);
    let text = report_of(run, source).ok_or("invalid_report")?;
    let Report::Decision(made) = report::validate(report::DECISION, text)? else {
        return Err("invalid_report");
    };
    if !node.config.options.contains(&made.choice) {
        return Err("invalid_decision");
    }
    Ok(NodeDecision {
        choice: made.choice,
        count: (made.count > 0).then_some(made.count),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, schema: &str) -> AgentProfile {
        AgentProfile {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            role: "worker".into(),
            version: 1,
            enabled: true,
            model_policy: ModelPolicy {
                provider: "claude-code".into(),
                model: "sonnet".into(),
                effort: ReasoningEffort::Default,
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: "worker".into(),
                custom: None,
            },
            permissions: AgentPermissions::read_only(),
            limits: AgentLimits::default(),
            output_schema: schema.into(),
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            instruction_ids: Default::default(),
            excluded_instruction_ids: Default::default(),
            updated_at: String::new(),
            versions: vec![],
        }
    }

    fn profiles() -> Vec<AgentProfile> {
        vec![
            profile("planner", report::PLAN),
            profile("boss", report::DECISION),
            profile("worker", report::WORKER),
        ]
    }

    fn node(id: &str, kind: NodeKind, profile: Option<&str>, deps: &[&str]) -> FlowNode {
        let mut node = FlowNode::new(id, kind);
        node.profile_id = profile.map(str::to_owned);
        node.depends_on = deps.iter().map(|d| (*d).to_owned()).collect();
        node
    }

    fn policy(mut node: FlowNode, policy: SpawnPolicy) -> FlowNode {
        node.spawn.policy = policy;
        node.spawn.max_instances = 4;
        node
    }

    fn decide(options: &[&str], deps: &[&str]) -> FlowNode {
        let mut node = node("decide", NodeKind::OrchestratorDecision, None, deps);
        node.config.options = options.iter().map(|o| (*o).to_owned()).collect();
        node
    }

    #[test]
    fn the_nearest_node_is_by_dependency_steps_then_flow_order() {
        let nodes = vec![
            node("far", NodeKind::Agent, Some("planner"), &[]),
            node("mid", NodeKind::Join, None, &["far"]),
            node("near", NodeKind::Agent, Some("planner"), &[]),
            node("also", NodeKind::Agent, Some("planner"), &[]),
            node("end", NodeKind::Join, None, &["mid", "near", "also"]),
        ];
        let planner = |n: &FlowNode| n.profile_id.is_some();
        // `near` and `also` are one step away, `far` two: flow order breaks the tie.
        assert_eq!(nearest(&nodes, "end", planner).unwrap().id, "near");
        assert_eq!(nearest(&nodes, "mid", planner).unwrap().id, "far");
        assert!(nearest(&nodes, "far", planner).is_none());
        assert!(nearest(&nodes, "nobody", planner).is_none());
    }

    /// The rule a workflow breaks and the step that breaks it, or `None`.
    fn broken(nodes: &[FlowNode]) -> Option<(String, &'static str)> {
        check(nodes, &profiles()).err().map(|r| (r.node, r.rule))
    }

    fn rule(nodes: &[FlowNode]) -> Option<&'static str> {
        broken(nodes).map(|(_, rule)| rule)
    }

    #[test]
    fn every_dynamic_step_needs_what_it_reads() {
        let plan = node("plan", NodeKind::Agent, Some("planner"), &[]);
        let fan = node("fan", NodeKind::DynamicFanout, None, &["plan"]);
        let each = policy(
            node("each", NodeKind::Agent, Some("worker"), &["fan"]),
            SpawnPolicy::PerPlanItem,
        );
        let flow = vec![plan.clone(), fan.clone(), each.clone()];
        assert_eq!(broken(&flow), None);
        // No planner upstream of the fan-out, or one whose schema is another report: the
        // refusal names the fan-out.
        assert_eq!(
            broken(&[fan.clone(), each.clone()]),
            Some(("fan".into(), "fanout_source"))
        );
        let mut other = plan.clone();
        other.profile_id = Some("worker".into());
        assert_eq!(
            broken(&[other, fan.clone(), each.clone()]),
            Some(("fan".into(), "fanout_source"))
        );
        // A per-item node with no fan-out.
        let lone = policy(
            node("lone", NodeKind::Agent, Some("worker"), &["plan"]),
            SpawnPolicy::PerPlanItem,
        );
        assert_eq!(
            broken(&[plan.clone(), lone]),
            Some(("lone".into(), "per_item_fanout"))
        );
        // A spawn policy on a node that is not an agent.
        let mut gate = node("gate", NodeKind::Join, None, &["plan"]);
        gate.spawn.policy = SpawnPolicy::Conditional;
        assert_eq!(
            broken(&[plan, gate]),
            Some(("gate".into(), "policy_not_agent"))
        );
    }

    #[test]
    fn every_rule_has_a_message_in_every_language() {
        for locale in crate::i18n::Locale::ALL {
            for rule in RULES {
                let key = format!("runs.refusal.rule.{rule}");
                let text = locale.text(&key);
                assert_ne!(text, key, "{key} in {}", locale.code());
                assert!(text.contains("{node}"), "{key} names the step");
            }
        }
        // And the code of each rule that `check` gives is in the list.
        for rule in [
            "policy_not_agent",
            "per_item_fanout",
            "orchestrated_decision",
            "conditional_decision",
            "conditional_option",
            "fanout_source",
            "decision_source",
            "decision_options",
            "decision_unread",
            "decision_option_unread",
            "decision_shared",
            "condition_source",
            "merge_needs_publish",
            "publish_needs_writer",
        ] {
            assert!(RULES.contains(&rule), "{rule}");
        }
    }

    #[test]
    fn a_decision_needs_an_orchestrator_plain_options_and_a_reader() {
        let boss = node("boss", NodeKind::Agent, Some("boss"), &[]);
        let reader = |policy_of| {
            policy(
                node("small", NodeKind::Agent, Some("worker"), &["decide"]),
                policy_of,
            )
        };
        let flow = |options: &[&str], reader: FlowNode| {
            vec![boss.clone(), decide(options, &["boss"]), reader]
        };
        assert_eq!(
            rule(&flow(&["small", "none"], reader(SpawnPolicy::Conditional))),
            None
        );
        assert_eq!(rule(&flow(&["x"], reader(SpawnPolicy::Orchestrator))), None);
        // The conditional node is not among the options: it could never run. (Read in flow
        // order, so the conditional node is listed before its decision to be found first.)
        let mut listed_first = flow(&["big"], reader(SpawnPolicy::Conditional));
        listed_first.swap(1, 2);
        assert_eq!(
            broken(&listed_first),
            Some(("small".into(), "conditional_option"))
        );
        assert_eq!(
            broken(&flow(&["big"], reader(SpawnPolicy::Conditional))),
            Some(("decide".into(), "decision_option_unread"))
        );
        // Nothing reads the decision.
        assert_eq!(
            broken(&flow(&["small"], reader(SpawnPolicy::Fixed))),
            Some(("decide".into(), "decision_unread"))
        );
        // Options that are empty, repeated, padded, too long, too many, or hold a control.
        let long = "x".repeat(MAX_OPTION_CHARS + 1);
        let many: Vec<String> = (0..=MAX_OPTIONS).map(|i| format!("o{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for bad in [
            vec![],
            vec!["small", "small"],
            vec![" small"],
            vec![""],
            vec![long.as_str()],
            many,
            vec!["sm\nall"],
        ] {
            assert_eq!(
                rule(&flow(&bad, reader(SpawnPolicy::Orchestrator))),
                Some("decision_options"),
                "{bad:?}"
            );
        }
        // A decision with no orchestrator upstream.
        assert_eq!(
            rule(&[decide(&["small"], &[]), reader(SpawnPolicy::Conditional)]),
            Some("decision_source")
        );
        // The nearest decision is the one a node reads, so it is checked against that one.
        let second = {
            let mut second = decide(&["other"], &["decide"]);
            second.id = "second".into();
            second
        };
        let chained = [
            boss.clone(),
            decide(&["small"], &["boss"]),
            second,
            policy(
                node("small", NodeKind::Agent, Some("worker"), &["second"]),
                SpawnPolicy::Conditional,
            ),
        ];
        assert!(rule(&chained).is_some());
    }

    #[test]
    fn a_choice_that_names_no_conditional_node_is_refused_unless_it_is_none() {
        let boss = node("boss", NodeKind::Agent, Some("boss"), &[]);
        let conditional = |id: &str| {
            policy(
                node(id, NodeKind::Agent, Some("worker"), &["decide"]),
                SpawnPolicy::Conditional,
            )
        };
        let flow = |options: &[&str]| {
            vec![
                boss.clone(),
                decide(options, &["boss"]),
                conditional("small"),
                conditional("big"),
            ]
        };
        assert_eq!(rule(&flow(&["small", "big"])), None);
        assert_eq!(rule(&flow(&["small", "big", "none"])), None);
        // `huge` would leave both conditional nodes out and the run would still succeed.
        assert_eq!(
            broken(&flow(&["small", "big", "huge"])),
            Some(("decide".into(), "decision_option_unread"))
        );
        // The same holds with a count reader next to them: the conditional ones still depend
        // on the choice.
        let mut mixed = flow(&["small", "big", "huge"]);
        mixed.push(policy(
            node("sized", NodeKind::Agent, Some("worker"), &["decide"]),
            SpawnPolicy::Orchestrator,
        ));
        assert_eq!(rule(&mixed), Some("decision_option_unread"));
        // With only count readers, any option is fine.
        let counted = vec![
            boss.clone(),
            decide(&["one", "many"], &["boss"]),
            policy(
                node("sized", NodeKind::Agent, Some("worker"), &["decide"]),
                SpawnPolicy::Orchestrator,
            ),
        ];
        assert_eq!(rule(&counted), None);
    }

    #[test]
    fn decisions_that_share_an_orchestrator_must_offer_the_same_options() {
        let boss = node("boss", NodeKind::Agent, Some("boss"), &[]);
        let mut first = decide(&["a", "none"], &["boss"]);
        first.id = "d1".into();
        let mut second = decide(&["c", "none"], &["boss"]);
        second.id = "d2".into();
        let reader = |id: &str, dep: &str| {
            policy(
                node(id, NodeKind::Agent, Some("worker"), &[dep]),
                SpawnPolicy::Conditional,
            )
        };
        let nodes = vec![
            boss.clone(),
            first.clone(),
            second.clone(),
            reader("a", "d1"),
            reader("c", "d2"),
        ];
        assert_eq!(
            broken(&nodes),
            Some(("d1".into(), "decision_shared")),
            "one choice cannot serve both"
        );
        // The same set in another order is the same, and a decision of another orchestrator
        // is not compared.
        let mut same = nodes.clone();
        same[2].config.options = vec!["none".into(), "a".into()];
        same[4] = policy(
            node("sized", NodeKind::Agent, Some("worker"), &["d2"]),
            SpawnPolicy::Orchestrator,
        );
        assert_eq!(rule(&same), None);
        let mut other_boss = nodes.clone();
        other_boss.push(node("boss2", NodeKind::Agent, Some("boss"), &[]));
        other_boss[2].depends_on = vec!["boss2".into()];
        assert_eq!(rule(&other_boss), None);
    }

    fn run_of(nodes: Vec<FlowNode>) -> Run {
        let states = nodes.iter().map(|n| NodeState::new(&n.id)).collect();
        let flow = WorkflowDefinition {
            id: "flow-1".into(),
            name: "Flow".into(),
            description: String::new(),
            version: 1,
            nodes,
            rework_edges: vec![],
            data_edges: vec![],
            settings: FlowSettings::default(),
            updated_at: String::new(),
            versions: vec![],
            layout: Default::default(),
        };
        let task = Task {
            id: "task-1".into(),
            title: "Do it".into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            status: TaskStatus::Open,
            labels: vec![],
            created_at: String::new(),
            updated_at: String::new(),
        };
        Run {
            id: "run-1".into(),
            task: Some(task),
            run_inputs: Default::default(),
            trigger: Default::default(),
            workspace_mode: Default::default(),
            file_changes: vec![],
            flow,
            profiles: profiles(),
            skills: vec![],
            instructions: vec![],
            budget: Budget::default(),
            tool_policy: ToolPolicy::default(),
            endpoints: Default::default(),
            status: RunStatus::Running,
            base_commit: String::new(),
            base_branch: String::new(),
            branch: String::new(),
            run_branch_created: false,
            nodes: states,
            rework_loops: vec![],
            condition_loops: Default::default(),
            rework_notes: vec![],
            plan_revisions: vec![],
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
            effects: vec![],
            cause: None,
            created_at: String::new(),
            updated_at: String::new(),
            finished_at: None,
        }
    }

    fn state<'a>(run: &'a mut Run, id: &str) -> &'a mut NodeState {
        let i = run.node_index(id).unwrap();
        &mut run.nodes[i]
    }

    fn plan_with(items: usize) -> String {
        let items: Vec<_> = (0..items)
            .map(|i| {
                serde_json::json!({"title": format!("T{i}"), "description": "d", "paths": ["a"]})
            })
            .collect();
        serde_json::json!({"version": report::PLAN, "summary": "s", "items": items}).to_string()
    }

    fn decision_text(choice: &str, count: u32) -> String {
        serde_json::json!({
            "version": report::DECISION, "choice": choice, "count": count, "reason": "r"
        })
        .to_string()
    }

    #[test]
    fn a_plan_is_read_validated_and_bounded() {
        let flow = vec![
            node("plan", NodeKind::Agent, Some("planner"), &[]),
            node("fan", NodeKind::DynamicFanout, None, &["plan"]),
        ];
        let mut run = run_of(flow.clone());
        let fan = &flow[1];
        assert_eq!(
            plan_items(&run, fan),
            Err("invalid_report"),
            "no report yet"
        );
        state(&mut run, "plan").reports = vec!["not json".into()];
        assert_eq!(plan_items(&run, fan), Err("invalid_report"));
        state(&mut run, "plan").reports = vec![plan_with(0)];
        assert_eq!(plan_items(&run, fan), Err("empty_plan"));
        state(&mut run, "plan").reports = vec![plan_with(MAX_PLAN_ITEMS + 1)];
        assert_eq!(plan_items(&run, fan), Err("too_many_items"));
        state(&mut run, "plan").reports = vec![plan_with(MAX_PLAN_ITEMS)];
        assert_eq!(plan_items(&run, fan).unwrap().len(), MAX_PLAN_ITEMS);
        // The project sets the bound.
        run.budget.max_plan_items = 3;
        assert_eq!(plan_items(&run, fan), Err("too_many_items"));
        state(&mut run, "plan").reports = vec![plan_with(3)];
        assert_eq!(plan_items(&run, fan).unwrap().len(), 3);

        // What a plan item holds is cut, and kept in one line where it is a name.
        let long = "x".repeat(MAX_DESCRIPTION + 50);
        let paths: Vec<String> = (0..MAX_PATHS + 4).map(|i| format!("p{i}")).collect();
        let text = serde_json::json!({
            "version": report::PLAN, "summary": "s",
            "items": [{"title": format!("a\nb\u{1b}[31m{}", "t".repeat(400)),
                       "description": format!("{long}\u{7}"), "paths": paths}]
        })
        .to_string();
        state(&mut run, "plan").reports = vec![text];
        let items = plan_items(&run, fan).unwrap();
        assert_eq!(items[0].title.chars().count(), MAX_TITLE);
        assert!(items[0].title.starts_with("a b [31m"));
        assert_eq!(items[0].description.chars().count(), MAX_DESCRIPTION);
        assert_eq!(items[0].paths.len(), MAX_PATHS);
    }

    #[test]
    fn a_decision_must_choose_one_of_its_options() {
        let flow = vec![
            node("boss", NodeKind::Agent, Some("boss"), &[]),
            decide(&["small", "big"], &["boss"]),
        ];
        let mut run = run_of(flow.clone());
        let decide = &flow[1];
        assert_eq!(decision(&run, decide), Err("invalid_report"));
        state(&mut run, "boss").reports = vec![decision_text("small", 3)];
        assert_eq!(
            decision(&run, decide),
            Ok(NodeDecision {
                choice: "small".into(),
                count: Some(3)
            })
        );
        // Zero is no count.
        state(&mut run, "boss").reports = vec![decision_text("big", 0)];
        assert_eq!(decision(&run, decide).unwrap().count, None);
        for choice in ["huge", "Small", " small", ""] {
            state(&mut run, "boss").reports = vec![decision_text(choice, 1)];
            assert_eq!(decision(&run, decide), Err("invalid_decision"), "{choice}");
        }
        state(&mut run, "boss").reports = vec![decision_text("small", 99)];
        assert_eq!(decision(&run, decide), Err("invalid_report"));
    }

    #[test]
    fn the_instances_follow_the_policy_and_what_is_upstream() {
        let mut each = policy(
            node("each", NodeKind::Agent, Some("worker"), &["fan"]),
            SpawnPolicy::PerPlanItem,
        );
        each.spawn.min_instances = 2;
        let mut sized = policy(
            node("sized", NodeKind::Agent, Some("worker"), &["decide"]),
            SpawnPolicy::Orchestrator,
        );
        sized.spawn.min_instances = 2;
        sized.spawn.max_instances = 3;
        let small = policy(
            node("small", NodeKind::Agent, Some("worker"), &["decide"]),
            SpawnPolicy::Conditional,
        );
        let flow = vec![
            node("plan", NodeKind::Agent, Some("planner"), &[]),
            node("fan", NodeKind::DynamicFanout, None, &["plan"]),
            each.clone(),
            node("boss", NodeKind::Agent, Some("boss"), &[]),
            decide(&["small"], &["boss"]),
            sized.clone(),
            small.clone(),
        ];
        let mut run = run_of(flow);
        let item = |t: &str| WorkItem {
            title: t.into(),
            description: String::new(),
            paths: vec![],
        };
        // A fixed node runs its minimum, and at least one.
        let mut fixed = node("fixed", NodeKind::Agent, Some("worker"), &[]);
        fixed.spawn.min_instances = 0;
        assert_eq!(instances(&run, &fixed), Instances::Run(1));
        // No items: blocked. Fewer than the minimum is fine. Over the maximum is blocked.
        assert_eq!(instances(&run, &each), Instances::Block("no_plan_items"));
        state(&mut run, "fan").items = vec![item("a")];
        assert_eq!(instances(&run, &each), Instances::Run(1));
        state(&mut run, "fan").items = (0..4).map(|i| item(&i.to_string())).collect();
        assert_eq!(instances(&run, &each), Instances::Run(4));
        state(&mut run, "fan").items = (0..5).map(|i| item(&i.to_string())).collect();
        assert_eq!(instances(&run, &each), Instances::Block("too_many_items"));
        assert_eq!(items_of(&run, &each).len(), 5);
        assert!(items_of(&run, &sized).is_empty());
        assert_eq!(hidden_from_item(&run, &each), ["plan"]);
        // No decision: the minimum, and a conditional node is left out.
        assert_eq!(instances(&run, &sized), Instances::Run(2));
        assert_eq!(left_out(&run, &small), Some(NOT_CHOSEN));
        assert_eq!(left_out(&run, &sized), None);
        // The count is clamped to the node's own range.
        for (count, wanted) in [
            (None, 2),
            (Some(1), 2),
            (Some(2), 2),
            (Some(3), 3),
            (Some(9), 3),
        ] {
            state(&mut run, "decide").decision = Some(NodeDecision {
                choice: "small".into(),
                count,
            });
            assert_eq!(instances(&run, &sized), Instances::Run(wanted), "{count:?}");
        }
        // A conditional node runs its minimum when it is the choice, and not otherwise.
        assert_eq!(left_out(&run, &small), None);
        assert_eq!(instances(&run, &small), Instances::Run(1));
        state(&mut run, "decide").decision = Some(NodeDecision {
            choice: "big".into(),
            count: None,
        });
        assert_eq!(left_out(&run, &small), Some(NOT_CHOSEN));
        // The orchestrator is told its options.
        assert_eq!(options_for(&run, &run.flow.nodes[3].clone()), ["small"]);
        assert!(options_for(&run, &each).is_empty());
    }
}
