//! The Automations screen: what it draws, and what its forms and rows do.

use core::prelude::v1::test;
use std::sync::Arc;

use gpui_kit::{
    Entity, KeyUpEvent, Keystroke, Modifiers, PlatformInput, TestAppContext, VisualTestContext,
    size,
};

use super::*;
use crate::app::Tab;
use crate::i18n::Locale;
use crate::model::*;
use crate::project::tests::Scratch;
use crate::project::{Registry, ThemePreference};
use crate::run::fake::{Scripted, Seed, one_agent, seeded, wait};
use crate::store::Store;
use crate::ui::runs::automation;
use crate::ui::runs::testkit::{flow_nodes, seed_runs};

/// The app on the Automations screen. The returned folder is removed when dropped.
fn open(seed: Seed, cx: &mut TestAppContext) -> (Scratch, Entity<SaioApp>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let fake = Scripted::shared();
    let root = seed.dir.0.clone();
    let (window, vcx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let app = SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            );
            window.focus(&app.focus_handle(), cx);
            app
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(vcx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    // Tall enough for every section and modal to be clickable.
    vcx.simulate_resize(size(gpui_kit::px(1400.0), gpui_kit::px(2400.0)));
    app.update(vcx, |app, cx| {
        app.projects[0].tab = Tab::Runs;
        cx.notify();
    });
    draw(vcx);
    (seed.dir, app, vcx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn shown(cx: &mut VisualTestContext, id: &str) -> bool {
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    cx.debug_bounds(id).is_some()
}

fn click(cx: &mut VisualTestContext, id: &str) {
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    let at = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is not drawn"))
        .center();
    cx.simulate_click(at, Modifiers::none());
    draw(cx);
}

fn with_store<T>(
    app: &Entity<SaioApp>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&Store) -> T,
) -> T {
    app.read_with(cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!("a project is open");
        };
        f(&ws.store)
    })
}

/// Reads the lists again, as after a runner notice.
fn reload(app: &Entity<SaioApp>, cx: &mut VisualTestContext) {
    app.update(cx, |app, cx| {
        app.projects[0].screens.runs.mark_stale();
        cx.notify();
    });
    draw(cx);
}

fn schedule(flow: &str) -> ProjectTrigger {
    ProjectTrigger {
        name: "Nightly".into(),
        flow_id: flow.into(),
        enabled: true,
        spec: TriggerSpec::Schedule {
            interval_seconds: 600,
        },
        ..ProjectTrigger::default()
    }
}

#[gpui_kit::test]
fn renders_empty_and_populated_in_every_language_and_both_themes(cx: &mut TestAppContext) {
    let seed = seeded("auto-render", flow_nodes);
    let (flow, task) = (seed.flow.clone(), seed.task.clone());
    let (_dir, app, cx) = open(seed, cx);
    let draw_all = |app: &Entity<SaioApp>, cx: &mut VisualTestContext| {
        for theme in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(theme, Some(window), cx);
                        app.locale = locale;
                        cx.notify();
                    });
                });
                reload(app, cx);
                assert!(shown(cx, "automations-new-trigger"));
                assert!(shown(cx, "runs-auto-card"));
            }
        }
    };
    draw_all(&app, cx);
    with_store(&app, cx, |store| {
        store.save_trigger(&schedule(&flow)).unwrap();
        for (kind, event) in [("task", "created"), ("git", "")] {
            let spec = match kind {
                "task" => TriggerSpec::TaskEvent {
                    event: event.into(),
                },
                _ => TriggerSpec::GitEvent {
                    event: event.into(),
                },
            };
            store
                .save_trigger(&ProjectTrigger {
                    spec,
                    ..schedule(&flow)
                })
                .unwrap();
        }
    });
    app.update(cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        seed_runs(&ws.store, app.app_store.as_ref().unwrap(), &task, &flow);
    });
    draw_all(&app, cx);
    app.read_with(cx, |app, _| {
        let list = app.projects[0].screens.runs.page.list.as_ref().unwrap();
        assert_eq!((list.triggers.len(), list.runs.len()), (3, 7));
        assert!(app.toasts.is_empty(), "nothing failed while drawing");
    });
}

