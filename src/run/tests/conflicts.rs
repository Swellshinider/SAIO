//! Joins that stop on a merge conflict: against the fake, and against real Git.

use std::process::Command as Process;

use super::approvals::pending;
use super::vcs::{automatic, writer};
use super::*;
use crate::run::ResolveHow;
use crate::run::git::{Git, conflict_folder, resolution_diffs};

pub(super) fn scripted(tree: &str, branch: &str) -> MergeConflict {
    MergeConflict {
        tree: tree.into(),
        branch: branch.into(),
        remaining: Vec::new(),
        files: vec![ConflictFile {
            path: "shared.txt".into(),
            markers: true,
            initial: None,
        }],
        state: ConflictState::Open,
        ours: String::new(),
        theirs: String::new(),
        expected: String::new(),
        checkpoint: String::new(),
        profile: None,
        by_agent: false,
    }
}

fn joining(deps: &[&str], on_conflict: ConflictPolicy) -> FlowNode {
    let mut node = plain("merge", NodeKind::Integration, deps);
    node.config.on_conflict = on_conflict;
    node
}

/// Two writers and a join that conflicts once.
fn conflicted(rig: &mut Rig, policy: ConflictPolicy, settings: FlowSettings) -> String {
    rig.fake.vcs.open_conflicts.store(1, Ordering::SeqCst);
    let w = writer(rig.store());
    let nodes = vec![
        agent("one", &w, &[]),
        agent("two", &w, &[]),
        joining(&["one", "two"], policy),
    ];
    rig.start_with(nodes, vec![], settings)
}

fn resolve(rig: &mut Rig, run: &str, how: ResolveHow) {
    rig.send(Command::ResolveConflict {
        run: run.into(),
        node: "merge".into(),
        how,
    });
}

const BY_AGENT: ResolveHow = ResolveHow::Agent { profile: None };

fn state_of(rig: &Rig, run: &str) -> (NodeStatus, Option<ConflictState>) {
    let node = rig.node(run, "merge");
    (node.status, node.conflict.map(|c| c.state))
}

const OPEN: (NodeStatus, Option<ConflictState>) = (NodeStatus::Blocked, Some(ConflictState::Open));
const DONE: (NodeStatus, Option<ConflictState>) = (NodeStatus::Succeeded, None);

#[test]
fn each_setting_decides_who_resolves_and_who_is_asked() {
    // Ask: nothing runs until the operator says so, and an agent they pick is reviewed.
    let mut rig = Rig::new();
    let id = conflicted(&mut rig, ConflictPolicy::Ask, automatic());
    assert_eq!(state_of(&rig, &id), OPEN);
    assert_eq!(
        rig.node(&id, "merge").failure.as_deref(),
        Some("merge_conflict")
    );
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.run(&id).totals.agent_runs, 2);
    resolve(&mut rig, &id, BY_AGENT);
    let review = pending(&rig, &id);
    assert_eq!(review.action, ApprovalAction::ReviewConflict);
    assert_eq!(rig.run(&id).totals.agent_runs, 3);
    let prompt = rig.fake.briefed.lock().unwrap().last().unwrap().1.clone();
    assert!(prompt.contains("shared.txt") && prompt.contains("BEGIN INCOMING SIDE"));

    // Rejected: back to the open conflict, nothing committed.
    rig.send(Command::Reject(review.id));
    assert_eq!(state_of(&rig, &id), OPEN);
    resolve(&mut rig, &id, BY_AGENT);
    rig.send(Command::Approve(pending(&rig, &id).id));
    assert_eq!(state_of(&rig, &id), DONE);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert!(rig.kinds(&id).contains(&EventKind::ConflictResolved));

    for (policy, approvals) in [
        (ConflictPolicy::AgentReview, 1),
        (ConflictPolicy::AgentAuto, 0),
    ] {
        let mut rig = Rig::new();
        let id = conflicted(&mut rig, policy, automatic());
        if approvals > 0 {
            assert!(
                rig.fake
                    .vcs
                    .git_calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|c| !c.starts_with("conclude"))
            );
            rig.send(Command::Approve(pending(&rig, &id).id));
        }
        assert_eq!(state_of(&rig, &id), DONE);
        assert_eq!(rig.store().approvals(&id).unwrap().len(), approvals);
        assert_eq!(rig.run(&id).totals.agent_runs, 3);
        assert!(
            rig.fake
                .vcs
                .git_calls
                .lock()
                .unwrap()
                .contains(&"conclude:true".to_owned())
        );
    }
}

