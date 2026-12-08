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
    seed_runs(&seed.ws.store, &seed.task, &seed.flow);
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

#[test]
fn every_status_kind_actor_and_action_has_a_label_in_every_language() {
    let mut keys = Vec::new();
    keys.extend(RUN_STATUSES.map(|s| format!("runs.status.{}", status_key(s))));
    keys.extend(NODE_STATUSES.map(|s| format!("runs.node_status.{}", node_status_key(s))));
    keys.extend(EVENT_KINDS.map(|k| format!("runs.event.{}", event_key(k))));
    keys.extend(
        [Actor::Operator, Actor::Agent, Actor::System]
            .map(|a| format!("runs.actor.{}", actor_key(a))),
    );
    keys.extend(APPROVAL_ACTIONS.map(|a| format!("runs.approval.{}", a.key())));
    keys.extend(NOTES.map(|n| format!("runs.note.{n}")));
    keys.extend(NodeKind::ALL.map(|k| format!("workflows.kind.{}", k.key())));
    for locale in Locale::ALL {
        for key in &keys {
            assert_ne!(locale.text(key), key, "{key} in {}", locale.code());
        }
    }
    let distinct: std::collections::BTreeSet<_> = EVENT_KINDS.map(event_key).into();
    assert_eq!(distinct.len(), EVENT_KINDS.len());
}

#[test]
fn every_code_a_run_can_carry_has_a_label_in_every_language() {
    for locale in Locale::ALL {
        for code in CODES {
            let key = format!("runs.code.{code}");
            assert_ne!(locale.text(&key), key, "{key} in {}", locale.code());
        }
    }
}

/// The codes the run module can put on a node or a run are all in `CODES`. The literals
/// are read from the production part of each file, next to the calls that make a failure,
/// so a new code that nobody gave a label fails here.
#[test]
fn every_failure_code_in_the_run_module_is_in_the_list() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("run");
    let markers = [
        "Err(\"",
        ".ok_or(\"",
        "|_| \"",
        ".failed(\"",
        "self.block(run, i, \"",
        "Some(\"",
        "=> Err(\"",
    ];
    let not_codes = [
        "after_stop",
        "integration",
        "push",
        "pull_request",
        "uncommitted_changes",
        "invalid_state",
        "run_active",
        "approval_decided",
        "approval_expired",
        "agent_disabled",
        "agent_message",
        "allowed_paths",
        "assistant",
        "command_execution",
        "delete_denied",
        "denied_command",
        "denied_commands",
        "denied_path",
        "denied_paths",
        "git_push",
        "git_read",
        "network_hosts",
        "no_read",
        "no_tools",
        "result",
        "secrets",
        "shell_network",
        "shell_paths",
        "shell_reads",
        "shell_writes",
        "tool_command_invalid",
        "tool_denied",
        "tool_git_forbidden",
        "tool_runs_written_code",
        "system",
    ];
    let mut unknown = Vec::new();
    for file in [
        "engine.rs",
        "backend.rs",
        "agent.rs",
        "dynamic.rs",
        "git.rs",
        "report.rs",
        "mod.rs",
    ] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        let production = text.split("#[cfg(test)]").next().unwrap();
        for line in production
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
        {
            for marker in markers {
                for part in line.split(marker).skip(1) {
                    let word: String = part
                        .chars()
                        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                        .collect();
                    let known =
                        CODES.contains(&word.as_str()) || not_codes.contains(&word.as_str());
                    let whole = part[word.len()..].starts_with('"');
                    if whole && !known && !word.is_empty() {
                        unknown.push(format!("{file}: {word}"));
                    }
                }
            }
        }
    }
    unknown.sort();
    unknown.dedup();
    assert!(unknown.is_empty(), "codes without a label: {unknown:#?}");
}

#[test]
fn unknown_codes_show_as_they_are() {
    for locale in Locale::ALL {
        assert_eq!(
            lookup(locale, "runs.code", "from_the_future"),
            "from_the_future"
        );
        assert_eq!(lookup(locale, "runs.code", ""), "");
        assert_eq!(lookup(locale, "runs.status", "paused"), "paused");
        for kind in EVENT_KINDS {
            for detail in ["zz_new", "", "99999999999999", "-3", "a b"] {
                let _ = event_detail(locale, kind, detail);
            }
        }
        assert_eq!(
            event_detail(locale, EventKind::NodeFailed, "zz_new"),
            "zz_new"
        );
        assert_eq!(
            event_detail(locale, EventKind::Drift, "elsewhere"),
            "elsewhere"
        );
        assert_ne!(event_detail(locale, EventKind::NodeRetried, "2"), "2");
        assert_ne!(event_detail(locale, EventKind::Rework, "1"), "1");
        assert_ne!(event_detail(locale, EventKind::NodeFailed, "0"), "0");
        assert_eq!(event_detail(locale, EventKind::Warning, "5"), "5");
        assert_ne!(
            event_detail(locale, EventKind::ApprovalRequested, "gate"),
            "gate"
        );
    }
}