#[gpui_kit::test]
fn the_name_field_keeps_its_width_in_a_narrow_window(cx: &mut TestAppContext) {
    let (_dir, _app, cx) = open(seeded("auto-narrow", one_agent), cx);
    cx.simulate_resize(size(gpui_kit::px(640.0), gpui_kit::px(1400.0)));
    draw(cx);
    click(cx, "automations-new-trigger");
    let name = cx.debug_bounds("automations-trigger-name").unwrap();
    assert!(name.size.width > gpui_kit::px(250.0), "{:?}", name.size);

    // A short window keeps the field drawn and the Save button inside it.
    cx.simulate_resize(size(gpui_kit::px(640.0), gpui_kit::px(480.0)));
    draw(cx);
    let name = cx.debug_bounds("automations-trigger-name").unwrap();
    assert!(name.size.height > gpui_kit::px(10.0), "{:?}", name.size);
    let save = cx.debug_bounds("automations-trigger-save").unwrap();
    assert!(save.bottom() <= gpui_kit::px(480.0), "{save:?}");
}

#[gpui_kit::test]
fn the_start_dialog_is_drawn_over_the_screen(cx: &mut TestAppContext) {
    let (_dir, app, cx) = open(seeded("auto-start-dialog", one_agent), cx);
    app.update(cx, |app, cx| {
        app.projects[0].screens.runs.open_start_dialog();
        cx.notify();
    });
    draw(cx);
    assert!(shown(cx, "runs-start-modal"));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!shown(cx, "runs-start-modal"));
}

#[gpui_kit::test]
fn creating_and_editing_keep_one_trigger_and_refuse_a_bad_interval(cx: &mut TestAppContext) {
    let seed = seeded("auto-edit", one_agent);
    let flow = seed.flow.clone();
    let (_dir, app, cx) = open(seed, cx);
    let type_interval = |app: &Entity<SaioApp>, cx: &mut VisualTestContext, text: &str| {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let form = app.projects[0].screens.runs.page.editor.as_ref().unwrap();
                let (name, interval) = (form.name.clone(), form.interval.clone());
                name.update(cx, |input, cx| input.set_value("Nightly", window, cx));
                interval.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
            });
        });
        draw(cx);
    };

    click(cx, "automations-new-trigger");
    for bad in ["soon", "5", ""] {
        type_interval(&app, cx, bad);
        click(cx, "automations-trigger-save");
        assert!(shown(cx, "automations-trigger-error"), "{bad:?}");
        assert!(with_store(&app, cx, |s| s.triggers().unwrap().is_empty()));
    }
    type_interval(&app, cx, "600");
    click(cx, "automations-trigger-save");
    assert!(!shown(cx, "automations-modal"));
    let made = with_store(&app, cx, |s| s.triggers().unwrap().remove(0));
    assert_eq!((made.flow_id.as_str(), made.enabled), (flow.as_str(), true));

    // Cancelling an edit leaves nothing behind for the next form.
    let edit = |app: &Entity<SaioApp>, cx: &mut VisualTestContext, id: String| {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let root = app.projects[0].root.clone();
                triggers::open_editor(app, &root, Some(&id), window, cx);
            });
        });
        draw(cx);
    };
    reload(&app, cx);
    edit(&app, cx, made.id.clone());
    type_interval(&app, cx, "900");
    cx.simulate_keystrokes("escape");
    draw(cx);
    click(cx, "automations-discard-confirm");
    assert!(!shown(cx, "automations-modal"));
    click(cx, "automations-new-trigger");
    app.read_with(cx, |app, cx| {
        let form = app.projects[0].screens.runs.page.editor.as_ref().unwrap();
        assert!(form.id.is_empty() && form.name.read(cx).value().is_empty());
        assert_eq!(form.interval.read(cx).value(), "300");
    });
    click(cx, "automations-trigger-cancel");

    edit(&app, cx, made.id.clone());
    type_interval(&app, cx, "1200");
    click(cx, "automations-trigger-save");
    let all = with_store(&app, cx, |s| s.triggers().unwrap());
    assert_eq!(all.len(), 1);
    assert_eq!(
        (&all[0].id, &all[0].created_at),
        (&made.id, &made.created_at)
    );
    assert_eq!(
        all[0].spec,
        TriggerSpec::Schedule {
            interval_seconds: 1200
        }
    );
}

