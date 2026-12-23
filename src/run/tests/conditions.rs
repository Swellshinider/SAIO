//! End-to-end engine tests for unified `Condition (IF)` nodes:
//! deterministic rules (`ReviewApproved`, `ChecksPassed`), bounded rework loops,
//! `AgentDecision` (with own profile and with upstream `DecisionReport.v1`),
//! automatic branch skipping, and diamond `Join` propagation.

use super::*;
use crate::run::report::{self, CommandResult, Finding, ReviewReport, TestReport};

fn profile_with(store: &Store, name: &str, role: &str, schema: &str, write: bool) -> String {
    let mut input = agent_input(name, role);
    input.output_schema = schema.into();
    input.permissions.filesystem.write = write;
    store.create_agent(input).unwrap().id
}

pub(super) fn reviewer(store: &Store) -> String {
    profile_with(store, "Reviewer", "reviewer", report::REVIEW, false)
}

fn orchestrator(store: &Store) -> String {
    profile_with(store, "Router", "orchestrator", report::DECISION, false)
}

pub(super) fn branch(
    label: &str,
    when: &str,
    target: &str,
    max_loops: Option<u32>,
) -> ConditionBranch {
    ConditionBranch {
        label: label.into(),
        when: when.into(),
        target: target.into(),
        max_loops,
    }
}

pub(super) fn condition(
    id: &str,
    mode: ConditionMode,
    rule: ConditionRule,
    profile_id: Option<&str>,
    deps: &[&str],
    branches: Vec<ConditionBranch>,
) -> FlowNode {
    let mut node = plain(id, NodeKind::Condition, deps);
    node.profile_id = profile_id.map(str::to_owned);
    node.config.condition = ConditionConfig {
        mode,
        rule,
        criteria: String::new(),
        expression: String::new(),
        branches,
    };
    node
}

pub(super) fn review_step(v: Verdict, findings: &[(&str, &str)]) -> Step {
    let report = ReviewReport {
        version: report::REVIEW.into(),
        verdict: v,
        findings: findings
            .iter()
            .map(|(path, msg)| Finding {
                path: (*path).into(),
                message: (*msg).into(),
            })
            .collect(),
    };
    Step::Ok(AgentResult {
        verdict: Some(v),
        report: Some(serde_json::to_string(&report).unwrap()),
        ..AgentResult::default()
    })
}

fn decision_step(choice: &str, reason: &str) -> Step {
    let json = serde_json::json!({
        "version": report::DECISION,
        "choice": choice,
        "count": 0,
        "reason": reason,
    })
    .to_string();
    reporting(&json)
}

fn test_result(passed: bool, output: &str) -> std::result::Result<TestResult, Failure> {
    let report = TestReport::new(
        vec![CommandResult {
            command: "cargo test".into(),
            exit_code: Some(if passed { 0 } else { 1 }),
            passed,
            output: output.into(),
        }],
        0,
    );
    Ok(TestResult {
        passed,
        report: Some(serde_json::to_string(&report).unwrap()),
    })
}

#[test]
fn review_approved_condition_ends_cleanly_on_approved() {
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let r = reviewer(rig.store());
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        condition(
            "review_check",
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
    rig.fake
        .script("review", vec![review_step(Verdict::Approved, &[])]);

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["build", "review"]);
    let check = run.node("review_check").unwrap();
    assert_eq!(check.status, NodeStatus::Succeeded);
    assert_eq!(
        check.decision,
        Some(NodeDecision {
            choice: "approved".into(),
            count: None,
        })
    );
    assert!(run.condition_loops.is_empty());
    assert!(!rig.kinds(&id).contains(&EventKind::Rework));
}

