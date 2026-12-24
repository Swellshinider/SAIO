use super::*;

fn plan(text: &str, cost: f64) -> Step {
    Step::Ok(AgentResult {
        report: Some(text.into()),
        cost_usd: Some(cost),
        ..AgentResult::default()
    })
}

fn start(rig: &mut Rig) -> String {
    let p = worker(rig.store());
    rig.fake.script(
        "plan",
        vec![
            plan("FIRST-PLAN", 0.1),
            plan("SECOND-PLAN", 0.2),
            plan("THIRD-PLAN", 0.3),
        ],
    );
    rig.start(
        vec![
            agent("plan", &p, &[]),
            plain("gate", NodeKind::HumanApproval, &["plan"]),
            agent("build", &p, &["gate"]),
        ],
        vec![],
    )
}

fn request(rig: &Rig, id: &str, text: &str) -> Command {
    Command::RequestChanges {
        run: id.into(),
        node: "gate".into(),
        round: rig.node(id, "gate").round,
        target: "plan".into(),
        text: text.into(),
    }
}

#[test]
fn plan_revisions_wait_for_fresh_approval_and_preserve_context_and_cost() {
    let mut rig = Rig::new();
    let id = start(&mut rig);
    let first = pending(&rig, &id);
    assert_eq!(revision::targets(&rig.run(&id), "gate"), ["plan"]);
    let command = request(&rig, &id, "  ADD-TESTS  ");
    rig.send(command.clone());
    let second = pending(&rig, &id);
    assert_ne!(second.id, first.id);
    assert_eq!(
        rig.store().approval(&first.id).unwrap().status,
        ApprovalStatus::ChangesRequested
    );
    assert_eq!(rig.fake.launched(), ["plan", "plan"]);
    let prompt = &prompts_of(&rig, "plan")[1];
    assert!(prompt.contains("FIRST-PLAN") && prompt.contains("ADD-TESTS"));
    assert_eq!(rig.node(&id, "plan").reports, ["SECOND-PLAN"]);
    let run = rig.run(&id);
    assert_eq!(run.plan_revisions[0].feedback, "ADD-TESTS");
    assert!((run.totals.cost_usd - 0.3).abs() < 0.0001);
    assert_eq!(run.plan_revisions[0].previous_reports, ["SECOND-PLAN"]);
    assert!(rig.kinds(&id).contains(&EventKind::PlanChangesRequested));
    assert_eq!(rig.node(&id, "build").status, NodeStatus::Pending);

    rig.send(command);
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(Command::Approve(first.id));
    assert_eq!(rig.failure(), Some("approval_decided"));
    rig.send(request(&rig, &id, "SMALLER-SCOPE"));
    let prompt = &prompts_of(&rig, "plan")[2];
    assert!(
        prompt.contains("SECOND-PLAN")
            && prompt.contains("ADD-TESTS")
            && prompt.contains("SMALLER-SCOPE")
    );
    assert_eq!(rig.fake.launched(), ["plan", "plan", "plan"]);
    rig.send(Command::Approve(pending(&rig, &id).id));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), ["plan", "plan", "plan", "build"]);
}

#[test]
fn plan_revisions_recover_a_rejected_gate_and_reject_invalid_requests() {
    let mut rig = Rig::new();
    let id = start(&mut rig);
    let approval = pending(&rig, &id);
    for text in [" ".to_owned(), "x".repeat(4_001)] {
        rig.send(request(&rig, &id, &text));
        assert_eq!(rig.failure(), Some("invalid_answer"));
        assert_eq!(pending(&rig, &id).id, approval.id);
    }
    let mut invalid = request(&rig, &id, "change");
    if let Command::RequestChanges { target, .. } = &mut invalid {
        *target = "build".into();
    }
    rig.send(invalid);
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(Command::Reject(approval.id.clone()));
    assert_eq!(
        rig.node(&id, "gate").failure.as_deref(),
        Some("approval_rejected")
    );
    rig.send(request(&rig, &id, "TRY-AGAIN"));
    assert!(rig.failure().is_none());
    assert_eq!(
        rig.store().approval(&approval.id).unwrap().status,
        ApprovalStatus::Rejected
    );
    assert_eq!(rig.node(&id, "gate").status, NodeStatus::AwaitingApproval);
    assert_eq!(rig.fake.launched(), ["plan", "plan"]);
}

