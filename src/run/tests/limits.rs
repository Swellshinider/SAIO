//! Turn and tool-call limits, and extending them.

use super::*;

/// A client stopped for going over its limits, having used this much.
fn over_limit(turns: u32, tool_calls: u32) -> Step {
    Step::Over(AgentUsage {
        turns,
        tool_calls,
        seconds: 0,
    })
}

/// A profile with 5 turns and 4 tool calls.
fn limited(store: &Store) -> String {
    let mut input = agent_input("Limited", "worker");
    input.limits.max_turns = Some(5);
    input.limits.max_tool_calls = Some(4);
    input.limits.max_instances = 4;
    store.create_agent(input).unwrap().id
}

fn extend(run: &str, node: &str, by: u32) -> Command {
    Command::ExtendLimit {
        run: run.into(),
        node: node.into(),
        by,
    }
}

fn turns_and_tool_calls(rig: &Rig) -> Vec<(Option<u32>, Option<u32>)> {
    let limits = rig.fake.limits.lock().unwrap();
    limits.iter().map(|l| (l.1, l.2)).collect()
}

fn unlimited_agent(store: &Store) -> FlowNode {
    let mut input = agent_input("Unlimited", "worker");
    input.limits.max_turns = None;
    input.limits.max_runtime_seconds = None;
    input.limits.max_tool_calls = None;
    input.limits.max_questions = None;
    let profile = store.create_agent(input).unwrap();
    let mut node = agent("a", &profile.id, &[]);
    node.timeout_seconds = None;
    node
}

#[test]
fn an_unlimited_step_completes_without_a_watchdog_timeout() {
    let mut rig = Rig::new();
    let node = unlimited_agent(rig.store());
    let id = rig.prepare(vec![node], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.fake.clock.store(1805, Ordering::SeqCst);
    rig.tick();

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(*rig.fake.limits.lock().unwrap(), [(None, None, None)]);
}

#[test]
fn cancel_stops_an_unlimited_step() {
    let mut rig = Rig::new();
    let node = unlimited_agent(rig.store());
    rig.fake.script("a", vec![Step::Hang]);
    let id = rig.prepare(vec![node], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.send(Command::Cancel(id.clone()));

    assert_eq!(rig.run(&id).status, RunStatus::Cancelled);
    assert!(rig.fake.cancels.lock().unwrap()[0].load(Ordering::SeqCst));
    assert_eq!(rig.engine.in_flight(), 0);
}

#[test]
fn an_unlimited_run_is_not_stopped_by_what_it_uses() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.script("a", vec![spent(1e9, 1_000_000_000)]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &["a"])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn a_cost_limit_on_one_side_only_still_applies() {
    for (project, flow) in [(None, Some(5.0)), (Some(5.0), None)] {
        let mut rig = Rig::new();
        rig.store()
            .save_budget(&Budget {
                max_cost_per_task: project,
                ..Budget::default()
            })
            .unwrap();
        let p = worker(rig.store());
        rig.fake.script("a", vec![spent(6.0, 1)]);
        let settings = FlowSettings {
            budget_usd: flow,
            ..FlowSettings::default()
        };
        let nodes = vec![agent("a", &p, &[]), agent("b", &p, &["a"])];
        let id = rig.start_with(nodes, vec![], settings);
        let run = rig.run(&id);
        assert_eq!(run.cause.as_deref(), Some("budget_exceeded"));
        assert_eq!(rig.fake.launched(), vec!["a"]);
    }
}

#[test]
fn either_finite_timeout_can_bound_the_step() {
    for (node_limit, profile_limit, effective) in [
        (None, Some(60), Some(60)),
        (Some(50), None, Some(50)),
        (Some(50), Some(60), Some(50)),
    ] {
        let mut rig = Rig::new();
        let mut input = agent_input("Worker", "worker");
        input.limits.max_runtime_seconds = profile_limit;
        let profile = rig.store().create_agent(input).unwrap();
        let mut node = agent("a", &profile.id, &[]);
        node.timeout_seconds = node_limit;
        let id = rig.start(vec![node], vec![]);
        assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
        assert_eq!(rig.fake.limits.lock().unwrap()[0].0, effective);
    }
}

#[test]
fn a_zero_node_timeout_still_expires_before_agent_launch() {
    let mut rig = Rig::new();
    let mut node = unlimited_agent(rig.store());
    node.timeout_seconds = Some(0);
    let id = rig.start(vec![node], vec![]);
    assert_eq!(rig.node(&id, "a").failure.as_deref(), Some("timeout"));
    assert!(rig.fake.launched().is_empty());
}

#[test]
fn a_limit_stop_blocks_the_step_at_once_and_keeps_its_work() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake.script("a", vec![over_limit(6, 2), ok()]);
    let id = rig.start(vec![retrying(agent("a", &p, &[]), 1)], vec![]);

    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::Blocked);
    assert_eq!(a.failure.as_deref(), Some("limit_exceeded"));
    assert_eq!(rig.fake.launched(), vec!["a"], "no automatic retry");
    assert!(a.agent_instances[0].stopped_at_limit);
    assert!(a.agent_instances[0].checkpoint.is_some());
}

