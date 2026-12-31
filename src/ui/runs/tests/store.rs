//! The store the screens read, stale lists and refused starts.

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
fn the_start_form_is_read_again_after_a_change() {
    let s = seeded("runs-entered", one_agent);
    let load = || start_dialog::load_options(&s.ws.store, Some(&s.app_store)).unwrap();
    let mut state = State {
        start: Some(load()),
        ..State::default()
    };
    state.entered();
    assert!(state.start.is_none());

    let flow = s.app_store.flow(&s.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["a".into()];
    input.nodes.push(fan);
    s.app_store.save_flow(&s.flow, input).unwrap();
    let options = load();
    assert_eq!((options.flows.len(), options.hidden), (0, 1));
}

#[test]
fn a_read_that_fails_is_said_once_and_tried_again_later() {
    let s = seed("runs-unreadable");
    // An event that is not UTF-8 fails the whole read, unlike one that is merely damaged.
    let db = rusqlite::Connection::open(crate::project::db_path(&s.dir.0)).unwrap();
    // {"run_id":"run-seed1","x":"?"} with a byte that is no character.
    db.execute_batch(
        "INSERT INTO docs (kind, id, data) VALUES ('run_event', 'alien', CAST(
         X'7B2272756E5F6964223A2272756E2D7365656431222C2278223A22FF227D' AS TEXT))",
    )
    .unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    for _ in 0..30 {
        state.stale = true;
        let mut cx = ctx_of(&s, &mut toasts);
        step(&mut state, &mut cx);
    }
    assert_eq!(toasts.len(), 1, "once, not once per frame");
    assert!(state.data.is_none() && state.problem_text(Locale::English).is_some());

    db.execute_batch("DELETE FROM docs WHERE id = 'alien'")
        .unwrap();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    assert!(state.data.is_none(), "not read again at once");
    state.stale = true;
    step(&mut state, &mut cx);
    assert!(state.data.is_some() && !state.failed);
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
    pick_first(&mut state, &cx);
    assert_eq!(check_start(store, app_store, &s.task, &s.flow), None);

    let flow = app_store.flow(&s.flow).unwrap();
    app_store.remove(FLOW, &s.flow).unwrap();
    apply(&mut state, &mut cx, Act::Start);
    assert_eq!(
        state.problem.as_ref().map(|p| p.key.as_str()),
        Some("runs.refusal.flow_gone")
    );
    assert!(!runner.starting(), "nothing was started");
    assert!(!fake.git.entered.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(cx.toasts.len(), 1);
    assert!(
        start_dialog::load_options(store, Some(app_store))
            .unwrap()
            .flows
            .is_empty()
    );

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
