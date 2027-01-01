use super::inputs::sync_inline_mention;
use super::queue::queued_preview;
use super::*;
use core::prelude::v1::test;

#[test]
fn prompt_splits_first_non_empty_line_as_title_and_rest_as_description() {
    assert_eq!(parse_prompt("   \n  "), None);
    assert_eq!(
        parse_prompt("Add dark mode"),
        Some(("Add dark mode".into(), String::new()))
    );
    assert_eq!(
        parse_prompt("\n  Fix login retry \n\nKeep backoff capped at 30s.\nAdd unit test.  "),
        Some((
            "Fix login retry".into(),
            "Keep backoff capped at 30s.\nAdd unit test.".into()
        ))
    );
}

#[test]
fn format_task_prompt_includes_title_description_and_criteria_across_locales() {
    let task = Task {
        id: "t-1".into(),
        title: "Ship Phase 4".into(),
        description: "Embed live run cards inside threads.".into(),
        acceptance_criteria: vec!["Approvals sync with Runs".into(), "Questions sync".into()],
        priority: Priority::High,
        status: TaskStatus::Open,
        labels: vec!["harness".into()],
        created_at: "2026-12-07T08:00:00Z".into(),
        updated_at: "2026-12-07T08:00:00Z".into(),
    };
    for locale in Locale::ALL {
        let formatted = format_task_prompt(&task, locale);
        assert!(formatted.starts_with("Ship Phase 4\n\nEmbed live run cards inside threads."));
        assert!(formatted.contains(locale.text("tasks.form.criteria")));
        assert!(formatted.contains("- Approvals sync with Runs"));
        assert!(formatted.contains("- Questions sync"));
    }

    let minimal = Task {
        description: "   ".into(),
        acceptance_criteria: vec![],
        ..task
    };
    assert_eq!(
        format_task_prompt(&minimal, Locale::English),
        "Ship Phase 4"
    );
}

#[test]
fn format_profile_capabilities_lists_active_permissions_and_enabled_tools() {
    let mut perms = AgentPermissions::read_only();
    perms.filesystem.write = true;
    let profile = AgentProfile {
        id: "ag-1".into(),
        name: "Builder".into(),
        description: String::new(),
        role: "worker".into(),
        model_policy: ModelPolicy {
            provider: "claude-code".into(),
            model: "sonnet".into(),
            effort: ReasoningEffort::Default,
            fallbacks: vec![],
        },
        instructions: Instructions {
            preset: "worker".into(),
            custom: None,
        },
        permissions: perms,
        limits: AgentLimits::default(),
        output_schema: String::new(),
        skill_ids: vec![],
        excluded_skill_ids: vec![],
        instruction_ids: Vec::new(),
        excluded_instruction_ids: Vec::new(),
        enabled: true,
        version: 1,
        versions: vec![],
        updated_at: "2026-12-07T00:00:00Z".into(),
    };

    // Default Builder: Read + Write, no Shell, no Network, no tools.
    assert_eq!(
        format_profile_capabilities(&profile, None, Locale::English),
        "Read · Write"
    );
    assert!(should_show_shell_disabled_hint(
        Some(&profile),
        PermissionMode::Ask
    ));
    assert!(should_show_shell_disabled_hint(
        Some(&profile),
        PermissionMode::Auto
    ));
    assert!(!should_show_shell_disabled_hint(
        Some(&profile),
        PermissionMode::ReadOnly
    ));
    assert!(!should_show_shell_disabled_hint(
        Some(&profile),
        PermissionMode::Plan
    ));
    assert!(!should_show_shell_disabled_hint(None, PermissionMode::Ask));

    // With Shell, Network, and 1 enabled + 1 disabled custom tool.
    let mut full = profile.clone();
    full.permissions.shell_execute = true;
    full.permissions.network = NetworkMode::Unrestricted;
    let policy = ToolPolicy {
        tools: vec![
            Tool {
                id: "t-on".into(),
                name: "Test".into(),
                description: String::new(),
                command: "cargo test".into(),
                enabled: true,
                agent_ids: vec![full.id.clone()],
            },
            Tool {
                id: "t-off".into(),
                name: "Lint".into(),
                description: String::new(),
                command: "cargo clippy".into(),
                enabled: false,
                agent_ids: vec![full.id.clone()],
            },
        ],
        ..ToolPolicy::default()
    };
    assert_eq!(
        format_profile_capabilities(&full, Some(&policy), Locale::English),
        "Read · Write · Shell · Network · Tools (1)"
    );
    assert!(!should_show_shell_disabled_hint(
        Some(&full),
        PermissionMode::Auto
    ));

    // Empty permissions fall back to localized "None".
    let mut empty = profile;
    empty.id = "agent-empty".into();
    empty.permissions.filesystem.read = false;
    empty.permissions.filesystem.write = false;
    assert_eq!(
        format_profile_capabilities(&empty, Some(&policy), Locale::English),
        Locale::English.text("common.none")
    );
}

