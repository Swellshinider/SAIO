//! Git: starting, worktrees, integration and source control, on the fake and on real Git.

use super::*;

// ---- Git: starting, worktrees, integration, source control ------------------------------

/// A profile that may write, so its changes are committed.
pub(super) fn writer(store: &Store) -> String {
    let mut input = agent_input("Wanda Worker", "worker");
    input.limits.max_instances = 4;
    input.permissions.filesystem.write = true;
    store.create_agent(input).unwrap().id
}

pub(super) fn instances(mut node: FlowNode, n: u32) -> FlowNode {
    node.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: n,
        max_instances: n,
        concurrency_cap: n,
    };
    node
}

pub(super) fn automatic() -> FlowSettings {
    FlowSettings {
        mode: FlowMode::Automatic,
        ..FlowSettings::default()
    }
}

/// `work`, an integration of it, and the source control step after that.
pub(super) fn shipping(rig: &Rig) -> Vec<FlowNode> {
    let w = writer(rig.store());
    vec![
        agent("work", &w, &[]),
        plain("merge", NodeKind::Integration, &["work"]),
        plain("ship", NodeKind::SourceControl, &["merge"]),
    ]
}

pub(super) fn detail_of(rig: &Rig, run: &str, kind: EventKind) -> Vec<Option<String>> {
    rig.store()
        .events(run)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.detail)
        .collect()
}

fn fake_dir(run: &str, name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from("fake").join(run).join(name)
}

#[test]
fn a_run_needs_git_a_repository_with_a_commit_and_gh_for_source_control() {
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let make = |nodes: Vec<FlowNode>| {
        let flow = FlowInput {
            name: "F".into(),
            description: String::new(),
            nodes,
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        store.create_flow(flow).unwrap().id
    };
    let plain_flow = make(vec![agent("a", &w, &[])]);
    let shipping = make(vec![
        agent("a", &w, &[]),
        plain("merge", NodeKind::Integration, &["a"]),
        plain("ship", NodeKind::SourceControl, &["merge"]),
    ]);
    let vcs = &rig.fake.vcs;
    let try_run = |flow: &str| prepare(store, rig.fake.vcs(), &task.id, flow).map(|r| r.id);

    for code in ["git_missing", "not_a_git_repo"] {
        *vcs.repo.lock().unwrap() = Err(code);
        assert_eq!(try_run(&shipping), Err(Error::Validation(code)));
    }
    *vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: false,
    });

    // gh is needed only for a flow that opens a pull request.
    vcs.gh.store(false, Ordering::SeqCst);
    assert_eq!(try_run(&shipping), Err(Error::Validation("gh_missing")));
    assert!(store.runs().unwrap().is_empty(), "nothing was created");
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::Open);
    // Flows without Git operations fall back to directory snapshots when Git is unavailable.
    *vcs.repo.lock().unwrap() = Err("not_a_git_repo");
    let non_git = try_run(&plain_flow).unwrap();
    assert_eq!(
        store.run(&non_git).unwrap().workspace_mode,
        WorkspaceMode::DirectorySnapshot
    );
    store.interrupt_runs().unwrap();
    *vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: false,
    });
    let run = try_run(&plain_flow).unwrap();
    store.interrupt_runs().unwrap();
    assert!(store.run(&run).is_ok());
    vcs.gh.store(true, Ordering::SeqCst);
    assert!(try_run(&shipping).is_ok());
}

