//! `prepare`, scheduling, test pipelines, reports and prompts.

use super::*;

// ---- prepare ---------------------------------------------------------------

#[test]
fn a_run_is_refused_when_it_cannot_run_and_nothing_is_created() {
    let rig = Rig::new();
    let store = rig.store();
    let profile = worker(store);
    let task = store.create_task(task_input("T")).unwrap();
    let make = |nodes: Vec<FlowNode>| {
        store
            .create_flow(FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes,
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap()
            .id
    };
    let ready = fake::ready_providers();
    let refused_with = |list: &[Provider], flow: &str| {
        let source = RunTaskSource::Existing(task.id.clone());
        prepare_with(store, rig.fake.vcs(), list, source, flow, None).unwrap_err()
    };
    let refused = |flow: &str| refused_with(&ready, flow);

    let mut orchestrated = agent("a", &profile, &[]);
    orchestrated.spawn.policy = SpawnPolicy::Orchestrator;
    assert_eq!(
        refused(&make(vec![orchestrated])),
        Error::Validation("node_not_runnable")
    );
    assert_eq!(
        refused(&make(vec![plain("i", NodeKind::DynamicFanout, &[])])),
        Error::Validation("node_not_runnable")
    );

    let mut api = store.create_agent(agent_input("Api", "worker")).unwrap();
    api.model_policy.provider = "anthropic".into();
    api.model_policy.model = "claude".into();
    store.put(crate::store::AGENT, &api.id, &api).unwrap();
    let api = api.id;
    assert_eq!(
        refused(&make(vec![agent("a", &api, &[])])),
        Error::Validation("provider_not_runnable")
    );

    let with = |enabled, status| {
        let mut list = ready.clone();
        let claude = list.iter_mut().find(|p| p.id == "claude-code").unwrap();
        (claude.enabled, claude.status) = (enabled, status);
        list
    };
    assert_eq!(
        refused_with(
            &with(false, ProviderStatus::Available),
            &make(vec![agent("a", &profile, &[])])
        ),
        Error::Validation("provider_disabled")
    );
    assert_eq!(
        refused_with(
            &with(true, ProviderStatus::Configured),
            &make(vec![agent("a", &profile, &[])])
        ),
        Error::Validation("provider_not_checked")
    );
    store.set_agent_enabled(&profile, false).unwrap();
    assert_eq!(
        refused(&make(vec![agent("a", &profile, &[])])),
        Error::Validation("agent_disabled")
    );
    assert!(store.runs().unwrap().is_empty());
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);

    // A good flow is prepared, moves the task, and blocks a second run.
    store.set_agent_enabled(&profile, true).unwrap();
    let good = make(vec![agent("a", &profile, &[])]);
    let run = prepare(rig.store(), rig.fake.vcs(), &task.id, &good).unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
    assert_eq!(
        prepare(rig.store(), rig.fake.vcs(), &task.id, &good).unwrap_err(),
        Error::Validation("run_active")
    );
    assert_eq!(rig.store().runs().unwrap().len(), 1);
}

