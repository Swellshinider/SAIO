use super::*;
use crate::model::RunStatus;
use crate::project;
use crate::run::Runner;
use crate::run::fake::{Scripted, one_agent, seeded, wait};
use crate::ui::Toasts;
use core::prelude::v1::test;
use std::sync::atomic::Ordering;

fn task(id: &str, status: TaskStatus) -> Task {
    Task {
        id: id.into(),
        title: id.into(),
        description: String::new(),
        acceptance_criteria: vec![],
        status,
        priority: Priority::Medium,
        labels: vec![],
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn grouping_is_by_status_in_board_order_and_stable() {
    let tasks = vec![
        task("d1", TaskStatus::Done),
        task("o1", TaskStatus::Open),
        task("o2", TaskStatus::Open),
        task("b1", TaskStatus::Blocked),
    ];
    let grouped = group(&tasks);
    let ids: Vec<Vec<&str>> = grouped
        .iter()
        .map(|col| col.iter().map(|t| t.id.as_str()).collect())
        .collect();
    assert_eq!(ids, vec![vec!["o1", "o2"], vec![], vec!["b1"], vec!["d1"]]);
}

#[test]
fn the_board_is_narrowed_by_title_label_and_priority() {
    let mut urgent = task("Fix LOGIN", TaskStatus::Open);
    urgent.priority = Priority::High;
    let mut tagged = task("Docs", TaskStatus::Done);
    tagged.labels = vec!["Security".into()];
    let tasks = [urgent, tagged];
    let ids = |query, priority| -> Vec<String> {
        let found = filtered(tasks.to_vec(), query, priority);
        found.into_iter().map(|t| t.id).collect()
    };
    assert_eq!(ids("", None), ["Fix LOGIN", "Docs"]);
    assert_eq!(ids(" login ", None), ["Fix LOGIN"]);
    assert_eq!(ids("secur", None), ["Docs"]);
    assert_eq!(ids("", Some(Priority::High)), ["Fix LOGIN"]);
    assert!(ids("docs", Some(Priority::High)).is_empty());
}

#[test]
fn saving_a_task_the_filters_hide_clears_them() {
    let mut state = State {
        query: "docs".into(),
        priority: Some(Priority::High),
        ..Default::default()
    };
    let mut saved = task("Docs", TaskStatus::Open);
    saved.priority = Priority::High;
    state.reveal(&saved);
    assert_eq!(state.query, "docs", "a task that shows keeps the filters");
    saved.priority = Priority::Low;
    state.reveal(&saved);
    assert!(state.query.is_empty() && state.priority.is_none());
}

#[test]
fn moving_to_the_same_status_writes_nothing() {
    assert_eq!(move_to(TaskStatus::Open, TaskStatus::Open), None);
    assert_eq!(
        move_to(TaskStatus::Open, TaskStatus::Done),
        Some(TaskStatus::Done)
    );
}

#[test]
fn the_form_converts_to_input_and_back() {
    let mut form = Form::new();
    form.title = "Fix".into();
    form.criteria = " one \n\ntwo\n".into();
    form.labels = "api, ,security,".into();
    form.priority = Priority::High;
    let input = form.to_input();
    assert_eq!(input.acceptance_criteria, ["one", "two"]);
    assert_eq!(input.labels, ["api", "security"]);
    assert_eq!(input.priority, Priority::High);

    let mut existing = task("t1", TaskStatus::Open);
    existing.acceptance_criteria = input.acceptance_criteria.clone();
    existing.labels = input.labels.clone();
    let back = Form::from_task(&existing);
    assert_eq!(back.id.as_deref(), Some("t1"));
    assert_eq!(back.criteria, "one\ntwo");
    assert_eq!(back.labels, "api, security");
    assert_eq!(back.to_input().labels, input.labels);
}

#[test]
fn dates_show_minutes() {
    assert_eq!(date("2026-05-01T10:30:45.123Z"), "2026-05-01 10:30");
    assert_eq!(date("short"), "short");
}

#[test]
fn every_status_and_priority_label_exists() {
    for locale in Locale::ALL {
        for status in TaskStatus::ALL {
            let key = format!("tasks.status.{}", status.key());
            assert_ne!(locale.text(&key), key);
        }
        for priority in Priority::ALL {
            let key = format!("tasks.priority.{}", priority.key());
            assert_ne!(locale.text(&key), key);
        }
    }
}

fn run_cx<'a>(
    seed: &'a crate::run::fake::Seed,
    toasts: &'a mut Toasts,
    runner: Option<&'a Runner>,
) -> Ctx<'a> {
    Ctx {
        ws: &seed.ws,
        app_store: Some(&seed.app_store),
        locale: Locale::English,
        toasts,
        root: &seed.dir.0,
        runner,
    }
}

