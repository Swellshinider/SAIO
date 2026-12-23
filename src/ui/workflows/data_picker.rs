//! What a step can read from the steps before it, in plain words, and the button that puts it in
//! a field, so that nobody has to type a `{{step.field}}`.

use super::*;
use crate::model::ValueType;
use crate::run::{dynamic::loops, expr, report};
use crate::theme::px;

/// What a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Takes {
    Anything,
    /// Only a list.
    List,
    /// Only what no agent or outside service wrote. A run refuses the rest in a command, a path
    /// or an address.
    Trusted,
}

/// One piece of data a step can read.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Datum {
    /// What it is and the step it comes from: "Plan items · planner".
    pub(super) label: String,
    pub(super) path: String,
    pub(super) value_type: ValueType,
    trusted: bool,
}

/// The name of what the step `node` hands on as `port`.
pub(super) fn port_name(
    node: &FlowNode,
    port: &str,
    agents: &[AgentProfile],
    loc: Locale,
) -> String {
    let plan =
        port == "items" && (node.kind == NodeKind::DynamicFanout || writes_plan(node, agents));
    let key = if plan { "plan_items" } else { port };
    loc.text(&format!("workflows.data.{key}")).to_owned()
}

fn writes_plan(node: &FlowNode, agents: &[AgentProfile]) -> bool {
    node.kind == NodeKind::Agent
        && agents
            .iter()
            .any(|a| Some(&a.id) == node.profile_id.as_ref() && a.output_schema == report::PLAN)
}

/// Everything the step `id` can read that `takes` accepts: first the
/// item of its loop, then what the steps before it hand on.
pub(super) fn available(
    form: &FlowForm,
    agents: &[AgentProfile],
    id: &str,
    takes: Takes,
    loc: Locale,
) -> Vec<Datum> {
    let nodes = form.flow_nodes();
    let find = |id: &str| nodes.iter().find(|n| n.id == id);
    let label = |what: &str, step: &str| format!("{what} \u{b7} {step}");
    let owner = loops::owner(&nodes, id);
    let expected = if takes == Takes::List {
        ValueType::List
    } else {
        ValueType::Any
    };
    let mut data: Vec<Datum> = expr::compatible_suggestions(&nodes, agents, expected, id)
        .into_iter()
        // The results of a loop exist once it ends, not while it repeats this step.
        .filter(|s| owner.is_none_or(|o| o.id != s.step || s.port != "results"))
        .filter_map(|s| {
            let node = find(&s.step)?;
            Some(Datum {
                label: label(&port_name(node, s.port, agents, loc), &s.step),
                value_type: s.value_type,
                trusted: expr::is_trusted(node, s.port),
                path: s.path,
            })
        })
        .collect();
    if let Some(owner) = owner.filter(|_| takes != Takes::List) {
        let source = expr::references(&owner.config.loop_cfg.items_expr);
        let source = source.first().and_then(|step| find(step));
        let list = &owner.config.loop_cfg.items_expr;
        let trusted = data.iter().any(|d| d.path == *list && d.trusted);
        let item = |key: &str, path: &str, value_type, trusted| Datum {
            label: label(loc.text(&format!("workflows.data.{key}")), &owner.id),
            path: format!("{{{{{path}}}}}"),
            value_type,
            trusted,
        };
        let mut own = vec![item("loop_item", "loop.item", ValueType::Any, trusted)];
        if source.is_some_and(|n| n.kind == NodeKind::DynamicFanout || writes_plan(n, agents)) {
            own.push(item(
                "loop_title",
                "loop.item.title",
                ValueType::Text,
                false,
            ));
            own.push(item(
                "loop_description",
                "loop.item.description",
                ValueType::Text,
                false,
            ));
        }
        own.push(item("loop_index", "loop.index", ValueType::Number, true));
        own.append(&mut data);
        data = own;
    }
    data.retain(|d| takes != Takes::Trusted || d.trusted);
    data
}