#[test]
fn a_run_is_refused_when_the_client_cannot_enforce_a_permission() {
    let rig = Rig::new();
    let store = rig.store();
    let task = store.create_task(task_input("T")).unwrap();
    let flow_of = |profile: &str| {
        store
            .create_flow(FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![agent("a", profile, &[])],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap()
            .id
    };
    let make = |provider: &str, edit: &dyn Fn(&mut crate::model::AgentInput)| {
        let mut input = agent_input("Picky", "worker");
        input.model_policy.provider = provider.into();
        if matches!(provider, "codex" | "antigravity") {
            input.model_policy.model = "default".into();
        }
        edit(&mut input);
        flow_of(&store.create_agent(input).unwrap().id)
    };
    let prepare_it = |flow: &str| prepare(store, rig.fake.vcs(), &task.id, flow);
    let not_enforceable = Error::Validation("permission_not_enforceable");
    // The project allows the network, so what a profile asks for is what counts.
    let mut policy = store.tool_policy().unwrap();
    policy.network_mode = NetworkMode::Unrestricted;
    store.save_tool_policy(&policy).unwrap();

    for edit in [
        (&|i: &mut crate::model::AgentInput| i.permissions.secrets = SecretsMode::Selected)
            as &dyn Fn(&mut crate::model::AgentInput),
        &|i| i.permissions.filesystem.allowed_paths = vec!["src/**".into()],
        &|i| i.permissions.network = NetworkMode::Allowlist,
        // The shell tool is not confined, so it needs a profile that may do anything.
        &|i| i.permissions.shell_execute = true,
    ] {
        let flow = make("claude-code", edit);
        assert_eq!(prepare_it(&flow).unwrap_err(), not_enforceable);
    }
    // A model name that is not plain text is never put on a command line.
    let mut bad_agent = store
        .create_agent(agent_input("BadModel", "worker"))
        .unwrap();
    bad_agent.model_policy.model = "opus&calc".into();
    store
        .put(crate::store::AGENT, &bad_agent.id, &bad_agent)
        .unwrap();
    let flow = flow_of(&bad_agent.id);
    assert_eq!(
        prepare_it(&flow).unwrap_err(),
        Error::Validation("node_not_runnable")
    );
    assert!(store.runs().unwrap().is_empty());
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);

    // Codex has no rules for the default policy's denied paths, so it is refused
    // until the operator takes them out of the policy.
    let flow = make("codex", &|_| {});
    assert_eq!(prepare_it(&flow).unwrap_err(), not_enforceable);
    let mut policy = store.tool_policy().unwrap();
    policy.denied_paths.clear();
    policy.denied_commands.clear();
    store.save_tool_policy(&policy).unwrap();
    let run = prepare_it(&flow).unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    // The run took the policy it was checked against.
    assert!(run.tool_policy.denied_paths.is_empty());
}

#[test]
fn a_run_keeps_the_agents_and_flow_it_started_with() {
    let mut rig = Rig::new();
    let profile = worker(rig.store());
    let id = rig.prepare(
        vec![agent("a", &profile, &[])],
        vec![],
        FlowSettings::default(),
    );

    let mut edit = crate::model::AgentInput::from_profile(&rig.store().agent(&profile).unwrap());
    edit.description = "changed after the run was made".into();
    rig.store().update_agent(&profile, edit).unwrap();

    let run = rig.run(&id);
    assert_eq!(run.profiles[0].version, 1);
    assert_eq!(run.profiles[0].description, "");
    assert_eq!(rig.store().agent(&profile).unwrap().version, 2);
}

// ---- Scheduling ------------------------------------------------------------

#[test]
fn a_linear_flow_runs_in_order_and_succeeds() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            agent("b", &p, &["a"]),
            plain("done", NodeKind::Join, &["b"]),
        ],
        vec![],
    );

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(run.finished_at.is_some());
    assert_eq!(run.totals.agent_runs, 2);
    assert!(run.nodes.iter().all(|n| n.status == NodeStatus::Succeeded));
    assert_eq!(rig.fake.launched(), vec!["a", "b"]);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
    let kinds = rig.kinds(&id);
    assert_eq!(kinds.first(), Some(&EventKind::RunCreated));
    assert!(kinds.contains(&EventKind::RunStarted));
    assert_eq!(kinds.last(), Some(&EventKind::RunSucceeded));
}

#[test]
fn independent_nodes_run_in_parallel_within_the_flow_limit() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 3,
        max_instances: 3,
        concurrency_cap: 3,
    };
    rig.fake
        .script("wide", vec![Step::Meet(3), Step::Meet(3), Step::Meet(3)]);
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 3);
    assert_eq!(rig.fake.most_running.load(Ordering::SeqCst), 3);

    // A node's own cap holds them back one at a time.
    let mut narrow = agent("narrow", &p, &[]);
    narrow.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 3,
        max_instances: 3,
        concurrency_cap: 1,
    };
    let mut rig = Rig::new();
    let p = worker(rig.store());
    narrow.profile_id = Some(p);
    let id = rig.start(vec![narrow], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 3);
    assert_eq!(rig.fake.most_running.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_node_retries_up_to_its_bound_then_blocks_the_run() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("a", vec![Step::Fail("timeout"), Step::Fail("timeout")]);
    let id = rig.start(
        vec![retrying(agent("a", &p, &[]), 1), agent("b", &p, &["a"])],
        vec![],
    );

    let run = rig.run(&id);
    assert_eq!(rig.fake.launched(), vec!["a", "a"], "one try and one retry");
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Blocked);
    assert_eq!(rig.node(&id, "a").failure.as_deref(), Some("timeout"));
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(rig.task().status, TaskStatus::Blocked);
    assert!(rig.kinds(&id).contains(&EventKind::NodeRetried));

    // The operator retries it, and it works this time.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "a".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.task().status, TaskStatus::InProgress);
}

