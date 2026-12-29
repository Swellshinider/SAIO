use super::*;

#[gpui_kit::test]
fn thread_changes_notices_route_and_idle_git_jobs_need_attention(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("changes-routing", flow_nodes);
    let thread = seed
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Git approval".into()),
            model_override: None,
            location: ExecutionLocation::Worktree,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    seed.ws
        .store
        .save_thread_item(&ThreadItem {
            id: "pending-git".into(),
            thread_id: thread.id.clone(),
            turn: 0,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::GitJob {
                request_id: "git-1".into(),
                action: GitJobAction::Push,
                branch: "saio/thread/thread".into(),
                head: "head-1".into(),
                status: GitJobStatus::Pending,
                decided_at: None,
                detail: None,
            },
        })
        .unwrap();
    let root = seed.dir.0.clone();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            Registry::default(),
            factory(&fake),
            crate::run::fake::ready_app_db_at(&root),
            cx,
        )
    });
    app.update(cx, |app, _| {
            let entry = &mut app.projects[0];
            entry.screens.threads.select_thread(thread.id.clone());
            // The badge includes idle threads outside the sidebar preview, too.
            entry.sidebar_threads_limit = 0;
            entry.refresh_summary(Locale::English);
            assert_eq!(entry.thread_attention, 1);
            assert_eq!(entry.attention_count, 1);
            assert!(entry.sidebar_threads.is_empty());
            assert!(matches!(&entry.attention_items[0].kind, AttentionKind::ThreadApproval { thread_id, preview }
                if thread_id == &thread.id && preview.contains("Push")));
            let changes = crate::run::Changes {
                files: vec![crate::run::ChangedFile { path: "src/plain.rs".into(), kind: FileChangeKind::Modified, additions: 2, deletions: 1 }], truncated: true,
            };
            entry.thread_notice(ThreadNotice::Changes { thread_id: thread.id.clone(), changes: changes.clone() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.cached_for_test(&thread.id), Some(&changes));
            let diff = crate::run::FileDiff { path: "src/plain.rs".into(), text: "@@ -1 +1 @@\n-old\n+<plain text>".into(), truncated: true };
            entry.thread_notice(ThreadNotice::Diff { thread_id: thread.id.clone(), diff: diff.clone() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.diff_for_test(&thread.id, &diff.path), Some(&diff));
            entry.thread_notice(ThreadNotice::Failed { thread_id: Some(thread.id.clone()), error: Error::Validation("merge_base_dirty"), restore_text: None, restore_attachments: Vec::new() }, Locale::English, &mut app.toasts);
            assert_eq!(entry.screens.threads.changes.feedback_for_test(&thread.id), Some("error.merge_base_dirty"));
            assert_eq!(app.toasts.len(), 1);
            assert_eq!(app.fleet_summary().1, 1);
            assert_eq!(ui::inbox::collect_attention(app).len(), 1);
        });
}

#[gpui_kit::test]
fn threads_end_to_end_inbox_fleet_concurrent_projects_and_close_guards(cx: &mut TestAppContext) {
    use crate::model::{
        ExecutionLocation, PermissionMode, ThreadApprovalAction, ThreadStatus, ThreadUsage,
    };
    use crate::run::fake::ScriptedTurn;

    init_test_app(cx);
    let fake = Scripted::shared();
    let seed_a = seeded("threads-e2e-a", flow_nodes);
    let seed_b = seeded("threads-e2e-b", flow_nodes);
    // Project A permits writing; opaque actions still ask through the project policy.
    let mut edit_a =
        crate::model::AgentInput::from_profile(&seed_a.app_store.agent(&seed_a.profile).unwrap());
    edit_a.permissions.filesystem.write = true;
    seed_a
        .app_store
        .update_agent(&seed_a.profile, edit_a)
        .unwrap();

    let root_a = project::canonical(&seed_a.dir.0).unwrap();
    let root_b = project::canonical(&seed_b.dir.0).unwrap();

    fake.sessions.push(ScriptedTurn::RequestApproval {
        request_id: "req-e2e".into(),
        action: ThreadApprovalAction::ToolCall {
            tool: "unmapped".into(),
            summary: "Review the requested edit".into(),
        },
        description: "Modify src/lib.rs".into(),
        after_approve: "Done updating src/lib.rs.".into(),
        after_deny: "Skipped.".into(),
        usage: ThreadUsage {
            total_tokens: 75,
            cost_usd: Some(0.03),
            runtime_seconds: 1,
            ..ThreadUsage::default()
        },
    });
    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Running in project B...".into()),
    });

    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        theme::apply(ThemePreference::Dark, Some(window), cx);
        let app = cx.new(|cx| {
            let mut app = SaioApp::new_for_test(
                root_a.clone(),
                Some(seed_a.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                seed_a.app_db.clone(),
                cx,
            );
            app.projects.push(ProjectEntry::new(root_b.clone()));
            app.open(1, seed_b.ws);
            app
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // 1. Send a new thread turn in Project A (pauses at policy approval) and concurrently
    //    start a running turn in Project B.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .set_location_for_test(ExecutionLocation::Worktree);
            app.projects[0]
                .screens
                .threads
                .set_prompt_for_test("Update lib.rs safely");
            assert!(ui::threads::send_new_thread(app, &root_a, Some(window), cx));
        })
    });
    // The fake's script queue is shared: A takes the approval script before B starts.
    pump_until(&app, visual_cx, "project A awaits approval", |app| {
        app.projects[0]
            .sidebar_threads
            .iter()
            .any(|t| t.status == ThreadStatus::AwaitingApproval)
    });
    let asked = app.read_with(visual_cx, |app, _| app.attention_requests);
    assert!(asked > 0, "an approval calls the operator");
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.projects[1]
                .screens
                .threads
                .set_prompt_for_test("Analyze project B");
            assert!(ui::threads::send_new_thread(app, &root_b, Some(window), cx));
        })
    });

    pump_until(
        &app,
        visual_cx,
        "project A awaits approval and project B runs concurrently",
        |app| {
            let a_wait = app.projects[0]
                .sidebar_threads
                .iter()
                .any(|t| t.status == ThreadStatus::AwaitingApproval);
            let b_run = app.projects[1]
                .sidebar_threads
                .iter()
                .any(|t| t.status == ThreadStatus::Running);
            // The status comes from the database; the screen selects the thread on a later notice.
            a_wait
                && b_run
                && app
                    .projects
                    .iter()
                    .all(|p| p.screens.threads.shown_thread_id().is_some())
        },
    );
    let thread_a = app.read_with(visual_cx, |app, _| {
        app.projects[0].sidebar_threads[0].id.clone()
    });
    let thread_b = app.read_with(visual_cx, |app, _| {
        app.projects[1].sidebar_threads[0].id.clone()
    });
    app.read_with(visual_cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            unreachable!()
        };
        assert_eq!(
            ws.store.thread(&thread_a).unwrap().permission_mode,
            PermissionMode::Auto
        );
    });

    // Verify per-kind liveness: active threads do NOT mark `run_live`, so workflow launch
    // remains enabled, and reply drafts stay isolated per thread.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            assert!(app.projects[0].thread_live);
            assert!(!app.projects[0].run_live);
            assert_eq!(app.projects[0].thread_attention, 1);
            assert_eq!(app.projects[0].run_attention, 0);
            assert!(app.projects[1].thread_live);
            assert!(!app.projects[1].run_live);
            assert_eq!(
                app.projects[0].screens.threads.shown_thread_id(),
                Some(thread_a.as_str())
            );
            assert_eq!(
                app.projects[1].screens.threads.shown_thread_id(),
                Some(thread_b.as_str())
            );
            app.projects[0]
                .screens
                .threads
                .set_reply_draft_for_test("draft for A");
            app.projects[0]
                .screens
                .threads
                .select_thread("other-thread".into());
            assert_eq!(app.projects[0].screens.threads.current_reply_draft(), "");
            app.projects[0]
                .screens
                .threads
                .select_thread(thread_a.clone());
            assert_eq!(
                app.projects[0].screens.threads.current_reply_draft(),
                "draft for A"
            );
        });
    });

    // 2. Fleet summary and Inbox surface the pending thread approval and both active projects.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let (running, attention) = app.fleet_summary();
            assert_eq!(running, 2);
            assert_eq!(attention, 1);
            let inbox_attn = ui::inbox::collect_attention(app);
            assert!(inbox_attn.iter().any(|item| matches!(
                &item.kind,
                AttentionKind::ThreadApproval { thread_id, .. } if thread_id == &thread_a
            )));
            // Clicking Fleet Status / active attention jumps straight to Project A's thread.
            app.open_inbox(cx);
            app.open_active_run(root_a.clone(), cx);
            assert_eq!(app.global_view, GlobalView::Project);
            assert_eq!(app.projects[0].tab, Tab::Threads);
            assert_eq!(
                app.projects[0].screens.threads.shown_thread_id(),
                Some(thread_a.as_str())
            );
        });
    });

    // 3. Render active thread + Inbox across all locales & themes with Inspector open/closed.
    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            for inspector in [true, false] {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.set_locale(locale);
                        app.inspector_open = inspector;
                        app.global_view = GlobalView::Project;
                        app.projects[0].tab = Tab::Threads;
                        cx.notify();
                    });
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        }
    }
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_inbox(cx);
        });
    });
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    // 4. Close guards block both project close and window close while turns are active.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.request_project_close(root_a.clone(), cx);
            assert_eq!(app.project_close, Some(root_a.clone()));
            app.answer(Answer::Stay, cx);
            assert_eq!(app.project_close, None);

            assert!(!app.request_window_close(cx));
            assert_eq!(app.quit, Quit::Asking);
            app.answer(Answer::Stay, cx);
            assert_eq!(app.quit, Quit::Idle);
        });
    });

    // 5. Approving Project A's request completes its turn; releasing Project B completes B.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].threads.as_ref().unwrap().send(
                crate::run::thread::ThreadCommand::Approve {
                    thread_id: thread_a.clone(),
                    request_id: "req-e2e".into(),
                },
            );
            app.schedule_poll_if_needed(cx);
        });
    });
    fake.sessions.hold_turn.store(false, Ordering::SeqCst);
    pump_until(&app, visual_cx, "both threads return to Idle", |app| {
        let a_idle = app.projects[0]
            .sidebar_threads
            .iter()
            .any(|t| t.id == thread_a && t.status == ThreadStatus::Idle);
        let b_idle = app.projects[1]
            .sidebar_threads
            .iter()
            .any(|t| t.id == thread_b && t.status == ThreadStatus::Idle);
        a_idle && b_idle
    });
    let finished = app.read_with(visual_cx, |app, _| app.attention_requests);
    assert!(
        finished > asked,
        "a conversation that ends calls the operator"
    );
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            assert!(!app.work_in_progress());
        });
    });
    assert!(
        fake.sessions
            .replies
            .lock()
            .unwrap()
            .iter()
            .any(|reply| { reply.request_id == "req-e2e" && reply.approved })
    );
}

