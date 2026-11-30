use super::testkit::*;
use super::*;
use crate::run::fake::{Scripted, Seed, one_agent, seeded};
use crate::ui::Toasts;
use eframe::egui::vec2;

fn frame(ctx: &egui::Context, state: &mut State, cx: &mut Ctx) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(1200.0, 900.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| show(state, ui, cx));
    });
    output.textures_delta.clear();
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    ctx
}

fn ctx_of<'a>(seed: &'a Seed, toasts: &'a mut Toasts) -> Ctx<'a> {
    Ctx {
        ws: &seed.ws,
        locale: Locale::English,
        toasts,
        root: &seed.dir.0,
        runner: None,
    }
}

fn seed(label: &str) -> Seed {
    let seed = seeded(label, flow_nodes);
    seed_runs(&seed.ws.store, &seed.task, &seed.flow);
    seed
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
    // Words that follow a marker and are not codes a node or a run carries: details of an
    // event, and refusals of a start that are shown as errors.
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
        // The reasons a client cannot enforce a permission, shown as `permission_not_enforceable`,
        // and the names of events in a client's output.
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
        // `a` retries on failure, `b` waits for the operator's decision.
        assert_eq!(can_retry(&run, "a"), live);
        assert_eq!(can_retry(&run, "b"), live);
        assert!(
            !can_skip(&run, "a"),
            "only await_decision steps can be skipped"
        );
        assert_eq!(can_skip(&run, "b"), live);
        // Only a limit stop with kept work can be extended.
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
    // The refusal names the step and the rule: the fan-out has no planner before it, because
    // the profile before it returns `ManagerAnalysis.v1` and not `PlanReport.v1`.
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
    // Claude Code reports its cost, so nothing is said about it.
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

#[test]
fn every_status_renders_in_every_language_and_both_themes() {
    let s = seed("runs-render");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            for i in 0..RUN_STATUSES.len() {
                state.selected = Some(format!("run-seed{i}"));
                state.stale = true;
                state.node = None;
                state.confirm_cancel = i % 2 == 0;
                state.problem = Some("run_active".into());
                state.start_open = i % 3 == 0;
                for tab in Tab::ALL {
                    state.tab = tab;
                    let mut cx = ctx_of(&s, &mut toasts);
                    cx.locale = locale;
                    frame(&ctx, &mut state, &mut cx);
                    frame(&ctx, &mut state, &mut cx);
                }
            }
        }
    }
    assert!(toasts.is_empty(), "nothing failed while drawing");
}

#[test]
fn an_empty_project_shows_the_empty_state() {
    let dir = crate::project::tests::Scratch::new("runs-empty");
    let ws = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for locale in Locale::ALL {
        let ctx = context();
        let mut cx = Ctx {
            ws: &ws,
            locale,
            toasts: &mut toasts,
            root: &dir.0,
            runner: None,
        };
        frame(&ctx, &mut state, &mut cx);
    }
    let data = state.data.as_ref().unwrap();
    assert!(data.runs.is_empty() && data.shown.is_none() && data.flows.is_empty());
    assert!(toasts.is_empty());
}

#[test]
fn the_newest_run_opens_first_and_a_pick_is_remembered() {
    let s = seed("runs-pick");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), RUN_STATUSES.len());
    // Newest first.
    assert_eq!(data.runs[0].id, "run-seed6");
    assert_eq!(data.shown_id(), Some("run-seed6"));
    assert_eq!(data.events.len(), EVENT_KINDS.len());

    apply(&mut state, &mut cx, Act::Select("run-seed2".into()));
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.shown_id(), Some("run-seed2"));
    assert_eq!(data.approvals.len(), APPROVAL_ACTIONS.len());
    // A pick of a run that is gone falls back to the newest.
    apply(&mut state, &mut cx, Act::Select("run-gone".into()));
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed6"));
}

#[test]
fn a_change_is_read_at_once_and_the_run_it_started_opens() {
    let s = seed("runs-changed");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);
    // Nothing is live, so the screen does not poll.
    for id in ["run-seed0", "run-seed1", "run-seed2"] {
        let mut run = cx.ws.store.run(id).unwrap();
        run.status = RunStatus::Succeeded;
        cx.ws.store.save_run(&run).unwrap();
    }
    frame(&ctx, &mut state, &mut cx);
    let before = state.data.as_ref().unwrap().runs.len();

    let mut run = cx.ws.store.run("run-seed0").unwrap();
    run.id = "run-new".into();
    cx.ws.store.save_run(&run).unwrap();
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().runs.len(), before);

    state.follow_next();
    state.changed("run-new");
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), before + 1);
    assert_eq!(data.shown_id(), Some("run-new"));
    // Only the run asked for is followed.
    state.changed("run-seed1");
    assert_eq!(state.selected.as_deref(), Some("run-new"));
}

