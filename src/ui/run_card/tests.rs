//! A run is followed and controlled from its conversation.

use std::sync::Arc;

use core::prelude::v1::test;
use gpui_kit::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, PlatformInput, TestAppContext,
    VisualTestContext, px, size,
};

use super::answer_question_for_test;
use crate::app::{Mode, SaioApp, Tab};
use crate::i18n::Locale;
use crate::model::*;
use crate::project::{Registry, ThemePreference};
use crate::run::fake::{Scripted, ScriptedGit, seeded};
use crate::run::{Command, QuestionTarget, ResolveHow};
use crate::theme;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn shown(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.debug_bounds(Box::leak(id.to_owned().into_boxed_str()))
        .is_some()
}

fn click(cx: &mut VisualTestContext, id: &str) {
    draw(cx);
    let bounds = cx
        .debug_bounds(Box::leak(id.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("{id} is not drawn"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
}

fn sent(app: &gpui_kit::Entity<SaioApp>, cx: &mut VisualTestContext) -> Vec<Command> {
    app.read_with(cx, |app, _| {
        let held = &app.projects[0].runner.as_ref().unwrap().held;
        held.replace(Some(Vec::new())).unwrap_or_default()
    })
}

#[gpui_kit::test]
fn every_run_control_works_from_the_conversation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
        crate::app::bind_keys(cx);
    });
    let seed = seeded("chat-controls", |profile| {
        let mut a = FlowNode::new("a", NodeKind::Agent);
        a.profile_id = Some(profile.into());
        a.on_failure.action = FailureAction::AwaitDecision;
        let mut b = FlowNode::new("b", NodeKind::Agent);
        b.profile_id = Some(profile.into());
        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec!["c".into()];
        let mut c = FlowNode::new("c", NodeKind::Agent);
        c.profile_id = Some(profile.into());
        vec![a, b, c, gate]
    });
    let mut run = seed.prepare(&ScriptedGit::default()).unwrap();
    for profile in &mut run.profiles {
        profile.permissions.filesystem.write = true;
    }
    run.status = RunStatus::AwaitingApproval;
    let a = &mut run.nodes[0];
    a.status = NodeStatus::Blocked;
    a.failure = Some("limit_exceeded".into());
    a.agent_instances = vec![AgentInstance {
        stopped_at_limit: true,
        ..Default::default()
    }];
    let b = &mut run.nodes[1];
    b.status = NodeStatus::Blocked;
    b.failure = Some("merge_conflict".into());
    b.conflict = Some(MergeConflict {
        tree: "0".repeat(40),
        branch: "saio/other".into(),
        remaining: Vec::new(),
        files: vec![ConflictFile {
            path: "src/shared.txt".into(),
            markers: true,
            initial: None,
        }],
        state: ConflictState::Open,
        ours: String::new(),
        theirs: String::new(),
        expected: String::new(),
        checkpoint: String::new(),
        profile: None,
        by_agent: false,
    });
    let c = run.nodes.iter_mut().find(|n| n.node_id == "c").unwrap();
    c.status = NodeStatus::Succeeded;
    c.reports = vec!["A plan to review".into()];
    let gate = run.nodes.iter_mut().find(|n| n.node_id == "gate").unwrap();
    gate.status = NodeStatus::Blocked;
    gate.failure = Some("approval_rejected".into());
    seed.ws.store.save_run(&run).unwrap();
    for (id, action) in [
        ("ap-file", ApprovalAction::ResolveFileConflict),
        ("ap-review", ApprovalAction::ReviewConflict),
    ] {
        seed.ws
            .store
            .save_approval(&Approval {
                id: id.into(),
                run_id: run.id.clone(),
                node_id: Some("b".into()),
                action,
                branch: None,
                status: ApprovalStatus::Pending,
                requested_at: run.created_at.clone(),
                expires_at: None,
                decided_at: None,
                decided_by: None,
            })
            .unwrap();
    }
    let thread = seed
        .create_thread(ThreadCreate {
            profile_id: seed.profile.clone(),
            title: Some("Run".into()),
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let card = |seq: u64, run_id: &str| ThreadItem {
        id: format!("card-{seq}"),
        thread_id: thread.id.clone(),
        turn: 0,
        seq,
        created_at: thread.created_at.clone(),
        kind: ThreadItemKind::RunCard {
            run_id: run_id.into(),
        },
    };
    seed.ws.store.save_thread_item(&card(1, &run.id)).unwrap();

    let fake = Scripted::shared();
    let root = seed.dir.0.clone();
    let (window, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let app = SaioApp::new_for_test(
                root.clone(),
                Some(seed.ws),
                Locale::English,
                Registry::default(),
                Arc::new(move |_| fake.clone()),
                crate::run::fake::ready_app_db_at(&root),
                cx,
            );
            window.focus(&app.focus_handle(), cx);
            app
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    // Tall enough for the whole card to be clickable.
    cx.simulate_resize(size(px(1400.0), px(3000.0)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = false;
            app.projects[0].tab = Tab::Threads;
            app.projects[0]
                .screens
                .threads
                .select_thread(thread.id.clone());
            cx.notify();
        })
    });
    draw(cx);
    assert!(sent(&app, cx).is_empty()); // From here commands are only recorded.

    // Stopped steps.
    let of_a = || (run.id.clone(), "a".to_owned());
    click(cx, "step-retry-a");
    click(cx, "step-skip-a");
    click(cx, "step-extend-a");
    let (id, node) = of_a();
    assert_eq!(
        sent(&app, cx),
        [
            Command::Retry {
                run: id.clone(),
                node: node.clone()
            },
            Command::Skip {
                run: id.clone(),
                node: node.clone()
            },
            Command::ExtendLimit {
                run: id,
                node,
                by: 50
            },
        ]
    );

    // A rejected gate takes changes, and one Retry.
    assert!(shown(cx, "run-card-rejected-gate"));
    assert!(shown(cx, "plan-request-changes"));
    click(cx, "step-retry-gate");
    assert_eq!(
        sent(&app, cx),
        [Command::Retry {
            run: run.id.clone(),
            node: "gate".into()
        }]
    );

    // Approvals: the file choices, and a resolution approved after its diff.
    for (button, resolution) in [
        ("replace-ap-file", FileConflictResolution::Replace),
        ("keep-both-ap-file", FileConflictResolution::KeepBoth),
        ("keep-cur-ap-file", FileConflictResolution::KeepCurrent),
    ] {
        click(cx, button);
        assert_eq!(
            sent(&app, cx),
            [Command::ResolveFileConflict {
                approval_id: "ap-file".into(),
                resolution
            }]
        );
    }
    assert!(!shown(cx, "approve-ap-file"));
    assert!(shown(cx, "runs-conflict-changes-ap-review"));
    click(cx, "approve-ap-review");
    assert_eq!(sent(&app, cx), [Command::Approve("ap-review".into())]);

    // Merge conflict: its Retry asks first, Escape keeps everything.
    assert!(shown(cx, "runs-conflict-agent-b"));
    assert!(shown(cx, "runs-conflict-folder-b"));
    assert!(!shown(cx, "step-retry-b"));
    // Resolve with an agent: the first agent of its menu.
    click(cx, "runs-conflict-agent-b");
    cx.simulate_keystrokes("down enter");
    draw(cx);
    assert!(matches!(
        sent(&app, cx).as_slice(),
        [Command::ResolveConflict {
            run: id,
            node,
            how: ResolveHow::Agent { profile: Some(_) }
        }] if *id == run.id && node == "b"
    ));
    click(cx, "runs-conflict-continue-b");
    assert_eq!(
        sent(&app, cx),
        [Command::ResolveConflict {
            run: run.id.clone(),
            node: "b".into(),
            how: ResolveHow::Continue
        }]
    );
    click(cx, "runs-conflict-retry-b");
    assert!(shown(cx, "runs-conflict-drop-confirm"));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!shown(cx, "runs-conflict-drop-confirm"));
    assert!(sent(&app, cx).is_empty());
    click(cx, "runs-conflict-retry-b");
    click(cx, "runs-conflict-drop-confirm");
    assert_eq!(
        sent(&app, cx),
        [Command::Retry {
            run: run.id.clone(),
            node: "b".into()
        }]
    );
    click(cx, "runs-conflict-cancel-b");
    assert!(shown(cx, "rc-cancel-confirm"));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!shown(cx, "rc-cancel-confirm"));
    click(cx, "runs-conflict-cancel-b");
    click(cx, "rc-cancel-confirm");
    assert_eq!(sent(&app, cx), [Command::Cancel(run.id.clone())]);

    // A step chip shows that step's activity, and the next read keeps it.
    let step = |app: &gpui_kit::Entity<SaioApp>, cx: &mut VisualTestContext, id: &str| {
        app.read_with(cx, |app, _| {
            let shown = app.projects[0].screens.runs.shown_step(id);
            shown.map(str::to_owned)
        })
    };
    assert_eq!(step(&app, cx, &run.id).as_deref(), Some("a"));
    click(cx, "rc-step-card-1-b");
    assert!(shown(cx, "rc-activity"));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.runs.mark_stale();
            cx.notify();
        })
    });
    draw(cx);
    assert_eq!(step(&app, cx, &run.id).as_deref(), Some("b"));

    // Narrow, with the inspector open, the header stays inside the card.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = true;
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(800.0), px(3000.0)));
    draw(cx);
    draw(cx);
    let card_at = cx.debug_bounds("rc-card").unwrap();
    for part in ["rc-header", "rc-title", "rc-copy", "rc-branch"] {
        let bounds = cx.debug_bounds(part).unwrap();
        assert!(
            bounds.right() <= card_at.right(),
            "{part}: {bounds:?} {card_at:?}"
        );
    }
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = false;
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(1400.0), px(3000.0)));
    draw(cx);
    // Enter works a focused step chip and the activity toggle.
    let press = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            let up = KeyUpEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
            };
            window.dispatch_event(PlatformInput::KeyUp(up), cx);
        });
        draw(cx);
    };
    // Tab goes from a chip to the next one, and Enter picks its step.
    click(cx, "rc-step-card-1-a");
    cx.update(|window, cx| window.focus_next(cx));
    draw(cx);
    press(cx);
    assert_eq!(step(&app, cx, &run.id).as_deref(), Some("b"));
    let folds = |cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| app.projects[0].screens.threads.folds.clone())
    };
    click(cx, "rc-activity-toggle");
    let clicked = folds(cx);
    cx.update(|window, cx| window.focus_prev(cx));
    draw(cx);
    cx.update(|window, cx| window.focus_next(cx));
    draw(cx);
    press(cx);
    assert_ne!(folds(cx), clicked);
    sent(&app, cx);
    // Deleting the conversation of an unfinished run says so.
    click(cx, "recent-thread-delete");
    app.read_with(cx, |app, _| {
        let warns = app.projects[0].screens.threads.delete_warns_of_a_run();
        assert_eq!(warns, Some(true));
    });
    cx.simulate_keystrokes("escape");
    draw(cx);

    click(cx, "rc-copy");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.is_some_and(|text| text.contains(&run.display_title())));

    // A run that starts by itself, even in this conversation, leaves the focus alone.
    let mut other = run.clone();
    other.id = "run-other".into();
    other.status = RunStatus::Running;
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let Mode::Project(ws) = &app.projects[0].mode else {
                panic!()
            };
            ws.store.save_run(&other).unwrap();
            ws.store.save_thread_item(&card(2, "run-other")).unwrap();
            let screens = &mut app.projects[0].screens;
            screens.runs.mark_stale();
            screens
                .threads
                .on_thread_run_started(thread.id.clone(), false);
            app.inspector_open = true;
            app.projects[0].screens.threads.show_run_tab_for_test();
            cx.notify();
        })
    });
    draw(cx);
    app.read_with(cx, |app, _| {
        assert_eq!(app.projects[0].screens.runs.shown_run_id(), Some(&*run.id));
    });
    assert!(shown(cx, "thread-inspector-run"));

    // A step of the other card moves the focus there, and the next read keeps both.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = false;
            cx.notify();
        })
    });
    click(cx, "rc-step-card-2-b");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.runs.mark_stale();
            cx.notify();
        })
    });
    draw(cx);
    app.read_with(cx, |app, _| {
        let runs = &app.projects[0].screens.runs;
        assert_eq!(runs.shown_run_id(), Some("run-other"));
    });
    assert_eq!(step(&app, cx, "run-other").as_deref(), Some("b"));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.inspector_open = true;
            cx.notify();
        })
    });

    // A conversation with no run has no Run tab.
    let chat = app.read_with(cx, |app, _| {
        let Mode::Project(ws) = &app.projects[0].mode else {
            panic!()
        };
        let agents = app.app_store.as_ref().unwrap();
        ws.store
            .create_thread_from(
                agents,
                ThreadCreate {
                    profile_id: thread.profile_id.clone(),
                    title: Some("Chat".into()),
                    model_override: None,
                    location: ExecutionLocation::Local,
                    task_id: None,
                    skill_overrides: Default::default(),
                    instruction_overrides: Default::default(),
                    permission_mode: None,
                    ..Default::default()
                },
            )
            .unwrap()
            .id
    });
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.projects[0].screens.threads.select_thread(chat);
            cx.notify();
        })
    });
    draw(cx);
    assert!(!shown(cx, "thread-inspector-run"));
}

#[gpui_kit::test]
fn an_answer_that_could_not_be_sent_keeps_its_draft(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::install(ThemePreference::Dark, cx);
    });
    let seed = seeded("chat-answer", |profile| {
        let mut a = FlowNode::new("a", NodeKind::Agent);
        a.profile_id = Some(profile.into());
        vec![a]
    });
    let run = seed.prepare(&ScriptedGit::default()).unwrap();
    seed.ws.store.save_run(&run).unwrap();
    let fake = Scripted::shared();
    let root = seed.dir.0.clone();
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
    let target = QuestionTarget {
        instance: 0,
        round: 1,
        question: 1,
    };
    let key = (run.id.clone(), "a".to_owned(), target);
    app.update(cx, |app, cx| {
        app.projects[0].runner = None;
        let answers = &mut app.projects[0].screens.threads.run_answers;
        answers.insert(key.clone(), "Postgres".into());
        let root = app.projects[0].root.clone();
        answer_question_for_test(app, &root, &run.id, "a", target, "Postgres".into(), cx);
        assert!(!app.toasts.is_empty());
        let answers = &app.projects[0].screens.threads.run_answers;
        assert_eq!(answers.get(&key).map(String::as_str), Some("Postgres"));
    });
}