#[test]
fn a_writer_stopped_at_its_limit_has_its_work_committed() {
    let mut rig = Rig::new();
    let mut input = agent_input("Writer", "worker");
    input.permissions.filesystem.write = true;
    let p = rig.store().create_agent(input).unwrap().id;
    rig.fake.script("a", vec![over_limit(10_000, 0)]);
    rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.fake.vcs.commits.lock().unwrap().len(), 1);
}

#[test]
fn extending_the_limit_continues_only_the_stopped_instance_on_its_work() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake.script("wide", vec![ok(), over_limit(6, 2), ok()]);
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.node(&id, "wide").status, NodeStatus::Blocked);

    rig.send(extend(&id, "wide", 50));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // The one turn it went over by is forgiven, so exactly 50 more turns are left,
    // and the tool calls it had left grow by 50.
    assert_eq!(
        turns_and_tool_calls(&rig),
        [(Some(5), Some(4)), (Some(5), Some(4)), (Some(50), Some(52))]
    );
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    assert_eq!(trees.len(), 3);
    assert_eq!(trees[2].name, "wide-1");
    assert_eq!(trees[2].start, trees[2].branch);
    let prompts = prompts_of(&rig, "wide");
    assert!(!prompts[1].contains(agent::LIMIT_NOTE));
    assert!(prompts[2].contains("# Task") && prompts[2].contains(agent::LIMIT_NOTE));
    let instance = &rig.node(&id, "wide").agent_instances[1];
    assert!(!instance.stopped_at_limit && instance.checkpoint.is_none());
    let events = rig.store().events(&id).unwrap();
    let extended = events.iter().find(|e| e.kind == EventKind::LimitExtended);
    assert_eq!(extended.unwrap().detail.as_deref(), Some("50"));
}

#[test]
fn extending_a_finite_limit_preserves_unlimited_usage() {
    let mut rig = Rig::new();
    let mut input = agent_input("Limited", "worker");
    input.limits.max_turns = Some(5);
    input.limits.max_tool_calls = None;
    let profile = rig.store().create_agent(input).unwrap();
    rig.fake.script("a", vec![over_limit(6, 1000), ok()]);
    let id = rig.start(vec![agent("a", &profile.id, &[])], vec![]);
    rig.send(extend(&id, "a", 50));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        turns_and_tool_calls(&rig),
        [(Some(5), None), (Some(50), None)]
    );
    assert_eq!(rig.node(&id, "a").agent_instances[0].usage.tool_calls, 1000);
}

