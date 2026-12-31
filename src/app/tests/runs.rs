use super::*;

#[gpui_kit::test]
fn a_run_goes_through_an_approval_to_success(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, task, flow) = app_on("flow", &fake, cx);
    app.update(cx, |app, _| {
        app.projects[0].tab = Tab::Runs;
        *app.projects[0].screens.threads.draft() = "unsent draft".into();
        app.projects[0]
            .screens
            .runs
            .set_start_choice(task.clone(), flow.clone());
    });
    act(&app, ui::runs::Act::Start, cx);
    pump_until(&app, cx, "the run to wait at its gate", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
            && app.projects[0].attention_count == 1
    });
    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
    // The operator's start opened the run's conversation.
    app.update(cx, |app, _| {
        assert_eq!(app.projects[0].tab, Tab::Threads);
        assert!(app.projects[0].screens.threads.shown_thread_id().is_some());
        assert_eq!(app.projects[0].screens.threads.draft(), "unsent draft");
    });

    let approval_id = app.read_with(cx, |app, _| {
        let run = first_run(app).unwrap();
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        let approval = ws
            .store
            .approvals(&run.id)
            .unwrap()
            .into_iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .expect("the gate asks");
        assert!(ui::runs::can_decide(&run, &approval));
        assert_eq!(app.projects[0].attention_count, 1);
        approval.id
    });

    act(&app, ui::runs::Act::Send(Command::Approve(approval_id)), cx);
    pump_until(&app, cx, "the run to succeed", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
    });
    pump_until(&app, cx, "the app to see the end", |app| {
        !app.projects[0].live
    });
    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a", "b"]);
    app.read_with(cx, |app, _| {
        assert!(app.toasts.is_empty());
        assert_eq!(app.projects[0].attention_count, 0);
    });
}

#[gpui_kit::test]
fn a_blocked_step_counts_as_waiting_on_the_operator(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, task, flow) = app_on("blocked-step", &fake, cx);
    app.update(cx, |app, _| {
        app.projects[0].screens.runs.set_start_choice(task, flow);
    });
    act(&app, ui::runs::Act::Start, cx);
    pump_until(&app, cx, "the run to wait at its gate", |app| {
        app.projects[0].attention_count == 1
    });
    let approval_id = app.read_with(cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        ws.store
            .approvals(&first_run(app).unwrap().id)
            .unwrap()
            .into_iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .expect("the gate asks")
            .id
    });

    act(&app, ui::runs::Act::Send(Command::Reject(approval_id)), cx);
    pump_until(&app, cx, "the rejected step to wait", |app| {
        app.projects[0].attention_count == 1
            && matches!(
                app.projects[0].attention_items[..],
                [AttentionItem {
                    kind: AttentionKind::BlockedStep { .. },
                    ..
                }]
            )
    });
}

#[gpui_kit::test]
fn closing_with_a_run_asks_and_stopping_interrupts_it(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    fake.hold_agent.store(true, Ordering::SeqCst);
    let (dir, app, task, flow) = app_on("close-active", &fake, cx);
    app.update(cx, |app, _| {
        app.projects[0].screens.runs.set_start_choice(task, flow);
    });
    act(&app, ui::runs::Act::Start, cx);
    pump_until(&app, cx, "the run to be running", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::Running)
    });

    // Close is held back and asks.
    app.update(cx, |app, cx| {
        assert!(!app.request_window_close(cx));
        assert_eq!(app.quit, Quit::Asking);
        // Staying keeps everything running.
        app.answer(Answer::Stay, cx);
        assert_eq!(app.quit, Quit::Idle);
        assert!(app.projects[0].runner.is_some());
        // Asking again then stopping interrupts the run off the UI thread.
        assert!(!app.request_window_close(cx));
        assert_eq!(app.quit, Quit::Asking);
        app.answer(Answer::Stop, cx);
        assert_eq!(app.quit, Quit::Stopping);
        assert!(app.projects[0].runner.is_none());
    });
    pump_until(&app, cx, "the window to be allowed to close", |app| {
        app.quit == Quit::Leaving
    });
    let reopened = project::open(&dir.0).unwrap();
    assert_eq!(
        reopened.store.runs().unwrap()[0].status,
        RunStatus::Interrupted
    );
}