#[test]
fn failed_tool_call_defaults_expanded_and_toggles_cleanly() {
    let mut folds = HashMap::new();
    assert!(!tool_call_expanded(&folds, "t-run", ToolItemState::Running));
    assert!(!tool_call_expanded(&folds, "t-ok", ToolItemState::Done));
    assert!(tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));

    // Clicking a default-open failed tool collapses it, and clicking again re-expands it.
    toggle_tool_call_fold(&mut folds, "t-fail", ToolItemState::Failed);
    assert!(!tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));
    toggle_tool_call_fold(&mut folds, "t-fail", ToolItemState::Failed);
    assert!(tool_call_expanded(&folds, "t-fail", ToolItemState::Failed));

    // Clicking a default-collapsed done tool expands it.
    toggle_tool_call_fold(&mut folds, "t-ok", ToolItemState::Done);
    assert!(tool_call_expanded(&folds, "t-ok", ToolItemState::Done));
}

#[test]
fn prune_run_answers_preserves_other_thread_drafts_and_clears_resolved_ones() {
    let q = |run: &str, node: &str, id: u32| {
        (
            run.to_owned(),
            node.to_owned(),
            crate::run::QuestionTarget {
                instance: 0,
                round: 1,
                question: id,
            },
        )
    };
    let a_active = q("run-a", "build", 1);
    let a_resolved = q("run-a", "build", 2);
    let b_other_thread = q("run-b", "plan", 1);

    let mut answers = HashMap::from([
        (a_active.clone(), "keep draft A".into()),
        (a_resolved.clone(), "stale resolved A".into()),
        (b_other_thread.clone(), "draft in thread B".into()),
    ]);

    // Inspecting thread A prunes only resolved questions on run-a; thread B's draft survives.
    let inspected_a = std::collections::HashSet::from(["run-a".to_owned()]);
    run_card::prune_run_answers(&mut answers, &inspected_a, std::slice::from_ref(&a_active));
    assert_eq!(
        answers.get(&a_active).map(String::as_str),
        Some("keep draft A")
    );
    assert!(!answers.contains_key(&a_resolved));
    assert_eq!(
        answers.get(&b_other_thread).map(String::as_str),
        Some("draft in thread B")
    );

    // Switching to a thread with no runs preserves all existing drafts.
    let inspected_empty = std::collections::HashSet::new();
    run_card::prune_run_answers(&mut answers, &inspected_empty, &[]);
    assert_eq!(
        answers.get(&a_active).map(String::as_str),
        Some("keep draft A")
    );
    assert_eq!(
        answers.get(&b_other_thread).map(String::as_str),
        Some("draft in thread B")
    );
}