#[test]
fn only_a_step_stopped_by_its_limit_can_be_extended() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake.script("a", vec![Step::Fail("client_failed")]);
    rig.fake.script("b", vec![over_limit(6, 2)]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &[])], vec![]);

    rig.send(extend(&id, "a", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
    for by in [0, MAX_LIMIT_EXTENSION + 1] {
        rig.send(extend(&id, "b", by));
        assert_eq!(rig.failure(), Some("invalid_state"), "{by}");
    }

    // A step stopped before work was kept has nothing to continue.
    let mut run = rig.run(&id);
    let i = run.node_index("b").unwrap();
    run.nodes[i].agent_instances[0].stopped_at_limit = false;
    rig.store().save_run(&run).unwrap();
    rig.send(extend(&id, "b", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
    assert_eq!(rig.node(&id, "b").status, NodeStatus::Blocked);
}

#[test]
fn another_failure_in_the_same_step_wins_over_a_limit_stop() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake
        .script("wide", vec![over_limit(6, 2), Step::Fail("client_failed")]);
    let id = rig.start(vec![wide], vec![]);
    let node = rig.node(&id, "wide");
    assert_eq!(node.failure.as_deref(), Some("client_failed"));
    rig.send(extend(&id, "wide", 50));
    assert_eq!(rig.failure(), Some("invalid_state"));
}

#[test]
fn an_interrupted_extension_keeps_the_work_and_the_extension() {
    let mut rig = Rig::new();
    let p = limited(rig.store());
    rig.fake
        .script("a", vec![over_limit(6, 2), Step::Hang, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.engine.handle(Msg::Command(extend(&id, "a", 50)));
    rig.until(|rig| rig.fake.started() == 2);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert!(rig.node(&id, "a").agent_instances[0].checkpoint.is_some());
    rig.send(Command::Resume(id.clone()));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    assert_eq!(trees[2].start, trees[2].branch);
    assert_eq!(turns_and_tool_calls(&rig)[2], (Some(55), Some(54)));
    assert!(prompts_of(&rig, "a")[2].contains(agent::LIMIT_NOTE));
}

#[test]
fn every_instance_of_a_node_is_offered_a_question() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_instances = 4;
    let p = rig.store().create_agent(input).unwrap().id;
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 2,
    };
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "wide"), vec![true, true]);
    assert!(prompts_of(&rig, "wide")[0].contains("`question`"));
}

#[test]
fn parallel_questions_resume_only_the_addressed_instance_after_reopening() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_instances = 2;
    let p = rig.store().create_agent(input).unwrap().id;
    let mut wide = agent("wide", &p, &[]);
    wide.spawn = Spawn {
        policy: SpawnPolicy::Fixed,
        min_instances: 2,
        max_instances: 2,
        concurrency_cap: 1,
    };
    rig.fake
        .script("wide", vec![asks("First?"), asks("Second?"), ok(), ok()]);
    let id = rig.start(vec![wide], vec![]);
    assert_eq!(
        rig.node(&id, "wide")
            .agent_instances
            .iter()
            .filter(|a| a.question.is_some())
            .count(),
        2
    );
    let Command::Answer { target, .. } = answer_instance(&rig, &id, "wide", 1, "Second reply")
    else {
        unreachable!()
    };
    rig.send(Command::Decline {
        run: id.clone(),
        node: "wide".into(),
        target,
    });
    assert!(rig.kinds(&id).contains(&EventKind::QuestionDeclined));
    assert!(prompts_of(&rig, "wide")[2].contains("state your assumptions"));
    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    let state = rig.node(&id, "wide");
    assert_eq!(state.agent_instances[1].status, InstanceStatus::Finished);
    assert_eq!(state.agent_instances[0].question.as_deref(), Some("First?"));
    rig.send(Command::Decline {
        run: id.clone(),
        node: "wide".into(),
        target,
    });
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(answer(&rig, &id, "wide", "First reply"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "wide").len(), 4);
}

#[test]
fn documents_stored_before_questions_still_load() {
    let mut permissions = serde_json::to_value(AgentPermissions::read_only()).unwrap();
    assert!(
        permissions
            .as_object_mut()
            .unwrap()
            .remove("can_ask")
            .is_some()
    );
    let permissions: AgentPermissions = serde_json::from_value(permissions).unwrap();
    assert!(!permissions.can_ask);

    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    let mut value = serde_json::to_value(rig.run(&id)).unwrap();
    let node = value["nodes"][0].as_object_mut().unwrap();
    for field in ["question", "answer", "asked"] {
        assert!(node.remove(field).is_some(), "{field}");
    }
    let run: Run = serde_json::from_value(value).unwrap();
    let node = &run.nodes[0];
    assert_eq!((&node.question, node.asked), (&None, 0));
}

