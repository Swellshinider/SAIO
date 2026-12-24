//! The `Loop` step on the fake backend: one pass per item, in order.

use super::conditions::reviewer;
use super::*;
use crate::run::report;

fn planner(store: &Store) -> String {
    let mut input = agent_input("Pia Planner", "planner");
    input.output_schema = report::PLAN.into();
    store.create_agent(input).unwrap().id
}

fn plan_of(titles: &[&str]) -> String {
    let items: Vec<_> = titles
        .iter()
        .map(|t| serde_json::json!({"title": t, "description": format!("do {t}"), "paths": []}))
        .collect();
    serde_json::json!({"version": report::PLAN, "summary": "WHOLE-PLAN", "items": items})
        .to_string()
}

pub(super) fn looped(deps: &[&str], items: &str, target: &str) -> FlowNode {
    let mut node = plain("loop", NodeKind::Loop, deps);
    node.config.loop_cfg.items_expr = items.into();
    node.config.loop_cfg.target_node = target.into();
    node
}

/// `plan` -> `loop` -> each: `build` -> `check`, after: `last`.
fn flow(rig: &Rig) -> Vec<FlowNode> {
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    vec![
        agent("plan", &p, &[]),
        looped(&["plan"], "{{plan.items}}", "build"),
        agent("build", &w, &["loop"]),
        agent("check", &w, &["build"]),
        agent("last", &w, &["loop"]),
    ]
}

fn roomy(rig: &Rig) {
    let budget = Budget {
        max_agent_runs: Some(100),
        ..Budget::default()
    };
    rig.store().save_budget(&budget).unwrap();
}

fn starts(rig: &Rig, node: &str) -> Vec<Option<String>> {
    let trees = rig.fake.vcs.trees.lock().unwrap();
    trees
        .iter()
        .filter(|t| t.name.starts_with(node))
        .map(|t| t.start.clone())
        .collect()
}

#[test]
fn each_item_runs_the_repeated_steps_in_order_and_then_the_flow_goes_on() {
    let mut rig = Rig::new();
    roomy(&rig);
    let mut nodes = flow(&rig);
    nodes[2].config.prompt_template = "Now {{loop.index}}: {{loop.item.title}}".into();
    nodes[4].config.prompt_template = "Did {{loop.count}}: {{loop.results}}".into();
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two", "three"]))]);
    rig.fake.script(
        "check",
        vec![reporting("did-1"), reporting("did-2"), reporting("did-3")],
    );
    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let order = [
        "plan", "build", "check", "build", "check", "build", "check", "last",
    ];
    assert_eq!(rig.fake.launched(), order);

    let briefed = rig.fake.briefed.lock().unwrap();
    let prompts = |node: &str| -> Vec<&String> {
        let of = briefed.iter().filter(|(id, ..)| id == node);
        of.map(|(_, prompt, _)| prompt).collect()
    };
    for (i, title) in ["one", "two", "three"].iter().enumerate() {
        let build = prompts("build")[i];
        assert!(build.contains(&format!("it is item {}", i + 1)));
        assert!(build.contains(&format!("Title: {title}")));
        assert!(build.contains(&format!("Now {}: {title}", i + 1)));
        // The whole list stays with the loop.
        assert!(!build.contains("WHOLE-PLAN"));
        assert!(prompts("check")[i].contains(&format!("Title: {title}")));
    }
    let last = prompts("last")[0];
    assert!(last.contains("Did 3: did-1\ndid-2\ndid-3"), "{last}");
    assert!(!last.contains("# Your item"));
}

#[test]
fn a_repeated_writer_goes_on_from_the_items_before_and_the_next_step_gets_them_all() {
    let mut rig = Rig::new();
    roomy(&rig);
    let mut nodes = flow(&rig);
    nodes[4] = plain("last", NodeKind::Integration, &["loop"]);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two"]))]);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let own = super::super::git::worker_branch(&id, "build", 0);
    assert_eq!(starts(&rig, "build"), vec![None, Some(own.clone())]);
    let merged = rig
        .fake
        .vcs
        .tree(&super::super::git::tree_name("last", 0))
        .merge;
    assert!(merged.contains(&own), "{merged:?}");
}