#[test]
fn plan_revisions_select_a_target_preserve_independent_branches_and_refuse_effects() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![plan("A", 0.0)]);
    rig.fake
        .script("b", vec![plan("B", 0.0), plan("B-REVISED", 0.0)]);
    let id = rig.start(
        vec![
            agent("a", &p, &[]),
            agent("b", &p, &[]),
            agent("independent", &p, &[]),
            plain("gate", NodeKind::HumanApproval, &["a", "b"]),
        ],
        vec![],
    );
    assert_eq!(revision::targets(&rig.run(&id), "gate"), ["a", "b"]);
    rig.send(Command::RequestChanges {
        run: id.clone(),
        node: "gate".into(),
        round: 0,
        target: "b".into(),
        text: "Change B".into(),
    });
    assert_eq!(prompts_of(&rig, "a").len(), 1);
    assert_eq!(prompts_of(&rig, "independent").len(), 1);
    assert_eq!(prompts_of(&rig, "b").len(), 2);

    let mut run = rig.run(&id);
    run.flow
        .nodes
        .iter_mut()
        .find(|n| n.id == "b")
        .unwrap()
        .spawn
        .policy = SpawnPolicy::PerPlanItem;
    assert_eq!(
        revision::targets(&run, "gate"),
        ["a"],
        "per-item instances never receive sibling reports"
    );
    run.flow
        .nodes
        .iter_mut()
        .find(|n| n.id == "b")
        .unwrap()
        .spawn
        .policy = SpawnPolicy::Fixed;
    let mut effect = plain("ship", NodeKind::SourceControl, &["b"]);
    effect.profile_id = None;
    run.flow.nodes.push(effect);
    run.nodes.push(NodeState::new("ship"));
    for status in [NodeStatus::Skipped, NodeStatus::AwaitingApproval] {
        run.nodes.last_mut().unwrap().status = status;
        assert_eq!(
            revision::targets(&run, "gate"),
            ["a", "b"],
            "an effect that never started: {status:?}"
        );
    }
    let state = run.nodes.last_mut().unwrap();
    state.status = NodeStatus::Succeeded;
    state.launched = 1;
    assert_eq!(revision::targets(&run, "gate"), ["a"]);
    let mut json = serde_json::to_value(&run).unwrap();
    json.as_object_mut().unwrap().remove("plan_revisions");
    let restored: Run = serde_json::from_value(json).unwrap();
    assert!(
        restored.plan_revisions.is_empty(),
        "existing persisted runs remain readable"
    );
}

#[test]
fn plan_revisions_keep_feedback_through_planner_failure_retry_and_bound_history() {
    let mut rig = Rig::new();
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: Some(50),
            ..Budget::default()
        })
        .unwrap();
    let id = start(&mut rig);
    rig.fake.script(
        "plan",
        vec![Step::Fail("invalid_report"), plan("FIXED", 0.0)],
    );
    rig.send(request(&rig, &id, "KEEP-ME"));
    assert_eq!(rig.node(&id, "plan").status, NodeStatus::Blocked);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "plan".into(),
    });
    assert!(prompts_of(&rig, "plan").last().unwrap().contains("KEEP-ME"));
    rig.fake
        .script("plan", (0..10).map(|_| plan("NEXT", 0.0)).collect());
    for n in 0..10 {
        rig.send(request(&rig, &id, &format!("REVISION-{n}")));
    }
    assert_eq!(rig.run(&id).plan_revisions.len(), MAX_REWORK_NOTES);
    assert_eq!(
        rig.run(&id).plan_revisions.last().unwrap().feedback,
        "REVISION-9"
    );
}

