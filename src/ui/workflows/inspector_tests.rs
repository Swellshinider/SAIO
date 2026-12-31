//! The side inspector's tabs: what each kind shows, where an issue leads and what the header
//! and the group panel do.

use super::inspector_tabs::{FlowTab, StepTab, Target, issue_target};
use super::*;
use crate::project::{
    self,
    tests::{Scratch, plain},
};
use core::prelude::v1::test;
use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

fn issue(code: IssueCode, params: &[(&'static str, &str)]) -> FlowIssue {
    FlowIssue {
        code,
        severity: Severity::Error,
        node_id: Some("step".into()),
        params: params.iter().map(|(n, v)| (*n, (*v).to_owned())).collect(),
    }
}

#[test]
fn every_issue_leads_to_the_tab_that_holds_its_field() {
    use IssueCode as C;
    use StepTab::{Configure, Execution};
    let agent = FlowNode::new("step", NodeKind::Agent);
    for code in IssueCode::ALL {
        let expected = match code {
            C::EmptyFlow | C::NoTerminal => Target::Flow(FlowTab::General),
            C::InvalidSettings | C::ConcurrencyExceeded => Target::Flow(FlowTab::Limits),
            C::ReworkUnbounded | C::LoopBack => Target::Flow(FlowTab::Rework),
            C::Cycle | C::Disconnected | C::LoopNested | C::LoopShared => Target::Step(Execution),
            C::PerItemWithoutFanout
            | C::MissingProfile
            | C::InvalidSpawn
            | C::InvalidCondition
            | C::InvalidNodeConfig
            | C::LoopNoTarget
            | C::WillNotStart
            | C::PermissionNotEnforceable => Target::Step(Configure),
        };
        assert_eq!(
            issue_target(&issue(code, &[]), Some(&agent)),
            expected,
            "{code:?}"
        );
    }
    assert_eq!(
        issue_target(
            &issue(C::PermissionNotEnforceable, &[("conflict", "true")]),
            Some(&agent)
        ),
        Target::Step(Execution)
    );

    // A way back that is a branch of the step is fixed in the step.
    let mut check = FlowNode::new("step", NodeKind::Condition);
    check.config.condition = default_condition_config(None);
    check.config.condition.branches[0].target = "back".into();
    for (code, name) in [(C::ReworkUnbounded, "to"), (C::LoopBack, "loop")] {
        let found = issue_target(&issue(code, &[(name, "back")]), Some(&check));
        assert_eq!(found, Target::Step(Configure), "{code:?}");
    }
    // The agent that resolves conflicts is chosen in Execution.
    let mut join = FlowNode::new("step", NodeKind::Integration);
    join.config.on_conflict = ConflictPolicy::AgentReview;
    join.config.conflict_profile_id = Some("fixer".into());
    let missing = issue(C::MissingProfile, &[("profile", "fixer")]);
    assert_eq!(issue_target(&missing, Some(&join)), Target::Step(Execution));
    for (rule, tab) in [
        ("conflict_agent_files", Execution),
        ("publish_needs_writer", Execution),
        ("decision_options", Configure),
    ] {
        let refused = issue(C::WillNotStart, &[("rule", rule)]);
        assert_eq!(issue_target(&refused, Some(&agent)), Target::Step(tab));
    }
    // A step without the tab shows it in Configure.
    let picker = FlowNode::new("step", NodeKind::TaskPicker);
    let alone = issue(C::Disconnected, &[]);
    assert_eq!(issue_target(&alone, Some(&picker)), Target::Step(Configure));
}

struct Editor<'a> {
    app: Entity<SaioApp>,
    cx: &'a mut VisualTestContext,
}

impl Editor<'_> {
    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        self.cx.run_until_parked();
    }

    /// Changes the open editor and draws it.
    fn with<T>(&mut self, change: impl FnOnce(&mut Editing) -> T) -> T {
        let out = self.cx.update(|_, cx| {
            self.app.update(cx, |app, cx| {
                cx.notify();
                change(app.workflows_ui.editing.as_mut().unwrap())
            })
        });
        self.draw();
        out
    }

    fn open(&mut self, input: FlowInput) {
        self.cx.update(|_, cx| {
            self.app.update(cx, |app, cx| {
                app.global_view = crate::app::GlobalView::Workflows;
                app.workflows_ui.open_template(input);
                cx.notify();
            });
        });
        self.draw();
    }

    fn select(&mut self, id: &str) {
        self.with(|ed| {
            ed.selected.only(Some(id.into()));
            ed.step_inputs = None;
        });
        self.draw();
    }

    fn click(&mut self, id: &'static str) {
        let at = self.cx.debug_bounds(id).expect(id).center();
        self.cx.simulate_click(at, Modifiers::default());
        self.draw();
    }

    fn shows(&mut self, id: &'static str) -> bool {
        self.cx.debug_bounds(id).is_some()
    }
}

