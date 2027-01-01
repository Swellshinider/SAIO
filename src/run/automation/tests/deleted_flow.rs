//! Deleted workflow handling in `AutomationWorker` and `prepare_or_enqueue`.

use super::*;
use crate::run::{RunTaskSource, StartRequest, prepare_or_enqueue};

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
fn deleted_workflow_pauses_before_calling_ai_picker_or_needing_open_tasks() {
    let seed = seeded("auto-del-picker", one_agent);
    seed.ws.store.delete_task(&seed.task).unwrap();
    seed.app_store.delete_flow(&seed.flow).unwrap();
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            picker_mode: TaskPickerMode::Agent,
            picker_profile_id: Some(seed.profile.clone()),
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let handle = start(&seed, backend.clone());
    handle.start_loop();
    wait("paused on deleted workflow", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "workflow_not_found".into(),
            }
    });
    assert_eq!(
        handle.status().last_error.as_deref(),
        Some("workflow_not_found")
    );
    assert!(
        backend.jobs().is_empty(),
        "AI picker must not run when the workflow is deleted"
    );
    assert!(
        handle
            .drain_notices()
            .iter()
            .all(|n| !matches!(n, AutomationNotice::TriggerRun { .. }))
    );
    let logs = seed.ws.store.automation_logs().unwrap();
    assert_eq!(logs[0].outcome, "error");
    assert_eq!(logs[0].reason, "workflow_not_found");
    handle.shutdown();
}

#[test]
fn deleting_workflow_pauses_waiting_automation_and_reconfiguring_clears_error() {
    let seed = seeded("auto-del-reload", one_agent);
    seed.ws.store.delete_task(&seed.task).unwrap();
    let replacement = seed
        .app_store
        .create_flow(FlowInput {
            name: "Replacement".into(),
            ..FlowInput::from_definition(&seed.app_store.flow(&seed.flow).unwrap())
        })
        .unwrap();
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();

    let backend = RecordingBackend::new();
    let handle = start(&seed, backend);
    handle.start_loop();
    wait("waiting with no open tasks", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });

    // Deleting the configured workflow and reloading immediately pauses with workflow_not_found.
    seed.app_store.delete_flow(&seed.flow).unwrap();
    handle.reload_config();
    wait("paused immediately on reload", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "workflow_not_found".into(),
            }
    });
    assert_eq!(
        handle.status().last_error.as_deref(),
        Some("workflow_not_found")
    );

    // Reconfiguring to an existing workflow clears the deleted-workflow error and stays safely paused.
    let mut cfg = seed.ws.store.automation_config().unwrap();
    cfg.workflow_id = replacement.id;
    seed.ws.store.save_automation_config(&cfg).unwrap();
    handle.reload_config();
    wait("cleared to operator pause", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "operator".into(),
            }
    });
    assert_eq!(handle.status().last_error, None);
    handle.shutdown();
}

#[test]
fn prepare_or_enqueue_reports_workflow_not_found_for_deleted_flow() {
    let seed = seeded("prepare-del-flow", one_agent);
    seed.app_store.delete_flow(&seed.flow).unwrap();
    let fake = Scripted::shared();
    let req = StartRequest {
        flow_id: seed.flow.clone(),
        flow_version: None,
        task: RunTaskSource::Existing(seed.task.clone()),
        thread_target: None,
        queue_if_full: false,
        from_queue_id: None,
    };
    let err = prepare_or_enqueue(
        &seed.ws.store,
        &seed.app_store,
        fake.vcs(),
        &crate::run::fake::ready_providers(),
        &[],
        &[],
        req,
    )
    .unwrap_err();
    assert_eq!(err, Error::Validation("workflow_not_found"));

    // Pinned workflow version also reports workflow_not_found when the workflow was deleted.
    let pinned = StartRequest {
        flow_id: seed.flow.clone(),
        flow_version: Some(1),
        task: RunTaskSource::Existing(seed.task.clone()),
        thread_target: None,
        queue_if_full: false,
        from_queue_id: None,
    };
    let pinned_err = prepare_or_enqueue(
        &seed.ws.store,
        &seed.app_store,
        fake.vcs(),
        &crate::run::fake::ready_providers(),
        &[],
        &[],
        pinned,
    )
    .unwrap_err();
    assert_eq!(pinned_err, Error::Validation("workflow_not_found"));
}