/// Runs with the picked data, or with `None` when the operator would rather write an expression.
type Pick = Rc<dyn Fn(Option<&Datum>, &mut Window, &mut App)>;

/// A button whose menu lists `data`. `current` is the path chosen now, and `write` adds the entry
/// to write an expression instead.
pub(super) fn menu_button(
    button: Button,
    data: Vec<Datum>,
    empty: String,
    current: Option<String>,
    write: Option<String>,
    pick: Pick,
) -> impl IntoElement {
    button.dropdown_menu(move |mut menu, _, _| {
        menu = menu.max_h(gpui_kit::px(320.0)).scrollable(true);
        if data.is_empty() {
            menu = menu.label(empty.clone());
        }
        for datum in &data {
            let (pick, picked) = (pick.clone(), datum.clone());
            menu = menu.item(
                PopupMenuItem::new(datum.label.clone())
                    .checked(current.as_ref() == Some(&datum.path))
                    .on_click(move |_, window, cx| pick(Some(&picked), window, cx)),
            );
        }
        if let Some(label) = &write {
            let pick = pick.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(label.clone())
                    .on_click(move |_, window, cx| pick(None, window, cx)),
            );
        }
        menu
    })
}

/// Draws the fields of one step, each with what it is for and the data it can take.
pub(super) struct Fields<'a> {
    pub(super) loc: Locale,
    pub(super) form: &'a FlowForm,
    pub(super) agents: &'a [AgentProfile],
    pub(super) step: &'a str,
}

/// Puts text where the cursor of `input` is.
macro_rules! insert_into {
    ($input:expr) => {{
        let input = $input.clone();
        move |text: &str, window: &mut Window, cx: &mut App| {
            input.update(cx, |state, cx| {
                state.insert(text.to_owned(), window, cx);
                state.focus(window, cx);
            });
        }
    }};
}
pub(super) use insert_into;

impl Fields<'_> {
    pub(super) fn data(&self, takes: Takes) -> Vec<Datum> {
        available(self.form, self.agents, self.step, takes, self.loc)
    }

    /// Why there is nothing to pick for `takes`.
    pub(super) fn nothing(&self, takes: Takes) -> String {
        let key = match takes {
            Takes::Trusted if !self.data(Takes::Anything).is_empty() => "workflows.data.not_here",
            Takes::List if !self.data(Takes::Anything).is_empty() => "workflows.data.no_list",
            _ => "workflows.data.none",
        };
        self.loc.text(key).to_owned()
    }

    fn label(&self, name: &str) -> String {
        self.loc.text(&format!("workflows.node.{name}")).to_owned()
    }

    fn hint(&self, name: &str) -> Option<SharedString> {
        let key = format!("workflows.hint.{name}");
        let text = self.loc.text(&key);
        (text != key).then(|| text.to_owned().into())
    }

    /// A field that only takes what is typed or chosen in it.
    pub(super) fn plain(&self, name: &str, control: impl IntoElement, cx: &App) -> Div {
        widgets::field(self.label(name), self.hint(name), control, cx)
    }

    /// A field with the button that inserts data of an earlier step in it.
    pub(super) fn with_data(
        &self,
        name: &str,
        takes: Takes,
        insert: impl Fn(&str, &mut Window, &mut App) + 'static,
        control: impl IntoElement,
        cx: &App,
    ) -> Div {
        let s = theme::surfaces(cx);
        let id = SharedString::from(format!("wf-data-{name}"));
        let selector = id.to_string();
        let button = Button::new(id)
            .debug_selector(move || selector.clone())
            .ghost()
            .xsmall()
            .icon(theme::icon::PLUS)
            .label(self.loc.text("workflows.data.insert").to_owned());
        let pick: Pick = Rc::new(move |datum, window, cx| {
            if let Some(datum) = datum {
                insert(&datum.path, window, cx);
            }
        });
        let data = self.data(takes);
        let button = menu_button(button, data, self.nothing(takes), None, None, pick);
        v_flex()
            .w_full()
            .gap(px(3.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.secondary)
                            .child(self.label(name)),
                    )
                    .child(button),
            )
            .child(control)
            .when_some(self.hint(name), |col, hint| {
                col.child(div().text_xs().text_color(s.muted).child(hint))
            })
    }

    /// The choice of the data `path` names, with a way to write an expression instead.
    pub(super) fn choose(
        &self,
        name: &'static str,
        takes: Takes,
        path: &str,
        pick: impl Fn(&mut SaioApp, Option<&Datum>, &mut Window, &mut Context<SaioApp>) + 'static,
        cx: &mut Context<SaioApp>,
    ) -> Div {
        let data = self.data(takes);
        let chosen = data.iter().find(|d| d.path == path);
        let label = match chosen {
            Some(datum) => datum.label.clone(),
            None if path.is_empty() => self.loc.text("workflows.data.choose").to_owned(),
            None => self.loc.text("workflows.data.own_expression").to_owned(),
        };
        let button = Button::new(name)
            .debug_selector(move || format!("wf-choose-{name}"))
            .secondary()
            .small()
            .label(label)
            .dropdown_caret(true);
        let app = cx.entity().clone();
        let pick: Pick = Rc::new(move |datum, window, cx| {
            app.update(cx, |app, cx| {
                pick(app, datum, window, cx);
                cx.notify();
            });
        });
        let write = self.loc.text("workflows.data.write").to_owned();
        let current = Some(path.to_owned());
        let menu = menu_button(
            button,
            data,
            self.nothing(takes),
            current,
            Some(write),
            pick,
        );
        self.plain(name, menu, cx)
    }
}

