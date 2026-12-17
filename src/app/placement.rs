//! Keeps the remembered window placement current while the window moves or resizes, so a close
//! that bypasses `on_window_should_close` (the Linux title-bar button) still saves it.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// How long a burst of moves and resizes settles before the placement is written.
const SETTLE: Duration = Duration::from_millis(400);

/// The newest valid placement not written yet, shared by the bounds observer, its timer and the
/// quit hook.
#[derive(Default)]
struct Pending {
    latest: Option<WindowBounds>,
    /// The saved placement when `latest` was seen; a different one means a newer save won.
    base: Option<(Bounds<Pixels>, bool)>,
    timer_running: bool,
}

type Shared = Rc<RefCell<Pending>>;

/// A placement worth restoring has a real size; minimized windows report none.
fn usable(bounds: &WindowBounds) -> bool {
    let size = bounds.get_bounds().size;
    size.width > Pixels::ZERO && size.height > Pixels::ZERO
}

impl SaioApp {
    /// Records the window's placement as it changes and writes it after the changes settle and
    /// when the app quits. Does nothing while the remember preference is off.
    pub fn remember_window_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = Shared::default();
        let observed = pending.clone();
        let released = pending.clone();
        let moved = cx.observe_window_bounds(window, move |app, window, cx| {
            app.note_window_bounds(window, &observed, cx);
        });
        // The title-bar close on Linux removes the window without asking, then quits.
        let on_quit = cx.on_app_quit(move |app, _| {
            app.flush_window_bounds(&pending);
            async {}
        });
        // The quit hook skips an app already released, so the release flushes too.
        cx.on_release(move |app, _| app.flush_window_bounds(&released))
            .detach();
        self.hold_subscription(moved);
        self.hold_subscription(on_quit);
    }

    fn saved_stamp(&self) -> Option<(Bounds<Pixels>, bool)> {
        self.registry
            .window_bounds
            .map(|saved| (saved.bounds, saved.maximized))
    }

    fn note_window_bounds(&mut self, window: &Window, pending: &Shared, cx: &mut Context<Self>) {
        // GPUI reports minimized windows through its visibility API.
        let bounds = window.window_bounds();
        if !self.registry.remember_window || !window.is_visible() || !usable(&bounds) {
            return;
        }
        let base = self.saved_stamp();
        let mut state = pending.borrow_mut();
        state.latest = Some(bounds);
        state.base = base;
        if std::mem::replace(&mut state.timer_running, true) {
            return;
        }
        let pending = pending.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            bg.timer(SETTLE).await;
            let _ = weak.update(cx, |app, _| app.flush_window_bounds(&pending));
        })
        .detach();
    }

    fn flush_window_bounds(&mut self, pending: &Shared) {
        let mut state = pending.borrow_mut();
        state.timer_running = false;
        let Some(bounds) = state.latest.take() else {
            return;
        };
        // The close handler saves the live placement; an older pending one must not replace it.
        if self.saved_stamp() != state.base {
            return;
        }
        if self.registry.remember_window && self.registry.window_bounds != Some(bounds.into()) {
            self.registry.window_bounds = Some(bounds.into());
            self.registry.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;
    use crate::run::fake::Scripted;
    use core::prelude::v1::test;
    use gpui_kit::TestAppContext;

    /// Opens a window whose app observes its own placement and saves to `file`.
    fn window_saving_to(
        file: &Path,
        remember: bool,
        scratch: &Scratch,
        cx: &mut TestAppContext,
    ) -> (Entity<SaioApp>, VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
            bind_keys(cx);
        });
        let file = file.to_path_buf();
        let fake = Scripted::shared();
        let backend: BackendFactory =
            Arc::new(move |_: &Path| -> Arc<dyn Backend> { fake.clone() });
        let (window, visual_cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = SaioApp::empty(
                    Locale::English,
                    Registry::default().saving_to(file.clone()),
                    backend.clone(),
                    Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
                    scratch.app_db(),
                    cx,
                );
                app.set_remember_window(remember);
                app.remember_window_placement(window, cx);
                app
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        (app, visual_cx.clone())
    }

    fn resize(visual_cx: &mut VisualTestContext, width: f32) -> WindowBounds {
        visual_cx.simulate_resize(size(gpui_kit::px(width), gpui_kit::px(600.0)));
        visual_cx.update(|window, _| window.window_bounds())
    }

    #[gpui_kit::test]
    fn a_burst_of_resizes_is_written_once_with_the_latest_bounds(cx: &mut TestAppContext) {
        let scratch = Scratch::new("placement-burst");
        let file = scratch.0.join("recent.json");
        let (_app, mut visual_cx) = window_saving_to(&file, true, &scratch, cx);
        let visual_cx = &mut visual_cx;

        resize(visual_cx, 1000.0);
        let last = resize(visual_cx, 1100.0);
        assert_eq!(Registry::load_from(&file).window_bounds, None);

        visual_cx.executor().advance_clock(SETTLE);
        visual_cx.run_until_parked();
        assert_eq!(Registry::load_from(&file).window_bounds, Some(last.into()));
    }

    #[gpui_kit::test]
    fn quitting_flushes_a_placement_still_waiting_for_the_timer(cx: &mut TestAppContext) {
        let scratch = Scratch::new("placement-quit");
        let file = scratch.0.join("recent.json");
        let (_app, mut visual_cx) = window_saving_to(&file, true, &scratch, cx);

        let last = resize(&mut visual_cx, 1234.0);
        assert_eq!(Registry::load_from(&file).window_bounds, None);
        // What the Linux title-bar close ends in, without passing the close handler.
        visual_cx.cx.update(|cx| cx.shutdown());
        assert_eq!(Registry::load_from(&file).window_bounds, Some(last.into()));
    }

    #[gpui_kit::test]
    fn releasing_the_app_before_the_timer_flushes_the_placement(cx: &mut TestAppContext) {
        let scratch = Scratch::new("placement-release");
        let file = scratch.0.join("recent.json");
        let (app, mut visual_cx) = window_saving_to(&file, true, &scratch, cx);

        let last = resize(&mut visual_cx, 1234.0);
        assert_eq!(Registry::load_from(&file).window_bounds, None);
        // The last view goes first, so the weak quit hook finds nothing to flush.
        drop(app);
        visual_cx.update(|window, _| window.remove_window());
        visual_cx.run_until_parked();
        assert_eq!(Registry::load_from(&file).window_bounds, Some(last.into()));
    }

    #[gpui_kit::test]
    fn a_newer_save_is_not_overwritten_by_the_pending_placement(cx: &mut TestAppContext) {
        let scratch = Scratch::new("placement-stale");
        let file = scratch.0.join("recent.json");
        let (app, mut visual_cx) = window_saving_to(&file, true, &scratch, cx);

        resize(&mut visual_cx, 1000.0);
        // What the close handler does with the live placement.
        let fresh = WindowBounds::Windowed(Bounds::new(
            point(gpui_kit::px(10.0), gpui_kit::px(20.0)),
            size(gpui_kit::px(900.0), gpui_kit::px(700.0)),
        ));
        app.update(&mut visual_cx, |app, _| {
            app.registry.window_bounds = Some(fresh.into());
            app.registry.save();
        });
        visual_cx.cx.update(|cx| cx.shutdown());
        visual_cx.executor().advance_clock(SETTLE);
        visual_cx.run_until_parked();
        assert_eq!(Registry::load_from(&file).window_bounds, Some(fresh.into()));
    }

    #[gpui_kit::test]
    fn nothing_is_written_when_remembering_is_off_or_the_window_is_hidden(cx: &mut TestAppContext) {
        let scratch = Scratch::new("placement-off");
        let file = scratch.0.join("recent.json");
        let (_app, mut visual_cx) = window_saving_to(&file, false, &scratch, cx);
        resize(&mut visual_cx, 1000.0);
        visual_cx.executor().advance_clock(SETTLE);
        visual_cx.run_until_parked();
        assert_eq!(Registry::load_from(&file).window_bounds, None);

        let hidden = Scratch::new("placement-hidden");
        let file = hidden.0.join("recent.json");
        let (_app, mut visual_cx) = window_saving_to(&file, true, &hidden, cx);
        visual_cx.simulate_visibility_change(WindowVisibility::Hidden);
        resize(&mut visual_cx, 1000.0);
        visual_cx.executor().advance_clock(SETTLE);
        visual_cx.run_until_parked();
        assert_eq!(Registry::load_from(&file).window_bounds, None);
    }

    #[test]
    fn a_placement_without_a_size_is_not_usable() {
        let at = |w: f32, h: f32| {
            WindowBounds::Windowed(Bounds::new(
                point(gpui_kit::px(0.0), gpui_kit::px(0.0)),
                size(gpui_kit::px(w), gpui_kit::px(h)),
            ))
        };
        assert!(usable(&at(800.0, 600.0)));
        assert!(!usable(&at(0.0, 600.0)));
        assert!(!usable(&at(800.0, 0.0)));
    }
}
