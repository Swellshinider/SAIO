//! Condition (`IF`) node wiring, evaluation, and prompt branch helpers.

use super::*;

pub const WHEN_APPROVED: &str = "approved";
pub const WHEN_CHANGES_REQUESTED: &str = "changes_requested";
pub const WHEN_PASSED: &str = "passed";
pub const WHEN_FAILED: &str = "failed";

/// The nearest upstream agent whose profile emits `ReviewReport.v1`.
pub fn review_source<'a>(
    nodes: &'a [FlowNode],
    profiles: &[AgentProfile],
    from: &str,
) -> Option<&'a FlowNode> {
    nearest(nodes, from, |n| emits(profiles, n, report::REVIEW))
}

/// Whether a `SourceControl` node evaluates CI checks that a `ChecksPassed` condition can read.
pub fn is_ci_checks_node(node: &FlowNode) -> bool {
    node.kind == NodeKind::SourceControl
        && (node.config.sc_action == SourceControlAction::WaitCiAndMerge || node.config.waits_ci())
}

/// The nearest upstream `TestPipeline` or CI-checking `SourceControl` node.
pub fn checks_source<'a>(nodes: &'a [FlowNode], from: &str) -> Option<&'a FlowNode> {
    nearest(nodes, from, |n| {
        n.kind == NodeKind::TestPipeline || is_ci_checks_node(n)
    })
}

/// The upstream source node a `Condition` node reads, if it reads one.
/// A `Condition` in `AgentDecision` mode with its own `profile_id` has no required upstream source.
pub fn condition_source<'a>(
    nodes: &'a [FlowNode],
    profiles: &[AgentProfile],
    node: &FlowNode,
) -> Option<&'a FlowNode> {
    if node.kind != NodeKind::Condition {
        return None;
    }
    let cond = &node.config.condition;
    match (cond.mode, cond.rule) {
        (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
            review_source(nodes, profiles, &node.id)
        }
        (ConditionMode::Rule, ConditionRule::ChecksPassed) => checks_source(nodes, &node.id),
        (ConditionMode::Rule, ConditionRule::DecisionChoice) => {
            decision_source(nodes, profiles, &node.id)
        }
        (ConditionMode::Rule, ConditionRule::Expression) => None,
        (ConditionMode::AgentDecision, _) if node.profile_id.is_none() => {
            decision_source(nodes, profiles, &node.id)
        }
        (ConditionMode::AgentDecision, _) => None,
    }
}

/// Whether `node` is a `Condition` that reads an upstream `DecisionReport.v1` agent.
pub(super) fn reads_upstream_decision(node: &FlowNode) -> bool {
    node.kind == NodeKind::Condition
        && match node.config.condition.mode {
            ConditionMode::Rule => node.config.condition.rule == ConditionRule::DecisionChoice,
            ConditionMode::AgentDecision => node.profile_id.is_none(),
        }
}

/// The `when` keys offered by `node` when it is a `Condition`.
pub(super) fn condition_when_options(node: &FlowNode) -> Vec<String> {
    node.config
        .condition
        .branches
        .iter()
        .map(|b| b.when.clone())
        .collect()
}