#[test]
fn actions_are_enabled_only_where_the_engine_accepts_them() {
    let s = seed("runs-actions");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    let pending = |run: &Run| Approval {
        id: "ap-x".into(),
        run_id: run.id.clone(),
        node_id: None,
        action: ApprovalAction::Gate,
        branch: None,
        status: ApprovalStatus::Pending,
        requested_at: String::new(),
        expires_at: None,
        decided_at: None,
        decided_by: None,
    };
    for status in RUN_STATUSES {
        run.status = status;
        run.nodes[0].status = NodeStatus::Blocked;
        run.nodes[1].status = NodeStatus::Blocked;
        let live = matches!(status, RunStatus::Running | RunStatus::AwaitingApproval);
        let open = live || matches!(status, RunStatus::Queued | RunStatus::Interrupted);
        assert_eq!(can_cancel(&run), open, "{status:?}");
        assert_eq!(can_resume(&run, false), status == RunStatus::Interrupted);
        assert!(!can_resume(&run, true), "another run is active");
        assert_eq!(can_decide(&run, &pending(&run)), live);
        let mut decided = pending(&run);
        decided.status = ApprovalStatus::Approved;
        assert!(!can_decide(&run, &decided), "an approval is decided once");
        assert_eq!(can_retry(&run, "a"), live);
        assert_eq!(can_retry(&run, "b"), live);
        assert!(
            !can_skip(&run, "a"),
            "only await_decision steps can be skipped"
        );
        assert_eq!(can_skip(&run, "b"), live);
        run.nodes[0].failure = Some("limit_exceeded".into());
        run.nodes[0].agent_instances = vec![AgentInstance::default()];
        assert!(!can_extend(&run, "a"), "no work was kept");
        run.nodes[0].agent_instances[0].stopped_at_limit = true;
        assert_eq!(can_extend(&run, "a"), live);
        run.nodes[0].failure = Some("timeout".into());
        assert!(!can_extend(&run, "a"));
        run.nodes[1].status = NodeStatus::Failed;
        assert!(!can_retry(&run, "b") && !can_skip(&run, "b"));
        assert!(!can_retry(&run, "nope") && !can_skip(&run, "nope"));
    }
}

#[test]
fn only_workflows_that_can_start_are_offered() {
    let s = seed("runs-startable");
    let store = &s.ws.store;
    let (ok, hidden) = startable_flows(store).unwrap();
    assert_eq!((ok.len(), hidden.len()), (1, 0));

    let mut dynamic = FlowNode::new("fan", NodeKind::DynamicFanout);
    dynamic.depends_on = vec!["a".into()];
    let mut all = flow_nodes(&s.profile);
    all.push(dynamic);
    let mut input = FlowInput::from_definition(&ok[0]);
    input.name = "Dynamic".into();
    input.nodes = all;
    let made = store.create_flow(input).unwrap();
    let agents = store.agents().unwrap();
    let refusal = start_refusal(&made, &agents).unwrap();
    assert_eq!(refusal.key, "runs.refusal.rule.fanout_source");
    assert_eq!(refusal.node, "fan");
    for locale in Locale::ALL {
        let text = refusal.text(locale);
        assert!(
            text.contains("fan") && text.contains("PlanReport.v1"),
            "{text}"
        );
        assert!(!text.contains("{node}"));
    }
    assert_eq!(start_refusal(&ok[0], &agents), None);
    let (ok, hidden) = startable_flows(store).unwrap();
    assert_eq!((ok.len(), hidden.len()), (1, 1));

    let mut broken = ok[0].clone();
    broken.settings.max_concurrency = 0;
    assert_eq!(
        start_refusal(&broken, &agents).map(|r| r.key).as_deref(),
        Some("runs.refusal.flow_invalid")
    );

    let done = Task {
        status: TaskStatus::Done,
        ..store.tasks().unwrap().remove(0)
    };
    assert!(!startable(&done));
    assert!(startable(&Task {
        status: TaskStatus::Blocked,
        ..done
    }));
}

#[test]
fn durations_money_and_times_read_well() {
    assert_eq!(duration(0), "0s");
    assert_eq!(duration(59), "59s");
    assert_eq!(duration(125), "2m 05s");
    assert_eq!(duration(3 * 3600 + 7 * 60 + 9), "3h 07m");
    assert_eq!(money(0.0), "$0.00");
    assert_eq!(money(12.345), "$12.35");
    assert_eq!(minute("2026-05-01T12:30:45Z"), "2026-05-01 12:30");
    assert_eq!(clock("2026-05-01T12:30:45Z"), "12:30:45");
    assert_eq!(clock("x"), "x");
}

#[test]
fn the_cost_limit_is_the_lower_of_the_project_and_the_flow() {
    let s = seed("runs-limit");
    let mut run = s.ws.store.run("run-seed0").unwrap();
    run.budget.max_cost_per_task = 10.0;
    run.flow.settings.budget_usd = 25.0;
    assert_eq!(cost_limit(&run), 10.0);
    run.flow.settings.budget_usd = 4.0;
    assert_eq!(cost_limit(&run), 4.0);
    assert!(!cost_unreported(&run));
    run.profiles[0].model_policy.provider = "codex".into();
    assert!(cost_unreported(&run));
}

#[test]
fn the_step_for_the_log_follows_what_needs_attention() {
    let s = seed("runs-default-node");
    let mut run = s.ws.store.run("run-seed0").unwrap();
    for node in &mut run.nodes {
        node.status = NodeStatus::Pending;
    }
    assert_eq!(default_node(&run), None);
    run.nodes[1].status = NodeStatus::Blocked;
    assert_eq!(default_node(&run).as_deref(), Some("b"));
    run.nodes[0].status = NodeStatus::Running;
    assert_eq!(default_node(&run).as_deref(), Some("a"));
}