#[test]
fn a_run_records_the_base_commit_and_branch_and_warns_about_uncommitted_changes() {
    let mut rig = Rig::new();
    *rig.fake.vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: true,
    });
    let w = writer(rig.store());
    let id = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let run = rig.run(&id);
    assert_eq!(run.base_commit, BASE);
    assert_eq!(run.base_branch, "main");
    assert_eq!(
        run.branch,
        format!("saio/{}-{}", run.task_id().unwrap(), id)
    );
    assert_eq!(
        rig.kinds(&id),
        vec![EventKind::RunCreated, EventKind::Warning]
    );
    assert_eq!(
        detail_of(&rig, &id, EventKind::Warning),
        vec![Some("uncommitted_changes".to_owned())]
    );
    // Uncommitted changes never block the run.
    rig.send(Command::Begin(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_node_id_that_could_escape_a_ref_or_a_path_is_refused_at_start() {
    let rig = Rig::new();
    let store = rig.store();
    let w = writer(store);
    let task = store.create_task(task_input("T")).unwrap();
    let mut refused = 0;
    for bad in ["..", "-x", "a..b", "Upper", "a b", "a/b", "x.lock"] {
        for kind in [
            NodeKind::Agent,
            NodeKind::TestPipeline,
            NodeKind::Integration,
        ] {
            let mut node = plain(bad, kind, &[]);
            node.profile_id = (kind == NodeKind::Agent).then(|| w.clone());
            let flow = FlowInput {
                name: "F".into(),
                description: String::new(),
                nodes: vec![node],
                rework_edges: vec![],
                settings: FlowSettings::default(),
            };
            // A definition the editor refuses never reaches a run at all.
            let Ok(flow) = store.create_flow(flow) else {
                continue;
            };
            assert_eq!(
                prepare(store, rig.fake.vcs(), &task.id, &flow.id).unwrap_err(),
                Error::Validation("node_not_runnable"),
                "{bad} {kind:?}"
            );
            refused += 1;
        }
    }
    assert!(refused > 0, "the flow editor accepts these ids");
    assert!(store.runs().unwrap().is_empty());
}

#[test]
fn every_instance_runs_in_its_own_worktree_and_a_writer_is_committed_as_its_profile() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let r = worker(rig.store());
    let id = rig.start(
        vec![
            instances(agent("work", &w, &[]), 2),
            agent("look", &r, &["work"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let vcs = &rig.fake.vcs;

    for n in 0..2 {
        let tree = vcs.tree(&format!("work-{n}"));
        assert_eq!(tree.branch, Some(format!("saio/{id}/work-{n}")));
        assert_eq!((tree.start, tree.base), (None, BASE.to_owned()));
        assert!(tree.merge.is_empty());
    }
    let look = vcs.tree("look-0");
    assert_eq!(look.branch, Some(format!("saio/{id}/look-0")));

    // Each job ran where its worktree is.
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    assert_eq!(dirs.len(), 3);
    for (node, dir) in dirs {
        let known = [
            fake_dir(&id, "work-0"),
            fake_dir(&id, "work-1"),
            fake_dir(&id, "look-0"),
        ];
        assert!(known.contains(&dir), "{node} {dir:?}");
    }

    // The writer's two instances are committed as the profile, the reader's is discarded.
    let commits = vcs.commits.lock().unwrap().clone();
    assert_eq!(commits.len(), 2);
    for (dir, author, message) in commits {
        assert!(dir == fake_dir(&id, "work-0") || dir == fake_dir(&id, "work-1"));
        assert_eq!(author.name, "Wanda Worker");
        assert_eq!(author.email, format!("{w}@saio.invalid"));
        assert!(message.starts_with("saio: "), "{message}");
    }
    assert_eq!(*vcs.discards.lock().unwrap(), vec![fake_dir(&id, "look-0")]);
}

#[test]
fn any_role_whose_profile_writes_is_committed() {
    let mut rig = Rig::new();
    let mut input = agent_input("Reviewer", "reviewer");
    input.output_schema = "ReviewReport.v1".into();
    input.permissions.filesystem.write = true;
    let p = rig.store().create_agent(input).unwrap().id;
    let reader = worker(rig.store());
    // An old document's override is ignored either way.
    let node = agent("a", &p, &[]);
    let id = rig.start(vec![node, agent("b", &reader, &["a"])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let commits = rig.fake.vcs.commits.lock().unwrap().clone();
    assert_eq!(commits.len(), 1, "only `a` may write");
    assert!(commits[0].0.ends_with("a-0"));
    assert!(rig.fake.vcs.discards.lock().unwrap()[0].ends_with("b-0"));
}

#[test]
fn integration_merges_the_writers_in_node_order_and_later_stages_start_from_the_run_branch() {
    let mut rig = Rig::new();
    let (w, r) = (writer(rig.store()), worker(rig.store()));
    let id = rig.start(
        vec![
            agent("plan", &r, &[]),
            agent("one", &w, &["plan"]),
            agent("two", &w, &["plan"]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            agent("review", &r, &["merge"]),
            pipeline("tests", &["merge"], &["cargo test"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    let vcs = &rig.fake.vcs;

    // The run branch comes from the base commit, with the writers merged, never the planner.
    let merge = vcs.tree("merge-0");
    assert_eq!(merge.branch.as_deref(), Some(run.branch.as_str()));
    assert_eq!(
        (merge.start.clone(), merge.base.clone()),
        (None, BASE.to_owned())
    );
    assert_eq!(
        merge.merge,
        vec![format!("saio/{id}/one-0"), format!("saio/{id}/two-0")]
    );
    // The first stage starts from the base commit, later stages from the run branch.
    assert_eq!(vcs.tree("one-0").start, None);
    let review = vcs.tree("review-0");
    assert_eq!(review.start.as_deref(), Some(run.branch.as_str()));
    assert!(review.merge.is_empty());
    // The tests run detached, on the run branch, and carry that folder.
    let tests = vcs.tree("tests-0");
    assert_eq!(tests.branch, None);
    assert_eq!(tests.start.as_deref(), Some(run.branch.as_str()));
    // The integration already put the writers on the run branch.
    assert!(tests.merge.is_empty());
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    let tested = dirs.iter().find(|(node, _)| node == "tests").unwrap();
    assert_eq!(tested.1, fake_dir(&id, "tests-0"));
}

#[test]
fn tests_without_an_integration_run_on_the_merged_work_they_follow() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let id = rig.start(
        vec![
            instances(agent("work", &w, &[]), 2),
            pipeline("tests", &["work"], &["cargo test"]),
        ],
        vec![],
    );
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let tests = rig.fake.vcs.tree("tests-0");
    assert_eq!(tests.start, None);
    assert_eq!(tests.merge.len(), 2);
}

#[test]
fn a_conflict_fails_integration_with_its_code_and_a_retry_can_succeed() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.vcs.conflict.store(true, Ordering::SeqCst);
    let id = rig.start(
        vec![
            agent("one", &w, &[]),
            agent("two", &w, &[]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            agent("after", &w, &["merge"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    let merge = run.node("merge").unwrap();
    assert_eq!(merge.status, NodeStatus::Blocked);
    assert_eq!(merge.failure.as_deref(), Some("merge_conflict"));
    assert_eq!(
        detail_of(&rig, &id, EventKind::NodeFailed),
        vec![Some("merge_conflict".to_owned())]
    );
    assert_eq!(run.node("after").unwrap().status, NodeStatus::Pending);
    assert_eq!(rig.task().status, TaskStatus::Blocked);

    rig.fake.vcs.conflict.store(false, Ordering::SeqCst);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "merge".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_worktree_that_cannot_be_made_fails_the_node_before_the_agent_runs() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    rig.fake.vcs.tree_fails.store(true, Ordering::SeqCst);
    let id = rig.start(vec![agent("a", &w, &[])], vec![]);
    let node = rig.node(&id, "a");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("worktree_failed"));
    assert!(rig.fake.launched().is_empty());
}

#[test]
fn drift_is_recorded_when_integration_is_reached_and_the_run_goes_on_without_rebasing() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    *rig.fake.vcs.head.lock().unwrap() = "f".repeat(40);
    let id = rig.start(
        vec![
            agent("work", &w, &[]),
            plain("merge", NodeKind::Integration, &["work"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.base_commit, BASE, "the base commit is not moved");
    let drift: Vec<_> = rig
        .store()
        .events(&id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EventKind::Drift)
        .collect();
    assert_eq!(drift.len(), 1);
    assert_eq!(drift[0].detail.as_deref(), Some("integration"));
    assert_eq!(drift[0].node_id.as_deref(), Some("merge"));
    assert_eq!(rig.fake.vcs.tree("merge-0").base, BASE);
}

#[test]
fn no_drift_is_recorded_when_head_is_the_base_commit() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    assert!(!rig.kinds(&id).contains(&EventKind::Drift));
}

#[test]
fn a_push_and_a_pull_request_each_ask_for_their_own_approval_even_in_automatic_mode() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let fake = rig.fake.clone();
    let vcs = &fake.vcs;

    // Nothing leaves the machine before the operator says so.
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.node(&id, "ship").status, NodeStatus::AwaitingApproval);
    let push = pending(&rig, &id);
    assert_eq!(push.action, ApprovalAction::Push);
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 0);

    rig.send(Command::Approve(push.id.clone()));
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 1);
    assert!(vcs.pr_created.lock().unwrap().is_empty());
    // The push approval does not cover the pull request.
    let pr = pending(&rig, &id);
    assert_eq!(pr.action, ApprovalAction::OpenPullRequest);
    assert_ne!(pr.id, push.id);
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);

    rig.send(Command::Approve(pr.id));
    let created = vcs.pr_created.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    let run = rig.run(&id);
    assert_eq!(created[0].0, run.branch);
    assert_eq!(created[0].1, "main", "the branch the run started on");
    assert_eq!(created[0].2, "Do it", "the task title, as data");
    assert!(created[0].3.contains(&id));
    assert_eq!(run.status, RunStatus::Succeeded);
    let kinds = rig.kinds(&id);
    assert!(kinds.contains(&EventKind::BranchPushed));
    assert!(kinds.contains(&EventKind::PullRequestOpened));
    assert_eq!(rig.store().approvals(&id).unwrap().len(), 2);
}

#[test]
fn a_rejected_push_blocks_the_node_and_pushes_nothing_until_it_is_approved_again() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    let first = pending(&rig, &id);
    rig.send(Command::Reject(first.id.clone()));
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("approval_rejected"));
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);

    rig.send(Command::Retry {
        run: id.clone(),
        node: "ship".into(),
    });
    let second = pending(&rig, &id);
    assert_eq!(second.action, ApprovalAction::Push);
    assert_ne!(second.id, first.id, "a retry asks again");
}

#[test]
fn a_push_that_fails_blocks_the_node_with_its_code() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    rig.fake.vcs.push_fails.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    rig.send(Command::Approve(pending(&rig, &id).id));
    let node = rig.node(&id, "ship");
    assert_eq!(node.status, NodeStatus::Blocked);
    assert_eq!(node.failure.as_deref(), Some("push_failed"));
    assert!(!rig.kinds(&id).contains(&EventKind::BranchPushed));
}

#[test]
fn after_an_interruption_what_the_remote_already_has_is_skipped() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    let id = rig.start_with(nodes, vec![], automatic());
    rig.send(Command::Approve(pending(&rig, &id).id));
    let pr = pending(&rig, &id);
    assert_eq!(pr.action, ApprovalAction::OpenPullRequest);
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 1);

    // The app closes before the pull request is opened.
    rig.send(Command::Shutdown);
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(
        rig.store().approval(&pr.id).unwrap().status,
        ApprovalStatus::Withdrawn
    );

    // Resuming finds the branch on the remote, so only the pull request is asked.
    rig.send(Command::Resume(id.clone()));
    assert_eq!(
        rig.fake.vcs.pushes.load(Ordering::SeqCst),
        1,
        "not pushed twice"
    );
    let again = pending(&rig, &id);
    assert_eq!(again.action, ApprovalAction::OpenPullRequest);
    assert_ne!(again.id, pr.id);
    assert_eq!(
        detail_of(&rig, &id, EventKind::Reconciled),
        vec![Some("push".to_owned())]
    );
    assert_eq!(rig.node(&id, "work").status, NodeStatus::Succeeded);
    assert_eq!(
        rig.fake.launched(),
        vec!["work"],
        "finished nodes are not rerun"
    );

    rig.send(Command::Approve(again.id));
    assert_eq!(rig.fake.vcs.pr_created.lock().unwrap().len(), 1);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_branch_and_a_pull_request_that_already_exist_ask_for_nothing() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    rig.fake.vcs.pushed.store(true, Ordering::SeqCst);
    rig.fake.vcs.pull_request.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(rig.store().approvals(&id).unwrap().is_empty());
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);
    assert!(rig.fake.vcs.pr_created.lock().unwrap().is_empty());
    assert_eq!(
        detail_of(&rig, &id, EventKind::Reconciled),
        vec![Some("push".to_owned()), Some("pull_request".to_owned())]
    );
}

#[test]
fn drift_is_recorded_before_the_push_is_asked() {
    let mut rig = Rig::new();
    let nodes = shipping(&rig);
    *rig.fake.vcs.head.lock().unwrap() = "e".repeat(40);
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(
        detail_of(&rig, &id, EventKind::Drift),
        vec![Some("integration".to_owned()), Some("push".to_owned())]
    );
    assert_eq!(pending(&rig, &id).action, ApprovalAction::Push);
}

#[test]
fn worktrees_are_removed_when_a_run_succeeds_fails_is_cancelled_or_is_interrupted() {
    fn removed_for(rig: &mut Rig, id: &str) {
        let id = id.to_owned();
        rig.until(move |rig| rig.fake.vcs.removed().contains(&id));
    }

    let mut rig = Rig::new();
    let w = writer(rig.store());
    let done = rig.start(vec![agent("a", &w, &[])], vec![]);
    assert_eq!(rig.run(&done).status, RunStatus::Succeeded);
    removed_for(&mut rig, &done);

    // Failed: the budget stops it.
    rig.store()
        .save_budget(&Budget {
            max_total_tokens: 100,
            on_threshold: BudgetAction::Stop,
            ..Budget::default()
        })
        .unwrap();
    rig.fake.script("a", vec![spent(0.0, 90)]);
    let nodes = chain(&rig);
    let failed = rig.start(nodes, vec![]);
    assert_eq!(rig.run(&failed).status, RunStatus::Failed);
    removed_for(&mut rig, &failed);

    // Cancelled while an agent runs.
    rig.fake.script("a", vec![Step::Hang]);
    let cancelled = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let seen = rig.fake.started();
    rig.engine
        .handle(Msg::Command(Command::Begin(cancelled.clone())));
    rig.until(|rig| rig.fake.started() == seen + 1);
    rig.engine
        .handle(Msg::Command(Command::Cancel(cancelled.clone())));
    removed_for(&mut rig, &cancelled);

    // Interrupted by the app closing: removed before the engine returns.
    rig.fake.script("a", vec![Step::Hang]);
    let cut = rig.prepare(vec![agent("a", &w, &[])], vec![], FlowSettings::default());
    let seen = rig.fake.started();
    rig.engine.handle(Msg::Command(Command::Begin(cut.clone())));
    rig.until(|rig| rig.fake.started() == seen + 1);
    rig.engine.handle(Msg::Command(Command::Shutdown));
    assert!(rig.fake.vcs.removed().contains(&cut));
}

// ---- Real Git under the engine -------------------------------------------------------

#[test]
fn a_run_on_a_real_repository_integrates_the_workers_and_leaves_the_project_alone() {
    use std::process::Command as Process;

    let (dir, home) = (Scratch::new("real"), Scratch::new("real-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Process::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let _workspace = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    let hooks = home.0.join("repo-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let marker = home.0.join("workflow-hook");
    let hook = hooks.join("pre-commit");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho hook >> '{}'\n",
            marker.to_string_lossy().replace('\\', "/")
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&[
        "config",
        "core.hooksPath",
        &hooks.to_string_lossy().replace('\\', "/"),
    ]);
    let real = super::git::Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let conversation_git = real.clone();
    let project_root = dir.0.clone();
    let project_db = project::db_path(&dir.0);
    let fake = Fake {
        real: Some(real),
        on_agent: Some(Box::new(move |job: &AgentJob| {
            fs::write(job.workdir.join(format!("{}.txt", job.node_id)), "work\n").unwrap();
            // A conversation refreshes with a changed live policy while the agent is running.
            let store = Store::open(&project_db).unwrap();
            let mut policy = store.tool_policy().unwrap();
            policy.git_hooks = true;
            policy.remote = "conversation".into();
            store.save_tool_policy(&policy).unwrap();
            conversation_git
                .with_policy(&policy)
                .changes(&project_root, "HEAD")
                .unwrap();
        })),
        ..Fake::default()
    };
    let mut rig = Rig::with_fake(Store::open(&project::db_path(&dir.0)).unwrap(), fake);
    rig.patience = Duration::from_secs(120);
    let w = writer(rig.store());
    let id = rig.start(
        vec![
            agent("one", &w, &[]),
            agent("two", &w, &[]),
            plain("merge", NodeKind::Integration, &["one", "two"]),
            // A second integration rebuilds the run branch while the first one's worktree exists.
            plain("merge-again", NodeKind::Integration, &["merge"]),
            pipeline("tests", &["merge-again"], &["cargo test"]),
        ],
        vec![],
    );
    let run = rig.run(&id);
    let trail: Vec<_> = rig
        .store()
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.base_commit, head);
    assert!(!run.tool_policy.git_hooks);
    assert_eq!(run.tool_policy.remote, "origin");
    assert!(
        !marker.exists(),
        "conversation policy cannot enable the workflow's hooks"
    );

    // The run branch holds both workers' files and the base.
    let files = git(&["ls-tree", "-r", "--name-only", &run.branch]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["a.txt", "one.txt", "two.txt"]
    );
    let author = git(&["log", "-1", "--format=%an", &format!("saio/{id}/one-0")]);
    assert_eq!(author, "Wanda Worker");
    // The tests ran where the merged work is.
    let dirs = rig.fake.workdirs.lock().unwrap().clone();
    let tested = dirs.iter().find(|(node, _)| node == "tests").unwrap();
    assert!(
        tested
            .1
            .ends_with(std::path::Path::new(&id).join("tests-0"))
    );

    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["branch", "--show-current"]), "main");
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("one.txt").exists());

    // The worktrees go away once the run ended, the branches stay.
    let trees = dir.0.join(".saio").join("worktrees").join(&id);
    let deadline = Instant::now() + Duration::from_secs(60);
    while trees.exists() {
        assert!(Instant::now() < deadline, "the worktrees were not removed");
        std::thread::sleep(Duration::from_millis(50));
    }
    let branches = git(&["branch", "--list", "saio/*", "--format=%(refname:short)"]);
    assert_eq!(branches.lines().count(), 3, "{branches}");
}

