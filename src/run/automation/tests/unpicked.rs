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