#[test]
fn an_empty_list_leaves_the_repeated_steps_out() {
    let mut rig = Rig::new();
    let mut nodes = flow(&rig);
    // A step that also waits for something outside the loop is left out all the same.
    nodes[3].depends_on.push("plan".into());
    rig.fake.script("plan", vec![reporting(&plan_of(&[]))]);
    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(rig.fake.launched(), ["plan", "last"]);
    for node in ["build", "check"] {
        let state = run.node(node).unwrap();
        assert_eq!(state.status, NodeStatus::Skipped);
        assert_eq!(state.skip_reason.as_deref(), Some("empty_list"));
    }
}

#[test]
fn a_list_the_loop_cannot_use_blocks_it_and_retry_makes_the_list_again() {
    for (list, max, code) in [
        ("{{plan.items}}", 1, "loop_too_many_items"),
        ("{{plan.summary}}", 20, "loop_not_a_list"),
        ("{{plan.nothing}}", 20, "loop_not_a_list"),
    ] {
        let mut rig = Rig::new();
        let mut nodes = flow(&rig);
        nodes[1].config.loop_cfg.items_expr = list.into();
        nodes[1].config.loop_cfg.max_iterations = max;
        let plan = || reporting(&plan_of(&["one", "two"]));
        rig.fake.script("plan", vec![plan(), plan()]);
        let id = rig.start(nodes, vec![]);
        let state = rig.node(&id, "loop");
        assert_eq!(
            (state.status, state.failure.as_deref()),
            (NodeStatus::Blocked, Some(code))
        );
        rig.send(Command::Retry {
            run: id.clone(),
            node: "loop".into(),
        });
        assert_eq!(rig.fake.launched(), ["plan", "plan"]);
    }
}

