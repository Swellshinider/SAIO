use super::testkit::*;
use super::*;
use crate::run::fake::{Scripted, Seed, one_agent, seeded};
use crate::ui::Toasts;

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
        "system",
    ];
    let mut unknown = Vec::new();
    for file in [
        "engine.rs",
        "backend.rs",
        "agent.rs",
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
    assert_eq!((ok.len(), hidden), (1, 0));

    let mut dynamic = FlowNode::new("fan", NodeKind::DynamicFanout);
    dynamic.depends_on = vec!["a".into()];
    let mut all = flow_nodes(&s.profile);
    all.push(dynamic);
    let mut input = FlowInput::from_definition(&ok[0]);
    input.name = "Dynamic".into();
    input.nodes = all;
    let made = store.create_flow(input).unwrap();
    let agents = store.agents().unwrap();
    assert_eq!(start_refusal(&made, &agents), Some("node_not_runnable"));
    assert_eq!(start_refusal(&ok[0], &agents), None);
    let (ok, hidden) = startable_flows(store).unwrap();
    assert_eq!((ok.len(), hidden), (1, 1));

    let mut broken = ok[0].clone();
    broken.settings.max_concurrency = 0;
    assert_eq!(start_refusal(&broken, &agents), Some("flow_invalid"));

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
                let mut cx = ctx_of(&s, &mut toasts);
                cx.locale = locale;
                frame(&ctx, &mut state, &mut cx);
                frame(&ctx, &mut state, &mut cx);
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
    assert_eq!(data.shown.as_deref(), Some("run-seed6"));
    assert_eq!(data.events.len(), EVENT_KINDS.len());

    apply(&mut state, &mut cx, Act::Select("run-seed2".into()));
    frame(&ctx, &mut state, &mut cx);
    let data = state.data.as_ref().unwrap();
    assert_eq!(data.shown.as_deref(), Some("run-seed2"));
    assert_eq!(data.approvals.len(), APPROVAL_ACTIONS.len());
    // A pick of a run that is gone falls back to the newest.
    apply(&mut state, &mut cx, Act::Select("run-gone".into()));
    frame(&ctx, &mut state, &mut cx);
    assert_eq!(
        state.data.as_ref().unwrap().shown.as_deref(),
        Some("run-seed6")
    );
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
    assert_eq!(data.shown.as_deref(), Some("run-new"));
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
        assert_eq!(state.problem.as_deref(), Some("invalid_state"));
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