fn editor<'a>(cx: &'a mut TestAppContext, dir: &Scratch) -> Editor<'a> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::app::bind_keys(cx);
        theme::install(crate::project::ThemePreference::Dark, cx);
    });
    let ws = project::create(&dir.0, plain("Demo")).unwrap();
    let app_db = crate::run::fake::ready_app_db_at(&dir.0);
    let fake = crate::run::fake::Scripted::shared();
    let factory: crate::app::BackendFactory = std::sync::Arc::new(move |_| fake.clone());
    let root = dir.0.clone();
    let (window, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            SaioApp::new_for_test(
                root.clone(),
                Some(ws),
                Locale::English,
                crate::project::Registry::default(),
                factory,
                app_db,
                cx,
            )
        });
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = window.read_with(cx, |root, _| {
        root.view().clone().downcast::<SaioApp>().unwrap()
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(1200.0)));
    Editor { app, cx }
}

fn flow(nodes: Vec<FlowNode>) -> FlowInput {
    FlowInput {
        name: "Tabs".into(),
        description: String::new(),
        nodes,
        rework_edges: vec![],
        settings: FlowSettings::default(),
    }
}

#[gpui_kit::test]
fn each_kind_has_its_tabs_and_the_choice_is_kept(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-tabs-kinds");
    let mut ed = editor(cx, &dir);
    let nodes = NodeKind::ALL
        .into_iter()
        .map(|kind| FlowNode::new(kind.key(), kind))
        .collect();
    ed.open(flow(nodes));
    for kind in NodeKind::ALL {
        ed.select(kind.key());
        for tab in [StepTab::Configure, StepTab::Data, StepTab::Execution] {
            ed.with(|ed| ed.step_tab = tab);
            let has = StepTab::of(kind).contains(&tab);
            let id = match tab {
                StepTab::Configure => "wf-tab-configure",
                StepTab::Data => "wf-tab-data",
                StepTab::Execution => "wf-tab-execution",
            };
            assert_eq!(ed.shows(id), has, "{kind:?} {tab:?}");
            let body = match tab.shown(kind) {
                StepTab::Configure => "wf-step-configure",
                StepTab::Data => "wf-step-handoff",
                StepTab::Execution => "wf-step-execution",
            };
            let drawn = ed.cx.debug_bounds(body).expect(body);
            assert!(drawn.size.height > gpui_kit::px(0.0), "{kind:?} {tab:?}");
        }
    }

    // The picker has no Execution tab, and choosing it elsewhere is not forgotten.
    ed.select(NodeKind::Agent.key());
    ed.click("wf-tab-execution");
    ed.select(NodeKind::TaskPicker.key());
    assert!(ed.shows("wf-step-configure"));
    ed.select(NodeKind::Command.key());
    assert!(ed.shows("wf-step-execution"));

    ed.click("wf-tab-data");
    let old = NodeKind::Command.key();
    ed.with(|ed| {
        let at = ed.form.nodes.iter().position(|n| n.node.id == old).unwrap();
        assert!(ed.form.rename_node(at, "renamed"));
        ed.renamed(old, "renamed");
        ed.step_inputs = None;
    });
    ed.draw();
    assert!(ed.shows("wf-step-handoff"));
    // Undo takes the edit back and leaves the tab.
    ed.cx.update(|window, cx| {
        let open = ed.app.read(cx).workflows_ui.editing.as_ref().unwrap();
        open.canvas.focus_handle().unwrap().focus(window, cx);
    });
    #[cfg(not(target_os = "macos"))]
    let undo = "ctrl-z";
    #[cfg(target_os = "macos")]
    let undo = "cmd-z";
    ed.cx.simulate_keystrokes(undo);
    ed.draw();
    ed.with(|ed| {
        assert!(!ed.form.ids().contains(&"renamed".to_owned()));
        assert_eq!(ed.step_tab, StepTab::Data);
    });

    // The icon beside a label shows the explanation when pressed.
    ed.select(NodeKind::TestPipeline.key());
    ed.click("wf-tab-configure");
    assert!(!ed.shows("wf-tip-text"));
    ed.click("wf-tip-wf-commands");
    assert!(ed.shows("wf-tip-text"));

    ed.with(|ed| ed.step_tab = StepTab::Data);
    let mut next = Editing::blank();
    ed.with(|old| next.carry(old));
    assert_eq!(next.step_tab, StepTab::Data);
}

