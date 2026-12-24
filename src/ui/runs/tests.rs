use super::testkit::*;
use super::*;
use crate::app::SaioApp;
use crate::project::{Registry, ThemePreference};
use crate::run::fake::{Scripted, Seed, one_agent, seeded};
use crate::ui::Toasts;
use core::prelude::v1::test;

fn ctx_of<'a>(seed: &'a Seed, toasts: &'a mut Toasts) -> Ctx<'a> {
    Ctx {
        ws: &seed.ws,
        app_store: Some(&seed.app_store),
        locale: Locale::English,
        toasts,
        root: &seed.dir.0,
        runner: None,
    }
}

/// Reads the focused run, as a frame of its conversation would.
fn step(state: &mut State, cx: &mut Ctx) {
    let _ = state.refresh(cx);
}

fn seed(label: &str) -> Seed {
    let seed = seeded(label, flow_nodes);
    seed_runs(&seed.ws.store, &seed.app_store, &seed.task, &seed.flow);
    seed
}

fn init_gpui(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
}

/// Fills the start form's picks, as opening the dialog would.
fn pick_first(state: &mut State, cx: &Ctx) {
    let options = start_dialog::load_options(&cx.ws.store, cx.app_store).unwrap();
    start_dialog::keep_picks(state, &options);
}

fn fake_factory(fake: &Arc<Scripted>) -> crate::app::BackendFactory {
    let fake = fake.clone();
    Arc::new(move |_| fake.clone())
}

mod labels;
mod presentation;
mod screen;
mod scroll;
mod store;