#[test]
fn the_screen_without_a_runner_reports_instead_of_acting() {
    let s = seed("runs-no-runner");
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    {
        let mut cx = ctx_of(&s, &mut toasts);
        frame(&ctx, &mut state, &mut cx);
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
    // The latest instance is shown, and a pick of another is honoured.
    assert_eq!(data.log.tail.as_ref().unwrap().lines, ["second"]);
    state.log_file = Some(LogFile {
        round: 0,
        instance: 0,
    });
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_eq!(data.log.tail.unwrap().lines, ["{\"n\":1}", "{\"n\":2}"]);

    // No log: the step has not run.
    state.node = Some("join".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert!(data.log.files.is_empty() && data.log.tail.is_none());
    // A step that is not in the run falls back to the default.
    state.node = Some("elsewhere".into());
    let data = load(&s.ws.store, &s.dir.0, &state).unwrap();
    assert_ne!(data.node.as_deref(), Some("elsewhere"));
}

#[test]
fn the_start_form_picks_the_first_task_and_workflow() {
    let fake = Scripted::shared();
    let s = seeded("runs-form", one_agent);
    let runner = crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), fake).unwrap();
    let mut toasts = Toasts::default();
    let mut state = State::default();
    let ctx = context();
    let mut cx = Ctx {
        ws: &s.ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    frame(&ctx, &mut state, &mut cx);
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

    // Records that are not readable runs, and are not active, are not read at all.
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

    // An active run that cannot be read is an error, never "no run".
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

    // The broken one is the newest, so it takes a place in the window.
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
    // Another run's events are not touched by it.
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
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);

    // A workflow is edited to use a fan-out with no planner before it (on another screen).
    let flow = store.flow(&s.flow).unwrap();
    let mut input = FlowInput::from_definition(&flow);
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["a".into()];
    input.nodes.push(fan);
    store.save_flow(&s.flow, input).unwrap();
    // Nothing announced it, and no run is live: the screen keeps what it had...
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().flows.len(), 1);
    // ...until it is entered again, which is what the shell does on every visit.
    state.entered();
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!((data.flows.len(), data.hidden_flows), (0, 1));

    // Fixed again, and a task added and finished: the same.
    let mut input = FlowInput::from_definition(&store.flow(&s.flow).unwrap());
    input.nodes.pop();
    store.save_flow(&s.flow, input).unwrap();
    let extra = store
        .create_task(crate::store::tests::task_input("Second"))
        .unwrap();
    state.entered();
    frame(&ctx, &mut state, &mut cx);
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
        crate::run::Runner::spawn(&crate::project::db_path(&s.dir.0), fake.clone()).unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = Ctx {
        ws: &s.ws,
        locale: Locale::English,
        toasts: &mut toasts,
        root: &s.dir.0,
        runner: Some(&runner),
    };
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(check_start(store, &s.task, &s.flow), None);

    // The workflow is gone after the form was drawn: a refusal that says so, not not_found.
    let flow = store.flow(&s.flow).unwrap();
    store.remove(FLOW, &s.flow).unwrap();
    apply(&mut state, &mut cx, Act::Start);
    assert!(state.problem.as_deref() == Some("runs.refusal.flow_gone"));
    assert!(!runner.starting(), "nothing was started");
    assert!(!fake.git.entered.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(cx.toasts.len(), 1);
    // The form reads again, and no longer offers it.
    frame(&ctx, &mut state, &mut cx);
    assert!(state.data.as_ref().unwrap().flows.is_empty());

    // A workflow that cannot run, a task that is done and a task that is gone.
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
    // Every key a refusal can use exists in every language.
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
    // Another run changes and nothing was asked to follow it: what is pending stays.
    state.changed("run-b");
    assert!(state.confirm_cancel && state.log_file.is_some());
    assert_eq!(state.selected.as_deref(), Some("run-a"));

    // A start the operator made opens its run, and brings nothing of the other one.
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
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);
    state.selected = Some("run-seed1".into());
    frame(&ctx, &mut state, &mut cx);
    apply(&mut state, &mut cx, Act::AskCancel);
    // The same run changing keeps the question.
    state.changed("run-seed1");
    frame(&ctx, &mut state, &mut cx);
    assert!(state.confirm_cancel);
    // The run on screen disappears and the newest takes its place: the question goes.
    s.ws.store.remove(RUN, "run-seed1").unwrap();
    state.stale = true;
    frame(&ctx, &mut state, &mut cx);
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
    let ctx = context();
    for locale in Locale::ALL {
        for _ in 0..10 {
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            cx.locale = locale;
            frame(&ctx, &mut state, &mut cx);
        }
    }
    assert!(
        toasts.is_empty(),
        "no toast for a record that is only left out"
    );
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.skipped, 2);
    assert_eq!(data.runs.len(), RUN_STATUSES.len());
    // The notice is a catalog entry in every language.
    for locale in Locale::ALL {
        assert_ne!(locale.text("runs.skipped"), "runs.skipped");
    }
}