#[test]
fn the_run_button_says_why_it_is_off() {
    let seed = seeded("tasks-blocked", one_agent);
    let fake = Scripted::shared();
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
    let mut toasts = Toasts::default();
    let mut task = seed.ws.store.tasks().unwrap().remove(0);
    let info = |flows: usize, active: bool| RunInfo {
        flows: (0..flows)
            .map(|i| (format!("f{i}"), format!("F{i}")))
            .collect(),
        active,
        linked_threads: Vec::new(),
    };
    {
        let cx = run_cx(&seed, &mut toasts, None);
        assert_eq!(
            run_blocked(&cx, &task, &info(1, false)),
            Some("runs.start.unavailable")
        );
    }
    let cx = run_cx(&seed, &mut toasts, Some(&runner));
    assert_eq!(run_blocked(&cx, &task, &info(1, false)), None);
    assert_eq!(
        run_blocked(&cx, &task, &info(1, true)),
        Some("runs.start.busy")
    );
    assert_eq!(
        run_blocked(&cx, &task, &info(0, false)),
        Some("runs.task.no_workflow")
    );
    task.status = TaskStatus::Done;
    assert_eq!(
        run_blocked(&cx, &task, &info(1, false)),
        Some("runs.task.done")
    );
    task.status = TaskStatus::Open;
    fake.git.hold.store(true, Ordering::SeqCst);
    runner.start(&seed.task, &seed.flow).unwrap();
    assert_eq!(
        run_blocked(&cx, &task, &info(1, false)),
        Some("runs.start.busy")
    );
    fake.git.hold.store(false, Ordering::SeqCst);
    wait("the start to end", || !runner.starting());
    for locale in Locale::ALL {
        for key in [
            "runs.start.unavailable",
            "runs.start.busy",
            "runs.task.no_workflow",
            "runs.task.done",
            "runs.task.run",
        ] {
            assert_ne!(locale.text(key), key);
        }
    }
}

#[test]
fn starting_from_the_task_opens_the_runs_screen_and_a_stale_choice_is_refused() {
    let seed = seeded("tasks-start", one_agent);
    let store = &seed.ws.store;
    let fake = Scripted::shared();
    let runner = Runner::spawn(&project::db_path(&seed.dir.0), &seed.app_db, fake.clone()).unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    state.selected = Some(seed.task.clone());

    let app_store = &seed.app_store;
    let flow = app_store.flow(&seed.flow).unwrap();
    app_store.remove(crate::store::FLOW, &seed.flow).unwrap();
    {
        let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
        assert!(start_run(&mut state, &mut cx, &seed.task, &seed.flow));
    }
    assert_eq!(toasts.len(), 1);
    assert!(!state.go_to_runs && state.run.is_none());
    assert!(!runner.starting());

    app_store
        .put(crate::store::FLOW, &seed.flow, &flow)
        .unwrap();
    {
        let mut cx = run_cx(&seed, &mut toasts, Some(&runner));
        assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
    }
    assert!(state.go_to_threads);
    assert!(!state.go_to_runs);
    assert!(state.selected.is_none());
    wait("the run to finish", || {
        store
            .runs()
            .unwrap()
            .first()
            .is_some_and(|r| r.status == RunStatus::Succeeded)
    });
    assert_eq!(fake.launched.lock().unwrap().as_slice(), ["a"]);
    let linked = store.threads_for_task(&seed.task).unwrap();
    assert_eq!(linked.len(), 1);
    let (items, _) = store.thread_items_lenient(&linked[0].id).unwrap();
    assert!(matches!(
        items.first().map(|i| &i.kind),
        Some(crate::model::ThreadItemKind::RunCard { .. })
    ));

    let before = toasts.len();
    let mut state = State::default();
    let mut cx = run_cx(&seed, &mut toasts, None);
    store.set_task_status(&seed.task, TaskStatus::Open).unwrap();
    assert!(!start_run(&mut state, &mut cx, &seed.task, &seed.flow));
    assert_eq!(cx.toasts.len(), before + 1);
    assert!(!state.go_to_runs && !state.go_to_threads);
}

#[test]
fn dismiss_overlay_closes_form_then_delete_confirm_then_drawer() {
    let mut state = State {
        selected: Some("t-1".into()),
        confirm_delete: true,
        form: Some(Form::new()),
        ..State::default()
    };
    assert!(state.dismiss_overlay());
    assert!(state.form.is_none() && state.confirm_delete && state.selected.is_some());
    assert!(state.dismiss_overlay());
    assert!(!state.confirm_delete && state.selected.is_some());
    assert!(state.dismiss_overlay());
    assert!(state.selected.is_none());
    assert!(!state.dismiss_overlay());
}