#[test]
fn a_failed_resolver_leaves_the_conflict_open_even_with_retries() {
    let mut rig = Rig::new();
    rig.fake.vcs.open_conflicts.store(1, Ordering::SeqCst);
    rig.fake.script("merge", vec![Step::Fail("client_failed")]);
    let w = writer(rig.store());
    let node = retrying(joining(&["one", "two"], ConflictPolicy::AgentAuto), 3);
    let nodes = vec![agent("one", &w, &[]), agent("two", &w, &[]), node];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(state_of(&rig, &id), OPEN);
    assert_eq!(rig.run(&id).totals.agent_runs, 3);

    // The operator finishes it by hand.
    resolve(&mut rig, &id, ResolveHow::Continue);
    assert_eq!(state_of(&rig, &id), DONE);
    assert!(
        rig.fake
            .vcs
            .git_calls
            .lock()
            .unwrap()
            .contains(&"conclude:false".to_owned())
    );
}

#[test]
fn with_no_agent_runs_left_the_conflict_waits_for_the_operator() {
    let mut rig = Rig::new();
    let mut policy = rig.store().budget().unwrap();
    policy.max_agent_runs = 2;
    policy.warning_threshold_percent = 100;
    policy.on_threshold = BudgetAction::Warn;
    rig.store().save_budget(&policy).unwrap();
    let id = conflicted(&mut rig, ConflictPolicy::AgentAuto, automatic());
    assert_eq!(state_of(&rig, &id), OPEN);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    resolve(&mut rig, &id, BY_AGENT);
    assert_eq!(rig.failure(), Some("budget_exceeded"));
    assert_eq!(state_of(&rig, &id), OPEN);
    resolve(&mut rig, &id, ResolveHow::Continue);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_second_join_waits_for_the_open_conflict_and_skip_releases_it() {
    let mut rig = Rig::new();
    rig.fake.vcs.open_conflicts.store(1, Ordering::SeqCst);
    let w = writer(rig.store());
    let mut first = joining(&["one"], ConflictPolicy::Ask);
    first.on_failure.action = FailureAction::AwaitDecision;
    let nodes = vec![
        agent("one", &w, &[]),
        agent("two", &w, &["one"]),
        first,
        plain("other", NodeKind::Integration, &["two"]),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(state_of(&rig, &id), OPEN);
    assert_eq!(rig.node(&id, "other").status, NodeStatus::Ready);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    rig.send(Command::Skip {
        run: id.clone(),
        node: "merge".into(),
    });
    assert_eq!(rig.node(&id, "other").status, NodeStatus::Succeeded);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn an_interrupted_review_keeps_the_conflict_and_a_retry_starts_the_join_over() {
    let mut rig = Rig::new();
    let id = conflicted(&mut rig, ConflictPolicy::AgentReview, automatic());
    assert_eq!(state_of(&rig, &id).1, Some(ConflictState::Review));
    rig.engine.handle(Msg::Command(Command::Shutdown));
    assert_eq!(state_of(&rig, &id), OPEN);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(state_of(&rig, &id), OPEN);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "merge".into(),
    });
    // The fake conflicts only once, so the join starting over succeeds.
    assert_eq!(state_of(&rig, &id), DONE);
}

// ---- Real Git ------------------------------------------------------------------------

type Edits = &'static [(&'static str, Option<&'static str>)];

pub(super) struct Real {
    dir: Scratch,
    home: Scratch,
    /// What the resolver does in the open worktree.
    resolver: Arc<Mutex<Edits>>,
    rig: Rig,
    head: String,
}

impl Real {
    /// Writers named in `writers` edit the same base; `merge` joins them in that order.
    fn new(writers: &'static [(&'static str, Edits)], policy: ConflictPolicy) -> (Self, String) {
        Self::with_after(writers, policy, Vec::new())
    }

    /// The same, with the steps `after` added to the flow.
    fn with_after(
        writers: &'static [(&'static str, Edits)],
        policy: ConflictPolicy,
        after: Vec<FlowNode>,
    ) -> (Self, String) {
        let (dir, home) = (Scratch::new("clash"), Scratch::new("clash-home"));
        fs::write(home.0.join("gitconfig"), "").unwrap();
        fs::write(home.0.join("gitconfig-system"), "").unwrap();
        git_in(&dir.0, &home.0, &["init", "-q", "-b", "main"]);
        fs::write(dir.0.join("shared.txt"), "base\n").unwrap();
        fs::write(dir.0.join("gone.txt"), "base\n").unwrap();
        fs::write(dir.0.join("other.txt"), "base\n").unwrap();
        drop(project::create(&dir.0, project::tests::plain("Demo")).unwrap());
        git_in(&dir.0, &home.0, &["add", "-A"]);
        git_in(&dir.0, &home.0, &["commit", "-q", "-m", "base"]);
        let head = git_in(&dir.0, &home.0, &["rev-parse", "HEAD"]);
        let resolver: Arc<Mutex<Edits>> = Arc::new(Mutex::new(&[]));
        let mut rig = Self::rig(&dir, &home, writers, &resolver);
        let w = writer(rig.store());
        let mut nodes: Vec<FlowNode> = writers.iter().map(|(n, _)| agent(n, &w, &[])).collect();
        let deps: Vec<&str> = writers.iter().map(|(n, _)| *n).collect();
        nodes.push(joining(&deps, policy));
        nodes.extend(after);
        let id = rig.start_with(nodes, vec![], automatic());
        (
            Self {
                dir,
                home,
                resolver,
                rig,
                head,
            },
            id,
        )
    }

    pub(super) fn git_layer(dir: &Scratch, home: &Scratch) -> Git {
        Git::with_hooks(&dir.0, home.0.join("hooks"))
            .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
    }

    fn rig(
        dir: &Scratch,
        home: &Scratch,
        writers: &'static [(&'static str, Edits)],
        resolver: &Arc<Mutex<Edits>>,
    ) -> Rig {
        let resolver = resolver.clone();
        let fake = Fake {
            real: Some(Self::git_layer(dir, home)),
            on_agent: Some(Box::new(move |job: &AgentJob| {
                let edits = writers
                    .iter()
                    .find(|(node, _)| *node == job.node_id)
                    .map_or_else(|| *resolver.lock().unwrap(), |(_, edits)| *edits);
                apply(&job.workdir, edits);
            })),
            ..Fake::default()
        };
        let mut rig = Rig::with_fake(Store::open(&project::db_path(&dir.0)).unwrap(), fake);
        rig.patience = Duration::from_secs(120);
        rig
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.dir.0, &self.home.0, args)
    }

    fn folder(&self, id: &str) -> std::path::PathBuf {
        let conflict = self.rig.node(id, "merge").conflict.unwrap();
        conflict_folder(&self.dir.0, id, &conflict.tree).unwrap()
    }

    fn on_branch(&self, id: &str, file: &str) -> String {
        let branch = self.rig.run(id).branch;
        self.git(&["show", &format!("{branch}:{file}")])
    }

    /// The operator's checkout and branch are as they were.
    fn untouched(&self) {
        assert_eq!(self.git(&["rev-parse", "HEAD"]), self.head);
        assert_eq!(self.git(&["branch", "--show-current"]), "main");
        assert_eq!(self.git(&["status", "--porcelain"]), "");
    }

    fn gone(&self, id: &str) {
        let trees = self.dir.0.join(".saio").join("worktrees").join(id);
        let deadline = Instant::now() + Duration::from_secs(60);
        while trees.exists() {
            assert!(Instant::now() < deadline, "the worktrees were not removed");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub(super) fn git_in(dir: &std::path::Path, home: &std::path::Path, args: &[&str]) -> String {
    let out = Process::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn apply(dir: &std::path::Path, edits: &[(&str, Option<&str>)]) {
    for (file, text) in edits {
        match text {
            Some(text) => fs::write(dir.join(file), text).unwrap(),
            None => fs::remove_file(dir.join(file)).unwrap(),
        }
    }
}

const THREE: &[(&str, Edits)] = &[
    ("one", &[("shared.txt", Some("one\n"))]),
    ("two", &[("shared.txt", Some("two\n"))]),
    ("three", &[("shared.txt", Some("three\n"))]),
];

const TWO: &[(&str, Edits)] = &[
    (
        "one",
        &[("shared.txt", Some("one\n")), ("gone.txt", Some("kept\n"))],
    ),
    ("two", &[("shared.txt", Some("two\n")), ("gone.txt", None)]),
];

#[test]
fn successive_conflicts_are_resolved_by_hand_across_a_restart() {
    let (mut real, id) = Real::new(THREE, ConflictPolicy::Ask);
    assert_eq!(state_of(&real.rig, &id), OPEN);
    let folder = real.folder(&id);
    assert!(
        fs::read_to_string(folder.join("shared.txt"))
            .unwrap()
            .contains("<<<<<<< HEAD")
    );
    real.untouched();

    resolve(&mut real.rig, &id, ResolveHow::Continue);
    assert_eq!(state_of(&real.rig, &id), OPEN);
    assert_eq!(
        real.rig.node(&id, "merge").failure.as_deref(),
        Some("conflict_unresolved")
    );
    apply(&folder, &[("shared.txt", Some("one two\n"))]);

    // The app closes, and another one, which made no worktree itself, carries on.
    real.rig.engine.handle(Msg::Command(Command::Shutdown));
    assert!(folder.join("shared.txt").is_file());
    real.rig = Real::rig(&real.dir, &real.home, THREE, &real.resolver);
    real.rig.engine.handle(Msg::Tick);
    real.rig.send(Command::Resume(id.clone()));
    assert_eq!(state_of(&real.rig, &id), OPEN);
    resolve(&mut real.rig, &id, ResolveHow::Continue);
    let next = real.rig.node(&id, "merge").conflict.unwrap();
    assert!(next.branch.ends_with("/three-0"), "{next:?}");

    // Committed but never recorded: going on again does not commit it twice.
    apply(&folder, &[("shared.txt", Some("all\n"))]);
    let branch = real.rig.run(&id).branch;
    let layer = Real::git_layer(&real.dir, &real.home);
    layer.conclude_merge(&id, &branch, &next).unwrap();
    let tip = real.git(&["rev-parse", &branch]);
    resolve(&mut real.rig, &id, ResolveHow::Continue);
    assert_eq!(real.rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(real.git(&["rev-parse", &branch]), tip);
    assert_eq!(real.on_branch(&id, "shared.txt"), "all");
    real.untouched();
    real.gone(&id);
}

#[test]
fn an_agents_resolution_is_refused_unless_it_only_resolves() {
    let (mut real, id) = Real::new(TWO, ConflictPolicy::Ask);
    let both = ("shared.txt", Some("both\n"));
    let refused: [Edits; 3] = [
        // Markers left in.
        &[("gone.txt", None)],
        // The file without markers left as it was.
        &[("shared.txt", Some("both\n"))],
        // Another file changed.
        &[
            ("shared.txt", Some("both\n")),
            ("gone.txt", None),
            ("other.txt", Some("sneaky\n")),
        ],
    ];
    for edits in refused {
        // A fresh conflict, so one attempt does not help the next.
        real.rig.send(Command::Retry {
            run: id.clone(),
            node: "merge".into(),
        });
        *real.resolver.lock().unwrap() = edits;
        resolve(&mut real.rig, &id, BY_AGENT);
        assert_eq!(state_of(&real.rig, &id), OPEN, "{edits:?}");
        assert_eq!(
            real.rig.node(&id, "merge").failure.as_deref(),
            Some("conflict_unresolved"),
            "{edits:?}"
        );
    }

    // Staged, then put back in the folder: the index is compared too.
    real.rig.send(Command::Retry {
        run: id.clone(),
        node: "merge".into(),
    });
    let folder = real.folder(&id);
    apply(&folder, &[("other.txt", Some("staged\n"))]);
    git_in(&folder, &real.home.0, &["add", "other.txt"]);
    apply(
        &folder,
        &[("other.txt", Some("base\n")), both, ("gone.txt", None)],
    );
    resolve(&mut real.rig, &id, ResolveHow::Continue);
    assert_eq!(state_of(&real.rig, &id), OPEN);

    real.rig.send(Command::Cancel(id.clone()));
    assert_eq!(real.rig.node(&id, "merge").conflict, None);
    real.gone(&id);
    real.untouched();
}

#[test]
fn markers_committed_by_hand_are_not_taken_for_a_resolution() {
    let (mut real, id) = Real::new(TWO, ConflictPolicy::Ask);
    let folder = real.folder(&id);
    git_in(&folder, &real.home.0, &["add", "-A"]);
    git_in(&folder, &real.home.0, &["commit", "-q", "-m", "by hand"]);
    resolve(&mut real.rig, &id, ResolveHow::Continue);
    assert_eq!(state_of(&real.rig, &id), OPEN);
    assert_eq!(
        real.rig.node(&id, "merge").failure.as_deref(),
        Some("conflict_unresolved")
    );
    real.untouched();
}

#[test]
fn a_flow_that_asks_before_every_agent_does_not_start_a_resolver_by_itself() {
    let mut rig = Rig::new();
    rig.fake.vcs.open_conflicts.store(1, Ordering::SeqCst);
    let w = writer(rig.store());
    let nodes = vec![
        agent("one", &w, &[]),
        joining(&["one"], ConflictPolicy::AgentAuto),
    ];
    let settings = FlowSettings {
        mode: FlowMode::Manual,
        ..FlowSettings::default()
    };
    let id = rig.start_with(nodes, vec![], settings);
    rig.send(Command::Approve(pending(&rig, &id).id));
    assert_eq!(state_of(&rig, &id), OPEN);
    assert_eq!(rig.run(&id).totals.agent_runs, 1);
}

#[test]
fn a_reviewed_resolution_of_a_modify_delete_conflict_is_committed_on_approval() {
    let (mut real, id) = Real::new(TWO, ConflictPolicy::Ask);
    let conflict = real.rig.node(&id, "merge").conflict.unwrap();
    let plain: Vec<_> = conflict.files.iter().filter(|f| !f.markers).collect();
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0].path, "gone.txt");

    *real.resolver.lock().unwrap() = &[("shared.txt", Some("both\n")), ("gone.txt", None)];
    resolve(&mut real.rig, &id, BY_AGENT);
    assert_eq!(state_of(&real.rig, &id).1, Some(ConflictState::Review));
    let branch = real.rig.run(&id).branch;
    assert_eq!(real.git(&["rev-parse", &branch]), conflict.ours);

    real.rig.send(Command::Approve(pending(&real.rig, &id).id));
    assert_eq!(real.rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(real.on_branch(&id, "shared.txt"), "both");
    let files = real.git(&["ls-tree", "--name-only", &branch]);
    assert!(!files.contains("gone.txt"), "{files}");
    real.untouched();
    real.gone(&id);
}

#[test]
fn a_conflict_that_lost_a_race_releases_the_run_branch() {
    let mut fast = plain("fast", NodeKind::Integration, &["merge", "gate"]);
    fast.start_when = StartWhen::First;
    let (mut real, id) = Real::with_after(
        &[
            ("one", &[("shared.txt", Some("one\n"))]),
            ("two", &[("shared.txt", Some("two\n"))]),
        ],
        ConflictPolicy::Ask,
        vec![plain("gate", NodeKind::HumanApproval, &[]), fast],
    );
    assert_eq!(state_of(&real.rig, &id), OPEN);
    assert!(real.folder(&id).exists());
    let gate = pending(&real.rig, &id);
    real.rig.send(Command::Approve(gate.id));
    assert_eq!(state_of(&real.rig, &id), (NodeStatus::Skipped, None));
    assert_eq!(real.rig.run(&id).status, RunStatus::Succeeded);
    // Neither side of the lost merge is on the run branch.
    assert_eq!(real.on_branch(&id, "shared.txt"), "base");
    real.untouched();
    real.gone(&id);
}

#[test]
fn what_the_agent_changed_is_read_while_the_merge_is_still_open() {
    let (mut real, id) = Real::new(TWO, ConflictPolicy::Ask);
    *real.resolver.lock().unwrap() = &[("shared.txt", Some("both\n")), ("gone.txt", None)];
    resolve(&mut real.rig, &id, BY_AGENT);
    assert_eq!(state_of(&real.rig, &id).1, Some(ConflictState::Review));
    let run = real.rig.run(&id);
    let conflict = real.rig.node(&id, "merge").conflict.unwrap();
    let diffs = resolution_diffs(&real.dir.0, &id, &run.branch, &conflict).unwrap();
    assert_eq!(diffs.len(), conflict.files.len());
    let shared = diffs.iter().find(|d| d.path == "shared.txt").unwrap();
    assert!(
        shared.text.contains("\n+both") && shared.text.contains("\n-<<<<<<<"),
        "{}",
        shared.text
    );
    let sides = crate::run::conflict_sides(&run, "merge").unwrap();
    assert!(sides.incoming.is_some() && !sides.resolvers.is_empty());
    real.untouched();
}

#[test]
fn step_names_that_are_not_ref_names_run_on_real_git() {
    let mut publish = plain("Publicar PR", NodeKind::SourceControl, &["merge"]);
    publish.config.sc_action = SourceControlAction::Commit;
    let checks = pipeline("Testes finais", &["Publicar PR"], &["cargo test"]);
    let (real, id) = Real::with_after(
        &[
            ("Enviar código", &[("one.txt", Some("1\n"))]),
            ("enviar código", &[("two.txt", Some("2\n"))]),
            ("Construção 1", &[("three.txt", Some("3\n"))]),
        ],
        ConflictPolicy::Ask,
        vec![publish, checks],
    );
    assert_eq!(state_of(&real.rig, &id), DONE);
    assert_eq!(real.rig.run(&id).status, RunStatus::Succeeded);
    for (file, text) in [("one.txt", "1"), ("two.txt", "2"), ("three.txt", "3")] {
        assert_eq!(real.on_branch(&id, file), text);
    }
    let branches = real.git(&["branch", "--list", "saio/*", "--format=%(refname:short)"]);
    assert_eq!(branches.lines().count(), 4, "{branches}");
    real.untouched();
}