#[gpui_kit::test]
fn an_issue_opens_the_tab_that_holds_its_field(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-tabs-issues");
    let mut ed = editor(cx, &dir);
    let mut lost = FlowNode::new("lost", NodeKind::Agent);
    lost.depends_on = vec!["start".into()];
    let mut input = flow(vec![FlowNode::new("start", NodeKind::Join), lost]);
    input.settings.budget_usd = Some(-1.0);
    ed.open(input);

    // The workflow's own tabs carry a marker and their issue opens them.
    assert!(ed.shows("wf-tab-mark-limits"));
    ed.click("wf-issue-invalid_settings");
    assert!(ed.with(|ed| ed.flow_tab == FlowTab::Limits));
    assert!(ed.shows("wf-tip-wf-budget"));

    ed.with(|ed| ed.step_tab = StepTab::Data);
    ed.click("wf-issue-missing_profile");
    assert!(ed.with(|ed| ed.selected.as_deref() == Some("lost")));
    assert!(ed.shows("wf-step-configure"));
    assert!(ed.shows("wf-tab-mark-configure"));
    assert!(ed.shows("wf-issue-missing_profile"));
}

#[gpui_kit::test]
fn the_step_menu_moves_copies_and_deletes_and_a_group_has_its_own_panel(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-tabs-menu");
    let mut ed = editor(cx, &dir);
    ed.open(flow(vec![
        FlowNode::new("a", NodeKind::Join),
        FlowNode::new("b", NodeKind::Join),
    ]));
    let ids = |ed: &mut Editor| ed.with(|ed| ed.form.ids());
    let pick = |ed: &mut Editor, downs: usize| {
        ed.click("wf-step-menu");
        for _ in 0..downs {
            ed.cx.simulate_keystrokes("down");
        }
        ed.cx.simulate_keystrokes("enter");
        ed.draw();
    };

    ed.select("b");
    pick(&mut ed, 1); // Move up
    assert_eq!(ids(&mut ed), ["b", "a"]);
    pick(&mut ed, 1); // Move down, the first one that is enabled.
    assert_eq!(ids(&mut ed), ["a", "b"]);
    pick(&mut ed, 2); // Copy
    let copied = ed
        .app
        .read_with(ed.cx, |app, _| app.workflows_ui.clipboard.is_some());
    assert!(copied);
    pick(&mut ed, 3); // Delete
    assert_eq!(ids(&mut ed), ["a"]);

    ed.open(flow(vec![
        FlowNode::new("a", NodeKind::Join),
        FlowNode::new("b", NodeKind::Join),
    ]));
    ed.with(|ed| {
        ed.selected.only(Some("a".into()));
        ed.selected.toggle("b");
    });
    assert!(ed.shows("wf-selection-copy"));
    assert!(!ed.shows("wf-tab-configure"));
    ed.click("wf-selection-delete");
    assert!(ids(&mut ed).is_empty());
}

