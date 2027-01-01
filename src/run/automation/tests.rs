use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::project;
use crate::run::fake::{Scripted, one_agent, seeded, wait};
use crate::run::{AgentFailure, AgentResult, Failure, TestJob, TestResult, Vcs};
use crate::store::tests::task_input;

/// Recording wrapper around `Scripted` so tests can inspect every `AgentJob` passed to `run_agent`.
struct RecordingBackend {
    inner: Arc<Scripted>,
    recorded: Mutex<Vec<RecordedJob>>,
}

struct RecordedJob {
    run_id: String,
    node_id: String,
    workdir: PathBuf,
    read_only_root: bool,
    profile: AgentProfile,
    policy: ToolPolicy,
    prompt: String,
    asking: bool,
    memory: bool,
}

impl RecordingBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Scripted::shared(),
            recorded: Mutex::default(),
        })
    }

    fn push_picker_report(&self, report: report::TaskPickReport) {
        let json = serde_json::to_string(&report).unwrap();
        self.inner
            .scripted_agents
            .lock()
            .unwrap()
            .entry(PICKER_NODE_ID.into())
            .or_default()
            .push_back(Ok(AgentResult {
                report: Some(json),
                ..AgentResult::default()
            }));
    }

    fn jobs(&self) -> Vec<RecordedJob> {
        // Clone fields out via drain-like snapshot without removing? Just return count or inspect via lock.
        let guard = self.recorded.lock().unwrap();
        guard
            .iter()
            .map(|j| RecordedJob {
                run_id: j.run_id.clone(),
                node_id: j.node_id.clone(),
                workdir: j.workdir.clone(),
                read_only_root: j.read_only_root,
                profile: j.profile.clone(),
                policy: j.policy.clone(),
                prompt: j.prompt.clone(),
                asking: j.asking,
                memory: j.memory,
            })
            .collect()
    }
}

impl Backend for RecordingBackend {
    fn vcs(&self) -> &dyn Vcs {
        self.inner.vcs()
    }

    fn vcs_with_policy(&self, policy: &ToolPolicy) -> Arc<dyn Vcs> {
        self.inner.vcs_with_policy(policy)
    }

    fn run_agent(&self, job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure> {
        self.recorded.lock().unwrap().push(RecordedJob {
            run_id: job.run_id.clone(),
            node_id: job.node_id.clone(),
            workdir: job.workdir.clone(),
            read_only_root: job.read_only_root,
            profile: job.profile.clone(),
            policy: job.policy.clone(),
            prompt: job.prompt.clone(),
            asking: job.asking,
            memory: job.memory,
        });
        self.inner.run_agent(job)
    }

    fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure> {
        self.inner.run_tests(job)
    }
}

fn noop_waker() -> (Arc<AtomicUsize>, Waker) {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let waker: Waker = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    (wakes, waker)
}

fn make_task(id: &str, priority: Priority, status: TaskStatus, created_at: &str) -> Task {
    Task {
        id: id.into(),
        title: format!("Task {id}"),
        description: String::new(),
        acceptance_criteria: vec![],
        priority,
        status,
        labels: vec![],
        created_at: created_at.into(),
        updated_at: created_at.into(),
    }
}

#[test]
fn priority_picker_ranks_critical_to_low_oldest_first_and_skips_non_open() {
    let tasks = vec![
        make_task(
            "t-done",
            Priority::Critical,
            TaskStatus::Done,
            "2026-01-01T00:00:00Z",
        ),
        make_task(
            "t-prog",
            Priority::Critical,
            TaskStatus::InProgress,
            "2026-01-01T00:00:01Z",
        ),
        make_task(
            "t-block",
            Priority::Critical,
            TaskStatus::Blocked,
            "2026-01-01T00:00:02Z",
        ),
        make_task(
            "t-low",
            Priority::Low,
            TaskStatus::Open,
            "2026-01-01T00:00:00Z",
        ),
        make_task(
            "t-med",
            Priority::Medium,
            TaskStatus::Open,
            "2026-01-01T00:00:00Z",
        ),
        make_task(
            "t-high-new",
            Priority::High,
            TaskStatus::Open,
            "2026-01-02T00:00:00Z",
        ),
        make_task(
            "t-high-old-b",
            Priority::High,
            TaskStatus::Open,
            "2026-01-01T00:00:05Z",
        ),
        make_task(
            "t-high-old-a",
            Priority::High,
            TaskStatus::Open,
            "2026-01-01T00:00:05Z",
        ),
    ];
    // High beats Medium/Low, oldest wins, id breaks exact timestamp tie.
    assert_eq!(pick_highest_priority(&tasks).unwrap().id, "t-high-old-a");

    let mut with_critical = tasks.clone();
    with_critical.push(make_task(
        "t-crit",
        Priority::Critical,
        TaskStatus::Open,
        "2026-01-09T00:00:00Z",
    ));
    assert_eq!(pick_highest_priority(&with_critical).unwrap().id, "t-crit");

    let none_open = vec![
        make_task(
            "t-1",
            Priority::High,
            TaskStatus::Done,
            "2026-01-01T00:00:00Z",
        ),
        make_task(
            "t-2",
            Priority::Low,
            TaskStatus::Blocked,
            "2026-01-01T00:00:00Z",
        ),
    ];
    assert!(pick_highest_priority(&none_open).is_none());
}

#[test]
fn reopened_project_with_enabled_automation_starts_paused_and_never_auto_fires() {
    let seed = seeded("auto-boot", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "reopened".into()
        }
    );
    // Give the worker thread a moment to settle and prove nothing was auto-triggered.
    std::thread::sleep(Duration::from_millis(30));
    assert!(handle.drain_notices().is_empty());
    handle.shutdown();

