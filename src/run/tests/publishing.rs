//! Joining the writers' work: source control without an integration, and what each step sees.

use super::vcs::{automatic, writer};
use super::*;
use crate::run::{ChangedFile, Changes, FileDiff};

fn publishing(id: &str, deps: &[&str]) -> FlowNode {
    let mut node = plain(id, NodeKind::SourceControl, deps);
    node.config.skip_approval = true;
    node
}

/// An IF that sends the run to `yes` or `no`.
fn route(id: &str, deps: &[&str], taken: bool, yes: &str, no: &str) -> FlowNode {
    let mut node = plain(id, NodeKind::Condition, deps);
    let branch = |when: &str, target: &str| ConditionBranch {
        label: when.into(),
        when: when.into(),
        target: target.into(),
        max_loops: None,
    };
    node.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::Expression,
        criteria: String::new(),
        expression: taken.to_string(),
        branches: vec![branch("true", yes), branch("false", no)],
    };
    node
}

fn run_of(rig: &mut Rig, nodes: Vec<FlowNode>) -> String {
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    id
}

/// What a step's worktree starts from and merges, with the writers named by step.
fn assert_tree(rig: &Rig, id: &str, step: &str, from_run_branch: bool, merged: &[&str]) {
    let tree = rig.fake.vcs.tree(&format!("{step}-0"));
    let start = from_run_branch.then(|| rig.run(id).branch);
    assert_eq!(tree.start, start, "{step} start");
    let merged: Vec<String> = merged.iter().map(|w| format!("saio/{id}/{w}-0")).collect();
    assert_eq!(tree.merge, merged, "{step} merge");
}

#[test]
fn a_routed_writer_is_published_without_an_integration_step() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let id = run_of(
        &mut rig,
        vec![
            route("pick", &[], false, "a", "b"),
            agent("a", &w, &["pick"]),
            agent("b", &w, &["pick"]),
            publishing("ship", &["a", "b"]),
        ],
    );
    assert_tree(&rig, &id, "ship", false, &["b"]);
    assert_eq!(
        rig.fake.vcs.tree("ship-0").branch,
        Some(rig.run(&id).branch)
    );
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 1);
}

#[test]
fn every_step_sees_the_writers_before_it_joined_or_not() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let id = run_of(
        &mut rig,
        vec![
            agent("build", &w, &[]),
            agent("more", &w, &["build"]),
            publishing("ship", &["more"]),
            agent("fix", &w, &["ship"]),
            publishing("again", &["fix"]),
            agent("look", &r, &["again"]),
        ],
    );
    assert_tree(&rig, &id, "more", false, &["build"]);
    assert_tree(&rig, &id, "ship", false, &["build", "more"]);
    assert_tree(&rig, &id, "fix", true, &[]);
    assert_tree(&rig, &id, "again", true, &["fix"]);
    assert_tree(&rig, &id, "look", true, &[]);
}

#[test]
fn two_joins_of_one_run_take_turns() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let id = run_of(
        &mut rig,
        vec![
            agent("build", &w, &[]),
            publishing("one", &["build"]),
            publishing("two", &["build"]),
        ],
    );
    assert_tree(&rig, &id, "one", false, &["build"]);
    assert_tree(&rig, &id, "two", true, &["build"]);
}

#[test]
fn a_reviewer_gets_the_work_done_after_an_integration() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let id = run_of(
        &mut rig,
        vec![
            agent("build", &w, &[]),
            plain("merge", NodeKind::Integration, &["build"]),
            agent("more", &w, &["merge"]),
            agent("look", &r, &["more"]),
        ],
    );
    assert_tree(&rig, &id, "merge", false, &["build"]);
    assert_tree(&rig, &id, "more", true, &[]);
    assert_tree(&rig, &id, "look", true, &["more"]);
}

