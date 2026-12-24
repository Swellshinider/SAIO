//! Input the AI picker did not pick from is not sent again.

use super::*;

fn start(seed: &crate::run::fake::Seed, backend: Arc<RecordingBackend>) -> AutomationHandle {
    let (_wakes, waker) = noop_waker();
    AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        backend,
        waker,
    )
    .unwrap()
}

#[test]
fn an_unchanged_backlog_is_asked_about_once() {
    let seed = seeded("auto-unpicked", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(seed.profile.clone()),
            pause_on_failure: false,
            ..AutomationConfig::default()
        })
        .unwrap();
    let backend = RecordingBackend::new();
    let none = || report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: String::new(),
        reason: "Nothing yet".into(),
    };
    let handle = start(&seed, backend.clone());
    let asked = |n: usize| {
        wait("asked", || backend.jobs().len() >= n);
        assert_eq!(backend.jobs().len(), n);
    };
    let another = |title: &str| seed.ws.store.create_task(task_input(title)).unwrap();

    // An answer of "none".
    backend.push_picker_report(none());
    handle.start_loop();
    asked(1);
    handle.tick();
    handle.tick();
    // Changed input is asked about; this time the client fails.
    backend
        .inner
        .scripted_agents
        .lock()
        .unwrap()
        .entry(PICKER_NODE_ID.into())
        .or_default()
        .push_back(Err("crashed".into()));
    another("Two");
    handle.tick();
    asked(2);
    handle.tick();
    // An unusable answer.
    backend.push_picker_report(report::TaskPickReport {
        task_id: "no-such-task".into(),
        ..none()
    });
    another("Three");
    handle.tick();
    asked(3);
    handle.tick();
    // A pick whose start is refused is not paid for again either.
    backend.push_picker_report(report::TaskPickReport {
        task_id: seed.task.clone(),
        ..none()
    });
    another("Four");
    handle.tick();
    asked(4);
    handle.notify_start_refused("gh_missing".into());
    handle.tick();
    // The operator asks again whatever the input.
    backend.push_picker_report(none());
    handle.check_now();
    asked(5);
    // Once paused, every command before this one was handled.
    handle.pause_loop();
    wait("caught up", || {
        matches!(handle.status().phase, AutomationPhase::Paused { .. })
    });
    assert_eq!(backend.jobs().len(), 5);
    handle.shutdown();
}

/// The answer may be about the repository, which the input does not show.
#[test]
fn an_answer_of_none_is_asked_again_after_the_cooldown() {
    let seed = seeded("auto-none-expiry", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(seed.profile.clone()),
            ..AutomationConfig::default()
        })
        .unwrap();
    let backend = RecordingBackend::new();
    let none = || report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: String::new(),
        reason: "Nothing yet".into(),
    };
    let handle = start(&seed, backend.clone());
    backend.push_picker_report(none());
    handle.start_loop();
    wait("answered", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    handle.elapse(PICKER_RETRY_COOLDOWN - Duration::from_secs(60));
    handle.tick();
    // Once paused, every command before this one was handled.
    handle.pause_loop();
    wait("caught up", || {
        matches!(handle.status().phase, AutomationPhase::Paused { .. })
    });
    assert_eq!(backend.jobs().len(), 1);
    backend.push_picker_report(none());
    handle.elapse(Duration::from_secs(60));
    handle.tick();
    wait("asked again", || backend.jobs().len() == 2);
    handle.shutdown();
}

#[test]
fn a_lost_claim_leaves_the_run_that_won_it_alone() {
    let seed = seeded("auto-lost-bound", one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            mark_task_done_on_success: true,
            ..AutomationConfig::default()
        })
        .unwrap();
    let handle = start(&seed, RecordingBackend::new());
    handle.start_loop();
    wait("picked", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_run_started("manual".into(), seed.task.clone());
    handle.notify_start_refused("run_active".into());
    wait("waiting again", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    handle.notify_run_status("manual".into(), RunStatus::Succeeded, seed.task.clone());
    handle.pause_loop();
    wait("caught up", || {
        matches!(handle.status().phase, AutomationPhase::Paused { .. })
    });
    assert_eq!(seed.ws.store.tasks().unwrap()[0].status, TaskStatus::Open);
    handle.shutdown();
}

#[test]
fn a_queued_task_is_not_offered_to_either_picker() {
    let seed = seeded("auto-queued", one_agent);
    let store = &seed.ws.store;
    store
        .enqueue_run(RunQueueEntry {
            id: String::new(),
            seq: 0,
            flow_id: seed.flow.clone(),
            flow_version: 1,
            task: QueuedTaskSource::Existing {
                task_id: seed.task.clone(),
            },
            run_inputs: Default::default(),
            trigger: Default::default(),
            thread_target: None,
            resume_run_id: None,
            enqueued_at: String::new(),
        })
        .unwrap();
    let mut config = AutomationConfig {
        workflow_id: seed.flow.clone(),
        picker_mode: TaskPickerMode::Agent,
        picker_profile_id: Some(seed.profile.clone()),
        pause_on_failure: false,
        ..AutomationConfig::default()
    };
    store.save_automation_config(&config).unwrap();
    let backend = RecordingBackend::new();
    let handle = start(&seed, backend.clone());
    handle.start_loop();
    wait("nothing to pick", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    assert!(backend.jobs().is_empty());

    let mut free = task_input("Free one");
    free.priority = Priority::Low;
    let free = store.create_task(free).unwrap();
    backend.push_picker_report(report::TaskPickReport {
        version: report::TASK_PICK.into(),
        task_id: String::new(),
        reason: "Nothing yet".into(),
    });
    handle.tick();
    wait("asked", || !backend.jobs().is_empty());
    let prompt = backend.jobs()[0].prompt.clone();
    assert!(prompt.contains(&free.id) && !prompt.contains(&seed.task));

    config.picker_mode = TaskPickerMode::Priority;
    store.save_automation_config(&config).unwrap();
    handle.check_now();
    wait(
        "picked",
        || matches!(&handle.status().phase, AutomationPhase::Running { task_id, .. } if *task_id == free.id),
    );
    handle.shutdown();
}

#[test]
fn a_refusal_is_news_once_until_a_run_starts_or_the_loop_resumes() {
    let seed = seeded("auto-refusal", one_agent);
    let handle = start(&seed, RecordingBackend::new());
    assert!(handle.new_refusal("gh_missing"));
    assert!(!handle.new_refusal("gh_missing"));
    assert!(handle.new_refusal("flow_invalid"));
    assert!(handle.new_refusal("gh_missing"));
    handle.notify_run_started("manual".into(), seed.task.clone());
    wait("forgotten after a run", || handle.new_refusal("gh_missing"));
    handle.start_loop();
    wait("forgotten after a resume", || {
        handle.new_refusal("gh_missing")
    });
    handle.shutdown();
}