    // Disabled config starts in Stopped.
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            ..AutomationConfig::default()
        })
        .unwrap();
    let backend2 = RecordingBackend::new();
    let (_wakes2, waker2) = noop_waker();
    let handle2 = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend2,
        waker2,
    )
    .unwrap();
    assert_eq!(handle2.status().phase, AutomationPhase::Stopped);
    handle2.shutdown();
}

#[test]
fn priority_mode_picks_high_then_marks_done_and_chains_to_low() {
    let seed = seeded("auto-prio-chain", one_agent);
    // Delete the default seeded medium task so we control exact tasks.
    seed.ws.store.delete_task(&seed.task).unwrap();

    let mut low_in = task_input("Low task");
    low_in.priority = Priority::Low;
    let low = seed.ws.store.create_task(low_in).unwrap();

    let mut high_in = task_input("High task");
    high_in.priority = Priority::High;
    let high = seed.ws.store.create_task(high_in).unwrap();

    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            interval_minutes: 15,
            chain_on_success: true,
            picker_mode: TaskPickerMode::Priority,
            picker_profile_id: None,
            picker_prompt: String::new(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(20),
    )
    .unwrap();

    handle.start_loop();

    // First TriggerRun must be for the High task.
    let mut first_trigger = None;
    wait("first priority trigger", || {
        for n in handle.drain_notices() {
            if let AutomationNotice::TriggerRun {
                task_id,
                workflow_id,
            } = n
            {
                first_trigger = Some((task_id, workflow_id));
            }
        }
        first_trigger.is_some()
    });
    assert_eq!(first_trigger, Some((high.id.clone(), seed.flow.clone())));

    handle.notify_run_started("run-1".into(), high.id.clone());
    wait("running state bound", || {
        handle.status().phase
            == AutomationPhase::Running {
                run_id: "run-1".into(),
                task_id: high.id.clone(),
            }
    });

    // Complete run-1 -> High task marked Done, chains promptly to Low task!
    handle.notify_run_status("run-1".into(), RunStatus::Succeeded, high.id.clone());

    let mut second_trigger = None;
    wait("chained low trigger", || {
        for n in handle.drain_notices() {
            if let AutomationNotice::TriggerRun {
                task_id,
                workflow_id,
            } = n
            {
                second_trigger = Some((task_id, workflow_id));
            }
        }
        second_trigger.is_some()
    });
    assert_eq!(second_trigger, Some((low.id.clone(), seed.flow.clone())));

    // Verify High task is now Done in project DB.
    let tasks = seed.ws.store.tasks().unwrap();
    let high_stored = tasks.iter().find(|t| t.id == high.id).unwrap();
    assert_eq!(high_stored.status, TaskStatus::Done);

    // Finish Low task too -> should chain and then log "none_ready" and enter Waiting.
    handle.notify_run_started("run-2".into(), low.id.clone());
    handle.notify_run_status("run-2".into(), RunStatus::Succeeded, low.id.clone());

    wait("all tasks done and none_ready logged", || {
        let logs = seed.ws.store.automation_logs().unwrap();
        logs.first().is_some_and(|e| e.outcome == "none_ready")
    });
    let tasks = seed.ws.store.tasks().unwrap();
    assert!(tasks.iter().all(|t| t.status == TaskStatus::Done));
    assert!(matches!(
        handle.status().phase,
        AutomationPhase::Waiting { .. }
    ));

    handle.shutdown();
}

