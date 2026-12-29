//! Tests for split SourceControl (`PublishPr` / `WaitCiAndMerge` / `Full`),
//! GitHub CI polling (`CiWait`), incremental rework on `run.branch`, safe base-branch
//! synchronization (`BaseSync`), and the autonomous PR+CI template.

use super::*;
use crate::defaults::template_autonomous_pr_ci;

fn plan_report(title: &str) -> AgentResult {
    AgentResult {
        report: Some(
            serde_json::json!({
                "version": report::PLAN,
                "summary": "Plan",
                "items": [{
                    "title": title,
                    "description": "Implement feature",
                    "paths": ["src/lib.rs"]
                }]
            })
            .to_string(),
        ),
        ..AgentResult::default()
    }
}

fn worker_report(summary: &str) -> AgentResult {
    AgentResult {
        report: Some(
            serde_json::json!({
                "version": report::WORKER,
                "summary": summary,
                "changed_paths": ["src/lib.rs"],
                "notes": ""
            })
            .to_string(),
        ),
        ..AgentResult::default()
    }
}

fn review_report(v: Verdict, findings: &[(&str, &str)]) -> AgentResult {
    let list: Vec<_> = findings
        .iter()
        .map(|(path, message)| serde_json::json!({ "path": path, "message": message }))
        .collect();
    AgentResult {
        verdict: Some(v),
        report: Some(
            serde_json::json!({
                "version": report::REVIEW,
                "verdict": match v {
                    Verdict::Approved => "approved",
                    Verdict::ChangesRequested => "changes_requested",
                },
                "findings": list
            })
            .to_string(),
        ),
        ..AgentResult::default()
    }
}

fn seed_autonomous_agents(store: &Store) -> Vec<AgentProfile> {
    let mut planner = agent_input("Planner", "planner");
    planner.output_schema = report::PLAN.into();
    let planner = store.create_agent(planner).unwrap();

    let mut builder = agent_input("Builder", "worker");
    builder.permissions.filesystem.write = true;
    builder.limits.max_instances = 4;
    builder.output_schema = report::WORKER.into();
    let builder = store.create_agent(builder).unwrap();

    let mut reviewer = agent_input("Reviewer", "reviewer");
    reviewer.output_schema = report::REVIEW.into();
    let reviewer = store.create_agent(reviewer).unwrap();

    vec![planner, builder, reviewer]
}

