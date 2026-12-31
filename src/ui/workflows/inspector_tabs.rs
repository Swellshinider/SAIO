//! The tabs of the side inspector: which exist, which one holds what an issue is about, and the
//! fixed header / tab bar / scrolling body frame they share.

use gpui_kit::component::popover::Popover;
use gpui_kit::component::tab::{Tab as UiTab, TabBar};
use gpui_kit::component::tooltip::Tooltip;

use super::*;
use crate::theme::px;

/// The tabs of one step, in the order they show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StepTab {
    #[default]
    Configure,
    Data,
    Execution,
}

/// The tabs of the workflow itself, shown while no step is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FlowTab {
    #[default]
    General,
    Limits,
    Rework,
    Versions,
}

impl StepTab {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Configure => "configure",
            Self::Data => "data",
            Self::Execution => "execution",
        }
    }

    /// The tabs of a step of `kind`. A task picker has nothing to set about how it runs.
    pub(super) fn of(kind: NodeKind) -> &'static [Self] {
        if kind == NodeKind::TaskPicker {
            &[Self::Configure, Self::Data]
        } else {
            &[Self::Configure, Self::Data, Self::Execution]
        }
    }

    /// The tab to draw for the chosen one: `Configure` while the step has no such tab.
    pub(super) fn shown(self, kind: NodeKind) -> Self {
        if Self::of(kind).contains(&self) {
            self
        } else {
            Self::Configure
        }
    }
}

impl FlowTab {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Limits => "limits",
            Self::Rework => "rework",
            Self::Versions => "versions",
        }
    }
}

/// Where the field an issue is about lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Step(StepTab),
    Flow(FlowTab),
}

fn param<'a>(issue: &'a FlowIssue, name: &str) -> Option<&'a str> {
    issue
        .params
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

/// The tab holding what `issue` is about. `node` is the step it names, if any.
pub(super) fn issue_target(issue: &FlowIssue, node: Option<&FlowNode>) -> Target {
    use StepTab::{Configure, Execution};
    // A way back is either a branch of the step or a loop of the workflow's Rework tab.
    let branch_to = |name: &str| {
        let to = param(issue, name);
        node.is_some_and(|n| {
            n.kind == NodeKind::Condition
                && n.config
                    .condition
                    .branches
                    .iter()
                    .any(|b| Some(b.target.as_str()) == to)
        })
    };
    let step = |tab: StepTab| {
        node.map_or(Target::Flow(FlowTab::General), |n| {
            Target::Step(tab.shown(n.kind))
        })
    };
    let back = |name: &str| {
        if branch_to(name) {
            step(Configure)
        } else {
            Target::Flow(FlowTab::Rework)
        }
    };
    match issue.code {
        IssueCode::EmptyFlow | IssueCode::NoTerminal => Target::Flow(FlowTab::General),
        IssueCode::InvalidSettings | IssueCode::ConcurrencyExceeded => {
            Target::Flow(FlowTab::Limits)
        }
        IssueCode::ReworkUnbounded => back("to"),
        IssueCode::LoopBack => back("loop"),
        // What the step follows.
        IssueCode::Cycle
        | IssueCode::Disconnected
        | IssueCode::LoopNested
        | IssueCode::LoopShared => step(Execution),
        IssueCode::MissingProfile => {
            let profile = param(issue, "profile");
            let conflicts = node.is_some_and(|n| {
                profile.is_some()
                    && crate::run::conflict_agent(n) == profile
                    && n.profile_id.as_deref() != profile
            });
            step(if conflicts { Execution } else { Configure })
        }
        IssueCode::WillNotStart => step(match param(issue, "rule") {
            Some(
                "conflict_agent_files"
                | "fanout_source"
                | "decision_source"
                | "publish_needs_writer",
            ) => Execution,
            _ => Configure,
        }),
        IssueCode::PermissionNotEnforceable => step(if param(issue, "conflict") == Some("true") {
            Execution
        } else {
            Configure
        }),
        IssueCode::PerItemWithoutFanout
        | IssueCode::InvalidSpawn
        | IssueCode::InvalidCondition
        | IssueCode::InvalidNodeConfig
        | IssueCode::LoopNoTarget => step(Configure),
    }
}