#[test]
fn agent_mode_hardens_profile_picks_valid_task_and_handles_empty_or_invalid_fail_closed() {
    let seed = seeded("auto-agent-picker", one_agent);
    // Give the profile mutating permissions and give the project a custom tool to prove both are stripped!
    let mut prof_in = crate::store::tests::agent_input("Picker", "reviewer");
    prof_in.permissions = AgentPermissions {
        filesystem: FilesystemPermissions {
            read: true,
            write: true,
            delete: true,
            allowed_paths: vec!["**".into()],
        },
        shell_execute: true,
        guarded_shell: false,
        network: NetworkMode::Unrestricted,
        git: GitPermissions {
            read: true,
            commit: true,
            push: true,
            pull_request: true,
        },
        secrets: SecretsMode::None,
        load_user_config: true,
        writable_roots: vec!["/tmp".into()],
        ..AgentPermissions::read_only()
    };
    prof_in.output_schema = report::REVIEW.into();
    let picker_profile = seed.app_store.create_agent(prof_in).unwrap();

    // Add a custom tool to the project's ToolPolicy to verify task_picker_policy strips it.
    let mut policy = seed.ws.store.tool_policy().unwrap();
    policy.tools.push(Tool {
        id: String::new(),
        name: "Deploy".into(),
        description: "Run deploy".into(),
        command: "cargo build".into(),
        agent_ids: vec![picker_profile.id.clone()],
        enabled: true,
    });
    seed.ws.store.save_tool_policy(&policy).unwrap();

    let mut done_in = task_input("Already done");
    done_in.priority = Priority::Critical;
    let done_task = seed.ws.store.create_task(done_in).unwrap();
    seed.ws
        .store
        .set_task_status(&done_task.id, TaskStatus::Done)
        .unwrap();

    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            interval_minutes: 10,
            chain_on_success: false,
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(picker_profile.id.clone()),
            picker_prompt: "Prefer security fixes first.".into(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
        })
        .unwrap();

    let backend = RecordingBackend::new();
    // 1. Valid pick for the Open task.
    backend.push_picker_report(report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: seed.task.clone(),
        reason: "Best ready task".into(),
    });
    // 2. Empty pick -> none_ready.
    backend.push_picker_report(report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: String::new(),
        reason: "Waiting for upstream".into(),
    });
    // 3. Hallucinated task_id -> fail-closed invalid_task_pick + pause.
    backend.push_picker_report(report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: "t-does-not-exist".into(),
        reason: "Hallucinated".into(),
    });
    // 4. Existing but Done (non-Open) task_id -> fail-closed invalid_task_pick + pause.
    backend.push_picker_report(report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: done_task.id.clone(),
        reason: "Trying to pick done task".into(),
    });

    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend.clone(),
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    // Trigger 1: resume loop and pick valid task.
    handle.start_loop();
    let mut triggered = None;
    wait("agent mode trigger", || {
        for n in handle.drain_notices() {
            if let AutomationNotice::TriggerRun { task_id, .. } = n {
                triggered = Some(task_id);
            }
        }
        triggered.is_some()
    });
    assert_eq!(triggered.as_deref(), Some(seed.task.as_str()));

    // Inspect the recorded AgentJob to verify strict read-only hardening!
    let jobs = backend.jobs();
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(job.node_id, PICKER_NODE_ID);
    assert_eq!(job.workdir, seed.dir.0);
    assert!(job.read_only_root);
    assert_eq!(job.profile.permissions, AgentPermissions::read_only());
    assert_eq!(job.profile.output_schema, report::TASK_PICK);
    assert_ne!(job.profile.role, "reviewer");
    assert!(job.policy.tools.is_empty());
    assert!(!job.asking);
    assert!(!job.memory);
    assert!(job.prompt.contains(&seed.task));
    assert!(!job.prompt.contains(&done_task.id));
    assert!(job.prompt.contains("Prefer security fixes first."));
    assert!(job.prompt.contains("BEGIN OPEN TASKS"));
    assert!(job.prompt.contains("BEGIN PICKER CRITERIA"));

    // Finish run without marking done (toggle off temporarily) so `seed.task` stays Open for tests 2-4.
    let mut cfg = seed.ws.store.automation_config().unwrap();
    cfg.mark_task_done_on_success = false;
    seed.ws.store.save_automation_config(&cfg).unwrap();
    handle.notify_run_status(
        "run-agent-1".into(),
        RunStatus::Succeeded,
        seed.task.clone(),
    );
    wait("waiting after run 1", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });

    // Trigger 2: empty task_id -> none_ready, stays Waiting, no TriggerRun.
    handle.check_now();
    wait("none_ready logged", || {
        let logs = seed.ws.store.automation_logs().unwrap();
        logs.first().is_some_and(|e| e.outcome == "none_ready")
    });
    assert!(matches!(
        handle.status().phase,
        AutomationPhase::Waiting { .. }
    ));
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );

    // Trigger 3: hallucinated task_id -> fail-closed & paused!
    handle.check_now();
    wait("paused on hallucinated task_id", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "invalid_task_pick".into(),
            }
    });
    assert_eq!(
        handle.status().last_error.as_deref(),
        Some("invalid_task_pick")
    );
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );

    // Trigger 4: non-Open (Done) task_id -> fail-closed & paused!
    handle.check_now();
    wait("paused on non-open task_id", || {
        backend.jobs().len() == 4
            && handle.status().phase
                == AutomationPhase::Paused {
                    reason: "invalid_task_pick".into(),
                }
    });
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );

    handle.shutdown();
}