#[test]
fn review_condition_reworks_with_findings_then_approves_and_exhausts_at_max_loops() {
    // 1) Round 1 requests changes -> loops back to `build` with review findings -> Round 2 approves.
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let r = reviewer(rig.store());
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        condition(
            "review_check",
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
    rig.fake.script(
        "review",
        vec![
            review_step(
                Verdict::ChangesRequested,
                &[("src/lib.rs", "handle empty input")],
            ),
            review_step(Verdict::Approved, &[]),
        ],
    );

    let id = rig.start(nodes.clone(), vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(
        rig.fake.launched(),
        vec!["build", "review", "build", "review"]
    );
    assert_eq!(run.condition_loops.get("review_check->build"), Some(&1));
    assert_eq!(run.rework_notes.len(), 1);
    assert_eq!(run.rework_notes[0].from, "review_check");
    assert_eq!(run.rework_notes[0].to, "build");
    assert!(run.rework_notes[0].findings.contains("handle empty input"));

    // Round 2 prompt of `build` received the reviewer findings!
    let build_prompts = prompts_of(&rig, "build");
    assert_eq!(build_prompts.len(), 2);
    assert!(!build_prompts[0].contains("handle empty input"));
    assert!(build_prompts[1].contains("handle empty input"));

    // 2) Exhausting `max_loops` (1) blocks `review_check` with `rework_exhausted`.
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let r = reviewer(rig.store());
    let nodes_one_loop = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        condition(
            "review_check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["review"],
            vec![
                branch("Approved", "approved", "", None),
                branch("Needs fixes", "changes_requested", "build", Some(1)),
            ],
        ),
    ];
    rig.fake.script(
        "review",
        vec![
            review_step(Verdict::ChangesRequested, &[("a.rs", "first issue")]),
            review_step(Verdict::ChangesRequested, &[("a.rs", "still broken")]),
        ],
    );

    let id = rig.start(nodes_one_loop, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(run.condition_loops.get("review_check->build"), Some(&1));
    let check = run.node("review_check").unwrap();
    assert_eq!(check.status, NodeStatus::Blocked);
    assert_eq!(check.failure.as_deref(), Some("rework_exhausted"));
    assert_eq!(
        rig.fake.launched(),
        vec!["build", "review", "build", "review"]
    );
}

#[test]
fn checks_passed_condition_loops_back_with_test_failure_output_and_can_route_forward() {
    // 1) TestPipeline fails -> Condition(ChecksPassed) loops back to `build` with failing test output -> passes on round 2.
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let mut tests = plain("tests", NodeKind::TestPipeline, &["build"]);
    tests.config.commands = vec!["cargo test".into()];
    let nodes = vec![
        agent("build", &w, &[]),
        tests,
        condition(
            "checks",
            ConditionMode::Rule,
            ConditionRule::ChecksPassed,
            None,
            &["tests"],
            vec![
                branch("Passed", "passed", "", None),
                branch("Failed", "failed", "build", Some(2)),
            ],
        ),
    ];
    rig.fake.script_test_results(
        "tests",
        vec![
            test_result(false, "assertion failed: expected 42 got 0"),
            test_result(true, "ok"),
        ],
    );

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["build", "build"]);
    assert_eq!(run.condition_loops.get("checks->build"), Some(&1));
    let build_prompts = prompts_of(&rig, "build");
    assert!(build_prompts[1].contains("assertion failed: expected 42 got 0"));
    assert_eq!(
        run.node("checks").unwrap().decision,
        Some(NodeDecision {
            choice: "passed".into(),
            count: None,
        })
    );

    // 2) TestPipeline fails -> Condition(ChecksPassed) routes forward to `fix` while skipping `ship`.
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let mut tests = plain("tests", NodeKind::TestPipeline, &["build"]);
    tests.config.commands = vec!["cargo test".into()];
    let nodes = vec![
        agent("build", &w, &[]),
        tests,
        condition(
            "checks",
            ConditionMode::Rule,
            ConditionRule::ChecksPassed,
            None,
            &["tests"],
            vec![
                branch("Passed", "passed", "ship", None),
                branch("Failed", "failed", "fix", None),
            ],
        ),
        agent("ship", &w, &["checks"]),
        agent("fix", &w, &["checks"]),
    ];
    rig.fake
        .script_test_results("tests", vec![test_result(false, "unit test failed")]);

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["build", "fix"]);
    assert_eq!(run.node("fix").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(run.node("ship").unwrap().status, NodeStatus::Skipped);
    assert_eq!(
        run.node("ship").unwrap().skip_reason.as_deref(),
        Some("not_chosen")
    );
}

#[test]
fn agent_decision_condition_routes_to_chosen_branch_skips_other_and_passes_through_join() {
    let mut rig = Rig::new();
    // Give the router a WRITER profile to prove Condition enforces read-only + discard!
    let router_writer = profile_with(rig.store(), "WriterRouter", "worker", report::WORKER, true);
    let w = worker(rig.store());

    let mut route = condition(
        "route",
        ConditionMode::AgentDecision,
        ConditionRule::DecisionChoice,
        Some(&router_writer),
        &[],
        vec![
            branch("Frontend path", "frontend", "agent_a", None),
            branch("Backend path", "backend", "agent_b", None),
        ],
    );
    route.config.condition.criteria = "Pick frontend for UI tasks, backend for API tasks.".into();

    let nodes = vec![
        route,
        agent("agent_a", &w, &["route"]),
        agent("agent_b", &w, &["route"]),
        agent("agent_b_followup", &w, &["agent_b"]),
        plain(
            "merge_paths",
            NodeKind::Join,
            &["agent_a", "agent_b_followup"],
        ),
        agent("summary", &w, &["merge_paths"]),
    ];

    rig.fake.script(
        "route",
        vec![decision_step("frontend", "Task touches UI components")],
    );

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["route", "agent_a", "summary"]);

    // Verify `route` ran read-only and discarded changes (no commits from `route`).
    assert!(rig.fake.vcs.commits.lock().unwrap().is_empty());
    assert!(
        rig.fake
            .vcs
            .discards
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.to_string_lossy().contains("route-0"))
    );

    // Verify `route` prompt included routing criteria and labeled branch keys.
    let route_prompt = &prompts_of(&rig, "route")[0];
    assert!(route_prompt.contains("Pick frontend for UI tasks, backend for API tasks."));
    assert!(route_prompt.contains("- frontend (Frontend path)"));
    assert!(route_prompt.contains("- backend (Backend path)"));
    assert!(route_prompt.contains("DecisionReport.v1"));

    // Verify skipping and diamond Join propagation.
    assert_eq!(
        run.node("route").unwrap().decision,
        Some(NodeDecision {
            choice: "frontend".into(),
            count: None,
        })
    );
    assert_eq!(run.node("agent_a").unwrap().status, NodeStatus::Succeeded);
    assert_eq!(run.node("agent_b").unwrap().status, NodeStatus::Skipped);
    assert_eq!(
        run.node("agent_b").unwrap().skip_reason.as_deref(),
        Some("not_chosen")
    );
    assert_eq!(
        run.node("agent_b_followup").unwrap().status,
        NodeStatus::Skipped
    );
    assert_eq!(
        run.node("agent_b_followup").unwrap().skip_reason.as_deref(),
        Some("source_skipped")
    );
    assert_eq!(
        run.node("merge_paths").unwrap().status,
        NodeStatus::Succeeded
    );
    assert_eq!(run.node("summary").unwrap().status, NodeStatus::Succeeded);
}