#[test]
fn prepare_with_atomically_links_or_creates_thread_and_rolls_back_on_failure() {
    let rig = Rig::new();
    let store = rig.store();
    let profile = worker(store);
    let flow = store
        .create_flow(FlowInput {
            name: "Single".into(),
            description: String::new(),
            nodes: vec![
                agent("a", &profile, &[]),
                plain("merge", NodeKind::Integration, &["a"]),
            ],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();

    // 1. Atomic failure (git_missing) creates no stray task, run, or thread.
    *rig.fake.vcs.repo.lock().unwrap() = Err("git_missing");
    let err = prepare_with(
        store,
        rig.fake.vcs(),
        &fake::ready_providers(),
        RunTaskSource::Create(TaskInput {
            title: "Must not leak".into(),
            description: "Should roll back".into(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::New {
            profile_id: profile.clone(),
            title: None,
            location: ExecutionLocation::Worktree,
        }),
    )
    .unwrap_err();
    assert_eq!(err, Error::Validation("git_missing"));
    assert!(store.tasks().unwrap().is_empty());
    assert!(store.runs().unwrap().is_empty());
    assert!(store.recent_threads(10, true).unwrap().threads.is_empty());
    *rig.fake.vcs.repo.lock().unwrap() = Ok(Repo {
        head: BASE.into(),
        dirty: false,
    });

    // 2. Atomic New thread creation + task creation + RunCard attachment.
    let (run, created_tid) = prepare_with(
        store,
        rig.fake.vcs(),
        &fake::ready_providers(),
        RunTaskSource::Create(TaskInput {
            title: "Inline task".into(),
            description: "Created atomically".into(),
            acceptance_criteria: vec![],
            priority: Priority::High,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::New {
            profile_id: profile.clone(),
            title: None,
            location: ExecutionLocation::Worktree,
        }),
    )
    .unwrap();
    let tid = created_tid.expect("new thread created");
    let thread = store.thread(&tid).unwrap();
    assert_eq!(thread.task_id.as_deref(), run.task_id());
    assert_eq!(thread.title, "Inline task");
    let (items, _) = store.thread_items_lenient(&tid).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].kind,
        ThreadItemKind::RunCard {
            run_id: run.id.clone()
        }
    );

    // Cancel the queued run so another run can be prepared.
    let mut done_run = store.run(&run.id).unwrap();
    done_run.status = RunStatus::Cancelled;
    store.save_run(&done_run).unwrap();

    // 3. Existing thread: rejects active or archived threads without creating stray tasks.
    let mut unlinked = store
        .create_thread(ThreadCreate {
            profile_id: profile.clone(),
            title: Some("Existing chat".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    unlinked.status = ThreadStatus::Running;
    store.save_thread(&unlinked).unwrap();
    let tasks_before = store.tasks().unwrap().len();
    assert_eq!(
        prepare_with(
            store,
            rig.fake.vcs(),
            &fake::ready_providers(),
            RunTaskSource::Create(TaskInput {
                title: "Blocked while active".into(),
                description: String::new(),
                acceptance_criteria: vec![],
                priority: Priority::Medium,
                labels: vec![],
            }),
            &flow.id,
            Some(RunThreadTarget::Existing {
                thread_id: unlinked.id.clone(),
            }),
        )
        .unwrap_err(),
        Error::Validation("thread_active")
    );
    assert_eq!(store.tasks().unwrap().len(), tasks_before);

    // Return thread to Idle and attach a run: links task_id and appends RunCard.
    unlinked.status = ThreadStatus::Idle;
    store.save_thread(&unlinked).unwrap();
    let (run2, attached_tid) = prepare_with(
        store,
        rig.fake.vcs(),
        &fake::ready_providers(),
        RunTaskSource::Create(TaskInput {
            title: "Linked from existing".into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        }),
        &flow.id,
        Some(RunThreadTarget::Existing {
            thread_id: unlinked.id.clone(),
        }),
    )
    .unwrap();
    assert_eq!(attached_tid.as_deref(), Some(unlinked.id.as_str()));
    let updated = store.thread(&unlinked.id).unwrap();
    assert_eq!(updated.task_id.as_deref(), run2.task_id());
    let (items, _) = store.thread_items_lenient(&unlinked.id).unwrap();
    assert_eq!(
        items.last().map(|i| &i.kind),
        Some(&ThreadItemKind::RunCard { run_id: run2.id })
    );
}