#[gpui_kit::test]
fn phase4_task_to_thread_and_live_run_card_syncs_with_runs(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("phase4-sync", |profile| {
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec![];
        let mut ask_node = FlowNode::new("worker", NodeKind::Agent);
        ask_node.profile_id = Some(profile.into());
        ask_node.depends_on = vec!["gate".into()];
        vec![gate, ask_node]
    });
    // Enable `can_ask` on the worker profile and enrich the task with description & criteria.
    let mut worker_profile = seed.app_store.agent(&seed.profile).unwrap();
    let mut p_in = AgentInput::from_profile(&worker_profile);
    p_in.permissions.can_ask = true;
    worker_profile = seed
        .app_store
        .update_agent(&worker_profile.id, p_in)
        .unwrap();
    let enriched = seed
        .ws
        .store
        .update_task(
            &seed.task,
            TaskInput {
                title: "Sync approvals and questions".into(),
                description: "Verify thread RunCard stays synced with Runs.".into(),
                acceptance_criteria: vec![
                    "Pre-fill editable task prompt".into(),
                    "Sync approvals and answers".into(),
                ],
                priority: crate::model::Priority::High,
                labels: vec!["phase4".into()],
            },
        )
        .unwrap();
    let root = seed.dir.0.clone();
    let flow_id = seed.flow.clone();
    let task_id = enriched.id.clone();

    // Script worker node: first invocation asks a question, second succeeds after answer.
    fake.scripted_agents.lock().unwrap().insert(
        "worker".into(),
        std::collections::VecDeque::from(vec![
            Ok(crate::run::AgentResult {
                question: Some("Which branch target should we use?".into()),
                ..Default::default()
            }),
            Ok(crate::run::AgentResult::default()),
        ]),
    );

    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        theme::apply(ThemePreference::Dark, Some(window), cx);
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                seed.app_db.clone(),
                cx,
            )
        });
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // 1. Start Thread from task: pre-fills editable prompt with title, description & criteria,
    //    links task_id, and editing the prompt before sending leaves the stored Task intact.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.open_thread_from_task(root.clone(), enriched.clone(), cx);
            assert_eq!(app.projects[0].tab, Tab::Threads);
            assert_eq!(
                app.projects[0].screens.threads.selected_task_for_test(),
                Some(task_id.as_str())
            );
            let prefill = app.projects[0].screens.threads.prompt_for_test();
            assert!(prefill.contains("Sync approvals and questions"));
            assert!(prefill.contains("Verify thread RunCard stays synced with Runs."));
            assert!(prefill.contains("- Pre-fill editable task prompt"));
            assert!(prefill.contains("- Sync approvals and answers"));

            // Operator edits the prompt before sending while keeping the linked task.
            let edited = format!("{prefill}\n\nExtra operator note");
            app.projects[0].screens.threads.edit_prompt_for_test(edited);
            assert_eq!(
                app.projects[0].screens.threads.selected_task_for_test(),
                Some(task_id.as_str())
            );
            assert!(ui::threads::send_new_thread(app, &root, None, cx));
        });
    });

    pump_until(
        &app,
        visual_cx,
        "initial linked chat turn completes",
        |app| {
            app.projects[0]
                .sidebar_threads
                .first()
                .is_some_and(|t| t.status == ThreadStatus::Idle)
        },
    );

    let thread_id = app.read_with(visual_cx, |app, _| {
        let tid = app.projects[0]
            .screens
            .threads
            .shown_thread_id()
            .expect("created thread selected")
            .to_owned();
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        let thread = ws.store.thread(&tid).unwrap();
        assert_eq!(thread.task_id.as_deref(), Some(task_id.as_str()));
        assert!(thread.is_direct_chat());
        assert_eq!(thread.provider_id, worker_profile.model_policy.provider);
        assert_eq!(ws.store.tasks().unwrap().len(), 1);
        tid
    });

    // 2. Launch workflow from inside the open thread: reuses its linked task (no duplicate),
    //    embeds a live RunCard, and syncs with Runs.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(ui::threads::launch_workflow_in_thread(
                app, &root, &thread_id, &flow_id, None, cx
            ));
        });
    });

    pump_until(&app, visual_cx, "run pauses at approval gate", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::AwaitingApproval)
            && app.projects[0]
                .sidebar_runs
                .iter()
                .any(|r| r.status == RunStatus::AwaitingApproval)
    });

    // Draw thread view across locales & themes while approval is pending on the RunCard.
    for pref in [ThemePreference::Light, ThemePreference::Dark] {
        for locale in Locale::ALL {
            visual_cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_theme(pref, Some(window), cx);
                    app.set_locale(locale);
                    app.projects[0].tab = Tab::Threads;
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    let (run_id, approval_id) = app.read_with(visual_cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        assert_eq!(ws.store.tasks().unwrap().len(), 1);
        let (items, _) = ws.store.thread_items_lenient(&thread_id).unwrap();
        let run = first_run(app).unwrap();
        assert!(items.iter().any(|i| {
            matches!(&i.kind, ThreadItemKind::RunCard { run_id } if run_id == &run.id)
        }));
        let (cached_run, cached_approvals) = app.projects[0]
            .screens
            .threads
            .cached_run_for_test(&run.id)
            .expect("RunCard loaded live run snapshot");
        assert_eq!(cached_run.status, RunStatus::AwaitingApproval);
        let ap = cached_approvals
            .iter()
            .find(|a| a.status == ApprovalStatus::Pending)
            .expect("pending approval visible on RunCard");
        // Same run is loaded for Automations too.
        assert!(app.projects[0].sidebar_runs.iter().any(|r| r.id == run.id));
        (run.id, ap.id.clone())
    });

    // 3. Approve the gate directly from the thread's RunCard -> advances to agent question.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            ui::run_card::decide_approval_for_test(app, &root, &run_id, &approval_id, true, cx);
        });
    });

    pump_until(
        &app,
        visual_cx,
        "worker node asks operator question",
        |app| {
            first_run(app).is_some_and(|r| {
                r.node("worker")
                    .is_some_and(|n| n.status == NodeStatus::AwaitingAnswer)
            }) && app.projects[0]
                .attention_items
                .iter()
                .any(|a| matches!(a.kind, AttentionKind::Question { .. }))
        },
    );

    // Draw thread view with the inline agent question rendered on the RunCard.
    visual_cx.update(|_, cx| app.update(cx, |app, cx| app.tick(cx)));
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));

    let target = app.read_with(visual_cx, |app, _| {
        let (cached_run, cached_approvals) = app.projects[0]
            .screens
            .threads
            .cached_run_for_test(&run_id)
            .unwrap();
        assert!(
            cached_approvals
                .iter()
                .all(|a| a.status != ApprovalStatus::Pending)
        );
        let node = cached_run.node("worker").unwrap();
        assert_eq!(node.status, NodeStatus::AwaitingAnswer);
        crate::run::QuestionTarget {
            instance: 0,
            round: node.round,
            question: node.agent_instances[0].question_id,
        }
    });

    // 4. Answer the agent question directly from the RunCard -> run succeeds in both views.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            ui::run_card::answer_question_for_test(
                app,
                &root,
                &run_id,
                "worker",
                target,
                "Target main".into(),
                cx,
            );
        });
    });

    pump_until(&app, visual_cx, "run succeeds after inline answer", |app| {
        first_run(app).is_some_and(|r| r.status == RunStatus::Succeeded)
            && app.projects[0]
                .sidebar_runs
                .iter()
                .any(|r| r.status == RunStatus::Succeeded)
    });

    visual_cx.update(|_, cx| app.update(cx, |app, cx| app.tick(cx)));
    visual_cx.run_until_parked();
    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
    app.read_with(visual_cx, |app, _| {
        let (cached_run, _) = app.projects[0]
            .screens
            .threads
            .cached_run_for_test(&run_id)
            .unwrap();
        assert_eq!(cached_run.status, RunStatus::Succeeded);
        // Opening the run selects that exact same run.
        assert!(
            app.projects[0]
                .sidebar_runs
                .iter()
                .any(|r| { r.id == run_id && r.status == RunStatus::Succeeded })
        );
    });
}