#[gpui_kit::test]
fn every_status_renders_in_every_language_and_both_themes(cx: &mut TestAppContext) {
    init_gpui(cx);
    let s = seed("runs-render");
    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            for i in 0..RUN_STATUSES.len() {
                for tab in Tab::ALL {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.set_theme(pref, Some(window), cx);
                            app.locale = locale;
                            app.projects[0].tab = AppTab::Runs;
                            let r = &mut app.projects[0].screens.runs;
                            r.selected = Some(format!("run-seed{i}"));
                            r.stale = true;
                            r.node = None;
                            r.confirm_cancel = i % 2 == 0;
                            r.problem = Some("error.run_active".into());
                            r.start_open = i % 3 == 0;
                            r.tab = tab;
                            cx.notify();
                        });
                    });
                    visual_cx.run_until_parked();
                }
            }
        }
    }
    app.read_with(visual_cx, |app, _| {
        assert!(app.toasts.is_empty(), "nothing failed while drawing");
    });
}

#[gpui_kit::test]
fn an_empty_project_shows_the_empty_state(cx: &mut TestAppContext) {
    init_gpui(cx);
    let dir = crate::project::tests::Scratch::new("runs-empty");
    let ws = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let fake = Scripted::shared();
    let root = dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    for locale in Locale::ALL {
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.locale = locale;
                app.projects[0].tab = AppTab::Runs;
                app.projects[0].screens.runs.stale = true;
                cx.notify();
            });
        });
        visual_cx.run_until_parked();
    }
    app.read_with(visual_cx, |app, _| {
        let data = app.projects[0].screens.runs.data.as_ref().unwrap();
        assert!(data.runs.is_empty() && data.shown.is_none() && data.flows.is_empty());
        assert!(app.toasts.is_empty());
    });
}

#[test]
fn the_newest_run_opens_first_and_a_pick_is_remembered() {
    let s = seed("runs-pick");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), RUN_STATUSES.len());
    assert_eq!(data.runs[0].id, "run-seed6");
    assert_eq!(data.shown_id(), Some("run-seed6"));
    assert_eq!(data.events.len(), EVENT_KINDS.len());

    apply(&mut state, &mut cx, Act::Select("run-seed2".into()));
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.shown_id(), Some("run-seed2"));
    assert_eq!(data.approvals.len(), APPROVAL_ACTIONS.len());
    apply(&mut state, &mut cx, Act::Select("run-gone".into()));
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed6"));
}

#[test]
fn a_change_is_read_at_once_and_the_run_it_started_opens() {
    let s = seed("runs-changed");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    for id in ["run-seed0", "run-seed1", "run-seed2"] {
        let mut run = cx.ws.store.run(id).unwrap();
        run.status = RunStatus::Succeeded;
        cx.ws.store.save_run(&run).unwrap();
    }
    step(&mut state, &mut cx);
    let before = state.data.as_ref().unwrap().runs.len();

    let mut run = cx.ws.store.run("run-seed0").unwrap();
    run.id = "run-new".into();
    cx.ws.store.save_run(&run).unwrap();
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().runs.len(), before);

    state.follow_next();
    state.changed("run-new");
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), before + 1);
    assert_eq!(data.shown_id(), Some("run-new"));
    state.changed("run-seed1");
    assert_eq!(state.selected.as_deref(), Some("run-new"));
}

#[test]
fn the_screen_without_a_runner_reports_instead_of_acting() {
    let s = seed("runs-no-runner");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    {
        let mut cx = ctx_of(&s, &mut toasts);
        step(&mut state, &mut cx);
        apply(
            &mut state,
            &mut cx,
            Act::Send(Command::Cancel("run-seed1".into())),
        );
        apply(&mut state, &mut cx, Act::Start);
        assert!(state.has_problem("invalid_state"));
        apply(&mut state, &mut cx, Act::Dismiss);
        assert_eq!(state.problem, None);
        apply(&mut state, &mut cx, Act::AskCancel);
        assert!(state.confirm_cancel);
        apply(&mut state, &mut cx, Act::KeepRun);
        assert!(!state.confirm_cancel);
    }
    assert!(!toasts.is_empty());
}

