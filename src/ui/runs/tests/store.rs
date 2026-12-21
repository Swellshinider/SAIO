//! The store the screen reads, stale lists and flags, damaged records and many runs.

use super::*;

// ---- The store the screen reads ---------------------------------------------------

use crate::store::{FLOW, RUN, RUN_EVENT};

#[test]
fn the_active_run_is_found_by_its_status_and_never_hidden_by_other_documents() {
    let s = seed("runs-active");
    let store = &s.ws.store;
    assert_eq!(store.active_run().unwrap().unwrap().id, "run-seed0");

    store.put_raw(RUN, "broken", "{ not json");
    store
        .put(
            RUN,
            "newer",
            &serde_json::json!({"id": "newer", "status": "paused"}),
        )
        .unwrap();
    assert_eq!(store.active_run().unwrap().unwrap().id, "run-seed0");
    for id in ["run-seed0", "run-seed1", "run-seed2"] {
        let mut run = store.run(id).unwrap();
        run.status = RunStatus::Succeeded;
        store.save_run(&run).unwrap();
    }
    assert!(store.active_run().unwrap().is_none());

    store
        .put(RUN, "alien", &serde_json::json!({"status": "running"}))
        .unwrap();
    assert!(store.active_run().is_err());
}

#[test]
fn recent_runs_are_newest_first_bounded_and_count_what_cannot_be_read() {
    let s = seed("runs-recent");
    let store = &s.ws.store;
    store.put_raw(RUN, "broken", "{ not json");
    let all = store.recent_runs(100).unwrap();
    assert_eq!((all.runs.len(), all.total, all.skipped), (7, 8, 1));
    assert_eq!(all.runs[0].id, "run-seed6");

    let some = store.recent_runs(3).unwrap();
    assert_eq!((some.runs.len(), some.total, some.skipped), (2, 8, 1));
    assert_eq!(some.runs[1].id, "run-seed5");
    let none = store.recent_runs(0).unwrap();
    assert_eq!((none.runs.len(), none.total), (0, 8));
}

#[test]
fn events_and_approvals_are_found_by_run_and_a_damaged_one_is_counted() {
    let s = seed("runs-events");
    let store = &s.ws.store;
    assert_eq!(store.events("run-seed1").unwrap().len(), EVENT_KINDS.len());
    assert!(store.events("run-nope").unwrap().is_empty());
    assert_eq!(
        store.approvals("run-seed2").unwrap().len(),
        APPROVAL_ACTIONS.len()
    );
    assert!(store.approvals("run-seed1").unwrap().is_empty());

    store
        .put(
            RUN_EVENT,
            "ev-alien",
            &serde_json::json!({"id": "ev-alien", "run_id": "run-seed1", "kind": "from_the_future"}),
        )
        .unwrap();
    assert!(store.events("run-seed1").is_err());
    let (events, skipped) = store.events_lenient("run-seed1").unwrap();
    assert_eq!((events.len(), skipped), (EVENT_KINDS.len(), 1));
    assert_eq!(store.events("run-seed2").unwrap().len(), EVENT_KINDS.len());
}

#[test]
fn a_project_with_an_unreadable_run_still_interrupts_the_others_when_it_opens() {
    let s = seed("runs-interrupt");
    let store = &s.ws.store;
    store.put_raw(RUN, "broken", "{ not json");
    let changed = store.interrupt_runs().unwrap();
    assert_eq!(changed.len(), 3, "the queued, running and waiting runs");
    assert!(store.active_run().unwrap().is_none());
}

// ---- Stale lists -------------------------------------------------------------------

#[test]
fn the_start_form_is_read_again_when_the_screen_is_entered() {
    let s = seeded("runs-entered", one_agent);
    let store = &s.ws.store;
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);

    let app_store = &s.app_store;
    let flow = app_store.flow(&s.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["a".into()];
    input.nodes.push(fan);
    app_store.save_flow(&s.flow, input).unwrap();
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);
    state.entered();
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!((data.flows.len(), data.hidden_flows), (0, 1));

    let mut input = FlowInput::from_definition(&app_store.flow(&s.flow).unwrap());
    input.nodes.pop();
    app_store.save_flow(&s.flow, input).unwrap();
    let extra = store
        .create_task(crate::store::tests::task_input("Second"))
        .unwrap();
    state.entered();
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!((data.flows.len(), data.hidden_flows), (1, 0));
    assert!(data.tasks.iter().any(|t| t.id == extra.id));
}

