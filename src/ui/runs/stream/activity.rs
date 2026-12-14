//! Consecutive reasoning and tool calls share one expandable activity summary.

use super::*;
use crate::theme::px;
use crate::ui::activity::Summary;

pub(super) struct Group {
    pub start: usize,
    pub end: usize,
    pub summary: Summary,
    pub live: bool,
}

pub(super) fn is_activity(entry: &Entry) -> bool {
    matches!(entry, Entry::Thinking(_) | Entry::Tool(_))
}

pub(super) fn owner_running(status: RunStatus, node: &NodeState, shown: Option<&LogFile>) -> bool {
    if !status.is_active() {
        return false;
    }
    let Some(shown) = shown else {
        return node
            .agent_instances
            .iter()
            .any(|instance| instance.status == InstanceStatus::Running)
            || (node.agent_instances.is_empty() && node.status == NodeStatus::Running);
    };
    if let Some(instance) = node.agent_instances.get(shown.instance as usize) {
        return instance.status == InstanceStatus::Running && instance.dispatch == shown.round;
    }
    let round = if node.agent_log_round == 0 {
        node.round
    } else {
        node.agent_log_round
    };
    node.agent_instances.is_empty()
        && node.status == NodeStatus::Running
        && shown.instance == 0
        && shown.round == round
}

pub(super) fn attempt_running(entries: &[Entry], owner_active: bool) -> bool {
    owner_active
        && !entries
            .iter()
            .any(|entry| matches!(entry, Entry::Finished { .. }))
}

pub(super) fn group(entries: &[Entry], start: usize, owner_active: bool) -> Group {
    debug_assert!(is_activity(&entries[start]));
    let end = start
        + entries[start..]
            .iter()
            .take_while(|entry| is_activity(entry))
            .count();
    let mut summary = Summary::default();
    for entry in &entries[start..end] {
        if let Entry::Tool(tool) = entry {
            summary.tool(
                &tool.name,
                tool.state == ToolState::Running,
                tool.state == ToolState::Failed,
            );
        }
    }
    let live = summary.live(owner_active, end == entries.len());
    Group {
        start,
        end,
        summary,
        live,
    }
}