#[test]
fn the_log_of_a_step_is_read_from_the_run_folder() {
    let s = seed("runs-log");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a-0-0.jsonl"), "{\"n\":1}\n{\"n\":2}\n{\"n\":").unwrap();
    std::fs::write(dir.join("a-1-0.jsonl"), "second\n").unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        node: Some("a".into()),
        ..State::default()
    };
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_eq!(data.node.as_deref(), Some("a"));
    assert_eq!(data.log.files.len(), 2);
    assert_eq!(data.log.tail.as_ref().unwrap().lines, ["second"]);
    state.log_file = Some(LogFile {
        round: 0,
        instance: 0,
    });
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_eq!(data.log.tail.unwrap().lines, ["{\"n\":1}", "{\"n\":2}"]);

    state.node = Some("join".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert!(data.log.files.is_empty() && data.log.tail.is_none());
    state.node = Some("elsewhere".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_ne!(data.node.as_deref(), Some("elsewhere"));
}

#[test]
fn the_start_form_picks_the_first_task_and_workflow() {
    let fake = Scripted::shared();
    let s = seeded("runs-form", one_agent);
    let runner =
        crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), &s.app_db, fake).unwrap();
    let mut toasts = Toasts::default();
    let mut state = State::default();
    let mut cx = Ctx {
        ws: &s.ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);
    assert_eq!(state.task.as_deref(), Some(s.task.as_str()));
    assert_eq!(state.flow.as_deref(), Some(s.flow.as_str()));
    assert_eq!(pick(&Some("b".into()), &[("a".into(), "A".into())]), 0);
}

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

    let flow = store.flow(&s.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["a".into()];
    input.nodes.push(fan);
    store.save_flow(&s.flow, input).unwrap();
    step(&mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);
    state.entered();
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!((data.flows.len(), data.hidden_flows), (0, 1));

    let mut input = FlowInput::from_definition(&store.flow(&s.flow).unwrap());
    input.nodes.pop();
    store.save_flow(&s.flow, input).unwrap();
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
    let fake = Scripted::shared();
    let runner =
        crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), &s.app_db, fake.clone())
            .unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = Ctx {
        ws: &s.ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    step(&mut state, &mut cx);
    assert_eq!(check_start(store, &s.task, &s.flow), None);

    let flow = store.flow(&s.flow).unwrap();
    store.remove(FLOW, &s.flow).unwrap();
    apply(&mut state, &mut cx, Act::Start);
    assert!(state.problem.as_deref() == Some("runs.refusal.flow_gone"));
    assert!(!runner.starting(), "nothing was started");
    assert!(!fake.git.entered.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(cx.toasts.len(), 1);
    step(&mut state, &mut cx);
    assert!(state.data.as_ref().unwrap().flows.is_empty());

    store.put(FLOW, &s.flow, &flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    input.settings.max_concurrency = 0;
    assert_eq!(check_start(store, &s.task, &s.flow), None);
    let mut broken = flow.clone();
    broken.settings = input.settings;
    store.put(FLOW, &s.flow, &broken).unwrap();
    assert_eq!(
        check_start(store, &s.task, &s.flow)
            .map(|r| r.key)
            .as_deref(),
        Some("runs.refusal.flow_invalid")
    );
    store.put(FLOW, &s.flow, &flow).unwrap();
    store.set_task_status(&s.task, TaskStatus::Done).unwrap();
    assert_eq!(
        check_start(store, &s.task, &s.flow)
            .map(|r| r.key)
            .as_deref(),
        Some("runs.task.done")
    );
    store.delete_task(&s.task).unwrap();
    assert_eq!(
        check_start(store, &s.task, &s.flow)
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

// ---- Logs & agent transcript --------------------------------------------------------------

#[test]
fn the_log_tail_its_chooser_and_its_cut_notice_are_clean_and_bounded() {
    let s = seed("runs-log-render");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let mut long = String::new();
    for i in 0..(crate::run::logs::TAIL_LINES * 3) {
        long.push_str(&format!("{{\"n\":{i},\"text\":\"line {i}\"}}\n"));
    }
    std::fs::write(dir.join("a-0-0.jsonl"), long).unwrap();
    std::fs::write(dir.join("a-1-0.jsonl"), "a\u{202e}b\nsecond instance\n").unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        tab: Tab::Log,
        node: Some("a".into()),
        log_file: Some(LogFile {
            round: 0,
            instance: 0,
        }),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.log.files.len(), 2);
    let tail = data.log.tail.as_ref().unwrap();
    assert!(tail.cut && tail.lines.len() == crate::run::logs::TAIL_LINES);

    state.node = Some("a".into());
    state.log_file = None;
    state.stale = true;
    step(&mut state, &mut cx);
    let second = state.data.as_ref().unwrap().log.tail.as_ref().unwrap();
    assert_eq!(second.lines, ["ab", "second instance"]);
    assert!(toasts.is_empty());
    for locale in Locale::ALL {
        for key in [
            "runs.log.cut",
            "runs.log.file",
            "runs.list.count",
            "runs.list.older",
        ] {
            assert_ne!(locale.text(key), key);
        }
    }
}

#[test]
fn the_agent_tab_parses_chat_and_choosing_a_step_switches_to_agent() {
    let s = seed("runs-agent-render");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"type":"system","subtype":"init","model":"m-1"}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"plan"},{"type":"text","text":"Reading."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"fn main() {}"}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_01X","name":"Read","input":{"file_path":"b.rs"}}]}}"#,
        r#"{"saio":"text","cut":true,"text":"{\"type\":\"user\",\"message\":{\"content\":[{\"tool_use_id\":\"toolu_01X\",\"type\":\"tool_result\",\"content\":\"280\\t Self::Cre"}"#,
        r#"{"type":"result","subtype":"success","num_turns":2,"total_cost_usd":0.25}"#,
    ];
    std::fs::write(dir.join("a-0-0.jsonl"), lines.join("\n") + "\n").unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        tab: Tab::Agent,
        node: Some("a".into()),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    let chat = &state.data.as_ref().unwrap().log.chat;
    assert!(matches!(chat[0], Entry::Started { .. }));
    assert_eq!(chat[1], Entry::Thinking("plan".into()));
    assert_eq!(chat[2], Entry::Text("Reading.".into()));
    assert!(matches!(&chat[3], Entry::Tool(t) if t.state == ToolState::Done));
    assert!(matches!(&chat[4], Entry::Tool(t) if t.state == ToolState::Running));
    assert!(matches!(&chat[5], Entry::Tool(t) if t.state == ToolState::Done));
    assert_eq!(chat[6], Entry::Cut);
    assert!(matches!(chat[7], Entry::Finished { failed: false, .. }));
    assert!(!chat.iter().any(|e| matches!(e, Entry::Raw(_))));
    assert!(cx.toasts.is_empty());

    state.tab = Tab::Log;
    apply(&mut state, &mut cx, Act::Node("a".into()));
    assert_eq!(state.tab, Tab::Agent);
}