#[test]
fn a_node_that_recovers_on_retry_goes_on() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![retrying(agent("a", &p, &[]), 2)], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 2);
}

#[test]
fn an_instance_failure_waits_for_its_siblings_and_reruns_the_whole_node() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut node = retrying(agent("n", &p, &[]), 1);
    node.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 2,
    };
    rig.fake
        .script("n", vec![Step::Fail("x"), ok(), ok(), ok()]);
    let id = rig.start(vec![node], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched().len(), 4);
}

#[test]
fn await_decision_blocks_and_the_operator_can_skip() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let mut first = agent("a", &p, &[]);
    first.on_failure.action = FailureAction::AwaitDecision;
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![first, agent("b", &p, &["a"])], vec![]);
    assert_eq!(rig.node(&id, "a").status, NodeStatus::Blocked);

    // Retrying something that is not blocked, or skipping a plain `block`, is refused.
    rig.send(Command::Retry {
        run: id.clone(),
        node: "b".into(),
    });
    assert_eq!(rig.failure(), Some("invalid_state"));

    rig.send(Command::Skip {
        run: id.clone(),
        node: "a".into(),
    });
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Skipped);
    assert_eq!(rig.fake.launched(), vec!["a", "b"]);

    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![Step::Fail("crashed")]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(Command::Skip {
        run: id,
        node: "a".into(),
    });
    assert_eq!(rig.failure(), Some("invalid_state"));
}

#[test]
fn a_reviewer_asking_for_changes_sends_the_run_back_within_its_bound() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![
        agent("work", &p, &[]),
        agent("review", &p, &["work"]),
        plain("done", NodeKind::Join, &["review"]),
    ];
    let id = rig.start(flow, vec![rework("review", "work", 2)]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.rework_loops, vec![2]);
    assert_eq!(
        rig.fake.launched(),
        vec!["work", "review", "work", "review", "work", "review"]
    );
    assert_eq!(
        rig.kinds(&id)
            .iter()
            .filter(|k| **k == EventKind::Rework)
            .count(),
        2
    );
}

/// A reviewer's answer: it asks for changes, with these findings.
pub(super) fn asking(findings: &[(&str, &str)]) -> Step {
    let findings: Vec<_> = findings
        .iter()
        .map(|(path, message)| serde_json::json!({"path": path, "message": message}))
        .collect();
    let report = serde_json::json!({
        "version": "ReviewReport.v1", "verdict": "changes_requested", "findings": findings
    });
    Step::Ok(AgentResult {
        verdict: Some(Verdict::ChangesRequested),
        report: Some(report.to_string()),
        ..AgentResult::default()
    })
}

pub(super) fn prompts_of(rig: &Rig, node: &str) -> Vec<String> {
    let briefed = rig.fake.briefed.lock().unwrap();
    briefed
        .iter()
        .filter(|b| b.0 == node)
        .map(|b| b.1.clone())
        .collect()
}