#[test]
fn condition_reading_upstream_decision_agent_feeds_options_and_routes() {
    let mut rig = Rig::new();
    let boss = orchestrator(rig.store());
    let w = worker(rig.store());
    let nodes = vec![
        agent("boss", &boss, &[]),
        condition(
            "route",
            ConditionMode::AgentDecision,
            ConditionRule::DecisionChoice,
            None,
            &["boss"],
            vec![
                branch("Fast track", "fast", "fast_agent", None),
                branch("Deep dive", "deep", "deep_agent", None),
            ],
        ),
        agent("fast_agent", &w, &["route"]),
        agent("deep_agent", &w, &["route"]),
        plain("join", NodeKind::Join, &["fast_agent", "deep_agent"]),
    ];
    rig.fake
        .script("boss", vec![decision_step("deep", "Needs thorough work")]);

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["boss", "deep_agent"]);
    let boss_prompt = &prompts_of(&rig, "boss")[0];
    assert!(boss_prompt.contains("- fast (Fast track)"));
    assert!(boss_prompt.contains("- deep (Deep dive)"));
    assert_eq!(run.node("fast_agent").unwrap().status, NodeStatus::Skipped);
    assert_eq!(
        run.node("fast_agent").unwrap().skip_reason.as_deref(),
        Some("not_chosen")
    );
    assert_eq!(
        run.node("deep_agent").unwrap().status,
        NodeStatus::Succeeded
    );
    assert_eq!(run.node("join").unwrap().status, NodeStatus::Succeeded);
}

