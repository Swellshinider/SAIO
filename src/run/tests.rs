//! Engine and `prepare` tests. A fake backend scripts what agents and test
//! commands return, so nothing here needs a provider or a paid call.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::project::{self, tests::Scratch};
use crate::store::tests::{agent_input, memory, task_input};

mod acceptance_v1;
mod approvals;
mod autonomous_pr;
mod bloco_a;
mod conditions;
mod conflicts;
mod dynamic_nodes;
mod first;
mod instructions;
mod limits;
mod loops;
mod plan_revisions;
mod publish_actions;
mod publishing;
mod questions;
mod regressions;
mod review;
mod rework;
mod scheduling;
mod task_picker;
mod vcs;

use approvals::{chain, gated, pending};
use questions::{answer, answer_instance, asks, started};
use scheduling::{asking, pipeline, prompts_of, reporting};
use vcs::{automatic, detail_of, shipping, writer};

type AgentHook = Box<dyn Fn(&AgentJob) + Send + Sync>;
type JobLimits = (Option<u32>, Option<u32>, Option<u32>);

enum Step {
    Ok(AgentResult),
    Fail(Failure),
    /// Stopped for going over its limits.
    Over(AgentUsage),
    /// Fails after spending this much, as a client that was stopped late would.
    FailSpent(Failure, f64, u64),
    /// Runs until the engine cancels it, then reports what it spent meanwhile.
    HangSpent(f64, u64),
    /// Runs until the engine cancels it.
    Hang,
    /// Ignores a stop request until `release` is set, like a client that will not die.
    Stuck(Option<f64>),
    /// Waits until this many agents run at once, so overlap does not depend on timing.
    Meet(usize),
}

fn ok() -> Step {
    Step::Ok(AgentResult::default())
}

fn verdict(verdict: Verdict) -> Step {
    Step::Ok(AgentResult {
        verdict: Some(verdict),
        ..AgentResult::default()
    })
}

fn spent(cost_usd: f64, tokens: u64) -> Step {
    Step::Ok(AgentResult {
        cost_usd: Some(cost_usd),
        tokens: Some(tokens),
        ..AgentResult::default()
    })
}

#[derive(Default)]
struct Fake {
    vcs: Arc<FakeVcs>,
    /// Real Git instead of `vcs`, for the end to end test.
    real: Option<super::git::Git>,
    /// Runs in an agent's worktree, before the agent ends.
    on_agent: Option<AgentHook>,
    /// Where each job ran: (node id, working directory).
    workdirs: Mutex<Vec<(String, std::path::PathBuf)>>,
    steps: Mutex<HashMap<String, VecDeque<Step>>>,
    tests: Mutex<HashMap<String, VecDeque<std::result::Result<bool, Failure>>>>,
    test_results: Mutex<HashMap<String, VecDeque<std::result::Result<TestResult, Failure>>>>,
    /// Node ids in the order their agents started.
    launched: Mutex<Vec<String>>,
    /// What each agent was told and could still spend: (node id, prompt, budget left).
    briefed: Mutex<Vec<(String, String, Option<f64>)>>,
    /// How each agent was started: (node id, may ask).
    sessions: Mutex<Vec<(String, bool)>>,
    limits: Mutex<Vec<JobLimits>>,
    /// Test jobs that ran, as (node id, commands).
    tested: Mutex<Vec<(String, Vec<String>)>>,
    /// External action jobs executed (recorded without calling real HTTP/GitHub/Discord).
    actions: Mutex<Vec<nodes::ActionJob>>,
    /// Scripted outcomes per node id for `execute_action`.
    scripted_actions:
        Mutex<HashMap<String, VecDeque<std::result::Result<nodes::ActionResult, Failure>>>>,
    cancels: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>,
    running: AtomicUsize,
    most_running: AtomicUsize,
    clock: AtomicU64,
    release: std::sync::atomic::AtomicBool,
    /// A `Meet` step saw enough agents running.
    met: std::sync::atomic::AtomicBool,
    /// Runs once, the next time the engine reads the clock: another connection's work that
    /// lands at a chosen moment.
    on_seconds: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Fake {
    fn script(&self, node: &str, steps: Vec<Step>) {
        self.steps.lock().unwrap().insert(node.into(), steps.into());
    }

    fn script_tests(&self, node: &str, results: Vec<std::result::Result<bool, Failure>>) {
        self.tests
            .lock()
            .unwrap()
            .insert(node.into(), results.into());
    }

    fn script_actions(
        &self,
        node: &str,
        results: Vec<std::result::Result<nodes::ActionResult, Failure>>,
    ) {
        self.scripted_actions
            .lock()
            .unwrap()
            .insert(node.into(), results.into());
    }

    fn script_test_results(
        &self,
        node: &str,
        results: Vec<std::result::Result<TestResult, Failure>>,
    ) {
        self.test_results
            .lock()
            .unwrap()
            .insert(node.into(), results.into());
    }

    fn launched(&self) -> Vec<String> {
        self.launched.lock().unwrap().clone()
    }

    /// Agents whose thread has run far enough to register its stop signal.
    /// Starting is asynchronous, so wait for this before reading `cancels`.
    fn started(&self) -> usize {
        self.cancels.lock().unwrap().len()
    }
}

impl Backend for Fake {
    fn vcs(&self) -> &dyn Vcs {
        match &self.real {
            Some(real) => real,
            None => self.vcs.as_ref(),
        }
    }