#[gpui_kit::test]
fn run_now_opens_the_conversation_of_its_run(cx: &mut TestAppContext) {
    let seed = seeded("auto-run-now", one_agent);
    let trigger = seed.ws.store.save_trigger(&schedule(&seed.flow)).unwrap();
    seed.ws
        .store
        .set_trigger_state(&TriggerState {
            paused: true,
            paused_reason: None,
        })
        .unwrap();
    let (_dir, app, cx) = open(seed, cx);
    app.update(cx, |app, cx| {
        let root = app.projects[0].root.clone();
        triggers::run_now(app, &root, &trigger.id, cx);
    });
    wait("the run's conversation to open", || {
        app.update(cx, |app, cx| app.tick(cx));
        cx.run_until_parked();
        app.read_with(cx, |app, _| app.projects[0].tab == Tab::Threads)
    });
    let run = with_store(&app, cx, |s| s.runs().unwrap().remove(0));
    assert_eq!(run.trigger.kind, RunTriggerKind::Manual);
    app.read_with(cx, |app, _| {
        assert!(app.projects[0].screens.threads.shown_thread_id().is_some());
    });
}

#[gpui_kit::test]
fn a_run_row_opens_its_conversation(cx: &mut TestAppContext) {
    let seed = seeded("auto-row", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    let (_dir, app, cx) = open(seed, cx);
    click(cx, "automations-run-run-seed2");
    app.read_with(cx, |app, _| {
        assert_eq!(app.projects[0].tab, Tab::Threads);
        let runs = &app.projects[0].screens.runs;
        assert_eq!(runs.shown_run_id(), Some("run-seed2"));
    });
}

#[gpui_kit::test]
fn a_live_run_that_can_have_no_conversation_is_cancelled_from_its_row(cx: &mut TestAppContext) {
    let seed = seeded("auto-hostless", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    for agent in seed.app_store.agents().unwrap() {
        seed.app_store.set_agent_enabled(&agent.id, false).unwrap();
    }
    let (_dir, app, cx) = open(seed, cx);
    app.update(cx, |app, _| {
        let runner = app.projects[0].runner.as_ref().unwrap();
        *runner.held.borrow_mut() = Some(Vec::new());
    });
    click(cx, "run-cancel-run-seed1");
    click(cx, "rc-cancel-confirm");
    app.read_with(cx, |app, _| {
        let runner = app.projects[0].runner.as_ref().unwrap();
        assert_eq!(
            runner.held.borrow().as_deref(),
            Some(&[Command::Cancel("run-seed1".into())][..])
        );
        assert_eq!(app.projects[0].tab, Tab::Runs, "the row did not open");
    });
}

#[gpui_kit::test]
fn a_queued_request_is_cancelled_only_after_asking(cx: &mut TestAppContext) {
    let seed = seeded("auto-queue", one_agent);
    let entry = seed
        .ws
        .store
        .enqueue_run(RunQueueEntry {
            id: String::new(),
            seq: 0,
            flow_id: seed.flow.clone(),
            flow_version: 1,
            task: QueuedTaskSource::None,
            run_inputs: Default::default(),
            trigger: Default::default(),
            thread_target: None,
            resume_run_id: None,
            enqueued_at: String::new(),
        })
        .unwrap();
    let (_dir, app, cx) = open(seed, cx);
    click(cx, &format!("queue-cancel-{}", entry.id));
    assert!(shown(cx, "runs-queue-cancel-confirm"));
    assert_eq!(with_store(&app, cx, |s| s.run_queue().unwrap().len()), 1);
    click(cx, "runs-queue-cancel-confirm");
    wait("the request to leave the queue", || {
        with_store(&app, cx, |s| s.run_queue().unwrap().is_empty())
    });
}

#[gpui_kit::test]
fn without_a_workflow_the_task_automation_shows_no_problem(cx: &mut TestAppContext) {
    let (_dir, app, cx) = open(seeded("auto-no-flow", one_agent), cx);
    let status = |app: &Entity<SaioApp>, cx: &mut VisualTestContext, reason: &str, error: &str| {
        let status = AutomationStatus {
            phase: AutomationPhase::Paused {
                reason: reason.into(),
            },
            last_error: Some(error.into()),
            last_check_at: None,
        };
        app.update(cx, |app, cx| {
            let ui = &mut app.projects[0].screens.runs.automation;
            ui.set_status_override_for_test(Some(status));
            cx.notify();
        });
        draw(cx);
    };
    status(&app, cx, "reopened", "workflow_required");
    assert!(shown(cx, "runs-auto-card") && shown(cx, "runs-auto-configure"));
    for hidden in [
        "runs-auto-status-badge",
        "runs-auto-paused-notice",
        "runs-auto-error-notice",
    ] {
        assert!(!shown(cx, hidden), "{hidden}");
    }

    app.update(cx, |app, cx| {
        let flow = app.app_store.as_ref().unwrap().flows().unwrap()[0]
            .id
            .clone();
        let root = app.projects[0].root.clone();
        automation::update_config(app, &root, |c| c.workflow_id = flow.clone(), cx);
    });
    status(&app, cx, "reopened", "workflow_required");
    assert!(shown(cx, "runs-auto-paused-notice"));
    assert!(shown(cx, "runs-auto-error-notice"));
    // The same cause is not said twice.
    status(&app, cx, "run_failed", "run_failed");
    assert!(shown(cx, "runs-auto-paused-notice"));
    assert!(!shown(cx, "runs-auto-error-notice"));
}

#[gpui_kit::test]
fn leaving_edited_settings_asks_before_dropping_them(cx: &mut TestAppContext) {
    let (_dir, app, cx) = open(seeded("auto-settings", one_agent), cx);
    let set = |app: &Entity<SaioApp>, cx: &mut VisualTestContext, draft: AutomationConfig| {
        app.update(cx, |app, cx| {
            let ui = &mut app.projects[0].screens.runs.automation;
            ui.set_draft_for_test(draft);
            cx.notify();
        });
        draw(cx);
    };
    click(cx, "runs-auto-configure");
    for part in ["runs-auto-body", "runs-auto-workflow", "runs-auto-save"] {
        assert!(shown(cx, part), "{part}");
    }
    assert!(!shown(cx, "runs-auto-picker-agent"));
    set(
        &app,
        cx,
        AutomationConfig {
            picker_mode: TaskPickerMode::Agent,
            ..AutomationConfig::default()
        },
    );
    assert!(shown(cx, "runs-auto-picker-agent"));
    assert!(shown(cx, "runs-auto-picker-prompt"));
    app.update(cx, |app, cx| {
        let log = |outcome: &str, task: Option<&str>| AutomationLogEntry {
            at: "2026-05-01T12:30:00Z".into(),
            mode: TaskPickerMode::Agent,
            task_id: task.map(str::to_owned),
            task_title: task.map(str::to_owned),
            reason: "no_open_tasks".into(),
            outcome: outcome.into(),
        };
        let logs = vec![log("started", Some("t-1")), log("none_ready", None)];
        app.projects[0]
            .screens
            .runs
            .automation
            .set_logs_for_test(logs);
        cx.notify();
    });
    draw(cx);
    click(cx, "runs-auto-close");
    assert!(shown(cx, "automations-discard-backdrop") && shown(cx, "runs-auto-body"));
    click(cx, "automations-discard-cancel");
    assert!(!shown(cx, "automations-discard-backdrop") && shown(cx, "runs-auto-body"));
    // Escape asks too, and a second one only takes the question away.
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(shown(cx, "automations-discard-backdrop"));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!shown(cx, "automations-discard-backdrop") && shown(cx, "runs-auto-body"));
    click(cx, "runs-auto-close");
    click(cx, "automations-discard-confirm");
    assert!(!shown(cx, "runs-auto-body"));
    app.read_with(cx, |app, _| {
        let ui = &app.projects[0].screens.runs.automation;
        assert_eq!(&ui.draft, ui.saved());
    });
}

#[gpui_kit::test]
fn a_form_is_never_dropped_or_left_hiding_the_start_dialog(cx: &mut TestAppContext) {
    let (_dir, app, cx) = open(seeded("auto-leave", one_agent), cx);
    let start_run = |app: &Entity<SaioApp>, cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| {
            leave(app, 0, Then::StartRun, cx);
        });
        draw(cx);
    };
    let type_name = |app: &Entity<SaioApp>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let form = app.projects[0].screens.runs.page.editor.as_ref().unwrap();
                let name = form.name.clone();
                name.update(cx, |input, cx| input.set_value("Nightly", window, cx));
            });
        });
        draw(cx);
    };
    // An untouched form just closes.
    click(cx, "automations-new-trigger");
    click(cx, "automations-trigger-cancel");
    assert!(!shown(cx, "automations-modal"));

    // A workflow that finishes needs a source.
    click(cx, "automations-new-trigger");
    app.update(cx, |app, cx| {
        let form = app.projects[0].screens.runs.page.editor.as_mut().unwrap();
        form.kind = "flow_completed";
        form.source.clear();
        cx.notify();
    });
    draw(cx);
    type_name(&app, cx);
    click(cx, "automations-trigger-save");
    app.read_with(cx, |app, _| {
        let form = app.projects[0].screens.runs.page.editor.as_ref().unwrap();
        let expected = app.locale.text("runs.page.triggers.source_required");
        assert_eq!(form.error.as_deref(), Some(expected));
    });

    start_run(&app, cx);
    assert!(shown(cx, "automations-discard-backdrop") && !shown(cx, "runs-start-modal"));
    click(cx, "automations-discard-cancel");
    assert!(shown(cx, "automations-modal"));
    start_run(&app, cx);
    click(cx, "automations-discard-confirm");
    assert!(!shown(cx, "automations-modal") && shown(cx, "runs-start-modal"));
}