/// Validates a `Condition` node's wiring for `dynamic::check`.
pub(super) fn check_condition(
    nodes: &[FlowNode],
    profiles: &[AgentProfile],
    node: &FlowNode,
) -> Result<(), Refusal> {
    let refuse = |rule| {
        Err(Refusal {
            node: node.id.clone(),
            rule,
        })
    };
    let cond = &node.config.condition;

    // Verify source requirements first.
    match (cond.mode, cond.rule) {
        (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
            if review_source(nodes, profiles, &node.id).is_none() {
                return refuse("condition_source");
            }
        }
        (ConditionMode::Rule, ConditionRule::ChecksPassed) => {
            if checks_source(nodes, &node.id).is_none() {
                return refuse("condition_source");
            }
        }
        (ConditionMode::Rule, ConditionRule::DecisionChoice) => {
            if decision_source(nodes, profiles, &node.id).is_none() {
                return refuse("condition_source");
            }
        }
        (ConditionMode::Rule, ConditionRule::Expression) => {
            if crate::run::expr::validate_expr(&cond.expression).is_err() {
                return refuse("condition_expression");
            }
        }
        (ConditionMode::AgentDecision, _) if node.profile_id.is_none() => {
            if decision_source(nodes, profiles, &node.id).is_none() {
                return refuse("condition_source");
            }
        }
        (ConditionMode::AgentDecision, _) => {}
    }

    // Verify branch wiring: at least 2 branches, valid distinct `when` values,
    // and every non-empty forward target directly depends on this Condition node.
    if cond.branches.len() < 2 || cond.branches.len() > MAX_OPTIONS {
        return refuse("decision_options");
    }
    let options = condition_when_options(node);
    if !options_fit(&options) {
        return refuse("decision_options");
    }
    let ancestors: Vec<String> = super::super::engine::upstream(nodes, &node.id)
        .into_iter()
        .filter(|n| n.id != node.id)
        .map(|n| n.id.clone())
        .collect();
    for branch in &cond.branches {
        let valid_when = match (cond.mode, cond.rule) {
            (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
                branch.when == WHEN_APPROVED || branch.when == WHEN_CHANGES_REQUESTED
            }
            (ConditionMode::Rule, ConditionRule::ChecksPassed) => {
                branch.when == WHEN_PASSED || branch.when == WHEN_FAILED
            }
            _ => true,
        };
        if !valid_when {
            return refuse("decision_options");
        }
        if !branch.target.is_empty() {
            if branch.target == node.id {
                return refuse("decision_options");
            }
            let Some(target_node) = nodes.iter().find(|n| n.id == branch.target) else {
                return refuse("decision_options");
            };
            if !ancestors.contains(&branch.target) && !target_node.depends_on.contains(&node.id) {
                return refuse("decision_options");
            }
        }
    }

    // Two decision readers sharing the same upstream `DecisionReport.v1` agent must offer
    // the same option set, because that agent produces one `choice`.
    if reads_upstream_decision(node)
        && let Some(source) = decision_source(nodes, profiles, &node.id)
    {
        let shared = nodes.iter().any(|other| {
            if other.id == node.id {
                return false;
            }
            if other.kind == NodeKind::OrchestratorDecision
                && decision_source(nodes, profiles, &other.id).is_some_and(|s| s.id == source.id)
            {
                return !same_options(&other.config.options, &options);
            }
            if reads_upstream_decision(other)
                && decision_source(nodes, profiles, &other.id).is_some_and(|s| s.id == source.id)
            {
                let other_options = condition_when_options(other);
                return !same_options(&other_options, &options);
            }
            false
        });
        if shared {
            return refuse("decision_shared");
        }
    }

    Ok(())
}