#[test]
fn resume_waits_while_another_run_is_active_or_a_start_is_preparing() {
    let s = seed("runs-resume-wait");
    let run = s.ws.store.run("run-seed3").unwrap();
    assert_eq!(run.status, RunStatus::Interrupted);
    for (active, starting, waits) in [
        (None, false, false),
        (Some("run-seed3"), false, false),
        (Some("run-seed1"), false, true),
        (None, true, true),
    ] {
        let others = other_active(active, &run, starting);
        assert_eq!(others, waits, "{active:?} {starting}");
        assert_eq!(can_resume(&run, others), !waits);
    }
}

// ---- Dynamic steps & presentation invariants ----------------------------------------------

#[test]
fn a_dynamic_workflow_can_start_once_its_steps_are_wired() {
    use crate::store::tests::agent_input;
    let s = seed("runs-dynamic-start");
    let store = &s.ws.store;
    let mut input = agent_input("Pia Planner", "planner");
    input.output_schema = crate::run::report::PLAN.into();
    let planner = store.create_agent(input).unwrap().id;
    let mut plan = FlowNode::new("plan", NodeKind::Agent);
    plan.profile_id = Some(planner);
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["plan".into()];
    let mut each = FlowNode::new("each", NodeKind::Agent);
    each.profile_id = Some(s.profile.clone());
    each.depends_on = vec!["fan".into()];
    each.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 2,
        concurrency_cap: 2,
    };
    let make = |nodes: Vec<FlowNode>| {
        store
            .create_flow(FlowInput {
                name: format!("Dynamic {}", nodes.len()),
                description: String::new(),
                nodes,
                rework_edges: vec![],
                settings: FlowSettings::default(),
            })
            .unwrap()
    };
    let wired = make(vec![plan.clone(), fan.clone(), each.clone()]);
    let agents = store.agents().unwrap();
    assert_eq!(start_refusal(&wired, &agents), None);
    assert_eq!(check_start(store, &s.task, &wired.id), None);

    each.depends_on = vec!["plan".into()];
    let unwired = make(vec![plan, each]);
    let refusal = start_refusal(&unwired, &agents).unwrap();
    assert_eq!(
        (refusal.key.as_str(), refusal.node.as_str()),
        ("runs.refusal.rule.per_item_fanout", "each")
    );
    assert_eq!(check_start(store, &s.task, &unwired.id), Some(refusal));
    let (offered, hidden) = startable_flows(store).unwrap();
    assert!(offered.iter().any(|f| f.id == wired.id));
    assert!(!offered.iter().any(|f| f.id == unwired.id));
    assert!(hidden.iter().any(|(name, _)| *name == unwired.name));
}

#[test]
fn header_meta_and_failures_are_cleaned_and_bounded() {
    let s = seed("runs-header-failures");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.task.title = format!("A very long task title {}", "word ".repeat(120));
    run.base_commit = "0123456789abcdef".into();
    for (i, node) in run.nodes.iter_mut().enumerate() {
        node.status = NodeStatus::Blocked;
        node.failure = Some(if i == 0 {
            "from_the_future\u{1b}[31m".into()
        } else {
            "tests_failed".into()
        });
    }
    for locale in Locale::ALL {
        let meta = header_meta_text(locale, &run);
        assert!(meta.contains("0123456789"));
        assert!(!meta.contains("abcdef"));

        let (notices, more) = header_failure_notices(locale, &run);
        assert_eq!(notices.len(), FAILURE_NOTICES);
        let cause = locale.text("runs.code.tests_failed");
        assert_eq!(
            notices[0],
            locale.format(
                "runs.failure.node",
                &[("node", "a"), ("cause", "from_the_future")]
            )
        );
        assert!(!notices[0].contains('\u{1b}'));
        assert_eq!(
            notices[1],
            locale.format("runs.failure.node", &[("node", "b"), ("cause", cause)])
        );
        assert_eq!(
            notices[2],
            locale.format("runs.failure.node", &[("node", "gate"), ("cause", cause)])
        );
        assert_eq!(
            more.as_deref(),
            Some(
                locale
                    .format("runs.failure.more", &[("count", "1")])
                    .as_str()
            )
        );
    }
}

