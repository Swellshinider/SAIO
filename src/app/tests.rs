use super::*;
use crate::model::*;
use crate::project::{self, CreateRequest, tests::Scratch};
use crate::run::Command;
use crate::run::fake::{Scripted, Seed, seeded, wait};
use crate::ui::Ctx;
use crate::ui::runs::testkit::{flow_nodes, seed_runs};
use core::prelude::v1::test;
use gpui_kit::TestAppContext;
use std::sync::atomic::Ordering;

fn factory(fake: &Arc<Scripted>) -> BackendFactory {
    let fake = fake.clone();
    Arc::new(move |_| fake.clone())
}

fn init_test_app(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        bind_keys(cx);
    });
}

fn app_on(
    label: &str,
    fake: &Arc<Scripted>,
    cx: &mut TestAppContext,
) -> (Scratch, Entity<SaioApp>, String, String) {
    let Seed {
        dir,
        ws,
        task,
        flow,
        ..
    } = seeded(label, |profile| {
        let mut a = FlowNode::new("a", NodeKind::Agent);
        a.profile_id = Some(profile.into());
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec!["a".into()];
        let mut b = FlowNode::new("b", NodeKind::Agent);
        b.profile_id = Some(profile.into());
        b.depends_on = vec!["gate".into()];
        vec![a, gate, b]
    });
    let root = dir.0.clone();
    let f = factory(fake);
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(ws),
            Locale::English,
            Registry::default(),
            f,
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    (dir, app, task, flow)
}

fn first_run(app: &SaioApp) -> Option<Run> {
    let Mode::Project(ws) = &app.current()?.mode else {
        return None;
    };
    ws.store.runs().ok()?.into_iter().next()
}

fn act(app: &Entity<SaioApp>, action: ui::runs::Act, cx: &mut TestAppContext) {
    app.update(cx, |app, cx| {
        let idx = app.current_index().expect("project selected");
        let app_store = app.app_store.as_ref();
        let ProjectEntry {
            root,
            runner,
            mode: Mode::Project(ws),
            screens,
            ..
        } = &mut app.projects[idx]
        else {
            panic!("no open project");
        };
        let mut ctx = Ctx {
            ws,
            app_store,
            locale: app.locale,
            toasts: &mut app.toasts,
            root,
            runner: runner.as_ref(),
        };
        ui::runs::apply(&mut screens.runs, &mut ctx, action);
        app.tick(cx);
    });
}

fn pump_until(
    app: &Entity<SaioApp>,
    cx: &mut TestAppContext,
    what: &str,
    done: impl Fn(&SaioApp) -> bool,
) {
    wait(what, || {
        app.update(cx, |app, cx| app.tick(cx));
        cx.run_until_parked();
        app.read_with(cx, |app, _| done(app))
    });
}

mod projects;
mod render;
mod run_hosts;
mod runs;
mod sidebar_updates;
mod threads;
mod zoom;