#[test]
fn a_start_is_checked_again_at_the_click_and_refused_clearly() {
    let s = seeded("runs-click", one_agent);
    let store = &s.ws.store;
    let app_store = &s.app_store;
    let fake = Scripted::shared();
    let runner =
        crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), &s.app_db, fake.clone())
            .unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &s.ws,
        app_store: Some(app_store),
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    step(&mut state, &mut cx);
    assert_eq!(check_start(store, app_store, &s.task, &s.flow), None);

    let flow = app_store.flow(&s.flow).unwrap();
    app_store.remove(FLOW, &s.flow).unwrap();
    apply(&mut state, &mut cx, Act::Start);
    assert!(state.problem.as_deref() == Some("runs.refusal.flow_gone"));
    assert!(!runner.starting(), "nothing was started");
    assert!(!fake.git.entered.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(cx.toasts.len(), 1);
    step(&mut state, &mut cx);
    assert!(state.data.as_ref().unwrap().flows.is_empty());

    app_store.put(FLOW, &s.flow, &flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    input.settings.max_concurrency = 0;
    assert_eq!(check_start(store, app_store, &s.task, &s.flow), None);
    let mut broken = flow.clone();
    broken.settings = input.settings;
    app_store.put(FLOW, &s.flow, &broken).unwrap();
    assert_eq!(
        check_start(store, app_store, &s.task, &s.flow)
            .map(|r| r.key)
            .as_deref(),
        Some("runs.refusal.flow_invalid")
    );
    app_store.put(FLOW, &s.flow, &flow).unwrap();
    store.set_task_status(&s.task, TaskStatus::Done).unwrap();
    assert_eq!(
        check_start(store, app_store, &s.task, &s.flow)
            .map(|r| r.key)
            .as_deref(),
        Some("runs.task.done")
    );
    store.delete_task(&s.task).unwrap();
    assert_eq!(
        check_start(store, app_store, &s.task, &s.flow)
            .map(|r| r.key)
            .as_deref(),
        Some("runs.refusal.task_gone")
    );
    for locale in Locale::ALL {
        for key in [
            "runs.refusal.task_gone",
            "runs.refusal.flow_gone",
            "runs.refusal.flow_invalid",
            "runs.refusal.unreadable",
            "runs.task.done",
        ] {
            assert_ne!(locale.text(key), key, "{key} in {}", locale.code());
        }
    }
}

// ---- Stale flags ---------------------------------------------------------------------

#[test]
fn a_pending_cancel_and_a_chosen_log_do_not_go_with_the_selection() {
    let mut state = State {
        confirm_cancel: true,
        log_file: Some(LogFile {
            round: 1,
            instance: 2,
        }),
        selected: Some("run-a".into()),
        node: Some("a".into()),
        ..State::default()
    };
    state.changed("run-b");
    assert!(state.confirm_cancel && state.log_file.is_some());
    assert_eq!(state.selected.as_deref(), Some("run-a"));

    state.follow_next();
    state.changed("run-b");
    assert_eq!(state.selected.as_deref(), Some("run-b"));
    assert!(!state.confirm_cancel);
    assert!(state.log_file.is_none() && state.node.is_none());
}

#[test]
fn a_refused_start_does_not_leave_the_next_change_to_take_the_selection() {
    let mut state = State {
        selected: Some("run-a".into()),
        ..State::default()
    };
    state.follow_next();
    state.refused();
    state.changed("run-unrelated");
    assert_eq!(state.selected.as_deref(), Some("run-a"));
}

#[test]
fn a_cancel_asked_for_one_run_is_not_asked_of_the_run_that_takes_its_place() {
    let s = seed("runs-cancel-flag");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    state.selected = Some("run-seed1".into());
    step(&mut state, &mut cx);
    apply(&mut state, &mut cx, Act::AskCancel);
    state.changed("run-seed1");
    step(&mut state, &mut cx);
    assert!(state.confirm_cancel);
    s.ws.store.remove(RUN, "run-seed1").unwrap();
    state.stale = true;
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed6"));
    assert!(!state.confirm_cancel);
}

// ---- Damaged records -------------------------------------------------------------------

#[test]
fn a_damaged_run_record_is_left_out_and_said_once_not_every_frame() {
    let s = seed("runs-damaged");
    let store = &s.ws.store;
    store.put_raw(RUN, "broken", "{ not json");
    store
        .put(
            RUN,
            "newer",
            &serde_json::json!({"id": "newer", "status": "paused"}),
        )
        .unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for locale in Locale::ALL {
        for _ in 0..10 {
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            cx.locale = locale;
            step(&mut state, &mut cx);
        }
    }
    assert!(
        toasts.is_empty(),
        "no toast for a record that is only left out"
    );
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.skipped, 2);
    assert_eq!(data.runs.len(), RUN_STATUSES.len());
    for locale in Locale::ALL {
        assert_ne!(locale.text("runs.skipped"), "runs.skipped");
    }
}

