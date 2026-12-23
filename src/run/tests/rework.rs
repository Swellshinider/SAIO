//! A writer the run goes back to builds on what it did in the round being corrected.

use super::conditions::{branch, condition, review_step, reviewer};
use super::loops::looped;
use super::scheduling::prompts_of;
use super::vcs::{automatic, writer};
use super::*;
use crate::run::report;

const EARLIER: &str = "# Your earlier work";

fn changes() -> Step {
    verdict(Verdict::ChangesRequested)
}

/// A start of a step: from its own branch, from the run branch, and what it merged.
type Start = (bool, bool, Vec<String>);

fn starts(rig: &Rig, id: &str, step: &str) -> Vec<Start> {
    let run = rig.run(id).branch;
    let trees = rig.fake.vcs.trees.lock().unwrap();
    trees
        .iter()
        .filter(|t| t.name == format!("{step}-0"))
        .map(|t| {
            let own = t.start.is_some() && t.start == t.branch;
            let merge = t.merge.iter();
            let merge = merge.map(|b| if *b == run { "run".into() } else { b.clone() });
            (own, t.start.as_ref() == Some(&run), merge.collect())
        })
        .collect()
}

fn fresh() -> Start {
    (false, false, vec![])
}

fn own(merged_run: bool) -> Start {
    let merge = if merged_run {
        vec!["run".into()]
    } else {
        vec![]
    };
    (true, false, merge)
}

fn told(rig: &Rig, step: &str) -> Vec<bool> {
    let prompts = prompts_of(rig, step);
    prompts.iter().map(|p| p.contains(EARLIER)).collect()
}

#[test]
fn a_writer_sent_back_by_an_if_goes_on_from_its_own_branch_each_time() {
    let mut rig = Rig::new();
    let (w, r) = (writer(rig.store()), reviewer(rig.store()));
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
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
    let no = || review_step(Verdict::ChangesRequested, &[("a", "again")]);
    let yes = review_step(Verdict::Approved, &[]);
    rig.fake.script("review", vec![no(), no(), yes]);
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        starts(&rig, &id, "build"),
        [fresh(), own(false), own(false)]
    );
    assert_eq!(told(&rig, "build"), [false, true, true]);
    assert_eq!(told(&rig, "review"), [false, false, false]);
}

#[test]
fn only_the_target_of_a_rework_edge_keeps_its_work() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let nodes = vec![
        agent("build", &w, &[]),
        agent("more", &w, &["build"]),
        agent("review", &r, &["more"]),
    ];
    rig.fake.script("review", vec![changes(), ok()]);
    let id = rig.start_with(nodes, vec![rework("review", "build", 1)], automatic());
    assert_eq!(starts(&rig, &id, "build"), [fresh(), own(false)]);
    // What `more` did answered the earlier `build`.
    let again = (false, false, vec![format!("saio/{id}/build-0")]);
    assert_eq!(starts(&rig, &id, "more"), [again.clone(), again]);
    assert_eq!(told(&rig, "more"), [false, false]);
}

#[test]
fn a_run_branch_without_the_writers_work_is_merged_into_its_own() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let nodes = vec![
        agent("base", &w, &[]),
        plain("merge", NodeKind::Integration, &["base"]),
        agent("build", &w, &["merge"]),
        agent("review", &r, &["build"]),
    ];
    rig.fake.script("review", vec![changes(), ok()]);
    let id = rig.start_with(nodes, vec![rework("review", "build", 1)], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let first = (false, true, vec![]);
    assert_eq!(starts(&rig, &id, "build"), [first, own(true)]);
    assert_eq!(told(&rig, "build"), [false, true]);
}

