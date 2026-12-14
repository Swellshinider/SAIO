//! The same revision form for workflow gates in Runs and conversations.

use crate::theme::px;
use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::*;

use crate::app::SaioApp;
use crate::model::{GuideStatus, Run, Thread};
use crate::run::thread::{GuideAction, ThreadCommand};
use crate::run::{Command, logs, revision};
use crate::theme;

const MAX_TEXT: usize = revision::MAX_FEEDBACK_CHARS;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Run {
        id: String,
        gate: String,
        round: u32,
    },
    Guide {
        thread: String,
        item: String,
    },
}

struct Draft {
    input: Entity<TextareaState>,
    _subscription: Subscription,
    target: Option<String>,
    open: bool,
}

#[derive(Default)]
pub(crate) struct State {
    drafts: HashMap<Key, Draft>,
}

impl State {
    pub(crate) fn reconcile_run(&mut self, run: &Run) {
        self.drafts.retain(|key, _| match key {
            Key::Run { id, gate, round } if id == &run.id => {
                run.node(gate).is_some_and(|n| n.round == *round)
                    && revision::can_request(run, gate)
            }
            _ => true,
        });
    }

    pub(crate) fn reconcile_guide(&mut self, thread: &Thread) {
        self.drafts.retain(|key, _| match key {
            Key::Guide { thread: id, item } if id == &thread.id => {
                thread.guide.as_ref().is_some_and(|g| {
                    g.status == GuideStatus::Waiting && g.item_id.as_ref() == Some(item)
                })
            }
            _ => true,
        });
    }
}

pub(crate) fn render_run(
    app: &SaioApp,
    index: usize,
    run: &Run,
    gate: &str,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let Some(node) = run.node(gate) else {
        return div().into_any_element();
    };
    if !revision::can_request(run, gate) {
        return div().into_any_element();
    }
    let targets = revision::targets(run, gate);
    if targets.is_empty() {
        return div()
            .text_xs()
            .text_color(theme::surfaces(cx).secondary)
            .child(app.locale.text("runs.revision.unavailable").to_owned())
            .into_any_element();
    }
    render(
        app,
        index,
        Key::Run {
            id: run.id.clone(),
            gate: gate.to_owned(),
            round: node.round,
        },
        targets,
        false,
        cx,
    )
}

pub(crate) fn render_history(app: &SaioApp, run: &Run, cx: &mut Context<SaioApp>) -> AnyElement {
    let s = theme::surfaces(cx);
    let mut body = v_flex().w_full().gap(px(6.0));
    if !run.plan_revisions.is_empty() {
        body = body.child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.secondary)
                .child(app.locale.text("runs.revision.history").to_owned()),
        );
        for revision in run.plan_revisions.iter().rev() {
            body =
                body.child(
                    v_flex()
                        .w_full()
                        .gap(px(4.0))
                        .p(px(8.0))
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.elevated)
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.secondary)
                                .child(logs::plain(&revision.target)),
                        )
                        .children(revision.feedback.lines().map(|line| {
                            div().text_xs().text_color(s.text).child(logs::plain(line))
                        })),
                );
        }
    }
    body.into_any_element()
}

pub(crate) fn render_guide(
    app: &SaioApp,
    index: usize,
    thread: &Thread,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let Some(guide) = thread.guide.as_ref().filter(|g| {
        g.status == GuideStatus::Waiting && g.stages.iter().take(g.current).any(|stage| !stage.gate)
    }) else {
        return div().into_any_element();
    };
    let Some(item) = guide.item_id.clone() else {
        return div().into_any_element();
    };
    render(
        app,
        index,
        Key::Guide {
            thread: thread.id.clone(),
            item,
        },
        vec![],
        thread.status.is_active(),
        cx,
    )
}