/// Changes the selected step, whose inputs then take the new values.
pub(super) fn edit_step(app: &mut SaioApp, set: impl FnOnce(&mut FlowNode)) {
    if let Some(ed) = app.workflows_ui.editing.as_mut()
        && let Some(id) = ed.selected.clone()
        && let Some(form) = ed.form.nodes.iter_mut().find(|n| n.node.id == id)
    {
        set(&mut form.node);
        ed.step_inputs = None;
    }
}

/// Shows the text field to write the expression in, holding what was chosen so far.
pub(super) fn write_expression(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) {
    let Some(ed) = app.workflows_ui.editing.as_mut() else {
        return;
    };
    let Some(si) = ed.step_inputs.as_mut() else {
        return;
    };
    let Some(node) = ed.form.nodes.iter().find(|n| n.node.id == si.node_id) else {
        return;
    };
    si.raw_expr = true;
    let (input, text) = if node.node.kind == NodeKind::Loop {
        let text = &node.node.config.loop_cfg.items_expr;
        (si.node_cfg.loop_items.clone(), text.clone())
    } else {
        let text = &node.node.config.condition.expression;
        (si.node_cfg.cond_expression.clone(), text.clone())
    };
    input.update(cx, |state, cx| {
        state.set_value(text, window, cx);
        state.focus(window, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::validate;
    use crate::model::ConditionRule;
    use core::prelude::v1::test;

    const EN: Locale = Locale::English;

    fn agents() -> Vec<AgentProfile> {
        let dir = crate::project::tests::Scratch::new("wf-data");
        let store = Store::open_app(&crate::run::fake::ready_app_db_at(&dir.0)).unwrap();
        crate::defaults::seed(&store).unwrap();
        store.agents().unwrap()
    }

    fn who(agents: &[AgentProfile], schema: &str) -> Option<String> {
        let found = agents.iter().find(|a| a.output_schema == schema)?;
        Some(found.id.clone())
    }

    /// Connects as a drag on the canvas does.
    fn link(form: &mut FlowForm, agents: &[AgentProfile], from: &str, port: Port, to: &str) {
        assert!(form.connect_port(from, port, to), "{from} to {to}");
        form.fill_from(from, to, agents, EN);
    }

    fn node<'a>(form: &'a FlowForm, id: &str) -> &'a FlowNode {
        &form.nodes.iter().find(|n| n.node.id == id).unwrap().node
    }

    fn paths(form: &FlowForm, agents: &[AgentProfile], id: &str, takes: Takes) -> Vec<String> {
        let data = available(form, agents, id, takes, EN);
        data.into_iter().map(|d| d.path).collect()
    }

    /// Planner to loop to builder, then a reviewer and an if, and the ids of the five.
    fn built(agents: &[AgentProfile]) -> (FlowForm, [String; 5]) {
        let mut form = (*Editing::blank().form).clone();
        form.name = "Flow".into();
        let mut add = |kind, profile| form.add_node(kind, profile, [0.0, 0.0]);
        let planner = add(NodeKind::Agent, who(agents, report::PLAN));
        let repeat = add(NodeKind::Loop, None);
        let builder = add(NodeKind::Agent, who(agents, report::WORKER));
        let reviewer = add(NodeKind::Agent, who(agents, report::REVIEW));
        let question = add(NodeKind::Condition, None);
        link(&mut form, agents, &planner, Port::Out, &repeat);
        link(&mut form, agents, &repeat, Port::Each, &builder);
        link(&mut form, agents, &repeat, Port::After, &reviewer);
        link(&mut form, agents, &reviewer, Port::Out, &question);
        (form, [planner, repeat, builder, reviewer, question])
    }

    #[test]
    fn a_loop_and_an_if_are_built_by_connecting_steps_alone() {
        let agents = agents();
        let (form, [planner, repeat, builder, _, question]) = built(&agents);
        let list = &node(&form, &repeat).config.loop_cfg;
        assert_eq!(list.items_expr, format!("{{{{{planner}.items}}}}"));
        assert_eq!(list.target_node, builder);
        assert_eq!(
            node(&form, &question).config.condition.rule,
            ConditionRule::ReviewApproved
        );
        assert_eq!(validate(&form.to_input(), &agents), vec![]);
    }

    #[test]
    fn choosing_the_agents_last_fills_in_the_same() {
        let agents = agents();
        let (mut form, [planner, repeat, builder, reviewer, question]) = built(&[]);
        let done = form.add_node(NodeKind::Join, None, [0.0, 0.0]);
        link(&mut form, &[], &question, Port::Branch(0), &done);
        link(&mut form, &[], &question, Port::Branch(1), &planner);
        for n in &mut form.nodes {
            if n.node.id == question {
                n.node.config.condition.branches[0].label = "Ship it".into();
                n.node.config.condition.branches[1].max_loops = Some(3);
            }
        }
        for (step, schema) in [
            (&planner, report::PLAN),
            (&builder, report::WORKER),
            (&reviewer, report::REVIEW),
        ] {
            let profile = who(&agents, schema).unwrap();
            form.set_profile(step, &profile, &agents, EN);
        }
        let list = &node(&form, &repeat).config.loop_cfg.items_expr;
        assert_eq!(*list, format!("{{{{{planner}.items}}}}"));
        let asked = &node(&form, &question).config.condition;
        assert_eq!(asked.rule, ConditionRule::ReviewApproved);
        let ways = &asked.branches;
        assert_eq!(
            (ways[0].label.as_str(), &ways[0].target),
            ("Ship it", &done)
        );
        assert_eq!((ways[1].max_loops, &ways[1].target), (Some(3), &planner));
        assert_eq!(validate(&form.to_input(), &agents), vec![]);
    }

    #[test]
    fn the_ways_of_an_if_go_on_end_or_go_back() {
        let agents = agents();
        let (mut form, [_, repeat, _, reviewer, question]) = built(&agents);
        let done = form.add_node(NodeKind::Join, None, [0.0, 0.0]);
        link(&mut form, &agents, &question, Port::Branch(0), &done);
        let targets = |form: &FlowForm| -> Vec<String> {
            let branches = &node(form, &question).config.condition.branches;
            branches.iter().map(|b| b.target.clone()).collect()
        };
        assert_eq!(targets(&form), [done.as_str(), ""]);
        assert_eq!(validate(&form.to_input(), &agents), vec![], "else ends");
        link(&mut form, &agents, &question, Port::Branch(1), &repeat);
        assert_eq!(targets(&form), [done.as_str(), repeat.as_str()]);
        assert_eq!(
            validate(&form.to_input(), &agents),
            vec![],
            "else goes back"
        );
        assert!(!node(&form, &reviewer).depends_on.contains(&question));
    }

    #[test]
    fn only_what_the_step_can_read_is_offered() {
        let agents = agents();
        let (mut form, [planner, repeat, builder, reviewer, question]) = built(&agents);
        assert_eq!(paths(&form, &agents, &planner, Takes::Anything).len(), 0);

        let inside = paths(&form, &agents, &builder, Takes::Anything);
        assert_eq!(inside[0], "{{loop.item}}");
        assert!(inside.contains(&"{{loop.item.title}}".to_owned()));
        assert!(!inside.contains(&format!("{{{{{repeat}.results}}}}")));
        assert!(!inside.iter().any(|p| p.contains(&reviewer)));

        let after = paths(&form, &agents, &question, Takes::Anything);
        assert!(after.contains(&format!("{{{{{repeat}.results}}}}")));
        assert!(!after.contains(&"{{loop.item}}".to_owned()));

        // A command refuses what an agent wrote, so it is not offered there.
        let command = form.add_node(NodeKind::Command, None, [0.0, 0.0]);
        link(&mut form, &agents, &builder, Port::Out, &command);
        let safe = paths(&form, &agents, &command, Takes::Trusted);
        assert!(safe.contains(&"{{loop.index}}".to_owned()));
        assert!(
            !safe
                .iter()
                .any(|p| p.contains("item") || p.contains("summary"))
        );
    }

    #[test]
    fn every_output_and_type_has_a_name() {
        let agents = agents();
        let mut nodes: Vec<FlowNode> = NodeKind::ALL
            .iter()
            .map(|kind| FlowNode::new("step", *kind))
            .collect();
        for agent in &agents {
            let mut node = FlowNode::new("step", NodeKind::Agent);
            node.profile_id = Some(agent.id.clone());
            nodes.push(node);
        }
        for op in crate::model::GitHubOp::ALL {
            let mut node = FlowNode::new("step", NodeKind::GitHub);
            node.config.github.op = op;
            nodes.push(node);
        }
        let form = (*Editing::blank().form).clone();
        for node in &nodes {
            for loc in Locale::ALL {
                let card = handoff::describe_step(&form, node, &agents, loc);
                let texts = card
                    .receives
                    .iter()
                    .chain(&card.data)
                    .chain([&card.produces]);
                for text in texts {
                    assert!(!text.is_empty() && !text.contains("workflows."), "{text}");
                }
                if loc == Locale::PortugueseBrazil {
                    println!(
                        "{:?}: {} | R {:?} | E {} {:?}",
                        node.kind,
                        loc.text(&catalog::about_key(node.kind)),
                        card.receives,
                        card.produces,
                        card.data
                    );
                }
            }
            let about = catalog::about_key(node.kind);
            assert_ne!(EN.text(&about), about);
            for (port, value_type) in expr::output_ports(node, &agents) {
                let name = port_name(node, port, &agents, EN);
                assert!(!name.starts_with("workflows."), "{name}");
                let key = format!("workflows.value_type.{}", value_type.key());
                assert_ne!(EN.text(&key), key);
                for test in expr::Test::of(*value_type) {
                    let key = format!("workflows.test.{}", test.key());
                    assert_ne!(EN.text(&key), key);
                }
            }
        }
    }
}