#[test]
fn condition_router_profile_enforces_strict_read_only_and_strips_tools_and_user_config() {
    let rig = Rig::new();
    let mut input = agent_input("Permissive", "reviewer");
    input.output_schema = report::WORKER.into();
    input.permissions = AgentPermissions {
        filesystem: FilesystemPermissions {
            read: true,
            write: true,
            delete: true,
            allowed_paths: vec!["src/**".into()],
        },
        shell_execute: true,
        git: GitPermissions {
            read: true,
            commit: true,
            push: true,
            pull_request: true,
        },
        network: NetworkMode::Unrestricted,
        secrets: SecretsMode::Selected,
        tools: vec!["tool-1".into()],
        can_ask: true,
        guarded_shell: true,
        load_user_config: true,
        writable_roots: vec!["/tmp/extra".into()],
    };
    let profile = rig.store().create_agent(input).unwrap();

    let router = crate::run::condition_router_profile(&profile);
    assert_eq!(router.output_schema, report::DECISION);
    assert_eq!(router.role, "orchestrator");
    assert_eq!(router.permissions, AgentPermissions::read_only());
    assert!(router.permissions.tools.is_empty());
    assert!(!router.permissions.load_user_config);
    assert!(!router.permissions.shell_execute);
    assert!(!router.permissions.filesystem.write);
    assert!(!router.permissions.filesystem.delete);
    assert!(router.permissions.writable_roots.is_empty());
    assert_eq!(router.permissions.network, NetworkMode::Disabled);
    assert_eq!(router.permissions.secrets, SecretsMode::None);

    // Policy tools assigned to this profile id are stripped for Condition router runs,
    // so `flow_controls` never grants shell access or fails `tool_git_forbidden`.
    let policy = ToolPolicy {
        tools: vec![Tool {
            id: "tool-1".into(),
            name: "Push".into(),
            description: String::new(),
            command: "git push origin main".into(),
            enabled: true,
            agent_ids: vec![profile.id.clone()],
        }],
        ..ToolPolicy::default()
    };
    let router_policy = crate::run::condition_router_policy(&policy);
    assert!(assigned(&router, &router_policy).next().is_none());
    let controls =
        agent::flow_controls(agent::Client::ClaudeCode, &router, &router_policy).unwrap();
    assert!(!controls.write);
    assert!(!controls.shell);
    assert!(!controls.web);
    assert!(controls.allow.is_empty());
}

#[test]
fn transitive_intermediate_node_still_routes_review_and_checks_to_condition() {
    // 1) `build -> tests -> join -> checks (ChecksPassed)`
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let mut tests = plain("tests", NodeKind::TestPipeline, &["build"]);
    tests.config.commands = vec!["cargo test".into()];
    let nodes = vec![
        agent("build", &w, &[]),
        tests,
        plain("after_tests", NodeKind::Join, &["tests"]),
        condition(
            "checks",
            ConditionMode::Rule,
            ConditionRule::ChecksPassed,
            None,
            &["after_tests"],
            vec![
                branch("Passed", "passed", "", None),
                branch("Failed", "failed", "build", Some(2)),
            ],
        ),
    ];
    rig.fake.script_test_results(
        "tests",
        vec![
            test_result(false, "transitive test failure"),
            test_result(true, "ok"),
        ],
    );

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), vec!["build", "build"]);
    assert_eq!(run.condition_loops.get("checks->build"), Some(&1));
    assert!(prompts_of(&rig, "build")[1].contains("transitive test failure"));

    // 2) `build -> review -> join -> review_check (ReviewApproved)`
    let mut rig = Rig::new();
    let w = worker(rig.store());
    let r = reviewer(rig.store());
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        plain("after_review", NodeKind::Join, &["review"]),
        condition(
            "review_check",
            ConditionMode::Rule,
            ConditionRule::ReviewApproved,
            None,
            &["after_review"],
            vec![
                branch("Approved", "approved", "", None),
                branch("Needs fixes", "changes_requested", "build", Some(2)),
            ],
        ),
    ];
    rig.fake.script(
        "review",
        vec![
            review_step(
                Verdict::ChangesRequested,
                &[("src/main.rs", "transitive review fix")],
            ),
            review_step(Verdict::Approved, &[]),
        ],
    );

    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(
        rig.fake.launched(),
        vec!["build", "review", "build", "review"]
    );
    assert_eq!(run.condition_loops.get("review_check->build"), Some(&1));
    assert!(prompts_of(&rig, "build")[1].contains("transitive review fix"));
}