#[gpui_kit::test]
fn sidebar_summary_inbox_aggregation_and_open_run_work_across_projects(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed_a = seeded("inbox-a", flow_nodes);
    seed_runs(
        &seed_a.ws.store,
        &seed_a.app_store,
        &seed_a.task,
        &seed_a.flow,
    );
    let seed_b = seeded("inbox-b", flow_nodes);
    let root_a = project::canonical(&seed_a.dir.0).unwrap();
    let root_b = project::canonical(&seed_b.dir.0).unwrap();

    let app = cx.new(|cx| {
        let mut app = SaioApp::new_for_test(
            root_a.clone(),
            Some(seed_a.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root_a),
            cx,
        );
        app.projects.push(ProjectEntry::new(root_b.clone()));
        app.open(1, seed_b.ws);
        app
    });

    app.update(cx, |app, cx| {
        assert!(!app.projects[0].sidebar_runs.is_empty());
        assert_eq!(app.projects[0].sidebar_total_runs, 7);
        assert_eq!(app.projects[0].sidebar_open_tasks, 1);
        assert!(app.projects[1].sidebar_runs.is_empty());
        assert_eq!(app.projects[1].sidebar_open_tasks, 1);

        // Global Inbox collects runs across open projects and filters by active status.
        let all_runs = ui::inbox::collect_runs(app, ui::inbox::Filter::All);
        assert_eq!(all_runs.len(), 7);
        let active_runs = ui::inbox::collect_runs(app, ui::inbox::Filter::Active);
        assert_eq!(active_runs.len(), 3);

        // Clicking Inbox then jumping straight to a run selects both project and run.
        app.open_inbox(cx);
        assert_eq!(app.global_view, GlobalView::Inbox);

        app.open_run(root_a.clone(), "run-seed2".into(), cx);
        assert_eq!(app.global_view, GlobalView::Project);
        assert_eq!(app.selected.as_ref(), Some(&root_a));
        assert_eq!(app.projects[0].tab, Tab::Threads);
        assert_eq!(
            app.projects[0].screens.runs.shown_run_id(),
            Some("run-seed2")
        );

        // Inspector toggle and width bounds persist in Registry.
        let config = Scratch::new("inspector-config");
        let file = config.0.join("recent.json");
        app.registry = Registry::default().saving_to(file.clone());
        assert!(app.inspector_open);
        app.set_inspector_open(false);
        assert!(!app.inspector_open);
        assert!(Registry::load_from(&file).inspector_collapsed);
        app.remember_inspector_width(380.0);
        assert_eq!(Registry::load_from(&file).inspector_width, Some(380.0));
        app.remember_inspector_width(100.0);
        assert_eq!(Registry::load_from(&file).inspector_width, Some(380.0));
    });
}