    fn vcs_with_policy(&self, policy: &ToolPolicy) -> Arc<dyn Vcs> {
        match &self.real {
            Some(real) => Arc::new(real.with_policy(policy)),
            None => {
                self.vcs
                    .git_calls
                    .lock()
                    .unwrap()
                    .push(format!("configure:{}", policy.remote));
                self.vcs.clone()
            }
        }
    }

    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure> {
        self.limits.lock().unwrap().push((
            job.timeout_seconds,
            job.profile.limits.max_turns,
            job.profile.limits.max_tool_calls,
        ));
        self.workdirs
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.workdir.clone()));
        if let Some(hook) = &self.on_agent {
            hook(job);
        }
        self.launched.lock().unwrap().push(job.node_id.clone());
        self.sessions
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.asking));
        self.briefed.lock().unwrap().push((
            job.node_id.clone(),
            job.prompt.clone(),
            job.budget_left_usd,
        ));
        self.cancels.lock().unwrap().push(job.cancel.clone());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_running.fetch_max(now, Ordering::SeqCst);
        let step = self
            .steps
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front);
        let outcome = match step {
            // Long enough for instances of one node to overlap.
            None => {
                std::thread::sleep(Duration::from_millis(15));
                Ok(AgentResult::default())
            }
            Some(Step::Ok(result)) => {
                std::thread::sleep(Duration::from_millis(15));
                Ok(result)
            }
            Some(Step::Fail(code)) => Err(code.into()),
            Some(Step::Over(usage)) => Err(AgentFailure {
                usage,
                .."limit_exceeded".into()
            }),
            Some(Step::FailSpent(code, cost_usd, tokens)) => Err(AgentFailure {
                cost_usd: Some(cost_usd),
                tokens: Some(tokens),
                ..code.into()
            }),
            Some(Step::HangSpent(cost_usd, tokens)) => {
                while !job.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(AgentFailure {
                    cost_usd: Some(cost_usd),
                    tokens: Some(tokens),
                    .."cancelled".into()
                })
            }
            Some(Step::Hang) => {
                while !job.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err("cancelled".into())
            }
            Some(Step::Meet(n)) => {
                let deadline = Instant::now() + Duration::from_secs(20);
                while !self.met.load(Ordering::SeqCst) {
                    if self.running.load(Ordering::SeqCst) >= n {
                        self.met.store(true, Ordering::SeqCst);
                    }
                    if Instant::now() > deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(AgentResult::default())
            }
            Some(Step::Stuck(cost_usd)) => {
                while !self.release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(AgentFailure {
                    cost_usd,
                    .."cancelled".into()
                })
            }
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        outcome
    }

    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure> {
        self.workdirs
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.workdir.clone()));
        self.tested
            .lock()
            .unwrap()
            .push((job.node_id.clone(), job.commands.clone()));
        if let Some(res) = self
            .test_results
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front)
        {
            return res;
        }
        self.tests
            .lock()
            .unwrap()
            .get_mut(&job.node_id)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Ok(true))
            .map(|passed| TestResult {
                passed,
                report: Some(format!("tests of {}", job.node_id)),
            })
    }

    fn execute_action(
        &self,
        job: &nodes::ActionJob,
        _cancel: &AtomicBool,
    ) -> std::result::Result<nodes::ActionResult, Failure> {
        self.actions.lock().unwrap().push(job.clone());
        if let Some(res) = self
            .scripted_actions
            .lock()
            .unwrap()
            .get_mut(job.node_id())
            .and_then(VecDeque::pop_front)
        {
            return res;
        }
        Ok(fake::simulate_action(job))
    }

    fn seconds(&self) -> u64 {
        if let Some(hook) = self.on_seconds.lock().unwrap().take() {
            hook();
        }
        self.clock.load(Ordering::SeqCst)
    }
}