#[test]
fn each_item_has_its_own_rework_loops() {
    let mut rig = Rig::new();
    roomy(&rig);
    let nodes = flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two"]))]);
    let again = |text: &str| {
        let Step::Ok(mut result) = verdict(Verdict::ChangesRequested) else {
            unreachable!()
        };
        result.report = Some(text.into());
        Step::Ok(result)
    };
    rig.fake.script(
        "check",
        vec![
            again("FIX-ONE"),
            verdict(Verdict::Approved),
            again("FIX-TWO"),
            verdict(Verdict::Approved),
        ],
    );
    let id = rig.start(nodes, vec![rework("check", "build", 1)]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let briefed = rig.fake.briefed.lock().unwrap();
    let builds: Vec<_> = briefed.iter().filter(|(n, ..)| n == "build").collect();
    assert_eq!(builds.len(), 4);
    assert!(builds[1].1.contains("FIX-ONE"));
    // What was asked for on the first item does not reach the second.
    assert!(!builds[2].1.contains("FIX-ONE") && !builds[3].1.contains("FIX-ONE"));
    assert!(builds[3].1.contains("FIX-TWO"));
}

#[test]
fn going_back_to_before_the_loop_is_still_bounded() {
    let two = || reporting(&plan_of(&["one", "two"]));
    let no = || verdict(Verdict::ChangesRequested);
    // By an edge from the reviewer, and by a condition after it.
    for by_condition in [false, true] {
        let mut rig = Rig::new();
        roomy(&rig);
        let mut nodes = flow(&rig);
        rig.fake.script("plan", vec![two(), two(), two(), two()]);
        rig.fake.script("check", vec![no(), no(), no(), no()]);
        let mut edges = vec![rework("check", "plan", 2)];
        if by_condition {
            edges.clear();
            nodes[3].profile_id = Some(reviewer(rig.store()));
            let mut ask = plain("ask", NodeKind::Condition, &["check"]);
            let branch = |when: &str, target: &str, max_loops| ConditionBranch {
                label: when.into(),
                when: when.into(),
                target: target.into(),
                max_loops,
            };
            ask.config.condition.branches = vec![
                branch("approved", "", None),
                branch("changes_requested", "plan", Some(2)),
            ];
            nodes.push(ask);
        }
        let id = rig.start(nodes, edges);
        let at = if by_condition { "ask" } else { "check" };
        let state = rig.node(&id, at);
        assert_eq!(state.failure.as_deref(), Some("rework_exhausted"), "{at}");
        let plans = rig.fake.launched().iter().filter(|n| *n == "plan").count();
        assert_eq!(plans, 3, "the first one and two more");
    }
}

#[test]
fn a_reviewer_sees_the_work_before_it_without_an_integration() {
    let mut rig = Rig::new();
    roomy(&rig);
    let r = reviewer(rig.store());
    let mut nodes = flow(&rig);
    nodes[3].profile_id = Some(r.clone());
    nodes[4].profile_id = Some(r);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two"]))]);
    let yes = || verdict(Verdict::Approved);
    rig.fake.script("check", vec![yes(), yes()]);
    rig.fake.script("last", vec![yes()]);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let own = super::super::git::worker_branch(&id, "build", 0);
    // Right after the writer, on each item, and after the loop, where it has every item.
    for reader in ["check", "last"] {
        let name = super::super::git::tree_name(reader, 0);
        assert_eq!(
            rig.fake.vcs.tree(&name).merge,
            std::slice::from_ref(&own),
            "{reader}"
        );
    }
}

#[test]
fn an_interrupted_loop_goes_on_from_the_item_it_was_on() {
    let mut rig = Rig::new();
    roomy(&rig);
    let nodes = flow(&rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two", "three"]))]);
    rig.fake.script("build", vec![ok(), Step::Hang]);
    let id = rig.prepare(nodes, vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 4);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Interrupted);
    assert_eq!(
        run.node("loop").unwrap().loop_pass.as_ref().unwrap().index,
        1
    );

    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // Item one is not done again, and item two starts over.
    let order = [
        "plan", "build", "check", "build", "build", "check", "build", "check", "last",
    ];
    assert_eq!(rig.fake.launched(), order);
    let own = super::super::git::worker_branch(&id, "build", 0);
    let own = Some(own);
    assert_eq!(
        starts(&rig, "build"),
        [&None, &own, &own, &own].map(Clone::clone)
    );
}

/// Every port offered for a step is one a run records, so no field is ever offered empty data.
#[test]
fn every_offered_output_is_recorded() {
    let mut rig = Rig::new();
    roomy(&rig);
    let store = rig.store();
    let reports = [
        (report::PLAN, plan_of(&["one"])),
        (
            report::DECISION,
            r#"{"version":"DecisionReport.v1","choice":"none","count":0,"reason":"why"}"#.into(),
        ),
        (
            report::REVIEW,
            r#"{"version":"ReviewReport.v1","verdict":"approved","findings":[]}"#.into(),
        ),
        (
            report::WORKER,
            r#"{"version":"WorkerReport.v1","summary":"s","changed_paths":[],"notes":""}"#.into(),
        ),
        ("", "free text".to_owned()),
    ];
    let mut nodes = Vec::new();
    for (i, (schema, text)) in reports.iter().enumerate() {
        let mut input = agent_input(&format!("Agent {i}"), "worker");
        input.output_schema = (*schema).into();
        let profile = store.create_agent(input).unwrap().id;
        let id = format!("a{i}");
        rig.fake.script(&id, vec![reporting(text)]);
        let deps: Vec<String> = i
            .checked_sub(1)
            .map(|p| format!("a{p}"))
            .into_iter()
            .collect();
        let deps: Vec<&str> = deps.iter().map(String::as_str).collect();
        nodes.push(agent(&id, &profile, &deps));
    }
    let free = nodes[4].profile_id.clone().unwrap();
    let mut decide = plain("decide", NodeKind::OrchestratorDecision, &["a1"]);
    decide.config.options = vec!["picked".into(), "none".into()];
    let mut picked = agent("picked", &free, &["decide"]);
    picked.spawn.policy = SpawnPolicy::Conditional;
    let mut text = plain("text", NodeKind::Transform, &["a4"]);
    text.config.transform.op = TransformOp::Template;
    text.config.transform.template = "x".into();
    let mut ship = plain("ship", NodeKind::SourceControl, &["join"]);
    ship.config.wait_for_ci = true;
    ship.config.merge_pr = true;
    ship.config.skip_approval = true;
    nodes.extend([
        plain("fan", NodeKind::DynamicFanout, &["a0"]),
        decide,
        picked,
        text,
        looped(&["a0"], "{{a0.items}}", "each"),
        agent("each", &writer(rig.store()), &["loop"]),
        plain("join", NodeKind::Integration, &["a4", "loop"]),
        plain("tests", NodeKind::TestPipeline, &["join"]),
        ship,
    ]);
    rig.fake.script("each", vec![reporting("free text")]);
    let id = rig.start(nodes, vec![]);
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    for node in run.flow.nodes.iter().filter(|n| n.id != "picked") {
        let recorded = &run.node(&node.id).unwrap().outputs;
        for (port, _) in crate::run::expr::output_ports(node, &run.profiles) {
            let value = recorded
                .get(*port)
                .filter(|v| !v.value.is_null())
                .unwrap_or_else(|| panic!("{} offers {port} and never records it", node.id));
            assert!(
                !crate::run::expr::is_trusted(node, port) || !value.taint.is_untrusted(),
                "{} offers {port} where a run refuses it",
                node.id
            );
        }
    }
}

/// What each worktree of `node` merged, with the writers named by step.
fn merges(rig: &Rig, id: &str, node: &str) -> Vec<Vec<String>> {
    let trees = rig.fake.vcs.trees.lock().unwrap();
    let step = |branch: &String| {
        let name = branch.strip_prefix(&format!("saio/{id}/"));
        name.map_or("run".into(), |n| n.trim_end_matches("-0").to_owned())
    };
    trees
        .iter()
        .filter(|t| t.name == format!("{node}-0"))
        .map(|t| t.merge.iter().map(step).collect())
        .collect()
}

fn twice(rig: &mut Rig, nodes: Vec<FlowNode>) -> String {
    roomy(rig);
    rig.fake
        .script("plan", vec![reporting(&plan_of(&["one", "two"]))]);
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    id
}

#[test]
fn repeated_writers_take_the_earlier_items_of_the_writers_after_them() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    let id = twice(
        &mut rig,
        vec![
            agent("plan", &p, &[]),
            looped(&["plan"], "{{plan.items}}", "a"),
            agent("a", &w, &["loop"]),
            agent("b", &w, &["a"]),
            plain("end", NodeKind::Integration, &["loop"]),
        ],
    );
    let own = |n: &str| Some(super::super::git::worker_branch(&id, n, 0));
    assert_eq!(starts(&rig, "a-"), [None, own("a")]);
    assert_eq!(starts(&rig, "b-"), [None, own("b")]);
    assert_eq!(merges(&rig, &id, "a"), [vec![], vec!["b"]]);
    assert_eq!(merges(&rig, &id, "b"), [["a"], ["a"]]);
    assert_eq!(merges(&rig, &id, "end"), [["a", "b"]]);
}