#[gpui_kit::test]
fn home_composer_creates_task_and_starts_run_and_blocks_without_stray_tasks(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (dir, app, existing_task, _flow) = app_on("home-composer", &fake, cx);
    let root = dir.0.clone();

    // Empty prompt is refused without creating a task.
    app.update(cx, |app, cx| {
        let started = ui::threads::launch_from_composer(app, &root, None, cx);
        assert!(!started);
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        assert_eq!(ws.store.tasks().unwrap().len(), 1);
    });

    // Selecting an existing task starts a run into a linked thread without creating a duplicate task.
    app.update(cx, |app, cx| {
        app.projects[0]
            .screens
            .threads
            .load_task(existing_task.clone());
        let started = ui::threads::launch_from_composer(app, &root, None, cx);
        assert!(started);
        assert_eq!(app.projects[0].tab, Tab::Threads);
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        assert_eq!(ws.store.tasks().unwrap().len(), 1);
    });
    pump_until(
        &app,
        cx,
        "the run started from home to pause at gate and open in a thread",
        |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
                && app.projects[0].screens.threads.shown_thread_id().is_some()
        },
    );
    app.read_with(cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        let tid = app.projects[0]
            .screens
            .threads
            .shown_thread_id()
            .expect("linked thread selected");
        let thread = ws.store.thread(tid).unwrap();
        assert_eq!(thread.task_id.as_deref(), Some(existing_task.as_str()));
        // Chat preselects Local; a workflow's conversation does not take it.
        assert_eq!(thread.location, crate::model::ExecutionLocation::Worktree);
        let (items, _) = ws.store.thread_items_lenient(tid).unwrap();
        let run = first_run(app).unwrap();
        assert_eq!(
            items.first().map(|i| &i.kind),
            Some(&ThreadItemKind::RunCard { run_id: run.id })
        );
    });

    // While a run is active, launching again is refused before creating a stray task or thread.
    app.update(cx, |app, cx| {
        let (tasks_before, threads_before) = match &app.projects[0].mode {
            Mode::Project(ws) => (
                ws.store.tasks().unwrap().len(),
                ws.store.recent_threads(10, true).unwrap().total,
            ),
            _ => panic!(),
        };
        let started = ui::threads::launch_from_composer(app, &root, None, cx);
        assert!(!started);
        let (tasks_after, threads_after) = match &app.projects[0].mode {
            Mode::Project(ws) => (
                ws.store.tasks().unwrap().len(),
                ws.store.recent_threads(10, true).unwrap().total,
            ),
            _ => panic!(),
        };
        assert_eq!(tasks_before, tasks_after);
        assert_eq!(threads_before, threads_after);
    });
}

#[gpui_kit::test]
fn test_results_render_in_the_card_and_in_the_inspector_at_once(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("inspector-test-results", |profile| {
        let mut a = FlowNode::new("a", NodeKind::Agent);
        a.profile_id = Some(profile.into());
        let mut t = FlowNode::new("tests", NodeKind::TestPipeline);
        t.depends_on = vec!["a".into()];
        t.config.commands = vec!["cargo test".into()];
        vec![a, t]
    });
    let mut run = seed
        .prepare(&crate::run::fake::ScriptedGit::default())
        .unwrap();
    run.id = "run-tests-1".into();
    run.status = RunStatus::Failed;
    run.nodes[0].status = NodeStatus::Succeeded;
    run.nodes[1].status = NodeStatus::Failed;
    let report = crate::run::report::TestReport::new(
        vec![crate::run::report::CommandResult {
            command: "cargo test".into(),
            exit_code: Some(1),
            passed: false,
            output: "1 failed".into(),
        }],
        0,
    );
    run.nodes[1].reports = vec![serde_json::to_string(&report).unwrap()];
    seed.ws.store.save_run(&run).unwrap();

    let root = seed.dir.0.clone();
    let f = factory(&fake);
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                f,
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // The card shows the step's activity and the inspector its log: both draw the TestPipeline
    // results without colliding ElementIds.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = true;
            app.open_run(app.projects[0].root.clone(), "run-tests-1".into(), cx);
            let screens = &mut app.projects[0].screens;
            screens.runs.pick_step("tests");
            screens.threads.open_activity("run-tests-1");
            screens.threads.show_run_tab_for_test();
            screens.runs.set_inspector_tab_for_test(1);
            app.set_theme(ThemePreference::Dark, Some(window), cx);
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual_cx.debug_bounds("thread-inspector-run").is_some());
    app.read_with(visual_cx, |app, _| {
        assert_eq!(app.projects[0].screens.runs.inspector_tab_index(), 1);
        assert_eq!(app.projects[0].tab, Tab::Threads);
    });
}