#[test]
fn a_read_that_fails_is_said_once_and_tried_again_later() {
    let s = seed("runs-unreadable");
    let store = &s.ws.store;
    // An active run that cannot be read makes the read itself fail.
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
    let ctx = context();
    for _ in 0..30 {
        state.stale = true;
        let mut cx = ctx_of(&s, &mut toasts);
        frame(&ctx, &mut state, &mut cx);
    }
    assert_eq!(toasts.len(), 1, "once, not once per frame");
    assert!(state.data.is_none() && state.has_problem("storage"));

    // Without a push, the next try waits for its time.
    store.remove(RUN, "alien").unwrap();
    let mut cx = ctx_of(&s, &mut toasts);
    frame(&ctx, &mut state, &mut cx);
    assert!(state.data.is_none(), "not read again at once");
    // A change announced or the time passed reads it, and the next failure is said again.
    state.stale = true;
    frame(&ctx, &mut state, &mut cx);
    assert!(state.data.is_some() && !state.failed);
}

// ---- Many runs --------------------------------------------------------------------------

#[test]
fn hundreds_of_runs_read_only_the_newest_and_show_older_ones_on_request() {
    let s = seed("runs-many");
    let store = &s.ws.store;
    let template = store.run("run-seed4").unwrap();
    // An old record that could not be read is not in the window, so it costs nothing.
    store.put_raw(RUN, "broken", "{ not json");
    for i in 0..410 {
        let mut run = template.clone();
        run.id = format!("run-many{i:03}");
        store.save_run(&run).unwrap();
    }
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);

    let started = Instant::now();
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.runs.len(), HISTORY);
    assert_eq!(data.runs[0].id, "run-many409", "newest first");
    assert_eq!(data.total, RUN_STATUSES.len() + 410 + 1);
    assert_eq!(data.shown_id(), Some("run-many409"));
    // Seeded and read in a debug build: a read of the window and a frame are fast.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let started = Instant::now();
    state.stale = true;
    frame(&ctx, &mut state, &mut cx);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    apply(&mut state, &mut cx, Act::Older);
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().runs.len(), 2 * HISTORY);
    // A run older than the window can still be picked and read by its id.
    state.selected = Some("run-seed1".into());
    state.stale = true;
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(state.data.as_ref().unwrap().shown_id(), Some("run-seed1"));
    assert!(cx.toasts.is_empty());
}

// ---- The log on screen --------------------------------------------------------------------