#[test]
fn the_plan_items_the_decisions_and_the_skipped_steps_are_cleaned_and_bounded() {
    let s = seed("runs-dynamic-render");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    let item = |n: usize| WorkItem {
        title: format!(
            "Item {n} \u{202e}reversed\u{1b}[31m {}END",
            "long ".repeat(80)
        ),
        description: "text".into(),
        paths: vec!["src/a.rs".into()],
    };
    run.nodes[0].items = (0..MAX_PLAN_ITEMS).map(item).collect();
    run.nodes[1].decision = Some(NodeDecision {
        choice: "small".into(),
        count: Some(3),
    });
    run.nodes[2].decision = Some(NodeDecision {
        choice: "big".into(),
        count: None,
    });
    run.nodes[3].skip_reason = Some("not_chosen".into());
    run.nodes[3].status = NodeStatus::Skipped;

    for locale in Locale::ALL {
        let steps = build_dynamic_steps(locale, &run);
        assert_eq!(steps.len(), 4);
        assert_eq!(
            steps[0].items_header.as_deref(),
            Some(
                locale
                    .format("runs.dynamic.items", &[("count", "16")])
                    .as_str()
            )
        );
        assert_eq!(steps[0].items.len(), SHOWN_ITEMS);
        for (n, text) in steps[0].items.iter().enumerate() {
            assert!(text.starts_with(&format!("{}. Item {n} ", n + 1)));
            assert!(!text.contains('\u{202e}'));
            assert!(!text.contains('\u{1b}'));
            assert!(!text.contains("[31m"));
            assert!(!text.contains("END"));
            assert!(text.contains("reversed long"));
        }
        assert_eq!(
            steps[0].more_items.as_deref(),
            Some(
                locale
                    .format("runs.dynamic.more", &[("count", "8")])
                    .as_str()
            )
        );
        assert_eq!(
            steps[1].decision.as_deref(),
            Some(
                locale
                    .format(
                        "runs.dynamic.decision_count",
                        &[("choice", "small"), ("count", "3")]
                    )
                    .as_str()
            )
        );
        assert_eq!(
            steps[2].decision.as_deref(),
            Some(
                locale
                    .format("runs.dynamic.decision", &[("choice", "big")])
                    .as_str()
            )
        );
        assert_eq!(
            steps[3].skipped.as_deref(),
            Some(
                locale
                    .format(
                        "runs.dynamic.skipped",
                        &[("reason", locale.text("runs.code.not_chosen"))]
                    )
                    .as_str()
            )
        );
    }
}

#[test]
fn a_workflow_that_cannot_start_records_the_step_and_reason() {
    let s = seed("runs-hidden-why");
    let store = &s.ws.store;
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["a".into()];
    let mut nodes = flow_nodes(&s.profile);
    nodes.push(fan);
    store
        .create_flow(FlowInput {
            name: "Needs a planner".into(),
            description: String::new(),
            nodes,
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.hidden_flows, 1);
    let (name, refusal) = &data.hidden_reasons[0];
    assert_eq!(name, "Needs a planner");
    assert_eq!(refusal.key, "runs.refusal.rule.fanout_source");
    assert_eq!(refusal.node, "fan");
    for locale in Locale::ALL {
        let line = locale.format(
            "runs.start.hidden_why",
            &[("flow", name), ("why", &refusal.text(locale))],
        );
        assert!(line.contains("Needs a planner") && line.contains("fan"));
    }
}

fn make_approval(run_id: &str, action: ApprovalAction, node: &str) -> Approval {
    Approval {
        id: "ap-only".into(),
        run_id: run_id.into(),
        node_id: Some(node.into()),
        action,
        branch: Some("saio/x".into()),
        status: ApprovalStatus::Pending,
        requested_at: "2026-05-03T10:00:00Z".into(),
        expires_at: None,
        decided_at: None,
        decided_by: None,
    }
}

fn plan_json(summary: &str, title: &str) -> String {
    serde_json::json!({
        "version": "PlanReport.v1",
        "summary": summary,
        "items": [{"title": title, "description": "d", "paths": []}]
    })
    .to_string()
}

#[test]
fn approval_plan_is_sanitized_bounded_and_preserves_transitive_and_multi_reports() {
    let s = seed("runs-plan-approval");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    let plan = serde_json::json!({
        "version": "PlanReport.v1",
        "summary": "Do the work in two steps",
        "items": [
            {
                "title": "First \u{202e}reversed\u{1b}[31m item",
                "description": "small",
                "paths": ["src/a.rs", "src/b\u{1b}[0m.rs"]
            },
            {
                "title": format!("T{}END", "w".repeat(400)),
                "description": format!("{}TAILEND", "d".repeat(5000)),
                "paths": []
            }
        ]
    });
    run.nodes[1].reports = vec![plan.to_string()];
    let ap = make_approval(&run.id, ApprovalAction::Gate, "gate");
    for locale in Locale::ALL {
        let view = build_approval_subject(locale, &run, &ap);
        assert_eq!(view.blocks.len(), 1);
        let ApprovalBlock::Plan { summary, items, .. } = &view.blocks[0] else {
            panic!("expected plan block");
        };
        assert_eq!(summary.as_deref(), Some("Do the work in two steps"));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "1. First reversed item");
        assert!(
            items[0]
                .paths_line
                .as_deref()
                .is_some_and(|p| p.contains("src/a.rs, src/b.rs") && !p.contains('\u{1b}'))
        );
        assert!(items[1].title.chars().count() <= SHOWN_TITLE);
        assert!(!items[1].title.contains("END"));
        assert!(!items[1].description.contains("TAILEND"));
        assert!(items[1].description.chars().count() <= SHOWN_DESCRIPTION);
        assert!(items[1].cut_note.is_some());
    }

    // Fan-out recorded items.
    run.nodes[1].reports.clear();
    run.nodes[1].items = vec![WorkItem {
        title: "Fan-out item".into(),
        description: "x".into(),
        paths: vec![],
    }];
    let view = build_approval_subject(Locale::English, &run, &ap);
    assert!(matches!(
        &view.blocks[0],
        ApprovalBlock::Plan { items, .. } if items[0].title == "1. Fan-out item"
    ));

    // Transitive ancestor plan through an empty gate.
    run.nodes[1].items.clear();
    run.nodes[1].reports = vec![plan_json("Behind the gate", "Transitive item")];
    let join_ap = make_approval(&run.id, ApprovalAction::StartNode, "join");
    let view = build_approval_subject(Locale::English, &run, &join_ap);
    assert!(view.no_output.is_none());
    assert!(matches!(
        &view.blocks[0],
        ApprovalBlock::Plan { summary: Some(s), items, .. }
            if s == "Behind the gate" && items[0].title == "1. Transitive item"
    ));

    // Multiple instance reports.
    run.nodes[1].reports = vec![
        plan_json("First plan", "One"),
        plan_json("Second plan", "Two"),
    ];
    let view = build_approval_subject(Locale::English, &run, &ap);
    assert_eq!(view.blocks.len(), 2);
}

