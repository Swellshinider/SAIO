//! Pure data-flow and communication summary for workflow steps and canvas edges.

use std::collections::{HashMap, HashSet};

use super::FlowForm;
use super::data_picker::{Takes, available, port_name};
use crate::i18n::Locale;
use crate::model::{
    AgentProfile, ConditionMode, ConditionRule, FlowNode, NodeKind, SourceControlAction,
    SpawnPolicy,
};
use crate::run::{dynamic::loops, expr, report};
use crate::theme::Tone;

/// Plain-language communication summary derived for one workflow step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StepHandoff {
    pub(super) receives: Vec<String>,
    pub(super) produces: String,
    /// The data later steps can use, each with its type.
    pub(super) data: Vec<String>,
    pub(super) card_hint: String,
}

/// Short semantic badge painted on a canvas edge or rework arc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EdgeBadge {
    pub(super) text: String,
    pub(super) tone: Tone,
}

/// One bounded rework loop defined inside a `Condition` node's branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ConditionReworkLoop {
    pub(super) from: String,
    pub(super) to: String,
    pub(super) label: String,
    pub(super) max_loops: u32,
    /// Whether the branch is the one below the card.
    pub(super) below: bool,
}

/// All strict upstream ancestors of `id` in `nodes` (following `depends_on` transitively).
pub(super) fn ancestors_of<'a>(nodes: &'a [FlowNode], id: &str) -> HashSet<&'a str> {
    let by_id: HashMap<&str, &FlowNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut seen = HashSet::new();
    let mut pending: Vec<&str> = by_id
        .get(id)
        .map(|n| n.depends_on.iter().map(String::as_str).collect())
        .unwrap_or_default();
    while let Some(next) = pending.pop() {
        if next == id || !by_id.contains_key(next) || !seen.insert(next) {
            continue;
        }
        if let Some(node) = by_id.get(next) {
            pending.extend(node.depends_on.iter().map(String::as_str));
        }
    }
    seen
}

/// Ancestors of `id` within a `FlowForm`.
pub(super) fn form_ancestors(form: &FlowForm, id: &str) -> HashSet<String> {
    let nodes = form.flow_nodes();
    ancestors_of(&nodes, id)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Every ancestor-targeting branch across all `Condition` steps in `form`.
pub(super) fn condition_rework_loops(form: &FlowForm) -> Vec<ConditionReworkLoop> {
    let nodes = form.flow_nodes();
    let mut out = Vec::new();
    for node in &nodes {
        if node.kind != NodeKind::Condition {
            continue;
        }
        let ancestors = ancestors_of(&nodes, &node.id);
        for branch in &node.config.condition.branches {
            if !branch.target.is_empty() && ancestors.contains(branch.target.as_str()) {
                out.push(ConditionReworkLoop {
                    from: node.id.clone(),
                    to: branch.target.clone(),
                    label: branch.label.clone(),
                    max_loops: branch.max_loops.unwrap_or(1).max(1),
                    below: super::form::leaves_below(node, &branch.target),
                });
            }
        }
    }
    out
}

fn profile_of<'a>(node: &FlowNode, agents: &'a [AgentProfile]) -> Option<&'a AgentProfile> {
    let pid = node.profile_id.as_deref()?;
    agents.iter().find(|a| a.id == pid)
}

fn is_planner(profile: Option<&AgentProfile>) -> bool {
    profile.is_some_and(|p| {
        p.output_schema.trim() == report::PLAN || p.role.eq_ignore_ascii_case("planner")
    })
}

fn is_reviewer(profile: Option<&AgentProfile>) -> bool {
    profile.is_some_and(|p| {
        p.output_schema.trim() == report::REVIEW || p.role.eq_ignore_ascii_case("reviewer")
    })
}

fn is_decision_agent(profile: Option<&AgentProfile>) -> bool {
    profile.is_some_and(|p| {
        p.output_schema.trim() == report::DECISION || p.role.eq_ignore_ascii_case("orchestrator")
    })
}

fn is_writer(profile: Option<&AgentProfile>) -> bool {
    profile.is_some_and(|p| p.permissions.filesystem.write)
}