#[test]
fn plan_revisions_require_start_approval_again_in_manual_mode() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake
        .script("plan", vec![plan("PLAN", 0.0), plan("REVISED", 0.0)]);
    let id = rig.start_with(
        vec![
            agent("plan", &p, &[]),
            plain("gate", NodeKind::HumanApproval, &["plan"]),
        ],
        vec![],
        FlowSettings {
            mode: FlowMode::Manual,
            ..FlowSettings::default()
        },
    );
    rig.send(Command::Approve(pending(&rig, &id).id));
    rig.send(request(&rig, &id, "Revise"));
    assert_eq!(rig.fake.launched(), ["plan"]);
    assert_eq!(pending(&rig, &id).action, ApprovalAction::StartNode);
    rig.send(Command::Approve(pending(&rig, &id).id));
    assert_eq!(rig.fake.launched(), ["plan", "plan"]);
    assert_eq!(pending(&rig, &id).action, ApprovalAction::Gate);
}

#[test]
fn plan_revisions_recompute_fanout_from_the_revised_plan() {
    let mut rig = Rig::new();
    let mut input = agent_input("Planner", "planner");
    input.output_schema = report::PLAN.into();
    let p = rig.store().create_agent(input).unwrap().id;
    let report = |title: &str| {
        serde_json::json!({
            "version": report::PLAN, "summary": title,
            "items": [{ "title": title, "description": "Implement", "paths": [] }]
        })
        .to_string()
    };
    rig.fake.script(
        "plan",
        vec![plan(&report("FIRST"), 0.0), plan(&report("SECOND"), 0.0)],
    );
    let id = rig.start(
        vec![
            agent("plan", &p, &[]),
            plain("fan", NodeKind::DynamicFanout, &["plan"]),
            plain("gate", NodeKind::HumanApproval, &["fan"]),
        ],
        vec![],
    );
    assert_eq!(rig.node(&id, "fan").items[0].title, "FIRST");
    let before = rig.node(&id, "fan").round;
    rig.send(request(&rig, &id, "Revise the item"));
    assert!(rig.failure().is_none());
    assert_eq!(rig.node(&id, "fan").items[0].title, "SECOND");
    assert!(rig.node(&id, "fan").round > before);
    assert_eq!(rig.node(&id, "gate").status, NodeStatus::AwaitingApproval);
}

#[test]
fn plan_revisions_keep_the_answers_the_operator_gave_the_planner() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    let p = rig.store().create_agent(input).unwrap().id;
    rig.fake.script(
        "plan",
        vec![
            questions::asks("Which database?"),
            plan("FIRST-PLAN", 0.0),
            plan("SECOND-PLAN", 0.0),
        ],
    );
    let id = rig.start(
        vec![
            agent("plan", &p, &[]),
            plain("gate", NodeKind::HumanApproval, &["plan"]),
        ],
        vec![],
    );
    rig.send(questions::answer(&rig, &id, "plan", "USE-SQLITE"));
    rig.send(request(&rig, &id, "Add tests"));
    assert!(rig.failure().is_none());
    let prompt = prompts_of(&rig, "plan").pop().unwrap();
    assert!(prompt.contains("Add tests") && prompt.contains("USE-SQLITE"));
}

#[test]
fn plan_revisions_revise_the_latest_result_when_the_planner_starts_again() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script(
        "plan",
        vec![
            plan("FIRST-PLAN", 0.0),
            plan("SECOND-PLAN", 0.0),
            plan("THIRD-PLAN", 0.0),
        ],
    );
    rig.fake.script(
        "review",
        vec![
            asking(&[("src/a.rs", "FINDING")]),
            verdict(Verdict::Approved),
        ],
    );
    let id = rig.start(
        vec![
            agent("plan", &p, &[]),
            plain("gate", NodeKind::HumanApproval, &["plan"]),
            agent("review", &p, &["gate"]),
        ],
        vec![rework("review", "plan", 2)],
    );
    rig.send(request(&rig, &id, "Add tests"));
    rig.send(Command::Approve(pending(&rig, &id).id));
    let prompt = prompts_of(&rig, "plan").pop().unwrap();
    assert_eq!(prompts_of(&rig, "plan").len(), 3);
    assert!(prompt.contains("SECOND-PLAN"), "the approved plan");
    assert!(
        !prompt.contains("FIRST-PLAN"),
        "the plan that was sent back"
    );
}
