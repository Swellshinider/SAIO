//! What each source control action does, and the agent that writes its text.

use std::fs;

use super::approvals::pending;
use super::vcs::{automatic, detail_of, writer};
use super::*;
use crate::run::publication;

const REPORT: &str = r#"{"version":"PublishReport.v1","commit_message":"Add the\nthing","title":"-Add the thing","body":"It adds the thing."}"#;
const TIP: &str = "1111111111111111111111111111111111111111";

fn ship(id: &str, deps: &[&str], action: SourceControlAction) -> FlowNode {
    let mut node = plain(id, NodeKind::SourceControl, deps);
    node.config.sc_action = action;
    node.config.skip_approval = true;
    node
}

/// A step whose text an agent writes.
fn written(rig: &Rig, action: SourceControlAction) -> FlowNode {
    let mut node = ship("ship", &["work"], action);
    node.profile_id = Some(worker(rig.store()));
    node.config.prompt_template = "Summarise the change.".into();
    node
}

fn writes(report: &str) -> Step {
    Step::Ok(AgentResult {
        report: Some(report.into()),
        ..AgentResult::default()
    })
}

fn start(rig: &mut Rig, sc: FlowNode, settings: FlowSettings) -> String {
    let w = writer(rig.store());
    rig.start_with(vec![agent("work", &w, &[]), sc], vec![], settings)
}

/// The join moves the run branch to a new commit.
fn new_commit(rig: &Rig) {
    *rig.fake.vcs.head.lock().unwrap() = TIP.into();
}

fn git(rig: &Rig, prefix: &str) -> usize {
    let calls = rig.fake.vcs.git_calls.lock().unwrap();
    calls.iter().filter(|c| c.starts_with(prefix)).count()
}

fn writers_started(rig: &Rig) -> usize {
    rig.fake.launched().iter().filter(|n| *n == "ship").count()
}

fn retry(rig: &mut Rig, run: &str) {
    rig.send(Command::Retry {
        run: run.into(),
        node: "ship".into(),
    });
}

fn succeeded(rig: &Rig, run: &str) {
    assert_eq!(rig.node(run, "ship").status, NodeStatus::Succeeded);
}

#[test]
fn a_commit_contacts_nothing_and_a_push_needs_no_gh() {
    for (action, pushes) in [
        (SourceControlAction::Commit, 0),
        (SourceControlAction::Push, 1),
    ] {
        let mut rig = Rig::new();
        rig.fake.vcs.gh.store(false, Ordering::SeqCst);
        let id = start(&mut rig, ship("ship", &["work"], action), automatic());
        succeeded(&rig, &id);
        assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), pushes);
        assert_eq!(git(&rig, "pull_request_exists"), 0, "{action:?}");
        if pushes == 0 {
            assert_eq!(git(&rig, "remote_has"), 0);
        }
        assert!(rig.fake.vcs.pr_created.lock().unwrap().is_empty());
    }
}

#[test]
fn waiting_for_ci_without_a_merge_ends_the_step() {
    let mut full = ship("ship", &["work"], SourceControlAction::Full);
    full.config.wait_for_ci = true;
    let mut rig = Rig::new();
    let id = start(&mut rig, full, automatic());
    succeeded(&rig, &id);
    assert_eq!(rig.fake.vcs.pr_checks_calls.lock().unwrap().len(), 1);
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);

    // CI alone, for the pull request an earlier step opened.
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let nodes = vec![
        agent("work", &w, &[]),
        ship("open", &["work"], SourceControlAction::PublishPr),
        ship("ship", &["open"], SourceControlAction::WaitCi),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    succeeded(&rig, &id);
    assert_eq!(rig.fake.vcs.pr_checks_calls.lock().unwrap().len(), 1);
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
    assert_eq!(rig.node(&id, "ship").ci_passed, Some(true));
}

#[test]
fn a_merge_step_needs_a_pull_request_not_just_a_push() {
    let rig = Rig::new();
    let w = writer(rig.store());
    let profiles = rig.store().agents().unwrap();
    let nodes = [
        agent("work", &w, &[]),
        ship("push", &["work"], SourceControlAction::Push),
        ship("land", &["push"], SourceControlAction::WaitCi),
    ];
    let refusal = crate::run::dynamic::check(&nodes, &profiles).unwrap_err();
    assert_eq!(refusal.rule, "merge_needs_publish");
}

