use super::*;
use core::prelude::v1::test;
use gpui_kit::{
    Modifiers, MouseMoveEvent, ScrollDelta, ScrollEvent, VisualTestContext, point, px, size,
};

/// Ctrl+wheel (Cmd on macOS) steps the zoom, and everything measured in rem follows it.
#[gpui_kit::test]
fn ctrl_wheel_steps_the_zoom_and_scales_the_window(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("zoom-wheel", flow_nodes);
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

    let wheel_at = |vcx: &mut VisualTestContext, at, delta: ScrollDelta, modifiers: Modifiers| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.simulate_event(MouseMoveEvent {
            position: at,
            ..Default::default()
        });
        vcx.simulate_event(ScrollEvent {
            position: at,
            delta,
            modifiers,
            ..Default::default()
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let middle = point(px(600.0), px(400.0));
    let wheel =
        |vcx: &mut VisualTestContext, delta, modifiers| wheel_at(vcx, middle, delta, modifiers);
    let state = |vcx: &mut VisualTestContext| {
        let zoom = app.read_with(vcx, |app, _| app.registry.zoom);
        let rem = vcx.update(|window, _| f32::from(window.rem_size()));
        (zoom, rem)
    };
    let held = cx_secondary(visual_cx);
    let up = ScrollDelta::Lines(point(0.0, 3.0));
    let down = ScrollDelta::Lines(point(0.0, -3.0));

    wheel(visual_cx, up, Modifiers::default());
    assert_eq!(state(visual_cx), (100, 14.0), "a plain wheel only scrolls");

    wheel(visual_cx, up, held);
    let (zoom, rem) = state(visual_cx);
    assert_eq!(zoom, 110);
    assert!((rem - 15.4).abs() < 0.01, "rem follows the zoom: {rem}");
    wheel(visual_cx, down, held);
    wheel(visual_cx, down, held);
    assert_eq!(state(visual_cx).0, 90);

    // Touchpads send small deltas: they add up to one step.
    let nudge = ScrollDelta::Pixels(point(px(0.0), px(20.0)));
    wheel(visual_cx, nudge, held);
    wheel(visual_cx, nudge, held);
    assert_eq!(state(visual_cx).0, 90);
    wheel(visual_cx, nudge, held);
    assert_eq!(state(visual_cx).0, 100);

    // Ctrl+wheel never scrolls the page under it: at the last level nothing moves.
    visual_cx.simulate_resize(size(px(1800.0), px(400.0)));
    let page = point(px(1300.0), px(250.0));
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_app_settings(cx);
            app.set_zoom(200, cx);
        });
    });
    let row = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.debug_bounds("app-zoom")
            .expect("the zoom control")
            .origin
    };
    let before = row(visual_cx);
    wheel_at(visual_cx, page, up, held);
    assert_eq!(row(visual_cx), before);
    wheel_at(visual_cx, page, down, Modifiers::default());
    assert_ne!(row(visual_cx), before, "a plain wheel scrolls this page");

    // Over the workflow canvas the wheel belongs to the canvas.
    visual_cx.simulate_resize(size(px(1280.0), px(820.0)));
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_zoom(100, cx);
            app.global_view = GlobalView::Project;
            app.projects[0].tab = Tab::Settings;
            app.projects[0].settings_tab = SettingsTab::Workflows;
            app.projects[0].screens.workflows.open_new();
            cx.notify();
        });
        window.refresh();
    });
    wheel(visual_cx, up, Modifiers::default());
    app.read_with(visual_cx, |app, _| {
        assert!(
            app.projects[0]
                .screens
                .workflows
                .canvas_contains(point(px(600.0), px(400.0))),
            "the pointer is over the canvas"
        );
    });
    wheel(visual_cx, up, held);
    assert_eq!(state(visual_cx).0, 100);
}

fn cx_secondary(vcx: &mut VisualTestContext) -> Modifiers {
    vcx.update(|_, cx| Modifiers::secondary_key(cx))
}

/// The saved zoom applies at launch and survives a theme change, which resets the theme sizes.
#[gpui_kit::test]
fn the_saved_zoom_applies_at_launch_and_survives_a_theme_change(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("zoom-launch", flow_nodes);
    let root = seed.dir.0.clone();
    let f = factory(&fake);
    let mut registry = Registry::default();
    registry.zoom = 150;
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            registry,
            f,
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    cx.update(|cx| assert!((theme::scale(cx) - 1.5).abs() < 0.001));
    app.update(cx, |app, cx| {
        app.set_theme(ThemePreference::Light, None, cx)
    });
    cx.update(|cx| assert!((theme::scale(cx) - 1.5).abs() < 0.001));
}
