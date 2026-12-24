//! A step that starts on the first of its connections: who wins, what is stopped and what
//! the steps after it see.

use super::approvals::pending;
use super::bloco_a::RootedFake;
use super::loops::looped;
use super::vcs::{automatic, writer};
use super::*;
use crate::run::report;

fn first(mut node: FlowNode) -> FlowNode {
    node.start_when = StartWhen::First;
    node
}

fn gate(id: &str, deps: &[&str]) -> FlowNode {
    plain(id, NodeKind::HumanApproval, deps)
}

/// Starts without waiting for every agent: some only end when they are told to.
fn begin(rig: &mut Rig, nodes: Vec<FlowNode>, edges: Vec<ReworkEdge>) -> String {
    let id = rig.prepare(nodes, edges, automatic());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    id
}

/// Waits until the step has this status.
fn reaches(rig: &mut Rig, id: &str, node: &str, status: NodeStatus) {
    rig.until(|r| r.node(id, node).status == status);
}

fn approve(rig: &mut Rig, id: &str) {
    let approval = pending(rig, id);
    rig.send(Command::Approve(approval.id));
}

#[track_caller]
fn lost(rig: &Rig, id: &str, nodes: &[&str]) {
    for node in nodes {
        let state = rig.node(id, node);
        assert_eq!(state.status, NodeStatus::Skipped, "{node}");
        assert_eq!(state.skip_reason.as_deref(), Some("other_first"), "{node}");
    }
}

#[track_caller]
fn succeeded(rig: &Rig, id: &str) {
    let run = rig.run(id);
    let states: Vec<_> = run
        .nodes
        .iter()
        .map(|n| (&n.node_id, n.status, &n.failure))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{states:?}");
}

fn merged(rig: &Rig, id: &str, step: &str) -> Vec<String> {
    let prefix = format!("saio/{id}/");
    let tree = rig.fake.vcs.tree(&format!("{step}-0"));
    let names = tree.merge.iter().map(|b| b.trim_start_matches(&prefix));
    names.map(str::to_owned).collect()
}

fn times(rig: &Rig, node: &str) -> usize {
    rig.fake.launched().iter().filter(|n| *n == node).count()
}

#[test]
fn the_first_to_succeed_wins_and_the_other_is_stopped_and_charged() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("slow", vec![Step::HangSpent(2.0, 50)]);
    let nodes = vec![
        agent("slow", &w, &[]),
        agent("quick", &w, &[]),
        first(agent("after", &w, &["slow", "quick"])),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    succeeded(&rig, &id);
    lost(&rig, &id, &["slow"]);
    assert_eq!(rig.node(&id, "after").winner.as_deref(), Some("quick"));
    assert_eq!(merged(&rig, &id, "after"), ["quick-0"]);
    assert_eq!(rig.run(&id).totals.cost_usd, 2.0);
    assert_eq!(rig.run(&id).totals.tokens, 50);
}

#[test]
fn a_failed_competitor_does_not_hold_the_step_back() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("bad", vec![Step::Fail("client_failed")]);
    let nodes = vec![
        agent("bad", &w, &[]),
        gate("good", &[]),
        first(agent("after", &w, &["bad", "good"])),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.node(&id, "bad").status, NodeStatus::Blocked);
    approve(&mut rig, &id);
    succeeded(&rig, &id);
    lost(&rig, &id, &["bad"]);
}

#[test]
fn an_ifs_other_path_never_wins_and_does_not_leave_the_step_out() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut route = plain("route", NodeKind::Condition, &[]);
    let branch = |when: &str, target: &str| ConditionBranch {
        label: when.into(),
        when: when.into(),
        target: target.into(),
        max_loops: None,
    };
    route.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::Expression,
        criteria: String::new(),
        expression: "true".into(),
        branches: vec![branch("true", "yes"), branch("false", "after")],
    };
    let nodes = vec![
        route,
        agent("yes", &w, &["route"]),
        gate("other", &[]),
        first(agent("after", &w, &["route", "other"])),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    // The IF went elsewhere: the step waits for the other connection.
    assert_eq!(rig.node(&id, "after").status, NodeStatus::Pending);
    approve(&mut rig, &id);
    succeeded(&rig, &id);
    assert_eq!(rig.node(&id, "after").status, NodeStatus::Succeeded);
    assert_eq!(rig.node(&id, "after").winner.as_deref(), Some("other"));
}