/// [`shipping`], with how the source control step is set.
fn publishing(rig: &Rig, skip_approval: bool, merge_pr: bool) -> Vec<FlowNode> {
    let mut nodes = shipping(rig);
    nodes[2].config.skip_approval = skip_approval;
    nodes[2].config.merge_pr = merge_pr;
    nodes
}

#[test]
fn a_step_that_skips_approval_publishes_and_merges_with_no_stop() {
    for merge in [false, true] {
        let mut rig = Rig::new();
        let nodes = publishing(&rig, true, merge);
        let id = rig.start_with(nodes, vec![], automatic());
        assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
        assert!(rig.store().approvals(&id).unwrap().is_empty());
        let vcs = &rig.fake.vcs;
        assert_eq!(vcs.pushes.load(Ordering::SeqCst), 1);
        assert_eq!(vcs.pr_created.lock().unwrap().len(), 1);
        assert_eq!(vcs.merges.load(Ordering::SeqCst), usize::from(merge));
        assert_eq!(
            rig.kinds(&id).contains(&EventKind::PullRequestMerged),
            merge
        );
    }
}

#[test]
fn a_step_forces_its_push_and_merges_its_way_only_when_set_to() {
    for (force, method) in [(false, MergeMethod::Merge), (true, MergeMethod::Rebase)] {
        let mut rig = Rig::new();
        let mut policy = rig.store().tool_policy().unwrap();
        policy.remote = "upstream".into();
        rig.store().save_tool_policy(&policy).unwrap();
        let mut nodes = publishing(&rig, true, true);
        nodes[2].config.force_push = force;
        nodes[2].config.merge_method = method;
        let id = rig.start_with(nodes, vec![], automatic());
        assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
        let calls = rig.fake.vcs.git_calls.lock().unwrap().clone();
        assert!(calls.contains(&format!("push:{force}")), "{calls:?}");
        let merged = format!("merge_pull_request:{}", method.key());
        assert!(calls.contains(&merged), "{calls:?}");
        // Git works with the settings of the policy the run started with.
        assert!(
            calls.contains(&"configure:upstream".to_owned()),
            "{calls:?}"
        );
    }
}