const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

/// Git and `gh` for the engine tests: it records what it was asked and answers
/// from a script, and touches nothing on disk.
struct FakeVcs {
    repo: Mutex<std::result::Result<Repo, Failure>>,
    current_branch_result: Mutex<std::result::Result<Option<String>, Failure>>,
    changes_result: Mutex<std::result::Result<Changes, Failure>>,
    file_diff_result: Mutex<std::result::Result<FileDiff, Failure>>,
    commit_message_result: Mutex<std::result::Result<bool, Failure>>,
    merge_into_base_result: Mutex<std::result::Result<Merged, Failure>>,
    git_calls: Mutex<Vec<String>>,
    gh: AtomicBool,
    head: Mutex<String>,
    trees: Mutex<Vec<TreeSpec>>,
    commits: Mutex<Vec<(std::path::PathBuf, Author, String)>>,
    discards: Mutex<Vec<std::path::PathBuf>>,
    /// Merging anything fails with a conflict.
    conflict: AtomicBool,
    /// How many times a join stops on an open conflict.
    open_conflicts: AtomicUsize,
    /// The remote already has the branch, and the pull request exists.
    pushed: AtomicBool,
    pull_request: AtomicBool,
    pushes: AtomicUsize,
    /// Branch, base, title and body of each pull request opened.
    pr_created: Mutex<Vec<(String, String, String, String)>>,
    /// The pull request is merged. A merge fails while `merge_fails` is set.
    merged: AtomicBool,
    merge_fails: AtomicBool,
    merges: AtomicUsize,
    push_fails: AtomicBool,
    tree_fails: AtomicBool,
    removed: Mutex<Vec<String>>,
    /// Whether each try to remove worktrees was still wanted when it started.
    wanted: Mutex<Vec<bool>>,
    /// Tries that report worktrees left behind, before one that removes them all.
    leftovers: AtomicUsize,
    /// A try to remove worktrees waits here until it is cleared.
    remove_hold: AtomicBool,
    /// `push` waits here until it is cleared, and says it started.
    push_hold: AtomicBool,
    push_entered: AtomicBool,
    /// Scripted sequence of responses for `pr_checks` calls (defaults to `Passed` when empty).
    pr_checks_results: Mutex<VecDeque<std::result::Result<PrChecksStatus, Failure>>>,
    /// Branches passed to `pr_checks`, in call order.
    pr_checks_calls: Mutex<Vec<String>>,
    /// Scripted result for `sync_base_branch`.
    sync_base_branch_result: Mutex<std::result::Result<SyncOutcome, Failure>>,
    /// Base branches passed to `sync_base_branch`, in call order.
    sync_calls: Mutex<Vec<String>>,
}

impl Default for FakeVcs {
    fn default() -> Self {
        Self {
            repo: Mutex::new(Ok(Repo {
                head: BASE.into(),
                dirty: false,
            })),
            current_branch_result: Mutex::new(Ok(Some("main".into()))),
            changes_result: Mutex::new(Ok(Changes {
                files: Vec::new(),
                truncated: false,
            })),
            file_diff_result: Mutex::new(Ok(FileDiff {
                path: String::new(),
                text: String::new(),
                truncated: false,
            })),
            commit_message_result: Mutex::new(Ok(true)),
            merge_into_base_result: Mutex::new(Ok(Merged::UpToDate)),
            git_calls: Mutex::default(),
            gh: AtomicBool::new(true),
            head: Mutex::new(BASE.into()),
            trees: Mutex::default(),
            commits: Mutex::default(),
            discards: Mutex::default(),
            conflict: AtomicBool::default(),
            open_conflicts: AtomicUsize::default(),
            pushed: AtomicBool::default(),
            pull_request: AtomicBool::default(),
            pushes: AtomicUsize::default(),
            pr_created: Mutex::default(),
            merged: AtomicBool::default(),
            merge_fails: AtomicBool::default(),
            merges: AtomicUsize::default(),
            push_fails: AtomicBool::default(),
            tree_fails: AtomicBool::default(),
            removed: Mutex::default(),
            wanted: Mutex::default(),
            leftovers: AtomicUsize::default(),
            remove_hold: AtomicBool::default(),
            push_hold: AtomicBool::default(),
            push_entered: AtomicBool::default(),
            pr_checks_results: Mutex::default(),
            pr_checks_calls: Mutex::default(),
            sync_base_branch_result: Mutex::new(Ok(SyncOutcome::Updated)),
            sync_calls: Mutex::default(),
        }
    }
}