pub(super) fn render_group(
    runs: &State,
    entries: &[Entry],
    group: &Group,
    entry_key: &str,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let fold_key = format!("{entry_key}:activity");
    let default_open = group.summary.failed > 0;
    let open = runs.fold_open(&fold_key, default_open);
    let root_fold = root.to_path_buf();
    let toggle_selector = format!("runs-activity-toggle-{fold_key}");
    let details_selector = format!("runs-activity-details-{fold_key}");
    let label = group.summary.label(locale, group.live);
    let color = if default_open {
        theme::tone_colors(Tone::Danger, cx).fg
    } else {
        s.muted
    };
    let mut content = v_flex().w_full().min_w_0().gap(px(8.0)).child(
        h_flex()
            .items_center()
            .gap(px(6.0))
            .child(
                Button::new(SharedString::from(format!("activity-{fold_key}")))
                    .debug_selector(move || toggle_selector.clone())
                    .ghost()
                    .xsmall()
                    .text_color(color)
                    .icon(if open {
                        theme::icon::CHEVRON_DOWN
                    } else {
                        theme::icon::CHEVRON_RIGHT
                    })
                    .label(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(index) = app.entry_index(&root_fold) {
                            app.projects[index]
                                .screens
                                .runs
                                .toggle_fold(fold_key.clone(), default_open);
                            cx.notify();
                        }
                    })),
            )
            .when(group.live, |row| row.child(Spinner::new().xsmall())),
    );
    if open {
        let mut details = v_flex()
            .debug_selector(move || details_selector.clone())
            .w_full()
            .min_w_0()
            .pl(px(16.0))
            .border_l_1()
            .border_color(s.border)
            .gap(px(8.0));
        let prefix = entry_key
            .rsplit_once(':')
            .map_or(entry_key, |(prefix, _)| prefix);
        for (offset, entry) in entries[group.start..group.end].iter().enumerate() {
            let index = group.start + offset;
            let key = format!("{prefix}:{index}");
            details = details.child(render_chat_entry(
                runs,
                entry,
                &key,
                group.live && index + 1 == group.end,
                root,
                locale,
                cx,
            ));
        }
        content = content.child(details);
    }
    content.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::px;

    fn tool(name: &str, state: ToolState) -> Entry {
        Entry::Tool(Tool {
            name: name.into(),
            summary: "detail".into(),
            input: "input".into(),
            output: None,
            state,
        })
    }

    fn finished() -> Entry {
        Entry::Finished {
            failed: false,
            turns: None,
            cost: None,
            message: None,
        }
    }

    #[test]
    fn activity_keeps_text_and_transcript_notices_as_boundaries() {
        let entries = vec![
            Entry::Started {
                model: "model".into(),
            },
            Entry::Thinking("plan".into()),
            tool("Read", ToolState::Done),
            tool("Glob", ToolState::Done),
            Entry::Text("message".into()),
            tool("command", ToolState::Done),
            Entry::Raw("raw".into()),
            tool("Edit", ToolState::Done),
            Entry::Cut,
            Entry::Thinking("more".into()),
            Entry::Full,
            tool("unknown", ToolState::Done),
            finished(),
        ];
        let mut ranges = Vec::new();
        let mut index = 0;
        while index < entries.len() {
            if is_activity(&entries[index]) {
                let current = group(&entries, index, false);
                ranges.push(index..current.end);
                index = current.end;
            } else {
                index += 1;
            }
        }
        assert_eq!(ranges, [1..4, 5..6, 7..8, 9..10, 11..12]);
    }

    #[test]
    fn every_concurrent_tool_contributes_to_group_liveness() {
        let mut entries = vec![
            tool("Read", ToolState::Running),
            tool("Glob", ToolState::Done),
            Entry::Text("message while first tool runs".into()),
        ];
        assert!(group(&entries, 0, true).live);
        entries[0] = tool("Read", ToolState::Done);
        assert!(!group(&entries, 0, true).live);
        assert!(!group(&entries, 0, false).live);
    }

    #[test]
    fn a_terminal_attempt_overrides_unfinished_tool_state() {
        let mut entries = vec![tool("command", ToolState::Running)];
        assert!(group(&entries, 0, true).live);
        assert!(!group(&entries, 0, false).live);
        entries.push(finished());
        assert!(!attempt_running(&entries, true));
        assert!(!group(&entries, 0, attempt_running(&entries, true)).live);
    }

    #[test]
    fn selected_log_requires_its_own_running_instance_and_current_dispatch() {
        let mut node = NodeState::new("agent");
        node.status = NodeStatus::Running;
        node.round = 2;
        node.agent_log_round = 3;
        node.agent_instances = vec![
            AgentInstance {
                status: InstanceStatus::Finished,
                dispatch: 3,
                ..Default::default()
            },
            AgentInstance {
                status: InstanceStatus::Running,
                dispatch: 4,
                ..Default::default()
            },
        ];
        let selected = |instance, round| LogFile { instance, round };
        assert!(owner_running(
            RunStatus::Running,
            &node,
            Some(&selected(1, 4))
        ));
        assert!(!owner_running(
            RunStatus::Running,
            &node,
            Some(&selected(1, 3))
        ));
        assert!(!owner_running(
            RunStatus::Running,
            &node,
            Some(&selected(0, 3))
        ));
        assert!(!owner_running(
            RunStatus::Running,
            &node,
            Some(&selected(2, 4))
        ));
        let incomplete = vec![tool("command", ToolState::Running)];
        assert!(
            !group(
                &incomplete,
                0,
                owner_running(RunStatus::Running, &node, Some(&selected(1, 3))),
            )
            .live
        );
        node.status = NodeStatus::AwaitingAnswer;
        assert!(owner_running(
            RunStatus::Running,
            &node,
            Some(&selected(1, 4))
        ));
        for status in [
            RunStatus::Interrupted,
            RunStatus::Succeeded,
            RunStatus::Failed,
            RunStatus::Cancelled,
        ] {
            assert!(!owner_running(status, &node, Some(&selected(1, 4))));
            assert!(!owner_running(status, &node, None));
        }
    }

    #[test]
    fn logs_without_instance_records_match_the_nodes_log_round() {
        let mut node = NodeState::new("agent");
        node.status = NodeStatus::Running;
        node.round = 2;
        node.agent_log_round = 3;
        assert!(owner_running(
            RunStatus::Running,
            &node,
            Some(&LogFile {
                instance: 0,
                round: 3
            })
        ));
        assert!(!owner_running(
            RunStatus::Running,
            &node,
            Some(&LogFile {
                instance: 0,
                round: 2
            })
        ));
        assert!(!owner_running(
            RunStatus::Running,
            &node,
            Some(&LogFile {
                instance: 1,
                round: 3
            })
        ));
        assert!(owner_running(RunStatus::Running, &node, None));
        node.agent_log_round = 0;
        assert!(owner_running(
            RunStatus::Running,
            &node,
            Some(&LogFile {
                instance: 0,
                round: 2
            })
        ));
    }

    #[test]
    fn trailing_reasoning_and_completed_tools_stay_live_until_the_attempt_finishes() {
        for entry in [
            Entry::Thinking("plan".into()),
            tool("Read", ToolState::Done),
        ] {
            let mut entries = vec![entry];
            assert!(group(&entries, 0, true).live);
            assert!(!group(&entries, 0, false).live);
            entries.push(Entry::Text("done".into()));
            assert!(!group(&entries, 0, true).live);
        }
    }

    #[test]
    fn failed_groups_default_open_and_keep_an_explicit_fold_choice() {
        let entries = vec![
            tool("Bash", ToolState::Failed),
            tool("Read", ToolState::Done),
        ];
        let current = group(&entries, 0, false);
        assert_eq!(current.summary.failed, 1);
        let key = "run:one:chat:node:0:0:0:activity";
        let mut runs = State::default();
        assert!(runs.fold_open(key, current.summary.failed > 0));
        runs.toggle_fold(key.into(), true);
        assert!(!runs.fold_open(key, true));
        runs.toggle_fold(key.into(), true);
        assert!(runs.fold_open(key, true));
    }

    #[gpui_kit::test]
    fn activity_groups_render_and_expand_in_every_language_and_theme(cx: &mut TestAppContext) {
        use crate::project::{Registry, ThemePreference};
        use crate::run::fake::{Scripted, ScriptedGit, one_agent, seeded};

        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(ThemePreference::Dark, cx);
        });
        let seed = seeded("runs-activity-render", one_agent);
        let mut run = crate::run::prepare(
            &seed.ws.store,
            &ScriptedGit::default(),
            &seed.task,
            &seed.flow,
        )
        .unwrap();
        run.status = RunStatus::Succeeded;
        run.nodes[0].status = NodeStatus::Succeeded;
        seed.ws.store.save_run(&run).unwrap();
        let root = seed.dir.0.clone();
        let logs = root.join(".saio/runs").join(&run.id);
        std::fs::create_dir_all(&logs).unwrap();
        let lines = [
            r#"{"type":"system","subtype":"init","model":"m"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Plan"},{"type":"tool_use","id":"read","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"read","content":"text"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Testing"},{"type":"tool_use","id":"cmd","name":"Bash","input":{"command":"cargo test"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"cmd","is_error":true,"content":"failed"}]}}"#,
            r#"{"type":"result","subtype":"success"}"#,
        ];
        let long_output = (0..100)
            .map(|line| format!("L{line:03}"))
            .collect::<Vec<_>>()
            .join("\n");
        let result = serde_json::json!({"type":"user","message":{"content":[{
            "type":"tool_result","tool_use_id":"read","content":long_output,
        }]}})
        .to_string();
        std::fs::write(
            logs.join("a-0-0.jsonl"),
            lines.join("\n").replace(lines[2], &result),
        )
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
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = window.read_with(visual_cx, |root, _| {
            root.view().clone().downcast::<SaioApp>().unwrap()
        });
        let read_key = format!("run:{}:chat:a:0:0:1:activity", run.id);
        let failed_key = format!("run:{}:chat:a:0:0:4:activity", run.id);
        let read_toggle: &'static str =
            Box::leak(format!("runs-activity-toggle-{read_key}").into_boxed_str());
        let failed_toggle: &'static str =
            Box::leak(format!("runs-activity-toggle-{failed_key}").into_boxed_str());
        let read_details: &'static str =
            Box::leak(format!("runs-activity-details-{read_key}").into_boxed_str());
        let failed_details: &'static str =
            Box::leak(format!("runs-activity-details-{failed_key}").into_boxed_str());
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let click = |vcx: &mut VisualTestContext, selector: &'static str| {
            let at = vcx.debug_bounds(selector).unwrap().center();
            vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            draw(vcx);
        };
        for preference in [ThemePreference::Light, ThemePreference::Dark] {
            for locale in Locale::ALL {
                visual_cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.set_theme(preference, Some(window), cx);
                        app.locale = locale;
                        app.projects[0].tab = crate::app::Tab::Runs;
                        let runs = &mut app.projects[0].screens.runs;
                        runs.selected = Some(run.id.clone());
                        runs.node = Some("a".into());
                        runs.tab = Tab::Agent;
                        runs.folds.clear();
                        runs.stale = true;
                        cx.notify();
                    });
                });
                draw(visual_cx);
                assert!(visual_cx.debug_bounds(read_toggle).is_some());
                assert!(visual_cx.debug_bounds(failed_toggle).is_some());
                assert!(visual_cx.debug_bounds(read_details).is_none());
                assert!(visual_cx.debug_bounds(failed_details).is_some());
                app.read_with(visual_cx, |app, _| {
                    let entries = &app.projects[0].screens.runs.data.as_ref().unwrap().log.chat;
                    let failed = group(entries, 4, false);
                    let label = failed.summary.label(locale, failed.live);
                    let failure = locale.format("activity.failed.one", &[("count", "1")]);
                    assert!(label.contains(&failure));
                });
                click(visual_cx, read_toggle);
                assert!(visual_cx.debug_bounds(read_details).is_some());
                click(visual_cx, read_toggle);
                assert!(visual_cx.debug_bounds(read_details).is_none());
                click(visual_cx, read_toggle);
                assert!(visual_cx.debug_bounds(read_details).is_some());
                click(visual_cx, failed_toggle);
                assert!(visual_cx.debug_bounds(failed_details).is_none());
                click(visual_cx, failed_toggle);
                assert!(visual_cx.debug_bounds(failed_details).is_some());
                app.read_with(visual_cx, |app, _| assert!(app.toasts.is_empty()));
            }
        }
        let read_tool_key = format!("run:{}:chat:a:0:0:2", run.id);
        let output_selector: &'static str =
            Box::leak(format!("runs-tool-output-{read_tool_key}").into_boxed_str());
        let content_selector: &'static str =
            Box::leak(format!("runs-tool-output-content-{read_tool_key}").into_boxed_str());
        visual_cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let runs = &mut app.projects[0].screens.runs;
                runs.folds.insert(read_key.clone(), true);
                runs.folds.insert(read_tool_key.clone(), true);
                runs.folds.insert(failed_key.clone(), false);
                cx.notify();
            });
        });
        draw(visual_cx);
        let viewport = visual_cx.debug_bounds(output_selector).unwrap();
        let content_before = visual_cx.debug_bounds(content_selector).unwrap();
        assert!(viewport.size.height <= px(crate::ui::activity::OUTPUT_MAX_HEIGHT));
        assert!(content_before.size.height > viewport.size.height);
        visual_cx.simulate_event(ScrollEvent {
            position: viewport.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-10000.0))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        draw(visual_cx);
        let content_after = visual_cx.debug_bounds(content_selector).unwrap();
        assert!(content_after.origin.y < content_before.origin.y);
        assert!(content_after.bottom() <= viewport.bottom() + px(1.0));
        app.read_with(visual_cx, |app, _| {
            let entries = &app.projects[0].screens.runs.data.as_ref().unwrap().log.chat;
            assert!(matches!(&entries[2], Entry::Tool(tool) if tool.output.as_deref() == Some(long_output.as_str())));
        });
    }
}
