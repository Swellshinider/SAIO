//! The source control step's choices: what leaves the machine and who writes its text.

use super::data_picker::{Fields, Takes, edit_step, insert_into};
use super::*;
use crate::theme::px;

/// The step's checkboxes. The saved fields are `sc_action`, `merge_pr`, `wait_for_ci` and
/// `update_base_branch`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Boxes {
    pub(super) push: bool,
    pub(super) pr: bool,
    pub(super) ci: bool,
    pub(super) merge: bool,
    pub(super) update_base: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Push,
    Pr,
    Ci,
    Merge,
    UpdateBase,
}

impl Choice {
    const ALL: [Self; 5] = [
        Self::Push,
        Self::Pr,
        Self::Ci,
        Self::Merge,
        Self::UpdateBase,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Pr => "pr",
            Self::Ci => "ci",
            Self::Merge => "merge",
            Self::UpdateBase => "update_base",
        }
    }
}

impl Boxes {
    pub(super) fn read(config: &NodeConfig) -> Self {
        Self {
            push: config.pushes(),
            pr: config.opens_pr(),
            ci: config.waits_ci(),
            merge: config.merges(),
            update_base: config.merges() && config.update_base_branch,
        }
    }

    fn is(self, choice: Choice) -> bool {
        match choice {
            Choice::Push => self.push,
            Choice::Pr => self.pr,
            Choice::Ci => self.ci,
            Choice::Merge => self.merge,
            Choice::UpdateBase => self.update_base,
        }
    }

    /// Sets one box and whatever it cannot be without. `earlier_pr` says whether a step before
    /// this one opens a pull request, which CI and the merge can then be about.
    pub(super) fn toggled(mut self, choice: Choice, on: bool, earlier_pr: bool) -> Self {
        // Waiting and merging are about this step's pull request, or an earlier step's when
        // this one sends nothing.
        let needs_pr = |b: &mut Self| {
            if !b.pr && (b.push || !earlier_pr) {
                (b.push, b.pr) = (true, true);
            }
        };
        match (choice, on) {
            (Choice::Push, true) => {
                self.push = true;
                if self.ci || self.merge {
                    self.pr = true;
                }
            }
            (Choice::Push, false) => {
                (self.push, self.pr) = (false, false);
                if !earlier_pr {
                    (self.ci, self.merge) = (false, false);
                }
            }
            (Choice::Pr, true) => (self.push, self.pr) = (true, true),
            (Choice::Pr, false) => {
                self.pr = false;
                if self.push {
                    (self.ci, self.merge) = (false, false);
                }
            }
            (Choice::Ci, true) => {
                self.ci = true;
                needs_pr(&mut self);
            }
            (Choice::Ci, false) => self.ci = false,
            (Choice::Merge, true) => {
                self.merge = true;
                needs_pr(&mut self);
            }
            (Choice::Merge, false) => self.merge = false,
            (Choice::UpdateBase, true) => {
                self.update_base = true;
                self.merge = true;
                needs_pr(&mut self);
            }
            (Choice::UpdateBase, false) => self.update_base = false,
        }
        self.update_base &= self.merge;
        self
    }

    pub(super) fn write(self, config: &mut NodeConfig) {
        use SourceControlAction as A;
        config.sc_action = match (self.push, self.pr, self.ci, self.merge) {
            (true, false, ..) => A::Push,
            (true, true, false, false) => A::PublishPr,
            (true, true, ..) => A::Full,
            (false, _, _, true) => A::WaitCiAndMerge,
            (false, _, true, false) => A::WaitCi,
            (false, _, false, false) => A::Commit,
        };
        config.merge_pr = self.merge;
        config.wait_for_ci = self.ci;
        config.update_base_branch = self.update_base && self.merge;
    }
}