#[test]
fn work_a_join_put_on_the_run_branch_is_found_there() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let mut ship = plain("ship", NodeKind::SourceControl, &["review"]);
    ship.config.sc_action = SourceControlAction::Full;
    ship.config.wait_for_ci = true;
    ship.config.skip_approval = true;
    ship.config.ci_poll_seconds = 0;
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        ship,
    ];
    *rig.fake.vcs.pr_checks_results.lock().unwrap() = VecDeque::from([
        Ok(PrChecksStatus::Failed {
            summary: "lint".into(),
        }),
        Ok(PrChecksStatus::Passed),
    ]);
    // Approved, then after the fix for CI sent back once more.
    rig.fake.script("review", vec![ok(), changes(), ok()]);
    let edges = vec![rework("ship", "build", 1), rework("review", "build", 1)];
    let id = rig.start_with(nodes, edges, automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // CI failed with the work already joined: on from the run branch. The review after that
    // fix was not joined: on from its own, with the run branch merged in.
    let joined = (false, true, vec![]);
    assert_eq!(starts(&rig, &id, "build"), [fresh(), joined, own(true)]);
    assert_eq!(told(&rig, "build"), [false, true, true]);
}

#[test]
fn requested_changes_keep_the_revised_writers_work_and_not_that_of_the_steps_after_it() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let done = || reporting("done");
    rig.fake.script("plan", vec![done(), done()]);
    rig.fake.script("build", vec![done(), done(), done()]);
    let id = rig.start_with(
        vec![
            agent("plan", &w, &[]),
            agent("build", &w, &["plan"]),
            plain("gate", NodeKind::HumanApproval, &["build"]),
        ],
        vec![],
        automatic(),
    );
    for target in ["build", "plan"] {
        let command = Command::RequestChanges {
            run: id.clone(),
            node: "gate".into(),
            round: rig.node(&id, "gate").round,
            target: target.into(),
            text: "change it".into(),
        };
        rig.send(command);
    }
    let merged = vec![format!("saio/{id}/plan-0")];
    let after_plan = (false, false, merged.clone());
    let revised = (true, false, merged);
    assert_eq!(
        starts(&rig, &id, "build"),
        [after_plan.clone(), revised, after_plan]
    );
    assert_eq!(starts(&rig, &id, "plan"), [fresh(), own(false)]);
    assert_eq!(told(&rig, "build"), [false, true, false]);
}

#[test]
fn a_writer_of_plan_items_starts_fresh_when_the_plan_is_made_again() {
    for (target, expected) in [("plan", fresh()), ("each", own(false))] {
        let mut rig = Rig::new();
        let mut input = agent_input("Pia Planner", "planner");
        input.output_schema = report::PLAN.into();
        let p = rig.store().create_agent(input).unwrap().id;
        let w = writer(rig.store());
        let r = worker(rig.store());
        let mut each = agent("each", &w, &["fan"]);
        each.spawn = Spawn {
            policy: SpawnPolicy::PerPlanItem,
            min_instances: 1,
            max_instances: 1,
            concurrency_cap: 1,
        };
        let plan = |title: &str| {
            let plan = serde_json::json!({"version": report::PLAN, "summary": "s",
                "items": [{"title": title, "description": "d", "paths": []}]});
            reporting(&plan.to_string())
        };
        rig.fake.script("plan", vec![plan("first"), plan("second")]);
        rig.fake.script("review", vec![changes(), ok()]);
        let nodes = vec![
            agent("plan", &p, &[]),
            plain("fan", NodeKind::DynamicFanout, &["plan"]),
            each,
            agent("review", &r, &["each"]),
        ];
        let id = rig.start_with(nodes, vec![rework("review", target, 1)], automatic());
        assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
        assert_eq!(starts(&rig, &id, "each"), [fresh(), expected], "{target}");
    }
}

#[test]
fn a_rework_that_restarts_a_loop_starts_its_writers_over() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let nodes = vec![
        agent("prep", &w, &[]),
        looped(&["prep"], "[\"one\"]", "build"),
        agent("build", &w, &["loop"]),
        agent("review", &r, &["loop"]),
    ];
    rig.fake.script("review", vec![changes(), ok()]);
    let id = rig.start_with(nodes, vec![rework("review", "prep", 1)], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let again = (false, false, vec![format!("saio/{id}/prep-0")]);
    assert_eq!(starts(&rig, &id, "build"), [again.clone(), again]);
    assert_eq!(starts(&rig, &id, "prep"), [fresh(), own(false)]);
}