/// Evaluates a `Condition` node that does NOT run its own agent (all `Rule` modes, and
/// `AgentDecision` mode when `profile_id` is `None`). Returns the matched `when` key.
pub fn evaluate_condition(run: &Run, node: &FlowNode) -> Result<String, &'static str> {
    let graph = super::race::graph(run);
    let cond = &node.config.condition;
    let choice = match (cond.mode, cond.rule) {
        (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
            let source = review_source(&graph, &run.profiles, &node.id).ok_or("invalid_report")?;
            let state = run.node(&source.id).ok_or("invalid_report")?;
            let verdict = state.verdict.or_else(|| {
                state.reports.first().and_then(|text| {
                    report::validate(report::REVIEW, text)
                        .ok()
                        .and_then(|r| r.verdict())
                })
            });
            match verdict {
                Some(Verdict::Approved) => WHEN_APPROVED.to_owned(),
                Some(Verdict::ChangesRequested) => WHEN_CHANGES_REQUESTED.to_owned(),
                None => return Err("invalid_report"),
            }
        }
        (ConditionMode::Rule, ConditionRule::ChecksPassed) => {
            let source = checks_source(&graph, &node.id).ok_or("invalid_report")?;
            if source.kind == NodeKind::SourceControl {
                let state = run.node(&source.id).ok_or("invalid_report")?;
                match state.ci_passed {
                    Some(true) => WHEN_PASSED.to_owned(),
                    Some(false) => WHEN_FAILED.to_owned(),
                    None => return Err("invalid_report"),
                }
            } else {
                let text = report_of(run, Some(source)).ok_or("invalid_report")?;
                let parsed: report::TestReport =
                    serde_json::from_str(text).map_err(|_| "invalid_report")?;
                if parsed.version != report::TEST {
                    return Err("invalid_report");
                }
                if parsed.passed {
                    WHEN_PASSED.to_owned()
                } else {
                    WHEN_FAILED.to_owned()
                }
            }
        }
        (ConditionMode::Rule, ConditionRule::Expression) => {
            let ctx = crate::run::expr::ExprContext::from_run(run, &node.id);
            let (matched, _) = crate::run::expr::eval_bool(&cond.expression, &ctx)?;
            if matched {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        (ConditionMode::Rule, ConditionRule::DecisionChoice)
        | (ConditionMode::AgentDecision, _) => {
            let source = decision_source(&graph, &run.profiles, &node.id);
            let text = report_of(run, source).ok_or("invalid_report")?;
            let Report::Decision(made) = report::validate(report::DECISION, text)? else {
                return Err("invalid_report");
            };
            made.choice
        }
    };
    if !cond.branches.iter().any(|b| b.when == choice) {
        return Err("invalid_decision");
    }
    Ok(choice)
}

/// Reads the `DecisionReport.v1` produced by a `Condition` node's own router agent.
pub fn condition_agent_choice(run: &Run, node: &FlowNode) -> Result<String, &'static str> {
    let text = run
        .node(&node.id)
        .and_then(|s| s.reports.first())
        .map(String::as_str)
        .ok_or("invalid_report")?;
    let Report::Decision(made) = report::validate(report::DECISION, text)? else {
        return Err("invalid_report");
    };
    if !node
        .config
        .condition
        .branches
        .iter()
        .any(|b| b.when == made.choice)
    {
        return Err("invalid_decision");
    }
    Ok(made.choice)
}

/// Labeled `(when, label)` branch options to show in the prompt of either:
/// - a `Condition` node running its own router agent (`profile_id.is_some()`), or
/// - an upstream `DecisionReport.v1` agent read by one or more `Condition` nodes.
pub fn condition_branches_for(run: &Run, node: &FlowNode) -> Vec<(String, String)> {
    let graph = super::race::graph(run);
    let mut branches: Vec<(String, String)> = Vec::new();
    let push_unique = |out: &mut Vec<(String, String)>, cond: &FlowNode| {
        for b in &cond.config.condition.branches {
            if !out.iter().any(|(when, _)| when == &b.when) {
                out.push((b.when.clone(), b.label.clone()));
            }
        }
    };
    if node.kind == NodeKind::Condition {
        push_unique(&mut branches, node);
        return branches;
    }
    for cond in graph.iter().filter(|n| reads_upstream_decision(n)) {
        if decision_source(&graph, &run.profiles, &cond.id).is_some_and(|s| s.id == node.id) {
            push_unique(&mut branches, cond);
        }
    }
    branches
}