#[test]
fn failure_and_awaiting_approval_pause_automation_when_configured() {
    let seed = seeded("auto-pause-fail", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    // Case 1: RunStatus::AwaitingApproval pauses automation while keeping the run tracked.
    // Note: start_loop first so paused_reason is cleared (reopened pause takes precedence).
    handle.start_loop();
    wait("running before approval", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_status(
        "run-ap".into(),
        RunStatus::AwaitingApproval,
        seed.task.clone(),
    );
    wait("paused on awaiting_approval", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_awaiting_approval".into(),
            }
    });
    let logs = seed.ws.store.automation_logs().unwrap();
    assert_eq!(logs[0].outcome, "paused");
    assert_eq!(logs[0].reason, "run_awaiting_approval");

    // Cancelling the approval-paused run transitions the pause to run_cancelled and clears tracking.
    handle.notify_run_status("run-ap".into(), RunStatus::Cancelled, seed.task.clone());
    wait("paused on run_cancelled", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_cancelled".into(),
            }
    });

    // Case 2: RunStatus::Failed pauses automation.
    handle.check_now();
    wait("running before fail", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_status("run-fail".into(), RunStatus::Failed, seed.task.clone());
    wait("paused on run_failed", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_failed".into(),
            }
    });

    // Case 3: Start refusal pauses automation.
    handle.check_now();
    wait("running before refusal", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_start_refused("gh_missing".into());
    wait("paused on start refusal", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "gh_missing".into(),
            }
    });
    assert_eq!(handle.status().last_error.as_deref(), Some("gh_missing"));

    handle.shutdown();
}