#[gpui_kit::test]
fn a_run_row_keeps_its_title_when_narrow_and_opens_from_the_keyboard(cx: &mut TestAppContext) {
    let seed = seeded("auto-row-keys", one_agent);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    let (_dir, app, cx) = open(seed, cx);
    cx.simulate_resize(size(gpui_kit::px(640.0), gpui_kit::px(900.0)));
    draw(cx);
    let title = cx.debug_bounds("automations-run-title-run-seed1").unwrap();
    assert!(title.size.width > gpui_kit::px(200.0), "{:?}", title.size);

    // Each attempt tabs one stop further from the top, until Enter lands on a run row.
    let on_screen =
        |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.projects[0].tab == Tab::Runs);
    for stops in 1..60 {
        cx.update(|window, cx| {
            let focus = app.read(cx).focus_handle();
            window.focus(&focus, cx);
        });
        draw(cx);
        for _ in 0..stops {
            cx.simulate_keystrokes("tab");
            draw(cx);
        }
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: Keystroke::parse("enter").unwrap(),
                }),
                cx,
            );
        });
        draw(cx);
        let opened = app.read_with(cx, |app, _| {
            let shown = app.projects[0].screens.threads.shown_thread_id()?;
            let Mode::Project(ws) = &app.projects[0].mode else {
                return None;
            };
            let (items, _) = ws.store.thread_items_lenient(shown).ok()?;
            items.into_iter().find_map(|item| match item.kind {
                ThreadItemKind::RunCard { run_id } => Some(run_id),
                _ => None,
            })
        });
        if !on_screen(cx) {
            if opened.is_some_and(|id| id.starts_with("run-seed")) {
                return;
            }
            app.update(cx, |app, cx| {
                app.projects[0].tab = Tab::Runs;
                app.projects[0].screens.threads.open_new();
                cx.notify();
            });
            draw(cx);
        }
        // Whatever a button on the way opened is closed again.
        app.update(cx, |app, cx| {
            app.projects[0].screens.runs.dismiss_overlay();
            leave(app, 0, Then::Close, cx);
        });
        draw(cx);
    }
    panic!("no run row takes the focus");
}