#[test]
fn a_run_started_on_no_branch_opens_its_pull_request_on_the_default_one() {
    let mut rig = Rig::new();
    *rig.fake.vcs.current_branch_result.lock().unwrap() = Ok(None);
    let nodes = publishing(&rig, true, false);
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.run(&id).base_branch, "");
    assert_eq!(rig.fake.vcs.pr_created.lock().unwrap()[0].1, "");
}

#[test]
fn publishing_and_start_approvals_expire_when_the_step_says_so() {
    for hours in [None, Some(2)] {
        let mut rig = Rig::new();
        let mut nodes = publishing(&rig, false, false);
        nodes[2].config.expiry_hours = hours;
        let id = rig.start_with(nodes, vec![], automatic());
        let push = pending(&rig, &id);
        assert_eq!(push.action, ApprovalAction::Push);
        assert_eq!(push.expires_at.is_some(), hours.is_some());

        let mut rig = Rig::new();
        let mut nodes = publishing(&rig, true, false);
        nodes[0].approval_required = true;
        nodes[0].config.expiry_hours = hours;
        let id = rig.start_with(nodes, vec![], automatic());
        let start = pending(&rig, &id);
        assert_eq!(start.action, ApprovalAction::StartNode);
        assert_eq!(start.expires_at.is_some(), hours.is_some());
    }
}