#[test]
fn a_long_description_is_cleaned_and_cut_with_a_note() {
    let long = format!("a\u{1b}[31mb\u{202e}\n{}", "x".repeat(5000));
    let (text, cut) = bounded_description(&long);
    assert!(cut && text.starts_with("ab\n") && text.chars().count() <= SHOWN_DESCRIPTION);
    assert_eq!(bounded_description("short"), ("short".to_owned(), false));
    for locale in Locale::ALL {
        assert_ne!(locale.text("runs.text.cut"), "runs.text.cut");
    }
}

#[test]
fn what_else_waits_for_an_approval_shows_what_it_asks_and_what_was_spent() {
    let s = seed("runs-approval-subjects");
    let run = s.ws.store.run("run-seed2").unwrap();
    let spent = format!(
        "Cost so far: {} of {}",
        money(run.totals.cost_usd),
        money(cost_limit(&run))
    );
    for (action, node) in [
        (ApprovalAction::OpenPullRequest, "gate"),
        (ApprovalAction::Push, "gate"),
        (ApprovalAction::Budget, "gate"),
        (ApprovalAction::StartNode, "b"),
        (ApprovalAction::Gate, "gate"),
        (ApprovalAction::StartNode, "a"),
    ] {
        let ap = make_approval(&run.id, action, node);
        let view = build_approval_subject(Locale::English, &run, &ap);
        let waits = matches!(action, ApprovalAction::StartNode | ApprovalAction::Gate);
        assert_eq!(
            view.budget_used.as_deref() == Some(spent.as_str()),
            !waits,
            "{action:?}"
        );
        assert_eq!(
            view.pr_title.is_some(),
            action == ApprovalAction::OpenPullRequest
        );
        assert_eq!(
            view.step_line.is_some(),
            action == ApprovalAction::StartNode
        );
        assert_eq!(
            view.no_output.is_some(),
            waits && node != "a",
            "{action:?} {node}"
        );
    }
}

#[test]
fn a_report_that_is_not_a_plan_is_folded_and_a_blank_one_is_not_a_plan_to_review() {
    let s = seed("runs-approval-raw");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    let worker = r#"{"version":"WorkerReport.v1","summary":"done","changed_paths":[]}"#;
    let state = State::default();
    for (report, raw) in [
        (worker, true),
        ("not json at all", true),
        ("{\"version\":\"PlanReport.v1\"}", true),
        ("   ", false),
    ] {
        run.nodes[1].reports = vec![report.into()];
        let ap = make_approval(&run.id, ApprovalAction::Gate, "gate");
        for locale in Locale::ALL {
            let view = build_approval_subject(locale, &run, &ap);
            assert_eq!(view.no_output.is_some(), !raw, "{report:?}");
            if raw {
                let ApprovalBlock::RawReport {
                    fold_key,
                    raw_label,
                    ..
                } = &view.blocks[0]
                else {
                    panic!("expected raw report block for {report:?}");
                };
                assert_eq!(raw_label, locale.text("runs.approvals.raw"));
                assert!(!state.fold_open(fold_key, false), "folded by default");
            }
        }
    }
}

#[test]
fn a_test_step_parses_results_and_says_none_only_once_finished() {
    let s = seed("runs-test-failure");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.flow.nodes[0].kind = NodeKind::TestPipeline;
    run.flow.nodes[0].profile_id = None;
    let result =
        |command: &str, code: i32, passed: bool, output: &str| crate::run::report::CommandResult {
            command: command.into(),
            exit_code: Some(code),
            passed,
            output: output.into(),
        };
    let report = TestReport::new(
        vec![
            result("cargo build", 0, true, "built"),
            result(
                "cargo test",
                101,
                false,
                "error[E0425]: cannot find value\n\u{1b}[31mred",
            ),
        ],
        2,
    );
    let raw = serde_json::to_string(&report).unwrap();
    let mut state = State::default();
    let parsed = state.parsed_test_report(&raw);
    let rep = parsed.as_ref().as_ref().expect("valid TestReport");
    assert_eq!(rep.results.len(), 2);
    assert_eq!(rep.not_run, 2);
    let cleaned: Vec<String> = rep.results[1].output.lines().map(logs::plain).collect();
    assert_eq!(cleaned, ["error[E0425]: cannot find value", "red"]);

    for (status, none) in [
        (NodeStatus::Succeeded, true),
        (NodeStatus::Failed, true),
        (NodeStatus::Blocked, true),
        (NodeStatus::Running, false),
        (NodeStatus::Pending, false),
    ] {
        run.nodes[0].status = status;
        assert_eq!(test_step_finished(&run.nodes[0]), none, "{status:?}");
    }
}