#[gpui_kit::test]
fn a_run_row_keeps_its_title_at_double_zoom_in_the_smallest_window(cx: &mut TestAppContext) {
    let seed = seeded("auto-row-zoom", one_agent);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    let (_dir, app, cx) = open(seed, cx);
    app.update(cx, |_, cx| {
        crate::theme::set_zoom(200, cx);
        cx.notify();
    });
    cx.simulate_resize(size(gpui_kit::px(800.0), gpui_kit::px(520.0)));
    draw(cx);
    draw(cx);
    let title = cx.debug_bounds("automations-run-title-run-seed1").unwrap();
    println!("title at 200%: {:?}", title.size);
    assert!(title.size.width > gpui_kit::px(120.0), "{:?}", title.size);
}

#[gpui_kit::test]
fn the_newest_runs_are_listed_and_damaged_records_are_counted(cx: &mut TestAppContext) {
    let seed = seeded("auto-many", flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    let template = seed.ws.store.run("run-seed4").unwrap();
    for i in 0..60 {
        let mut run = template.clone();
        run.id = format!("run-many{i:02}");
        seed.ws.store.save_run(&run).unwrap();
    }
    seed.ws
        .store
        .put_raw(crate::store::RUN, "broken", "{ not json");
    let (_dir, app, cx) = open(seed, cx);
    reload(&app, cx);
    app.read_with(cx, |app, _| {
        let list = app.projects[0].screens.runs.page.list.as_ref().unwrap();
        assert_eq!((list.runs.len(), list.skipped), (49, 1));
        assert_eq!(list.runs[0].id, "run-many59");
        assert!(app.toasts.is_empty());
    });
}

#[test]
fn a_sentence_says_when_and_what_in_every_language() {
    let flows = vec![("f".to_owned(), "Build".to_owned())];
    let spec = TriggerSpec::FlowCompleted {
        source_flow_id: "f".into(),
        on_status: String::new(),
    };
    assert_eq!(
        triggers::sentence(Locale::English, &spec, "f", &flows, true),
        "When Build finishes → Build"
    );
    assert_eq!(
        triggers::sentence(Locale::English, &spec, "wf-gone", &flows, true),
        "When Build finishes → Deleted workflow"
    );
    assert_eq!(
        triggers::sentence(Locale::English, &spec, "wf-gone", &flows, false),
        "When Build finishes → wf-gone"
    );
    for locale in Locale::ALL {
        for event in ["any", "created", "status_changed"] {
            let spec = TriggerSpec::TaskEvent {
                event: event.into(),
            };
            let text = triggers::sentence(locale, &spec, "f", &flows, true);
            assert!(!text.contains("runs.page"), "{text}");
        }
        for event in ["any", "branch_changed", "head_changed"] {
            let spec = TriggerSpec::GitEvent {
                event: event.into(),
            };
            let text = triggers::sentence(locale, &spec, "f", &flows, true);
            assert!(!text.contains("runs.page"), "{text}");
        }
    }
    assert_eq!(tasks::every(30), "30 s");
    assert_eq!(tasks::every(900), "15 min");
    assert_eq!(tasks::every(7200), "2 h");
}

#[gpui_kit::test]
fn deleted_workflow_shows_clear_notice_and_configure_hint(cx: &mut TestAppContext) {
    let seed = seeded("auto-deleted-flow", one_agent);
    let flow_id = seed.flow.clone();
    let (_dir, app, cx) = open(seed, cx);
    app.update(cx, |app, cx| {
        let root = app.projects[0].root.clone();
        automation::update_config(app, &root, |c| c.workflow_id = flow_id.clone(), cx);
        app.app_store
            .as_ref()
            .unwrap()
            .delete_flow(&flow_id)
            .unwrap();
        app.global_config_changed();
        cx.notify();
    });
    draw(cx);

    // Without a workflow_not_found pause reason, the card still warns that the workflow was deleted.
    assert!(shown(cx, "runs-auto-missing-flow-notice"));
    assert!(!shown(cx, "runs-auto-error-notice"));

    // Boot-paused ("reopened") with a deleted workflow renders only the paused notice (no duplicate).
    app.update(cx, |app, cx| {
        app.projects[0]
            .screens
            .runs
            .automation
            .set_status_override_for_test(Some(AutomationStatus {
                phase: AutomationPhase::Paused {
                    reason: "reopened".into(),
                },
                last_error: None,
                last_check_at: None,
            }));
        cx.notify();
    });
    draw(cx);
    assert!(shown(cx, "runs-auto-paused-notice"));
    assert!(!shown(cx, "runs-auto-missing-flow-notice"));

    // Paused with workflow_not_found shows only the pause notice (no duplicate warning or error).
    app.update(cx, |app, cx| {
        app.projects[0]
            .screens
            .runs
            .automation
            .set_status_override_for_test(Some(AutomationStatus {
                phase: AutomationPhase::Paused {
                    reason: "workflow_not_found".into(),
                },
                last_error: Some("workflow_not_found".into()),
                last_check_at: None,
            }));
        cx.notify();
    });
    draw(cx);
    assert!(shown(cx, "runs-auto-paused-notice"));
    assert!(!shown(cx, "runs-auto-missing-flow-notice"));
    assert!(!shown(cx, "runs-auto-error-notice"));

    // Opening Configure shows the deleted-workflow hint under the Workflow selector.
    click(cx, "runs-auto-configure");
    assert!(shown(cx, "runs-auto-workflow-deleted-hint"));

    // Trigger with deleted workflow shows warning hint in Edit modal and refuses to save.
    click(cx, "runs-auto-close");
    with_store(&app, cx, |store| {
        store.save_trigger(&schedule(&flow_id)).unwrap();
    });
    reload(&app, cx);
    let trig_id = with_store(&app, cx, |s| s.triggers().unwrap()[0].id.clone());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let root = app.projects[0].root.clone();
            triggers::open_editor(app, &root, Some(&trig_id), window, cx);
        });
    });
    draw(cx);
    assert!(shown(cx, "automations-trigger-workflow-deleted-hint"));
    click(cx, "automations-trigger-save");
    assert!(shown(cx, "automations-trigger-error"));
    app.read_with(cx, |app, _| {
        let form = app.projects[0].screens.runs.page.editor.as_ref().unwrap();
        assert_eq!(
            form.error.as_deref(),
            Some(app.locale.text("error.workflow_not_found"))
        );
    });
}

