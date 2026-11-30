//! A small scripted backend for tests outside the engine (the Runs screen and the app).
//! Agents succeed at once unless a node is scripted to fail, and Git answers from fields
//! and touches nothing on disk. `hold` makes Git's first question wait, as a slow repository
//! does. The engine has its own, richer fake in `tests.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{
    AgentFailure, AgentJob, AgentResult, Author, Backend, Failure, Notice, Repo, Runner, TestJob,
    TestResult, TreeSpec, Vcs,
};
use crate::model::*;
use crate::project::{self, Workspace, tests::Scratch};
use crate::store::tests::{agent_input, task_input};

pub const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

#[derive(Default)]
pub struct Scripted {
    pub git: ScriptedGit,
    /// Nodes whose agent fails with this code.
    pub failing: Mutex<HashMap<String, Failure>>,
    /// Agents run until this is cleared, or until the engine stops them.
    pub hold_agent: AtomicBool,
    /// Node ids in the order their agents started.
    pub launched: Mutex<Vec<String>>,
}

pub struct ScriptedGit {
    /// `inspect` waits while this is set. It is the question `prepare` asks first.
    pub hold: AtomicBool,
    /// `inspect` was called.
    pub entered: AtomicBool,
    pub repo: Mutex<Result<Repo, Failure>>,
    /// `remove_worktrees` waits while this is set, as Git does when it is busy.
    pub hold_remove: AtomicBool,
    /// `inspect` panics while this is set.
    pub panic_inspect: AtomicBool,
    /// The runs whose worktrees were asked to be removed, in order.
    pub removed: Mutex<Vec<String>>,
}

impl Default for ScriptedGit {
    fn default() -> Self {
        Self {
            hold: AtomicBool::new(false),
            entered: AtomicBool::new(false),
            hold_remove: AtomicBool::new(false),
            panic_inspect: AtomicBool::new(false),
            removed: Mutex::default(),
            repo: Mutex::new(Ok(Repo {
                head: BASE.into(),
                dirty: false,
            })),
        }
    }
}

impl Scripted {
    pub fn shared() -> Arc<Self> {
        Arc::default()
    }
}

impl Vcs for ScriptedGit {
    fn inspect(&self) -> Result<Repo, Failure> {
        self.entered.store(true, Ordering::SeqCst);
        assert!(!self.panic_inspect.load(Ordering::SeqCst), "scripted panic");
        // A test that forgets to release does not hang the suite.
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.repo.lock().unwrap().clone()
    }

    fn gh_available(&self) -> bool {
        true
    }

    fn head(&self) -> Result<String, Failure> {
        Ok(BASE.into())
    }

    fn worktree(&self, spec: &TreeSpec) -> Result<PathBuf, Failure> {
        Ok(PathBuf::from("fake").join(&spec.run_id).join(&spec.name))
    }

    fn commit(&self, _: &Path, _: &Author, _: &str) -> Result<(), Failure> {
        Ok(())
    }

    fn discard(&self, _: &Path) -> Result<(), Failure> {
        Ok(())
    }

    fn remote_has(&self, _: &str) -> Result<bool, Failure> {
        Ok(false)
    }

    fn push(&self, _: &str) -> Result<(), Failure> {
        Ok(())
    }

    fn pull_request_exists(&self, _: &str) -> Result<bool, Failure> {
        Ok(false)
    }

    fn open_pull_request(&self, _: &str, _: &str, _: &str) -> Result<(), Failure> {
        Ok(())
    }

    fn remove_worktrees(&self, run_id: &str, _: &dyn Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_remove.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.removed.lock().unwrap().push(run_id.to_owned());
        true
    }
}

impl Backend for Scripted {
    fn vcs(&self) -> &dyn Vcs {
        &self.git
    }

