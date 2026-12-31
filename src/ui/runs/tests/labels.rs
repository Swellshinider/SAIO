//! Labels, permissions, start checks and formatting.

use super::*;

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
        // Why `flow_controls` refuses a profile, shown as `permission_not_enforceable`.
        "agy_tool_folder",
        "after_stop",
        "integration",
        "push",
        "pull_request",
        "merge",
        "uncommitted_changes",
        "updated",
        "up_to_date",
        "base_sync_skipped_dirty",
        "base_sync_diverged",
        "base_sync_detached",
        "loser_on_run_branch",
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
        "model_invalid",
        "network_hosts",
        "no_read",
        "no_tools",
        "provider_not_runnable",
        "result",
        "review_report_required",
        "secrets",
        "shell_network",
        "shell_paths",
        "shell_reads",
        "shell_writes",
        "tool_command_invalid",
        "tool_denied",
        "tool_git_forbidden",
        "tool_runs_written_code",
        "user_config",
        "system",
        // Queue pause reason stored in QueueState, not a failure code.
        "operator",
        // Thread Changes actions (`file_diff`, `merge_into_base`): labeled as `error.<code>`.
        "merge_base_dirty",
        "merge_base_moved",
        "unsafe_path",
        // Git output compared as text.
        "true",
    ];
    // A module's production code may live in `name.rs` and in `name/` children; test files are skipped.
    fn children(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for path in entries.map(|e| e.unwrap().path()) {
            let name = path.file_stem().unwrap().to_string_lossy();
            if name == "tests" || name.ends_with("_tests") {
                continue;
            }
            if path.is_dir() {
                children(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for module in ["engine", "backend", "agent", "dynamic", "git", "report"] {
        files.push(dir.join(format!("{module}.rs")));
        children(&dir.join(module), &mut files);
    }
    files.push(dir.join("mod.rs"));
    let mut unknown = Vec::new();
    for path in files {
        let file = path.strip_prefix(&dir).unwrap().display().to_string();
        let text = std::fs::read_to_string(&path).unwrap();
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
        assert_eq!(can_resume(&run, true), status == RunStatus::Interrupted);
        assert!(!can_resume(&run, false), "no slot is free");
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
    let store = &s.app_store;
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
        ..s.ws.store.tasks().unwrap().remove(0)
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
    run.budget.max_cost_per_task = Some(10.0);
    run.flow.settings.budget_usd = Some(25.0);
    assert_eq!(run.cost_limit(), Some(10.0));
    run.flow.settings.budget_usd = Some(4.0);
    assert_eq!(run.cost_limit(), Some(4.0));
    run.budget.max_cost_per_task = Some(5.0);
    run.flow.settings.budget_usd = None;
    assert_eq!(run.cost_limit(), Some(5.0));
    run.budget.max_cost_per_task = None;
    assert_eq!(run.cost_limit(), None);
    run.flow.settings.budget_usd = Some(5.0);
    assert_eq!(run.cost_limit(), Some(5.0));
    assert!(!run.cost_unreported());
    run.profiles[0].model_policy.provider = "codex".into();
    assert!(run.cost_unreported());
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
fn every_permission_refusal_reason_has_a_label_in_every_language() {
    for locale in Locale::ALL {
        for reason in crate::run::agent::ALL_PERMISSION_REASONS {
            let key = format!("runs.refusal.permission.{reason}");
            let text = locale.format(
                &key,
                &[("node", "s1"), ("agent", "Builder"), ("provider", "codex")],
            );
            assert_ne!(text, key, "{key} in {}", locale.code());
            assert!(text.contains("s1"), "{key} should name the step: {text}");
            assert!(
                text.contains("Builder"),
                "{key} should name the agent: {text}"
            );
        }
    }
}