#[test]
fn a_join_between_repeated_writers_carries_each_item_to_the_next() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    let id = twice(
        &mut rig,
        vec![
            agent("plan", &p, &[]),
            looped(&["plan"], "{{plan.items}}", "a"),
            agent("a", &w, &["loop"]),
            plain("mid", NodeKind::Integration, &["a"]),
            agent("b", &w, &["mid"]),
        ],
    );
    let shared = Some(rig.run(&id).branch);
    let own = Some(super::super::git::worker_branch(&id, "b", 0));
    let first = Some(super::super::git::worker_branch(&id, "a", 0));
    assert_eq!(starts(&rig, "a-"), [None, first]);
    assert_eq!(starts(&rig, "b-"), [shared, own]);
    assert_eq!(merges(&rig, &id, "a"), [vec![], vec!["run", "b"]]);
    assert_eq!(merges(&rig, &id, "b"), [vec![], vec!["run"]]);
    assert_eq!(merges(&rig, &id, "mid"), [["a"], ["a"]]);
}

/// `plan` -> `loop` -> each: `a` -> `look` -> IF approved `w`, else `other`; after: `end` ->
/// `final`, which may send the run back to `plan`.
fn picky(rig: &mut Rig, verdicts: &[Verdict]) -> String {
    roomy(rig);
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    let r = reviewer(rig.store());
    let mut pick = plain("pick", NodeKind::Condition, &["look"]);
    let branch = |when: &str, target: &str| ConditionBranch {
        label: when.into(),
        when: when.into(),
        target: target.into(),
        max_loops: None,
    };
    pick.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            branch("approved", "w"),
            branch("changes_requested", "other"),
        ],
    };
    let nodes = vec![
        agent("plan", &p, &[]),
        looped(&["plan"], "{{plan.items}}", "a"),
        agent("a", &w, &["loop"]),
        agent("look", &r, &["a"]),
        pick,
        agent("w", &w, &["pick"]),
        agent("other", &r, &["pick"]),
        plain("end", NodeKind::Integration, &["loop"]),
        agent("final", &r, &["end"]),
    ];
    let rounds = verdicts.len() / 2;
    let plan = || reporting(&plan_of(&["one", "two"]));
    rig.fake
        .script("plan", (0..rounds).map(|_| plan()).collect());
    rig.fake
        .script("look", verdicts.iter().map(|v| verdict(*v)).collect());
    let mut last: Vec<Step> = (1..rounds)
        .map(|_| verdict(Verdict::ChangesRequested))
        .collect();
    last.push(verdict(Verdict::Approved));
    rig.fake.script("final", last);
    let edge = ReworkEdge {
        from: "final".into(),
        to: "plan".into(),
        max_loops: 2,
    };
    let id = rig.start(nodes, vec![edge]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    id
}