#[test]
fn cancel_confirm_survives_run_changed_ticks_until_uncancellable() {
    let store = crate::store::tests::memory();
    crate::defaults::seed(&store).unwrap();
    let flow = store.flows().unwrap().into_iter().next().unwrap();
    let task = store
        .create_task(TaskInput {
            title: "Test".into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        })
        .unwrap();
    let make_run = |status: RunStatus| Run {
        id: "run-1".into(),
        task: Some(task.clone()),
        run_inputs: Default::default(),
        trigger: Default::default(),
        workspace_mode: Default::default(),
        file_changes: vec![],
        flow: flow.clone(),
        profiles: vec![],
        skills: vec![],
        instructions: vec![],
        budget: Budget::default(),
        tool_policy: ToolPolicy::default(),
        endpoints: Default::default(),
        status,
        base_commit: String::new(),
        base_branch: String::new(),
        branch: String::new(),
        run_branch_created: false,
        nodes: vec![],
        rework_loops: vec![],
        condition_loops: Default::default(),
        rework_notes: vec![],
        plan_revisions: vec![],
        totals: RunTotals::default(),
        budget_noticed: false,
        budget_approval: None,
        effects: vec![],
        cause: None,
        created_at: "2026-12-07T00:00:00Z".into(),
        updated_at: "2026-12-07T00:00:00Z".into(),
        finished_at: None,
    };

    let mut state = State::default();
    state
        .cached_runs
        .insert("run-1".into(), (make_run(RunStatus::Running), vec![]));
    state.confirm_cancel_run = Some("run-1".into());

    // Periodic Engine::tick Notice::Changed updates must not dismiss the confirmation.
    state.on_run_changed("run-1");
    assert_eq!(state.confirm_cancel_run.as_deref(), Some("run-1"));
    state.reconcile_cancel_confirm();
    assert_eq!(state.confirm_cancel_run.as_deref(), Some("run-1"));

    // Once the run is no longer cancellable, reconcile clears the confirmation.
    state
        .cached_runs
        .insert("run-1".into(), (make_run(RunStatus::Succeeded), vec![]));
    state.reconcile_cancel_confirm();
    assert_eq!(state.confirm_cancel_run, None);

    // If the confirmed run disappears from the thread, reconcile clears it too.
    state.confirm_cancel_run = Some("run-missing".into());
    state.reconcile_cancel_confirm();
    assert_eq!(state.confirm_cancel_run, None);
}

#[test]
fn queued_preview_collapses_newlines_and_truncates_cleanly() {
    assert_eq!(
        queued_preview("  Line one\n\n   Line two  \nLine three"),
        "Line one Line two Line three"
    );
    let long = "a".repeat(250);
    let preview = queued_preview(&long);
    assert!(preview.ends_with('…'));
    assert_eq!(preview.chars().count(), 201);
}

#[test]
fn queue_edit_reconciles_on_dispatch_and_dismisses_on_escape() {
    let store = crate::store::tests::memory();
    crate::defaults::seed(&store).unwrap();
    let agent = store.agents().unwrap().into_iter().next().unwrap();
    let mut thread = store
        .create_thread(ThreadCreate {
            profile_id: agent.id,
            title: Some("Queue UI".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    thread.queued_messages.push(QueuedMessage {
        id: "qm-1".into(),
        text: "Follow-up".into(),
        attachments: Vec::new(),
        created_at: store.now().unwrap(),
    });

    let mut state = State {
        cached_thread: Some((thread.clone(), vec![], 0)),
        ..State::default()
    };
    state.start_queue_edit_for_test(thread.id.clone(), "qm-1", "Edited text");

    // Still present: reconcile preserves the open inline editor.
    state.reconcile_queue_edit();
    assert_eq!(
        state.editing_queue,
        Some((thread.id.clone(), "qm-1".to_owned()))
    );

    // Escape dismisses the inline editor cleanly.
    assert!(state.dismiss_overlay());
    assert_eq!(state.editing_queue, None);
    assert!(state.queue_edit_draft.is_empty());

    // Re-open editor, then simulate background auto-dispatch popping `qm-1`.
    state.start_queue_edit_for_test(thread.id.clone(), "qm-1", "Stale edit");
    thread.queued_messages.clear();
    state.cached_thread = Some((thread, vec![], 0));
    state.reconcile_queue_edit();
    assert_eq!(state.editing_queue, None);
    assert!(state.queue_edit_draft.is_empty());
}

#[gpui_kit::test]
fn markdown_agent_message_and_reasoning_render(cx: &mut TestAppContext) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};
    use std::sync::Arc;

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let seed = seeded("threads-md", one_agent);
    let thread = seed
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Markdown".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let items = vec![
        ThreadItem {
            id: "ti-md".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::AgentMessage {
                text: "## Plan\n\n- Check `prepare_run`\n- **Bold** & *italic* & [Docs](https://example.test)\n\n```rust\nfn ok() {}\n```\n\n| A | B |\n| - | - |\n| 1 | 2 |"
                    .into(),
                streaming: false,
            },
        },
        ThreadItem {
            id: "ti-reason".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 2,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::Reasoning {
                summary: "1. First step\n2. Second **step**".into(),
                streaming: false,
            },
        },
    ];

    let root = seed.dir.0.clone();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = true;
            app.projects[0]
                .screens
                .threads
                .folds
                .insert("ti-reason".into(), true);
            app.projects[0]
                .screens
                .threads
                .folds
                .insert(format!("thread:{}:activity:ti-reason", thread.id), true);
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(thread.clone(), items);
            cx.notify();
        })
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visual_cx
            .debug_bounds("thread-activity-ti-reason")
            .is_some()
    );
}