/// Asserts that `id` is drawn and does not stick out of the panel on the right.
fn inside(ed: &mut Editor, id: &'static str, what: &str) {
    let body = ed.cx.debug_bounds("wf-tab-body").unwrap();
    assert!(body.size.width <= gpui_kit::px(MIN_PANEL), "{body:?}");
    let at = ed.cx.debug_bounds(id).expect(id);
    assert!(at.right() <= body.right(), "{id} {what} {at:?} {body:?}");
}

fn set_locale(ed: &mut Editor, locale: Locale) {
    ed.cx.update(|_, cx| {
        ed.app.update(cx, |app, _| app.locale = locale);
    });
}

#[gpui_kit::test]
fn the_narrowest_panel_fits_its_tabs_and_header_in_every_language(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-tabs-narrow");
    let mut ed = editor(cx, &dir);
    // Narrow enough for the panel to stop at its minimum.
    ed.cx
        .simulate_resize(gpui_kit::size(gpui_kit::px(540.0), gpui_kit::px(900.0)));
    let mut agent = FlowNode::new("agent", NodeKind::Agent);
    agent.spawn.max_instances = 3;
    let mut nodes: Vec<FlowNode> = NodeKind::ALL
        .into_iter()
        .map(|kind| FlowNode::new(kind.key(), kind))
        .filter(|n| n.kind != NodeKind::Agent)
        .collect();
    nodes.push(agent);
    // A saved workflow, so that Versions is there, then broken for markers on two tabs.
    let saved = ed.cx.update(|_, cx| {
        let app = ed.app.read(cx);
        let store = app.app_store.as_ref().unwrap();
        store
            .create_flow(flow(vec![FlowNode::new("a", NodeKind::Join)]))
            .unwrap()
    });
    ed.open(flow(nodes.clone()));
    ed.cx.update(|_, cx| {
        ed.app.update(cx, |app, cx| {
            app.workflows_ui.editing = Some(Editing::from_definition(&saved));
            cx.notify();
        });
    });
    ed.draw();
    ed.with(|ed| {
        ed.form.settings.budget_usd = Some(-1.0);
        ed.form.edges.push(ReworkEdge {
            from: "a".into(),
            to: "a".into(),
            max_loops: 1,
        });
    });
    for locale in Locale::ALL {
        set_locale(&mut ed, locale);
        ed.draw();
        for mark in ["wf-tab-mark-limits", "wf-tab-mark-rework"] {
            assert!(ed.shows(mark), "{mark}");
        }
        for tab in [
            "wf-tab-general",
            "wf-tab-limits",
            "wf-tab-rework",
            "wf-tab-versions",
        ] {
            inside(&mut ed, tab, &format!("{locale:?}"));
        }
    }

    ed.open(flow(nodes));
    for locale in Locale::ALL {
        set_locale(&mut ed, locale);
        for kind in NodeKind::ALL {
            let id = if kind == NodeKind::Agent {
                "agent"
            } else {
                kind.key()
            };
            ed.with(|ed| ed.step_tab = StepTab::Configure);
            ed.select(id);
            let what = format!("{kind:?} {locale:?}");
            inside(&mut ed, "wf-step-menu", &what);
            for tab in StepTab::of(kind) {
                let tab = match tab {
                    StepTab::Configure => "wf-tab-configure",
                    StepTab::Data => "wf-tab-data",
                    StepTab::Execution => "wf-tab-execution",
                };
                inside(&mut ed, tab, &what);
            }
            if kind == NodeKind::Agent {
                for row in ["wf-data-prompt_template", "wf-tip-wf-min", "wf-tip-wf-max"] {
                    inside(&mut ed, row, &what);
                }
            }
        }
    }
}

