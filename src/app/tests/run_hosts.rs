//! Every run happens in a conversation, and only the operator's own starts move to it.

use super::*;
use crate::run::thread::ThreadCommand;
use crate::run::triggers::FiredTrigger;
use crate::run::{RunTaskSource, StartRequest};

/// The run hosted by each conversation, one entry per `RunCard`.
fn hosted(store: &Store) -> Vec<String> {
    let mut runs = Vec::new();
    for thread in store.recent_threads(usize::MAX, true).unwrap().threads {
        for item in store.thread_items_lenient(&thread.id).unwrap().0 {
            if let ThreadItemKind::RunCard { run_id } = item.kind {
                runs.push(run_id);
            }
        }
    }
    runs.sort();
    runs
}

fn store(app: &SaioApp) -> &Store {
    let Mode::Project(ws) = &app.projects[0].mode else {
        panic!()
    };
    &ws.store
}

#[gpui_kit::test]
fn background_starts_get_one_conversation_each_and_leave_the_operator_where_they_are(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, task, flow) = app_on("background-host", &fake, cx);
    app.update(cx, |app, _| {
        app.projects[0].tab = Tab::Tasks;
        // A start of the operator's own is pending: background runs must not take its place.
        app.projects[0].screens.threads.follow_next_thread_run();
        app.projects[0].screens.runs.follow_next();
        let runner = app.projects[0].runner.as_ref().unwrap();
        runner
            .start(RunTaskSource::Claim(task.clone()), &flow)
            .unwrap();
    });
    let waiting = |count: usize| {
        move |app: &SaioApp| {
            let runs = store(app).runs().unwrap();
            runs.len() == count && runs.iter().any(|r| r.status == RunStatus::AwaitingApproval)
        }
    };
    pump_until(&app, cx, "the claimed run to wait", waiting(1));

    app.update(cx, |app, _| {
        app.projects[0]
            .runner
            .as_ref()
            .unwrap()
            .start_trigger(schedule(&flow))
            .unwrap();
    });
    pump_until(&app, cx, "the trigger to be queued", |app| {
        store(app).run_queue().unwrap().len() == 1
    });
    let first = app.read_with(cx, |app, _| {
        let id = first_run(app).unwrap().id;
        // A queued request has no conversation until it starts.
        assert_eq!(hosted(store(app)), std::slice::from_ref(&id));
        id
    });
    act(&app, ui::runs::Act::Send(Command::Cancel(first)), cx);
    pump_until(&app, cx, "the queued run to wait", waiting(2));

    app.read_with(cx, |app, _| {
        let mut runs: Vec<String> = store(app)
            .runs()
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        runs.sort();
        assert_eq!(hosted(store(app)), runs);
        assert_eq!(store(app).recent_threads(10, true).unwrap().total, 2);
        assert_eq!(app.projects[0].tab, Tab::Tasks);
        assert_eq!(app.projects[0].screens.threads.shown_thread_id(), None);
        assert!(app.projects[0].screens.runs.following());
    });
}

fn schedule(flow: &str) -> FiredTrigger {
    FiredTrigger {
        trigger_id: "t".into(),
        flow_id: flow.into(),
        inputs: Default::default(),
        meta: RunTriggerMeta {
            kind: RunTriggerKind::Schedule,
            ..Default::default()
        },
    }
}

/// Reads the focused run as a frame of its conversation would.
fn read_runs(app: &Entity<SaioApp>, cx: &mut TestAppContext) {
    app.update(cx, |app, _| {
        let app_store = app.app_store.as_ref();
        let ProjectEntry {
            root,
            runner,
            mode: Mode::Project(ws),
            screens,
            ..
        } = &mut app.projects[0]
        else {
            panic!()
        };
        screens.runs.refresh(&mut Ctx {
            ws,
            app_store,
            locale: app.locale,
            toasts: &mut app.toasts,
            root,
            runner: runner.as_ref(),
        });
    });
}

#[gpui_kit::test]
fn a_trigger_that_starts_at_once_keeps_the_run_on_screen(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("background-shown", crate::run::fake::one_agent);
    let mut old = seed
        .prepare(&crate::run::fake::ScriptedGit::default())
        .unwrap();
    old.status = RunStatus::Succeeded;
    seed.ws.store.save_run(&old).unwrap();
    let root = seed.dir.0.clone();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            seed.app_db.clone(),
            cx,
        )
    });
    app.update(cx, |app, _| app.projects[0].screens.runs.focus(&old.id));
    read_runs(&app, cx);
    app.update(cx, |app, _| {
        assert_eq!(app.projects[0].screens.runs.shown_run_id(), Some(&*old.id));
        app.projects[0].tab = Tab::Tasks;
        let runner = app.projects[0].runner.as_ref().unwrap();
        runner.start_trigger(schedule(&seed.flow)).unwrap();
    });
    pump_until(&app, cx, "the triggered run to succeed", |app| {
        let runs = store(app).runs().unwrap();
        runs.len() == 2 && runs.iter().all(|r| r.status == RunStatus::Succeeded)
    });
    read_runs(&app, cx);
    app.read_with(cx, |app, _| {
        assert_eq!(hosted(store(app)).len(), 2);
        assert_eq!(app.projects[0].screens.runs.shown_run_id(), Some(&*old.id));
        assert_eq!(app.projects[0].screens.threads.shown_thread_id(), None);
        assert_eq!(app.projects[0].tab, Tab::Tasks);
    });
}