#[gpui_kit::test]
fn composer_file_picker_chips_and_operator_attachments_render(cx: &mut TestAppContext) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};
    use std::sync::Arc;

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let seed = seeded("threads-file-picker", one_agent);
    let root = seed.dir.0.clone();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();

    let thread = seed
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("File Context UI".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    // Inline @ mention opens the picker and selecting a file adds a chip.
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-composer-attach").is_none());
    assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
    assert!(visual_cx.debug_bounds("composer-attachments-bar").is_none());

    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.threads.on_files(
                None,
                vec!["Cargo.toml".into(), "src/main.rs".into()],
                false,
            );
            app.projects[0].screens.threads.prompt = "Explain @src/ma".into();
            sync_inline_mention(app, 0, "Explain @src/ma", cx);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_some());

    // Confirming the selected file via real Enter keystroke inside the focused textarea
    // replaces @query and adds the chip without inserting a newline.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            focus_active_composer(app, 0, window, cx);
        })
    });
    draw(visual_cx);
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
    assert!(visual_cx.debug_bounds("composer-attachments-bar").is_some());
    visual_cx.update(|_, cx| {
        let st = &app.read(cx).projects[0].screens.threads;
        assert_eq!(st.prompt, "Explain src/main.rs ");
        assert_eq!(st.current_attachments(), &["src/main.rs".to_owned()]);
    });

    // Confirming a second inline @ mention via real Tab keystroke inside the focused
    // launcher textarea also attaches the file without inserting a tab character.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let text = "Explain src/main.rs and @Car";
            app.projects[0].screens.threads.prompt = text.into();
            sync_inline_mention(app, 0, text, cx);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
    visual_cx.simulate_keystrokes("tab");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
    visual_cx.update(|_, cx| {
        let st = &app.read(cx).projects[0].screens.threads;
        assert_eq!(st.prompt, "Explain src/main.rs and Cargo.toml ");
        assert_eq!(
            st.current_attachments(),
            &["src/main.rs".to_owned(), "Cargo.toml".to_owned()]
        );
    });

    // Escape dismisses inline file suggestions and keeps focus on the composer.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.threads.prompt = "Explain @".into();
            sync_inline_mention(app, 0, "Explain @", cx);
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
    visual_cx.simulate_keystrokes("escape");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
    visual_cx.update(|window, cx| {
        let prompt_focused = app.read(cx).projects[0]
            .screens
            .threads
            .prompt_input
            .as_ref()
            .is_some_and(|(inp, _)| inp.read(cx).focus_handle(cx).is_focused(window));
        assert!(
            prompt_focused,
            "Escape dismissing the file picker must return focus to the composer textarea"
        );
    });

    // The modified Enter inserts a newline by default; plain Enter submits.
    let primary_enter = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    visual_cx.simulate_keystrokes(primary_enter);
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        let state = &app.read(cx).projects[0].screens.threads;
        assert!(!state.pending_start);
        assert!(state.prompt.contains('\n'));
    });
    visual_cx.simulate_keystrokes("enter");
    draw(visual_cx);
    visual_cx.update(|_, cx| {
        assert!(
            app.read(cx).projects[0].screens.threads.pending_start,
            "Enter must submit the composer"
        );
    });

    // 2. Open thread view: OperatorMessage attachment chips render
    // across all 3 locales and both themes.
    let op_item = ThreadItem {
        id: "ti-op-att".into(),
        thread_id: thread.id.clone(),
        turn: 1,
        seq: 1,
        created_at: thread.created_at.clone(),
        kind: ThreadItemKind::OperatorMessage {
            text: "Check this file".into(),
            attachments: vec![FileAttachment {
                path: "src/main.rs".into(),
                truncated: true,
            }],
        },
    };
    let mut shown = thread.clone();
    shown.queued_messages.push(QueuedMessage {
        id: "qm-att".into(),
        text: "Follow-up".into(),
        attachments: vec!["Cargo.toml".into()],
        created_at: thread.created_at.clone(),
    });
    for pref in [ThemePreference::Dark, ThemePreference::Light] {
        for locale in Locale::ALL {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.locale = locale;
                    theme::apply(pref, Some(window), cx);
                    app.projects[0]
                        .screens
                        .threads
                        .set_thread_for_test(shown.clone(), vec![op_item.clone()]);
                    cx.notify();
                })
            });
            draw(visual_cx);
            assert!(visual_cx.debug_bounds("thread-reply-attach").is_none());
            assert!(
                visual_cx
                    .debug_bounds("thread-op-attachments-ti-op-att")
                    .is_some()
            );
        }
    }

    // 3. Reply dock: real Tab keystroke confirms an inline @ mention inside the reply textarea.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let tid = shown.id.clone();
            app.projects[0].screens.threads.on_files(
                Some(tid.as_str()),
                vec!["Cargo.toml".into(), "src/main.rs".into()],
                false,
            );
            let text = "Check @src/ma";
            app.projects[0]
                .screens
                .threads
                .reply_drafts
                .insert(tid, text.into());
            sync_inline_mention(app, 0, text, cx);
            focus_active_composer(app, 0, window, cx);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_some());
    visual_cx.simulate_keystrokes("tab");
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("composer-file-picker").is_none());
    visual_cx.update(|_, cx| {
        let st = &app.read(cx).projects[0].screens.threads;
        assert_eq!(
            st.reply_drafts.get(&shown.id).map(String::as_str),
            Some("Check src/main.rs ")
        );
        assert_eq!(st.current_attachments(), &["src/main.rs".to_owned()]);
    });
}

