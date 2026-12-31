use super::*;
use crate::model::*;

fn profile(id: &str, role: &str, write: bool) -> AgentProfile {
    let mut permissions = AgentPermissions::read_only();
    permissions.filesystem.write = write;
    AgentProfile {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        role: role.into(),
        version: 1,
        enabled: true,
        model_policy: ModelPolicy {
            provider: "claude-code".into(),
            model: "sonnet".into(),
            effort: crate::model::ReasoningEffort::Default,
            fallbacks: vec![],
        },
        instructions: Instructions {
            preset: role.into(),
            custom: None,
        },
        permissions,
        limits: AgentLimits::default(),
        output_schema: "WorkerReport.v1".into(),
        skill_ids: vec![],
        excluded_skill_ids: vec![],
        instruction_ids: vec![],
        excluded_instruction_ids: vec![],
        updated_at: String::new(),
        versions: vec![],
    }
}

fn agent(id: &str, profile: &str, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, NodeKind::Agent);
    node.profile_id = Some(profile.into());
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node
}

fn flow(nodes: Vec<FlowNode>, rework_edges: Vec<ReworkEdge>) -> FlowInput {
    FlowInput {
        name: "f".into(),
        description: String::new(),
        nodes,
        rework_edges,
        settings: FlowSettings::default(),
    }
}

fn codes(issues: &[FlowIssue]) -> Vec<IssueCode> {
    issues.iter().map(|i| i.code).collect()
}

#[test]
fn empty_flow_is_an_error() {
    assert_eq!(
        codes(&validate(&flow(vec![], vec![]), &[])),
        vec![IssueCode::EmptyFlow]
    );
}

#[test]
fn a_clean_flow_has_no_errors() {
    let profiles = [profile("m", "manager", false)];
    let issues = validate(
        &flow(vec![agent("a", "m", &[]), agent("b", "m", &["a"])], vec![]),
        &profiles,
    );
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn cycles_and_missing_terminal_are_reported() {
    let profiles = [profile("m", "manager", false)];
    let issues = validate(
        &flow(
            vec![agent("a", "m", &["b"]), agent("b", "m", &["a"])],
            vec![],
        ),
        &profiles,
    );
    assert!(codes(&issues).contains(&IssueCode::Cycle));
    assert!(codes(&issues).contains(&IssueCode::NoTerminal));
    assert!(has_errors(&issues));
}

#[test]
fn rework_must_point_at_an_ancestor_within_bounds() {
    let profiles = [profile("m", "manager", false)];
    let nodes = vec![agent("a", "m", &[]), agent("b", "m", &["a"])];
    let good = ReworkEdge {
        from: "b".into(),
        to: "a".into(),
        max_loops: 2,
    };
    assert!(
        !codes(&validate(&flow(nodes.clone(), vec![good]), &profiles))
            .contains(&IssueCode::ReworkUnbounded)
    );
    let forward = ReworkEdge {
        from: "a".into(),
        to: "b".into(),
        max_loops: 2,
    };
    let too_many = ReworkEdge {
        from: "b".into(),
        to: "a".into(),
        max_loops: 4,
    };
    for bad in [forward, too_many] {
        assert!(
            codes(&validate(&flow(nodes.clone(), vec![bad]), &profiles))
                .contains(&IssueCode::ReworkUnbounded)
        );
    }
}

#[test]
fn any_role_may_have_a_profile_that_writes() {
    let profiles = [profile("p", "planner", true)];
    let issues = validate(&flow(vec![agent("a", "p", &[])], vec![]), &profiles);
    assert!(!has_errors(&issues), "{issues:?}");
}

#[test]
fn worker_works_without_planner_or_approval() {
    let profiles = [profile("w", "worker", true)];
    let standalone = validate(&flow(vec![agent("w", "w", &[])], vec![]), &profiles);
    assert!(standalone.is_empty(), "{standalone:?}");

    let route = condition(
        "route",
        ConditionMode::AgentDecision,
        ConditionRule::DecisionChoice,
        Some("w"),
        &[],
        vec![branch("A", "a", "a", None), branch("B", "b", "b", None)],
    );
    let routed = validate(
        &flow(
            vec![
                route,
                agent("a", "w", &["route"]),
                agent("b", "w", &["route"]),
            ],
            vec![],
        ),
        &profiles,
    );
    assert!(routed.is_empty(), "{routed:?}");
}

#[test]
fn per_plan_item_requires_upstream_fanout() {
    let mut worker_prof = profile("w", "worker", true);
    worker_prof.limits.max_instances = 4;
    let profiles = [worker_prof];

    let mut build = agent("build", "w", &[]);
    build.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 4,
        concurrency_cap: 4,
    };
    let without_fanout = validate(&flow(vec![build.clone()], vec![]), &profiles);
    assert!(
        without_fanout
            .iter()
            .any(|i| i.code == IssueCode::PerItemWithoutFanout && i.severity == Severity::Warning),
        "{without_fanout:?}"
    );

    let fanout = FlowNode::new("split", NodeKind::DynamicFanout);
    build.depends_on = vec!["split".into()];
    let with_fanout = validate(&flow(vec![fanout, build.clone()], vec![]), &profiles);
    assert!(
        !codes(&with_fanout).contains(&IssueCode::PerItemWithoutFanout),
        "{with_fanout:?}"
    );

    // PerItemWithoutFanout still warns when the profile is missing.
    build.depends_on.clear();
    build.profile_id = None;
    let missing_prof = validate(&flow(vec![build], vec![]), &profiles);
    assert!(
        missing_prof
            .iter()
            .any(|i| i.code == IssueCode::PerItemWithoutFanout && i.severity == Severity::Warning),
        "{missing_prof:?}"
    );
}