#[test]
fn a_step_that_also_feeds_another_path_is_kept_and_never_joined_here() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let nodes = vec![
        gate("hold", &[]),
        agent("kept", &w, &["hold"]),
        agent("side", &w, &["kept"]),
        agent("quick", &w, &[]),
        first(agent("after", &w, &["kept", "quick"])),
        gate("later", &["after"]),
        agent("end", &w, &["later"]),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.node(&id, "after").status, NodeStatus::Succeeded);
    lost(&rig, &id, &[]);
    assert_eq!(rig.node(&id, "kept").status, NodeStatus::Pending);
    let hold = rig.node(&id, "hold").approval_id.unwrap();
    rig.send(Command::Approve(hold));
    assert_eq!(rig.node(&id, "kept").status, NodeStatus::Succeeded);
    approve(&mut rig, &id);
    succeeded(&rig, &id);
    // It succeeded after it lost: still not part of what follows the race.
    assert_eq!(merged(&rig, &id, "end"), ["quick-0", "after-0"]);
}

#[test]
fn finished_work_of_a_losing_chain_is_not_joined() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("check", vec![Step::Hang]);
    let nodes = vec![
        agent("build", &w, &[]),
        agent("check", &w, &["build"]),
        gate("hold", &[]),
        agent("quick", &w, &["hold"]),
        first(agent("after", &w, &["check", "quick"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    rig.until(|r| r.fake.launched().contains(&"check".to_owned()));
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    succeeded(&rig, &id);
    lost(&rig, &id, &["check"]);
    assert_eq!(rig.node(&id, "build").status, NodeStatus::Succeeded);
    assert_eq!(merged(&rig, &id, "after"), ["quick-0"]);
    let briefed = rig.fake.briefed.lock().unwrap();
    assert!(!briefed.last().unwrap().1.contains("Step: build"));
}

#[test]
fn a_ready_step_waits_for_the_slot_of_a_stopped_agent_instead_of_stalling() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("slow", vec![Step::Hang]);
    let nodes = vec![
        agent("slow", &w, &[]),
        gate("hold", &[]),
        first(agent("after", &w, &["slow", "hold"])),
    ];
    let settings = FlowSettings {
        max_concurrency: 1,
        ..automatic()
    };
    let id = rig.prepare(nodes, vec![], settings);
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| r.fake.started() == 1);
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    assert_eq!(rig.run(&id).status, RunStatus::Running);
    rig.tick();
    succeeded(&rig, &id);
}

#[test]
fn a_shared_ancestor_of_two_races_is_stopped_only_when_both_are_lost() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("shared", vec![Step::Hang]);
    let nodes = vec![
        agent("shared", &w, &[]),
        agent("a", &w, &[]),
        gate("b", &[]),
        first(agent("one", &w, &["shared", "a"])),
        first(agent("two", &w, &["shared", "b"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    reaches(&mut rig, &id, "one", NodeStatus::Succeeded);
    assert_eq!(rig.node(&id, "shared").status, NodeStatus::Running);
    let b = pending(&rig, &id);
    rig.send(Command::Approve(b.id));
    succeeded(&rig, &id);
    lost(&rig, &id, &["shared"]);
}

#[test]
fn a_losing_loop_is_stopped_with_what_it_repeats() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut planner = agent_input("Pia Planner", "planner");
    planner.output_schema = report::PLAN.into();
    let p = rig.store().create_agent(planner).unwrap().id;
    let plan = serde_json::json!({"version": report::PLAN, "summary": "s",
        "items": [{"title": "t", "description": "d", "paths": []}]});
    rig.fake.script("plan", vec![reporting(&plan.to_string())]);
    rig.fake.script("build", vec![Step::Hang]);
    let nodes = vec![
        agent("plan", &p, &[]),
        looped(&["plan"], "{{plan.items}}", "build"),
        agent("build", &w, &["loop"]),
        gate("hold", &[]),
        first(agent("after", &w, &["loop", "hold"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    rig.until(|r| r.fake.launched().contains(&"build".to_owned()));
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    succeeded(&rig, &id);
    lost(&rig, &id, &["loop", "build"]);
    assert!(merged(&rig, &id, "after").is_empty());
}

#[test]
fn each_item_of_a_loop_has_its_own_winner() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut planner = agent_input("Pia Planner", "planner");
    planner.output_schema = report::PLAN.into();
    let p = rig.store().create_agent(planner).unwrap().id;
    let item = |t: &str| serde_json::json!({"title": t, "description": "d", "paths": []});
    let plan = serde_json::json!({"version": report::PLAN, "summary": "s",
        "items": [item("x"), item("y")]});
    rig.fake.script("plan", vec![reporting(&plan.to_string())]);
    rig.fake.script("a", vec![ok(), Step::Hang]);
    rig.fake.script("b", vec![Step::Hang, ok()]);
    let nodes = vec![
        agent("plan", &p, &[]),
        looped(&["plan"], "{{plan.items}}", "start"),
        plain("start", NodeKind::Join, &["loop"]),
        agent("a", &w, &["start"]),
        agent("b", &w, &["start"]),
        first(agent("after", &w, &["a", "b"])),
        agent("end", &w, &["loop"]),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    succeeded(&rig, &id);
    assert_eq!(times(&rig, "after"), 2);
    assert_eq!(rig.node(&id, "after").winner.as_deref(), Some("b"));
    lost(&rig, &id, &["a"]);
    // What each item's winner did is there when the loop is done.
    let end = merged(&rig, &id, "end");
    for branch in ["a-0", "b-0", "after-0"] {
        assert!(end.contains(&branch.to_owned()), "{end:?}");
    }
}

#[test]
fn a_rework_above_the_race_runs_it_again() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("slow", vec![Step::Hang, Step::Hang]);
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let nodes = vec![
        agent("root", &w, &[]),
        agent("slow", &w, &["root"]),
        agent("quick", &w, &["root"]),
        first(agent("after", &w, &["slow", "quick"])),
        agent("review", &w, &["after"]),
    ];
    let id = rig.start_with(nodes, vec![rework("review", "root", 1)], automatic());
    succeeded(&rig, &id);
    assert_eq!(times(&rig, "quick"), 2);
    lost(&rig, &id, &["slow"]);
}

#[test]
fn a_reworked_winner_is_waited_for_not_replaced() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let nodes = vec![
        agent("quick", &w, &[]),
        gate("hold", &[]),
        agent("kept", &w, &["hold"]),
        agent("side", &w, &["kept"]),
        first(agent("after", &w, &["quick", "kept"])),
        gate("check", &["after"]),
        agent("review", &w, &["check"]),
    ];
    let id = rig.start_with(nodes, vec![rework("review", "quick", 1)], automatic());
    let hold = rig.node(&id, "hold").approval_id.unwrap();
    rig.send(Command::Approve(hold));
    assert_eq!(rig.node(&id, "kept").status, NodeStatus::Succeeded);
    let check = rig.node(&id, "check").approval_id.unwrap();
    rig.send(Command::Approve(check));
    assert_eq!(rig.node(&id, "after").winner.as_deref(), Some("quick"));
    assert_eq!(times(&rig, "quick"), 2);
    let order = rig.fake.launched();
    let at = |name: &str| order.iter().rposition(|n| n == name).unwrap();
    assert!(at("after") > at("quick"), "{order:?}");
    approve(&mut rig, &id);
    succeeded(&rig, &id);
}

#[test]
fn a_losing_join_leaves_the_run_branch_to_the_winner() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("check", vec![Step::Hang]);
    let nodes = vec![
        agent("build", &w, &[]),
        plain("join", NodeKind::Integration, &["build"]),
        agent("check", &w, &["join"]),
        gate("hold", &[]),
        agent("quick", &w, &["hold"]),
        first(agent("after", &w, &["check", "quick"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    rig.until(|r| r.fake.launched().contains(&"check".to_owned()));
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    succeeded(&rig, &id);
    assert!(!rig.run(&id).run_branch_created);
    let tree = rig.fake.vcs.tree("after-0");
    assert_eq!(tree.start, None);
    assert_eq!(merged(&rig, &id, "after"), ["quick-0"]);
}

#[test]
fn an_action_that_lost_and_ended_anyway_is_recorded() {
    let root = Scratch::new("late-action");
    let mut rig = Rig::new();
    // A command needs a project folder to run in.
    let (tx, inbox) = mpsc::channel();
    let backend = Arc::new(RootedFake {
        inner: rig.fake.clone(),
        root: root.0.clone(),
    });
    let (notice_tx, _notices) = mpsc::channel();
    rig.engine = Engine::new(memory(), backend, tx.clone(), notice_tx);
    rig.inbox = inbox;
    let w = writer(rig.store());
    let mut call = plain("call", NodeKind::Command, &[]);
    call.config.command.program = "cargo".into();
    let nodes = vec![
        call,
        gate("hold", &[]),
        first(agent("after", &w, &["call", "hold"])),
    ];
    let id = rig.prepare(nodes, vec![], automatic());
    // The command's result stays in the inbox until the other connection has won.
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    let ended = rig.inbox.recv_timeout(Duration::from_secs(60)).unwrap();
    tx.send(ended).unwrap();
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    rig.pump();
    lost(&rig, &id, &["call"]);
    let effects = rig.run(&id).effects;
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].status, EffectStatus::Succeeded);
    assert!(rig.kinds(&id).contains(&EventKind::Warning));
}

#[test]
fn a_command_step_without_a_timeout_gets_no_deadline() {
    let root = Scratch::new("command-unlimited");
    let mut rig = Rig::new();
    let (tx, inbox) = mpsc::channel();
    let backend = Arc::new(RootedFake {
        inner: rig.fake.clone(),
        root: root.0.clone(),
    });
    let (notice_tx, _notices) = mpsc::channel();
    rig.engine = Engine::new(memory(), backend, tx, notice_tx);
    rig.inbox = inbox;
    let mut call = plain("call", NodeKind::Command, &[]);
    call.config.command.program = "cargo".into();
    let id = rig.prepare(vec![call], vec![], automatic());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    let ended = rig.inbox.recv_timeout(Duration::from_secs(60)).unwrap();
    // However late the result arrives, the watchdog has nothing to expire.
    rig.fake.clock.store(1_000_000, Ordering::SeqCst);
    rig.engine.handle(Msg::Tick);
    assert_eq!(rig.node(&id, "call").status, NodeStatus::Running);
    rig.engine.handle(ended);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let actions = rig.fake.actions.lock().unwrap();
    assert!(matches!(
        &actions[..],
        [nodes::ActionJob::Command {
            timeout_seconds: None,
            ..
        }]
    ));
}

#[test]
fn flows_and_runs_stored_without_the_new_fields_load_as_before() {
    let mut flow = serde_json::to_value(FlowNode::new("a", NodeKind::Agent)).unwrap();
    flow.as_object_mut().unwrap().remove("start_when");
    let loaded: FlowNode = serde_json::from_value(flow).unwrap();
    assert_eq!(loaded.start_when, StartWhen::All);
    let state = serde_json::to_value(NodeState::new("a")).unwrap();
    assert!(state.get("winner").is_none());
    let loaded: NodeState = serde_json::from_value(state).unwrap();
    assert_eq!(loaded.winner, None);
}

/// A source control step that pushes, and so waits for the operator before it does.
fn pushing(id: &str, deps: &[&str]) -> FlowNode {
    let mut node = plain(id, NodeKind::SourceControl, deps);
    node.config.sc_action = SourceControlAction::Push;
    node
}

#[track_caller]
fn warned(rig: &Rig, id: &str) -> bool {
    let events = rig.store().events(id).unwrap();
    events
        .iter()
        .any(|e| e.detail.as_deref() == Some("loser_on_run_branch"))
}

#[test]
fn a_losing_step_that_joined_and_waits_to_push_leaves_the_run_branch() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let nodes = vec![
        agent("build", &w, &[]),
        pushing("ship", &["build"]),
        gate("hold", &[]),
        agent("quick", &w, &["hold"]),
        first(agent("after", &w, &["ship", "quick"])),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::AwaitingApproval);
    assert!(rig.run(&id).run_branch_created);
    let hold = rig.node(&id, "hold").approval_id.unwrap();
    rig.send(Command::Approve(hold));
    succeeded(&rig, &id);
    lost(&rig, &id, &["ship"]);
    assert!(!rig.run(&id).run_branch_created);
    assert_eq!(rig.fake.vcs.tree("after-0").start, None);
    assert!(!warned(&rig, &id));
}

#[test]
fn a_kept_step_waiting_to_push_keeps_the_run_branch_from_a_lost_join() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script("check", vec![Step::Hang]);
    let nodes = vec![
        agent("base", &w, &[]),
        pushing("ship", &["base"]),
        agent("build", &w, &[]),
        plain("join", NodeKind::Integration, &["build"]),
        agent("check", &w, &["join"]),
        gate("hold", &[]),
        agent("quick", &w, &["hold"]),
        first(agent("after", &w, &["check", "quick"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    rig.until(|r| {
        r.fake.launched().contains(&"check".to_owned())
            && r.node(&id, "ship").status == NodeStatus::AwaitingApproval
    });
    let hold = rig.node(&id, "hold").approval_id.unwrap();
    rig.send(Command::Approve(hold));
    lost(&rig, &id, &["check"]);
    assert!(rig.run(&id).run_branch_created);
    assert!(warned(&rig, &id));
}

#[test]
fn a_join_repeated_by_a_losing_loop_leaves_the_run_branch() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut planner = agent_input("Pia Planner", "planner");
    planner.output_schema = report::PLAN.into();
    let p = rig.store().create_agent(planner).unwrap().id;
    let item = |t: &str| serde_json::json!({"title": t, "description": "d", "paths": []});
    let plan = serde_json::json!({"version": report::PLAN, "summary": "s",
        "items": [item("x"), item("y")]});
    rig.fake.script("plan", vec![reporting(&plan.to_string())]);
    rig.fake.script("build", vec![ok(), Step::Hang]);
    let nodes = vec![
        agent("plan", &p, &[]),
        looped(&["plan"], "{{plan.items}}", "build"),
        agent("build", &w, &["loop"]),
        plain("join", NodeKind::Integration, &["build"]),
        gate("hold", &[]),
        first(agent("after", &w, &["loop", "hold"])),
    ];
    let id = begin(&mut rig, nodes, vec![]);
    rig.until(|r| times(r, "build") == 2);
    assert!(rig.run(&id).run_branch_created);
    let hold = pending(&rig, &id);
    rig.send(Command::Approve(hold.id));
    succeeded(&rig, &id);
    lost(&rig, &id, &["loop", "build"]);
    assert!(!rig.run(&id).run_branch_created);
    assert!(merged(&rig, &id, "after").is_empty());
}

#[test]
fn reworking_the_step_itself_does_not_change_sides() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    // `kept` comes first in flow order, and succeeds only after `quick` won.
    let nodes = vec![
        gate("hold", &[]),
        agent("kept", &w, &["hold"]),
        agent("side", &w, &["kept"]),
        agent("quick", &w, &[]),
        first(agent("after", &w, &["kept", "quick"])),
        gate("check", &["after"]),
        agent("review", &w, &["check"]),
    ];
    let id = rig.start_with(nodes, vec![rework("review", "after", 1)], automatic());
    for node in ["hold", "check"] {
        let approval = rig.node(&id, node).approval_id.unwrap();
        rig.send(Command::Approve(approval));
    }
    assert_eq!(times(&rig, "after"), 2);
    assert_eq!(rig.node(&id, "after").winner.as_deref(), Some("quick"));
}

#[test]
fn a_condition_after_a_race_reads_the_winner() {
    for rule in [ConditionRule::ReviewApproved, ConditionRule::ChecksPassed] {
        let mut rig = Rig::new();
        let mut reviewer = agent_input("Rita Reviewer", "reviewer");
        reviewer.output_schema = report::REVIEW.into();
        let r = rig.store().create_agent(reviewer).unwrap().id;
        let w = writer(rig.store());
        let source = |id: &str, deps: &[&str]| match rule {
            ConditionRule::ReviewApproved => agent(id, &r, deps),
            _ => {
                let mut node = plain(id, NodeKind::TestPipeline, deps);
                node.config.commands = vec!["cargo test".into()];
                node
            }
        };
        let approval = serde_json::json!({"version": report::REVIEW, "verdict": "approved",
            "findings": []});
        rig.fake.script(
            "won",
            vec![Step::Ok(AgentResult {
                verdict: Some(Verdict::Approved),
                report: Some(approval.to_string()),
                ..AgentResult::default()
            })],
        );
        let mut route = first(plain("route", NodeKind::Condition, &["lose", "won"]));
        route.config.condition = ConditionConfig {
            mode: ConditionMode::Rule,
            rule,
            criteria: String::new(),
            expression: String::new(),
            branches: vec![],
        };
        for (when, target) in match rule {
            ConditionRule::ReviewApproved => [("approved", "yes"), ("changes_requested", "no")],
            _ => [("passed", "yes"), ("failed", "no")],
        } {
            route.config.condition.branches.push(ConditionBranch {
                label: when.into(),
                when: when.into(),
                target: target.into(),
                max_loops: None,
            });
        }
        let passed = report::TestReport::new(Vec::new(), 0);
        rig.fake.script_test_results(
            "won",
            vec![Ok(TestResult {
                passed: true,
                report: Some(serde_json::to_string(&passed).unwrap()),
            })],
        );
        // `lose` is behind a gate nobody opens, so the second in flow order wins.
        let nodes = vec![
            gate("hold", &[]),
            source("lose", &["hold"]),
            source("won", &[]),
            route,
            agent("yes", &w, &["route"]),
            agent("no", &w, &["route"]),
        ];
        let id = rig.start_with(nodes, vec![], automatic());
        succeeded(&rig, &id);
        assert_eq!(rig.node(&id, "yes").status, NodeStatus::Succeeded);
    }
}