#[gpui_kit::test]
fn a_queued_start_dialog_request_does_not_take_the_screen_later(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, task, flow) = app_on("queued-dialog", &fake, cx);
    app.update(cx, |app, _| {
        let runner = app.projects[0].runner.as_ref().unwrap();
        runner.start_trigger(schedule(&flow)).unwrap();
    });
    pump_until(&app, cx, "the slot to be taken", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
    });
    app.update(cx, |app, _| {
        app.projects[0].tab = Tab::Runs;
        app.projects[0]
            .screens
            .runs
            .set_start_choice(task.clone(), flow.clone());
    });
    let first = app.read_with(cx, |app, _| first_run(app).unwrap().id);
    act(&app, ui::runs::Act::Start, cx);
    pump_until(&app, cx, "the request to be queued", |app| {
        store(app).run_queue().unwrap().len() == 1 && !app.projects[0].screens.runs.following()
    });
    act(&app, ui::runs::Act::Send(Command::Cancel(first)), cx);
    pump_until(&app, cx, "the queued run to wait", |app| {
        let runs = store(app).runs().unwrap();
        runs.len() == 2 && runs.iter().any(|r| r.status == RunStatus::AwaitingApproval)
    });
    app.read_with(cx, |app, _| {
        assert_eq!(app.projects[0].tab, Tab::Runs);
        assert_eq!(app.projects[0].screens.threads.shown_thread_id(), None);
    });
}

#[gpui_kit::test]
fn a_run_starts_without_a_conversation_when_no_agent_is_enabled(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("no-agent-host", |_| {
        let mut tests = FlowNode::new("tests", NodeKind::TestPipeline);
        tests.config.commands = vec!["cargo test".into()];
        vec![tests]
    });
    for agent in seed.app_store.agents().unwrap() {
        seed.app_store.set_agent_enabled(&agent.id, false).unwrap();
    }
    let root = seed.dir.0.clone();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            seed.app_db.clone(),
            cx,
        )
    });
    app.update(cx, |app, _| {
        app.projects[0]
            .screens
            .runs
            .set_start_choice(seed.task.clone(), seed.flow.clone());
        app.projects[0].tab = Tab::Runs;
    });
    act(&app, ui::runs::Act::Start, cx);
    pump_until(&app, cx, "the run to succeed", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
    });
    app.update(cx, |app, cx| {
        let id = first_run(app).unwrap().id;
        assert_eq!(app.projects[0].tab, Tab::Runs);
        app.open_run(app.projects[0].root.clone(), id.clone(), cx);
        assert_eq!(app.projects[0].tab, Tab::Runs);
        assert_eq!(app.projects[0].screens.runs.shown_run_id(), Some(&*id));
        assert!(!app.toasts.is_empty());
        assert_eq!(store(app).recent_threads(10, true).unwrap().total, 0);
    });
}