#[test]
fn autonomous_pr_ci_template_runs_review_rework_ci_rework_merge_and_base_sync() {
    let mut rig = Rig::new();
    let agents = seed_autonomous_agents(rig.store());
    let mut flow = template_autonomous_pr_ci(&agents);
    // Avoid sleeping in unit tests by polling without delay.
    for node in &mut flow.nodes {
        if node.id == "ci_merge" {
            node.config.ci_poll_seconds = 0;
        }
    }

    // Round 1: Plan -> Build -> Integrate -> PublishPr -> Review (changes_requested) -> rework!
    // Round 2: Build (on run.branch + review findings) -> Integrate -> PublishPr (push only!)
    //          -> Review (approved) -> ci_merge (Pending -> Failed!) -> ci_check -> rework!
    // Round 3: Build (on run.branch + CI summary) -> Integrate -> PublishPr (push only!)
    //          -> Review (approved) -> ci_merge (Pending -> Passed -> Merge -> BaseSync)
    //          -> ci_check (passed) -> Run Succeeded!
    rig.fake
        .script("plan", vec![Step::Ok(plan_report("Build feature"))]);
    rig.fake.script(
        "build",
        vec![
            Step::Ok(worker_report("round 1")),
            Step::Ok(worker_report("round 2 review fix")),
            Step::Ok(worker_report("round 3 ci fix")),
        ],
    );
    rig.fake.script(
        "review",
        vec![
            Step::Ok(review_report(
                Verdict::ChangesRequested,
                &[("src/lib.rs", "handle empty input")],
            )),
            Step::Ok(review_report(Verdict::Approved, &[])),
            Step::Ok(review_report(Verdict::Approved, &[])),
        ],
    );
    *rig.fake.vcs.pr_checks_results.lock().unwrap() = VecDeque::from([
        Ok(PrChecksStatus::Pending),
        Ok(PrChecksStatus::Failed {
            summary: "CI / cargo test: FAILURE (fail)".into(),
        }),
        Ok(PrChecksStatus::Pending),
        Ok(PrChecksStatus::Passed),
    ]);
    *rig.fake.vcs.sync_base_branch_result.lock().unwrap() = Ok(SyncOutcome::Updated);

    let id = rig.start_with(flow.nodes, flow.rework_edges, flow.settings);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(run.run_branch_created);

    // 3 pushes (round 1, round 2 review fix, round 3 CI fix), but ONLY ONE PR opened!
    let vcs = &rig.fake.vcs;
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 3);
    assert_eq!(vcs.pr_created.lock().unwrap().len(), 1);
    assert_eq!(vcs.merges.load(Ordering::SeqCst), 1);
    assert_eq!(vcs.pr_checks_calls.lock().unwrap().len(), 4);
    assert_eq!(
        *vcs.sync_calls.lock().unwrap(),
        vec!["main".to_owned()],
        "local base branch synced after merge"
    );

    // Verify incremental rework: round 1 build started from base_commit (`start == None`),
    // while round 2 & 3 builds and integrations started from `run.branch`!
    let trees = vcs.trees.lock().unwrap().clone();
    let build_trees: Vec<_> = trees.iter().filter(|t| t.name == "build-0").collect();
    assert_eq!(build_trees.len(), 3);
    assert_eq!(build_trees[0].start, None);
    assert_eq!(build_trees[1].start.as_deref(), Some(run.branch.as_str()));
    assert_eq!(build_trees[2].start.as_deref(), Some(run.branch.as_str()));

    let integrate_trees: Vec<_> = trees.iter().filter(|t| t.name == "integrate-0").collect();
    assert_eq!(integrate_trees.len(), 3);
    assert_eq!(integrate_trees[0].start, None);
    assert_eq!(
        integrate_trees[1].start.as_deref(),
        Some(run.branch.as_str())
    );
    assert_eq!(
        integrate_trees[2].start.as_deref(),
        Some(run.branch.as_str())
    );

    // Verify round 2 build received review findings and round 3 build received CI failure summary.
    let build_prompts = prompts_of(&rig, "build");
    assert_eq!(build_prompts.len(), 3);
    assert!(
        build_prompts[1].contains("src/lib.rs: handle empty input"),
        "round 2 build should receive review findings: {}",
        build_prompts[1]
    );
    assert!(
        build_prompts[2].contains("CI / cargo test: FAILURE (fail)"),
        "round 3 build should receive CI failure summary: {}",
        build_prompts[2]
    );

    // Verify key events recorded on the run.
    let kinds = rig.kinds(&id);
    assert!(kinds.contains(&EventKind::BranchPushed));
    assert!(kinds.contains(&EventKind::PullRequestOpened));
    assert!(kinds.contains(&EventKind::CiWaiting));
    assert!(kinds.contains(&EventKind::CiFailed));
    assert!(kinds.contains(&EventKind::CiPassed));
    assert!(kinds.contains(&EventKind::PullRequestMerged));
    assert!(kinds.contains(&EventKind::BaseBranchSynced));
    assert_eq!(
        detail_of(&rig, &id, EventKind::BaseBranchSynced),
        vec![Some("updated".to_owned())]
    );
    assert_eq!(rig.node(&id, "ci_merge").ci_passed, Some(true));
}

/// A step that has already opened the pull request a merging step needs.
fn published() -> FlowNode {
    let mut node = plain("merge", NodeKind::SourceControl, &["work"]);
    node.config.sc_action = SourceControlAction::PublishPr;
    node.config.skip_approval = true;
    node
}

#[test]
fn ci_wait_blocks_with_ci_failed_when_no_downstream_condition_or_rework() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
    sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
    sc.config.wait_for_ci = true;
    sc.config.merge_pr = true;
    sc.config.skip_approval = true;
    sc.config.ci_poll_seconds = 0;

    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig.fake.vcs.pr_checks_results.lock().unwrap() =
        VecDeque::from([Ok(PrChecksStatus::Failed {
            summary: "CI / lint: FAILURE (fail)".into(),
        })]);

    let id = rig.start_with(
        vec![agent("work", &w, &[]), published(), sc],
        vec![],
        automatic(),
    );
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("ci_failed"));
    assert_eq!(node.ci_passed, Some(false));
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
}