#[test]
fn a_source_control_step_that_was_left_out_joined_nothing() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let id = run_of(
        &mut rig,
        vec![
            agent("build", &w, &[]),
            route("pick", &["build"], false, "ship", "other"),
            publishing("ship", &["pick"]),
            agent("other", &r, &["pick"]),
            agent("look", &r, &["ship", "other"]),
        ],
    );
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Skipped);
    assert_tree(&rig, &id, "look", true, &["build"]);
}

#[test]
fn a_source_control_step_needs_a_writer_and_a_merge_needs_a_pull_request_first() {
    let rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let profiles = rig.store().agents().unwrap();
    let broken = |nodes: &[FlowNode]| {
        crate::run::dynamic::check(nodes, &profiles)
            .err()
            .map(|refusal| (refusal.node, refusal.rule))
    };
    let mut merge = publishing("land", &["work"]);
    merge.config.sc_action = SourceControlAction::WaitCiAndMerge;
    assert_eq!(
        broken(&[agent("work", &w, &[]), merge.clone()]),
        Some(("land".into(), "merge_needs_publish"))
    );
    merge.depends_on = vec!["ship".into()];
    let ship = publishing("ship", &["work"]);
    assert_eq!(broken(&[agent("work", &w, &[]), ship.clone(), merge]), None);
    assert_eq!(
        broken(&[agent("work", &r, &[]), ship]),
        Some(("ship".into(), "publish_needs_writer"))
    );
    // The only writer is a step a loop before it repeats.
    assert_eq!(
        broken(&[
            super::loops::looped(&[], "[1]", "each"),
            agent("each", &w, &["loop"]),
            publishing("ship", &["loop"]),
        ]),
        None
    );
}

#[test]
fn a_join_reports_what_it_changed_only_when_asked_and_within_bounds() {
    use crate::run::engine::{Launch, execute};
    let rig = Rig::new();
    *rig.fake.vcs.changes_result.lock().unwrap() = Ok(Changes {
        files: vec![ChangedFile {
            path: "a.rs".into(),
            kind: FileChangeKind::Modified,
            additions: 2,
            deletions: 1,
        }],
        truncated: false,
    });
    *rig.fake.vcs.file_diff_result.lock().unwrap() = Ok(FileDiff {
        path: "a.rs".into(),
        text: "é".repeat(64 * 1024),
        truncated: false,
    });
    let join = |changes| {
        let launch = Launch::Integration {
            tree: TreeSpec {
                run_id: "r".into(),
                name: "join-0".into(),
                branch: None,
                start: None,
                base: BASE.into(),
                merge: Vec::new(),
            },
            base: BASE.into(),
            changes,
        };
        match execute(&*rig.fake, rig.fake.vcs(), launch, &AtomicBool::new(false)) {
            Outcome::Integration(Ok(joined)) => joined.changes,
            _ => panic!("the join failed"),
        }
    };
    assert_eq!(join(false), "");
    let text = join(true);
    assert!(text.starts_with("Modified a.rs +2 -1\n"));
    assert!(text.len() <= 64 * 1024 && text.len() > 64 * 1024 - 4);
}

#[test]
fn skipping_a_partly_failed_writer_keeps_what_finished() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let mut build = super::vcs::instances(agent("build", &w, &[]), 4);
    // One at a time, so each instance gets its own step of the script.
    build.spawn.concurrency_cap = 1;
    build.on_failure.action = FailureAction::AwaitDecision;
    let failed = Step::Fail("client_failed");
    let stopped = Step::Fail("limit_exceeded");
    rig.fake.script("build", vec![ok(), failed, stopped, ok()]);
    let nodes = vec![build, plain("merge", NodeKind::Integration, &["build"])];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.node(&id, "build").status, NodeStatus::Blocked);
    rig.send(Command::Skip {
        run: id.clone(),
        node: "build".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let kept = [0, 3].map(|n| format!("saio/{id}/build-{n}"));
    assert_eq!(rig.fake.vcs.tree("merge-0").merge, kept);
}