#[test]
fn a_failed_agent_step_parses_client_error_message() {
    let s = seed("runs-agent-failure");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"type":"system","subtype":"init","model":"m-1"}"#,
        r#"{"type":"result","subtype":"success","is_error":true,"result":"Credit balance is too low"}"#,
    ];
    std::fs::write(dir.join("a-0-0.jsonl"), lines.join("\n") + "\n").unwrap();
    let state = State {
        selected: Some("run-seed1".into()),
        node: Some("a".into()),
        ..State::default()
    };
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert!(data.log.chat.iter().any(|entry| matches!(
        entry,
        Entry::Finished {
            failed: true,
            message: Some(msg),
            ..
        } if msg.contains("Credit balance is too low")
    )));
}

#[test]
fn an_answer_that_could_not_be_sent_keeps_its_draft() {
    let s = seed("runs-answer");
    let mut state = State::default();
    let target = QuestionTarget {
        instance: 0,
        round: 1,
        question: 1,
    };
    state
        .answers
        .insert(("run-seed2".into(), "a".into(), target), "Postgres".into());
    state
        .answers
        .insert(("run-seed2".into(), "b".into(), target), "Other".into());
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    let answer = Command::Answer {
        run: "run-seed2".into(),
        node: "a".into(),
        target,
        text: "Postgres".into(),
    };
    apply(&mut state, &mut cx, Act::Send(answer));
    assert!(!toasts.is_empty());
    assert_eq!(state.answers.len(), 2);
}

#[test]
fn dismiss_overlay_closes_start_dialog_then_cancel_confirmation() {
    let mut state = State {
        start_open: true,
        confirm_cancel: true,
        ..State::default()
    };
    assert!(state.dismiss_overlay());
    assert!(!state.start_open && state.confirm_cancel);
    assert!(state.dismiss_overlay());
    assert!(!state.confirm_cancel);
    assert!(!state.dismiss_overlay());
}

#[test]
fn fold_state_is_pruned_for_runs_outside_the_loaded_window() {
    let s = seed("runs-folds-prune");
    let mut state = State::default();
    state
        .folds
        .insert("run:run-seed6:chat:a:0:0:0".into(), true);
    state
        .folds
        .insert("run:run-vanished:chat:a:0:0:0".into(), true);
    let mut toasts = Toasts::default();
    let mut cx = ctx_of(&s, &mut toasts);
    step(&mut state, &mut cx);
    assert!(state.folds.contains_key("run:run-seed6:chat:a:0:0:0"));
    assert!(!state.folds.contains_key("run:run-vanished:chat:a:0:0:0"));
}

#[gpui_kit::test]
fn switching_runs_prunes_answer_and_extend_inputs(cx: &mut TestAppContext) {
    init_gpui(cx);
    let s = seed("runs-inputs-prune");
    // Give run-seed1 an active question AND a limit_exceeded extendable node.
    let mut r1 = s.ws.store.run("run-seed1").unwrap();
    r1.nodes[0].status = NodeStatus::AwaitingAnswer;
    r1.nodes[0].agent_instances = vec![AgentInstance {
        status: InstanceStatus::AwaitingAnswer,
        question: Some("Which port?".into()),
        question_id: 1,
        ..AgentInstance::default()
    }];
    r1.nodes[1].status = NodeStatus::Blocked;
    r1.nodes[1].failure = Some("limit_exceeded".into());
    r1.nodes[1].agent_instances = vec![AgentInstance {
        stopped_at_limit: true,
        ..AgentInstance::default()
    }];
    s.ws.store.save_run(&r1).unwrap();

    let fake = Scripted::shared();
    let root = s.dir.0.clone();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(s.ws),
                Locale::English,
                Registry::default(),
                fake_factory(&fake),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // Open run-seed1 -> creates answer_inputs and extend_inputs (with owned Subscriptions).
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].tab = AppTab::Runs;
            app.projects[0].screens.runs.selected = Some("run-seed1".into());
            app.projects[0].screens.runs.stale = true;
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        let r = &app.projects[0].screens.runs;
        assert_eq!(r.answer_inputs.len(), 1);
        assert_eq!(r.extend_inputs.len(), 1);
    });

    // Switch to run-seed6 (Cancelled, no AwaitingAnswer or extendable nodes) -> both maps prune to 0.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.runs.selected = Some("run-seed6".into());
            app.projects[0].screens.runs.stale = true;
            cx.notify();
        });
    });
    visual_cx.run_until_parked();
    app.read_with(visual_cx, |app, _| {
        let r = &app.projects[0].screens.runs;
        assert!(r.answer_inputs.is_empty());
        assert!(r.extend_inputs.is_empty());
    });
}
