//! Editable inspector sections for `File`, `Transform`, `Loop`, `Command`, `HttpRequest`,
//! `GitHub`, `DiscordWebhook`, `Agent.prompt_template`, and `FileOutputPolicy`.

use super::data_picker::{Fields, Takes, edit_step, insert_into, write_expression};
use super::*;
use crate::model::{
    DestinationKind, FileFormat, FileOp, FileOutputPolicy, GitHubOp, HttpMethod,
    ProjectDestination, TransformOp,
};
use crate::run::expr::Comparison;
use crate::theme::px;

pub(super) struct NodeConfigInputs {
    pub(super) prompt_template: Entity<TextareaState>,
    pub(super) cond_expression: Entity<InputState>,
    /// The value a condition compares its data with.
    pub(super) cond_value: Entity<InputState>,
    pub(super) file_path: Entity<InputState>,
    pub(super) file_content: Entity<TextareaState>,
    pub(super) transform_input: Entity<InputState>,
    pub(super) transform_field: Entity<InputState>,
    pub(super) transform_value: Entity<InputState>,
    pub(super) transform_template: Entity<TextareaState>,
    pub(super) transform_delimiter: Entity<InputState>,
    pub(super) loop_items: Entity<InputState>,
    pub(super) loop_max: Entity<InputState>,
    pub(super) cmd_program: Entity<InputState>,
    pub(super) cmd_args: Entity<TextareaState>,
    pub(super) cmd_cwd: Entity<InputState>,
    pub(super) http_path: Entity<InputState>,
    pub(super) http_body: Entity<TextareaState>,
    pub(super) gh_number: Entity<InputState>,
    pub(super) gh_title: Entity<InputState>,
    pub(super) gh_body: Entity<TextareaState>,
    pub(super) gh_branch: Entity<InputState>,
    pub(super) gh_labels: Entity<InputState>,
    pub(super) gh_state: Entity<InputState>,
    pub(super) discord_message: Entity<TextareaState>,
}