#[test]
fn unknown_profile_and_spawn_limits_are_errors() {
    let profiles = [profile("m", "manager", false)];
    let issues = validate(&flow(vec![agent("a", "ghost", &[])], vec![]), &profiles);
    assert!(codes(&issues).contains(&IssueCode::MissingProfile));

    let mut node = agent("a", "m", &[]);
    node.spawn.max_instances = 3; // profile allows 1
    assert!(
        codes(&validate(&flow(vec![node], vec![]), &profiles)).contains(&IssueCode::InvalidSpawn)
    );
}

#[test]
fn stage_concurrency_is_bounded() {
    let mut profiles = [profile("m", "manager", false)];
    profiles[0].limits.max_instances = 8;
    let mut a = agent("a", "m", &[]);
    let mut b = agent("b", "m", &[]);
    a.spawn.max_instances = 5;
    b.spawn.max_instances = 5;
    let issues = validate(&flow(vec![a, b], vec![]), &profiles);
    assert!(codes(&issues).contains(&IssueCode::ConcurrencyExceeded));
}

#[test]
fn invalid_settings_are_errors() {
    let mut f = flow(vec![FlowNode::new("j", NodeKind::Join)], vec![]);
    f.settings.max_rework_loops = 50;
    f.settings.max_concurrency = 40;
    assert!(validate(&f, &[]).is_empty(), "no upper bound of their own");
    f.settings.max_rework_loops = 0;
    f.settings.max_concurrency = 0;
    f.settings.budget_usd = Some(0.0);
    let issues = validate(&f, &[]);
    assert_eq!(
        issues
            .iter()
            .filter(|i| i.code == IssueCode::InvalidSettings)
            .count(),
        3
    );
}

fn branch(label: &str, when: &str, target: &str, max_loops: Option<u32>) -> ConditionBranch {
    ConditionBranch {
        label: label.into(),
        when: when.into(),
        target: target.into(),
        max_loops,
    }
}

fn condition(
    id: &str,
    mode: ConditionMode,
    rule: ConditionRule,
    profile_id: Option<&str>,
    deps: &[&str],
    branches: Vec<ConditionBranch>,
) -> FlowNode {
    let mut node = FlowNode::new(id, NodeKind::Condition);
    node.profile_id = profile_id.map(str::to_owned);
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node.config.condition = ConditionConfig {
        mode,
        rule,
        criteria: String::new(),
        expression: String::new(),
        branches,
    };
    node
}