impl FakeVcs {
    fn tree(&self, name: &str) -> TreeSpec {
        let trees = self.trees.lock().unwrap();
        trees
            .iter()
            .rev()
            .find(|t| t.name == name)
            .cloned()
            .unwrap()
    }

    fn removed(&self) -> Vec<String> {
        self.removed.lock().unwrap().clone()
    }
}

impl Vcs for FakeVcs {
    fn inspect(&self) -> std::result::Result<Repo, Failure> {
        self.repo.lock().unwrap().clone()
    }

    fn gh_available(&self) -> bool {
        self.gh.load(Ordering::SeqCst)
    }

    fn head(&self) -> std::result::Result<String, Failure> {
        Ok(self.head.lock().unwrap().clone())
    }

    fn branch_head(&self, branch: &str) -> std::result::Result<String, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("branch_head:{branch}"));
        self.head()
    }

    fn current_branch(&self) -> std::result::Result<Option<String>, Failure> {
        self.git_calls.lock().unwrap().push("current_branch".into());
        self.current_branch_result.lock().unwrap().clone()
    }

    fn changes(&self, dir: &std::path::Path, base: &str) -> std::result::Result<Changes, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("changes:{}:{base}", dir.display()));
        self.changes_result.lock().unwrap().clone()
    }

    fn file_diff(
        &self,
        dir: &std::path::Path,
        base: &str,
        path: &str,
    ) -> std::result::Result<FileDiff, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("file_diff:{}:{base}:{path}", dir.display()));
        self.file_diff_result.lock().unwrap().clone()
    }

    fn reword(&self, _: &str, _: &str, message: &str) -> std::result::Result<bool, Failure> {
        let call = format!("reword:{message}");
        self.git_calls.lock().unwrap().push(call);
        Ok(true)
    }

    fn commit_message(
        &self,
        dir: &std::path::Path,
        author: &Author,
        message: &str,
    ) -> std::result::Result<bool, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("commit_message:{}", dir.display()));
        self.commits
            .lock()
            .unwrap()
            .push((dir.to_path_buf(), author.clone(), message.to_owned()));
        *self.commit_message_result.lock().unwrap()
    }

    fn merge_into_base(
        &self,
        dir: &std::path::Path,
        branch: &str,
        base_branch: &str,
    ) -> std::result::Result<Merged, Failure> {
        self.git_calls.lock().unwrap().push(format!(
            "merge_into_base:{}:{branch}:{base_branch}",
            dir.display()
        ));
        self.merge_into_base_result.lock().unwrap().clone()
    }

    fn worktree(&self, spec: &TreeSpec) -> std::result::Result<std::path::PathBuf, Failure> {
        self.trees.lock().unwrap().push(spec.clone());
        if self.tree_fails.load(Ordering::SeqCst) {
            return Err("worktree_failed");
        }
        if !spec.merge.is_empty() && self.conflict.load(Ordering::SeqCst) {
            return Err("merge_conflict");
        }
        // Incremental rework integration advances local `run.branch` ahead of the remote tip.
        if spec.start.is_some() && spec.start == spec.branch && !spec.merge.is_empty() {
            self.pushed.store(false, Ordering::SeqCst);
        }
        Ok(std::path::PathBuf::from("fake")
            .join(&spec.run_id)
            .join(&spec.name))
    }

    fn join(
        &self,
        spec: &TreeSpec,
    ) -> std::result::Result<(std::path::PathBuf, Option<MergeConflict>), Failure> {
        let dir = self.worktree(spec)?;
        let take = |n: usize| n.checked_sub(1);
        let order = Ordering::SeqCst;
        let open = self.open_conflicts.try_update(order, order, take).is_ok();
        let conflict = open.then(|| conflicts::scripted(&spec.name, &spec.merge[0]));
        Ok((dir, conflict))
    }

    fn conflict_tree(
        &self,
        _: &str,
        _: &str,
        conflict: &MergeConflict,
    ) -> std::result::Result<std::path::PathBuf, Failure> {
        Ok(std::path::PathBuf::from("fake").join(&conflict.tree))
    }

    fn check_merge(&self, _: &str, _: &str, _: &MergeConflict) -> std::result::Result<(), Failure> {
        Ok(())
    }

    fn conclude_merge(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> std::result::Result<(std::path::PathBuf, Option<MergeConflict>), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("conclude:{}", conflict.by_agent));
        Ok((self.conflict_tree(run_id, branch, conflict)?, None))
    }

    fn commit(
        &self,
        dir: &std::path::Path,
        author: &Author,
        message: &str,
    ) -> std::result::Result<(), Failure> {
        let entry = (dir.to_path_buf(), author.clone(), message.to_owned());
        self.commits.lock().unwrap().push(entry);
        Ok(())
    }

    fn discard(&self, dir: &std::path::Path) -> std::result::Result<(), Failure> {
        self.discards.lock().unwrap().push(dir.to_path_buf());
        Ok(())
    }

    fn remote_has(&self, _: &str) -> std::result::Result<bool, Failure> {
        self.git_calls.lock().unwrap().push("remote_has".into());
        Ok(self.pushed.load(Ordering::SeqCst))
    }

    fn push(&self, _: &str, force: bool) -> std::result::Result<(), Failure> {
        self.git_calls.lock().unwrap().push(format!("push:{force}"));
        self.push_entered.store(true, Ordering::SeqCst);
        while self.push_hold.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.push_fails.load(Ordering::SeqCst) {
            return Err("push_failed");
        }
        self.pushes.fetch_add(1, Ordering::SeqCst);
        self.pushed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn pull_request_exists(&self, _: &str) -> std::result::Result<bool, Failure> {
        let call = "pull_request_exists".to_owned();
        self.git_calls.lock().unwrap().push(call);
        Ok(self.pull_request.load(Ordering::SeqCst))
    }

    fn open_pull_request(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<(), Failure> {
        let entry = (branch.into(), base.into(), title.into(), body.into());
        self.pr_created.lock().unwrap().push(entry);
        self.pull_request.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn pull_request_merged(&self, _: &str) -> std::result::Result<bool, Failure> {
        Ok(self.merged.load(Ordering::SeqCst))
    }

    fn merge_pull_request(&self, _: &str, method: MergeMethod) -> std::result::Result<(), Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("merge_pull_request:{}", method.key()));
        if self.merge_fails.load(Ordering::SeqCst) {
            return Err("pr_merge_failed");
        }
        self.merges.fetch_add(1, Ordering::SeqCst);
        self.merged.store(true, Ordering::SeqCst);
        self.pull_request.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn pr_checks(&self, branch: &str) -> std::result::Result<PrChecksStatus, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("pr_checks:{branch}"));
        self.pr_checks_calls.lock().unwrap().push(branch.to_owned());
        self.pr_checks_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(PrChecksStatus::Passed))
    }

    fn sync_base_branch(&self, base_branch: &str) -> std::result::Result<SyncOutcome, Failure> {
        self.git_calls
            .lock()
            .unwrap()
            .push(format!("sync_base_branch:{base_branch}"));
        self.sync_calls.lock().unwrap().push(base_branch.to_owned());
        *self.sync_base_branch_result.lock().unwrap()
    }

    fn remove_worktrees(&self, run_id: &str, current: &dyn Fn() -> bool) -> bool {
        let wanted = current();
        self.wanted.lock().unwrap().push(wanted);
        while self.remove_hold.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !wanted {
            return true;
        }
        self.removed.lock().unwrap().push(run_id.to_owned());
        let left = self.leftovers.load(Ordering::SeqCst);
        if left > 0 {
            self.leftovers.store(left - 1, Ordering::SeqCst);
            return false;
        }
        true
    }
}