#[test]
fn a_merge_asks_for_its_own_approval() {
    let mut rig = Rig::new();
    let nodes = publishing(&rig, false, true);
    let id = rig.start_with(nodes, vec![], automatic());
    for action in [
        ApprovalAction::Push,
        ApprovalAction::OpenPullRequest,
        ApprovalAction::MergePullRequest,
    ] {
        let approval = pending(&rig, &id);
        assert_eq!(approval.action, action);
        assert_eq!(approval.branch, Some(rig.run(&id).branch));
        assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 0);
        rig.send(Command::Approve(approval.id));
    }
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.vcs.merges.load(Ordering::SeqCst), 1);
}

#[test]
fn a_merged_pull_request_is_not_published_again_when_its_branch_is_gone() {
    let mut rig = Rig::new();
    let nodes = publishing(&rig, false, true);
    rig.fake.vcs.merged.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert!(rig.store().approvals(&id).unwrap().is_empty());
    assert_eq!(rig.fake.vcs.pushes.load(Ordering::SeqCst), 0);
    assert!(rig.fake.vcs.pr_created.lock().unwrap().is_empty());
    assert_eq!(
        detail_of(&rig, &id, EventKind::Reconciled),
        ["push", "pull_request", "merge"].map(|d| Some(d.to_owned()))
    );
}

#[test]
fn a_failed_merge_blocks_the_step_and_a_retry_only_merges() {
    let mut rig = Rig::new();
    let nodes = publishing(&rig, true, true);
    rig.fake.vcs.merge_fails.store(true, Ordering::SeqCst);
    let id = rig.start_with(nodes, vec![], automatic());
    let step = rig.node(&id, "ship");
    assert_eq!(step.status, NodeStatus::Blocked);
    assert_eq!(step.failure.as_deref(), Some("pr_merge_failed"));

    rig.fake.vcs.merge_fails.store(false, Ordering::SeqCst);
    rig.send(Command::Retry {
        run: id.clone(),
        node: "ship".into(),
    });
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let vcs = &rig.fake.vcs;
    assert_eq!(vcs.pushes.load(Ordering::SeqCst), 1);
    assert_eq!(vcs.pr_created.lock().unwrap().len(), 1);
    assert_eq!(vcs.merges.load(Ordering::SeqCst), 1);
}