#[test]
fn a_loop_repeats_a_side_of_its_own() {
    let owner = |id: &str, target: &str, deps: &[&str]| {
        let mut node = FlowNode::new(id, NodeKind::Loop);
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        node.config.loop_cfg.items_expr = "{{plan.items}}".into();
        node.config.loop_cfg.target_node = target.into();
        node
    };
    let profiles = [profile("m", "manager", false)];
    let codes = |nodes: Vec<FlowNode>| -> Vec<(IssueCode, Option<String>)> {
        validate(&flow(nodes, vec![]), &profiles)
            .into_iter()
            .map(|i| (i.code, i.node_id))
            .collect()
    };
    let plan = || agent("plan", "m", &[]);
    let each = || agent("each", "m", &["loop"]);
    let at = |code, id: &str| (code, Some(id.to_owned()));

    let good = vec![plan(), owner("loop", "each", &["plan"]), each()];
    assert_eq!(codes(good), []);
    let unlinked = vec![plan(), owner("loop", "", &["plan"]), each()];
    assert!(codes(unlinked).contains(&at(IssueCode::LoopNoTarget, "loop")));
    let nested = vec![
        plan(),
        owner("loop", "again", &["plan"]),
        owner("again", "each", &["loop"]),
        agent("each", "m", &["again"]),
    ];
    assert!(codes(nested).contains(&at(IssueCode::LoopNested, "again")));
    let shared = vec![
        plan(),
        owner("loop", "each", &["plan"]),
        each(),
        agent("after", "m", &["loop"]),
        agent("both", "m", &["each", "after"]),
    ];
    assert!(codes(shared).contains(&at(IssueCode::LoopShared, "both")));
    let mut back = flow(
        vec![plan(), owner("loop", "each", &["plan"]), each()],
        vec![],
    );
    back.rework_edges.push(ReworkEdge {
        from: "each".into(),
        to: "loop".into(),
        max_loops: 1,
    });
    let issues = validate(&back, &profiles);
    assert!(issues.iter().any(|i| i.code == IssueCode::LoopBack));
}

