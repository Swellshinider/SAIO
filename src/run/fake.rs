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
    AgentFailure, AgentJob, AgentResult, Author, Backend, Failure, Repo, TestJob, TestResult,
    TreeSpec, Vcs,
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
}

impl Default for ScriptedGit {
    fn default() -> Self {
        Self {
            hold: AtomicBool::new(false),
            entered: AtomicBool::new(false),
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

    fn remove_worktrees(&self, _: &str, _: &dyn Fn() -> bool) -> bool {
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
    use crate::run::{Notice, Runner};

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
        assert!(runner.notices().any(|n| matches!(n, Notice::Changed(_))));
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
        wait("the start to end", || !runner.starting());
        let failed: Vec<_> = runner
            .notices()
            .filter_map(|n| match n {
                Notice::Failed(error) => Some(error.code()),
                Notice::Changed(_) => None,
            })
            .collect();
        assert_eq!(failed, ["not_a_git_repo"]);
        assert!(seed.ws.store.runs().unwrap().is_empty());
        // The flag is clear, so the operator can try again.
        assert!(runner.start(&seed.task, &seed.flow).is_ok());
        wait("the second start to end", || !runner.starting());
    }
}