fn render(
    app: &SaioApp,
    index: usize,
    key: Key,
    targets: Vec<String>,
    busy: bool,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let root = app.projects[index].root.clone();
    let locale = app.locale;
    let draft = app.projects[index].screens.runs.revisions.drafts.get(&key);
    let prefix = match &key {
        Key::Run { id, gate, round } => format!("revision-{id}-{gate}-{round}"),
        Key::Guide { item, .. } => format!("revision-{item}"),
    };
    if !draft.is_some_and(|draft| draft.open) {
        let key_open = key.clone();
        return Button::new(SharedString::from(format!("{prefix}-open")))
            .debug_selector(|| "plan-request-changes".into())
            .secondary()
            .small()
            .disabled(busy)
            .label(locale.text("runs.revision.request").to_owned())
            .on_click(cx.listener(move |app, _, window, cx| {
                let Some(index) = app.entry_index(&root) else {
                    return;
                };
                if let Some(draft) = app.projects[index]
                    .screens
                    .runs
                    .revisions
                    .drafts
                    .get_mut(&key_open)
                {
                    draft.open = true;
                } else {
                    let placeholder = app.locale.text("runs.revision.placeholder").to_owned();
                    let input = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .rows(3)
                            .placeholder(placeholder)
                    });
                    let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    app.projects[index].screens.runs.revisions.drafts.insert(
                        key_open.clone(),
                        Draft {
                            input,
                            _subscription: subscription,
                            target: (targets.len() == 1).then(|| targets[0].clone()),
                            open: true,
                        },
                    );
                }
                cx.notify();
            }))
            .into_any_element();
    }
    let draft = draft.unwrap();
    let text = draft.input.read(cx).value().to_string();
    let too_long = text.trim().chars().count() > MAX_TEXT;
    let selected = draft.target.clone();
    let ready = !busy
        && !text.trim().is_empty()
        && !too_long
        && (targets.is_empty() || selected.as_ref().is_some_and(|t| targets.contains(t)));
    let s = theme::surfaces(cx);
    let mut form = v_flex().w_full().gap(px(8.0)).child(
        div()
            .text_sm()
            .text_color(s.text)
            .child(locale.text("runs.revision.title").to_owned()),
    );
    if targets.len() > 1 {
        form = form.child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.text("runs.revision.target").to_owned()),
        );
        for target in targets {
            let root = root.clone();
            let key = key.clone();
            let target_value = target.clone();
            form = form.child(
                Button::new(SharedString::from(format!("{prefix}-target-{target}")))
                    .secondary()
                    .small()
                    .selected(selected.as_ref() == Some(&target))
                    .disabled(busy)
                    .label(logs::plain(&target))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(index) = app.entry_index(&root)
                            && let Some(draft) = app.projects[index]
                                .screens
                                .runs
                                .revisions
                                .drafts
                                .get_mut(&key)
                        {
                            draft.target = Some(target_value.clone());
                            cx.notify();
                        }
                    })),
            );
        }
    }
    form = form.child(Textarea::new(&draft.input));
    if too_long {
        form = form.child(
            div()
                .text_xs()
                .text_color(theme::tone_colors(theme::Tone::Danger, cx).fg)
                .child(locale.format("runs.revision.too_long", &[("max", &MAX_TEXT.to_string())])),
        );
    }
    let root_back = root.clone();
    let key_back = key.clone();
    form.child(
        h_flex()
            .gap(px(8.0))
            .flex_wrap()
            .child(
                Button::new(SharedString::from(format!("{prefix}-back")))
                    .secondary()
                    .small()
                    .label(locale.text("runs.revision.back").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(index) = app.entry_index(&root_back)
                            && let Some(draft) = app.projects[index]
                                .screens
                                .runs
                                .revisions
                                .drafts
                                .get_mut(&key_back)
                        {
                            draft.open = false;
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("{prefix}-send")))
                    .primary()
                    .small()
                    .disabled(!ready)
                    .debug_selector(|| "plan-send-changes".into())
                    .label(locale.text("runs.revision.send").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let Some(index) = app.entry_index(&root) else {
                            return;
                        };
                        let Some(draft) =
                            app.projects[index].screens.runs.revisions.drafts.get(&key)
                        else {
                            return;
                        };
                        let text = draft.input.read(cx).value().trim().to_owned();
                        if text.is_empty() || text.chars().count() > MAX_TEXT {
                            return;
                        }
                        match &key {
                            Key::Run { id, gate, round } => {
                                let Some(target) = draft.target.clone() else {
                                    return;
                                };
                                if let Some(runner) = &app.projects[index].runner {
                                    runner.send(Command::RequestChanges {
                                        run: id.clone(),
                                        node: gate.clone(),
                                        round: *round,
                                        target,
                                        text,
                                    });
                                    app.projects[index].screens.runs.entered();
                                    app.projects[index].screens.threads.on_run_changed(id);
                                }
                            }
                            Key::Guide { thread, item } => {
                                if let Some(supervisor) = &app.projects[index].threads {
                                    supervisor.send(ThreadCommand::Guide {
                                        thread_id: thread.clone(),
                                        action: GuideAction::RequestChanges {
                                            item_id: item.clone(),
                                            text,
                                        },
                                    });
                                }
                            }
                        }
                        app.schedule_poll_if_needed(cx);
                        cx.notify();
                    })),
            ),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::model::*;
    use crate::project::{Registry, ThemePreference};
    use crate::run::fake::{Scripted, ScriptedGit, seeded};
    use core::prelude::v1::test;
    use gpui_kit::px;
    use std::sync::Arc;

    #[gpui_kit::test]
    fn revision_form_preserves_failed_drafts_and_clears_after_gate_moves(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
        });
        let seed = seeded("revision-form", crate::ui::runs::testkit::flow_nodes);
        let mut run = crate::run::prepare(
            &seed.ws.store,
            &ScriptedGit::default(),
            &seed.task,
            &seed.flow,
        )
        .unwrap();
        run.status = RunStatus::AwaitingApproval;
        for node in run
            .nodes
            .iter_mut()
            .filter(|n| n.node_id == "a" || n.node_id == "b")
        {
            node.status = NodeStatus::Succeeded;
            node.reports = vec!["A plan to review".into()];
        }
        let gate = run.nodes.iter_mut().find(|n| n.node_id == "gate").unwrap();
        gate.status = NodeStatus::AwaitingApproval;
        gate.approval_id = Some("revision-approval".into());
        let approval = Approval {
            id: "revision-approval".into(),
            run_id: run.id.clone(),
            node_id: Some("gate".into()),
            action: ApprovalAction::Gate,
            branch: None,
            status: ApprovalStatus::Pending,
            requested_at: run.created_at.clone(),
            expires_at: None,
            decided_at: None,
            decided_by: None,
        };
        let mut thread = seed
            .ws
            .store
            .create_thread(ThreadCreate {
                profile_id: seed.profile.clone(),
                title: Some("Plan".into()),
                model_override: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
                instruction_overrides: Default::default(),
            })
            .unwrap();
        thread.guide = Some(ThreadGuide {
            flow_id: seed.flow.clone(),
            flow_name: "Flow".into(),
            stages: vec![
                GuideStage {
                    node_id: "plan".into(),
                    title: "Plan".into(),
                    gate: false,
                    prompt: "Plan".into(),
                },
                GuideStage {
                    node_id: "gate".into(),
                    title: "Approve".into(),
                    gate: true,
                    prompt: String::new(),
                },
            ],
            current: 1,
            status: GuideStatus::Waiting,
            stage_turn: None,
            revision: None,
            item_id: Some("gate-item".into()),
        });
        let item = ThreadItem {
            id: "gate-item".into(),
            thread_id: thread.id.clone(),
            turn: 1,
            seq: 1,
            created_at: thread.created_at.clone(),
            kind: ThreadItemKind::GuideStage {
                index: 1,
                total: 2,
                title: "Approve".into(),
                gate: true,
                status: GuideStatus::Waiting,
                brief: String::new(),
            },
        };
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
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let key = Key::Guide {
            thread: thread.id.clone(),
            item: "gate-item".into(),
        };
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(pref, Some(window), cx);
                        app.locale = locale;
                        app.projects[0]
                            .screens
                            .threads
                            .set_thread_for_test(thread.clone(), vec![item.clone()]);
                        let input = cx.new(|cx| {
                            TextareaState::new(window, cx)
                                .rows(3)
                                .default_value("Keep the API unchanged.")
                        });
                        let subscription = cx.subscribe(&input, |_, _, _: &InputEvent, _| {});
                        let state = &mut app.projects[0].screens.runs.revisions;
                        state.drafts.insert(
                            key.clone(),
                            Draft {
                                input,
                                _subscription: subscription,
                                target: None,
                                open: true,
                            },
                        );
                        state.reconcile_guide(&thread);
                        assert!(
                            state.drafts.contains_key(&key),
                            "a refused send leaves the gate and draft intact"
                        );
                        cx.notify();
                    })
                });
                visual_cx.run_until_parked();
                visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                assert!(visual_cx.debug_bounds("plan-send-changes").is_some());
                assert!(visual_cx.debug_bounds("plan-request-changes").is_none());
            }
        }
        visual_cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let state = &mut app.projects[0].screens.runs.revisions;
                let mut moved = thread.clone();
                moved.guide.as_mut().unwrap().item_id = Some("next-gate".into());
                state.reconcile_guide(&moved);
                assert!(
                    !state.drafts.contains_key(&key),
                    "accepted revisions clear the old draft"
                );
            })
        });
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                for blocked in [false, true] {
                    visual_cx.update(|window, cx| {
                        app.update(cx, |app, cx| {
                            app.set_theme(pref, Some(window), cx);
                            app.locale = locale;
                            let mut shown = run.clone();
                            if blocked {
                                shown.status = RunStatus::Running;
                                let gate = shown
                                    .nodes
                                    .iter_mut()
                                    .find(|n| n.node_id == "gate")
                                    .unwrap();
                                gate.status = NodeStatus::Blocked;
                                gate.failure = Some("approval_rejected".into());
                                gate.approval_id = None;
                            }
                            let mut shown_thread = thread.clone();
                            shown_thread.guide = None;
                            let mut run_item = item.clone();
                            run_item.kind = ThreadItemKind::RunCard {
                                run_id: run.id.clone(),
                            };
                            if let crate::app::Mode::Project(ws) = &app.projects[0].mode {
                                ws.store.save_thread(&shown_thread).unwrap();
                                ws.store.save_thread_item(&run_item).unwrap();
                                ws.store.save_run(&shown).unwrap();
                                let mut decided = approval.clone();
                                if blocked {
                                    decided.status = ApprovalStatus::Rejected;
                                }
                                ws.store.save_approval(&decided).unwrap();
                            }
                            app.projects[0]
                                .screens
                                .threads
                                .set_thread_for_test(shown_thread, vec![run_item]);
                            app.projects[0].screens.threads.cached_runs.insert(
                                run.id.clone(),
                                (
                                    shown.clone(),
                                    if blocked {
                                        vec![]
                                    } else {
                                        vec![approval.clone()]
                                    },
                                ),
                            );
                            cx.notify();
                        })
                    });
                    visual_cx.run_until_parked();
                    visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                    assert!(
                        visual_cx.debug_bounds("plan-request-changes").is_some(),
                        "embedded Run exposes revision on pending and rejected gates"
                    );
                    for inspector_open in [false, true] {
                        for center_tab in 0..4 {
                            visual_cx.update(|_, cx| {
                                app.update(cx, |app, cx| {
                                    app.inspector_open = inspector_open;
                                    app.projects[0].tab = crate::app::Tab::Runs;
                                    app.projects[0].screens.runs.select_run(run.id.clone());
                                    app.projects[0]
                                        .screens
                                        .runs
                                        .set_center_tab_for_test(center_tab);
                                    cx.notify();
                                })
                            });
                            visual_cx.run_until_parked();
                            visual_cx.update(|window, cx| window.draw(cx).clear(cx));
                            assert!(
                                visual_cx.debug_bounds("plan-request-changes").is_some(),
                                "every Runs view exposes revision on pending and rejected gates"
                            );
                            if blocked {
                                assert!(visual_cx.debug_bounds("rejected-gate-retry").is_some());
                            }
                            if inspector_open || center_tab == 1 {
                                assert!(visual_cx.debug_bounds("runs-gate-hint").is_some());
                            }
                        }
                    }
                    visual_cx.update(|_, cx| {
                        app.update(cx, |app, _| {
                            app.inspector_open = false;
                            app.projects[0].tab = crate::app::Tab::Threads;
                        })
                    });
                }
            }
        }

        // A cancelled run, with a rejected gate and a rejected step that is not a gate.
        let mut ended = run.clone();
        ended.status = RunStatus::Cancelled;
        for node in ended
            .nodes
            .iter_mut()
            .filter(|n| n.node_id == "gate" || n.node_id == "a")
        {
            node.status = NodeStatus::Blocked;
            node.failure = Some("approval_rejected".into());
            node.approval_id = None;
        }
        let mut run_item = item.clone();
        run_item.kind = ThreadItemKind::RunCard {
            run_id: run.id.clone(),
        };
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                if let crate::app::Mode::Project(ws) = &app.projects[0].mode {
                    ws.store.save_run(&ended).unwrap();
                }
                let mut shown_thread = thread.clone();
                shown_thread.guide = None;
                let threads = &mut app.projects[0].screens.threads;
                threads.set_thread_for_test(shown_thread, vec![run_item.clone()]);
                threads
                    .cached_runs
                    .insert(run.id.clone(), (ended.clone(), vec![]));
                cx.notify();
            })
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            visual_cx.debug_bounds("run-card-rejected-gate").is_none(),
            "no empty step label"
        );
        let mut answered = ended.clone();
        answered.status = RunStatus::Succeeded;
        for node in &mut answered.nodes {
            node.status = NodeStatus::Succeeded;
            node.failure = None;
            node.reports = vec![r#"{"summary":"A demo project."}"#.into()];
        }
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0]
                    .screens
                    .threads
                    .cached_runs
                    .insert(run.id.clone(), (answered, vec![]));
                cx.notify();
            })
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        let shown = visual_cx.debug_bounds("run-card-result");
        assert!(
            shown.is_some_and(|b| b.size.height > px(30.0)),
            "the card shows what the run answered"
        );
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.projects[0].tab = crate::app::Tab::Runs;
                let runs = &mut app.projects[0].screens.runs;
                runs.select_run(run.id.clone());
                runs.select_node_for_test("gate");
                runs.set_center_tab_for_test(1);
                cx.notify();
            })
        });
        visual_cx.run_until_parked();
        visual_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            visual_cx.debug_bounds("runs-gate-hint").is_none(),
            "an ended run has no actions to point at"
        );
    }
}
