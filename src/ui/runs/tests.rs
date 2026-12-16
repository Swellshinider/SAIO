use super::testkit::*;
use super::*;
use crate::app::{SaioApp, Tab as AppTab};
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

/// Runs one refresh + start-form sync pass, matching what `render` executes before painting.
fn step(state: &mut State, cx: &mut Ctx) {
    let _ = state.refresh(cx);
    let data = state.data.take();
    if let Some(d) = &data {
        let _ = start_options(state, d);
    }
    state.data = data;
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

fn fake_factory(fake: &Arc<Scripted>) -> crate::app::BackendFactory {
    let fake = fake.clone();
    Arc::new(move |_| fake.clone())
}

mod labels;
mod presentation;
mod screen;
mod scroll;
mod store;