#[test]
fn a_rework_inside_a_loop_keeps_the_work_of_the_item_being_corrected() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let nodes = vec![
        looped(&[], "[\"one\",\"two\"]", "build"),
        agent("build", &w, &["loop"]),
        agent("review", &r, &["build"]),
    ];
    rig.fake.script("review", vec![changes(), ok(), ok()]);
    let id = rig.start_with(nodes, vec![rework("review", "build", 1)], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // The second item goes on from the loop's branch without being a correction.
    assert_eq!(
        starts(&rig, &id, "build"),
        [fresh(), own(false), own(false)]
    );
    assert_eq!(told(&rig, "build"), [false, true, false]);
}

#[test]
fn a_rework_round_that_fails_or_is_interrupted_still_builds_on_the_work() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    rig.fake.script(
        "build",
        vec![ok(), Step::Fail("agent_failed"), Step::Hang, ok()],
    );
    rig.fake.script("review", vec![changes(), ok()]);
    let nodes = vec![
        retrying(agent("build", &w, &[]), 1),
        agent("review", &r, &["build"]),
    ];
    let id = rig.prepare(nodes, vec![rework("review", "build", 1)], automatic());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    // Round one, the review, then the correction that fails and its retry that hangs.
    rig.until(|rig| rig.fake.launched().len() == 4);
    rig.send(Command::Shutdown);
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        starts(&rig, &id, "build"),
        [fresh(), own(false), own(false), own(false)]
    );
    assert_eq!(told(&rig, "build"), [false, true, true, true]);
}

#[test]
fn a_reworked_writers_first_round_reaches_the_run_branch_on_real_git() {
    use super::conflicts::{Real, git_in};
    let (dir, home) = (Scratch::new("rework-run"), Scratch::new("rework-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    git_in(&dir.0, &home.0, &["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    drop(project::create(&dir.0, project::tests::plain("Demo")).unwrap());
    git_in(&dir.0, &home.0, &["add", "-A"]);
    git_in(&dir.0, &home.0, &["commit", "-q", "-m", "base"]);
    let rounds = AtomicUsize::new(0);
    let reviewed: Arc<Mutex<Vec<(bool, bool)>>> = Arc::default();
    let seen = reviewed.clone();
    let fake = Fake {
        real: Some(Real::git_layer(&dir, &home)),
        // Each round writes a file of its own, so a lost round shows.
        on_agent: Some(Box::new(move |job: &AgentJob| {
            if job.node_id == "build" {
                let round = rounds.fetch_add(1, Ordering::SeqCst) + 1;
                fs::write(job.workdir.join(format!("{round}.txt")), "x\n").unwrap();
            } else {
                let has = |n: &str| job.workdir.join(n).exists();
                seen.lock().unwrap().push((has("1.txt"), has("2.txt")));
            }
        })),
        ..Fake::default()
    };
    let mut rig = Rig::with_fake(Store::open(&project::db_path(&dir.0)).unwrap(), fake);
    rig.patience = Duration::from_secs(120);
    let (w, r) = (writer(rig.store()), worker(rig.store()));
    let nodes = vec![
        agent("build", &w, &[]),
        agent("review", &r, &["build"]),
        plain("merge", NodeKind::Integration, &["review"]),
    ];
    rig.fake.script("review", vec![changes(), ok()]);
    let id = rig.start_with(nodes, vec![rework("review", "build", 1)], automatic());
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.nodes);
    assert_eq!(*reviewed.lock().unwrap(), [(true, false), (true, true)]);
    let git = |args: &[&str]| git_in(&dir.0, &home.0, args);
    let files = git(&["ls-tree", "--name-only", &run.branch]);
    assert!(
        files.contains("1.txt") && files.contains("2.txt"),
        "{files}"
    );
}
