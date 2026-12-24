use super::*;

#[gpui_kit::test]
fn restores_the_saved_list_and_selection_but_an_explicit_path_opens_alone(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let config = Scratch::new("session-registry");
    let file = config.0.join("recent.json");
    let first = Scratch::new("session-first");
    let second = Scratch::new("session-second");
    let a = project::canonical(&first.0).unwrap();
    let b = project::canonical(&second.0).unwrap();
    std::fs::write(&file, r#"{"projects":[],"locale":"es"}"#).unwrap();

    let app = cx.new(|cx| {
        SaioApp::launch(
            None,
            Locale::Spanish,
            Registry::load_from(&file).saving_to(file.clone()),
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            config.app_db(),
            cx,
        )
    });
    app.update(cx, |app, _| {
        assert!(app.projects.is_empty());
        app.add_project(a.clone());
        app.add_project(b.clone());
        app.add_project(a.clone());
        assert_eq!(app.projects.len(), 2);
        app.leave();
    });
    let saved = Registry::load_from(&file);
    assert_eq!(saved.open_projects, [a.clone(), b.clone()]);
    assert_eq!(saved.selected_project.as_ref(), Some(&a));

    let restored = cx.new(|cx| {
        SaioApp::launch(
            None,
            Locale::Spanish,
            saved.clone(),
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            config.app_db(),
            cx,
        )
    });
    restored.read_with(cx, |app, _| {
        assert_eq!(app.selected, Some(a));
        assert_eq!(app.projects.len(), 2);
    });

    let explicit = cx.new(|cx| {
        SaioApp::launch(
            Some(b.clone()),
            Locale::Spanish,
            saved,
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            config.app_db(),
            cx,
        )
    });
    explicit.read_with(cx, |app, _| {
        assert_eq!(app.selected, Some(b));
        assert_eq!(app.projects.len(), 1);
    });
}

#[gpui_kit::test]
fn a_locked_entry_starts_no_runner_and_can_be_retried(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("lock-retry", flow_nodes);
    let root = project::canonical(&seed.dir.0).unwrap();
    let app = cx.new(|cx| {
        SaioApp::launch(
            Some(root.clone()),
            Locale::English,
            Registry::default(),
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            seed.app_db.clone(),
            cx,
        )
    });
    app.read_with(cx, |app, _| {
        let locked = app.entry(&root).unwrap();
        assert!(matches!(locked.mode, Mode::Unavailable(Error::Locked)));
        assert!(locked.runner.is_none());
    });
    drop(seed.ws);
    app.update(cx, |app, cx| {
        app.retry(0);
        assert!(app.entry(&root).unwrap().runner.is_some());
        assert_eq!(app.registry.projects.len(), 1);
        app.request_project_close(root.clone(), cx);
    });
    pump_until(&app, cx, "the lock to be released", |app| {
        app.projects.iter().all(|e| e.root != root)
    });
    app.read_with(cx, |app, _| {
        assert!(app.registry.open_projects.is_empty());
        assert_eq!(app.registry.projects.len(), 1);
    });
    assert!(project::open(&root).is_ok());
}

#[gpui_kit::test]
fn setup_creates_and_opens_the_project(cx: &mut TestAppContext) {
    init_test_app(cx);
    let dir = Scratch::new("setup");
    let fake = Scripted::shared();
    let root = dir.0.clone();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            None,
            Locale::PortugueseBrazil,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    app.read_with(cx, |app, _| {
        assert_eq!(app.window_title(), "SAIO");
        assert!(app.projects[0].runner.is_none());
    });
    let workspace = project::create(
        &dir.0,
        CreateRequest {
            name: "Demo".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();
    app.update(cx, |app, cx| {
        app.complete_setup(&root, workspace, cx);
        assert_eq!(app.window_title(), "Demo · SAIO");
        assert_eq!(app.registry.projects[0].name, "Demo");
        assert!(app.projects[0].runner.is_some());
    });
}

#[gpui_kit::test]
fn retry_ignores_already_open_project_and_never_drops_its_lock(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let (dir, app, _task, _flow) = app_on("retry-guard", &fake, cx);

    app.update(cx, |app, _| {
        assert!(matches!(app.projects[0].mode, Mode::Project(_)));
        assert!(app.projects[0].runner.is_some());
        // A stale retry against an open project (or out-of-bounds index) must be a no-op.
        app.retry(0);
        app.retry(99);
        assert!(matches!(app.projects[0].mode, Mode::Project(_)));
        assert!(app.projects[0].runner.is_some());
    });

    // The exclusive lock is still held by the open workspace.
    assert!(matches!(project::open(&dir.0), Err(Error::Locked)));
}

#[gpui_kit::test]
fn async_open_create_duplicate_folder_pick_and_close_while_opening(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("async-existing", flow_nodes);
    let existing_root = project::canonical(&seed.dir.0).unwrap();
    drop(seed.ws);

    let fresh = Scratch::new("async-fresh");
    let fresh_root = project::canonical(&fresh.0).unwrap();

    let app = cx.new(|cx| {
        SaioApp::empty(
            Locale::English,
            Registry::default(),
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            seed.app_db.clone(),
            cx,
        )
    });

    // 1. Folder picker delivery from Inbox switches to Project and opens a new folder into Setup.
    app.update(cx, |app, cx| {
        app.open_inbox(cx);
        assert_eq!(app.global_view, GlobalView::Inbox);
        let (tx, rx) = mpsc::channel();
        app.picking_folder = true;
        app.folder_pick = Some(rx);
        tx.send(Some(fresh.0.clone())).unwrap();
        app.tick(cx);
        assert!(!app.picking_folder);
        assert!(app.pending_activate);
        assert_eq!(app.global_view, GlobalView::Project);
        assert_eq!(app.projects.len(), 1);
        assert!(matches!(app.projects[0].mode, Mode::Opening(_)));
    });
    pump_until(&app, cx, "fresh folder to settle into Setup", |app| {
        app.projects.len() == 1 && matches!(app.projects[0].mode, Mode::Setup)
    });

    // 2. Creating from Setup runs asynchronously and opens the project with a Runner.
    app.update(cx, |app, cx| {
        app.start_create_project(
            fresh_root.clone(),
            CreateRequest {
                name: "LealFinance".into(),
                description: String::new(),
                copy: None,
                clear_denied_paths: false,
            },
            cx,
        );
        assert!(matches!(
            app.projects[0].mode,
            Mode::Opening(ref w) if w.creating
        ));
    });
    pump_until(&app, cx, "async project creation to open", |app| {
        matches!(app.projects[0].mode, Mode::Project(_)) && app.projects[0].runner.is_some()
    });
    assert!(matches!(project::open(&fresh_root), Err(Error::Locked)));

    // 3. Opening an already-initialized project via uncanonicalized path resolves cleanly,
    //    and opening a duplicate keeps the single open entry and its lock intact.
    let uncanon = existing_root.join(".");
    app.update(cx, |app, cx| {
        app.start_open_project(uncanon.clone(), cx);
        assert_eq!(app.projects.len(), 2);
        assert!(matches!(app.projects[1].mode, Mode::Opening(_)));
    });
    pump_until(&app, cx, "existing project to open asynchronously", |app| {
        app.projects.len() == 2 && matches!(app.projects[1].mode, Mode::Project(_))
    });
    app.update(cx, |app, cx| {
        app.start_open_project(uncanon, cx);
    });
    pump_until(&app, cx, "duplicate async open to collapse", |app| {
        app.projects.len() == 2
            && app.selected.as_ref() == Some(&existing_root)
            && matches!(app.projects[1].mode, Mode::Project(_))
    });
    assert!(matches!(project::open(&existing_root), Err(Error::Locked)));

    // 4. Closing an entry while it is still Mode::Opening waits for cleanup and releases lock.
    let closing_dir = seeded("async-close-mid-open", flow_nodes);
    let closing_root = project::canonical(&closing_dir.dir.0).unwrap();
    drop(closing_dir.ws);

    app.update(cx, |app, cx| {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut entry = ProjectEntry::new(closing_root.clone());
        entry.mode = Mode::Opening(OpeningWorker {
            rx,
            creating: false,
            retrying: false,
            cancelled: cancelled.clone(),
        });
        app.projects.push(entry);
        app.close_project(closing_root.clone());
        assert!(cancelled.load(Ordering::SeqCst));
        assert!(matches!(
            app.projects.last().unwrap().mode,
            Mode::Closing(_)
        ));
        // Deliver an already-opened workspace after close was requested; Closing must drop it.
        let ws = project::open(&closing_root).unwrap();
        let b = (app.backend)(&closing_root);
        let db = project::db_path(&closing_root);
        let runner = Runner::spawn(&db, &app.app_db, b.clone());
        let threads = ThreadSupervisor::spawn(&db, &app.app_db, &closing_root, b.clone());
        let automation = AutomationHandle::start(
            db,
            app.app_db.clone(),
            closing_root.clone(),
            b,
            Arc::new(|| {}),
        );
        tx.send(OpenOutcome::Opened(Box::new(OpenedWorkspace {
            root: closing_root.clone(),
            workspace: Box::new(ws),
            automation,
            runner,
            threads,
        })))
        .unwrap();
        app.schedule_poll_if_needed(cx);
    });
    pump_until(
        &app,
        cx,
        "closing-while-opening worker to release lock",
        |app| app.projects.iter().all(|e| e.root != closing_root),
    );
    // Lock was cleanly released by the background closer, so reopening succeeds.
    assert!(project::open(&closing_root).is_ok());
}

#[gpui_kit::test]
fn lifecycle_guards_cover_quit_closing_duplicate_active_run_and_stale_flow(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let fake = Scripted::shared();

    // 1. Folder pick delivered during Quit::Stopping is ignored and does not block exit.
    let fresh = Scratch::new("quit-pick-guard");
    let app = cx.new(|cx| {
        SaioApp::empty(
            Locale::English,
            Registry::default(),
            factory(&fake),
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            fresh.app_db(),
            cx,
        )
    });
    app.update(cx, |app, cx| {
        let (tx, rx) = mpsc::channel();
        app.picking_folder = true;
        app.folder_pick = Some(rx);
        app.quit = Quit::Stopping;
        tx.send(Some(fresh.0.clone())).unwrap();
        app.tick(cx);
        assert!(!app.picking_folder);
        assert!(app.projects.is_empty());
        assert_eq!(app.quit, Quit::Leaving);
    });

    // 2. Reopening a root that is still Mode::Closing shows a toast and does not add a duplicate.
    let closing_seed = seeded("reopen-while-closing", flow_nodes);
    let closing_root = project::canonical(&closing_seed.dir.0).unwrap();
    let app2 = cx.new(|cx| {
        SaioApp::new_for_test(
            closing_root.clone(),
            Some(closing_seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&closing_root),
            cx,
        )
    });
    app2.update(cx, |app, cx| {
        let (tx, rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let _ = rx.recv();
        });
        app.projects[0].runner = None;
        app.projects[0].mode = Mode::Closing(handle);
        let before_toasts = app.toasts.len();
        app.start_open_project(closing_root.clone(), cx);
        assert_eq!(app.projects.len(), 1);
        assert!(matches!(app.projects[0].mode, Mode::Closing(_)));
        assert_eq!(app.toasts.len(), before_toasts + 1);
        // Release and join the closing worker so the test exits cleanly.
        let _ = tx.send(());
        if let Mode::Closing(h) = std::mem::replace(&mut app.projects[0].mode, Mode::Setup) {
            let _ = h.join();
        }
        app.projects.clear();
    });

    // 3. Concurrent open landing when an Unavailable entry exists at the same root replaces
    //    the Unavailable entry with the live Workspace + Runner, and Duplicate restores selection.
    let seed_a = seeded("dup-replace-a", flow_nodes);
    let seed_b = seeded("dup-replace-b", flow_nodes);
    let root_a = project::canonical(&seed_a.dir.0).unwrap();
    let root_b = project::canonical(&seed_b.dir.0).unwrap();
    drop(seed_b.ws);

    let app3 = cx.new(|cx| {
        let mut app = SaioApp::new_for_test(
            root_a.clone(),
            Some(seed_a.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root_a),
            cx,
        );
        // Existing Unavailable entry for root_b alongside an Opening entry for root_b.
        let mut unavail = ProjectEntry::new(root_b.clone());
        unavail.mode = Mode::Unavailable(Error::Locked);
        app.projects.push(unavail);

        let (tx, rx) = mpsc::channel();
        let mut opening = ProjectEntry::new(root_b.clone());
        opening.mode = Mode::Opening(OpeningWorker {
            rx,
            creating: false,
            retrying: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        });
        app.projects.push(opening);
        let ws_b = project::open(&root_b).unwrap();
        let b = (app.backend)(&root_b);
        let db_b = project::db_path(&root_b);
        let runner_b = Runner::spawn(&db_b, &app.app_db, b.clone());
        let threads_b = ThreadSupervisor::spawn(&db_b, &app.app_db, &root_b, b.clone());
        let automation_b =
            AutomationHandle::start(db_b, app.app_db.clone(), root_b.clone(), b, Arc::new(|| {}));
        tx.send(OpenOutcome::Opened(Box::new(OpenedWorkspace {
            root: root_b.clone(),
            automation: automation_b,
            runner: runner_b,
            threads: threads_b,
            workspace: Box::new(ws_b),
        })))
        .unwrap();

        // Also deliver a Duplicate outcome for a selected ghost root whose target was closed.
        let (dup_tx, dup_rx) = mpsc::channel();
        let ghost_root = PathBuf::from("/nonexistent-ghost-dup");
        let mut ghost = ProjectEntry::new(ghost_root.clone());
        ghost.mode = Mode::Opening(OpeningWorker {
            rx: dup_rx,
            creating: false,
            retrying: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        });
        app.projects.push(ghost);
        app.selected = Some(ghost_root.clone());
        dup_tx.send(OpenOutcome::Duplicate(ghost_root)).unwrap();
        app
    });
    app3.update(cx, |app, cx| {
        app.tick(cx);
        assert_eq!(app.projects.len(), 2);
        assert!(matches!(app.entry(&root_b).unwrap().mode, Mode::Project(_)));
        assert!(app.entry(&root_b).unwrap().runner.is_some());
        assert!(app.selected.is_some());
        assert!(app.current().is_some());
    });
    assert!(matches!(project::open(&root_b), Err(Error::Locked)));

    // 4. open_active_run selects the active run even when Runs previously viewed an older run.
    let seed_runs_dir = seeded("active-run-jump", flow_nodes);
    seed_runs(
        &seed_runs_dir.ws.store,
        &seed_runs_dir.app_store,
        &seed_runs_dir.task,
        &seed_runs_dir.flow,
    );
    let root_r = project::canonical(&seed_runs_dir.dir.0).unwrap();
    let app4 = cx.new(|cx| {
        SaioApp::new_for_test(
            root_r.clone(),
            Some(seed_runs_dir.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root_r),
            cx,
        )
    });
    app4.update(cx, |app, cx| {
        app.open_run(root_r.clone(), "run-seed4".into(), cx);
        assert_eq!(
            app.projects[0].screens.runs.shown_run_id(),
            Some("run-seed4")
        );
        app.projects[0].tab = Tab::Threads;
        app.open_active_run(root_r.clone(), cx);
        assert_eq!(app.projects[0].tab, Tab::Threads);
        assert_ne!(
            app.projects[0].screens.runs.shown_run_id(),
            Some("run-seed4")
        );
    });

    // 5. Workflow composer refuses a stale cached workflow (deleted from store after caching)
    //    before creating an orphan task.
    let (stale_dir, app5, _task, stale_flow) = app_on("home-stale-flow", &fake, cx);
    let stale_root = stale_dir.0.clone();
    app5.update(cx, |app, cx| {
        // Prime Threads' cached_flows with the existing workflow, then delete it from the store.
        assert!(!ui::threads::launch_from_composer(
            app,
            &stale_root,
            None,
            cx
        ));
        if let Some(app_store) = &app.app_store {
            app_store.remove(crate::store::FLOW, &stale_flow).unwrap();
        }
        app.projects[0]
            .screens
            .threads
            .set_prompt_for_test("Brand new task that must not leak");
        let before = match &app.projects[0].mode {
            Mode::Project(ws) => ws.store.tasks().unwrap().len(),
            _ => panic!(),
        };
        let started = ui::threads::launch_from_composer(app, &stale_root, None, cx);
        assert!(!started);
        let after = match &app.projects[0].mode {
            Mode::Project(ws) => ws.store.tasks().unwrap().len(),
            _ => panic!(),
        };
        assert_eq!(before, after);
    });
}