#[gpui_kit::test]
fn queued_messages_render_across_states_locales_themes_and_respect_close_guard(
    cx: &mut TestAppContext,
) {
    use crate::model::{ExecutionLocation, ThreadStatus};
    use crate::run::fake::ScriptedTurn;
    use crate::run::thread::ThreadCommand;

    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("queued-ui", flow_nodes);
    let root = project::canonical(&seed.dir.0).unwrap();

    fake.sessions.hold_turn.store(true, Ordering::SeqCst);
    fake.sessions.push(ScriptedTurn::Hold {
        confirm_interrupt: true,
        initial_delta: Some("Thinking…".into()),
    });

    let (window, visual_cx) = cx.add_window_view(|window, cx| {
        theme::apply(ThemePreference::Dark, Some(window), cx);
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                factory(&fake),
                seed.app_db.clone(),
                cx,
            )
        });
        let focus = app.read(cx).focus_handle();
        window.focus(&focus, cx);
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(visual_cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });

    // Start a held turn on a Worktree thread.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .screens
                .threads
                .set_location_for_test(ExecutionLocation::Worktree);
            app.projects[0]
                .screens
                .threads
                .set_prompt_for_test("Start working");
            assert!(ui::threads::send_new_thread(app, &root, Some(window), cx));
        });
    });

    pump_until(&app, visual_cx, "thread turn is running", |app| {
        app.projects[0]
            .sidebar_threads
            .first()
            .is_some_and(|t| t.status == ThreadStatus::Running)
    });
    let thread_id = app.read_with(visual_cx, |app, _| {
        app.projects[0].sidebar_threads[0].id.clone()
    });

    // Queue as many follow-up messages as App Settings allow (set while the project is open)
    // to exercise bounded scrolling, full-queue state, and tight debug stack budgets; verify
    // close guard is engaged.
    let max_queued = 6;
    visual_cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.set_conversation_limits(|r| r.max_queued_messages = max_queued as u32);
                app.projects[0]
                    .screens
                    .threads
                    .select_thread(thread_id.clone());
                for idx in 1..=max_queued {
                    app.projects[0]
                        .screens
                        .threads
                        .set_reply_draft_for_test(format!(
                            "Queued follow-up {idx} with_a_long_unbreakable_identifier_token_0123456789abcdef"
                        ));
                    assert!(ui::threads::queue_reply(app, &root, true, Some(window), cx));
                }
            });
        });
    pump_until(&app, visual_cx, "all queued messages persisted", |app| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            return false;
        };
        ws.store
            .thread(&thread_id)
            .is_ok_and(|th| th.queued_messages.len() == max_queued)
    });
    app.read_with(visual_cx, |app, _| {
        assert!(app.projects[0].thread_in_progress());
    });

    // Render active queue (full queue) + inline edit across all locales and both themes.
    let first_qid = app.read_with(visual_cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            unreachable!()
        };
        ws.store.thread(&thread_id).unwrap().queued_messages[0]
            .id
            .clone()
    });
    for pref in [ThemePreference::Dark, ThemePreference::Light] {
        for locale in Locale::ALL {
            visual_cx.update(|window, cx| {
                theme::apply(pref, Some(window), cx);
                app.update(cx, |app, cx| {
                    app.locale = locale;
                    app.projects[0].screens.threads.invalidate_inputs();
                    app.projects[0].screens.threads.start_queue_edit_for_test(
                        thread_id.clone(),
                        first_qid.clone(),
                        "Edited inline",
                    );
                    cx.notify();
                });
            });
            visual_cx.run_until_parked();
            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    // Real Escape keystroke dismisses the inline queue editor and restores root focus.
    visual_cx.simulate_keystrokes("escape");
    visual_cx.run_until_parked();
    visual_cx.update(|_, cx| {
        app.update(cx, |app, _| {
            assert!(!app.projects[0].screens.threads.dismiss_overlay());
        });
    });

    // Stop the turn: queue pauses (all items preserved), and close guard MUST NOT fire.
    visual_cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0]
                .threads
                .as_ref()
                .unwrap()
                .send(ThreadCommand::Stop {
                    thread_id: thread_id.clone(),
                });
            app.schedule_poll_if_needed(cx);
        });
    });
    pump_until(
        &app,
        visual_cx,
        "thread interrupted with paused queue",
        |app| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                return false;
            };
            ws.store.thread(&thread_id).is_ok_and(|th| {
                th.status == ThreadStatus::Interrupted && th.queued_messages.len() == max_queued
            }) && !app.projects[0].thread_in_progress()
        },
    );

    // Render paused queue state (both normal and BudgetExceeded) cleanly.
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.threads.changed(&thread_id);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    visual_cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            if let Mode::Project(ws) = &app.projects[0].mode {
                let mut th = ws.store.thread(&thread_id).unwrap();
                th.status = ThreadStatus::BudgetExceeded;
                th.budget.exhausted = Some(crate::model::BudgetDimension::Turns);
                ws.store.save_thread(&th).unwrap();
            }
            app.projects[0].screens.threads.changed(&thread_id);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
}