#[gpui_kit::test]
fn deleting_workflow_used_by_automation_warns_in_confirmation(cx: &mut TestAppContext) {
    let seed = seeded("wf-del-in-use", one_agent);
    let flow_id = seed.flow.clone();
    let (_dir, app, cx) = open(seed, cx);
    app.read_with(cx, |app, _| {
        assert!(!crate::ui::workflows::workflow_in_use(app, &flow_id));
    });
    // Trigger flow_id match.
    with_store(&app, cx, |store| {
        store.save_trigger(&schedule(&flow_id)).unwrap();
    });
    app.read_with(cx, |app, _| {
        assert!(crate::ui::workflows::workflow_in_use(app, &flow_id));
    });
    let trig_id = with_store(&app, cx, |s| s.triggers().unwrap()[0].id.clone());
    with_store(&app, cx, |store| {
        store.delete_trigger(&trig_id).unwrap();
    });
    // FlowCompleted source_flow_id match.
    with_store(&app, cx, |store| {
        store
            .save_trigger(&ProjectTrigger {
                name: "Chain".into(),
                flow_id: "wf-other".into(),
                enabled: true,
                spec: TriggerSpec::FlowCompleted {
                    source_flow_id: flow_id.clone(),
                    on_status: "succeeded".into(),
                },
                ..ProjectTrigger::default()
            })
            .unwrap();
    });
    app.read_with(cx, |app, _| {
        assert!(crate::ui::workflows::workflow_in_use(app, &flow_id));
        assert!(!crate::ui::workflows::workflow_in_use(app, "wf-unused"));
    });
    let chain_id = with_store(&app, cx, |s| s.triggers().unwrap()[0].id.clone());
    with_store(&app, cx, |store| {
        store.delete_trigger(&chain_id).unwrap();
    });
    // Task automation match + rendered confirmation warning.
    app.update(cx, |app, cx| {
        let root = app.projects[0].root.clone();
        automation::update_config(app, &root, |c| c.workflow_id = flow_id.clone(), cx);
        let in_use = crate::ui::workflows::workflow_in_use(app, &flow_id);
        assert!(in_use);
        app.global_view = crate::app::GlobalView::Workflows;
        app.workflows_ui.confirm_delete = Some((flow_id.clone(), "One".into(), in_use));
        cx.notify();
    });
    draw(cx);
    assert!(shown(cx, "wf-delete-backdrop"));
    assert!(shown(cx, "wf-delete-in-use"));
}