#[test]
fn the_log_tail_its_chooser_and_its_cut_notice_render_in_every_language_and_theme() {
    let s = seed("runs-log-render");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let mut long = String::new();
    for i in 0..(crate::run::logs::TAIL_LINES * 3) {
        long.push_str(&format!("{{\"n\":{i},\"text\":\"line {i}\"}}\n"));
    }
    std::fs::write(dir.join("a-0-0.jsonl"), long).unwrap();
    std::fs::write(dir.join("a-1-0.jsonl"), "a\u{202e}b\nsecond instance\n").unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            for file in [
                None,
                Some(LogFile {
                    round: 0,
                    instance: 0,
                }),
            ] {
                state.selected = Some("run-seed1".into());
                state.tab = Tab::Log;
                state.node = Some("a".into());
                state.log_file = file;
                state.stale = true;
                let mut cx = ctx_of(&s, &mut toasts);
                cx.locale = locale;
                frame(&ctx, &mut state, &mut cx);
                frame(&ctx, &mut state, &mut cx);
            }
        }
    }
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.log.files.len(), 2);
    let tail = data.log.tail.as_ref().unwrap();
    // The first file was picked last: it is cut, and what a client printed is plain text.
    assert!(tail.cut && tail.lines.len() == crate::run::logs::TAIL_LINES);
    let ctx = context();
    state.log_file = None;
    state.stale = true;
    let mut cx = ctx_of(&s, &mut toasts);
    frame(&ctx, &mut state, &mut cx);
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
fn the_agent_tab_shows_the_chat_of_a_step_in_every_language_and_theme() {
    let s = seed("runs-agent-render");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"type":"system","subtype":"init","model":"m-1"}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"plan"},{"type":"text","text":"Reading."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"fn main() {}"}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_01X","name":"Read","input":{"file_path":"b.rs"}}]}}"#,
        // A result too long for the log: half an event that must not show as raw JSON.
        r#"{"saio":"text","cut":true,"text":"{\"type\":\"user\",\"message\":{\"content\":[{\"tool_use_id\":\"toolu_01X\",\"type\":\"tool_result\",\"content\":\"280\\t Self::Cre"}"#,
        r#"{"type":"result","subtype":"success","num_turns":2,"total_cost_usd":0.25}"#,
    ];
    std::fs::write(dir.join("a-0-0.jsonl"), lines.join("\n") + "\n").unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            state.selected = Some("run-seed1".into());
            state.tab = Tab::Agent;
            state.node = Some("a".into());
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            cx.locale = locale;
            frame(&ctx, &mut state, &mut cx);
            frame(&ctx, &mut state, &mut cx);
        }
    }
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
    assert!(toasts.is_empty());
    // Choosing a step asks for its conversation.
    let mut cx = ctx_of(&s, &mut toasts);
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

// ---- Dynamic steps ------------------------------------------------------------------------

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

    // The per-item step reads the plan of a step that is not a fan-out: it cannot run.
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

/// Every text the frame drew, one line per piece of text.
fn drawn(ctx: &egui::Context, state: &mut State, cx: &mut Ctx) -> String {
    // Tall enough that the dynamic steps, below the steps table, are in view.
    let pieces = drawn_in(ctx, state, cx, vec2(1400.0, 4000.0));
    pieces
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every text the frame drew in a screen of this size, and where.
fn drawn_in(
    ctx: &egui::Context,
    state: &mut State,
    cx: &mut Ctx,
    size: egui::Vec2,
) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.text().to_owned(),
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| show(state, ui, cx));
    });
    output.textures_delta.clear();
    let mut pieces = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut pieces);
    }
    pieces
}

#[test]
fn the_header_keeps_its_buttons_and_its_details_in_view_at_any_width() {
    let s = seed("runs-header");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.task.title = format!("A very long task title {}", "word ".repeat(120));
    run.status = RunStatus::Interrupted;
    s.ws.store.save_run(&run).unwrap();
    let locale = Locale::English;
    let find = |pieces: &[(String, egui::Rect)], text: &str| {
        pieces
            .iter()
            .find(|(t, _)| t.contains(text))
            .map(|(_, rect)| *rect)
    };
    let mut state = State::default();
    let mut toasts = Toasts::default();
    let ctx = context();
    for width in [1200.0, 700.0] {
        for asking in [false, true] {
            state.selected = Some("run-seed1".into());
            state.confirm_cancel = asking;
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            drawn_in(&ctx, &mut state, &mut cx, vec2(width, 900.0));
            let pieces = drawn_in(&ctx, &mut state, &mut cx, vec2(width, 900.0));
            let wanted: &[&str] = if asking {
                &["runs.action.cancel_confirm", "runs.action.keep"]
            } else {
                &["runs.action.cancel", "runs.action.resume"]
            };
            for key in wanted {
                let rect = find(&pieces, locale.text(key))
                    .unwrap_or_else(|| panic!("{key} not drawn at {width}"));
                assert!(
                    rect.max.x <= width,
                    "{key} is out of view at {width}: {rect:?}"
                );
            }
            // The details wrap instead of being cut, so the base commit is there to read.
            let meta = find(&pieces, "Base commit: ").expect("the details line");
            assert!(meta.max.x <= width);
            assert_eq!(
                find(&pieces, locale.text("runs.cancel.confirm")).is_some(),
                asking
            );
        }
    }
}