#[gpui_kit::test]
fn automation_triggers_runner_and_marks_task_done_through_app_tick(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("auto-app-bridge", crate::run::fake::one_agent);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            interval_minutes: 15,
            chain_on_success: false,
            picker_mode: TaskPickerMode::Priority,
            picker_profile_id: None,
            picker_prompt: String::new(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
        })
        .unwrap();

    let root = seed.dir.0.clone();
    let task_id = seed.task.clone();
    let f = factory(&fake);
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            f,
            seed.app_db.clone(),
            cx,
        )
    });

    app.update(cx, |app, _| {
        app.projects[0]
            .automation
            .as_ref()
            .expect("automation handle attached")
            .start_loop();
    });

    pump_until(
        &app,
        cx,
        "automation run to succeed and mark task done",
        |app| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                return false;
            };
            let done = ws
                .store
                .tasks()
                .ok()
                .and_then(|list| list.into_iter().find(|t| t.id == task_id))
                .is_some_and(|t| t.status == TaskStatus::Done);
            let waiting = app.projects[0]
                .automation
                .as_ref()
                .is_some_and(|a| matches!(a.status().phase, AutomationPhase::Waiting { .. }));
            done && waiting
        },
    );

    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
    app.read_with(cx, |app, _| {
        let kind = first_run(app).unwrap().trigger.kind;
        assert_eq!(kind, RunTriggerKind::Automation);
    });
}

#[gpui_kit::test]
fn automation_resumes_and_marks_task_done_after_approval_succeeds(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("auto-app-approval-resume", flow_nodes);
    seed.ws
        .store
        .save_automation_config(&AutomationConfig {
            enabled: false,
            workflow_id: seed.flow.clone(),
            interval_minutes: 15,
            chain_on_success: false,
            picker_mode: TaskPickerMode::Priority,
            picker_profile_id: None,
            picker_prompt: String::new(),
            mark_task_done_on_success: true,
            pause_on_failure: true,
        })
        .unwrap();

    let root = seed.dir.0.clone();
    let task_id = seed.task.clone();
    let f = factory(&fake);
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            f,
            seed.app_db.clone(),
            cx,
        )
    });

    app.update(cx, |app, _| {
        app.projects[0]
            .automation
            .as_ref()
            .expect("automation handle attached")
            .start_loop();
    });

    // Run pauses at the human approval gate -> Task automation pauses with run_awaiting_approval.
    pump_until(
        &app,
        cx,
        "automation to pause when run waits for approval",
        |app| {
            first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
                && app.projects[0].automation.as_ref().is_some_and(|a| {
                    a.status().phase
                        == AutomationPhase::Paused {
                            reason: "run_awaiting_approval".into(),
                        }
                })
        },
    );

    let approval_id = app.read_with(cx, |app, _| {
        let run = first_run(app).unwrap();
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        ws.store
            .approvals(&run.id)
            .unwrap()
            .into_iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .expect("pending approval")
            .id
    });

    // Operator approves -> run finishes Succeeded -> Task automation clears the pause, marks
    // the task Done, and returns to Waiting.
    act(&app, ui::runs::Act::Send(Command::Approve(approval_id)), cx);
    pump_until(
        &app,
        cx,
        "automation to resume, mark task done, and return to waiting after approval",
        |app| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                return false;
            };
            let succeeded = first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded);
            let done = ws
                .store
                .tasks()
                .ok()
                .and_then(|list| list.into_iter().find(|t| t.id == task_id))
                .is_some_and(|t| t.status == TaskStatus::Done);
            let waiting = app.projects[0]
                .automation
                .as_ref()
                .is_some_and(|a| matches!(a.status().phase, AutomationPhase::Waiting { .. }));
            succeeded && done && waiting
        },
    );

    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a", "b"]);
}