fn agent_display_name(node: &FlowNode, agents: &[AgentProfile], loc: Locale) -> String {
    match node
        .profile_id
        .as_deref()
        .and_then(|pid| agents.iter().find(|a| a.id == pid))
    {
        Some(a) if a.enabled => a.name.clone(),
        Some(a) => loc.format("workflows.profile_disabled", &[("name", &a.name)]),
        None if node.profile_id.is_some() => loc.text("workflows.agent_missing").to_owned(),
        None => loc.text("workflows.profile_choose").to_owned(),
    }
}

fn upstream_input_line(
    dep: &FlowNode,
    receiver: &FlowNode,
    agents: &[AgentProfile],
    loc: Locale,
) -> String {
    match dep.kind {
        NodeKind::Agent => {
            let prof = profile_of(dep, agents);
            let key = if is_planner(prof) {
                "workflows.handoff.from_planner"
            } else if is_reviewer(prof) {
                "workflows.handoff.from_reviewer"
            } else if is_decision_agent(prof) {
                "workflows.handoff.from_decision_agent"
            } else if is_writer(prof) {
                "workflows.handoff.from_writer"
            } else {
                "workflows.handoff.from_agent"
            };
            loc.format(key, &[("from", &dep.id)])
        }
        NodeKind::DynamicFanout => {
            let key = if receiver.kind == NodeKind::Agent
                && receiver.spawn.policy == SpawnPolicy::PerPlanItem
            {
                "workflows.handoff.from_split_per_item"
            } else {
                "workflows.handoff.from_split"
            };
            loc.format(key, &[("from", &dep.id)])
        }
        NodeKind::Integration => {
            loc.format("workflows.handoff.from_integration", &[("from", &dep.id)])
        }
        NodeKind::TestPipeline => loc.format("workflows.handoff.from_tests", &[("from", &dep.id)]),
        NodeKind::HumanApproval => {
            loc.format("workflows.handoff.from_approval", &[("from", &dep.id)])
        }
        NodeKind::Condition => {
            let matched: Vec<&str> = dep
                .config
                .condition
                .branches
                .iter()
                .filter(|b| b.target == receiver.id)
                .map(|b| b.label.as_str())
                .filter(|l| !l.trim().is_empty())
                .collect();
            if matched.is_empty() {
                loc.format("workflows.handoff.from_condition", &[("from", &dep.id)])
            } else {
                let joined = matched.join(" / ");
                loc.format(
                    "workflows.handoff.from_condition_branch",
                    &[("from", &dep.id), ("branch", &joined)],
                )
            }
        }
        NodeKind::OrchestratorDecision => {
            loc.format("workflows.handoff.from_decision", &[("from", &dep.id)])
        }
        NodeKind::Loop if dep.config.loop_cfg.target_node == receiver.id => {
            loc.format("workflows.handoff.loop_item", &[("from", &dep.id)])
        }
        NodeKind::Loop
        | NodeKind::File
        | NodeKind::Transform
        | NodeKind::Command
        | NodeKind::HttpRequest
        | NodeKind::GitHub
        | NodeKind::DiscordWebhook => {
            let names: Vec<String> = expr::output_ports(dep, agents)
                .iter()
                .map(|(port, _)| port_name(dep, port, agents, loc))
                .collect();
            loc.format(
                "workflows.handoff.from_data",
                &[("from", &dep.id), ("data", &names.join(", "))],
            )
        }
        NodeKind::Join => loc.format("workflows.handoff.from_join", &[("from", &dep.id)]),
        NodeKind::TaskPicker => {
            loc.format("workflows.handoff.from_task_picker", &[("from", &dep.id)])
        }
        NodeKind::SourceControl => {
            let feeds_ci_condition = receiver.kind == NodeKind::Condition
                && receiver.config.condition.mode == ConditionMode::Rule
                && receiver.config.condition.rule == ConditionRule::ChecksPassed
                && (dep.config.sc_action == SourceControlAction::WaitCiAndMerge
                    || dep.config.waits_ci());
            let key = if feeds_ci_condition {
                "workflows.handoff.from_git_ci"
            } else {
                match dep.config.sc_action {
                    SourceControlAction::PublishPr => "workflows.handoff.from_git_publish_pr",
                    SourceControlAction::WaitCiAndMerge => "workflows.handoff.from_git_ci_merge",
                    SourceControlAction::Full => "workflows.handoff.from_git",
                    SourceControlAction::Commit => "workflows.handoff.from_git_commit",
                    SourceControlAction::Push => "workflows.handoff.from_git_push",
                    SourceControlAction::WaitCi => "workflows.handoff.from_git_ci",
                }
            };
            loc.format(key, &[("from", &dep.id)])
        }
    }
}