#[test]
fn the_plan_items_the_decisions_and_the_skipped_steps_are_drawn_in_every_language_and_theme() {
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
    s.ws.store.save_run(&run).unwrap();

    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            state.selected = Some("run-seed1".into());
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            cx.locale = locale;
            drawn(&ctx, &mut state, &mut cx);
            let text = drawn(&ctx, &mut state, &mut cx);
            let ctx_text = format!("{} {theme:?}", locale.code());
            let has = |what: &str| {
                assert!(
                    text.contains(what),
                    "{ctx_text}: {what:?} was not drawn in\n{text}"
                )
            };
            let hasnt = |what: &str| {
                assert!(
                    !text.contains(what),
                    "{ctx_text}: {what:?} was drawn in\n{text}"
                )
            };
            has(locale.text("runs.dynamic.title"));
            has(&locale.format("runs.dynamic.items", &[("count", "16")]));
            // The first eight items, in order, and no ninth.
            for n in 0..SHOWN_ITEMS {
                has(&format!("{}. Item {n} ", n + 1));
            }
            hasnt(&format!("{}. Item {} ", SHOWN_ITEMS + 1, SHOWN_ITEMS));
            has(&locale.format("runs.dynamic.more", &[("count", "8")]));
            // The title is cleaned and cut: no reversing or escape character, and not all of it.
            hasnt("\u{202e}");
            hasnt("\u{1b}");
            hasnt(&"long ".repeat(40));
            has("Item 0 reversed long");
            hasnt("[31m");
            // The decision, with and without a count.
            has(&locale.format(
                "runs.dynamic.decision_count",
                &[("choice", "small"), ("count", "3")],
            ));
            has(&locale.format("runs.dynamic.decision", &[("choice", "big")]));
            // The step left out, with the reason in words.
            has(&locale.format(
                "runs.dynamic.skipped",
                &[("reason", locale.text("runs.code.not_chosen"))],
            ));
        }
    }
    assert!(toasts.is_empty());
}

#[test]
fn a_workflow_that_cannot_start_says_why_on_the_form_and_the_text_names_the_step() {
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
    for locale in Locale::ALL {
        let ctx = context();
        let mut cx = ctx_of(&s, &mut toasts);
        cx.locale = locale;
        state.entered();
        // The reasons are on the start dialog, which the header's button opens.
        state.start_open = true;
        drawn(&ctx, &mut state, &mut cx);
        let text = drawn(&ctx, &mut state, &mut cx);
        let refusal = Refusal {
            key: "runs.refusal.rule.fanout_source".into(),
            node: "fan".into(),
        };
        let line = locale.format(
            "runs.start.hidden_why",
            &[("flow", "Needs a planner"), ("why", &refusal.text(locale))],
        );
        assert!(
            text.contains(&line),
            "{}: {line:?} in\n{text}",
            locale.code()
        );
    }
    assert!(toasts.is_empty());
}

/// Leaves one pending approval on the run: the others are answered.
fn only_approval(s: &Seed, run: &str, action: ApprovalAction, node: &str) {
    for mut approval in s.ws.store.approvals(run).unwrap() {
        approval.status = ApprovalStatus::Rejected;
        s.ws.store.save_approval(&approval).unwrap();
    }
    s.ws.store
        .save_approval(&Approval {
            id: "ap-only".into(),
            run_id: run.into(),
            node_id: Some(node.into()),
            action,
            branch: Some("saio/x".into()),
            status: ApprovalStatus::Pending,
            requested_at: "2026-05-03T10:00:00Z".into(),
            expires_at: None,
            decided_at: None,
            decided_by: None,
        })
        .unwrap();
}

