use super::*;
use crate::error::Error;

#[test]
fn thread_records_only_a_safe_base_branch_when_its_tree_is_first_made() {
    use crate::run::thread::{ThreadCommand, ThreadSupervisor};

    for branch in [Some("feature/base"), None, Some("-unsafe")] {
        let seed = seeded("thread-base-branch", one_agent);
        let fake = Scripted::shared();
        *fake.git.current_branch_result.lock().unwrap() = Ok(branch.map(str::to_owned));
        let thread = seed
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: None,
                model_override: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            })
            .unwrap();
        let supervisor = ThreadSupervisor::spawn(
            &project::db_path(&seed.dir.0),
            &seed.app_db,
            &seed.dir.0,
            fake.clone(),
        )
        .unwrap();
        for turn in 1..=2 {
            supervisor.send(ThreadCommand::SendMessage {
                thread_id: thread.id.clone(),
                text: "Hello".into(),
                attachments: Vec::new(),
            });
            wait("thread turn settles", || {
                let saved = seed.ws.store.thread(&thread.id).unwrap();
                saved.active_turn == turn && saved.status == ThreadStatus::Idle
            });
            assert_eq!(
                seed.ws
                    .store
                    .thread(&thread.id)
                    .unwrap()
                    .base_branch
                    .as_deref(),
                branch.filter(|b| crate::run::git::is_safe_branch(b))
            );
            *fake.git.current_branch_result.lock().unwrap() = Ok(Some("another".into()));
        }
        assert_eq!(
            fake.git.git_calls.lock().unwrap().as_slice(),
            &["current_branch"]
        );
    }
}

#[test]
fn thread_git_actions_use_scripted_results_and_record_calls() {
    let git = ScriptedGit::default();
    let dir = Path::new("fake");
    let author = Author {
        name: "SAIO".into(),
        email: "saio@saio.invalid".into(),
    };
    *git.current_branch_result.lock().unwrap() = Ok(None);
    *git.changes_result.lock().unwrap() = Err("git_failed");
    *git.file_diff_result.lock().unwrap() = Err("worktree_failed");
    *git.commit_message_result.lock().unwrap() = Ok(false);
    *git.merge_into_base_result.lock().unwrap() = Err("merge_base_dirty");

    assert_eq!(git.current_branch(), Ok(None));
    assert_eq!(git.changes(dir, BASE), Err("git_failed"));
    assert_eq!(git.file_diff(dir, BASE, "a.txt"), Err("worktree_failed"));
    assert_eq!(git.commit_message(dir, &author, "Title\n\nBody"), Ok(false));
    assert_eq!(
        git.merge_into_base(dir, "saio/th/th", "main"),
        Err("merge_base_dirty")
    );
    assert_eq!(
        git.git_calls.lock().unwrap().as_slice(),
        &[
            "current_branch".to_owned(),
            format!("changes:fake:{BASE}"),
            format!("file_diff:fake:{BASE}:a.txt"),
            "commit_message:fake".into(),
            "merge_into_base:fake:saio/th/th:main".into(),
        ]
    );
    assert!(git.calls().is_empty());
}

#[test]
fn a_start_does_not_wait_for_git_and_a_second_one_is_refused() {
    let seed = seeded("start-async", one_agent);
    let fake = Scripted::shared();
    fake.git.hold.store(true, Ordering::SeqCst);
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
    let store = &seed.ws.store;

    // Git is held, and the call still returns at once.
    runner.start(&seed.task, &seed.flow).unwrap();
    assert!(runner.starting());
    assert!(runner.admitting());
    wait("git was asked", || fake.git.entered.load(Ordering::SeqCst));
    assert_eq!(
        runner.start(&seed.task, &seed.flow),
        Err(Error::Validation("run_active"))
    );
    assert!(store.runs().unwrap().is_empty(), "nothing exists yet");

    fake.git.hold.store(false, Ordering::SeqCst);
    wait("the run to succeed", || {
        store
            .runs()
            .unwrap()
            .first()
            .is_some_and(|r| r.status == RunStatus::Succeeded)
    });
    wait("the start to end", || !runner.starting());
    changed(&runner);
    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
    assert_eq!(store.tasks().unwrap()[0].status, TaskStatus::InProgress);
}

fn git_flow(profile: &str) -> Vec<FlowNode> {
    let mut nodes = one_agent(profile);
    let mut merge = FlowNode::new("merge", NodeKind::Integration);
    merge.depends_on = vec!["a".into()];
    nodes.push(merge);
    nodes
}

#[test]
fn a_refused_start_reports_its_code_and_creates_nothing() {
    let seed = seeded("start-refused", git_flow);
    let fake = Scripted::shared();
    *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake).unwrap();
    runner.start(&seed.task, &seed.flow).unwrap();
    assert_eq!(failure(&runner), "not_a_git_repo");
    wait("the start to end", || !runner.starting());
    assert!(seed.ws.store.runs().unwrap().is_empty());
    // The flag is clear, so the operator can try again.
    assert!(runner.start(&seed.task, &seed.flow).is_ok());
    wait("the second start to end", || !runner.starting());
}