#[test]
fn what_a_reviewer_asked_for_reaches_the_nodes_that_run_again() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            asking(&[("src/a.rs", "FIRST-FINDING"), ("", "whole change")]),
            asking(&[("src/b.rs", "SECOND-FINDING")]),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![
        agent("plan", &p, &[]),
        agent("work", &p, &["plan"]),
        agent("review", &p, &["work"]),
    ];
    let id = rig.start(flow, vec![rework("review", "work", 2)]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);

    let work = prompts_of(&rig, "work");
    assert_eq!(work.len(), 3);
    assert!(
        !work[0].contains("Review feedback"),
        "nothing to address yet"
    );
    assert!(work[1].contains("# Review feedback to address"));
    assert!(work[1].contains("src/a.rs: FIRST-FINDING") && work[1].contains("whole change"));
    // Later, both rounds are there, the newest first.
    let (second, first) = (
        work[2].find("SECOND-FINDING").unwrap(),
        work[2].find("FIRST-FINDING").unwrap(),
    );
    assert!(second < first);
    assert!(work[2].contains("Round 2, from review") && work[2].contains("Round 1, from review"));
    // The step before the rework target is not sent back, so it has nothing to read.
    assert!(!prompts_of(&rig, "plan")[0].contains("FINDING"));
    // The reviewer sees what it asked for before.
    assert!(prompts_of(&rig, "review")[1].contains("FIRST-FINDING"));
    // The notes outlive the resets of the nodes.
    let run = rig.run(&id);
    assert_eq!(run.rework_notes.len(), 2);
    assert_eq!(run.rework_notes[1].loop_number, 2);
    assert_eq!(run.rework_notes[1].to, "work");
}

#[test]
fn rework_notes_are_bounded_in_count_and_in_size() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let long = "x".repeat(1_000);
    let many: Vec<(&str, &str)> = (0..40).map(|_| ("p", long.as_str())).collect();
    let steps: Vec<Step> = (0..10).map(|_| asking(&many)).collect();
    rig.fake.script("review", steps);
    let settings = FlowSettings {
        max_rework_loops: 10,
        ..FlowSettings::default()
    };
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: Some(100),
            ..Budget::default()
        })
        .unwrap();
    let id = rig.start_with(
        vec![agent("work", &p, &[]), agent("review", &p, &["work"])],
        vec![rework("review", "work", 10)],
        settings,
    );
    let run = rig.run(&id);
    assert_eq!(run.rework_loops, vec![10]);
    assert_eq!(run.rework_notes.len(), MAX_REWORK_NOTES);
    assert_eq!(run.rework_notes[0].loop_number, 3, "the oldest went first");
    for note in &run.rework_notes {
        assert!(
            note.findings.len() <= MAX_NOTE_BYTES + 40,
            "{}",
            note.findings.len()
        );
    }
    let last = prompts_of(&rig, "work").pop().unwrap();
    assert!(last.len() < 64 * 1024, "{}", last.len());
}

#[test]
fn a_run_stored_before_rework_notes_still_loads() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    assert!(
        value
            .as_object_mut()
            .unwrap()
            .remove("rework_notes")
            .is_some()
    );
    let run: Run = serde_json::from_value(value).unwrap();
    assert!(run.rework_notes.is_empty());
    // The reports of a node, which are newer than the first runs, load without them too.
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    value["nodes"][0].as_object_mut().unwrap().remove("reports");
    assert!(serde_json::from_value::<Run>(value).is_ok());
}

#[test]
fn rework_stops_at_its_bound_and_blocks() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::ChangesRequested),
        ],
    );
    let flow = vec![agent("work", &p, &[]), agent("review", &p, &["work"])];
    let id = rig.start(flow, vec![rework("review", "work", 2)]);

    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(run.rework_loops, vec![2]);
    let review = run.node("review").unwrap();
    assert_eq!(review.status, NodeStatus::Blocked);
    assert_eq!(review.failure.as_deref(), Some("rework_exhausted"));
    assert_eq!(rig.fake.launched().len(), 6);
}

#[test]
fn changes_requested_without_a_rework_edge_blocks() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("review", vec![verdict(Verdict::ChangesRequested)]);
    let id = rig.start(vec![agent("review", &p, &[])], vec![]);
    let node = rig.node(&id, "review");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("changes_requested"));
}

// ---- Test pipelines ---------------------------------------------------------

pub(super) fn pipeline(id: &str, deps: &[&str], commands: &[&str]) -> FlowNode {
    let mut node = plain(id, NodeKind::TestPipeline, deps);
    node.config.commands = commands.iter().map(|c| c.to_string()).collect();
    node
}

// ---- Reports and prompts ------------------------------------------------------------------