#[gpui_kit::test]
fn saio_config_changed_notice_reloads_preferences_and_clean_policies(cx: &mut TestAppContext) {
    init_test_app(cx);
    let fake = Scripted::shared();
    let seed = seeded("saio-config-reload", flow_nodes);
    let root = seed.dir.0.clone();
    let cfg_dir = seed.dir.0.join(".test-config");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let registry = Registry::load_preferences_in(&cfg_dir).unwrap();
    let app = cx.new(|cx| {
        SaioApp::new_for_test(
            root.clone(),
            Some(seed.ws),
            Locale::English,
            registry,
            factory(&fake),
            seed.app_db.clone(),
            cx,
        )
    });

    // Apply an external preferences patch to recent.json.
    Registry::apply_preferences_patch_in(
        &cfg_dir,
        project::AppPreferencesPatch {
            locale: Some(Some("es".into())),
            theme: Some(ThemePreference::Light),
            zoom: Some(125),
            max_queued_messages: Some(18),
            ..Default::default()
        },
    )
    .unwrap();

    app.update(cx, |app, cx| {
        let changed = app.projects[0].thread_notice(
            ThreadNotice::SaioConfigChanged,
            app.locale,
            &mut app.toasts,
        );
        assert!(changed, "SaioConfigChanged must signal external reload");
        app.reload_external_config(cx);
        assert_eq!(app.locale, Locale::Spanish);
        assert_eq!(app.registry.theme, ThemePreference::Light);
        assert_eq!(app.registry.zoom, 125);
        assert_eq!(app.registry.max_queued_messages, 18);
    });
}