#[test]
fn ci_wait_times_out_and_can_be_cancelled() {
    // Timeout when backend clock advances past ci_timeout_minutes.
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
    sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
    sc.config.wait_for_ci = true;
    sc.config.merge_pr = true;
    sc.config.skip_approval = true;
    sc.config.ci_poll_seconds = 1;
    sc.config.ci_timeout_minutes = Some(1);

    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig.fake.vcs.pr_checks_results.lock().unwrap() =
        VecDeque::from([Ok(PrChecksStatus::Pending), Ok(PrChecksStatus::Pending)]);

    let fake_clock = rig.fake.clone();
    // Advance clock once the first poll starts waiting.
    let id = rig.prepare(
        vec![agent("work", &w, &[]), published(), sc.clone()],
        vec![],
        automatic(),
    );
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| !r.fake.vcs.pr_checks_calls.lock().unwrap().is_empty());
    fake_clock.clock.fetch_add(120, Ordering::SeqCst);
    rig.pump();
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Blocked);
    assert_eq!(rig.node(&id, "ship").failure.as_deref(), Some("ci_timeout"));

    // Without a timeout the wait goes on however long the checks stay pending.
    let mut rig3 = Rig::new();
    let w3 = writer(rig3.store());
    sc.config.ci_timeout_minutes = None;
    rig3.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig3.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig3.fake.vcs.pr_checks_results.lock().unwrap() = VecDeque::from(vec![
        Ok(PrChecksStatus::Pending),
        Ok(PrChecksStatus::Passed),
    ]);
    let nodes = vec![agent("work", &w3, &[]), published(), sc.clone()];
    let id3 = rig3.prepare(nodes, vec![], automatic());
    rig3.engine
        .handle(Msg::Command(Command::Begin(id3.clone())));
    rig3.until(|r| !r.fake.vcs.pr_checks_calls.lock().unwrap().is_empty());
    rig3.fake.clock.fetch_add(100 * 60 * 60, Ordering::SeqCst);
    rig3.pump();
    assert_eq!(rig3.node(&id3, "ship").failure, None);
    assert_eq!(rig3.node(&id3, "ship").status, NodeStatus::Succeeded);

    // Cancel while CiWait is polling stops immediately.
    let mut rig2 = Rig::new();
    let w2 = writer(rig2.store());
    rig2.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig2.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig2.fake.vcs.pr_checks_results.lock().unwrap() =
        VecDeque::from([Ok(PrChecksStatus::Pending), Ok(PrChecksStatus::Pending)]);
    let id2 = rig2.prepare(
        vec![agent("work", &w2, &[]), published(), sc],
        vec![],
        automatic(),
    );
    rig2.engine
        .handle(Msg::Command(Command::Begin(id2.clone())));
    rig2.until(|r| !r.fake.vcs.pr_checks_calls.lock().unwrap().is_empty());
    rig2.send(Command::Cancel(id2.clone()));
    assert_eq!(rig2.run(&id2).status, RunStatus::Cancelled);
}

#[test]
fn base_sync_warnings_never_fail_a_merged_pr() {
    for (outcome, expected_detail) in [
        (Ok(SyncOutcome::SkippedDirty), "base_sync_skipped_dirty"),
        (Ok(SyncOutcome::SkippedDiverged), "base_sync_diverged"),
        (Ok(SyncOutcome::SkippedDetached), "base_sync_detached"),
        (Err("remote_failed"), "remote_failed"),
    ] {
        let mut rig = Rig::new();
        let w = writer(rig.store());
        let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
        sc.config.sc_action = SourceControlAction::Full;
        sc.config.wait_for_ci = true;
        sc.config.merge_pr = true;
        sc.config.update_base_branch = true;
        sc.config.skip_approval = true;
        sc.config.ci_poll_seconds = 0;

        *rig.fake.vcs.pr_checks_results.lock().unwrap() =
            VecDeque::from([Ok(PrChecksStatus::Passed)]);
        *rig.fake.vcs.sync_base_branch_result.lock().unwrap() = outcome;

        let id = rig.start_with(
            vec![
                agent("work", &w, &[]),
                plain("merge", NodeKind::Integration, &["work"]),
                sc,
            ],
            vec![],
            automatic(),
        );
        assert_eq!(
            rig.run(&id).status,
            RunStatus::Succeeded,
            "merged PR must succeed even when base sync returns {outcome:?}"
        );
        assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 1);
        assert_eq!(
            detail_of(&rig, &id, EventKind::Warning),
            vec![Some(expected_detail.to_owned())]
        );
    }
}