/// How a direct `Condition` parent `cond` treats its dependent `target_id`.
/// Returns `None` if `cond` activates `target_id` (or hasn't finished), or `Some(reason)`
/// (`SOURCE_SKIPPED` or `NOT_CHOSEN`) if `cond` left `target_id` out.
pub(super) fn condition_edge_skip(
    run: &Run,
    cond: &FlowNode,
    target_id: &str,
) -> Option<&'static str> {
    let cond_state = run.node(&cond.id)?;
    if cond_state.status == NodeStatus::Skipped {
        let auto = matches!(
            cond_state.skip_reason.as_deref(),
            Some(NOT_CHOSEN | SOURCE_SKIPPED | OTHER_FIRST | loops::EMPTY_LIST)
        );
        return Some(if auto { SOURCE_SKIPPED } else { NOT_CHOSEN });
    }
    if cond_state.status != NodeStatus::Succeeded {
        return None;
    }
    let chosen_target = cond_state
        .decision
        .as_ref()
        .and_then(|d| {
            cond.config
                .condition
                .branches
                .iter()
                .find(|b| b.when == d.choice)
        })
        .map(|b| b.target.as_str());
    if chosen_target == Some(target_id) {
        None
    } else {
        Some(NOT_CHOSEN)
    }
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
                effort: crate::model::ReasoningEffort::Default,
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
            profile("reviewer", report::REVIEW),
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

    fn branch(label: &str, when: &str, target: &str, max_loops: Option<u32>) -> ConditionBranch {
        ConditionBranch {
            label: label.into(),
            when: when.into(),
            target: target.into(),
            max_loops,
        }
    }

    fn cond_node(
        id: &str,
        mode: ConditionMode,
        rule: ConditionRule,
        profile_id: Option<&str>,
        deps: &[&str],
        branches: Vec<ConditionBranch>,
    ) -> FlowNode {
        let mut n = node(id, NodeKind::Condition, profile_id, deps);
        n.config.condition = ConditionConfig {
            mode,
            rule,
            criteria: String::new(),
            expression: String::new(),
            branches,
        };
        n
    }

    fn run_of(nodes: Vec<FlowNode>) -> Run {
        let states = nodes.iter().map(|n| NodeState::new(&n.id)).collect();
        Run {
            id: "run-1".into(),
            task: Some(Task {
                id: "task-1".into(),
                title: "Do it".into(),
                description: String::new(),
                acceptance_criteria: vec![],
                priority: Priority::Medium,
                status: TaskStatus::Open,
                labels: vec![],
                created_at: String::new(),
                updated_at: String::new(),
            }),
            run_inputs: Default::default(),
            trigger: RunTriggerMeta::default(),
            workspace_mode: WorkspaceMode::default(),
            file_changes: Vec::new(),
            flow: WorkflowDefinition {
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
            },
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

    #[test]
    fn condition_wiring_checks_sources_policy_and_branches() {
        let ps = profiles();
        let review_branches = || {
            vec![
                branch("Approved", "approved", "", None),
                branch("Fixes", "changes_requested", "", None),
            ]
        };
        let check_branches = || {
            vec![
                branch("Passed", "passed", "", None),
                branch("Failed", "failed", "", None),
            ]
        };

        // Non-fixed policy on Condition -> policy_not_agent.
        let mut non_fixed = cond_node(
            "c",
            ConditionMode::AgentDecision,
            ConditionRule::DecisionChoice,
            Some("boss"),
            &[],
            vec![branch("A", "a", "", None), branch("B", "b", "", None)],
        );
        non_fixed.spawn.policy = SpawnPolicy::Conditional;
        assert_eq!(
            check(&[non_fixed], &ps).unwrap_err().rule,
            "policy_not_agent"
        );

        // ReviewApproved without upstream ReviewReport agent -> condition_source.
        let review_cond = cond_node(
            "c",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["w"],
            review_branches(),
        );
        assert_eq!(
            check(
                &[
                    node("w", NodeKind::Agent, Some("worker"), &[]),
                    review_cond.clone()
                ],
                &ps
            )
            .unwrap_err()
            .rule,
            "condition_source"
        );
        let review_ok = vec![
            node("r", NodeKind::Agent, Some("reviewer"), &[]),
            cond_node(
                "c",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["r"],
                review_branches(),
            ),
        ];
        assert_eq!(check(&review_ok, &ps), Ok(()));

        // ChecksPassed without upstream TestPipeline -> condition_source.
        assert_eq!(
            check(
                &[
                    node("w", NodeKind::Agent, Some("worker"), &[]),
                    cond_node(
                        "c",
                        ConditionMode::Rule,
                        ConditionRule::ChecksPassed,
                        None,
                        &["w"],
                        check_branches(),
                    ),
                ],
                &ps
            )
            .unwrap_err()
            .rule,
            "condition_source"
        );
        assert_eq!(
            check(
                &[
                    node("t", NodeKind::TestPipeline, None, &[]),
                    cond_node(
                        "c",
                        ConditionMode::Rule,
                        ConditionRule::ChecksPassed,
                        None,
                        &["t"],
                        check_branches(),
                    ),
                ],
                &ps
            ),
            Ok(())
        );

        // DecisionChoice / AgentDecision without profile_id needs upstream DecisionReport agent.
        for mode in [ConditionMode::Rule, ConditionMode::AgentDecision] {
            let needs_boss = vec![
                node("w", NodeKind::Agent, Some("worker"), &[]),
                cond_node(
                    "c",
                    mode,
                    ConditionRule::DecisionChoice,
                    None,
                    &["w"],
                    vec![branch("A", "a", "", None), branch("B", "b", "", None)],
                ),
            ];
            assert_eq!(
                check(&needs_boss, &ps).unwrap_err().rule,
                "condition_source"
            );
        }

        // AgentDecision WITH its own profile_id needs no upstream source.
        let self_router = vec![
            cond_node(
                "route",
                ConditionMode::AgentDecision,
                ConditionRule::DecisionChoice,
                Some("boss"),
                &[],
                vec![branch("A", "a", "a", None), branch("B", "b", "b", None)],
            ),
            node("a", NodeKind::Agent, Some("worker"), &["route"]),
            node("b", NodeKind::Agent, Some("worker"), &["route"]),
        ];
        assert_eq!(check(&self_router, &ps), Ok(()));
    }

    #[test]
    fn left_out_skips_unchosen_branches_chains_and_handles_diamond_join() {
        let nodes = vec![
            cond_node(
                "route",
                ConditionMode::AgentDecision,
                ConditionRule::DecisionChoice,
                Some("boss"),
                &[],
                vec![
                    branch("A", "a", "a", None),
                    branch("B", "b", "b", None),
                    branch("Done", "done", "", None),
                ],
            ),
            node("a", NodeKind::Agent, Some("worker"), &["route"]),
            node("b", NodeKind::Agent, Some("worker"), &["route"]),
            node("b_next", NodeKind::Agent, Some("worker"), &["b"]),
            node("join", NodeKind::Join, None, &["a", "b_next"]),
            node("after", NodeKind::Agent, Some("worker"), &["join"]),
        ];
        let mut run = run_of(nodes.clone());
        let i = run.node_index("route").unwrap();
        run.nodes[i].status = NodeStatus::Succeeded;
        run.nodes[i].decision = Some(NodeDecision {
            choice: "a".into(),
            count: None,
        });

        // `a` is chosen; `b` is not_chosen.
        assert_eq!(left_out(&run, &nodes[1]), None);
        assert_eq!(left_out(&run, &nodes[2]), Some(NOT_CHOSEN));

        // Simulate `a` succeeding and `b` being skipped -> `b_next` becomes source_skipped.
        let ia = run.node_index("a").unwrap();
        run.nodes[ia].status = NodeStatus::Succeeded;
        let ib = run.node_index("b").unwrap();
        run.nodes[ib].status = NodeStatus::Skipped;
        run.nodes[ib].skip_reason = Some(NOT_CHOSEN.into());
        assert_eq!(left_out(&run, &nodes[3]), Some(SOURCE_SKIPPED));

        let ibn = run.node_index("b_next").unwrap();
        run.nodes[ibn].status = NodeStatus::Skipped;
        run.nodes[ibn].skip_reason = Some(SOURCE_SKIPPED.into());
        // Diamond Join succeeds because `a` succeeded!
        assert_eq!(left_out(&run, &nodes[4]), None);

        // Now suppose `route` chose "done" (target = "") -> both branches skipped -> Join skipped!
        run.nodes[i].decision = Some(NodeDecision {
            choice: "done".into(),
            count: None,
        });
        assert_eq!(left_out(&run, &nodes[1]), Some(NOT_CHOSEN));
        run.nodes[ia].status = NodeStatus::Skipped;
        run.nodes[ia].skip_reason = Some(NOT_CHOSEN.into());
        assert_eq!(left_out(&run, &nodes[4]), Some(SOURCE_SKIPPED));

        let ij = run.node_index("join").unwrap();
        run.nodes[ij].status = NodeStatus::Skipped;
        run.nodes[ij].skip_reason = Some(SOURCE_SKIPPED.into());
        assert_eq!(left_out(&run, &nodes[5]), Some(SOURCE_SKIPPED));
    }
}