pub(super) fn reporting(text: &str) -> Step {
    Step::Ok(AgentResult {
        report: Some(text.into()),
        ..AgentResult::default()
    })
}

#[test]
fn a_nodes_report_is_stored_and_told_to_the_steps_after_it() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("plan", vec![reporting("REPORT-OF-PLAN")]);
    let id = rig.start(
        vec![
            agent("plan", &p, &[]),
            agent("work", &p, &["plan"]),
            agent("review", &p, &["work"]),
            pipeline("tests", &["review"], &["cargo test"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.node(&id, "plan").reports, ["REPORT-OF-PLAN"]);
    assert!(rig.node(&id, "work").reports.is_empty());
    // The pipeline's report is stored too.
    assert_eq!(rig.node(&id, "tests").reports, ["tests of tests"]);

    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let prompt = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().1.clone();
    // The task is in every prompt, and a report only in the prompts of what comes after it.
    assert!(prompt("plan").contains("Do it"));
    assert!(!prompt("plan").contains("REPORT-OF-PLAN"));
    assert!(prompt("work").contains("REPORT-OF-PLAN"));
    assert!(prompt("review").contains("REPORT-OF-PLAN"));
}

#[test]
fn the_tools_of_an_agent_are_in_its_prompt_and_in_no_other() {
    let mut rig = Rig::new();
    let store = rig.store();
    let tooled = store
        .create_agent(agent_input("Tooled", "worker"))
        .unwrap()
        .id;
    let plain_agent = worker(store);
    let mut policy = store.tool_policy().unwrap();
    for (i, (name, command)) in [("Tests", "cargo test"), ("Status", "git status")]
        .into_iter()
        .enumerate()
    {
        policy.tools.push(Tool {
            id: String::new(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            enabled: true,
            agent_ids: if i == 0 {
                vec![tooled.clone()]
            } else {
                Vec::new()
            },
        });
    }
    store.save_tool_policy(&policy).unwrap();
    let id = rig.start(
        vec![
            agent("tooled", &tooled, &[]),
            agent("plain", &plain_agent, &["tooled"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let prompt = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().1.clone();
    assert!(prompt("tooled").contains("`cargo test`"));
    assert!(!prompt("tooled").contains("git status"));
    assert!(!prompt("plain").contains("# Tools"));
}

#[test]
fn a_blocked_test_pipeline_keeps_its_report_and_a_retry_starts_without_it() {
    let mut rig = Rig::new();
    rig.fake.script_tests("tests", vec![Ok(false), Ok(true)]);
    let id = rig.start(vec![pipeline("tests", &[], &["cargo test"])], vec![]);
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.reports, ["tests of tests"]);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "tests".into(),
    });
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Succeeded);
    assert_eq!(node.reports.len(), 1, "the second start's, not both");
}

#[test]
fn an_agent_is_told_what_the_run_may_still_spend() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_cost_per_task: Some(10.0),
            ..Budget::default()
        })
        .unwrap();
    let p = worker(rig.store());
    rig.fake.script("a", vec![spent(4.0, 10)]);
    let settings = FlowSettings {
        budget_usd: Some(25.0),
        ..FlowSettings::default()
    };
    let nodes = vec![agent("a", &p, &[]), agent("b", &p, &["a"])];
    let id = rig.start_with(nodes, vec![], settings);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let briefed = rig.fake.briefed.lock().unwrap().clone();
    let left = |node: &str| briefed.iter().find(|b| b.0 == node).unwrap().2.unwrap();
    // The project's limit is 10, and the flow's 25 can only tighten it.
    assert!((left("a") - 10.0).abs() < 1e-9);
    assert!((left("b") - 6.0).abs() < 1e-9);
}

#[test]
fn a_failing_test_blocks_without_a_retry_and_the_operator_can_try_again() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script_tests("tests", vec![Ok(false), Ok(true)]);
    let mut tests = retrying(pipeline("tests", &["a"], &["cargo test"]), 3);
    tests.timeout_seconds = Some(60);
    let id = rig.start(vec![agent("a", &p, &[]), tests], vec![]);

    assert_eq!(rig.fake.tested.lock().unwrap().len(), 1, "never retried");
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("tests_failed"));
    // The report of the failed commands is kept: it is the only place their output goes.
    assert_eq!(node.reports, ["tests of tests"]);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.task().status, TaskStatus::Blocked);

    rig.send(Command::Retry {
        run: id.clone(),
        node: "tests".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        rig.fake.tested.lock().unwrap()[1],
        ("tests".to_string(), vec!["cargo test".to_string()])
    );
}