pub(super) fn create_node_config_inputs(
    nf: &NodeForm,
    window: &mut Window,
    subs: &mut Vec<Subscription>,
    cx: &mut Context<SaioApp>,
) -> NodeConfigInputs {
    let c = &nf.node.config;
    let prompt_template =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.prompt_template.clone()));
    let cond_expression =
        cx.new(|cx| InputState::new(window, cx).default_value(c.condition.expression.clone()));
    let compared = Comparison::parse(&c.condition.expression).map_or(String::new(), |c| c.value);
    let cond_value = cx.new(|cx| InputState::new(window, cx).default_value(compared));
    let file_path = cx.new(|cx| InputState::new(window, cx).default_value(c.file.path.clone()));
    let file_content =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.file.content_template.clone()));
    let transform_input =
        cx.new(|cx| InputState::new(window, cx).default_value(c.transform.input_expr.clone()));
    let transform_field =
        cx.new(|cx| InputState::new(window, cx).default_value(c.transform.field.clone()));
    let transform_value =
        cx.new(|cx| InputState::new(window, cx).default_value(c.transform.value.clone()));
    let transform_template =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.transform.template.clone()));
    let transform_delimiter =
        cx.new(|cx| InputState::new(window, cx).default_value(c.transform.delimiter.clone()));
    let loop_items =
        cx.new(|cx| InputState::new(window, cx).default_value(c.loop_cfg.items_expr.clone()));
    let loop_max = cx
        .new(|cx| InputState::new(window, cx).default_value(c.loop_cfg.max_iterations.to_string()));
    let cmd_program =
        cx.new(|cx| InputState::new(window, cx).default_value(c.command.program.clone()));
    let cmd_args =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.command.args.join("\n")));
    let cmd_cwd = cx.new(|cx| InputState::new(window, cx).default_value(c.command.cwd.clone()));
    let http_path = cx.new(|cx| InputState::new(window, cx).default_value(c.http.path.clone()));
    let http_body =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.http.body_template.clone()));
    let gh_number = cx.new(|cx| InputState::new(window, cx).default_value(c.github.number.clone()));
    let gh_title =
        cx.new(|cx| InputState::new(window, cx).default_value(c.github.title_template.clone()));
    let gh_body =
        cx.new(|cx| TextareaState::new(window, cx).default_value(c.github.body_template.clone()));
    let gh_branch = cx.new(|cx| InputState::new(window, cx).default_value(c.github.branch.clone()));
    let gh_labels =
        cx.new(|cx| InputState::new(window, cx).default_value(c.github.labels.join(", ")));
    let gh_state = cx.new(|cx| InputState::new(window, cx).default_value(c.github.state.clone()));
    let discord_message = cx
        .new(|cx| TextareaState::new(window, cx).default_value(c.discord.message_template.clone()));

    macro_rules! bind_text {
        ($field:ident, $inp:expr, $set:expr) => {
            subs.push(
                cx.subscribe_in(&$inp, window, |app, inp, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change)
                        && let Some(ed) = app.workflows_ui.editing.as_mut()
                        && let Some(cur) = ed
                            .step_inputs
                            .as_ref()
                            .filter(|si| si.node_cfg.$field == *inp)
                            .map(|si| si.node_id.clone())
                        && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
                    {
                        let set: fn(&mut NodeConfig, String) = $set;
                        set(&mut nf.node.config, inp.read(cx).value().to_string());
                        cx.notify();
                    }
                }),
            );
        };
    }

    bind_text!(prompt_template, prompt_template, |c: &mut NodeConfig, v| {
        c.prompt_template = v;
    });
    bind_text!(cond_expression, cond_expression, |c: &mut NodeConfig, v| {
        c.condition.expression = v;
    });
    bind_text!(file_path, file_path, |c: &mut NodeConfig, v| {
        c.file.path = v;
    });
    bind_text!(file_content, file_content, |c: &mut NodeConfig, v| {
        c.file.content_template = v;
    });
    bind_text!(transform_input, transform_input, |c: &mut NodeConfig, v| {
        c.transform.input_expr = v;
    });
    bind_text!(transform_field, transform_field, |c: &mut NodeConfig, v| {
        c.transform.field = v;
    });
    bind_text!(transform_value, transform_value, |c: &mut NodeConfig, v| {
        c.transform.value = v;
    });
    bind_text!(
        transform_template,
        transform_template,
        |c: &mut NodeConfig, v| c.transform.template = v
    );
    bind_text!(
        transform_delimiter,
        transform_delimiter,
        |c: &mut NodeConfig, v| c.transform.delimiter = v
    );
    bind_text!(loop_items, loop_items, |c: &mut NodeConfig, v| {
        c.loop_cfg.items_expr = v;
    });
    bind_text!(cmd_program, cmd_program, |c: &mut NodeConfig, v| {
        c.command.program = v;
    });
    bind_text!(cmd_args, cmd_args, |c: &mut NodeConfig, v| {
        c.command.args = v
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
    });
    bind_text!(cmd_cwd, cmd_cwd, |c: &mut NodeConfig, v| {
        c.command.cwd = v;
    });
    bind_text!(http_path, http_path, |c: &mut NodeConfig, v| {
        c.http.path = v;
    });
    bind_text!(http_body, http_body, |c: &mut NodeConfig, v| {
        c.http.body_template = v;
    });
    bind_text!(gh_number, gh_number, |c: &mut NodeConfig, v| {
        c.github.number = v;
    });
    bind_text!(gh_title, gh_title, |c: &mut NodeConfig, v| {
        c.github.title_template = v;
    });
    bind_text!(gh_body, gh_body, |c: &mut NodeConfig, v| {
        c.github.body_template = v;
    });
    bind_text!(gh_branch, gh_branch, |c: &mut NodeConfig, v| {
        c.github.branch = v;
    });
    bind_text!(gh_labels, gh_labels, |c: &mut NodeConfig, v| {
        c.github.labels = v
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    });
    bind_text!(gh_state, gh_state, |c: &mut NodeConfig, v| {
        c.github.state = v;
    });
    bind_text!(discord_message, discord_message, |c: &mut NodeConfig, v| {
        c.discord.message_template = v;
    });

    subs.push(
        cx.subscribe_in(&cond_value, window, |app, inp, ev: &InputEvent, _, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            let value = inp.read(cx).value().to_string();
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            let agents = ed.agents.clone().unwrap_or_default();
            let step = ed.step_inputs.as_ref();
            if let Some(id) = step
                .filter(|si| si.node_cfg.cond_value == *inp)
                .map(|si| si.node_id.clone())
            {
                ed.form.compare(&id, &agents, |c| c.value = value);
                cx.notify();
            }
        }),
    );
    subs.push(cx.subscribe_in(
        &loop_max,
        window,
        |app, inp, ev: &InputEvent, window, cx| {
            let Some(ed) = app.workflows_ui.editing.as_mut() else {
                return;
            };
            let Some(cur) = ed
                .step_inputs
                .as_ref()
                .filter(|si| si.node_cfg.loop_max == *inp)
                .map(|si| si.node_id.clone())
            else {
                return;
            };
            let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur) else {
                return;
            };
            match ev {
                InputEvent::Change => {
                    if let Ok(v) = inp.read(cx).value().trim().parse::<u32>() {
                        nf.node.config.loop_cfg.max_iterations = v;
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    let raw = inp.read(cx).value().to_string();
                    if let Ok(v) = raw.trim().parse::<u32>() {
                        nf.node.config.loop_cfg.max_iterations = v;
                    } else {
                        let canonical = nf.node.config.loop_cfg.max_iterations.to_string();
                        inp.update(cx, |s, cx| s.set_value(canonical, window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            }
        },
    ));
    subs.push(cx.subscribe_in(
        &loop_max,
        window,
        |app, inp, ev: &NumberInputEvent, window, cx| {
            let NumberInputEvent::Step(action) = *ev;
            if let Some(ed) = app.workflows_ui.editing.as_mut()
                && let Some(cur) = ed
                    .step_inputs
                    .as_ref()
                    .filter(|si| si.node_cfg.loop_max == *inp)
                    .map(|si| si.node_id.clone())
                && let Some(nf) = ed.form.nodes.iter_mut().find(|n| n.node.id == cur)
            {
                let next =
                    widgets::step_u32(nf.node.config.loop_cfg.max_iterations, action, 1, 1..=500);
                nf.node.config.loop_cfg.max_iterations = next;
                inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                cx.notify();
            }
        },
    ));

    NodeConfigInputs {
        prompt_template,
        cond_expression,
        cond_value,
        file_path,
        file_content,
        transform_input,
        transform_field,
        transform_value,
        transform_template,
        transform_delimiter,
        loop_items,
        loop_max,
        cmd_program,
        cmd_args,
        cmd_cwd,
        http_path,
        http_body,
        gh_number,
        gh_title,
        gh_body,
        gh_branch,
        gh_labels,
        gh_state,
        discord_message,
    }
}

fn active_destinations(app: &SaioApp) -> Vec<ProjectDestination> {
    let Some(root) = app.selected.as_deref() else {
        return Vec::new();
    };
    let Some(idx) = app.entry_index(root) else {
        return Vec::new();
    };
    let Mode::Project(ws) = &app.projects[idx].mode else {
        return Vec::new();
    };
    ws.store.destinations().unwrap_or_default()
}

pub(super) fn render_file_output_policy(
    loc: Locale,
    cur: FileOutputPolicy,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let h = cx.entity().clone();
    widgets::field(
        loc.text("workflows.node.file_output").to_owned(),
        Some(loc.text("workflows.hint.file_output").to_owned().into()),
        Button::new("wf-node-file-output")
            .secondary()
            .small()
            .label(
                loc.text(&format!("workflows.file_output.{}", cur.key()))
                    .to_owned(),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for opt in FileOutputPolicy::ALL {
                    let h = h.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            loc.text(&format!("workflows.file_output.{}", opt.key()))
                                .to_owned(),
                        )
                        .checked(cur == opt)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut()
                                    && let Some(sel) = ed.selected.clone()
                                    && let Some(nf) =
                                        ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                {
                                    nf.node.config.file_output = opt;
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
    .into_any_element()
}

pub(super) fn render_node_kind_config(
    app: &SaioApp,
    ed: &Editing,
    pos: usize,
    si: &StepInputs,
    agents: &[AgentProfile],
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let loc = app.locale;
    let node = &ed.form.nodes[pos].node;
    let nc = &si.node_cfg;
    let h = cx.entity().clone();
    let fields = Fields {
        loc,
        form: &ed.form,
        agents,
        step: &node.id,
    };

    match node.kind {
        NodeKind::File => {
            let cur_op = node.config.file.op;
            let cur_fmt = node.config.file.format;
            let h_op = h.clone();
            let h_fmt = h.clone();
            let op_btn = Button::new("wf-file-op")
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.file_op.{}", cur_op.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for op in FileOp::ALL {
                        let h = h_op.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.file_op.{}", op.key()))
                                    .to_owned(),
                            )
                            .checked(cur_op == op)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(sel) = ed.selected.clone()
                                        && let Some(nf) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                    {
                                        nf.node.config.file.op = op;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                });
            let fmt_btn = Button::new("wf-file-format")
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.file_format.{}", cur_fmt.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for fmt in FileFormat::ALL {
                        let h = h_fmt.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.file_format.{}", fmt.key()))
                                    .to_owned(),
                            )
                            .checked(cur_fmt == fmt)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(sel) = ed.selected.clone()
                                        && let Some(nf) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                    {
                                        nf.node.config.file.format = fmt;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                });

            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.0))
                            .child(div().flex_1().child(fields.plain("operation", op_btn, cx)))
                            .child(div().flex_1().child(fields.plain("format", fmt_btn, cx))),
                    )
                    .child(fields.with_data(
                        "path",
                        Takes::Trusted,
                        insert_into!(nc.file_path),
                        Input::new(&nc.file_path).small(),
                        cx,
                    ))
                    .when(cur_op == FileOp::Write, |col| {
                        col.child(fields.with_data(
                            "content_template",
                            Takes::Anything,
                            insert_into!(nc.file_content),
                            Textarea::new(&nc.file_content).h(px(72.0)),
                            cx,
                        ))
                    })
                    .child(render_file_output_policy(loc, node.config.file_output, cx))
                    .into_any_element(),
            )
        }
        NodeKind::Transform => {
            let cur_op = node.config.transform.op;
            let op_btn = Button::new("wf-transform-op")
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.transform_op.{}", cur_op.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for op in TransformOp::ALL {
                        let h = h.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.transform_op.{}", op.key()))
                                    .to_owned(),
                            )
                            .checked(cur_op == op)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(sel) = ed.selected.clone()
                                        && let Some(nf) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                    {
                                        nf.node.config.transform.op = op;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                });
            let show_field = matches!(cur_op, TransformOp::Filter | TransformOp::Aggregate);
            let show_value = matches!(cur_op, TransformOp::Filter | TransformOp::MapFields);
            let show_delim = matches!(cur_op, TransformOp::ParseCsv | TransformOp::FormatCsv);
            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(fields.plain("operation", op_btn, cx))
                    .when(cur_op != TransformOp::Template, |col| {
                        col.child(fields.with_data(
                            "input_expr",
                            Takes::Anything,
                            insert_into!(nc.transform_input),
                            Input::new(&nc.transform_input).small(),
                            cx,
                        ))
                    })
                    .when(show_field, |col| {
                        col.child(fields.plain(
                            "field",
                            Input::new(&nc.transform_field).small(),
                            cx,
                        ))
                    })
                    .when(show_value, |col| {
                        col.child(fields.plain(
                            "value",
                            Input::new(&nc.transform_value).small(),
                            cx,
                        ))
                    })
                    .when(cur_op == TransformOp::Template, |col| {
                        col.child(fields.with_data(
                            "template",
                            Takes::Anything,
                            insert_into!(nc.transform_template),
                            Textarea::new(&nc.transform_template).h(px(72.0)),
                            cx,
                        ))
                    })
                    .when(show_delim, |col| {
                        col.child(fields.plain(
                            "delimiter",
                            Input::new(&nc.transform_delimiter).small(),
                            cx,
                        ))
                    })
                    .into_any_element(),
            )
        }
        NodeKind::Loop => {
            let list = node.config.loop_cfg.items_expr.trim();
            let known = fields.data(Takes::List).iter().any(|d| d.path == list);
            let raw = si.raw_expr || !(list.is_empty() || known);
            let choose = fields.choose(
                "items_expr",
                Takes::List,
                list,
                |app, datum, window, cx| match datum {
                    Some(datum) => {
                        let path = datum.path.clone();
                        edit_step(app, |n| n.config.loop_cfg.items_expr = path);
                    }
                    None => write_expression(app, window, cx),
                },
                cx,
            );
            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(choose)
                    .when(raw, |col| {
                        col.child(fields.with_data(
                            "expression",
                            Takes::Anything,
                            insert_into!(nc.loop_items),
                            Input::new(&nc.loop_items).small(),
                            cx,
                        ))
                    })
                    .child(loop_target(&fields, node, cx))
                    .child(fields.plain(
                        "max_iterations",
                        NumberInput::new(&nc.loop_max).small(),
                        cx,
                    ))
                    .into_any_element(),
            )
        }
        NodeKind::Command => Some(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(fields.with_data(
                    "program",
                    Takes::Trusted,
                    insert_into!(nc.cmd_program),
                    Input::new(&nc.cmd_program).small(),
                    cx,
                ))
                .child(fields.with_data(
                    "args",
                    Takes::Trusted,
                    insert_into!(nc.cmd_args),
                    Textarea::new(&nc.cmd_args).h(px(64.0)),
                    cx,
                ))
                .child(fields.with_data(
                    "cwd",
                    Takes::Trusted,
                    insert_into!(nc.cmd_cwd),
                    Input::new(&nc.cmd_cwd).small(),
                    cx,
                ))
                .into_any_element(),
        ),
        NodeKind::HttpRequest => {
            let cur_method = node.config.http.method;
            let cur_dest = node.config.http.destination_id.clone();
            let dests: Vec<ProjectDestination> = active_destinations(app)
                .into_iter()
                .filter(|d| matches!(d.kind, DestinationKind::HttpApi { .. }))
                .collect();
            let dest_label = dests
                .iter()
                .find(|d| d.id == cur_dest)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| {
                    if cur_dest.is_empty() {
                        loc.text("workflows.node.select_destination").to_owned()
                    } else {
                        cur_dest.clone()
                    }
                });
            let h_dest = h.clone();
            let dest_btn = Button::new("wf-http-dest")
                .secondary()
                .small()
                .label(dest_label)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for d in &dests {
                        let h = h_dest.clone();
                        let id = d.id.clone();
                        menu = menu.item(
                            PopupMenuItem::new(d.name.clone())
                                .checked(cur_dest == d.id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && let Some(sel) = ed.selected.clone()
                                            && let Some(nf) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                        {
                                            nf.node.config.http.destination_id = id.clone();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });
            let method_btn = Button::new("wf-http-method")
                .secondary()
                .small()
                .label(cur_method.as_str().to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for m in HttpMethod::ALL {
                        let h = h.clone();
                        menu = menu.item(
                            PopupMenuItem::new(m.as_str().to_owned())
                                .checked(cur_method == m)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && let Some(sel) = ed.selected.clone()
                                            && let Some(nf) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                        {
                                            nf.node.config.http.method = m;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });
            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(fields.plain("destination", dest_btn, cx))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.0))
                            .child(fields.plain("method", method_btn, cx))
                            .child(div().flex_1().child(fields.with_data(
                                "http_path",
                                Takes::Trusted,
                                insert_into!(nc.http_path),
                                Input::new(&nc.http_path).small(),
                                cx,
                            ))),
                    )
                    .child(fields.with_data(
                        "body_template",
                        Takes::Anything,
                        insert_into!(nc.http_body),
                        Textarea::new(&nc.http_body).h(px(72.0)),
                        cx,
                    ))
                    .into_any_element(),
            )
        }
        NodeKind::GitHub => {
            let cur_op = node.config.github.op;
            let writes = matches!(
                cur_op,
                GitHubOp::CreateIssue | GitHubOp::UpdateIssue | GitHubOp::OpenPr
            );
            let op_btn = Button::new("wf-gh-op")
                .secondary()
                .small()
                .label(
                    loc.text(&format!("workflows.github_op.{}", cur_op.key()))
                        .to_owned(),
                )
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for op in GitHubOp::ALL {
                        let h = h.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                loc.text(&format!("workflows.github_op.{}", op.key()))
                                    .to_owned(),
                            )
                            .checked(cur_op == op)
                            .on_click(move |_, _, cx| {
                                h.update(cx, |app, cx| {
                                    if let Some(ed) = app.workflows_ui.editing.as_mut()
                                        && let Some(sel) = ed.selected.clone()
                                        && let Some(nf) =
                                            ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                    {
                                        nf.node.config.github.op = op;
                                        cx.notify();
                                    }
                                });
                            }),
                        );
                    }
                    menu
                });
            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(fields.plain("operation", op_btn, cx))
                    .when(
                        matches!(
                            cur_op,
                            GitHubOp::OpenPr | GitHubOp::GetPrChecks | GitHubOp::MergePr
                        ),
                        |col| {
                            col.child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .child(loc.text("workflows.github_op.publish_hint").to_owned()),
                            )
                        },
                    )
                    .when(
                        !matches!(
                            cur_op,
                            GitHubOp::CreateIssue | GitHubOp::CreateBranch | GitHubOp::OpenPr
                        ),
                        |col| {
                            col.child(fields.with_data(
                                "number",
                                Takes::Trusted,
                                insert_into!(nc.gh_number),
                                Input::new(&nc.gh_number).small(),
                                cx,
                            ))
                        },
                    )
                    .when(writes, |col| {
                        col.child(fields.with_data(
                            "title_template",
                            Takes::Anything,
                            insert_into!(nc.gh_title),
                            Input::new(&nc.gh_title).small(),
                            cx,
                        ))
                    })
                    .when(writes || cur_op == GitHubOp::AddComment, |col| {
                        col.child(fields.with_data(
                            "github_body",
                            Takes::Anything,
                            insert_into!(nc.gh_body),
                            Textarea::new(&nc.gh_body).h(px(64.0)),
                            cx,
                        ))
                    })
                    .when(
                        matches!(cur_op, GitHubOp::CreateBranch | GitHubOp::GetPrChecks),
                        |col| {
                            col.child(fields.with_data(
                                "branch",
                                Takes::Trusted,
                                insert_into!(nc.gh_branch),
                                Input::new(&nc.gh_branch).small(),
                                cx,
                            ))
                        },
                    )
                    .when(cur_op == GitHubOp::CreateIssue, |col| {
                        col.child(fields.plain("labels", Input::new(&nc.gh_labels).small(), cx))
                    })
                    .when(cur_op == GitHubOp::UpdateIssue, |col| {
                        col.child(fields.plain("state", Input::new(&nc.gh_state).small(), cx))
                    })
                    .into_any_element(),
            )
        }
        NodeKind::DiscordWebhook => {
            let cur_dest = node.config.discord.destination_id.clone();
            let dests: Vec<ProjectDestination> = active_destinations(app)
                .into_iter()
                .filter(|d| matches!(d.kind, DestinationKind::DiscordWebhook { .. }))
                .collect();
            let dest_label = dests
                .iter()
                .find(|d| d.id == cur_dest)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| {
                    if cur_dest.is_empty() {
                        loc.text("workflows.node.select_destination").to_owned()
                    } else {
                        cur_dest.clone()
                    }
                });
            let dest_btn = Button::new("wf-discord-dest")
                .secondary()
                .small()
                .label(dest_label)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for d in &dests {
                        let h = h.clone();
                        let id = d.id.clone();
                        menu = menu.item(
                            PopupMenuItem::new(d.name.clone())
                                .checked(cur_dest == d.id)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        if let Some(ed) = app.workflows_ui.editing.as_mut()
                                            && let Some(sel) = ed.selected.clone()
                                            && let Some(nf) =
                                                ed.form.nodes.iter_mut().find(|n| n.node.id == sel)
                                        {
                                            nf.node.config.discord.destination_id = id.clone();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });
            Some(
                v_flex()
                    .w_full()
                    .gap(px(10.0))
                    .child(fields.plain("destination", dest_btn, cx))
                    .child(fields.with_data(
                        "message_template",
                        Takes::Anything,
                        insert_into!(nc.discord_message),
                        Textarea::new(&nc.discord_message).h(px(80.0)),
                        cx,
                    ))
                    .into_any_element(),
            )
        }
        _ => None,
    }
}