#[test]
fn a_turn_stopped_before_any_usage_does_not_read_as_free() {
    let text = |tokens, cost_usd, interrupted| {
        let usage = ThreadUsage {
            total_tokens: tokens,
            cost_usd,
            ..Default::default()
        };
        items::turn_summary(crate::i18n::Locale::English, &usage, interrupted)
    };
    assert_eq!(text(0, None, true), "Interrupted · usage not reported");
    assert_eq!(
        text(7, None, true),
        "Interrupted · 7 tokens · Cost unavailable"
    );
    assert_eq!(text(0, Some(0.0), true), "Interrupted · 0 tokens · $0.00");
}

#[test]
fn parse_slash_command_handles_plan_and_build_variants() {
    use super::actions::{SlashCommand, parse_slash_command};

    assert_eq!(parse_slash_command("/plan"), SlashCommand::PlanOnly);
    assert_eq!(parse_slash_command("/PLAN"), SlashCommand::PlanOnly);
    assert_eq!(
        parse_slash_command("/plan   Refactor auth"),
        SlashCommand::PlanPrompt("Refactor auth")
    );
    assert_eq!(
        parse_slash_command("/plan\nStep 1"),
        SlashCommand::PlanPrompt("Step 1")
    );
    assert_eq!(parse_slash_command("/build"), SlashCommand::BuildOnly);
    assert_eq!(parse_slash_command("/Build"), SlashCommand::BuildOnly);
    assert_eq!(
        parse_slash_command("/build Implement now"),
        SlashCommand::BuildPrompt("Implement now")
    );
    assert_eq!(parse_slash_command("/planner run"), SlashCommand::None);
    assert_eq!(parse_slash_command("hello /plan"), SlashCommand::None);
    assert_eq!(parse_slash_command("/compact"), SlashCommand::None);
}