#[test]
fn a_test_command_the_policy_denies_is_never_run() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            pipeline("tests", &["a"], &["cargo test", "sudo rm -rf /tmp/x"]),
        ],
        vec![],
    );
    assert!(rig.fake.tested.lock().unwrap().is_empty());
    let node = rig.node(&id, "tests");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("command_denied"));
}

#[test]
fn denied_commands_match_by_prefix_and_not_by_accident() {
    let denied = vec!["rm -rf /".to_string(), "sudo *".to_string()];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    assert!(denies("sudo ls"));
    assert!(denies("rm -rf /"));
    assert!(denies("rm -rf / --no-preserve-root"));
    assert!(!denies("sudoku"));
    assert!(!denies("rm -rf /tmp/x"));
    assert!(!denies("cargo test"));
    assert!(!denies("grep sudo notes.txt"));
    assert!(!denies("echo hello && cargo build"));
}

#[test]
fn denied_commands_are_not_hidden_by_shell_syntax() {
    let denied = vec!["rm -rf /".to_string(), "sudo *".to_string()];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    for hidden in [
        "true && sudo ls",
        "ls; sudo ls",
        "ls | sudo tee out",
        "ls\nsudo ls",
        "echo $(sudo ls)",
        "echo `sudo ls`",
        "env sudo ls",
        "env -i sudo ls",
        "FOO=1 sudo ls",
        "/usr/bin/sudo ls",
        r"C:\tools\sudo.exe ls",
        "'sudo' ls",
        "sudo",
        "sudo\tls",
        "rm -rf /*",
        "rm -rf //",
        "rm   -rf   /",
    ] {
        assert!(denies(hidden), "{hidden:?} should be denied");
    }
    // With nothing denied there is nothing to hide from.
    assert!(!super::engine::is_denied("echo $(date)", &[]));
}

#[test]
fn denied_commands_are_not_dodged_by_case_extensions_or_trailing_dots() {
    let denied = vec![
        "rm -rf /".to_string(),
        "sudo *".to_string(),
        "npm publish".to_string(),
    ];
    let denies = |command: &str| super::engine::is_denied(command, &denied);
    for dodge in [
        "SUDO ls",
        "Sudo ls",
        "Sudo.EXE ls",
        "sudo.cmd ls",
        "sudo.bat ls",
        "sudo.com ls",
        "sudo. ls",
        "sudo.. ls",
        "\"sudo.\" ls",
        "SUDO.CMD",
        "sudo.exe.cmd ls",
        r"C:\Tools\SUDO.EXE ls",
        "/usr/bin/Sudo ls",
        "npm.cmd publish",
        "NPM.CMD publish --tag x",
        "Npm.Exe PUBLISH",
        "env SUDO.exe ls",
        "RM -RF /",
        "rm.exe -rf /",
        "echo ok && Sudo.Cmd ls",
    ] {
        assert!(denies(dodge), "{dodge:?} should be denied");
    }
    for fine in [
        "sudoku",
        "npm install",
        "npm.cmd install",
        "cargo test",
        "rm -rf /tmp/x",
    ] {
        assert!(!denies(fine), "{fine:?} should pass");
    }
    // The entries are read the same way: whatever case or extension they are written with.
    for entry in ["SUDO *", "sudo.exe *", "Sudo.Cmd *", "sudo. *"] {
        let denied = vec![entry.to_string()];
        assert!(super::engine::is_denied("sudo ls", &denied), "{entry}");
        assert!(super::engine::is_denied("SUDO.CMD ls", &denied), "{entry}");
        assert!(!super::engine::is_denied("sudoku", &denied), "{entry}");
    }
    let publish = vec!["NPM.CMD  publish".to_string()];
    assert!(super::engine::is_denied("npm publish", &publish));
}