/// The first step a loop repeats, the same link as its "for each item" port.
fn loop_target(fields: &Fields<'_>, node: &FlowNode, cx: &mut Context<SaioApp>) -> Div {
    let target = node.config.loop_cfg.target_node.clone();
    let none = fields.loc.text("workflows.node.target_none").to_owned();
    let label = if target.is_empty() {
        none.clone()
    } else {
        target.clone()
    };
    let steps: Vec<String> = fields
        .form
        .ids()
        .into_iter()
        .filter(|id| *id != node.id)
        .collect();
    let (owner, h) = (node.id.clone(), cx.entity().clone());
    let button = Button::new("wf-loop-target")
        .debug_selector(|| "wf-loop-target".into())
        .secondary()
        .small()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for step in std::iter::once(None).chain(steps.iter().map(Some)) {
                let (h, owner, old, new) =
                    (h.clone(), owner.clone(), target.clone(), step.cloned());
                let label = step.unwrap_or(&none).clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(step.map_or("", String::as_str) == target)
                        .on_click(move |_, _, cx| {
                            h.update(cx, |app, cx| {
                                if let Some(ed) = app.workflows_ui.editing.as_mut() {
                                    match &new {
                                        Some(id) => ed.form.connect_port(&owner, Port::Each, id),
                                        None => ed.form.disconnect(&owner, &old),
                                    };
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });
    fields.plain("target", button, cx)
}
