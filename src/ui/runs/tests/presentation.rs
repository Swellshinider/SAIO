//! Logs, transcripts, dynamic steps, approvals and presentation invariants.

use super::*;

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
    let app_store = &s.app_store;
    let mut input = agent_input("Pia Planner", "planner");
    input.output_schema = crate::run::report::PLAN.into();
    let planner = app_store.create_agent(input).unwrap().id;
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
        app_store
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
    let agents = app_store.agents().unwrap();
    assert_eq!(start_refusal(&wired, &agents), None);
    assert_eq!(check_start(store, app_store, &s.task, &wired.id), None);

    each.depends_on = vec!["plan".into()];
    let unwired = make(vec![plan, each]);
    let refusal = start_refusal(&unwired, &agents).unwrap();
    assert_eq!(
        (refusal.key.as_str(), refusal.node.as_str()),
        ("runs.refusal.rule.per_item_fanout", "each")
    );
    assert_eq!(
        check_start(store, app_store, &s.task, &unwired.id),
        Some(refusal)
    );
    let (offered, hidden) = startable_flows(app_store).unwrap();
    assert!(offered.iter().any(|f| f.id == wired.id));
    assert!(!offered.iter().any(|f| f.id == unwired.id));
    assert!(hidden.iter().any(|(name, _)| *name == unwired.name));
}