/// Derives plain-language communication info for `node` inside `form`.
pub(super) fn describe_step(
    form: &FlowForm,
    node: &FlowNode,
    agents: &[AgentProfile],
    loc: Locale,
) -> StepHandoff {
    let nodes = form.flow_nodes();
    let by_id: HashMap<&str, &FlowNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut receives = Vec::new();

    let runs_agent = node.kind == NodeKind::Agent
        || (node.kind == NodeKind::Condition
            && node.config.condition.mode == ConditionMode::AgentDecision
            && node.profile_id.is_some());
    if runs_agent {
        receives.push(loc.text("workflows.handoff.receives_task").to_owned());
    } else if node.depends_on.is_empty() {
        receives.push(loc.text("workflows.handoff.receives_nothing").to_owned());
    }
    if let Some(owner) = loops::owner(&nodes, &node.id)
        && !node.depends_on.contains(&owner.id)
    {
        receives.push(loc.format("workflows.handoff.loop_item", &[("from", &owner.id)]));
    }
    for dep_id in &node.depends_on {
        if let Some(dep) = by_id.get(dep_id.as_str()) {
            receives.push(upstream_input_line(dep, node, agents, loc));
        }
    }
    if node.kind == NodeKind::Agent && !node.config.prompt_template.trim().is_empty() {
        receives.push(
            loc.text("workflows.handoff.receives_step_instructions")
                .to_owned(),
        );
    }

    // Incoming rework feedback from flow-level rework edges.
    for edge in &form.edges {
        if edge.to == node.id {
            receives.push(loc.format(
                "workflows.handoff.rework_in",
                &[("from", &edge.from), ("max", &edge.max_loops.to_string())],
            ));
        }
    }

    // Incoming rework feedback from Condition ancestor branches.
    for rw in condition_rework_loops(form) {
        if rw.to == node.id {
            receives.push(loc.format(
                "workflows.handoff.condition_rework_in",
                &[
                    ("from", &rw.from),
                    ("branch", &rw.label),
                    ("max", &rw.max_loops.to_string()),
                ],
            ));
        }
    }

    // Isolated Git worktree note for steps that run an agent process.
    if runs_agent {
        let prof = profile_of(node, agents);
        let key = if node.kind == NodeKind::Agent && is_writer(prof) {
            "workflows.handoff.worktree_rw"
        } else {
            "workflows.handoff.worktree_ro"
        };
        receives.push(loc.text(key).to_owned());
    }

    let produces = match node.kind {
        NodeKind::Agent => {
            let prof = profile_of(node, agents);
            if is_planner(prof) {
                loc.text("workflows.handoff.produces_plan").to_owned()
            } else if is_reviewer(prof) {
                loc.text("workflows.handoff.produces_review").to_owned()
            } else if is_decision_agent(prof) {
                loc.text("workflows.handoff.produces_decision").to_owned()
            } else if is_writer(prof) {
                loc.text("workflows.handoff.produces_changes").to_owned()
            } else {
                loc.text("workflows.handoff.produces_report").to_owned()
            }
        }
        NodeKind::DynamicFanout => loc.text("workflows.handoff.produces_split").to_owned(),
        NodeKind::Integration => loc
            .text("workflows.handoff.produces_integration")
            .to_owned(),
        NodeKind::Condition if node.config.condition.branches.len() == 2 => {
            let branches = &node.config.condition.branches;
            loc.format(
                "workflows.handoff.produces_if",
                &[("yes", &branches[0].label), ("else", &branches[1].label)],
            )
        }
        NodeKind::Condition => loc.format(
            "workflows.handoff.produces_condition",
            &[("count", &node.config.condition.branches.len().to_string())],
        ),
        NodeKind::SourceControl => {
            let key = match node.config.sc_action {
                SourceControlAction::Commit => "workflows.handoff.produces_git_commit",
                SourceControlAction::Push => "workflows.handoff.produces_git_push",
                SourceControlAction::WaitCi => "workflows.handoff.produces_git_ci",
                SourceControlAction::PublishPr => "workflows.handoff.produces_git_publish_pr",
                SourceControlAction::WaitCiAndMerge => {
                    if node.config.wait_for_ci {
                        "workflows.handoff.produces_git_ci_merge"
                    } else {
                        "workflows.handoff.produces_git_merge"
                    }
                }
                SourceControlAction::Full => {
                    if node.config.merge_pr && node.config.wait_for_ci {
                        "workflows.handoff.produces_git_full_ci"
                    } else {
                        "workflows.handoff.produces_git"
                    }
                }
            };
            loc.text(key).to_owned()
        }
        NodeKind::TestPipeline => loc.text("workflows.handoff.produces_tests").to_owned(),
        NodeKind::Join => loc.text("workflows.handoff.produces_join").to_owned(),
        NodeKind::TaskPicker => loc
            .text("workflows.handoff.produces_task_picker")
            .to_owned(),
        NodeKind::HumanApproval => loc.text("workflows.handoff.produces_approval").to_owned(),
        NodeKind::OrchestratorDecision => {
            loc.text("workflows.handoff.produces_decision").to_owned()
        }
        NodeKind::Loop => loc.text("workflows.handoff.produces_loop").to_owned(),
        NodeKind::File => {
            let key = format!("workflows.file_op.{}", node.config.file.op.key());
            let op = loc.text(&key);
            format!("{op} {}", node.config.file.path).trim().to_owned()
        }
        NodeKind::Transform => {
            let op = node.config.transform.op.key();
            loc.text(&format!("workflows.transform_op.{op}")).to_owned()
        }
        NodeKind::Command => {
            let prog = node.config.command.program.trim();
            if prog.is_empty() {
                loc.text("workflows.kind.command").to_owned()
            } else {
                prog.to_owned()
            }
        }
        NodeKind::HttpRequest => format!(
            "{} {}",
            node.config.http.method.as_str(),
            node.config.http.path
        )
        .trim()
        .to_owned(),
        NodeKind::GitHub => {
            let op = node.config.github.op.key();
            loc.text(&format!("workflows.github_op.{op}")).to_owned()
        }
        NodeKind::DiscordWebhook => loc.text("workflows.kind.discord_webhook").to_owned(),
    };

    let card_hint = match node.kind {
        NodeKind::Agent => agent_display_name(node, agents, loc),
        NodeKind::Condition => {
            let cond = &node.config.condition;
            match cond.mode {
                ConditionMode::Rule => match cond.rule {
                    ConditionRule::ReviewApproved => {
                        loc.text("workflows.cond.rule.review_approved").to_owned()
                    }
                    ConditionRule::ChecksPassed => {
                        loc.text("workflows.cond.rule.checks_passed").to_owned()
                    }
                    ConditionRule::DecisionChoice => produces.clone(),
                    ConditionRule::Expression => cond.expression.clone(),
                },
                ConditionMode::AgentDecision => {
                    if node.profile_id.is_some() {
                        format!(
                            "{} \u{b7} {}",
                            agent_display_name(node, agents, loc),
                            produces
                        )
                    } else {
                        produces.clone()
                    }
                }
            }
        }
        NodeKind::Loop => {
            let list = node.config.loop_cfg.items_expr.trim();
            available(form, agents, &node.id, Takes::List, loc)
                .into_iter()
                .find(|d| d.path == list)
                .map_or(list.to_owned(), |d| d.label)
        }
        _ => produces.clone(),
    };
    let data = expr::output_ports(node, agents)
        .iter()
        .map(|(port, value_type)| {
            let key = format!("workflows.value_type.{}", value_type.key());
            let kind = loc.text(&key);
            format!("{} ({kind})", port_name(node, port, agents, loc))
        })
        .collect();

    StepHandoff {
        receives,
        produces,
        data,
        card_hint,
    }
}

