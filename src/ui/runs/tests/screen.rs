//! The focused run, the start form and the conflict cards.

use super::*;

#[test]
fn without_a_runner_it_reports_instead_of_acting() {
    let s = seed("runs-no-runner");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    {
        let mut cx = ctx_of(&s, &mut toasts);
        step(&mut state, &mut cx);
        pick_first(&mut state, &cx);
        apply(
            &mut state,
            &mut cx,
            Act::Send(Command::Cancel("run-seed1".into())),
        );
        apply(&mut state, &mut cx, Act::Start);
        assert!(state.has_problem("invalid_state"));
        state.dismiss_problem();
        assert_eq!(state.problem, None);
    }
    assert!(!toasts.is_empty());
}

#[test]
fn the_log_of_a_step_is_read_from_the_run_folder() {
    let s = seed("runs-log");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a-0-0.jsonl"), "{\"n\":1}\n{\"n\":2}\n{\"n\":").unwrap();
    std::fs::write(dir.join("a-1-0.jsonl"), "second\n").unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        node: Some("a".into()),
        ..State::default()
    };
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_eq!(data.node.as_deref(), Some("a"));
    assert_eq!(data.log.files.len(), 2);
    assert_eq!(data.log.tail.as_ref().unwrap().lines, ["second"]);
    state.log_file = Some(LogFile {
        round: 0,
        instance: 0,
    });
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_eq!(data.log.tail.unwrap().lines, ["{\"n\":1}", "{\"n\":2}"]);

    state.node = Some("join".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert!(data.log.files.is_empty() && data.log.tail.is_none());
    state.node = Some("elsewhere".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_ne!(data.node.as_deref(), Some("elsewhere"));
}

#[test]
fn the_start_form_picks_the_first_task_and_workflow() {
    let s = seeded("runs-form", one_agent);
    let options = start_dialog::load_options(&s.ws.store, Some(&s.app_store)).unwrap();
    assert_eq!(options.flows.len(), 1);
    let mut state = State::default();
    start_dialog::keep_picks(&mut state, &options);
    assert_eq!(state.task.as_deref(), Some(s.task.as_str()));
    assert_eq!(state.flow.as_deref(), Some(s.flow.as_str()));
    assert_eq!(pick(&Some("b".into()), &[("a".into(), "A".into())]), 0);
}

#[gpui_kit::test]
fn an_open_conflict_is_explained_and_dropping_its_folder_is_asked_first(cx: &mut TestAppContext) {
    use crate::model::{ConflictFile, ConflictState, MergeConflict};
    init_gpui(cx);
    let s = seed("runs-conflict");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    run.status = RunStatus::AwaitingApproval;
    let node = run.nodes[0].node_id.clone();
    run.nodes[0].status = NodeStatus::Blocked;
    run.nodes[0].failure = Some("merge_conflict".into());
    run.nodes[0].conflict = Some(MergeConflict {
        tree: "0".repeat(40),
        branch: "saio/other".into(),
        remaining: Vec::new(),
        files: vec![ConflictFile {
            path: "src/a very long folder name/shared\u{202e}.txt".into(),
            markers: false,
            initial: None,
        }],
        state: ConflictState::Open,
        ours: String::new(),
        theirs: String::new(),
        expected: String::new(),
        checkpoint: String::new(),
        profile: None,
        by_agent: true,
    });
    s.ws.store.save_run(&run).unwrap();
    let mut ask = s.ws.store.approvals(&run.id).unwrap().remove(0);
    ask.id = "ap-review".into();
    ask.action = ApprovalAction::ReviewConflict;
    ask.node_id = Some(node.clone());
    ask.status = ApprovalStatus::Pending;
    ask.expires_at = None;
    s.ws.store.save_approval(&ask).unwrap();
    let step = run.flow.nodes.iter_mut().find(|n| n.id == node).unwrap();
    step.kind = crate::model::NodeKind::SourceControl;
    step.config.sc_action = crate::model::SourceControlAction::PublishPr;
    run.nodes[0].publishing.reworded = true;
    run.nodes[0].publishing.text = Some(crate::model::PublishText {
        commit_message: "feat: publish run branch".into(),
        title: "Publish run branch".into(),
        body: "PR body text.".into(),
    });
    s.ws.store.save_run(&run).unwrap();
    ask.id = "ap-push".into();
    ask.action = ApprovalAction::Push;
    s.ws.store.save_approval(&ask).unwrap();
    ask.id = "ap-pr".into();
    ask.action = ApprovalAction::OpenPullRequest;
    s.ws.store.save_approval(&ask).unwrap();
    ask.id = "ap-merge".into();
    ask.action = ApprovalAction::MergePullRequest;
    s.ws.store.save_approval(&ask).unwrap();

    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    // The conversation's card shows what the agent changed and is approved there.
    {
        let store = Store::open(&crate::project::db_path(&root)).unwrap();
        let thread = store
            .create_thread(crate::model::ThreadCreate {
                profile_id: store
                    .create_agent(crate::store::tests::agent_input("Talker", "worker"))
                    .unwrap()
                    .id,
                title: Some("T".into()),
                model_override: None,
                location: crate::model::ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
                permission_mode: None,
                ..Default::default()
            })
            .unwrap();
        let item = crate::model::ThreadItem {
            id: "ti-card".into(),
            thread_id: thread.id.clone(),
            turn: 0,
            seq: store.next_thread_seq(&thread.id).unwrap(),
            created_at: store.now().unwrap(),
            kind: crate::model::ThreadItemKind::RunCard {
                run_id: "run-seed2".into(),
            },
        };
        store.save_thread_item(&item).unwrap();
    }
    // Tall enough for the whole card to be drawn.
    visual_cx.simulate_resize(gpui_kit::size(gpui_kit::px(1400.0), gpui_kit::px(3000.0)));
    for locale in Locale::ALL {
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.locale = locale;
                app.inspector_open = false;
                app.open_run(app.projects[0].root.clone(), "run-seed2".into(), cx);
                cx.notify();
            });
            window.refresh();
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        for part in [
            format!("runs-conflict-{node}"),
            format!("runs-conflict-folder-{node}"),
            format!("runs-conflict-continue-{node}"),
            format!("runs-conflict-retry-{node}"),
            "runs-conflict-changes-ap-review".to_owned(),
            "runs-publication-ap-push".to_owned(),
            "runs-publication-ap-pr".to_owned(),
            "runs-approval-step-ap-pr".to_owned(),
            "approve-ap-review".to_owned(),
            "approve-ap-push".to_owned(),
            "approve-ap-pr".to_owned(),
            "approve-ap-merge".to_owned(),
        ] {
            let id: &'static str = Box::leak(part.into_boxed_str());
            assert!(visual_cx.debug_bounds(id).is_some(), "{id} {locale:?}");
        }
        // `seed_runs` records `PullRequestOpened` on `run-seed2`, so Push omits the step badge and
        // next-step PR hint.
        assert!(
            visual_cx
                .debug_bounds("runs-approval-step-ap-push")
                .is_none()
        );
        assert!(
            visual_cx
                .debug_bounds("runs-approval-next-ap-push")
                .is_none()
        );
    }

    // Retry only asks: the folder and its edits stay until the operator confirms.
    let id: &'static str = Box::leak(format!("runs-conflict-retry-{node}").into_boxed_str());
    let button = visual_cx.debug_bounds(id).unwrap();
    visual_cx.simulate_click(button.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        let asked = &app.projects[0].screens.runs.conflicts.confirm;
        assert_eq!(asked, &Some(("run-seed2".into(), node.clone(), false)));
    });
    app.update(visual_cx, |app, _| {
        assert!(app.projects[0].screens.runs.dismiss_conflict_confirm());
        assert!(app.projects[0].screens.runs.conflicts.confirm.is_none());
    });

    // Accepting closes the question.
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = visual_cx.debug_bounds(id).unwrap();
    visual_cx.simulate_click(button.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    let accept = visual_cx
        .debug_bounds("runs-conflict-drop-confirm")
        .unwrap();
    visual_cx.simulate_click(accept.center(), gpui_kit::Modifiers::none());
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        assert!(app.projects[0].screens.runs.conflicts.confirm.is_none());
    });
}