#[test]
fn active_run_in_project_prevents_double_picking() {
    let seed = seeded("auto-no-double-pick", one_agent);
    let backend = RecordingBackend::new();

    // Prepare a real active (Queued) run in the project DB before checking.
    let _active = seed.prepare(backend.vcs()).unwrap();

    // Also add another Open task so tasks exist.
    let extra = seed
        .ws
        .store
        .create_task(task_input("Second task"))
        .unwrap();
    assert_eq!(extra.status, TaskStatus::Open);

    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            ..AutomationConfig::default()
        })
        .unwrap();

    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend.clone(),
        waker,
    )
    .unwrap();

    handle.start_loop();
    wait("check completed without picking", || {
        handle.status().last_check_at.is_some()
            && matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    let notices = handle.drain_notices();
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );
    assert!(backend.jobs().is_empty());

    handle.shutdown();
}

#[test]
fn shutdown_cancels_in_flight_agent_picker_cleanly() {
    let seed = seeded("auto-shutdown-cancel", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(seed.profile.clone()),
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    backend.inner.hold_agent.store(true, Ordering::SeqCst);
    backend
        .inner
        .scripted_agents
        .lock()
        .unwrap()
        .insert(PICKER_NODE_ID.into(), VecDeque::new());

    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend.clone(),
        waker,
    )
    .unwrap();

    handle.check_now();
    wait("picker entered backend", || !backend.jobs().is_empty());
    // Shutdown must set cancel flag and join promptly without waiting 30s.
    handle.shutdown();
}

#[test]
fn task_picker_mode_keys_pause_loop_and_reload_config_work() {
    let keys: Vec<&str> = TaskPickerMode::ALL.iter().map(|m| m.key()).collect();
    assert_eq!(keys, vec!["priority", "agent"]);

    let seed = seeded("auto-pause-reload", one_agent);
    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
    )
    .unwrap();

    assert_eq!(handle.status().phase, AutomationPhase::Stopped);

    // Enabling in DB + reload_config transitions Stopped -> Waiting.
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            interval_minutes: 30,
            ..AutomationConfig::default()
        })
        .unwrap();
    handle.reload_config();
    wait("waiting after reload_config", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });

    // pause_loop transitions Waiting -> Paused { reason: "operator" }.
    handle.pause_loop();
    wait("paused by operator", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "operator".into(),
            }
    });

    // Disabling in DB + reload_config transitions Paused -> Stopped.
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            ..AutomationConfig::default()
        })
        .unwrap();
    handle.reload_config();
    wait("stopped after disable reload_config", || {
        handle.status().phase == AutomationPhase::Stopped
    });

    handle.shutdown();
}