#[gpui_kit::test]
fn plan_proposal_card_renders_pending_writable_readonly_and_resolved_states(
    cx: &mut TestAppContext,
) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};
    use std::sync::Arc;

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let seed = seeded("threads-plan-card", one_agent);
    let root = seed.dir.0.clone();

    let app_store = crate::store::Store::open_app(&seed.app_db).unwrap();
    let mut writable_profile = app_store.agent(&seed.profile).unwrap();
    writable_profile.permissions.filesystem.write = true;
    let mut ro_profile = writable_profile.clone();
    ro_profile.id = "agent-readonly".into();
    ro_profile.name = "Architect".into();
    ro_profile.permissions = AgentPermissions::read_only();

    let mut plan_thread = seed
        .create_thread(ThreadCreate {
            profile_id: writable_profile.id.clone(),
            title: Some("Plan card UI".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: Some(PermissionMode::Plan),
            ..Default::default()
        })
        .unwrap();
    let proposal_item = |id: &str, status: PlanProposalStatus, build: Option<&str>| ThreadItem {
        id: format!("item-{id}"),
        thread_id: plan_thread.id.clone(),
        turn: 1,
        seq: 2,
        created_at: plan_thread.created_at.clone(),
        kind: ThreadItemKind::PlanProposal {
            proposal_id: id.into(),
            turn: 1,
            status,
            decided_at: (status != PlanProposalStatus::Pending)
                .then(|| plan_thread.created_at.clone()),
            build_profile_id: build.map(str::to_owned),
        },
    };

    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    // 1. Writable profile with Pending proposal: shows action buttons, no build-profile picker.
    let pending = proposal_item("prop-1", PlanProposalStatus::Pending, None);
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = true;
            app.projects[0].screens.threads.cached_agents =
                Some(vec![writable_profile.clone(), ro_profile.clone()]);
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(plan_thread.clone(), vec![pending.clone()]);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("thread-reply-plan").is_some());
    assert!(visual_cx.debug_bounds("plan-proposal-prop-1").is_some());
    assert!(visual_cx.debug_bounds("plan-approve-prop-1").is_some());
    assert!(visual_cx.debug_bounds("plan-revise-prop-1").is_some());
    assert!(visual_cx.debug_bounds("plan-dismiss-prop-1").is_some());
    assert!(
        visual_cx
            .debug_bounds("plan-build-profile-prop-1")
            .is_none()
    );

    // Clicking "Request changes" focuses the reply composer while remaining in Plan mode.
    let revise_btn = visual_cx
        .debug_bounds("plan-revise-prop-1")
        .unwrap()
        .center();
    visual_cx.simulate_click(revise_btn, Default::default());
    draw(visual_cx);
    visual_cx.update(|window, cx| {
        let st = &app.read(cx).projects[0].screens.threads;
        assert!(
            st.reply_input
                .as_ref()
                .is_some_and(|(inp, _)| inp.read(cx).focus_handle(cx).is_focused(window)),
            "Request changes must focus the reply composer"
        );
        assert_eq!(
            st.cached_thread.as_ref().unwrap().0.permission_mode,
            PermissionMode::Plan
        );
    });

    // 2. Read-only profile with an enabled writable profile: shows writable build-agent dropdown.
    plan_thread.profile_id = ro_profile.id.clone();
    plan_thread.profile_name = ro_profile.name.clone();
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(plan_thread.clone(), vec![pending.clone()]);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(
        visual_cx
            .debug_bounds("plan-build-profile-prop-1")
            .is_some()
    );
    assert!(visual_cx.debug_bounds("plan-approve-prop-1").is_some());

    // 3. Read-only profile with NO writable profiles: hides dropdown and still renders safely.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.threads.cached_agents = Some(vec![ro_profile.clone()]);
            app.projects[0]
                .screens
                .threads
                .set_thread_for_test(plan_thread.clone(), vec![pending.clone()]);
            cx.notify();
        })
    });
    draw(visual_cx);
    assert!(visual_cx.debug_bounds("plan-proposal-prop-1").is_some());
    assert!(
        visual_cx
            .debug_bounds("plan-build-profile-prop-1")
            .is_none()
    );

    // 4. Resolved states (Approved, Dismissed, Superseded) render compact status bars in both themes.
    let resolved_items = vec![
        proposal_item(
            "prop-ok",
            PlanProposalStatus::Approved,
            Some(&writable_profile.id),
        ),
        proposal_item("prop-no", PlanProposalStatus::Dismissed, None),
        proposal_item("prop-old", PlanProposalStatus::Superseded, None),
    ];
    for pref in [ThemePreference::Dark, ThemePreference::Light] {
        visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                theme::apply(pref, Some(window), cx);
                app.projects[0].screens.threads.cached_agents =
                    Some(vec![writable_profile.clone(), ro_profile.clone()]);
                app.projects[0]
                    .screens
                    .threads
                    .set_thread_for_test(plan_thread.clone(), resolved_items.clone());
                cx.notify();
            })
        });
        draw(visual_cx);
        assert!(visual_cx.debug_bounds("plan-proposal-prop-ok").is_some());
        assert!(visual_cx.debug_bounds("plan-proposal-prop-no").is_some());
        assert!(visual_cx.debug_bounds("plan-proposal-prop-old").is_some());
        assert!(visual_cx.debug_bounds("plan-approve-prop-ok").is_none());
    }
}