#[gpui_kit::test]
fn opening_a_run_without_a_conversation_makes_one_and_reuses_it(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("legacy-host", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    let root = project::canonical(&seed.dir.0).unwrap();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    app.update(cx, |app, cx| {
        assert!(!hosted(store(app)).iter().any(|id| id == "run-seed2"));
        let open = |app: &mut SaioApp, cx: &mut Context<SaioApp>| {
            app.projects[0].tab = Tab::Tasks;
            app.open_run(root.clone(), "run-seed2".into(), cx);
            assert_eq!(app.projects[0].tab, Tab::Threads);
            let shown = app.projects[0].screens.threads.shown_thread_id();
            let shown = shown.unwrap().to_owned();
            let hosts = hosted(store(app));
            assert_eq!(hosts.iter().filter(|id| *id == "run-seed2").count(), 1);
            shown
        };
        let host = open(app, cx);
        assert_eq!(open(app, cx), host);
        // An archived host is still the host.
        store(app).archive_thread(&host).unwrap();
        assert_eq!(open(app, cx), host);
        store(app).delete_thread(&host).unwrap();
        // The card of a deleted conversation hosts nothing.
        assert!(!store(app).hosted_run_ids().unwrap().contains("run-seed2"));
        let again = open(app, cx);
        assert_ne!(again, host);
        assert!(store(app).hosted_run_ids().unwrap().contains("run-seed2"));
        // Nor does a card whose conversation cannot be read.
        store(app)
            .put(crate::store::THREAD, &again, &serde_json::json!({"id": 1}))
            .unwrap();
        assert!(!store(app).hosted_run_ids().unwrap().contains("run-seed2"));
    });
}

#[gpui_kit::test]
fn without_git_the_conversation_of_a_run_works_in_the_project_folder(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    *fake.git.repo.lock().unwrap() = Err("not_a_git_repo");
    let seed = seeded("no-git-host", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    for id in ["run-seed1", "run-seed2"] {
        let mut run = seed.ws.store.run(id).unwrap();
        run.workspace_mode = WorkspaceMode::DirectorySnapshot;
        seed.ws.store.save_run(&run).unwrap();
    }
    let root = project::canonical(&seed.dir.0).unwrap();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    // Two idle ones at once: only a turn in progress owns the project folder.
    let ids = app.update(cx, |app, cx| {
        ["run-seed1", "run-seed2"].map(|run| {
            app.open_run(root.clone(), run.into(), cx);
            let id = app.projects[0].screens.threads.shown_thread_id().unwrap();
            let thread = store(app).thread(id).unwrap();
            assert_eq!(thread.location, ExecutionLocation::Local);
            thread.id
        })
    });
    app.update(cx, |app, _| {
        app.projects[0]
            .threads
            .as_ref()
            .unwrap()
            .send(ThreadCommand::SendMessage {
                thread_id: ids[1].clone(),
                text: "Why did it stop?".into(),
                attachments: Vec::new(),
            });
    });
    pump_until(&app, cx, "the reply to be answered", |app| {
        let thread = store(app).thread(&ids[1]).unwrap();
        thread.active_turn == 1 && thread.status == ThreadStatus::Idle
    });
}

#[gpui_kit::test]
fn only_a_refusal_of_the_operators_start_stops_it_being_awaited(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, _task, flow) = app_on("refused-follow", &fake, cx);
    app.update(cx, |app, _| app.projects[0].screens.runs.follow_next());
    let start = |app: &mut SaioApp, trigger: bool| {
        let runner = app.projects[0].runner.as_ref().unwrap();
        if trigger {
            runner.start_trigger(schedule("gone")).unwrap();
        } else {
            let task = RunTaskSource::Claim("gone".into());
            runner.start_request(manual("gone", task)).unwrap();
        }
    };
    let said = |app: &SaioApp| {
        app.projects[0]
            .screens
            .runs
            .problem_text(Locale::English)
            .is_some()
    };
    app.update(cx, |app, _| start(app, true));
    pump_until(&app, cx, "the trigger to be refused", said);
    // The task automation's claim is nobody's pending start either. A refused claim is not
    // shown on the screen, so its toast is waited for.
    app.update(cx, |app, _| {
        assert!(app.projects[0].screens.runs.following());
        app.projects[0].screens.runs.dismiss_problem();
        app.toasts = Default::default();
        let runner = app.projects[0].runner.as_ref().unwrap();
        runner
            .start(RunTaskSource::Claim("gone".into()), "gone")
            .unwrap();
    });
    pump_until(&app, cx, "the claim to be refused", |app| {
        !app.toasts.is_empty()
    });
    app.update(cx, |app, _| {
        assert!(app.projects[0].screens.runs.following());
        app.projects[0].screens.runs.dismiss_problem();
        start(app, false);
    });
    pump_until(&app, cx, "the start to be refused", said);
    app.update(cx, |app, _| {
        assert!(!app.projects[0].screens.runs.following());
    });
    let _ = flow;
}

fn manual(flow: &str, task: RunTaskSource) -> StartRequest {
    StartRequest {
        flow_id: flow.to_owned(),
        flow_version: None,
        task,
        thread_target: None,
        queue_if_full: true,
        from_queue_id: None,
    }
}

#[gpui_kit::test]
fn a_trigger_that_fires_records_when(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (_dir, app, _task, flow) = app_on("last-fired", &fake, cx);
    app.update(cx, |app, cx| {
        let trigger = ProjectTrigger {
            name: "Often".into(),
            flow_id: flow.clone(),
            enabled: true,
            ..ProjectTrigger::default()
        };
        assert!(
            store(app)
                .save_trigger(&trigger)
                .unwrap()
                .last_fired_at
                .is_none()
        );
        app.tick(cx);
        assert!(store(app).triggers().unwrap()[0].last_fired_at.is_some());
    });
}