#[test]
fn a_read_that_fails_is_said_once_and_tried_again_later() {
    let s = seed("runs-unreadable");
    let store = &s.ws.store;
    for id in ["run-seed0", "run-seed1", "run-seed2"] {
        let mut run = store.run(id).unwrap();
        run.status = RunStatus::Succeeded;
        store.save_run(&run).unwrap();
    }
    store
        .put(RUN, "alien", &serde_json::json!({"status": "running"}))
        .unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for _ in 0..30 {
        state.stale = true;
        let mut cx = ctx_of(&s, &mut toasts);
        step(&mut state, &mut cx);
    }
    assert_eq!(toasts.len(), 1, "once, not once per frame");
    assert!(state.data.is_none() && state.has_problem("storage"));

    store.remove(RUN, "alien").unwrap();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    assert!(state.data.is_none(), "not read again at once");
    state.stale = true;
    step(&mut state, &mut cx);
    assert!(state.data.is_some() && !state.failed);
}

// ---- Many runs --------------------------------------------------------------------------

#[test]
fn hundreds_of_runs_read_only_the_newest_and_show_older_ones_on_request() {
    let s = seed("runs-many");
    let store = &s.ws.store;
    let template = store.run("run-seed4").unwrap();
    store.put_raw(RUN, "broken", "{ not json");
    for i in 0..410 {
        let mut run = template.clone();
        run.id = format!("run-many{i:03}");
        store.save_run(&run).unwrap();
    }
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);

    let started = Instant::now();
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), HISTORY);
    assert_eq!(data.runs[0].id, "run-many409", "newest first");
    assert_eq!(data.total, RUN_STATUSES.len() + 410 + 1);
    assert_eq!(data.shown_id(), Some("run-many409"));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let started = Instant::now();
    state.stale = true;
    step(&mut state, &mut cx);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    apply(&mut state, &mut cx, Act::Older);
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().runs.len(), 2 * HISTORY);
    state.selected = Some("run-seed1".into());
    state.stale = true;
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed1"));
    assert!(cx.toasts.is_empty());
}

// ---- The summary a run copies -----------------------------------------------------

#[test]
fn the_run_summary_names_the_outcome_cost_and_steps_and_hides_secrets() {
    let s = seed("runs-summary");
    let mut run = s.ws.store.run("run-seed4").unwrap();
    run.task.as_mut().unwrap().title =
        "Fix \u{202E}login ghp_1234567890abcdefghij1234567890abcdef".into();
    run.cause = Some("budget_exceeded".into());
    run.finished_at = Some("2026-05-05T11:00:00Z".into());

    let md = crate::run::export::format_run_markdown(&run, Locale::English);

    assert!(md.starts_with("# Fix "), "{md}");
    assert!(
        !md.contains("ghp_1234567890") && !md.contains('\u{202E}'),
        "{md}"
    );
    assert!(md.contains("- Status: "), "{md}");
    assert!(md.contains("- Cause: `budget_exceeded`"), "{md}");
    assert!(md.contains(&format!("- Branch: `{}`", run.branch)), "{md}");
    assert!(md.contains("- Cost: $2.00"), "{md}");
    assert!(md.contains("- Runtime: 5m 00s"), "{md}");
    assert!(md.contains("## Steps"), "{md}");
    let steps = md
        .lines()
        .filter(|l| l.starts_with(char::is_numeric))
        .count();
    assert_eq!(steps, run.nodes.len(), "{md}");
    let mut blocked = run.clone();
    blocked.status = RunStatus::AwaitingApproval;
    blocked.budget_approval = None;
    for node in &mut blocked.nodes {
        node.status = NodeStatus::Succeeded;
    }
    blocked.nodes[0].status = NodeStatus::Blocked;
    assert!(blocked.is_blocked());
    let md = crate::run::export::format_run_markdown(&blocked, Locale::English);
    assert!(md.contains("- Status: Blocked"), "{md}");

    let pt = crate::run::export::format_run_markdown(&run, Locale::PortugueseBrazil);
    assert!(
        pt.contains("## Etapas") && pt.contains("- Custo: $2.00"),
        "{pt}"
    );
}