#[gpui_kit::test]
fn a_short_window_scrolls_the_body_alone(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-tabs-short");
    let mut ed = editor(cx, &dir);
    let height = gpui_kit::px(500.0);
    ed.cx
        .simulate_resize(gpui_kit::size(gpui_kit::px(1200.0), height));
    let mut publish = FlowNode::new("publish", NodeKind::SourceControl);
    publish.config.merge_pr = true;
    ed.open(flow(vec![publish]));
    ed.select("publish");
    let body = ed.cx.debug_bounds("wf-tab-body").unwrap();
    assert!(body.bottom() <= height, "{body:?}");
    let fields = ed.cx.debug_bounds("wf-step-configure").unwrap();
    assert!(fields.size.height > body.size.height, "{fields:?} {body:?}");

    // Many issues do not push the tabs off screen.
    let broken = (0..15)
        .map(|i| FlowNode::new(format!("step-{i}"), NodeKind::Agent))
        .collect();
    ed.open(flow(broken));
    let tab = ed.cx.debug_bounds("wf-tab-general").unwrap();
    let body = ed.cx.debug_bounds("wf-tab-body").unwrap();
    assert!(
        tab.bottom() < body.bottom() && body.bottom() <= height,
        "{tab:?} {body:?}"
    );
    assert!(body.size.height > gpui_kit::px(60.0), "{body:?}");
}

#[gpui_kit::test]
fn every_step_stopped_by_a_timeout_offers_it(cx: &mut TestAppContext) {
    use NodeKind as K;
    let dir = Scratch::new("wf-tabs-timeout");
    let mut ed = editor(cx, &dir);
    ed.open(flow(
        K::ALL
            .into_iter()
            .map(|kind| FlowNode::new(kind.key(), kind))
            .collect(),
    ));
    ed.with(|ed| ed.step_tab = StepTab::Execution);
    for kind in K::ALL {
        // A condition asks an agent only in a mode a new one does not have.
        let offered = matches!(
            kind,
            K::Agent | K::TestPipeline | K::Integration | K::SourceControl | K::Command | K::GitHub
        );
        if kind == K::TaskPicker {
            continue;
        }
        ed.select(kind.key());
        assert_eq!(ed.shows("wf-step-timeout"), offered, "{kind:?}");
    }
}

fn placeholder_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).presentation().placeholder().to_string()
}

#[gpui_kit::test]
fn an_optional_limit_left_empty_says_there_is_none_in_the_current_language(
    cx: &mut TestAppContext,
) {
    let dir = Scratch::new("wf-no-limit");
    let mut ed = editor(cx, &dir);
    ed.open(flow(vec![FlowNode::new("a", NodeKind::Command)]));
    ed.select("a");
    for (locale, text) in [
        (Locale::English, "No limit"),
        (Locale::PortugueseBrazil, "Sem limite"),
    ] {
        set_locale(&mut ed, locale);
        ed.draw();
        ed.cx.update(|_, cx| {
            let open = ed.app.read(cx).workflows_ui.editing.as_ref().unwrap();
            let budget = &open.flow_inputs.as_ref().unwrap().budget_usd;
            let timeout = &open.step_inputs.as_ref().unwrap().timeout;
            assert_eq!(placeholder_of(budget, cx), text);
            assert_eq!(placeholder_of(timeout, cx), text);
        });
    }
}

#[gpui_kit::test]
fn the_canvas_takes_the_keyboard_when_it_appears_and_not_from_a_text_field(
    cx: &mut TestAppContext,
) {
    #[cfg(not(target_os = "macos"))]
    let paste = "ctrl-v";
    #[cfg(target_os = "macos")]
    let paste = "cmd-v";
    let count = |ed: &mut Editor| ed.with(|ed| ed.form.nodes.len());
    let dir = Scratch::new("wf-focus");
    let mut ed = editor(cx, &dir);
    ed.open(flow(vec![FlowNode::new("a", NodeKind::Join)]));
    ed.cx.update(|_, cx| {
        ed.app.update(cx, |app, _| {
            let open = app.workflows_ui.editing.as_mut().unwrap();
            open.selected.only(Some("a".into()));
            app.workflows_ui.copy_steps(None);
        });
    });
    ed.cx.simulate_keystrokes(paste);
    ed.draw();
    assert_eq!(count(&mut ed), 2, "just opened");

    let show = |ed: &mut Editor, view| {
        ed.cx.update(|window, cx| {
            ed.app.update(cx, |app, cx| {
                window.focus(&app.focus_handle(), cx);
                app.global_view = view;
                cx.notify();
            });
        });
        ed.draw();
    };
    show(&mut ed, crate::app::GlobalView::AgentsHub);
    show(&mut ed, crate::app::GlobalView::Workflows);
    ed.cx.simulate_keystrokes(paste);
    ed.draw();
    assert_eq!(count(&mut ed), 3, "back on the screen");

    ed.with(revert_edits);
    ed.with(|ed| assert_eq!(ed.form.nodes.len(), 1));
    ed.cx.simulate_keystrokes(paste);
    ed.draw();
    assert_eq!(count(&mut ed), 2, "a rebuilt editor keeps the keyboard");

    ed.with(|ed| ed.selected.only(None));
    let name = ed.with(|ed| ed.flow_inputs.as_ref().unwrap().name.clone());
    ed.cx
        .update(|window, cx| name.update(cx, |input, cx| input.focus(window, cx)));
    ed.draw();
    ed.draw();
    ed.cx.update(|window, cx| {
        assert!(name.read(cx).focus_handle(cx).is_focused(window));
    });
}