#[test]
fn a_writer_left_out_on_the_last_item_is_still_joined() {
    use Verdict::{Approved as Yes, ChangesRequested as No};
    let mut rig = Rig::new();
    let id = picky(&mut rig, &[Yes, No]);
    assert_eq!(rig.node(&id, "w").status, NodeStatus::Skipped);
    assert_eq!(merges(&rig, &id, "end"), [["a", "w"]]);
    assert_eq!(merges(&rig, &id, "a"), [vec![], vec!["w"]]);
}

#[test]
fn a_new_round_of_a_loop_does_not_pick_up_the_branches_of_the_one_before() {
    use Verdict::{Approved as Yes, ChangesRequested as No};
    // The writer runs on the first item of the first round, and never after.
    let mut rig = Rig::new();
    let id = picky(&mut rig, &[Yes, No, No, No]);
    assert_eq!(merges(&rig, &id, "end"), [vec!["a", "w"], vec!["a"]]);
    assert_eq!(merges(&rig, &id, "a"), [vec![], vec!["w"], vec![], vec![]]);
    // Running again on the second item only, it does not go on from its old branch.
    let mut rig = Rig::new();
    let id = picky(&mut rig, &[Yes, No, No, Yes]);
    let shared = Some(rig.run(&id).branch);
    assert_eq!(starts(&rig, "w-"), [None, shared]);
}

#[test]
fn a_join_left_out_on_one_item_loses_nothing() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    let r = reviewer(rig.store());
    let mut pick = plain("pick", NodeKind::Condition, &["look"]);
    let branch = |when: &str, target: &str| ConditionBranch {
        label: when.into(),
        when: when.into(),
        target: target.into(),
        max_loops: None,
    };
    pick.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            branch("approved", "mid"),
            branch("changes_requested", "other"),
        ],
    };
    rig.fake.script(
        "look",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let id = twice(
        &mut rig,
        vec![
            agent("plan", &p, &[]),
            looped(&["plan"], "{{plan.items}}", "a"),
            agent("a", &w, &["loop"]),
            agent("look", &r, &["a"]),
            pick,
            plain("mid", NodeKind::Integration, &["pick"]),
            agent("other", &r, &["pick"]),
        ],
    );
    // The run branch does not exist on the second item, so only the writer's own branch has
    // the first one.
    let own = Some(super::super::git::worker_branch(&id, "a", 0));
    assert_eq!(starts(&rig, "a-"), [None, own]);
    assert_eq!(merges(&rig, &id, "a"), [vec![], vec!["run"]]);
    assert_eq!(merges(&rig, &id, "mid"), [["a"]]);
}

