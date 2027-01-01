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
}