#[test]
fn a_plan_is_drawn_before_the_buttons_that_approve_it_in_every_language_and_theme() {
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
                "title": "Second item",
                "description": format!("{}TAILEND", "d".repeat(5000)),
                "paths": []
            }
        ]
    });
    run.nodes[1].reports = vec![plan.to_string()];
    s.ws.store.save_run(&run).unwrap();
    only_approval(&s, "run-seed2", ApprovalAction::Gate, "gate");

    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            state.selected = Some("run-seed2".into());
            state.stale = true;
            let mut cx = ctx_of(&s, &mut toasts);
            cx.locale = locale;
            drawn(&ctx, &mut state, &mut cx);
            let text = drawn(&ctx, &mut state, &mut cx);
            let at = |what: &str| {
                text.find(what).unwrap_or_else(|| {
                    panic!("{} {theme:?}: {what:?} not drawn in\n{text}", locale.code())
                })
            };
            let approve = at(locale.text("runs.action.approve"));
            for what in [
                "Do the work in two steps",
                "1. First reversed item",
                "2. Second item",
                "src/a.rs, src/b.rs",
                "ddddddddddddddddddddddddddd",
            ] {
                assert!(at(what) < approve, "{what:?} comes after the buttons");
            }
            assert!(!text.contains('\u{202e}') && !text.contains('\u{1b}'));
            assert!(!text.contains(&"d".repeat(2001)) && !text.contains("TAILEND"));
        }
    }

    // The buttons stay in a screen of 900 points however long the plan is.
    let long = serde_json::json!({
        "version": "PlanReport.v1",
        "summary": "s",
        "items": (0..MAX_PLAN_ITEMS)
            .map(|n| serde_json::json!({
                "title": format!("Item {n}"),
                "description": "word ".repeat(300),
                "paths": ["p"]
            }))
            .collect::<Vec<_>>()
    });
    run.nodes[1].reports = vec![long.to_string()];
    s.ws.store.save_run(&run).unwrap();
    let ctx = context();
    state.stale = true;
    let mut cx = ctx_of(&s, &mut toasts);
    drawn_in(&ctx, &mut state, &mut cx, vec2(1200.0, 900.0));
    let pieces = drawn_in(&ctx, &mut state, &mut cx, vec2(1200.0, 900.0));
    let rect = |what: &str| {
        pieces
            .iter()
            .find(|(t, _)| t == what)
            .unwrap_or_else(|| panic!("{what:?} not drawn"))
            .1
    };
    assert!(rect("Approve").max.y <= 900.0);
    assert!(rect("Reject").max.y <= 900.0);
    assert!(toasts.is_empty());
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
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for (action, node) in [
        (ApprovalAction::OpenPullRequest, "gate"),
        (ApprovalAction::Push, "gate"),
        (ApprovalAction::Budget, "gate"),
        (ApprovalAction::StartNode, "b"),
        (ApprovalAction::Gate, "gate"),
        (ApprovalAction::StartNode, "a"),
    ] {
        only_approval(&s, "run-seed2", action, node);
        let ctx = context();
        state.selected = Some("run-seed2".into());
        state.stale = true;
        let mut cx = ctx_of(&s, &mut toasts);
        drawn(&ctx, &mut state, &mut cx);
        let text = drawn(&ctx, &mut state, &mut cx);
        let has = |what: &str| text.contains(what);
        let waits = matches!(action, ApprovalAction::StartNode | ApprovalAction::Gate);
        assert_eq!(has(&spent), !waits, "{action:?}");
        let title = format!("Pull request: {}", run.task.title);
        assert_eq!(has(&title), action == ApprovalAction::OpenPullRequest);
        assert_eq!(has("Step: "), action == ApprovalAction::StartNode);
        // Steps it depends on that produced nothing are said, not left blank. A step with
        // nothing before it has no such line.
        assert_eq!(
            has("The steps it depends on produced nothing to review."),
            waits && node != "a",
            "{action:?} {node}"
        );
    }
}

#[test]
fn a_failed_test_step_shows_its_cause_and_the_output_of_its_commands() {
    let s = seed("runs-test-failure");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.flow.nodes[0].kind = NodeKind::TestPipeline;
    run.flow.nodes[0].profile_id = None;
    run.nodes[0].status = NodeStatus::Blocked;
    run.nodes[0].failure = Some("tests_failed".into());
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
    run.nodes[0].reports = vec![serde_json::to_string(&report).unwrap()];
    s.ws.store.save_run(&run).unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            for tab in [Tab::Log, Tab::Agent] {
                state.selected = Some("run-seed1".into());
                state.node = Some("a".into());
                state.tab = tab;
                state.stale = true;
                let mut cx = ctx_of(&s, &mut toasts);
                cx.locale = locale;
                drawn(&ctx, &mut state, &mut cx);
                let text = drawn(&ctx, &mut state, &mut cx);
                let lines: Vec<&str> = text.lines().collect();
                let cause = locale.text("runs.code.tests_failed");
                let at = format!("{} {theme:?} {tab:?}", locale.code());
                // In the header with the step, and on its own in the tab.
                let header = locale.format("runs.failure.node", &[("node", "a"), ("cause", cause)]);
                assert!(text.contains(&header), "{at}: no header notice in\n{text}");
                assert!(lines.contains(&cause), "{at}: no notice in\n{text}");
                assert!(lines.contains(&"error[E0425]: cannot find value"), "{at}");
                assert!(lines.contains(&"red"), "{at}");
                assert!(!text.contains('\u{1b}'));
                let not_run = locale.format("runs.tests.not_run", &[("count", "2")]);
                assert!(text.contains(&not_run), "{at}");
                assert!(!lines.contains(&locale.text("runs.log.empty")), "{at}");
            }
        }
    }
    assert!(toasts.is_empty());
}