#[test]
fn ci_wait_tolerates_initial_no_checks_then_succeeds_when_checks_appear() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
    sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
    sc.config.wait_for_ci = true;
    sc.config.merge_pr = true;
    sc.config.skip_approval = true;
    sc.config.ci_poll_seconds = 0;

    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig.fake.vcs.pr_checks_results.lock().unwrap() = VecDeque::from([
        Ok(PrChecksStatus::NoChecks),
        Ok(PrChecksStatus::NoChecks),
        Ok(PrChecksStatus::Pending),
        Ok(PrChecksStatus::Passed),
    ]);

    let id = rig.start_with(
        vec![agent("work", &w, &[]), published(), sc],
        vec![],
        automatic(),
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.node(&id, "ship").ci_passed, Some(true));
    assert_eq!(rig.fake.vcs.pr_checks_calls.lock().unwrap().len(), 4);
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 1);
}

#[test]
fn ci_wait_fails_closed_when_no_checks_persist_past_grace_period() {
    // Even with ci_timeout_minutes unset, persistent NoChecks fails closed once grace expires.
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
    sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
    sc.config.wait_for_ci = true;
    sc.config.merge_pr = true;
    sc.config.skip_approval = true;
    sc.config.ci_poll_seconds = 1;
    sc.config.ci_timeout_minutes = None;

    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig.fake.vcs.pr_checks_results.lock().unwrap() =
        VecDeque::from([Ok(PrChecksStatus::NoChecks), Ok(PrChecksStatus::NoChecks)]);

    let fake_clock = rig.fake.clone();
    let id = rig.prepare(
        vec![agent("work", &w, &[]), published(), sc],
        vec![],
        automatic(),
    );
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| !r.fake.vcs.pr_checks_calls.lock().unwrap().is_empty());
    fake_clock.clock.fetch_add(65, Ordering::SeqCst);
    rig.pump();

    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Blocked);
    assert_eq!(
        rig.node(&id, "ship").failure.as_deref(),
        Some("ci_check_failed")
    );
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
}

#[test]
fn ci_wait_fails_closed_immediately_when_checks_disappear_after_pending() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
    sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
    sc.config.wait_for_ci = true;
    sc.config.merge_pr = true;
    sc.config.skip_approval = true;
    sc.config.ci_poll_seconds = 0;
    sc.config.ci_timeout_minutes = None;

    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    *rig.fake.vcs.pr_checks_results.lock().unwrap() = VecDeque::from([
        Ok(PrChecksStatus::Pending),
        Ok(PrChecksStatus::NoChecks),
        Ok(PrChecksStatus::Passed),
    ]);

    let id = rig.start_with(
        vec![agent("work", &w, &[]), published(), sc],
        vec![],
        automatic(),
    );
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Blocked);
    assert_eq!(
        rig.node(&id, "ship").failure.as_deref(),
        Some("ci_check_failed")
    );
    assert_eq!(rig.fake.vcs.pr_checks_calls.lock().unwrap().len(), 2);
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
}

#[test]
fn ci_wait_no_checks_grace_period_is_capped_with_ci_timeout_minutes() {
    // Even with a longer ci_timeout_minutes, persistent NoChecks fails closed at the 60s grace cap.
    for timeout_minutes in [1u32, 10u32] {
        let mut rig = Rig::new();
        let w = writer(rig.store());
        let mut sc = plain("ship", NodeKind::SourceControl, &["merge"]);
        sc.config.sc_action = SourceControlAction::WaitCiAndMerge;
        sc.config.wait_for_ci = true;
        sc.config.merge_pr = true;
        sc.config.skip_approval = true;
        sc.config.ci_poll_seconds = 1;
        sc.config.ci_timeout_minutes = Some(timeout_minutes);

        rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
        rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
        *rig.fake.vcs.pr_checks_results.lock().unwrap() =
            VecDeque::from([Ok(PrChecksStatus::NoChecks), Ok(PrChecksStatus::NoChecks)]);

        let fake_clock = rig.fake.clone();
        let id = rig.prepare(
            vec![agent("work", &w, &[]), published(), sc],
            vec![],
            automatic(),
        );
        rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
        rig.until(|r| !r.fake.vcs.pr_checks_calls.lock().unwrap().is_empty());
        fake_clock.clock.fetch_add(60, Ordering::SeqCst);
        rig.pump();

        assert_eq!(rig.node(&id, "ship").status, NodeStatus::Blocked);
        assert_eq!(
            rig.node(&id, "ship").failure.as_deref(),
            Some("ci_check_failed"),
            "timeout_minutes={timeout_minutes} must fail closed with ci_check_failed at 60s"
        );
        assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
    }
}