/// Semantic pill badge for a forward edge `(from_id -> to_id)` or condition rework arc.
pub(super) fn edge_label(
    form: &FlowForm,
    from_id: &str,
    to_id: &str,
    agents: &[AgentProfile],
    loc: Locale,
) -> Option<EdgeBadge> {
    let nodes = form.flow_nodes();
    let from = nodes.iter().find(|n| n.id == from_id)?;
    let to = nodes.iter().find(|n| n.id == to_id)?;

    if from.kind == NodeKind::Condition {
        let matched: Vec<_> = from
            .config
            .condition
            .branches
            .iter()
            .filter(|b| b.target == to_id)
            .collect();
        if !matched.is_empty() {
            let ancestors = ancestors_of(&nodes, from_id);
            let is_rework = ancestors.contains(to_id);
            let first = matched[0];
            let label = matched
                .iter()
                .map(|b| {
                    if b.label.trim().is_empty() {
                        b.when.as_str()
                    } else {
                        b.label.as_str()
                    }
                })
                .collect::<Vec<_>>()
                .join(" / ");
            if is_rework {
                let max = first.max_loops.unwrap_or(1).max(1);
                return Some(EdgeBadge {
                    text: format!("\u{21ba} {label} \u{d7}{max}"),
                    tone: Tone::Warning,
                });
            }
            let tone = match first.when.as_str() {
                "approved" | "passed" | "true" => Tone::Success,
                "changes_requested" | "failed" => Tone::Warning,
                _ => Tone::Info,
            };
            let text = if tone == Tone::Success && !label.starts_with('\u{2713}') {
                format!("\u{2713} {label}")
            } else {
                label
            };
            return Some(EdgeBadge { text, tone });
        }
        return None;
    }

    if from.kind == NodeKind::Loop {
        let below = super::form::leaves_below(from, to_id);
        let (key, tone) = if below {
            ("workflows.port.after", Tone::Neutral)
        } else {
            ("workflows.port.each", Tone::Info)
        };
        return Some(EdgeBadge {
            text: loc.text(key).to_owned(),
            tone,
        });
    }

    if from.kind == NodeKind::Agent
        && is_planner(profile_of(from, agents))
        && matches!(to.kind, NodeKind::DynamicFanout | NodeKind::HumanApproval)
    {
        return Some(EdgeBadge {
            text: loc.text("workflows.handoff.edge_plan").to_owned(),
            tone: Tone::Neutral,
        });
    }

    if from.kind == NodeKind::DynamicFanout
        && to.kind == NodeKind::Agent
        && to.spawn.policy == SpawnPolicy::PerPlanItem
    {
        return Some(EdgeBadge {
            text: loc.text("workflows.handoff.edge_per_item").to_owned(),
            tone: Tone::Info,
        });
    }

    if from.kind == NodeKind::Integration {
        return Some(EdgeBadge {
            text: loc.text("workflows.handoff.edge_branch").to_owned(),
            tone: Tone::Neutral,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defaults;
    use crate::model::{AgentLimits, AgentPermissions, Instructions, ModelPolicy};
    use core::prelude::v1::test;

    fn agent(id: &str, name: &str, role: &str, schema: &str, write: bool) -> AgentProfile {
        let mut perms = AgentPermissions::read_only();
        perms.filesystem.write = write;
        AgentProfile {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            role: role.into(),
            model_policy: ModelPolicy {
                provider: "claude_code".into(),
                model: "sonnet".into(),
                effort: crate::model::ReasoningEffort::Default,
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: role.into(),
                custom: None,
            },
            permissions: perms,
            limits: AgentLimits::default(),
            output_schema: schema.into(),
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            instruction_ids: vec![],
            excluded_instruction_ids: vec![],
            enabled: true,
            version: 1,
            updated_at: String::new(),
            versions: vec![],
        }
    }

    fn default_agents() -> Vec<AgentProfile> {
        vec![
            agent("p1", "Planner", "planner", report::PLAN, false),
            agent("b1", "Builder", "worker", report::WORKER, true),
            agent("r1", "Reviewer", "reviewer", report::REVIEW, false),
        ]
    }

    #[test]
    fn describes_plan_build_review_handoffs_and_edge_badges() {
        let agents = default_agents();
        let input = defaults::template_plan_build_review(&agents);
        let form = FlowForm::from_input(&input);
        let loc = Locale::English;

        let by_id = |id: &str| {
            form.nodes
                .iter()
                .find(|n| n.node.id == id)
                .unwrap()
                .node
                .clone()
        };

        // Planner
        let plan_h = describe_step(&form, &by_id("plan"), &agents, loc);
        assert_eq!(plan_h.produces, "Plan (list of items)");
        assert!(plan_h.receives.iter().any(|r| r.contains("The task")));
        assert!(
            plan_h
                .receives
                .iter()
                .any(|r| r.contains("changes nothing"))
        );

        // Split plan
        let split_h = describe_step(&form, &by_id("split_plan"), &agents, loc);
        assert_eq!(split_h.produces, "Splits plan into parallel items");
        assert!(split_h.receives.iter().any(|r| r.contains("approve_plan")));

        // Builder (per plan item + incoming Condition rework loop)
        let build_h = describe_step(&form, &by_id("build"), &agents, loc);
        assert_eq!(build_h.produces, "Code changes + report");
        assert!(build_h.receives.iter().any(|r| r.contains("one plan item")));
        assert!(
            build_h
                .receives
                .iter()
                .any(|r| r.contains("review_check") && r.contains("Needs fixes"))
        );
        assert!(build_h.receives.iter().any(|r| r.contains("own copy")));

        // Integration
        let int_h = describe_step(&form, &by_id("integrate"), &agents, loc);
        assert_eq!(int_h.produces, "Merged run branch");
        assert!(
            int_h
                .receives
                .iter()
                .any(|r| r.contains("build") && r.contains("committed work"))
        );

        // Reviewer
        let rev_h = describe_step(&form, &by_id("review"), &agents, loc);
        assert_eq!(rev_h.produces, "Verdict (Approve / Request changes)");
        assert!(
            rev_h
                .receives
                .iter()
                .any(|r| r.contains("merged run branch"))
        );

        // Condition (IF)
        let cond_h = describe_step(&form, &by_id("review_check"), &agents, loc);
        assert_eq!(cond_h.produces, "Goes on through Approved or Needs fixes");
        assert!(
            cond_h
                .receives
                .iter()
                .any(|r| r.contains("review") && r.contains("verdict"))
        );

        // Edge badges
        assert_eq!(
            edge_label(&form, "plan", "approve_plan", &agents, loc),
            Some(EdgeBadge {
                text: "Plan".into(),
                tone: Tone::Neutral,
            })
        );
        assert_eq!(
            edge_label(&form, "split_plan", "build", &agents, loc),
            Some(EdgeBadge {
                text: "1 per item".into(),
                tone: Tone::Info,
            })
        );
        assert_eq!(
            edge_label(&form, "integrate", "review", &agents, loc),
            Some(EdgeBadge {
                text: "Branch".into(),
                tone: Tone::Neutral,
            })
        );
        assert_eq!(
            edge_label(&form, "review_check", "build", &agents, loc),
            Some(EdgeBadge {
                text: "\u{21ba} Needs fixes \u{d7}2".into(),
                tone: Tone::Warning,
            })
        );
    }

    #[test]
    fn describes_conditional_routing_branches_and_badges() {
        let agents = default_agents();
        let input = defaults::template_conditional_routing(&agents);
        let form = FlowForm::from_input(&input);
        let loc = Locale::English;

        let mut agent_a = form
            .nodes
            .iter()
            .find(|n| n.node.id == "agent_a")
            .unwrap()
            .node
            .clone();
        let h_a = describe_step(&form, &agent_a, &agents, loc);
        assert!(h_a.receives.iter().any(|r| r.contains("The task")));
        assert!(
            h_a.receives
                .iter()
                .any(|r| r.contains("route") && r.contains("Path A"))
        );
        agent_a.config.prompt_template = "Implement the backend route.".into();
        let h_a_instr = describe_step(&form, &agent_a, &agents, loc);
        assert!(
            h_a_instr
                .receives
                .iter()
                .any(|r| r.contains("Step development instructions"))
        );

        assert_eq!(
            edge_label(&form, "route", "agent_a", &agents, loc),
            Some(EdgeBadge {
                text: "Path A".into(),
                tone: Tone::Info,
            })
        );
        assert_eq!(
            edge_label(&form, "route", "agent_b", &agents, loc),
            Some(EdgeBadge {
                text: "Path B".into(),
                tone: Tone::Info,
            })
        );
    }

    #[test]
    fn unconfigured_command_and_http_produce_clean_labels() {
        let loc = Locale::English;
        let mut cmd = FlowNode::new("cmd", NodeKind::Command);
        let mut http = FlowNode::new("req", NodeKind::HttpRequest);
        http.config.http.path = String::new();
        let form = FlowForm::from_input(&crate::model::FlowInput {
            name: "f".into(),
            description: String::new(),
            nodes: vec![cmd.clone(), http.clone()],
            rework_edges: vec![],
            settings: crate::model::FlowSettings::default(),
        });
        assert_eq!(describe_step(&form, &cmd, &[], loc).produces, "Command");
        cmd.config.command.program = "  cargo test  ".into();
        assert_eq!(describe_step(&form, &cmd, &[], loc).produces, "cargo test");
        assert_eq!(
            describe_step(&form, &http, &[], loc).produces,
            http.config.http.method.as_str()
        );
    }
}
