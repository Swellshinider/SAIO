//! The dynamic nodes: what a `DynamicFanout`, an `OrchestratorDecision` and the spawn
//! policies read, decide and refuse. See `docs/agents/runner.md`.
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

/// The most options a decision node can have, and the longest one.
const MAX_OPTIONS: usize = 32;
const MAX_OPTION_CHARS: usize = 64;
/// The bounds a plan item is cut to when it is recorded.
const MAX_TITLE: usize = 200;
const MAX_DESCRIPTION: usize = 8 * 1024;
const MAX_PATHS: usize = 16;
const MAX_PATH: usize = 300;

/// Refusal of a start whose dynamic steps cannot work as wired.
const REFUSED: &str = "node_not_runnable";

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

/// A decision that nothing reads is meaningless: some node must take its count or be
/// chosen by it.
fn consumed(nodes: &[FlowNode], decision: &str) -> bool {
    nodes.iter().any(|n| {
        n.kind == NodeKind::Agent
            && matches!(
                n.spawn.policy,
                SpawnPolicy::Orchestrator | SpawnPolicy::Conditional
            )
            && decision_of(nodes, &n.id).is_some_and(|d| d.id == decision)
    })
}

/// Whether every dynamic step of a workflow is wired so it can run, as the code that
/// refuses the start (`node_not_runnable`). Nothing else about a workflow is looked at.
///
/// - A spawn policy other than `fixed` is for agent nodes only.
/// - `per_plan_item` needs a fan-out upstream, `orchestrator` a decision, and `conditional`
///   a decision whose options include the node's own id (or it could never run).
/// - A fan-out needs an agent upstream whose profile returns `PlanReport.v1`.
/// - A decision needs one to return `DecisionReport.v1`, plain, distinct options (at most
///   32 of 64 characters) and an agent that follows it with the `orchestrator` or
///   `conditional` policy.
pub fn check(nodes: &[FlowNode], profiles: &[AgentProfile]) -> Result<(), &'static str> {
    for node in nodes {
        let policy = node.spawn.policy;
        let fits = match (node.kind, policy) {
            (NodeKind::Agent, SpawnPolicy::PerPlanItem) => fanout_of(nodes, &node.id).is_some(),
            (NodeKind::Agent, SpawnPolicy::Orchestrator) => decision_of(nodes, &node.id).is_some(),
            (NodeKind::Agent, SpawnPolicy::Conditional) => {
                decision_of(nodes, &node.id).is_some_and(|d| d.config.options.contains(&node.id))
            }
            (_, SpawnPolicy::Fixed) => match node.kind {
                NodeKind::DynamicFanout => plan_source(nodes, profiles, &node.id).is_some(),
                NodeKind::OrchestratorDecision => {
                    options_fit(&node.config.options)
                        && decision_source(nodes, profiles, &node.id).is_some()
                        && consumed(nodes, &node.id)
                }
                _ => true,
            },
            _ => false,
        };
        if !fits {
            return Err(REFUSED);
        }
    }
    Ok(())
}

// ---- Deciding at run time ----------------------------------------------------

/// How many instances an agent node starts with, or why it does not start.
#[derive(Debug, PartialEq, Eq)]
pub enum Instances {
    Run(u32),
    /// The node is left out because the decision did not choose it.
    Skip,
    /// The node cannot start, with the code that blocks it.
    Block(&'static str),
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
/// - `conditional`: `min_instances` when the decision chose this node's id, else the node is
///   skipped.
pub fn instances(run: &Run, node: &FlowNode) -> Instances {
    let nodes = &run.flow.nodes;
    let min = node.spawn.min_instances.max(1);
    let max = node.spawn.max_instances.max(min);
    let decision = || {
        decision_of(nodes, &node.id)
            .and_then(|d| run.node(&d.id))
            .and_then(|state| state.decision.as_ref())
    };
    match node.spawn.policy {
        SpawnPolicy::Fixed => Instances::Run(min),
        SpawnPolicy::PerPlanItem => match items_of(run, node).len() {
            0 => Instances::Block("no_plan_items"),
            n if n > max as usize => Instances::Block("too_many_items"),
            n => Instances::Run(n as u32),
        },
        SpawnPolicy::Orchestrator => Instances::Run(
            decision()
                .and_then(|d| d.count)
                .unwrap_or(min)
                .clamp(min, max),
        ),
        SpawnPolicy::Conditional => {
            if decision().is_some_and(|d| d.choice == node.id) {
                Instances::Run(min)
            } else {
                Instances::Skip
            }
        }
    }
}

/// The plan items a `per_plan_item` node works through: those of the fan-out it follows.
pub fn items_of<'a>(run: &'a Run, node: &FlowNode) -> &'a [WorkItem] {
    if node.spawn.policy != SpawnPolicy::PerPlanItem {
        return &[];
    }
    fanout_of(&run.flow.nodes, &node.id)
        .and_then(|fanout| run.node(&fanout.id))
        .map_or(&[], |state| &state.items)
}

/// The agent that planned the items of a `per_plan_item` node. Its report holds every item,
/// so an instance, which is only to know its own, is not shown it.
pub fn planner_of(run: &Run, node: &FlowNode) -> Option<String> {
    let fanout = fanout_of(&run.flow.nodes, &node.id)?;
    plan_source(&run.flow.nodes, &run.profiles, &fanout.id).map(|n| n.id.clone())
}