#[test]
fn the_agents_text_is_used_and_not_paid_for_again() {
    let mut rig = Rig::new();
    new_commit(&rig);
    rig.fake.script("ship", vec![writes(REPORT)]);
    rig.fake.vcs.push_fails.store(true, Ordering::SeqCst);
    let sc = written(&rig, SourceControlAction::Full);
    let id = start(&mut rig, sc, automatic());
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Blocked);
    let prompt = rig.fake.briefed.lock().unwrap().last().unwrap().1.clone();
    assert!(prompt.contains("Summarise the change.") && prompt.contains("BEGIN CHANGES"));
    assert_eq!(git(&rig, "reword:Add the thing"), 1);

    rig.fake.vcs.push_fails.store(false, Ordering::SeqCst);
    retry(&mut rig, &id);
    succeeded(&rig, &id);
    assert_eq!(writers_started(&rig), 1);
    assert_eq!(git(&rig, "reword:"), 1, "never after a push was tried");
    let text = publication(&rig.run(&id), "ship");
    assert_eq!(text.commit_message.as_deref(), Some("Add the thing"));
    let sent = rig.fake.vcs.pr_created.lock().unwrap()[0].clone();
    assert_eq!((sent.2, sent.3), (text.title, text.body));
}

#[test]
fn a_step_without_new_work_of_its_own_rewords_nothing() {
    let mut rig = Rig::new();
    rig.fake.script("ship", vec![writes(REPORT)]);
    let sc = written(&rig, SourceControlAction::PublishPr);
    let id = start(&mut rig, sc, automatic());
    succeeded(&rig, &id);
    assert_eq!(git(&rig, "reword:"), 0);
    assert_eq!(publication(&rig.run(&id), "ship").commit_message, None);
    assert_eq!(publication(&rig.run(&id), "ship").title, "-Add the thing");

    // A commit with no commit of its own has nowhere to put a text: no agent runs.
    let mut rig = Rig::new();
    let sc = written(&rig, SourceControlAction::Commit);
    let id = start(&mut rig, sc, automatic());
    succeeded(&rig, &id);
    assert_eq!(writers_started(&rig), 0);
}

#[test]
fn a_bad_report_blocks_the_step_and_a_retry_asks_again() {
    let mut rig = Rig::new();
    new_commit(&rig);
    let blank = REPORT.replace("-Add the thing", " ");
    rig.fake
        .script("ship", vec![writes(&blank), writes(REPORT)]);
    let sc = written(&rig, SourceControlAction::Commit);
    let id = start(&mut rig, sc, automatic());
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("invalid_report"));
    assert_eq!(git(&rig, "reword:"), 0);

    retry(&mut rig, &id);
    succeeded(&rig, &id);
    assert_eq!(git(&rig, "reword:Add the thing"), 1);
    assert!(detail_of(&rig, &id, EventKind::BranchPushed).is_empty());
}

#[test]
fn a_manual_flow_asks_before_the_writer_even_after_an_interruption() {
    let mut rig = Rig::new();
    new_commit(&rig);
    rig.fake.script("ship", vec![writes(REPORT)]);
    let sc = written(&rig, SourceControlAction::Commit);
    let manual = FlowSettings {
        mode: FlowMode::Manual,
        ..FlowSettings::default()
    };
    let id = start(&mut rig, sc, manual);
    rig.send(Command::Approve(pending(&rig, &id).id)); // `work`
    assert_eq!(pending(&rig, &id).action, ApprovalAction::StartNode);
    assert_eq!(writers_started(&rig), 0);

    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    // The join runs again, adds nothing, and the writer is asked for again.
    rig.send(Command::Approve(pending(&rig, &id).id));
    succeeded(&rig, &id);
    assert_eq!(writers_started(&rig), 1);
    assert_eq!(git(&rig, "reword:Add the thing"), 1);
}