#[test]
fn condition_validates_branches_targets_loop_bounds_and_profiles() {
    let mut disabled = profile("off", "orchestrator", false);
    disabled.enabled = false;
    let mut reviewer = profile("r", "reviewer", false);
    reviewer.output_schema = crate::run::report::REVIEW.into();
    let profiles = [profile("m", "manager", false), reviewer, disabled];

    // Valid rule condition with bounded ancestor rework loop and empty finish target.
    let valid_rule = vec![
        agent("build", "m", &[]),
        agent("review", "r", &["build"]),
        condition(
            "check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![
                branch("Approved", "approved", "", None),
                branch("Needs fixes", "changes_requested", "build", Some(2)),
            ],
        ),
    ];
    assert!(validate(&flow(valid_rule, vec![]), &profiles).is_empty());

    // Fewer than 2 branches -> InvalidCondition.
    let one_branch = vec![
        agent("review", "r", &[]),
        condition(
            "check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![branch("Approved", "approved", "", None)],
        ),
    ];
    assert!(
        codes(&validate(&flow(one_branch, vec![]), &profiles))
            .contains(&IssueCode::InvalidCondition)
    );

    // Wrong `when` value for ReviewApproved -> InvalidCondition.
    let bad_when = vec![
        agent("review", "r", &[]),
        condition(
            "check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![
                branch("Passed", "passed", "", None),
                branch("Failed", "failed", "", None),
            ],
        ),
    ];
    assert!(
        codes(&validate(&flow(bad_when, vec![]), &profiles)).contains(&IssueCode::InvalidCondition)
    );

    // Nonexistent target or self-target -> InvalidCondition.
    let ghost_target = vec![
        agent("review", "r", &[]),
        condition(
            "check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![
                branch("Approved", "approved", "ghost", None),
                branch("Needs fixes", "changes_requested", "check", None),
            ],
        ),
    ];
    assert!(
        codes(&validate(&flow(ghost_target, vec![]), &profiles))
            .contains(&IssueCode::InvalidCondition)
    );

    // Forward target missing `depends_on` -> InvalidCondition.
    let unlinked_forward = vec![
        agent("review", "r", &[]),
        condition(
            "check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![
                branch("Approved", "approved", "ship", None),
                branch("Needs fixes", "changes_requested", "", None),
            ],
        ),
        agent("ship", "m", &["review"]), // does not depend on `check`
    ];
    assert!(
        codes(&validate(&flow(unlinked_forward, vec![]), &profiles))
            .contains(&IssueCode::InvalidCondition)
    );

    // Ancestor rework target without max_loops or exceeding max_rework_loops -> ReworkUnbounded.
    for bad_loops in [None, Some(0), Some(4)] {
        let bad_rework = vec![
            agent("build", "m", &[]),
            agent("review", "r", &["build"]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![
                    branch("Approved", "approved", "", None),
                    branch("Needs fixes", "changes_requested", "build", bad_loops),
                ],
            ),
        ];
        assert!(
            codes(&validate(&flow(bad_rework, vec![]), &profiles))
                .contains(&IssueCode::ReworkUnbounded),
            "{bad_loops:?}"
        );
    }

    // AgentDecision profile checks: unknown -> Error, disabled -> Warning, criteria > 2000 -> Error.
    let mut route = condition(
        "route",
        ConditionMode::AgentDecision,
        ConditionRule::DecisionChoice,
        Some("ghost"),
        &[],
        vec![
            branch("A", "a", "node_a", None),
            branch("B", "b", "node_b", None),
        ],
    );
    let nodes_unknown = vec![
        route.clone(),
        agent("node_a", "m", &["route"]),
        agent("node_b", "m", &["route"]),
    ];
    let issues = validate(&flow(nodes_unknown, vec![]), &profiles);
    assert!(
        issues
            .iter()
            .any(|i| i.code == IssueCode::MissingProfile && i.severity == Severity::Error)
    );

    route.profile_id = Some("off".into());
    let nodes_disabled = vec![
        route.clone(),
        agent("node_a", "m", &["route"]),
        agent("node_b", "m", &["route"]),
    ];
    let issues = validate(&flow(nodes_disabled, vec![]), &profiles);
    assert!(
        issues
            .iter()
            .any(|i| i.code == IssueCode::MissingProfile && i.severity == Severity::Warning)
    );
    assert!(!has_errors(&issues));

    route.profile_id = Some("m".into());
    route.config.condition.criteria = "x".repeat(2001);
    let nodes_long = vec![
        route,
        agent("node_a", "m", &["route"]),
        agent("node_b", "m", &["route"]),
    ];
    assert!(
        codes(&validate(&flow(nodes_long, vec![]), &profiles))
            .contains(&IssueCode::InvalidCondition)
    );
}

#[test]
fn condition_agent_counts_toward_stage_concurrency() {
    let mut profiles = [profile("m", "manager", false)];
    profiles[0].limits.max_instances = 6;
    let mut a = agent("a", "m", &[]);
    a.spawn.max_instances = 6;
    let route = condition(
        "route",
        ConditionMode::AgentDecision,
        ConditionRule::DecisionChoice,
        Some("m"),
        &[],
        vec![branch("A", "a", "", None), branch("B", "b", "", None)],
    );
    let issues = validate(&flow(vec![a, route], vec![]), &profiles);
    assert!(codes(&issues).contains(&IssueCode::ConcurrencyExceeded));
}