/// What the agent `node` may answer as `choice`: the options of the decision nodes that read
/// its report.
pub fn options_for(run: &Run, node: &FlowNode) -> Vec<String> {
    let mut options: Vec<String> = Vec::new();
    for decision in run
        .flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::OrchestratorDecision)
    {
        let source = decision_source(&run.flow.nodes, &run.profiles, &decision.id);
        if source.is_some_and(|s| s.id == node.id) {
            for option in &decision.config.options {
                if !options.contains(option) {
                    options.push(option.clone());
                }
            }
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
/// item, and `too_many_items` for more than `MAX_PLAN_ITEMS`. A planner that ran several
/// instances is read at its first report.
pub fn plan_items(run: &Run, node: &FlowNode) -> Result<Vec<WorkItem>, &'static str> {
    let source = plan_source(&run.flow.nodes, &run.profiles, &node.id);
    let text = report_of(run, source).ok_or("invalid_report")?;
    let Report::Plan(plan) = report::validate(report::PLAN, text)? else {
        return Err("invalid_report");
    };
    if plan.items.is_empty() {
        return Err("empty_plan");
    }
    if plan.items.len() > MAX_PLAN_ITEMS {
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
    let source = decision_source(&run.flow.nodes, &run.profiles, &node.id);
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
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: "worker".into(),
                custom: None,
            },
            permissions: AgentPermissions::read_only(),
            limits: AgentLimits::default(),
            output_schema: schema.into(),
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

    #[test]
    fn every_dynamic_step_needs_what_it_reads() {
        let plan = node("plan", NodeKind::Agent, Some("planner"), &[]);
        let fan = node("fan", NodeKind::DynamicFanout, None, &["plan"]);
        let each = policy(
            node("each", NodeKind::Agent, Some("worker"), &["fan"]),
            SpawnPolicy::PerPlanItem,
        );
        let flow = vec![plan.clone(), fan.clone(), each.clone()];
        assert_eq!(check(&flow, &profiles()), Ok(()));
        // No planner upstream of the fan-out, or one that answers another report.
        assert_eq!(
            check(&[fan.clone(), each.clone()], &profiles()),
            Err(REFUSED)
        );
        let mut other = plan.clone();
        other.profile_id = Some("worker".into());
        assert_eq!(
            check(&[other, fan.clone(), each.clone()], &profiles()),
            Err(REFUSED)
        );
        // A per-item node with no fan-out.
        let lone = policy(
            node("lone", NodeKind::Agent, Some("worker"), &["plan"]),
            SpawnPolicy::PerPlanItem,
        );
        assert_eq!(check(&[plan.clone(), lone], &profiles()), Err(REFUSED));
        // A spawn policy on a node that is not an agent.
        let mut gate = node("gate", NodeKind::Join, None, &["plan"]);
        gate.spawn.policy = SpawnPolicy::Conditional;
        assert_eq!(check(&[plan, gate], &profiles()), Err(REFUSED));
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
        let good = |options: &[&str], reader: FlowNode| {
            check(
                &[boss.clone(), decide(options, &["boss"]), reader],
                &profiles(),
            )
        };
        assert_eq!(
            good(&["small", "big"], reader(SpawnPolicy::Conditional)),
            Ok(())
        );
        assert_eq!(good(&["x"], reader(SpawnPolicy::Orchestrator)), Ok(()));
        // The conditional node is not among the options: it could never run.
        assert_eq!(
            good(&["big"], reader(SpawnPolicy::Conditional)),
            Err(REFUSED)
        );
        // Nothing reads the decision.
        assert_eq!(good(&["small"], reader(SpawnPolicy::Fixed)), Err(REFUSED));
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
                good(&bad, reader(SpawnPolicy::Orchestrator)),
                Err(REFUSED),
                "{bad:?}"
            );
        }
        // A decision with no orchestrator upstream.
        let no_boss = [decide(&["small"], &[]), reader(SpawnPolicy::Conditional)];
        assert_eq!(check(&no_boss, &profiles()), Err(REFUSED));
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
        assert_eq!(check(&chained, &profiles()), Err(REFUSED));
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
            settings: FlowSettings::default(),
            updated_at: String::new(),
            versions: vec![],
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
            task,
            flow,
            profiles: profiles(),
            budget: Budget::default(),
            tool_policy: ToolPolicy::default(),
            status: RunStatus::Running,
            base_commit: String::new(),
            branch: String::new(),
            nodes: states,
            rework_loops: vec![],
            rework_notes: vec![],
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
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
        assert_eq!(planner_of(&run, &each).as_deref(), Some("plan"));
        // No decision: the minimum, and a conditional node is left out.
        assert_eq!(instances(&run, &sized), Instances::Run(2));
        assert_eq!(instances(&run, &small), Instances::Skip);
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
        assert_eq!(instances(&run, &small), Instances::Run(1));
        state(&mut run, "decide").decision = Some(NodeDecision {
            choice: "big".into(),
            count: None,
        });
        assert_eq!(instances(&run, &small), Instances::Skip);
        // The orchestrator is told its options.
        assert_eq!(options_for(&run, &run.flow.nodes[3].clone()), ["small"]);
        assert!(options_for(&run, &each).is_empty());
    }
}
