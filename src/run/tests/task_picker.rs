//! The task picker step: it passes the run's task on, and no start goes without one.

use super::vcs::{automatic, writer};
use super::*;
use crate::run::fake::{Scripted, Seed, one_agent, seeded};

#[test]
fn a_run_goes_through_the_picker_to_the_next_step_with_its_task() {
    let mut rig = Rig::new();
    let w = writer(rig.store());
    let nodes = vec![
        plain("pick", NodeKind::TaskPicker, &[]),
        agent("build", &w, &["pick"]),
    ];
    let id = rig.start_with(nodes, vec![], automatic());
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(run.task.as_ref().map(|t| t.title.as_str()), Some("Do it"));
    assert_eq!(rig.fake.launched(), ["build"]);
}

#[test]
fn a_picker_start_needs_a_task_and_a_claim_needs_it_open() {
    let seed = seeded("picker-claim", one_agent);
    let flow = seed.app_store.flow(&seed.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    input.nodes[0].depends_on = vec!["pick".into()];
    input.nodes.push(plain("pick", NodeKind::TaskPicker, &[]));
    seed.app_store.save_flow(&seed.flow, input).unwrap();

    let fake = Scripted::shared();
    let start = |task| {
        prepare_or_enqueue(
            &seed.ws.store,
            &seed.app_store,
            fake.vcs(),
            &crate::run::fake::ready_providers(),
            &[],
            &[],
            StartRequest {
                flow_id: seed.flow.clone(),
                flow_version: None,
                task,
                thread_target: None,
                queue_if_full: true,
                from_queue_id: None,
            },
        )
    };
    let code = |result: crate::error::Result<Admission>| result.unwrap_err().code();

    let none = RunTaskSource::None {
        inputs: Default::default(),
        trigger: Default::default(),
    };
    assert_eq!(code(start(none)), "task_required");
    assert!(seed.ws.store.next_eligible_queued().unwrap().is_none());

    let claim = || RunTaskSource::Claim(seed.task.clone());
    assert!(start(claim()).is_ok());
    let status = |s: &Seed| s.ws.store.tasks().unwrap()[0].status;
    assert_eq!(status(&seed), TaskStatus::InProgress);
    assert_eq!(code(start(claim())), "task_not_open");
}

#[test]
fn a_claim_leaves_a_queued_task_to_the_queue() {
    let seed = seeded("picker-queued", one_agent);
    let entry = seed
        .ws
        .store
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

    let fake = Scripted::shared();
    let start = |task, from_queue_id| {
        prepare_or_enqueue(
            &seed.ws.store,
            &seed.app_store,
            fake.vcs(),
            &crate::run::fake::ready_providers(),
            &[],
            &[],
            StartRequest {
                flow_id: seed.flow.clone(),
                flow_version: None,
                task,
                thread_target: None,
                queue_if_full: false,
                from_queue_id,
            },
        )
    };
    let claim = start(RunTaskSource::Claim(seed.task.clone()), None);
    assert_eq!(claim.unwrap_err().code(), "task_not_open");
    assert_eq!(seed.ws.store.run_queue().unwrap().len(), 1);

    // The queue's own start takes it.
    let queued = start(RunTaskSource::Existing(seed.task.clone()), Some(entry.id));
    assert!(matches!(queued, Ok(Admission::Started(..))));
    assert!(seed.ws.store.run_queue().unwrap().is_empty());
}

#[test]
fn a_picker_interval_defaults_to_a_minute_in_older_workflows() {
    let node = plain("pick", NodeKind::TaskPicker, &[]);
    assert_eq!(serde_json::to_value(node.kind).unwrap(), "task_picker");
    let mut config = serde_json::to_value(&node.config).unwrap();
    config.as_object_mut().unwrap().remove("interval_seconds");
    let back: NodeConfig = serde_json::from_value(config).unwrap();
    assert_eq!(back.interval_seconds, 60);
}

#[test]
fn only_a_refused_claim_is_reported_as_one() {
    let seed = seeded("picker-claim-notice", one_agent);
    let fake = Scripted::shared();
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
    seed.ws
        .store
        .set_task_status(&seed.task, TaskStatus::Done)
        .unwrap();
    let refusal = |task| {
        crate::run::fake::wait("the runner is free", || !runner.starting());
        runner.start(task, &seed.flow).unwrap();
        let mut seen = None;
        crate::run::fake::wait("a refusal", || {
            for notice in runner.notices() {
                match notice {
                    Notice::Failed(error) => seen = Some((false, error.code())),
                    Notice::StartRefused { error, claim, .. } => seen = Some((claim, error.code())),
                    _ => {}
                }
            }
            seen.is_some()
        });
        seen.unwrap()
    };
    assert_eq!(
        refusal(RunTaskSource::Claim(seed.task.clone())),
        (true, "task_not_open")
    );
    assert!(!refusal(RunTaskSource::Existing("gone".into())).0);
}

#[test]
fn a_trigger_on_a_picker_workflow_is_refused_when_saved_and_starts_nothing() {
    let seed = seeded("picker-trigger", one_agent);
    let trigger = ProjectTrigger {
        name: "Every minute".into(),
        flow_id: seed.flow.clone(),
        enabled: true,
        spec: TriggerSpec::Schedule {
            interval_seconds: 60,
        },
        ..ProjectTrigger::default()
    };
    let save = |t: &ProjectTrigger| seed.ws.store.save_usable_trigger(Some(&seed.app_store), t);
    let saved = save(&trigger).unwrap();

    let flow = seed.app_store.flow(&seed.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    input.nodes[0].depends_on = vec!["pick".into()];
    input.nodes.push(plain("pick", NodeKind::TaskPicker, &[]));
    seed.app_store.save_flow(&seed.flow, input).unwrap();

    assert_eq!(save(&saved).unwrap_err().code(), "task_required");
    let mut off = saved.clone();
    off.enabled = false;
    save(&off).unwrap();

    let fake = Scripted::shared();
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
    runner
        .start_trigger(crate::run::triggers::FiredTrigger {
            trigger_id: saved.id,
            flow_id: seed.flow.clone(),
            inputs: Default::default(),
            meta: RunTriggerMeta {
                kind: RunTriggerKind::Schedule,
                ..Default::default()
            },
        })
        .unwrap();
    crate::run::fake::wait("the trigger is handled", || !runner.starting());
    runner
        .start(RunTaskSource::Existing("gone".into()), &seed.flow)
        .unwrap();
    // The later start's refusal is the only one.
    let mut codes = Vec::new();
    crate::run::fake::wait("a refusal", || {
        for notice in runner.notices() {
            if let Notice::Failed(error) | Notice::StartRefused { error, .. } = notice {
                codes.push(error.code());
            }
        }
        !codes.is_empty()
    });
    assert_eq!(codes.len(), 1);
    assert_ne!(codes[0], "task_required");
}
