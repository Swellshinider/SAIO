//! The task picker step's interval, a lost claim and the short log.

use super::*;
use crate::store::tests::task_input;

fn start(seed: &crate::run::fake::Seed) -> AutomationHandle {
    let (_wakes, waker) = noop_waker();
    AutomationHandle::start(
        project::db_path(&seed.dir.0),
        seed.app_db.clone(),
        seed.dir.0.clone(),
        RecordingBackend::new(),
        waker,
    )
    .unwrap()
}

fn config(seed: &crate::run::fake::Seed, pause_on_failure: bool) {
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            workflow_id: seed.flow.clone(),
            pause_on_failure,
            ..AutomationConfig::default()
        })
        .unwrap();
}

fn waits(handle: &AutomationHandle) -> Option<u64> {
    match handle.status().phase {
        AutomationPhase::Waiting { next_check_in_secs } => Some(next_check_in_secs),
        _ => None,
    }
}

#[test]
fn the_card_sets_the_interval_once_the_saved_workflow_is_reloaded() {
    let seed = seeded("auto-card", one_agent);
    seed.ws.store.delete_task(&seed.task).unwrap();
    config(&seed, true);
    let handle = start(&seed);
    handle.start_loop();
    wait("waiting in minutes", || {
        waits(&handle).is_some_and(|s| s > 800)
    });

    let flow = seed.app_store.flow(&seed.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    let mut pick = FlowNode::new("pick", NodeKind::TaskPicker);
    pick.config.interval_seconds = 20;
    input.nodes[0].depends_on = vec!["pick".into()];
    input.nodes.push(pick);
    seed.app_store.save_flow(&seed.flow, input).unwrap();
    handle.reload_config();
    wait("waiting in seconds", || {
        waits(&handle).is_some_and(|s| s <= 20)
    });
    handle.shutdown();
}

#[test]
fn an_unchanged_outcome_is_logged_once() {
    let seed = seeded("auto-dedupe", one_agent);
    seed.ws.store.delete_task(&seed.task).unwrap();
    config(&seed, false);
    let handle = start(&seed);
    let logs = || seed.ws.store.automation_logs().unwrap();
    handle.start_loop();
    wait("first check", || logs().len() == 1);
    for _ in 0..3 {
        handle.check_now();
    }

    // A refusal that repeats is one entry too, and no `started` for a run that never was.
    seed.ws.store.create_task(task_input("One")).unwrap();
    for _ in 0..3 {
        handle.check_now();
        wait("picked", || {
            matches!(handle.status().phase, AutomationPhase::Running { .. })
        });
        handle.notify_start_refused("gh_missing".into());
        wait("refused", || waits(&handle).is_some());
    }
    let outcomes: Vec<_> = logs().into_iter().map(|e| e.reason).collect();
    assert_eq!(outcomes, ["gh_missing", "no_open_tasks"]);
    handle.shutdown();
}

#[test]
fn a_task_taken_before_the_start_sends_the_picker_back_to_waiting() {
    let seed = seeded("auto-lost", one_agent);
    config(&seed, true);
    let handle = start(&seed);
    handle.start_loop();
    wait("picked", || {
        matches!(handle.status().phase, AutomationPhase::Running { .. })
    });
    handle.notify_start_refused("task_not_open".into());
    wait("waiting again", || waits(&handle).is_some());
    assert_eq!(handle.status().last_error, None);
    assert!(seed.ws.store.automation_logs().unwrap().is_empty());
    handle.shutdown();
}