#[gpui_kit::test]
fn refused_workflow_start_stays_visible_in_launcher_and_inbox(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (dir, app, _task, flow) = app_on("refused-start", &fake, cx);

    // Restrict allowed_paths on the agent used by the workflow.
    let agent_name = app.update(cx, |app, _| {
        let store = app.app_store.as_ref().unwrap();
        let wf = store.flow(&flow).unwrap();
        let pid = wf.nodes[0].profile_id.clone().unwrap();
        let profile = store.agent(&pid).unwrap();
        let name = profile.name.clone();
        let mut input = AgentInput::from_profile(&profile);
        input.permissions.filesystem.allowed_paths = vec!["leads/**".into()];
        store.update_agent(&pid, input).unwrap();
        app.projects[0].tab = Tab::Threads;
        app.projects[0].screens.threads.select_workflow_mode(&flow);
        *app.projects[0].screens.threads.draft() = "Run lead pipeline".into();
        name
    });

    let started = app.update(cx, |app, cx| {
        ui::threads::launch_from_composer(app, &dir.0, None, cx)
    });
    assert!(!started);

    app.update(cx, |app, _| {
        // Prompt draft stays intact.
        assert_eq!(app.projects[0].screens.threads.draft(), "Run lead pipeline");
        // Persistent launcher banner holds the exact step/agent/allowed_paths refusal.
        let refusal = app.projects[0]
            .screens
            .threads
            .problem_refusal()
            .expect("persistent launcher problem");
        assert_eq!(refusal.key, "runs.refusal.permission.allowed_paths");
        let text = refusal.text(Locale::English);
        assert!(text.contains(&agent_name), "{text}");
        // Inbox attention item is recorded and dismissible.
        let err_id = app.projects[0]
            .attention_items
            .iter()
            .find_map(|item| match &item.kind {
                AttentionKind::RunStartFailed { id, refusal }
                    if refusal.key == "runs.refusal.permission.allowed_paths" =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("Inbox RunStartFailed attention item");
        app.projects[0].dismiss_start_error(err_id);
        app.projects[0].refresh_summary(Locale::English);
        assert!(app.projects[0].attention_items.is_empty());
    });
}

#[gpui_kit::test]
fn async_runner_start_refusal_emits_start_refused_into_inbox_and_clears_on_success(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, task, flow) = app_on("async-refusal", &fake, cx);

    let (pid, agent_name) = app.update(cx, |app, _| {
        let store = app.app_store.as_ref().unwrap();
        let wf = store.flow(&flow).unwrap();
        let pid = wf.nodes[0].profile_id.clone().unwrap();
        let profile = store.agent(&pid).unwrap();
        let name = profile.name.clone();
        let mut input = AgentInput::from_profile(&profile);
        input.permissions.filesystem.allowed_paths = vec!["leads/**".into()];
        store.update_agent(&pid, input).unwrap();
        // Start directly through Runner to exercise async prepare -> Notice::StartRefused -> tick.
        app.projects[0]
            .runner
            .as_ref()
            .unwrap()
            .start(crate::run::RunTaskSource::Existing(task.clone()), &flow)
            .unwrap();
        (pid, name)
    });

    pump_until(
        &app,
        cx,
        "async StartRefused notice to reach Inbox and runs problem",
        |app| {
            app.projects[0].attention_items.iter().any(|item| {
                matches!(
                    &item.kind,
                    AttentionKind::RunStartFailed { refusal, .. }
                        if refusal.key == "runs.refusal.permission.allowed_paths"
                            && refusal.text(Locale::English).contains(&agent_name)
                )
            })
        },
    );

    // Fix allowed_paths and start again -> Inbox error clears automatically once the run starts.
    app.update(cx, |app, _| {
        let store = app.app_store.as_ref().unwrap();
        let profile = store.agent(&pid).unwrap();
        let mut input = AgentInput::from_profile(&profile);
        input.permissions.filesystem.allowed_paths = vec!["**".into()];
        store.update_agent(&pid, input).unwrap();
        app.projects[0]
            .runner
            .as_ref()
            .unwrap()
            .start(crate::run::RunTaskSource::Existing(task.clone()), &flow)
            .unwrap();
    });

    pump_until(
        &app,
        cx,
        "run to start and clear RunStartFailed from Inbox",
        |app| {
            first_run(app).is_some()
                && !app.projects[0]
                    .attention_items
                    .iter()
                    .any(|item| matches!(item.kind, AttentionKind::RunStartFailed { .. }))
        },
    );
}