#[test]
fn the_writer_is_an_agent_run_that_the_budget_and_cancel_stop() {
    let mut rig = Rig::new();
    new_commit(&rig);
    let mut budget = rig.store().budget().unwrap();
    budget.max_agent_runs = Some(1);
    rig.store().save_budget(&budget).unwrap();
    let sc = written(&rig, SourceControlAction::Commit);
    let id = start(&mut rig, sc, automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Failed);
    assert_eq!(rig.run(&id).cause.as_deref(), Some("budget_exceeded"));
    assert_eq!(writers_started(&rig), 0);

    let mut rig = Rig::new();
    new_commit(&rig);
    rig.fake.script("ship", vec![Step::Hang]);
    let sc = written(&rig, SourceControlAction::Commit);
    let w = writer(rig.store());
    let id = rig.prepare(vec![agent("work", &w, &[]), sc], vec![], automatic());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| r.fake.started() == 2);
    rig.send(Command::Cancel(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Cancelled);
    assert_eq!(git(&rig, "reword:"), 0);
}

#[test]
fn instructions_need_an_agent_and_old_steps_need_nothing() {
    let rig = Rig::new();
    let w = writer(rig.store());
    let mut sc = ship("ship", &["work"], SourceControlAction::Commit);
    let issues = |sc: &FlowNode| {
        let input = FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes: vec![agent("work", &w, &[]), sc.clone()],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        crate::flow::has_errors(&rig.store().validate_flow(&input).unwrap())
    };
    assert!(!issues(&sc));
    // A text left with no writer is only a warning; a writer that is gone blocks.
    sc.config.prompt_template = "Summarise.".into();
    assert!(!issues(&sc));
    sc.profile_id = Some("gone".into());
    assert!(issues(&sc));
    sc.profile_id = Some(w.clone());
    assert!(!issues(&sc));

    // A run stored before the text existed still loads.
    let mut state = serde_json::to_value(NodeState::new("ship")).unwrap();
    state.as_object_mut().unwrap().remove("publishing");
    let loaded: NodeState = serde_json::from_value(state).unwrap();
    assert_eq!(loaded.publishing, Publishing::default());
}

#[test]
fn a_merge_found_done_still_answers_the_checks_condition() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.vcs.merged.store(true, Ordering::SeqCst);
    let mut land = ship("ship", &["open"], SourceControlAction::WaitCiAndMerge);
    land.config.wait_for_ci = false;
    let nodes = vec![
        agent("work", &w, &[]),
        ship("open", &["work"], SourceControlAction::PublishPr),
        land,
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    succeeded(&rig, &id);
    assert_eq!(rig.node(&id, "ship").ci_passed, Some(true));
}

#[test]
fn a_stored_step_with_a_template_and_no_agent_publishes_as_before() {
    let mut rig = Rig::new();
    new_commit(&rig);
    let mut sc = ship("ship", &["work"], SourceControlAction::PublishPr);
    let id = start_waiting(&mut rig, sc.clone());
    // As a flow stored before instructions existed could hold it.
    sc.config.prompt_template = "Left from an agent step.".into();
    let mut run = rig.run(&id);
    run.flow.nodes[1] = sc;
    rig.store().save_run(&run).unwrap();
    rig.send(Command::Begin(id.clone()));
    succeeded(&rig, &id);
    assert_eq!(writers_started(&rig), 0);
}

fn start_waiting(rig: &mut Rig, sc: FlowNode) -> String {
    let w = writer(rig.store());
    rig.prepare(vec![agent("work", &w, &[]), sc], vec![], automatic())
}

#[test]
fn an_interrupted_writer_runs_again_and_a_written_text_does_not() {
    let mut rig = Rig::new();
    new_commit(&rig);
    rig.fake
        .script("ship", vec![Step::Stuck(None), writes(REPORT)]);
    let sc = written(&rig, SourceControlAction::Commit);
    let id = start_waiting(&mut rig, sc);
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| r.fake.started() == 2);
    rig.store().interrupt_runs().unwrap();
    rig.engine.handle(Msg::Command(Command::Resume(id.clone())));
    rig.fake.release.store(true, Ordering::SeqCst);
    // The text is stored and the rewording staged: interrupt before it reports.
    rig.until(|r| r.node(&id, "ship").publishing.text.is_some());
    assert!(!rig.node(&id, "ship").publishing.reworded);
    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    succeeded(&rig, &id);
    assert_eq!(writers_started(&rig), 2, "the interrupted one and one more");
    assert!(rig.node(&id, "ship").publishing.reworded);
}