#[test]
fn pause_during_in_flight_run_and_check_now_while_reopened_preserve_paused_state() {
    let seed = seeded("auto-preserve-paused", one_agent);
    // Start with zero Open tasks so first check_now hits finish_idle_or_wait.
    seed.ws
        .store
        .set_task_status(&seed.task, TaskStatus::Done)
        .unwrap();
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            chain_on_success: true,
            mark_task_done_on_success: true,
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "reopened".into()
        }
    );

    // CheckNow with no open tasks while boot-paused must stay Paused { reason: "reopened" }.
    handle.check_now();
    wait("none_ready while reopened", || {
        seed.ws
            .store
            .automation_logs()
            .unwrap()
            .first()
            .is_some_and(|e| e.outcome == "none_ready")
    });
    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "reopened".into()
        }
    );

    // CheckNow with an open task runs it, marks Done on Succeeded, and returns to Paused("reopened").
    let mut in1 = task_input("One-off");
    in1.priority = Priority::Critical;
    let t1 = seed.ws.store.create_task(in1).unwrap();
    let mut in2 = task_input("Second");
    in2.priority = Priority::High;
    let t2 = seed.ws.store.create_task(in2).unwrap();
    let mut in3 = task_input("Third");
    in3.priority = Priority::Low;
    let t3 = seed.ws.store.create_task(in3).unwrap();

    handle.check_now();
    let mut picked1 = None;
    wait("one-off trigger while reopened", || {
        for n in handle.drain_notices() {
            if let AutomationNotice::TriggerRun { task_id, .. } = n {
                picked1 = Some(task_id);
            }
        }
        picked1.is_some()
    });
    assert_eq!(picked1.as_deref(), Some(t1.id.as_str()));
    handle.notify_run_status("run-oneoff".into(), RunStatus::Succeeded, t1.id.clone());
    wait("restores reopened pause after one-off run", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "reopened".into(),
            }
    });
    let tasks = seed.ws.store.tasks().unwrap();
    assert_eq!(
        tasks.iter().find(|t| t.id == t1.id).unwrap().status,
        TaskStatus::Done
    );
    // Must not auto-chain to t2 while still reopened-paused.
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );

    // Now start_loop clears paused_reason and triggers t2.
    handle.start_loop();
    let mut picked2 = None;
    wait("start_loop triggers t2", || {
        for n in handle.drain_notices() {
            if let AutomationNotice::TriggerRun { task_id, .. } = n {
                picked2 = Some(task_id);
            }
        }
        picked2.is_some()
    });
    assert_eq!(picked2.as_deref(), Some(t2.id.as_str()));

    // Operator clicks Pause while t2's run is still in flight (run_id not yet bound).
    handle.pause_loop();
    wait("paused during in-flight run", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "operator".into(),
            }
    });

    // Late RunStarted must bind run_id WITHOUT overwriting Paused("operator").
    handle.notify_run_started("run-t2".into(), t2.id.clone());
    // When that run finishes Succeeded, t2 is marked Done AND automation stays Paused("operator")!
    handle.notify_run_status("run-t2".into(), RunStatus::Succeeded, t2.id.clone());
    wait("t2 marked done while staying paused", || {
        seed.ws
            .store
            .tasks()
            .unwrap()
            .iter()
            .find(|t| t.id == t2.id)
            .is_some_and(|t| t.status == TaskStatus::Done)
    });
    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "operator".into()
        }
    );
    // Must NOT chain to t3 while operator-paused!
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );
    assert_eq!(
        seed.ws
            .store
            .tasks()
            .unwrap()
            .iter()
            .find(|t| t.id == t3.id)
            .unwrap()
            .status,
        TaskStatus::Open
    );

    handle.shutdown();
}

#[test]
fn picker_cancel_during_ok_agent_response_suppresses_trigger_run() {
    struct RacingOkBackend {
        inner: Arc<Scripted>,
        entered: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
        reply: String,
    }

    impl Backend for RacingOkBackend {
        fn vcs(&self) -> &dyn Vcs {
            self.inner.vcs()
        }

        fn vcs_with_policy(&self, policy: &ToolPolicy) -> Arc<dyn Vcs> {
            self.inner.vcs_with_policy(policy)
        }

        fn run_agent(&self, _job: &AgentJob) -> std::result::Result<AgentResult, AgentFailure> {
            self.entered.store(true, Ordering::SeqCst);
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !self.release.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            // Simulate the client finishing with Ok right as Pause was clicked.
            Ok(AgentResult {
                report: Some(self.reply.clone()),
                ..AgentResult::default()
            })
        }

        fn run_tests(&self, job: &TestJob) -> std::result::Result<TestResult, Failure> {
            self.inner.run_tests(job)
        }
    }

    let seed = seeded("auto-picker-cancel-ok", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(seed.profile.clone()),
            ..AutomationConfig::default()
        })
        .unwrap();

    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let reply = serde_json::to_string(&report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: seed.task.clone(),
        reason: "Would have picked".into(),
    })
    .unwrap();
    let backend = Arc::new(RacingOkBackend {
        inner: Scripted::shared(),
        entered: entered.clone(),
        release: release.clone(),
        reply,
    });

    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
    )
    .unwrap();

    handle.start_loop();
    wait("picker entered backend", || entered.load(Ordering::SeqCst));
    // Operator pauses while agent is running; then agent returns Ok(...) anyway!
    handle.pause_loop();
    release.store(true, Ordering::SeqCst);

    wait("paused after racing ok picker", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "operator".into(),
            }
    });
    assert!(
        !handle
            .drain_notices()
            .iter()
            .any(|n| matches!(n, AutomationNotice::TriggerRun { .. }))
    );

    handle.shutdown();
}