#[gpui_kit::test]
fn a_new_canvas_waits_for_a_dialog_and_leaves_a_text_field_alone(cx: &mut TestAppContext) {
    let dir = Scratch::new("wf-focus-blocked");
    let mut ed = editor(cx, &dir);
    let one = |id: &str| flow(vec![FlowNode::new(id, NodeKind::Join)]);
    ed.open(one("a"));
    let name = ed.with(|ed| ed.flow_inputs.as_ref().unwrap().name.clone());
    ed.cx
        .update(|window, cx| name.update(cx, |input, cx| input.focus(window, cx)));
    ed.draw();

    // Another workflow replaces the one whose field was focused.
    ed.open(one("b"));
    let canvas = ed.with(|ed| ed.canvas.focus_handle().unwrap());
    ed.cx.update(|window, _| assert!(canvas.is_focused(window)));

    // A dialog up as the canvas appears keeps the keyboard.
    ed.cx.update(|window, cx| {
        ed.app.update(cx, |app, cx| {
            window.focus(&app.focus_handle(), cx);
            app.workflows_ui.open_template(one("c"));
            app.workflows_ui.editing.as_mut().unwrap().confirm_leave = true;
            cx.notify();
        });
    });
    ed.draw();
    ed.draw();
    let canvas = ed.with(|ed| ed.canvas.focus_handle().unwrap());
    ed.cx
        .update(|window, _| assert!(!canvas.is_focused(window)));
    ed.with(|ed| ed.confirm_leave = false);

    // With a field focused as it appears, the canvas does not take over later.
    ed.cx.update(|window, cx| {
        ed.app
            .update(cx, |app, cx| app.open_sidebar_search(window, cx));
    });
    ed.draw();
    ed.open(one("d"));
    let canvas = ed.with(|ed| ed.canvas.focus_handle().unwrap());
    ed.cx.update(|window, cx| {
        assert!(!canvas.is_focused(window));
        let root = ed.app.read(cx).focus_handle();
        window.focus(&root, cx);
    });
    ed.draw();
    ed.draw();
    ed.cx
        .update(|window, _| assert!(!canvas.is_focused(window)));
}

#[gpui_kit::test]
fn an_empty_project_budget_says_there_is_no_limit(cx: &mut TestAppContext) {
    let dir = Scratch::new("budget-no-limit");
    let mut ed = editor(cx, &dir);
    ed.cx.update(|_, cx| {
        ed.app.update(cx, |app, cx| {
            app.global_view = crate::app::GlobalView::Project;
            app.projects[0].tab = crate::app::Tab::Settings;
            app.projects[0].settings_tab = crate::app::SettingsTab::Policies;
            cx.notify();
        });
    });
    ed.draw();
    ed.cx.update(|_, cx| {
        let policies = &ed.app.read(cx).projects[0].screens.policies;
        let inputs = policies.budget_inputs.as_ref().unwrap();
        assert_eq!(placeholder_of(&inputs.max_cost, cx), "No limit");
    });
}