/// Whether a step before `id` opens a pull request.
pub(super) fn has_earlier_pr(form: &FlowForm, id: &str) -> bool {
    let before = handoff::form_ancestors(form, id);
    form.nodes.iter().any(|n| {
        before.contains(&n.node.id)
            && n.node.kind == NodeKind::SourceControl
            && n.node.config.opens_pr()
    })
}

/// What the approval checkbox asks about, when the step sends anything that asks.
fn ask_key(config: &NodeConfig) -> Option<&'static str> {
    match (config.pushes(), config.opens_pr(), config.merges()) {
        (true, _, true) => Some("workflows.ask_publish"),
        (false, _, true) => Some("workflows.ask_merge"),
        (_, true, false) => Some("workflows.ask_publish_pr"),
        (true, false, false) => Some("workflows.ask_push"),
        (false, false, false) => None,
    }
}

fn note(text: &str, cx: &App) -> Div {
    div()
        .w_full()
        .text_xs()
        .text_color(theme::surfaces(cx).muted)
        .child(text.to_owned())
}

/// A wrapping block whose test id is `name`.
fn marked(name: String, child: impl IntoElement) -> Div {
    div()
        .w_full()
        .debug_selector(move || name.clone())
        .child(child)
}

pub(super) fn render_publish(
    app: &SaioApp,
    ed: &Editing,
    node: &FlowNode,
    si: &StepInputs,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let loc = app.locale;
    let config = &node.config;
    let boxes = Boxes::read(config);
    let earlier_pr = has_earlier_pr(&ed.form, &node.id);
    let mut col = v_flex().w_full().gap(px(10.0)).child(marked(
        "wf-sc-commit-note".into(),
        div().text_xs().font_weight(FontWeight::MEDIUM).child(
            loc.text(if config.commits() {
                "workflows.sc.always_commits"
            } else {
                "workflows.sc.commits_nothing"
            })
            .to_owned(),
        ),
    ));

    for choice in Choice::ALL {
        let key = choice.key();
        let check = widgets::checkbox(
            SharedString::from(format!("wf-sc-{key}")),
            loc.text(&format!("workflows.sc.{key}")).to_owned(),
            boxes.is(choice),
            cx.listener(move |app, next: &bool, _, cx| {
                let Some(ed) = app.workflows_ui.editing.as_ref() else {
                    return;
                };
                let earlier = ed
                    .selected
                    .as_ref()
                    .is_some_and(|id| has_earlier_pr(&ed.form, id));
                edit_step(app, |n| {
                    Boxes::read(&n.config)
                        .toggled(choice, *next, earlier)
                        .write(&mut n.config);
                });
                cx.notify();
            }),
        );
        // What sends work out of the machine stays in view; the rest is behind the icon.
        let hint_key = format!("workflows.sc.{key}_hint");
        let hint = loc.text(&hint_key);
        let visible = matches!(choice, Choice::Push | Choice::Merge);
        col = col.child(
            v_flex()
                .w_full()
                .gap(px(2.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().min_w_0().child(marked(format!("wf-sc-{key}"), check)))
                        .when(!visible, |row| {
                            let id = format!("wf-sc-{key}");
                            row.child(inspector_tabs::info_tip(id, hint.to_owned()))
                        }),
                )
                .when(visible, |col| col.child(note(hint, cx))),
        );
    }
    if earlier_pr && !boxes.push && (boxes.ci || boxes.merge) {
        col = col.child(note(loc.text("workflows.sc.earlier_pr"), cx));
    }

    if boxes.merge {
        let h = cx.entity().clone();
        let current = config.merge_method;
        let method = Button::new("wf-step-merge-method")
            .debug_selector(|| "wf-step-merge-method".into())
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.merge_method.{}", current.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for method in MergeMethod::ALL {
                    let h = h.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.merge_method.{}", method.key()))
                                .to_owned(),
                        )
                        .checked(current == method)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                edit_step(app, |n| n.config.merge_method = method);
                                cx.notify();
                            });
                        }),
                    );
                }
                menu
            });
        col = col.child(inspector_tabs::field(
            "wf-merge-method",
            loc.text("workflows.merge_method"),
            Some(loc.text("workflows.merge_method_hint").to_owned()),
            method,
            cx,
        ));
    }
    if boxes.ci {
        col = col
            .child(marked(
                "wf-step-ci-poll".into(),
                widgets::field(
                    loc.text("workflows.ci_poll_seconds").to_owned(),
                    None,
                    NumberInput::new(&si.ci_poll_seconds).small(),
                    cx,
                ),
            ))
            .child(marked(
                "wf-step-ci-timeout".into(),
                widgets::field(
                    loc.text("workflows.ci_timeout_minutes").to_owned(),
                    None,
                    NumberInput::new(&si.ci_timeout_minutes).small(),
                    cx,
                ),
            ));
    }
    let asks = ask_key(config);
    if let Some(key) = asks {
        col = col.child(marked(
            "wf-step-ask-publish".into(),
            widgets::checkbox(
                "wf-step-ask-publish",
                loc.text(key).to_owned(),
                !config.skip_approval,
                cx.listener(|app, next: &bool, _, cx| {
                    edit_step(app, |n| n.config.skip_approval = !*next);
                    cx.notify();
                }),
            ),
        ));
    }

    if config.commits() {
        col = col.child(render_instructions(app, ed, node, si, agents, cx));
    }
    let asks_later = asks.is_some() && !config.skip_approval;
    let reviews = config.commits() && config.on_conflict == ConflictPolicy::AgentReview;
    if asks_later || reviews || ed.form.settings.mode == FlowMode::Manual {
        col = col.child(widgets::field(
            loc.text("workflows.expiry").to_owned(),
            None,
            NumberInput::new(&si.expiry).small(),
            cx,
        ));
    }
    col.into_any_element()
}