#[test]
fn a_writing_agent_holds_no_other_join() {
    let mut rig = Rig::new();
    new_commit(&rig);
    rig.fake.script("ship", vec![Step::Stuck(None)]);
    let sc = written(&rig, SourceControlAction::Commit);
    let w = writer(rig.store());
    let other = ship("other", &["work"], SourceControlAction::Commit);
    let nodes = vec![agent("work", &w, &[]), sc, other];
    let id = rig.prepare(nodes, vec![], automatic());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|r| r.node(&id, "other").status == NodeStatus::Succeeded);
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::Running);
    rig.fake.release.store(true, Ordering::SeqCst);
    rig.send(Command::Cancel(id.clone()));
    assert_eq!(rig.node(&id, "ship").publishing.pending, None);
}

#[test]
fn two_commit_steps_each_reword_their_own_join_on_real_git() {
    use super::conflicts::{Real, git_in};
    let (dir, home) = (Scratch::new("reword-run"), Scratch::new("reword-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    git_in(&dir.0, &home.0, &["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    drop(project::create(&dir.0, project::tests::plain("Demo")).unwrap());
    git_in(&dir.0, &home.0, &["add", "-A"]);
    git_in(&dir.0, &home.0, &["commit", "-q", "-m", "base"]);
    let fake = Fake {
        real: Some(Real::git_layer(&dir, &home)),
        on_agent: Some(Box::new(|job: &AgentJob| {
            if job.node_id.starts_with("build") {
                fs::write(job.workdir.join("a.txt"), format!("{}\n", job.node_id)).unwrap();
            }
        })),
        ..Fake::default()
    };
    let mut rig = Rig::with_fake(Store::open(&project::db_path(&dir.0)).unwrap(), fake);
    rig.patience = Duration::from_secs(120);
    let w = writer(rig.store());
    let p = worker(rig.store());
    let mut nodes = vec![agent("build1", &w, &[])];
    for (id, after) in [("one", "build1"), ("two", "build2")] {
        let mut sc = ship(id, &[after], SourceControlAction::Commit);
        sc.profile_id = Some(p.clone());
        sc.config.prompt_template = "Name it.".into();
        nodes.push(sc);
        let message = REPORT.replace(r"Add the\nthing", &format!("Commit {id}"));
        rig.fake.script(id, vec![writes(&message)]);
    }
    nodes.push(agent("build2", &w, &["one"]));
    let id = rig.start_with(nodes, vec![], automatic());
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.nodes);
    let git = |args: &[&str]| git_in(&dir.0, &home.0, args);
    let log = git(&[
        "log",
        "--first-parent",
        "--merges",
        "--format=%s",
        &run.branch,
    ]);
    assert_eq!(log, "Commit two\nCommit one");
    let parents = git(&["log", "-1", "--format=%P", &run.branch]);
    assert_eq!(parents.split(' ').count(), 2);
    assert_eq!(git(&["show", &format!("{}:a.txt", run.branch)]), "build2");
}

#[test]
fn a_push_approved_before_the_branch_moved_is_asked_again() {
    let mut rig = Rig::new();
    let mut sc = ship("ship", &["work"], SourceControlAction::Push);
    sc.config.skip_approval = false;
    let id = start(&mut rig, sc, automatic());
    let first = pending(&rig, &id);
    assert_eq!(first.action, ApprovalAction::Push);
    new_commit(&rig);
    rig.send(Command::Approve(first.id.clone()));
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);
    let again = pending(&rig, &id);
    assert_eq!(again.action, ApprovalAction::Push);
    assert_ne!(again.id, first.id);
    rig.send(Command::Approve(again.id));
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 1);
    succeeded(&rig, &id);
}