/// An engine with its inbox and notices in the test's hands.
struct Rig {
    engine: Engine,
    inbox: Receiver<Msg>,
    notices: Receiver<Notice>,
    fake: Arc<Fake>,
    /// How long `pump` waits for a job to report. Real Git needs more than a fake.
    patience: Duration,
}

impl Rig {
    fn new() -> Self {
        Self::with_store(memory())
    }

    fn with_store(store: Store) -> Self {
        Self::with_fake(store, Fake::default())
    }

    fn with_fake(store: Store, fake: Fake) -> Self {
        let fake = Arc::new(fake);
        let (tx, inbox) = mpsc::channel();
        let (notice_tx, notices) = mpsc::channel();
        let engine = Engine::new(store, fake.clone(), tx, notice_tx);
        Self {
            engine,
            inbox,
            notices,
            fake,
            patience: Duration::from_secs(5),
        }
    }

    fn store(&self) -> &Store {
        self.engine.store()
    }

    /// Handles results until no job is running.
    fn pump(&mut self) {
        while self.engine.in_flight() > 0 {
            let msg = self
                .inbox
                .recv_timeout(self.patience)
                .expect("a job reports back");
            self.engine.handle(msg);
        }
    }

    /// Handles messages until `done` holds.
    fn until(&mut self, done: impl Fn(&Rig) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < deadline, "condition never held");
            if let Ok(msg) = self.inbox.recv_timeout(Duration::from_millis(20)) {
                self.engine.handle(msg);
            }
        }
    }

    /// Sends a command and lets everything it starts finish.
    fn send(&mut self, command: Command) {
        self.engine.handle(Msg::Command(command));
        self.pump();
    }

    fn tick(&mut self) {
        self.engine.handle(Msg::Tick);
        self.pump();
    }

    fn run(&self, id: &str) -> Run {
        self.store().run(id).unwrap()
    }

    fn node(&self, id: &str, node: &str) -> NodeState {
        self.run(id).node(node).unwrap().clone()
    }

    fn kinds(&self, id: &str) -> Vec<EventKind> {
        self.store()
            .events(id)
            .unwrap()
            .iter()
            .map(|e| e.kind)
            .collect()
    }

    /// The first notice that is an error, as its code.
    fn failure(&self) -> Option<&'static str> {
        self.notices.try_iter().find_map(|n| match n {
            Notice::Failed(error)
            | Notice::BackgroundFailed(error)
            | Notice::StartRefused { error, .. } => Some(match error {
                Error::Validation(code) => code,
                _ => "other",
            }),
            Notice::Changed(_)
            | Notice::Started(_)
            | Notice::ThreadRunStarted { .. }
            | Notice::StartQueued
            | Notice::QueueChanged => None,
        })
    }

    fn task(&self) -> Task {
        self.store().tasks().unwrap().remove(0)
    }

    /// Makes a flow from `nodes` and starts a run of it on a new task.
    fn start(&mut self, nodes: Vec<FlowNode>, edges: Vec<ReworkEdge>) -> String {
        self.start_with(nodes, edges, FlowSettings::default())
    }

    fn start_with(
        &mut self,
        nodes: Vec<FlowNode>,
        edges: Vec<ReworkEdge>,
        settings: FlowSettings,
    ) -> String {
        let id = self.prepare(nodes, edges, settings);
        self.send(Command::Begin(id.clone()));
        id
    }

    fn prepare(
        &mut self,
        nodes: Vec<FlowNode>,
        edges: Vec<ReworkEdge>,
        settings: FlowSettings,
    ) -> String {
        let store = self.store();
        let task = store.create_task(task_input("Do it")).unwrap();
        let flow = store
            .create_flow(FlowInput {
                name: "Flow".into(),
                description: String::new(),
                nodes,
                rework_edges: edges,
                settings,
            })
            .unwrap();
        prepare(store, self.fake.vcs(), &task.id, &flow.id)
            .unwrap()
            .id
    }
}

fn worker(store: &Store) -> String {
    let mut input = agent_input("Worker", "worker");
    input.limits.max_instances = 4;
    store.create_agent(input).unwrap().id
}

/// An agent node. Needs the id of a profile made by `worker`.
fn agent(id: &str, profile: &str, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, NodeKind::Agent);
    node.profile_id = Some(profile.into());
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node
}

fn plain(id: &str, kind: NodeKind, deps: &[&str]) -> FlowNode {
    let mut node = FlowNode::new(id, kind);
    node.depends_on = deps.iter().map(|d| d.to_string()).collect();
    node
}

fn retrying(mut node: FlowNode, retries: u32) -> FlowNode {
    node.on_failure = OnFailure {
        action: FailureAction::Retry,
        max_retries: retries,
    };
    node
}

fn rework(from: &str, to: &str, max_loops: u32) -> ReworkEdge {
    ReworkEdge {
        from: from.into(),
        to: to.into(),
        max_loops,
    }
}