/// Goes to what `issue` is about: its step and tab, or a tab of the workflow.
pub(super) fn open_issue(ed: &mut Editing, issue: &FlowIssue) {
    let node = issue
        .node_id
        .as_deref()
        .and_then(|id| ed.form.nodes.iter().find(|n| n.node.id == id));
    let target = issue_target(issue, node.map(|n| &n.node));
    match target {
        Target::Step(tab) => {
            ed.selected.only(issue.node_id.clone());
            ed.step_tab = tab;
        }
        Target::Flow(tab) => {
            ed.selected.only(None);
            ed.flow_tab = tab;
        }
    }
    if issue.node_id.is_some() {
        ed.focus = issue.node_id.clone();
    }
    ed.canvas.edge = None;
    ed.step_inputs = None;
}

/// The worst severity among `issues`, as the colour of a tab's marker.
pub(super) fn marker<'a>(issues: impl Iterator<Item = &'a FlowIssue>) -> Option<Tone> {
    issues.fold(None, |worst, issue| match issue.severity {
        Severity::Error => Some(Tone::Danger),
        Severity::Warning => worst.or(Some(Tone::Warning)),
    })
}

/// A tab bar over `tabs` (key and marker), calling `pick` with the clicked position.
pub(super) fn tab_bar(
    loc: Locale,
    tabs: &[(&'static str, Option<Tone>)],
    selected: usize,
    pick: impl Fn(&mut Editing, usize) + 'static,
    cx: &mut Context<SaioApp>,
) -> TabBar {
    let marks: Vec<(&'static str, Option<Hsla>)> = tabs
        .iter()
        .map(|(key, tone)| (*key, tone.map(|tone| theme::tone_colors(tone, cx).fg)))
        .collect();
    TabBar::new("wf-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(selected)
        .on_click(cx.listener(move |app, at: &usize, _, cx| {
            if let Some(ed) = app.workflows_ui.editing.as_mut() {
                pick(ed, *at);
                cx.notify();
            }
        }))
        .children(marks.into_iter().map(|(key, mark)| {
            let tab = UiTab::new()
                .debug_selector(move || format!("wf-tab-{key}"))
                .label(loc.text(&format!("workflows.tab.{key}")).to_owned());
            match mark {
                // In the corner, so a marked tab is no wider and the tabs still fit.
                Some(color) => tab.child(
                    div()
                        .debug_selector(move || format!("wf-tab-mark-{key}"))
                        .absolute()
                        .top(px(1.0))
                        .right_0()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(color),
                ),
                None => tab,
            }
        }))
}

/// A header that stays, the tabs, and the tab's content, which alone scrolls.
pub(super) fn frame(header: Div, tabs: TabBar, scroll_key: String, body: Div) -> AnyElement {
    v_flex()
        .size_full()
        .gap(px(10.0))
        .child(header.flex_none())
        .child(div().flex_none().w_full().child(tabs))
        .child(
            // Keyed so another tab or step does not open at this one's scroll offset.
            div()
                .id(SharedString::from(scroll_key))
                .debug_selector(|| "wf-tab-body".into())
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(body.pr(px(8.0)).pb(px(12.0))),
                ),
        )
        .into_any_element()
}

/// The explanation of a field behind an icon: hover or press it (Enter and Space do too).
pub(super) fn info_tip(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    let id: SharedString = id.into();
    let text: SharedString = text.into();
    let selector = format!("wf-tip-{id}");
    // Capped, so a long explanation wraps.
    let body = |text: SharedString| div().max_w(px(240.0)).text_xs().child(text);
    let hover = text.clone();
    let popover = Popover::new(SharedString::from(format!("{selector}-popover")))
        .trigger(
            Button::new(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .ghost()
                .xsmall()
                .icon(theme::icon::INFO)
                .accessibility_label(text.clone()),
        )
        .content(move |_, _, _| body(text.clone()).debug_selector(|| "wf-tip-text".into()));
    div()
        .id(SharedString::from(format!("wf-tip-{id}-hover")))
        .flex_none()
        .tooltip(move |window, cx| {
            let hover = hover.clone();
            Tooltip::element(move |_, _| body(hover.clone())).build(window, cx)
        })
        .child(popover)
        .into_any_element()
}

/// A field's label, with its explanation beside it when it has one.
pub(super) fn label_row(id: &str, label: String, tip: Option<SharedString>, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .items_center()
        .gap(px(2.0))
        .child(
            div()
                .min_w_0()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::surfaces(cx).secondary)
                .child(label),
        )
        .children(tip.map(|tip| info_tip(SharedString::from(id.to_owned()), tip)))
}

/// `widgets::field`, with the explanation behind an icon instead of under the control.
pub(super) fn field(
    id: &str,
    label: impl Into<String>,
    tip: Option<String>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    v_flex()
        .w_full()
        .gap(px(5.0))
        .child(label_row(id, label.into(), tip.map(Into::into), cx))
        .child(control)
}