#[test]
fn a_failed_agent_step_shows_what_the_client_said_or_the_code_when_it_left_no_log() {
    let s = seed("runs-agent-failure");
    let dir = s.dir.0.join(".saio").join("runs").join("run-seed1");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"type":"system","subtype":"init","model":"m-1"}"#,
        r#"{"type":"result","subtype":"success","is_error":true,"result":"Credit balance is too low"}"#,
    ];
    std::fs::write(dir.join("a-0-0.jsonl"), lines.join("\n") + "\n").unwrap();
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.nodes[1].status = NodeStatus::Failed;
    run.nodes[1].failure = Some("permission_not_enforceable".into());
    s.ws.store.save_run(&run).unwrap();
    let mut state = State::default();
    let mut toasts = Toasts::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = context();
        ctx.set_theme(theme);
        for locale in Locale::ALL {
            let mut show_tab = |tab: Tab, node: &str| {
                state.selected = Some("run-seed1".into());
                state.node = Some(node.into());
                state.tab = tab;
                state.stale = true;
                let mut cx = ctx_of(&s, &mut toasts);
                cx.locale = locale;
                drawn(&ctx, &mut state, &mut cx);
                drawn(&ctx, &mut state, &mut cx)
            };
            let text = show_tab(Tab::Agent, "a");
            let said = "Credit balance is too low";
            assert!(text.contains(said), "{}", locale.code());
            // Without a log, the notice says why the step stopped, in words.
            let text = show_tab(Tab::Log, "b");
            let cause = locale.text("runs.code.permission_not_enforceable");
            assert!(
                text.lines().any(|l| l == cause),
                "{}\n{text}",
                locale.code()
            );
            assert!(!text.lines().any(|l| l == locale.text("runs.log.empty")));
        }
    }
    assert!(toasts.is_empty());
}