#[test]
fn deleted_workflow_pauses_even_when_pause_on_failure_is_false_and_from_reopened_or_mid_run() {
    // 1. pause_on_failure == false still pauses on workflow_not_found.
    let seed = seeded("auto-del-nofailpause", one_agent);
    seed.ws.store.delete_task(&seed.task).unwrap();
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            pause_on_failure: false,
            ..AutomationConfig::default()
        })
        .unwrap();
    let handle = start(&seed, RecordingBackend::new());
    handle.start_loop();
    wait("waiting", || {
        matches!(handle.status().phase, AutomationPhase::Waiting { .. })
    });
    seed.app_store.delete_flow(&seed.flow).unwrap();
    handle.reload_config();
    wait("paused even without pause_on_failure", || {
        handle.status().phase
            == AutomationPhase::Paused {
                reason: "workflow_not_found".into(),
            }
    });
    handle.shutdown();

    // 2. Boot-paused ("reopened") automation updates to workflow_not_found when workflow is deleted.
    let seed2 = seeded("auto-del-reopened", one_agent);
    seed2
        .ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: true,
            workflow_id: seed2.flow.clone(),
            pause_on_failure: true,
            ..AutomationConfig::default()
        })
        .unwrap();
    let handle2 = start(&seed2, RecordingBackend::new());
    assert_eq!(
        handle2.status().phase,
        AutomationPhase::Paused {
            reason: "reopened".into()
        }
    );
    seed2.app_store.delete_flow(&seed2.flow).unwrap();
    handle2.reload_config();
    wait("reopened becomes workflow_not_found", || {
        handle2.status().phase
            == AutomationPhase::Paused {
                reason: "workflow_not_found".into(),
            }
    });
    handle2.shutdown();

    // 3. Workflow deleted mid-run pauses immediately once the in-flight run succeeds.
    let seed3 = seeded("auto-del-midrun", one_agent);
    seed3
        .ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed3.flow.clone(),
            pause_on_failure: false,
            ..AutomationConfig::default()
        })
        .unwrap();
    let handle3 = start(&seed3, RecordingBackend::new());
    handle3.start_loop();
    wait("running", || {
        matches!(handle3.status().phase, AutomationPhase::Running { .. })
    });
    seed3.app_store.delete_flow(&seed3.flow).unwrap();
    handle3.notify_run_status("run-mid".into(), RunStatus::Succeeded, seed3.task.clone());
    wait("paused immediately after mid-run deletion", || {
        handle3.status().phase
            == AutomationPhase::Paused {
                reason: "workflow_not_found".into(),
            }
    });
    handle3.shutdown();
}

#[test]
fn save_usable_trigger_refuses_enabling_deleted_workflow_but_allows_disabling() {
    let seed = seeded("trigger-del-flow", one_agent);
    let second = seed
        .app_store
        .create_flow(FlowInput {
            name: "Second".into(),
            ..FlowInput::from_definition(&seed.app_store.flow(&seed.flow).unwrap())
        })
        .unwrap();
    seed.app_store.delete_flow(&seed.flow).unwrap();

    let mut deleted_target = ProjectTrigger {
        name: "Broken".into(),
        flow_id: seed.flow.clone(),
        enabled: true,
        spec: TriggerSpec::Schedule {
            interval_seconds: 60,
        },
        ..ProjectTrigger::default()
    };
    assert_eq!(
        seed.ws
            .store
            .save_usable_trigger(Some(&seed.app_store), &deleted_target)
            .unwrap_err(),
        Error::Validation("workflow_not_found")
    );
    deleted_target.enabled = false;
    seed.ws
        .store
        .save_usable_trigger(Some(&seed.app_store), &deleted_target)
        .unwrap();

    let deleted_source = ProjectTrigger {
        name: "Broken chain".into(),
        flow_id: second.id,
        enabled: true,
        spec: TriggerSpec::FlowCompleted {
            source_flow_id: seed.flow.clone(),
            on_status: "succeeded".into(),
        },
        ..ProjectTrigger::default()
    };
    assert_eq!(
        seed.ws
            .store
            .save_usable_trigger(Some(&seed.app_store), &deleted_source)
            .unwrap_err(),
        Error::Validation("workflow_not_found")
    );
}