#[gpui_kit::test]
fn subagent_card_waiting_banner_and_inspector_tab_render_in_all_locales_and_themes(
    cx: &mut TestAppContext,
) {
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, one_agent, seeded};
    use std::sync::Arc;

    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });

    let seed = seeded("ui-subagents", one_agent);
    let root = seed.dir.0.clone();
    let app_store = crate::store::Store::open_app(&seed.app_db).unwrap();
    let agent = app_store.agent(&seed.profile).unwrap();
    let mut thread = seed
        .create_thread(ThreadCreate {
            profile_id: agent.id.clone(),
            location: ExecutionLocation::Worktree,
            ..Default::default()
        })
        .unwrap();
    thread.status = ThreadStatus::Running;
    thread.active_turn = 1;
    let now = thread.created_at.clone();

    let sub = SubagentRun {
        id: "sa_ui_1".into(),
        parent_thread_id: thread.id.clone(),
        parent_turn: 1,
        title: "Codebase Explorer".into(),
        profile_id: String::new(),
        profile_name: "Claude Code".into(),
        provider_id: "claude-code".into(),
        model: "haiku".into(),
        effort: ReasoningEffort::Default,
        access: SubagentAccess::ReadOnly,
        workspace: SubagentWorkspace::Inherit,
        background: false,
        permission_mode: PermissionMode::ReadOnly,
        status: SubagentStatus::Running,
        active_turn: 1,
        task: "Find all authentication routes".into(),
        result_summary: Some("Found auth routes in src/auth.rs".into()),
        error_code: None,
        error_detail: None,
        usage: ThreadUsage {
            turns: 1,
            input_tokens: 400,
            output_tokens: 120,
            total_tokens: 520,
            cost_usd: Some(0.01),
            runtime_seconds: 6,
        },
        tool_calls_count: 3,
        worktree_branch: None,
        base_commit: None,
        worktree_checkpoint: None,
        changed_files: Vec::new(),
        notified_parent: false,
        created_at: now.clone(),
        updated_at: now.clone(),
        finished_at: None,
    };

    let items = vec![
        ThreadItem {
            id: "ti_sub_card".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 1,
            created_at: now.clone(),
            kind: ThreadItemKind::SubagentCard {
                subagent_id: sub.id.clone(),
            },
        },
        ThreadItem {
            id: "ti_sub_notif".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 2,
            created_at: now.clone(),
            kind: ThreadItemKind::SubagentNotification {
                subagent_id: sub.id.clone(),
                title: sub.title.clone(),
                status: SubagentStatus::Completed,
                summary: "Found auth routes in src/auth.rs".into(),
            },
        },
    ];
    let sub_items = vec![ThreadItem {
        id: "si_1".into(),
        thread_id: sub.id.clone(),
        turn: 1,
        seq: 1,
        created_at: now,
        kind: ThreadItemKind::AgentMessage {
            text: "Found auth routes in `src/auth.rs`.".into(),
            streaming: true,
        },
    }];

    let fake = Scripted::shared();
    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                seed.app_db.clone(),
                cx,
            )
        });
        window.focus(&app.read(cx).focus_handle(), cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    for loc in Locale::ALL {
        for pref in [ThemePreference::Dark, ThemePreference::Light] {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_locale(loc);
                    theme::apply(pref, Some(window), cx);
                    app.inspector_open = true;
                    let st = &mut app.projects[0].screens.threads;
                    st.set_thread_for_test(thread.clone(), items.clone());
                    st.cached_subagents.insert(sub.id.clone(), sub.clone());
                    st.cached_subagent_order = vec![sub.id.clone()];
                    st.cached_subagent_items
                        .insert(sub.id.clone(), sub_items.clone());
                    st.focus_subagent(&sub.id);
                    cx.notify();
                })
            });
            draw(visual_cx);
            assert!(
                visual_cx.debug_bounds("subagent-card-sa_ui_1").is_some(),
                "SubagentCard missing for {loc:?}/{pref:?}"
            );
            assert!(
                visual_cx
                    .debug_bounds("thread-waiting-subagents-banner")
                    .is_some(),
                "Waiting banner missing for {loc:?}/{pref:?}"
            );
            assert!(
                visual_cx
                    .debug_bounds("thread-inspector-subagents")
                    .is_some(),
                "Subagents Inspector tab missing for {loc:?}/{pref:?}"
            );
        }
    }
}