fn render_instructions(
    app: &SaioApp,
    ed: &Editing,
    node: &FlowNode,
    si: &StepInputs,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let fields = Fields {
        loc,
        form: &ed.form,
        agents,
        step: &node.id,
    };
    let examples: &[&str] = if node.config.opens_pr() {
        &["commit", "pr"]
    } else {
        &["commit"]
    };
    let mut col = v_flex()
        .w_full()
        .gap(px(6.0))
        .child(marked(
            "wf-sc-instructions".into(),
            fields.with_data(
                "sc_instructions",
                Takes::Anything,
                insert_into!(si.node_cfg.prompt_template),
                Textarea::new(&si.node_cfg.prompt_template).h(px(68.0)),
                cx,
            ),
        ))
        .child(note(loc.text("workflows.sc.examples"), cx));
    for example in examples {
        let text = loc
            .text(&format!("workflows.sc.example_{example}"))
            .to_owned();
        let fill = text.clone();
        col = col.child(
            div()
                .id(SharedString::from(format!("wf-sc-example-{example}")))
                .debug_selector(move || format!("wf-sc-example-{example}"))
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(s.border)
                .hover(|st| st.bg(s.hover))
                .cursor_pointer()
                .text_xs()
                .text_color(s.text)
                .on_click(cx.listener(move |app, _, _, cx| {
                    let fill = fill.clone();
                    edit_step(app, |n| n.config.prompt_template = fill);
                    cx.notify();
                }))
                .child(text),
        );
    }
    if node.config.prompt_template.trim().is_empty() {
        return col;
    }
    let current = node.profile_id.clone().unwrap_or_default();
    let picker = agent_button(
        "wf-sc-writer",
        loc,
        agents.to_vec(),
        current,
        None,
        |app, id| {
            edit_step(app, |n| n.profile_id = id);
        },
        cx,
    );
    col.child(inspector_tabs::field(
        "wf-sc-writer",
        loc.text("workflows.sc.writer"),
        Some(loc.text("workflows.sc.writer_hint").to_owned()),
        picker,
        cx,
    ))
}