#[test]
fn stale_prior_run_notice_on_same_task_is_ignored_while_new_run_prepares() {
    let seed = seeded("auto-stale-run", one_agent);
    let backend = RecordingBackend::new();

    // Record an older terminal run on `seed.task`, then reopen `seed.task`.
    let mut old_run = seed.prepare(backend.vcs()).unwrap();
    old_run.status = RunStatus::Failed;
    seed.ws.store.save_run(&old_run).unwrap();
    seed.ws
        .store
        .set_task_status(&seed.task, TaskStatus::Open)
        .unwrap();

    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            chain_on_success: false,
            mark_task_done_on_success: true,
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
    )
    .unwrap();

    handle.start_loop();
    wait("new trigger pending for task", || {
        handle.status().phase
            == AutomationPhase::Running {
                run_id: String::new(),
                task_id: seed.task.clone(),
            }
    });

    // Stale notices for `old_run.id` on the same `task_id` MUST be ignored!
    handle.notify_run_started(old_run.id.clone(), seed.task.clone());
    handle.notify_run_status(old_run.id.clone(), RunStatus::Succeeded, seed.task.clone());
    std::thread::sleep(Duration::from_millis(30));

    assert_eq!(
        handle.status().phase,
        AutomationPhase::Running {
            run_id: String::new(),
            task_id: seed.task.clone(),
        }
    );
    assert_eq!(
        seed.ws
            .store
            .tasks()
            .unwrap()
            .iter()
            .find(|t| t.id == seed.task)
            .unwrap()
            .status,
        TaskStatus::Open
    );

    // Genuine new run binds and completes cleanly.
    handle.notify_run_started("run-fresh".into(), seed.task.clone());
    wait("fresh run bound", || {
        handle.status().phase
            == AutomationPhase::Running {
                run_id: "run-fresh".into(),
                task_id: seed.task.clone(),
            }
    });
    handle.notify_run_status("run-fresh".into(), RunStatus::Succeeded, seed.task.clone());
    wait("waiting after fresh run succeeded", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    assert_eq!(
        seed.ws
            .store
            .tasks()
            .unwrap()
            .iter()
            .find(|t| t.id == seed.task)
            .unwrap()
            .status,
        TaskStatus::Done
    );

    handle.shutdown();
}

