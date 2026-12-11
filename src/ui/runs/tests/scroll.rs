//! Following a live step: its output opens at the end and is followed only from there.

use super::*;
use crate::run::fake::ScriptedGit;
use core::prelude::v1::test;
use gpui_kit::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};

#[gpui_kit::test]
fn live_output_is_followed_only_from_the_end(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let seed = seeded("runs-scroll", one_agent);
    let mut run = crate::run::prepare(
        &seed.ws.store,
        &ScriptedGit::default(),
        &seed.task,
        &seed.flow,
    )
    .unwrap();
    run.status = RunStatus::Succeeded;
    run.nodes[0].status = NodeStatus::Succeeded;
    seed.ws.store.save_run(&run).unwrap();
    let root = seed.dir.0.clone();
    let logs = root.join(".saio/runs").join(&run.id);
    std::fs::create_dir_all(&logs).unwrap();
    // A call between two messages, so every line of the chat has a height of its own.
    let write_log = |messages: usize| {
        let lines: Vec<_> = (0..messages)
            .map(|n| {
                format!(
                    r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Step {n}"}},{{"type":"tool_use","id":"t{n}","name":"Read","input":{{}}}}]}}}}"#
                )
            })
            .collect();
        std::fs::write(logs.join("a-0-0.jsonl"), lines.join("\n") + "\n").unwrap();
    };
    write_log(60);
    let fake = Scripted::shared();
    let (window, vcx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(vcx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        // The follow is applied by the frame after the one that read the log.
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let show = |vcx: &mut VisualTestContext, tab: Tab| {
        vcx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].tab = AppTab::Runs;
                // Closed, the center column shows the picked tab.
                app.inspector_open = false;
                let runs = &mut app.projects[0].screens.runs;
                runs.selected = Some(run.id.clone());
                runs.node = Some("a".into());
                runs.tab = tab;
                runs.stale = true;
                cx.notify();
            });
        });
        draw(vcx);
    };
    show(vcx, Tab::Agent);
    // The step starts again, so there is live output to follow.
    run.status = RunStatus::Running;
    run.nodes[0].status = NodeStatus::Running;
    app.read_with(vcx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!("a project is open");
        };
        ws.store.save_run(&run).unwrap();
    });
    let toggle = |n: usize| -> &'static str {
        let index = n * 2 + 1;
        Box::leak(
            format!(
                "runs-activity-toggle-run:{}:chat:a:0:0:{index}:activity",
                run.id
            )
            .into_boxed_str(),
        )
    };
    let visible = |vcx: &mut VisualTestContext, selector: &'static str| {
        let viewport = vcx.debug_bounds("runs-stream").unwrap();
        vcx.debug_bounds(selector)
            .is_some_and(|b| b.top() >= viewport.top() && b.bottom() <= viewport.bottom())
    };
    let wheel = |vcx: &mut VisualTestContext, selector: &'static str, y: f32| {
        let position = vcx.debug_bounds(selector).unwrap().center();
        vcx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(y))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        draw(vcx);
    };

    // Reading above the end: new output leaves the position alone.
    wheel(vcx, "runs-stream", 100_000.0);
    let first = vcx.debug_bounds(toggle(0)).unwrap().origin;
    write_log(61);
    show(vcx, Tab::Agent);
    assert_eq!(vcx.debug_bounds(toggle(0)).unwrap().origin, first);

    // At the end: new output is followed.
    wheel(vcx, "runs-stream", -100_000.0);
    assert!(visible(vcx, toggle(60)));
    write_log(70);
    show(vcx, Tab::Agent);
    assert!(visible(vcx, toggle(69)), "the end is followed");

    // The log box scrolls on its own handle and follows its end too.
    show(vcx, Tab::Log);
    write_log(80);
    show(vcx, Tab::Log);
    let end_shown = |vcx: &mut VisualTestContext| {
        let viewport = vcx.debug_bounds("runs-log").unwrap();
        let content = vcx.debug_bounds("runs-log-content").unwrap();
        assert!(content.size.height > viewport.size.height);
        content.bottom() <= viewport.bottom() + px(1.0)
    };
    assert!(end_shown(vcx), "the log's end is followed");
    wheel(vcx, "runs-log", 200.0);
    assert!(!end_shown(vcx));
    write_log(90);
    show(vcx, Tab::Log);
    assert!(!end_shown(vcx), "reading higher in the log stays put");
}