    fn run_agent(&self, job: &AgentJob) -> Result<AgentResult, AgentFailure> {
        self.launched.lock().unwrap().push(job.node_id.clone());
        let until = Instant::now() + Duration::from_secs(30);
        while self.hold_agent.load(Ordering::SeqCst) && Instant::now() < until {
            if job.cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(code) = self.failing.lock().unwrap().get(&job.node_id) {
            return Err((*code).into());
        }
        Ok(AgentResult {
            cost_usd: Some(0.25),
            tokens: Some(100),
            ..AgentResult::default()
        })
    }

    fn run_tests(&self, _: &TestJob) -> Result<TestResult, Failure> {
        Ok(TestResult {
            passed: true,
            report: None,
        })
    }
}

/// A project with an enabled client, a task, and a flow of the given nodes.
pub struct Seed {
    pub dir: Scratch,
    pub ws: Workspace,
    pub task: String,
    pub flow: String,
    pub profile: String,
}

pub fn seeded(label: &str, nodes: impl FnOnce(&str) -> Vec<FlowNode>) -> Seed {
    let dir = Scratch::new(label);
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    ws.store.set_provider_enabled("claude-code", true).unwrap();
    ws.store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
    let mut input = agent_input("Worker", "worker");
    input.limits.max_instances = 2;
    let profile = ws.store.create_agent(input).unwrap().id;
    let task = ws.store.create_task(task_input("Do it")).unwrap();
    let flow = ws
        .store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: nodes(&profile),
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    Seed {
        dir,
        ws,
        task: task.id,
        flow: flow.id,
        profile,
    }
}

/// One agent node, `a`.
pub fn one_agent(profile: &str) -> Vec<FlowNode> {
    let mut node = FlowNode::new("a", NodeKind::Agent);
    node.profile_id = Some(profile.into());
    vec![node]
}

/// Waits for the runner to report a failure and returns its code. A notice reaches `notices`
/// through the runner's forwarding thread, so it is waited for, not assumed once a start ended.
pub fn failure(runner: &Runner) -> &'static str {
    let mut code = None;
    wait("a failure notice", || {
        for notice in runner.notices() {
            if let Notice::Failed(error) = notice {
                code = Some(error.code());
            }
        }
        code.is_some()
    });
    code.unwrap_or_default()
}

/// Waits for the runner to report that a run changed.
pub fn changed(runner: &Runner) {
    let mut seen = false;
    wait("a change notice", || {
        seen |= runner
            .notices()
            .any(|notice| matches!(notice, Notice::Changed(_)));
        seen
    });
}

/// Waits for `done` to hold, never longer than ten seconds.
pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    #[test]
    fn a_start_does_not_wait_for_git_and_a_second_one_is_refused() {
        let seed = seeded("start-async", one_agent);
        let fake = Scripted::shared();
        fake.git.hold.store(true, Ordering::SeqCst);
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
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

    #[test]
    fn a_refused_start_reports_its_code_and_creates_nothing() {
        let seed = seeded("start-refused", one_agent);
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake).unwrap();
        runner.start(&seed.task, &seed.flow).unwrap();
        assert_eq!(failure(&runner), "not_a_git_repo");
        wait("the start to end", || !runner.starting());
        assert!(seed.ws.store.runs().unwrap().is_empty());
        // The flag is clear, so the operator can try again.
        assert!(runner.start(&seed.task, &seed.flow).is_ok());
        wait("the second start to end", || !runner.starting());
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;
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
                Notice::Failed(error) => Some(error.code()),
                Notice::Changed(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_start_that_panics_still_reports_and_clears_its_flag() {
        let seed = seeded("start-panic", one_agent);
        let fake = Scripted::shared();
        fake.git.panic_inspect.store(true, Ordering::SeqCst);
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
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
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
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
        let run = crate::run::prepare(store, &fake.git, &seed.task, &seed.flow).unwrap();
        store.interrupt_runs().unwrap();
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();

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
        let run = crate::run::prepare(store, &fake.git, &seed.task, &seed.flow).unwrap();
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
        let Seed {
            dir,
            ws,
            task,
            flow,
            ..
        } = seeded("queued-reopen", one_agent);
        // What a close in the instant between a start and its begin leaves behind.
        let run = crate::run::prepare(&ws.store, &ScriptedGit::default(), &task, &flow).unwrap();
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
        let left = crate::run::prepare(store, &fake.git, &seed.task, &seed.flow).unwrap();
        store.interrupt_runs().unwrap();
        let mut done = store.run(&left.id).unwrap();
        done.id = "run-finished".into();
        done.status = RunStatus::Succeeded;
        store.save_run(&done).unwrap();

        fake.git.hold_remove.store(true, Ordering::SeqCst);
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake.clone()).unwrap();
        close_while_held(runner, &fake.git.hold_remove);
        // Only the interrupted run is swept: a finished run's leftovers are not a recovery.
        assert_eq!(*fake.git.removed.lock().unwrap(), vec![left.id.clone()]);
    }

    #[test]
    fn the_waker_is_called_for_every_notice() {
        let seed = seeded("waker", one_agent);
        let fake = Scripted::shared();
        *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
        let runner = Runner::spawn(&project::db_path(&seed.dir.0), fake).unwrap();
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