/// A dropdown of agent profiles. `none` is the label of the choice of no agent, offered only
/// when given.
pub(super) fn agent_button(
    id: &'static str,
    loc: Locale,
    agents: Vec<AgentProfile>,
    current: String,
    none: Option<&'static str>,
    pick: fn(&mut SaioApp, Option<String>),
    cx: &mut Context<SaioApp>,
) -> Div {
    let name = move |a: &AgentProfile| {
        if a.enabled {
            a.name.clone()
        } else {
            loc.format("workflows.profile_disabled", &[("name", &a.name)])
        }
    };
    let label = match agents.iter().find(|a| a.id == current) {
        Some(a) => name(a),
        None if current.is_empty() => loc
            .text(none.unwrap_or("workflows.profile_choose"))
            .to_owned(),
        None => loc.text("workflows.agent_missing").to_owned(),
    };
    let h = cx.entity().clone();
    let button = Button::new(id)
        .debug_selector(move || id.into())
        .secondary()
        .small()
        .max_w_full()
        .h_auto()
        .child(div().min_w_0().py(px(3.0)).whitespace_normal().child(label))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            let choices = none
                .map(|key| (None, loc.text(key).to_owned()))
                .into_iter()
                .chain(agents.iter().map(|a| (Some(a.id.clone()), name(a))));
            for (choice, label) in choices {
                let h = h.clone();
                let checked = choice.as_deref().unwrap_or_default() == current;
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            pick(app, choice.clone());
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
    div().w_full().child(button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::collections::HashSet;

    #[test]
    fn every_reachable_choice_saves_and_reads_back() {
        for earlier_pr in [false, true] {
            let mut seen = HashSet::from([Boxes::default()]);
            let mut pending = vec![Boxes::default()];
            while let Some(from) = pending.pop() {
                for choice in Choice::ALL {
                    for on in [true, false] {
                        let next = from.toggled(choice, on, earlier_pr);
                        assert_eq!(next.is(choice), on, "{from:?} {choice:?} {on}");
                        assert!(!next.pr || next.push, "{next:?}");
                        assert!(!next.update_base || next.merge, "{next:?}");
                        if next.ci || next.merge {
                            assert!(next.pr || (!next.push && earlier_pr), "{next:?}");
                        }
                        let mut config = NodeConfig::default();
                        next.write(&mut config);
                        assert_eq!(Boxes::read(&config), next, "{config:?}");
                        if seen.insert(next) {
                            pending.push(next);
                        }
                    }
                }
            }
            // Commit, push, PR, PR+CI, PR+merge (with or without CI and base update); with an
            // earlier pull request also CI and merge on their own.
            assert_eq!(seen.len(), if earlier_pr { 13 } else { 8 });
        }
    }

    #[test]
    fn the_saved_actions_match_the_boxes() {
        use SourceControlAction as A;
        let saved = |boxes: Boxes| {
            let mut config = NodeConfig::default();
            boxes.write(&mut config);
            (config.sc_action, config.merge_pr, config.wait_for_ci)
        };
        let none = Boxes::default();
        let on = |b: Boxes, c| b.toggled(c, true, false);
        assert_eq!(saved(none), (A::Commit, false, false));
        assert_eq!(saved(on(none, Choice::Push)), (A::Push, false, false));
        assert_eq!(saved(on(none, Choice::Pr)), (A::PublishPr, false, false));
        assert_eq!(saved(on(none, Choice::Ci)), (A::Full, false, true));
        assert_eq!(saved(on(none, Choice::Merge)), (A::Full, true, false));
        let earlier = none.toggled(Choice::Merge, true, true);
        assert_eq!(saved(earlier), (A::WaitCiAndMerge, true, false));
        assert_eq!(
            saved(none.toggled(Choice::Ci, true, true)),
            (A::WaitCi, false, true)
        );
    }
}