/// The text drawn for a run with one pending approval, after two frames.
fn approval_text(s: &Seed, action: ApprovalAction, node: &str, locale: Locale) -> String {
    only_approval(s, "run-seed2", action, node);
    let mut state = State {
        selected: Some("run-seed2".into()),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = ctx_of(s, &mut toasts);
    cx.locale = locale;
    drawn(&ctx, &mut state, &mut cx);
    drawn(&ctx, &mut state, &mut cx)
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
fn the_items_of_a_fan_out_a_transitive_plan_and_every_report_are_shown_before_the_buttons() {
    let s = seed("runs-approval-sources");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    // Items a fan-out recorded.
    run.nodes[1].items = vec![WorkItem {
        title: "Fan-out item".into(),
        description: "x".into(),
        paths: vec![],
    }];
    s.ws.store.save_run(&run).unwrap();
    for locale in Locale::ALL {
        let text = approval_text(&s, ApprovalAction::Gate, "gate", locale);
        let at = |what: &str| {
            text.find(what)
                .unwrap_or_else(|| panic!("{what:?} in\n{text}"))
        };
        assert!(at("1. Fan-out item") < at(locale.text("runs.action.approve")));
    }
    // The gate that follows a gate has nothing of its own: the plan behind it is shown.
    run.nodes[1].items.clear();
    run.nodes[1].reports = vec![plan_json("Behind the gate", "Transitive item")];
    s.ws.store.save_run(&run).unwrap();
    let text = approval_text(&s, ApprovalAction::StartNode, "join", Locale::English);
    assert!(text.contains("Behind the gate") && text.contains("1. Transitive item"));
    assert!(!text.contains("produced nothing"));
    // Every report of a step is shown, one for each instance.
    run.nodes[1].reports = vec![
        plan_json("First plan", "One"),
        plan_json("Second plan", "Two"),
    ];
    s.ws.store.save_run(&run).unwrap();
    let text = approval_text(&s, ApprovalAction::Gate, "gate", Locale::English);
    assert!(text.contains("First plan") && text.contains("Second plan"));
}

#[test]
fn a_report_that_is_not_a_plan_is_folded_and_a_blank_one_is_not_a_plan_to_review() {
    let s = seed("runs-approval-raw");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    let worker = r#"{"version":"WorkerReport.v1","summary":"done","changed_paths":[]}"#;
    for (report, raw) in [
        (worker, true),
        ("not json at all", true),
        ("{\"version\":\"PlanReport.v1\"}", true),
        ("   ", false),
    ] {
        run.nodes[1].reports = vec![report.into()];
        s.ws.store.save_run(&run).unwrap();
        for locale in Locale::ALL {
            let text = approval_text(&s, ApprovalAction::Gate, "gate", locale);
            assert_eq!(
                text.contains(locale.text("runs.approvals.raw")),
                raw,
                "{report:?}"
            );
            assert_eq!(
                text.contains(locale.text("runs.approvals.no_output")),
                !raw,
                "{report:?}"
            );
            // Folded: the content is not read until the operator opens it.
            assert!(!text.contains("not json at all"));
        }
    }
}

#[test]
fn a_long_plan_title_is_cut_and_stays_inside_a_narrow_window() {
    let s = seed("runs-approval-title");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    run.nodes[1].reports = vec![plan_json("s", &format!("T{}END", "w".repeat(400)))];
    s.ws.store.save_run(&run).unwrap();
    only_approval(&s, "run-seed2", ApprovalAction::Gate, "gate");
    let mut state = State {
        selected: Some("run-seed2".into()),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let ctx = context();
    let mut cx = ctx_of(&s, &mut toasts);
    drawn_in(&ctx, &mut state, &mut cx, vec2(500.0, 900.0));
    let pieces = drawn_in(&ctx, &mut state, &mut cx, vec2(500.0, 900.0));
    assert!(!pieces.iter().any(|(t, _)| t.contains("END")));
    let title = pieces
        .iter()
        .find(|(t, _)| t.starts_with("1. T"))
        .expect("the title");
    assert!(title.0.chars().count() <= SHOWN_TITLE);
    let approve = pieces
        .iter()
        .find(|(t, _)| t == "Approve")
        .expect("Approve");
    assert!(approve.1.max.x <= 500.0 && approve.1.max.y <= 900.0);
}

#[test]
fn every_failing_step_is_named_up_to_three_and_a_code_from_a_newer_version_is_cleaned() {
    let s = seed("runs-header-failures");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    for (i, node) in run.nodes.iter_mut().enumerate() {
        node.status = NodeStatus::Blocked;
        node.failure = Some(if i == 0 {
            "from_the_future\u{1b}[31m".into()
        } else {
            "tests_failed".into()
        });
    }
    s.ws.store.save_run(&run).unwrap();
    let mut state = State {
        selected: Some("run-seed1".into()),
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let ctx = context();
    for locale in Locale::ALL {
        let mut cx = ctx_of(&s, &mut toasts);
        cx.locale = locale;
        state.stale = true;
        drawn(&ctx, &mut state, &mut cx);
        let text = drawn(&ctx, &mut state, &mut cx);
        let notice = |node: &str, cause: &str| {
            locale.format("runs.failure.node", &[("node", node), ("cause", cause)])
        };
        let cause = locale.text("runs.code.tests_failed");
        assert!(text.contains(&notice("a", "from_the_future")), "{text}");
        assert!(!text.contains('\u{1b}'));
        assert!(text.contains(&notice("b", cause)) && text.contains(&notice("gate", cause)));
        // The fourth is counted, not named.
        assert!(!text.contains(&notice("join", cause)));
        assert!(text.contains(&locale.format("runs.failure.more", &[("count", "1")])));
    }
}

#[test]
fn a_test_step_says_when_it_left_no_results_only_once_it_has_finished() {
    let s = seed("runs-test-none");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.flow.nodes[0].kind = NodeKind::TestPipeline;
    run.flow.nodes[0].profile_id = None;
    run.nodes[0].reports = vec![];
    let mut state = State {
        selected: Some("run-seed1".into()),
        node: Some("a".into()),
        tab: Tab::Log,
        ..State::default()
    };
    let mut toasts = Toasts::default();
    let ctx = context();
    for (status, none) in [
        (NodeStatus::Succeeded, true),
        (NodeStatus::Failed, true),
        (NodeStatus::Running, false),
        (NodeStatus::Pending, false),
    ] {
        run.nodes[0].status = status;
        run.nodes[0].failure = None;
        s.ws.store.save_run(&run).unwrap();
        let mut cx = ctx_of(&s, &mut toasts);
        state.node = Some("a".into());
        state.stale = true;
        drawn(&ctx, &mut state, &mut cx);
        let text = drawn(&ctx, &mut state, &mut cx);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.contains(&"No test results were recorded for this step."),
            none,
            "{status:?}
{text}"
        );
        // A step that has not run still says there is no log.
        assert_eq!(
            lines.contains(&"No log yet for this step."),
            !none,
            "{status:?}"
        );
    }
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
    // Without a runner nothing is sent, and the text is not lost with it.
    apply(&mut state, &mut cx, Act::Send(answer));
    assert!(!toasts.is_empty());
    assert_eq!(state.answers.len(), 2);
}