mod runner_tests {
    use super::super::*;
    use crate::run::{Command, Engine, Msg};
    use crate::store::Store;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    fn close_while_held(runner: Runner, held: &AtomicBool) {
        let closing = runner.closing.clone();
        let (done, finished) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            drop(runner);
            let _ = done.send(());
        });
        wait("shutdown to start", || closing.load(Ordering::SeqCst));
        let early = finished.recv_timeout(Duration::from_millis(100));
        held.store(false, Ordering::SeqCst);
        worker.join().unwrap();
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    }

    fn codes(runner: &Runner) -> Vec<&'static str> {
        runner
            .notices()
            .filter_map(|n| match n {
                Notice::Failed(error)
                | Notice::BackgroundFailed(error)
                | Notice::StartRefused { error, .. } => Some(error.code()),
                Notice::Changed(_)
                | Notice::Started(_)
                | Notice::ThreadRunStarted { .. }
                | Notice::StartQueued
                | Notice::QueueChanged => None,
            })
            .collect()
    }

    #[test]
    fn a_start_that_panics_still_reports_and_clears_its_flag() {
        let seed = seeded("start-panic", one_agent);
        let fake = Scripted::shared();
        fake.git.panic_inspect.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        assert_eq!(failure(&runner), "invalid_state");
        wait("the start to end", || !runner.starting());
        assert!(seed.ws.store.runs().unwrap().is_empty());

        // The operator can try again.
        fake.git.panic_inspect.store(false, Ordering::SeqCst);
        runner.start(&seed.task, &seed.flow).unwrap();
        wait("the run to succeed", || {
            seed.ws
                .store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Succeeded)
        });
    }

    #[test]
    fn a_start_that_ends_while_the_runner_closes_leaves_its_run_interrupted() {
        let seed = seeded("start-closing", one_agent);
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        wait("git was asked", || fake.git.entered.load(Ordering::SeqCst));
        close_while_held(runner, &fake.git.hold);
        wait("the run to be interrupted", || {
            seed.ws
                .store
                .runs()
                .unwrap()
                .first()
                .is_some_and(|r| r.status == RunStatus::Interrupted)
        });
        assert!(seed.ws.store.active_run().unwrap().is_none());
        assert!(fake.launched.lock().unwrap().is_empty(), "it never began");
    }

    #[test]
    fn a_resume_waiting_to_write_counts_as_admitting() {
        let seed = seeded("resume-admitting", one_agent);
        let fake = Scripted::shared();
        let store = &seed.ws.store;
        let run = seed.prepare(fake.git.as_ref()).unwrap();
        store.interrupt_runs().unwrap();
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();

        store.begin().unwrap();
        runner.send(Command::Resume(run.id.clone()));
        let admitting = runner.admitting();
        store.rollback().unwrap();
        assert!(admitting);
        assert!(!runner.starting());

        wait("resume to admit the run", || !runner.admitting());
        wait("the run to finish", || {
            store.run(&run.id).unwrap().status == RunStatus::Succeeded
        });
    }

    #[test]
    fn a_queued_begin_does_not_launch_when_the_runner_is_closing() {
        let seed = seeded("begin-closing", one_agent);
        let fake = Scripted::shared();
        let store = &seed.ws.store;
        let run = seed.prepare(fake.git.as_ref()).unwrap();
        let (tx, rx) = mpsc::channel();
        let (notices, _) = mpsc::channel();
        let engine_store = Store::open(&project::db_path(&seed.dir.0)).unwrap();
        let engine = Engine::new(engine_store, fake, tx.clone(), notices);

        tx.send(Msg::Command(Command::Begin(run.id.clone())))
            .unwrap();
        tx.send(Msg::Command(Command::Shutdown)).unwrap();
        engine.run_loop(rx, Arc::new(AtomicBool::new(true)));

        assert_eq!(store.run(&run.id).unwrap().status, RunStatus::Interrupted);
        assert!(
            store
                .events(&run.id)
                .unwrap()
                .iter()
                .all(|event| event.kind != EventKind::RunStarted)
        );
    }

    #[test]
    fn a_run_left_queued_by_a_closed_app_is_interrupted_when_the_project_opens() {
        let seed = seeded("queued-reopen", one_agent);
        // What a close in the instant between a start and its begin leaves behind.
        let run = seed.prepare(&ScriptedGit::default()).unwrap();
        let Seed { dir, ws, .. } = seed;
        assert_eq!(ws.store.run(&run.id).unwrap().status, RunStatus::Queued);
        drop(ws);
        let reopened = project::tests::open_when_free(&dir.0);
        assert_eq!(
            reopened.store.run(&run.id).unwrap().status,
            RunStatus::Interrupted
        );
        assert!(reopened.store.active_run().unwrap().is_none());
    }

    #[test]
    fn the_worktrees_an_interrupted_run_left_are_removed_when_the_project_opens_again() {
        let seed = seeded("sweep", one_agent);
        let store = &seed.ws.store;
        let fake = Scripted::shared();
        let left = seed.prepare(fake.git.as_ref()).unwrap();
        store.interrupt_runs().unwrap();
        let mut done = store.run(&left.id).unwrap();
        done.id = "run-finished".into();
        done.status = RunStatus::Succeeded;
        store.save_run(&done).unwrap();

        fake.git.hold_remove.store(true, Ordering::SeqCst);
        let runner =
            Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
        close_while_held(runner, &fake.git.hold_remove);
        // Only the interrupted run is swept: a finished run's leftovers are not a recovery.
        assert_eq!(*fake.git.removed.lock().unwrap(), vec![left.id.clone()]);
    }

    #[test]
    fn the_waker_is_called_for_every_notice() {
        let seed = seeded("waker", super::git_flow);
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        runner.on_notice(Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }));

        runner.start(&seed.task, &seed.flow).unwrap();
        wait("the refusal's wake-up", || {
            count.load(Ordering::SeqCst) == 1
        });
        assert_eq!(codes(&runner), ["not_a_git_repo"]);
        // A command the engine answers is a notice too, with nothing else going on.
        runner.send(Command::Cancel("run-nope".into()));
        wait("the command's wake-up", || {
            count.load(Ordering::SeqCst) == 2
        });
        assert_eq!(codes(&runner), ["not_found"]);
    }
}