#[test]
fn awaiting_approval_pause_auto_resumes_on_running_and_marks_done_on_success() {
    let seed = seeded("auto-approval-resume", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            interval_minutes: 15,
            chain_on_success: false,
            mark_task_done_on_success: true,
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    handle.start_loop();
    wait("running before approval", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_started("run-1".into(), seed.task.clone());
    wait("run-1 bound", || {
        handle.status().phase
            == AutomationPhase::Running {
                run_id: "run-1".into(),
                task_id: seed.task.clone(),
            }
    });

    // Run pauses at approval gate -> automation pauses with run_awaiting_approval.
    handle.notify_run_status(
        "run-1".into(),
        RunStatus::AwaitingApproval,
        seed.task.clone(),
    );
    wait("paused on approval", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_awaiting_approval".into(),
            }
    });

    // Repeated AwaitingApproval notices do not duplicate the paused log entry.
    handle.notify_run_status(
        "run-1".into(),
        RunStatus::AwaitingApproval,
        seed.task.clone(),
    );

    // Operator approves -> run resumes Running -> automation returns to Running.
    handle.notify_run_status("run-1".into(), RunStatus::Running, seed.task.clone());
    wait("resumed running after approval", || {
        handle.status().phase
            == AutomationPhase::Running {
                run_id: "run-1".into(),
                task_id: seed.task.clone(),
            }
    });

    // Run hits a second approval gate (e.g., retry blocked CI, then merge approval), then
    // finishes Succeeded directly without an intermediate Running notice.
    handle.notify_run_status(
        "run-1".into(),
        RunStatus::AwaitingApproval,
        seed.task.clone(),
    );
    wait("paused on second approval", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_awaiting_approval".into(),
            }
    });
    handle.notify_run_status("run-1".into(), RunStatus::Succeeded, seed.task.clone());
    wait("waiting after approval-paused run succeeded", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });

    let tasks = seed.ws.store.tasks().unwrap();
    assert_eq!(
        tasks.iter().find(|t| t.id == seed.task).unwrap().status,
        TaskStatus::Done
    );
    let logs = seed.ws.store.automation_logs().unwrap();
    assert_eq!(logs[0].outcome, "done");
    assert_eq!(logs[0].reason, "run_succeeded");
    let paused_count = logs
        .iter()
        .filter(|e| e.outcome == "paused" && e.reason == "run_awaiting_approval")
        .count();
    assert_eq!(paused_count, 2);

    handle.shutdown();
}

#[test]
fn reopened_and_operator_pauses_are_never_cleared_by_approval_recovery() {
    let seed = seeded("auto-approval-keeps-strong-pause", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed.flow.clone(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let (_wakes, waker) = noop_waker();
    let handle = AutomationHandle::start_with_chain_delay(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
        Duration::from_millis(10),
    )
    .unwrap();

    // 1. Reopened pause: check_now starts a run that hits AwaitingApproval -> Running -> Succeeded.
    // Must stay Paused { reason: "reopened" }.
    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "reopened".into()
        }
    );
    handle.check_now();
    wait("one-off run started", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_status(
        "run-reopen".into(),
        RunStatus::AwaitingApproval,
        seed.task.clone(),
    );
    handle.notify_run_status("run-reopen".into(), RunStatus::Running, seed.task.clone());
    handle.notify_run_status("run-reopen".into(), RunStatus::Succeeded, seed.task.clone());
    wait("reopened pause preserved after approval recovery", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "reopened".into(),
            }
    });

    // 2. Operator pause: start_loop -> run hits AwaitingApproval -> operator pauses manually ->
    // run resumes & succeeds -> must stay Paused { reason: "operator" }.
    let t2 = seed.ws.store.create_task(task_input("Second")).unwrap();
    handle.start_loop();
    wait("second run started", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_status("run-op".into(), RunStatus::AwaitingApproval, t2.id.clone());
    wait("paused on approval", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "run_awaiting_approval".into(),
            }
    });
    handle.pause_loop();
    wait("paused by operator", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "operator".into(),
            }
    });
    handle.notify_run_status("run-op".into(), RunStatus::Running, t2.id.clone());
    handle.notify_run_status("run-op".into(), RunStatus::Succeeded, t2.id.clone());
    wait("t2 marked done while staying operator-paused", || {
        seed.ws
            .store
            .tasks()
            .unwrap()
            .iter()
            .find(|t| t.id == t2.id)
            .is_some_and(|t| t.status == TaskStatus::Done)
    });
    assert_eq!(
        handle.status().phase,
        AutomationPhase::Paused {
            reason: "operator".into()
        }
    );

    handle.shutdown();
}

mod card;
mod deleted_flow;
mod unpicked;