#[test]
fn a_repeated_reader_and_tests_see_the_earlier_items_of_the_writers_after_them() {
    let mut rig = Rig::new();
    let (p, w) = (planner(rig.store()), writer(rig.store()));
    let r = reviewer(rig.store());
    let mut tests = plain("check", NodeKind::TestPipeline, &["look"]);
    tests.config.commands = vec!["cargo test".into()];
    let id = twice(
        &mut rig,
        vec![
            agent("plan", &p, &[]),
            looped(&["plan"], "{{plan.items}}", "look"),
            agent("look", &r, &["loop"]),
            tests,
            agent("a", &w, &["check"]),
        ],
    );
    assert_eq!(merges(&rig, &id, "look"), [vec![], vec!["a"]]);
    assert_eq!(merges(&rig, &id, "check"), [vec![], vec!["a"]]);
}

#[test]
fn a_retry_makes_the_plan_again_through_the_steps_between() {
    let bad = |items: &[&str]| reporting(&plan_of(items));
    let approve = |rig: &mut Rig, id: &str| {
        let approval = super::approvals::pending(rig, id);
        rig.send(Command::Approve(approval.id));
    };
    let fanout = |id: &str, deps: &[&str]| plain(id, NodeKind::DynamicFanout, deps);
    let gate = || plain("gate", NodeKind::HumanApproval, &["plan"]);
    for (split, gated) in [(false, true), (true, true), (true, false)] {
        for loops in [true, false] {
            if !loops && !split {
                continue;
            }
            let mut rig = Rig::new();
            let p = planner(rig.store());
            let w = writer(rig.store());
            let mut nodes = vec![agent("plan", &p, &[])];
            let mut last = "plan";
            if gated {
                nodes.push(gate());
                last = "gate";
            }
            if split {
                nodes.push(fanout("split", &[last]));
                last = "split";
            }
            // Too long a list for the loop, or an empty one for the split.
            let first: &[&str] = if loops {
                let items = if split { "split.items" } else { "plan.items" };
                let mut node = looped(&[last], &format!("{{{{{items}}}}}"), "build");
                node.config.loop_cfg.max_iterations = 1;
                nodes.push(node);
                nodes.push(agent("build", &w, &["loop"]));
                &["one", "two"]
            } else {
                &[]
            };
            rig.fake.script("plan", vec![bad(first), bad(&["one"])]);
            let id = rig.start(nodes, vec![]);
            if gated {
                approve(&mut rig, &id);
            }
            let blocked = if loops { "loop" } else { "split" };
            assert_eq!(rig.node(&id, blocked).status, NodeStatus::Blocked);
            rig.send(Command::Retry {
                run: id.clone(),
                node: blocked.into(),
            });
            if gated {
                approve(&mut rig, &id);
            }
            assert_eq!(rig.run(&id).status, RunStatus::Succeeded, "{split} {gated}");
        }
    }
}

#[test]
fn a_condition_between_that_flips_on_retry_decides_both_branches_again() {
    let mut rig = Rig::new();
    let p = planner(rig.store());
    let w = writer(rig.store());
    let mut pick = plain("pick", NodeKind::Condition, &["plan"]);
    let branch = |when: &str, target: &str| ConditionBranch {
        label: when.into(),
        when: when.into(),
        target: target.into(),
        max_loops: None,
    };
    pick.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::Expression,
        criteria: String::new(),
        expression: "plan.items.length == 2".into(),
        branches: vec![branch("true", "loop"), branch("false", "other")],
    };
    let mut repeat = looped(&["pick"], "{{plan.items}}", "build");
    repeat.config.loop_cfg.max_iterations = 1;
    let nodes = vec![
        agent("plan", &p, &[]),
        pick,
        repeat,
        agent("build", &w, &["loop"]),
        agent("other", &w, &["pick"]),
    ];
    rig.fake.script(
        "plan",
        vec![
            reporting(&plan_of(&["one", "two"])),
            reporting(&plan_of(&["one"])),
        ],
    );
    let id = rig.start(nodes, vec![]);
    assert_eq!(rig.node(&id, "loop").status, NodeStatus::Blocked);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "loop".into(),
    });
    assert_eq!(rig.node(&id, "other").status, NodeStatus::Succeeded);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}