#[test]
fn header_meta_and_failures_are_cleaned_and_bounded() {
    let s = seed("runs-header-failures");
    let mut run = s.ws.store.run("run-seed1").unwrap();
    run.task.as_mut().unwrap().title = format!("A very long task title {}", "word ".repeat(120));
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
    let store = &s.app_store;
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
fn an_unlimited_run_says_what_was_spent_without_a_limit() {
    let s = seed("runs-approval-unlimited");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    run.budget.max_cost_per_task = None;
    run.flow.settings.budget_usd = None;
    let ap = make_approval(&run.id, ApprovalAction::Budget, "gate");
    let view = build_approval_subject(Locale::English, &run, &ap);
    assert_eq!(
        view.budget_used,
        Some(format!("Cost so far: {}", money(run.totals.cost_usd)))
    );
}

#[test]
fn what_else_waits_for_an_approval_shows_what_it_asks_and_what_was_spent() {
    let s = seed("runs-approval-subjects");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    run.budget.max_cost_per_task = Some(10.0);
    let spent = format!("Cost so far: {} of $10.00", money(run.totals.cost_usd));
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
    let data = load(&s.ws.store, Some(&s.app_store), &s.dir.0, &state).unwrap();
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

#[test]
fn a_blocked_run_an_unreported_cost_and_the_answers_of_a_run_read_as_such() {
    let s = seed("runs-blocked-cost-result");
    let mut run = s.ws.store.run("run-seed0").unwrap();
    for node in &mut run.nodes {
        node.status = NodeStatus::Succeeded;
        node.reports = Vec::new();
    }
    run.budget_approval = None;
    run.status = RunStatus::AwaitingApproval;
    run.nodes[0].status = NodeStatus::Blocked;
    assert!(run.is_blocked());
    assert_eq!(
        words::run_badge(Locale::English, run.status, run.is_blocked()).1,
        "Blocked"
    );
    // A gate waiting beside it is still something to approve.
    run.nodes[2].status = NodeStatus::AwaitingApproval;
    assert!(!run.is_blocked());

    assert_eq!(
        words::run_cost(Locale::English, 0.0, true),
        "Cost unavailable"
    );
    assert_eq!(words::run_cost(Locale::English, 0.0, false), "$0.00");
    assert_eq!(words::run_cost(Locale::English, 0.5, true), "$0.50");

    run.nodes[0].reports = vec![r#"{"summary":"A demo\nproject."}"#.into()];
    run.nodes[1].reports = vec![
        r#"{"verdict":"changes_requested","findings":[{"path":"","message":"No tests"}]}"#.into(),
    ];
    assert!(view::build_run_result(Locale::English, &run).is_empty());
    run.status = RunStatus::Succeeded;
    let result = view::build_run_result(Locale::English, &run);
    let lines: Vec<&[String]> = result.iter().map(|step| step.lines.as_slice()).collect();
    assert_eq!(
        lines,
        [
            &["A demo".to_owned(), "project.".to_owned()][..],
            &["Changes requested".to_owned(), "- No tests".to_owned()][..],
        ]
    );
}

#[test]
fn a_run_result_marks_omitted_reports_even_when_the_shown_lines_fit() {
    let s = seed("runs-result-cut");
    let mut run = s.ws.store.run("run-seed0").unwrap();
    run.status = RunStatus::Succeeded;
    run.nodes[0].reports = (0..SHOWN_REPORTS)
        .map(|i| format!("Answer {}", i + 1))
        .collect();
    let result = view::build_run_result(Locale::English, &run);
    assert_eq!(result[0].lines.len(), SHOWN_REPORTS);
    assert!(!result[0].cut);

    run.nodes[0].reports.push("Another answer".into());
    let result = view::build_run_result(Locale::English, &run);
    assert_eq!(result[0].lines.len(), SHOWN_REPORTS);
    assert!(result[0].cut);
}

#[test]
fn condition_decision_shows_its_branch_label_in_dynamic_steps() {
    let s = seed("runs-cond-label");
    let mut run = s.ws.store.run("run-seed0").unwrap();
    let mut cond = FlowNode::new("review_check", NodeKind::Condition);
    cond.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: "Approved".into(),
                when: "approved".into(),
                target: String::new(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Needs fixes".into(),
                when: "changes_requested".into(),
                target: "a".into(),
                max_loops: Some(2),
            },
        ],
    };
    run.flow.nodes.push(cond);
    run.nodes.push(NodeState {
        node_id: "review_check".into(),
        status: NodeStatus::Succeeded,
        decision: Some(NodeDecision {
            choice: "changes_requested".into(),
            count: None,
        }),
        ..NodeState::new("review_check")
    });
    let steps = build_dynamic_steps(Locale::English, &run);
    let view = steps.iter().find(|v| v.node_id == "review_check").unwrap();
    assert_eq!(view.decision.as_deref(), Some("Decision: Needs fixes"));
}

#[test]
fn ci_and_base_sync_events_and_automation_labels_translate_cleanly() {
    let loc = Locale::English;
    for kind in [
        EventKind::CiWaiting,
        EventKind::CiPassed,
        EventKind::CiFailed,
        EventKind::BaseBranchSynced,
    ] {
        let key = format!("runs.event.{}", kind.key());
        assert_ne!(loc.text(&key), key);
    }
    for code in ["ci_failed", "ci_timeout", "ci_check_failed"] {
        let key = format!("runs.code.{code}");
        assert_ne!(loc.text(&key), key);
    }
    assert_ne!(
        event_detail(loc, EventKind::BaseBranchSynced, "updated"),
        "updated"
    );
    assert_ne!(
        event_detail(loc, EventKind::BaseBranchSynced, "up_to_date"),
        "up_to_date"
    );
    for note in [
        "base_sync_skipped_dirty",
        "base_sync_diverged",
        "base_sync_detached",
    ] {
        assert_ne!(event_detail(loc, EventKind::Warning, note), note);
    }
    assert_eq!(
        event_detail(loc, EventKind::Warning, "git_failed"),
        loc.text("runs.code.git_failed")
    );

    assert_eq!(
        automation::status_badge(loc, &AutomationPhase::Stopped),
        (Tone::Neutral, "Stopped".to_owned())
    );
    assert_eq!(
        automation::status_badge(
            loc,
            &AutomationPhase::Waiting {
                next_check_in_secs: 125
            }
        ),
        (Tone::Info, "Waiting · 3m".to_owned())
    );
    assert_eq!(
        automation::status_badge(loc, &AutomationPhase::Picking),
        (Tone::Info, "Picking task…".to_owned())
    );
    assert!(
        automation::paused_notice(loc, "reopened").contains("Click Resume to continue"),
        "reopened pause notice should instruct operator to click Resume"
    );
    assert_ne!(automation::paused_notice(loc, "run_failed"), "run_failed");
    assert_ne!(
        automation::paused_notice(loc, "run_awaiting_approval"),
        "run_awaiting_approval"
    );
    assert_ne!(
        automation::paused_notice(loc, "run_cancelled"),
        "run_cancelled"
    );
    assert_ne!(automation::paused_notice(loc, "operator"), "operator");
    assert!(
        automation::reason_text(loc, "priority:high").contains("High"),
        "priority reason should translate priority label"
    );
    assert_eq!(
        automation::outcome_badge(loc, "done"),
        (Tone::Success, "Done".to_owned())
    );
}

#[test]
fn publishing_shows_the_text_and_a_conflict_review_never_does() {
    let s = seed("runs-approval-publication");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    let step = run.flow.nodes.iter_mut().find(|n| n.id == "gate").unwrap();
    step.kind = NodeKind::SourceControl;
    step.config.sc_action = crate::model::SourceControlAction::PublishPr;
    for locale in Locale::ALL {
        let ap = make_approval(&run.id, ApprovalAction::Push, "gate");
        let view = build_approval_subject(locale, &run, &ap);
        assert!(view.pr_title.is_some(), "{locale:?}");
        assert!(!view.publication.is_empty(), "{locale:?}");
        let ap = make_approval(&run.id, ApprovalAction::ReviewConflict, "gate");
        let view = build_approval_subject(locale, &run, &ap);
        assert!(view.publication.is_empty() && view.pr_title.is_none());
    }
}

#[test]
fn a_conflict_review_says_how_many_files_it_does_not_list() {
    let s = seed("runs-approval-many-files");
    let mut run = s.ws.store.run("run-seed2").unwrap();
    let node = run.nodes.iter_mut().find(|n| n.node_id == "gate").unwrap();
    let files = (0..SHOWN_ITEMS + 3).map(|n| crate::model::ConflictFile {
        path: format!("f{n}.txt"),
        markers: true,
        initial: None,
    });
    node.conflict = Some(crate::model::MergeConflict {
        files: files.collect(),
        tree: "tree".into(),
        branch: "branch".into(),
        remaining: Vec::new(),
        state: crate::model::ConflictState::Review,
        ours: String::new(),
        theirs: String::new(),
        expected: String::new(),
        checkpoint: String::new(),
        profile: None,
        by_agent: true,
    });
    let ap = make_approval(&run.id, ApprovalAction::ReviewConflict, "gate");
    let line = build_approval_subject(Locale::English, &run, &ap).step_line;
    assert!(line.unwrap().ends_with("and 3 more"));
}