#[test]
fn new_nodes_validate_empty_unsafe_paths_and_expressions() {
    let mut empty_file = FlowNode::new("f1", NodeKind::File);
    empty_file.config.file = FileNodeConfig {
        op: FileOp::Read,
        path: String::new(),
        format: FileFormat::Text,
        content_template: String::new(),
    };
    assert!(
        codes(&validate(&flow(vec![empty_file], vec![]), &[]))
            .contains(&IssueCode::InvalidNodeConfig)
    );

    let mut escape_file = FlowNode::new("f2", NodeKind::File);
    escape_file.config.file = FileNodeConfig {
        op: FileOp::Write,
        path: "../outside.txt".into(),
        format: FileFormat::Text,
        content_template: "hi".into(),
    };
    assert!(
        codes(&validate(&flow(vec![escape_file], vec![]), &[]))
            .contains(&IssueCode::InvalidNodeConfig)
    );

    let mut bad_loop = FlowNode::new("lp", NodeKind::Loop);
    bad_loop.config.loop_cfg.max_iterations = 0;
    bad_loop.config.loop_cfg.items_expr = "{{a.items}}".into();
    assert!(
        codes(&validate(&flow(vec![bad_loop], vec![]), &[]))
            .contains(&IssueCode::InvalidNodeConfig)
    );

    let mut bad_expr = condition(
        "expr_cond",
        ConditionMode::Rule,
        ConditionRule::Expression,
        None,
        &[],
        vec![
            branch("Yes", "true", "", None),
            branch("No", "false", "", None),
        ],
    );
    assert!(
        codes(&validate(&flow(vec![bad_expr.clone()], vec![]), &[]))
            .contains(&IssueCode::InvalidCondition)
    );

    // A comparison without its value is pointed out, and one that never works is refused.
    for (expr, severity) in [
        ("build.exit_code == \"\"", Some(Severity::Warning)),
        ("build.exit_code > \"many\"", Some(Severity::Error)),
        ("build.exit_code > 3", None),
        ("is_empty(build.stdout)", None),
    ] {
        bad_expr.config.condition.expression = expr.into();
        let issues = validate(&flow(vec![bad_expr.clone()], vec![]), &[]);
        let found = issues
            .iter()
            .find(|i| i.code == IssueCode::InvalidCondition)
            .map(|i| i.severity);
        assert_eq!(found, severity, "{expr}");
    }
}

#[test]
fn a_saved_join_step_still_loads() {
    let node = FlowNode::new("join", NodeKind::Join);
    let saved = serde_json::to_string(&node).unwrap();
    assert!(saved.contains(r#""kind":"join""#), "{saved}");
    assert_eq!(serde_json::from_str::<FlowNode>(&saved).unwrap(), node);
}

#[test]
fn permission_enforceability_is_reported_in_validation() {
    let mut restricted = profile("r", "worker", true);
    restricted.name = "Leads Agent".into();
    restricted.permissions.filesystem.allowed_paths = vec!["leads/**".into()];

    let f = flow(vec![agent("step1", "r", &[])], vec![]);
    let issues = validate(&f, &[restricted]);
    assert!(
        !has_errors(&issues),
        "permission warnings do not block saving"
    );
    let perm = issues
        .iter()
        .find(|i| i.code == IssueCode::PermissionNotEnforceable)
        .expect("expected permission warning");
    assert_eq!(perm.node_id.as_deref(), Some("step1"));
    assert!(perm.params.contains(&("reason", "allowed_paths".into())));
    assert!(perm.params.contains(&("agent", "Leads Agent".into())));

    // Factory ToolPolicy with Codex agent triggers denied_paths when policy is supplied.
    let mut codex = profile("c", "worker", false);
    codex.model_policy.provider = "codex".into();
    codex.model_policy.model = "gpt-5.1-codex".into();
    let fc = flow(vec![agent("cstep", "c", &[])], vec![]);
    assert!(validate(&fc, std::slice::from_ref(&codex)).is_empty());
    let with_policy = validate_with_policy(&fc, &[codex], Some(&ToolPolicy::default()));
    assert!(with_policy.iter().any(|i| {
        i.code == IssueCode::PermissionNotEnforceable
            && i.params.contains(&("reason", "denied_paths".into()))
    }));
}
