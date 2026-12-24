//! Inspector controls for a `Condition (IF)` workflow step.

use super::data_picker::{Fields, Takes, edit_step, insert_into, write_expression};
use super::*;
use crate::run::dynamic::{WHEN_APPROVED, WHEN_PASSED};
use crate::run::expr::{Comparison, Test};
use crate::theme::px;

pub(super) fn render_condition_section(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    si: &StepInputs,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = app.locale;
    let s = theme::surfaces(cx);
    let node = &ed.form.nodes[pos].node;
    let node_id = node.id.clone();
    let cond = &node.config.condition;
    let cur_mode = cond.mode;
    let cur_rule = cond.rule;
    let editable_branches =
        cur_mode == ConditionMode::AgentDecision || cur_rule == ConditionRule::DecisionChoice;

    let ancestors = handoff::form_ancestors(&ed.form, &node_id);
    let other_ids: Vec<String> = ed
        .form
        .targets()
        .into_iter()
        .filter(|id| id != &node_id)
        .collect();

    // Mode selector: Rule on previous step vs AI decision.
    let h_mode = cx.entity().clone();
    let mode_select = Button::new("wf-cond-mode")
        .debug_selector(|| "wf-cond-mode".into())
        .secondary()
        .small()
        .label(
            loc.text(&format!("workflows.cond.mode.{}", cur_mode.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in ConditionMode::ALL {
                let h = h_mode.clone();
                menu = menu.item(
                    PopupMenuItem::new(
                        loc.text(&format!("workflows.cond.mode.{}", mode.key()))
                            .to_owned(),
                    )
                    .checked(cur_mode == mode)
                    .on_click(move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            let loc = app.locale;
                            if let Some(ed) = app.workflows_ui.editing.as_mut()
                                && let Some(cur) = ed.selected.clone()
                            {
                                ed.form.set_condition_mode(&cur, mode, loc);
                                ed.step_inputs = None;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        });

    // Rule selector (when ConditionMode::Rule).
    let rule_field = (cur_mode == ConditionMode::Rule).then(|| {
        let h_rule = cx.entity().clone();
        widgets::field(
            loc.text("workflows.cond.rule").to_owned(),
            None,
            Button::new("wf-cond-rule")
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.cond.rule.{}", cur_rule.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for rule in ConditionRule::ALL {
                        let h = h_rule.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.cond.rule.{}", rule.key()))
                                    .to_owned(),
                            )
                            .checked(cur_rule == rule)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    let loc = app.locale;
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(cur) = ed.selected.clone()
                                    {
                                        ed.form.set_condition_rule(&cur, rule, loc);
                                        ed.step_inputs = None;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                }),
            cx,
        )
    });

    let fields = Fields {
        loc,
        form: &ed.form,
        agents,
        step: &node_id,
    };
    let expr_field = (cur_mode == ConditionMode::Rule && cur_rule == ConditionRule::Expression)
        .then(|| comparison_fields(&fields, &cond.expression, si, cx));

    // AI decision profile selector + criteria textarea (when ConditionMode::AgentDecision).
    let router_fields = (cur_mode == ConditionMode::AgentDecision).then(|| {
        let cur_prof = node.profile_id.clone().unwrap_or_default();
        let prof_label = if cur_prof.is_empty() {
            loc.text("workflows.cond.router_previous").to_owned()
        } else {
            agents
                .iter()
                .find(|a| a.id == cur_prof)
                .map(|a| {
                    if a.enabled {
                        a.name.clone()
                    } else {
                        loc.format("workflows.profile_disabled", &[("name", &a.name)])
                    }
                })
                .unwrap_or_else(|| cur_prof.clone())
        };
        let h_prof = cx.entity().clone();
        let agents_menu: Vec<AgentProfile> = agents
            .iter()
            .filter(|a| a.enabled || a.id == cur_prof)
            .cloned()
            .collect();
        let prev_label = loc.text("workflows.cond.router_previous").to_owned();
        let has_profile = node.profile_id.is_some();

        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(widgets::field(
                loc.text("workflows.cond.router_profile").to_owned(),
                None,
                Button::new("wf-cond-profile")
                    .secondary()
                    .small()
                    .label(prof_label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        let h_none = h_prof.clone();
                        menu = menu.item(
                            PopupMenuItem::new(prev_label.clone())
                                .checked(cur_prof.is_empty())
                                .on_click(move |_, _, cx| {
                                    h_none.update(cx, |app, cx| {
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && let Some(cur) = ed.selected.clone()
                                            && let Some(n) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                                        {
                                            n.node.profile_id = None;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                        if !agents_menu.is_empty() {
                            menu = menu.separator();
                        }
                        for a in &agents_menu {
                            let h = h_prof.clone();
                            let aid = a.id.clone();
                            let label = if a.enabled {
                                a.name.clone()
                            } else {
                                loc.format("workflows.profile_disabled", &[("name", &a.name)])
                            };
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(cur_prof == a.id)
                                    .on_click(move |_, _, cx| {
                                        h.update(cx, |app, cx| {
                                            if let Some(ed) = app.workflows_ui.editing.as_mut()
                                                && let Some(cur) = ed.selected.clone()
                                                && let Some(n) = ed
                                                    .form
                                                    .nodes
                                                    .iter_mut()
                                                    .find(|n| n.node.id == cur)
                                            {
                                                n.node.profile_id = Some(aid.clone());
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
                cx,
            ))
            .when(has_profile, |col| {
                col.child(inspector_tabs::field(
                    "wf-criteria",
                    loc.text("workflows.cond.criteria"),
                    Some(loc.text("workflows.cond.criteria_hint").to_owned()),
                    Textarea::new(&si.criteria).h(px(72.0)),
                    cx,
                ))
            })
    });

    // Branches list editor.
    let mut branches_col = v_flex().w_full().gap(px(8.0)).child(
        div()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(s.secondary)
            .child(loc.text("workflows.cond.branches").to_owned()),
    );

    let branch_count = cond.branches.len();
    for (bi, branch) in cond.branches.iter().enumerate() {
        let Some(bi_inp) = si.branch_inputs.get(bi) else {
            continue;
        };
        let is_rework = !branch.target.is_empty() && ancestors.contains(&branch.target);
        let cur_target = branch.target.clone();
        let target_label = if cur_target.is_empty() {
            loc.text("workflows.cond.target_finish").to_owned()
        } else if is_rework {
            loc.format("workflows.cond.target_rework", &[("id", &cur_target)])
        } else {
            cur_target.clone()
        };

        let h_target = cx.entity().clone();
        let targets_menu = other_ids.clone();
        let ancestors_menu = ancestors.clone();
        let finish_label = loc.text("workflows.cond.target_finish").to_owned();
        let nid_for_target = node_id.clone();

        let target_btn = Button::new(("wf-cond-target", bi))
            .secondary()
            .xsmall()
            .label(target_label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                let h_fin = h_target.clone();
                let nid_fin = nid_for_target.clone();
                menu = menu.item(
                    PopupMenuItem::new(finish_label.clone())
                        .checked(cur_target.is_empty())
                        .on_click(move |_, _, cx| {
                            h_fin.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                    ed.form.set_condition_branch_target(
                                        &nid_fin,
                                        bi,
                                        String::new(),
                                    );
                                    cx.notify();
                                }
                            });
                        }),
                );
                if !targets_menu.is_empty() {
                    menu = menu.separator();
                }
                for opt in &targets_menu {
                    let h = h_target.clone();
                    let nid = nid_for_target.clone();
                    let val = opt.clone();
                    let item_label = if ancestors_menu.contains(opt) {
                        loc.format("workflows.cond.target_rework", &[("id", opt)])
                    } else {
                        opt.clone()
                    };
                    menu = menu.item(
                        PopupMenuItem::new(item_label)
                            .checked(cur_target == *opt)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                        ed.form.set_condition_branch_target(&nid, bi, val.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });

        let max_loops = branch.max_loops.unwrap_or(2).max(1);
        let nid_rm = node_id.clone();

        let when_el: AnyElement = if editable_branches {
            widgets::field(
                loc.text("workflows.cond.branch_when").to_owned(),
                None,
                Input::new(&bi_inp.when).small(),
                cx,
            )
            .into_any_element()
        } else {
            let key = answer_key(&branch.when);
            div()
                .text_xs()
                .text_color(s.muted)
                .child(loc.text(&format!("workflows.cond.{key}")).to_owned())
                .into_any_element()
        };

        let branch_card = v_flex()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(s.elevated)
            .border_1()
            .border_color(s.border)
            .gap(px(8.0))
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w_0().child(widgets::field(
                        loc.text("workflows.cond.branch_label").to_owned(),
                        None,
                        Input::new(&bi_inp.label).small(),
                        cx,
                    )))
                    .when(editable_branches && branch_count > 2, |row| {
                        row.child(
                            Button::new(("wf-cond-branch-rm", bi))
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::CLOSE)
                                .tooltip(loc.text("common.remove").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                        ed.form.remove_condition_branch(&nid_rm, bi);
                                        ed.step_inputs = None;
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .child(when_el)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.muted)
                            .child(loc.text("workflows.cond.branch_target").to_owned()),
                    )
                    .child(target_btn),
            )
            .when(is_rework, |card| {
                card.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .child(loc.text("workflows.rework_loops").to_owned()),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    Button::new(("wf-cond-loop-dec", bi))
                                        .secondary()
                                        .xsmall()
                                        .icon(theme::icon::MINUS)
                                        .disabled(max_loops <= 1)
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(ed) = app.workflows_ui.editing.as_mut()
                                                && let Some(cur) = ed.selected.clone()
                                                && let Some(n) = ed
                                                    .form
                                                    .nodes
                                                    .iter_mut()
                                                    .find(|n| n.node.id == cur)
                                                && let Some(b) =
                                                    n.node.config.condition.branches.get_mut(bi)
                                            {
                                                let cur_v = b.max_loops.unwrap_or(2);
                                                b.max_loops = Some(cur_v.saturating_sub(1).max(1));
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(theme::mono_chip(max_loops.to_string(), cx))
                                .child(
                                    Button::new(("wf-cond-loop-inc", bi))
                                        .secondary()
                                        .xsmall()
                                        .icon(theme::icon::PLUS)
                                        .disabled(max_loops >= 10)
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(ed) = app.workflows_ui.editing.as_mut()
                                                && let Some(cur) = ed.selected.clone()
                                                && let Some(n) = ed
                                                    .form
                                                    .nodes
                                                    .iter_mut()
                                                    .find(|n| n.node.id == cur)
                                                && let Some(b) =
                                                    n.node.config.condition.branches.get_mut(bi)
                                            {
                                                let cur_v = b.max_loops.unwrap_or(2);
                                                b.max_loops = Some((cur_v + 1).min(10));
                                                cx.notify();
                                            }
                                        })),
                                ),
                        ),
                )
            });

        branches_col = branches_col.child(branch_card);
    }

    if editable_branches {
        let nid_add = node_id;
        branches_col = branches_col.child(
            Button::new("wf-cond-add-branch")
                .secondary()
                .xsmall()
                .icon(theme::icon::PLUS)
                .label(loc.text("workflows.cond.add_branch").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(ed) = app.workflows_ui.editing.as_mut() {
                        ed.form.add_condition_branch(&nid_add);
                        ed.step_inputs = None;
                        cx.notify();
                    }
                })),
        );
    }

    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(widgets::field(
            loc.text("workflows.cond.mode").to_owned(),
            None,
            mode_select,
            cx,
        ))
        .when_some(rule_field, |col, el| col.child(el))
        .when_some(expr_field, |col, el| col.child(el))
        .when_some(router_fields, |col, el| col.child(el))
        .child(branches_col)
}

/// The question of a condition as data, comparison and value, or as an expression when it asks
/// more than that.
fn comparison_fields(
    fields: &Fields<'_>,
    expression: &str,
    si: &StepInputs,
    cx: &mut Context<SaioApp>,
) -> Div {
    let loc = fields.loc;
    let nc = &si.node_cfg;
    let read = Comparison::parse(expression);
    let raw = si.raw_expr || (read.is_none() && !expression.trim().is_empty());
    let read = read.filter(|_| !raw);
    let path = match &read {
        Some(comparison) => format!("{{{{{}}}}}", comparison.data),
        None => expression.trim().to_owned(),
    };
    let data = fields.data(Takes::Anything);
    let choose = fields.choose(
        "compared",
        Takes::Anything,
        &path,
        |app, datum, window, cx| match datum {
            Some(datum) => {
                let comparison = Comparison {
                    data: datum.path.trim_matches(['{', '}']).to_owned(),
                    test: Test::of(datum.value_type)[0],
                    value: String::new(),
                    number: None,
                };
                let of = datum.value_type;
                edit_step(app, move |n| {
                    n.config.condition.expression = comparison.to_expr(of);
                });
            }
            None => write_expression(app, window, cx),
        },
        cx,
    );
    let test = read.as_ref().map(|comparison| {
        let current = comparison.test;
        let value_type = data
            .iter()
            .find(|d| d.path == path)
            .map_or(crate::model::ValueType::Any, |d| d.value_type);
        let mut tests = Test::of(value_type).to_vec();
        if !tests.contains(&current) {
            tests.push(current);
        }
        let name = move |test: Test| {
            loc.text(&format!("workflows.test.{}", test.key()))
                .to_owned()
        };
        let h = cx.entity().clone();
        let button = Button::new("wf-cond-test")
            .debug_selector(|| "wf-cond-test".into())
            .secondary()
            .small()
            .label(name(current))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for test in tests.clone() {
                    let h = h.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name(test))
                            .checked(test == current)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(id) = ed.selected.clone()
                                    {
                                        let agents = ed.agents.clone().unwrap_or_default();
                                        ed.form.compare(&id, &agents, |c| c.test = test);
                                        ed.step_inputs = None;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        fields.plain("test", button, cx)
    });
    let asks_value = read.is_some_and(|c| c.test.takes_value());
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(choose)
        .when_some(test, |col, test| col.child(test))
        .when(asks_value, |col| {
            col.child(fields.plain("compared_value", Input::new(&nc.cond_value).small(), cx))
        })
        .when(raw, |col| {
            col.child(fields.with_data(
                "expression",
                Takes::Anything,
                insert_into!(nc.cond_expression),
                Input::new(&nc.cond_expression).small(),
                cx,
            ))
        })
}

/// What a rule's way says about itself, by the answer it takes, not by its place in the list.
fn answer_key(when: &str) -> &'static str {
    if matches!(when, WHEN_APPROVED | WHEN_PASSED | "true") {
        "when_yes"
    } else {
        "when_else"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_answer_decides_which_way_is_the_yes() {
        for yes in ["approved", "passed", "true"] {
            assert_eq!(super::answer_key(yes), "when_yes");
        }
        for other in ["changes_requested", "failed", "false"] {
            assert_eq!(super::answer_key(other), "when_else");
        }
    }
}
