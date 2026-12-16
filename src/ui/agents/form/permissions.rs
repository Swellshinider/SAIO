//! Profile permissions and their limits.

use super::*;
use crate::theme::px;

pub(super) fn render_permissions(
    locale: Locale,
    perms: &AgentPermissions,
    inputs: &FormInputs,
    wide: bool,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    macro_rules! perm_switch {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            widgets::toggle_switch(
                $id,
                locale.text($key).to_owned(),
                $val,
                false,
                cx.listener(move |app, next: &bool, _, cx| {
                    ($set)(&mut app.agents_ui.form.permissions, *next);
                    cx.notify();
                }),
            )
        }};
    }

    let switches = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            if wide { h_flex() } else { v_flex() }
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-read",
                    "agents.fs_read",
                    perms.filesystem.read,
                    |p: &mut AgentPermissions, v| p.filesystem.read = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-write",
                    "agents.fs_write",
                    perms.filesystem.write,
                    |p: &mut AgentPermissions, v| p.filesystem.write = v
                ))),
        )
        .child(
            if wide { h_flex() } else { v_flex() }
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-fs-del",
                    "agents.fs_delete",
                    perms.filesystem.delete,
                    |p: &mut AgentPermissions, v| p.filesystem.delete = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-shell",
                    "agents.shell_run",
                    perms.shell_execute,
                    |p: &mut AgentPermissions, v| {
                        p.shell_execute = v;
                        p.guarded_shell = v;
                        p.filesystem.delete = v || (p.filesystem.delete && p.filesystem.write);
                    }
                ))),
        )
        .child(
            if wide { h_flex() } else { v_flex() }
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().child(perm_switch!(
                    "perm-git-read",
                    "agents.git_read",
                    perms.git.read,
                    |p: &mut AgentPermissions, v| p.git.read = v
                )))
                .child(div().flex_1().child(perm_switch!(
                    "perm-can-ask",
                    "agents.can_ask",
                    perms.can_ask,
                    |p: &mut AgentPermissions, v| p.can_ask = v
                ))),
        );

    macro_rules! git_mode {
        ($id:expr, $key:expr, $val:expr, $set:expr) => {{
            let h = cx.entity().clone();
            let current = $val;
            let mode = |on: bool| {
                if on {
                    "agents.git_autonomous"
                } else {
                    "agents.git_manual"
                }
            };
            let select = Button::new($id)
                .secondary()
                .small()
                .label(locale.text(mode(current)).to_owned())
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for on in [false, true] {
                        let h = h.clone();
                        menu = menu.item(
                            PopupMenuItem::new(locale.text(mode(on)).to_owned())
                                .checked(current == on)
                                .on_click(move |_, _, cx| {
                                    h.update(cx, |app, cx| {
                                        ($set)(&mut app.agents_ui.form.permissions, on);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                });
            widgets::field(locale.text($key).to_owned(), None, select, cx)
        }};
    }
    let git_modes = if wide { h_flex() } else { v_flex() }
        .w_full()
        .gap(px(12.0))
        .child(git_mode!(
            "agent-git-commit",
            "agents.git_commit",
            perms.git.commit,
            |p: &mut AgentPermissions, v| p.git.commit = v
        ))
        .child(git_mode!(
            "agent-git-push",
            "agents.git_push",
            perms.git.push,
            |p: &mut AgentPermissions, v| p.git.push = v
        ))
        .child(git_mode!(
            "agent-git-pr",
            "agents.git_pull_request",
            perms.git.pull_request,
            |p: &mut AgentPermissions, v| p.git.pull_request = v
        ));

    macro_rules! perm_check {
        ($id:expr, $key:expr, $hint:expr, $val:expr, $set:expr) => {{
            v_flex()
                .w_full()
                .gap(px(4.0))
                .child(widgets::checkbox(
                    $id,
                    locale.text($key).to_owned(),
                    $val,
                    cx.listener(move |app, next: &bool, _, cx| {
                        ($set)(&mut app.agents_ui.form.permissions, *next);
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .max_w(px(theme::TEXT_WIDTH))
                        .text_xs()
                        .text_color(s.muted)
                        .child(locale.text($hint).to_owned()),
                )
        }};
    }
    let client_checks = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(perm_check!(
            "perm-guarded-shell",
            "agents.guarded_shell",
            "agents.guarded_shell_hint",
            perms.guarded_shell,
            |p: &mut AgentPermissions, v| p.guarded_shell = v
        ))
        .child(perm_check!(
            "perm-user-config",
            "agents.load_user_config",
            "agents.load_user_config_hint",
            perms.load_user_config,
            |p: &mut AgentPermissions, v| p.load_user_config = v
        ));

    let tools_note = v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(s.secondary)
                .child(locale.text("agents.tools").to_owned()),
        )
        .child(
            div()
                .max_w(px(theme::TEXT_WIDTH))
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("agents.tools_project_hint").to_owned()),
        );

    let app_h4 = cx.entity().clone();
    let cur_net = perms.network;
    let net_select = Button::new("agent-net-select")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("network.{}", cur_net.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in NetworkMode::ALL {
                let h = app_h4.clone();
                let label = locale.text(&format!("network.{}", mode.key())).to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_net == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.agents_ui.form.permissions.network = mode;
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });

    let app_h5 = cx.entity().clone();
    let cur_sec = perms.secrets;
    let sec_select = Button::new("agent-sec-select")
        .secondary()
        .small()
        .label(
            locale
                .text(&format!("agents.secrets.{}", cur_sec.key()))
                .to_owned(),
        )
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for mode in SecretsMode::ALL {
                let h = app_h5.clone();
                let label = locale
                    .text(&format!("agents.secrets.{}", mode.key()))
                    .to_owned();
                menu = menu.item(PopupMenuItem::new(label).checked(cur_sec == mode).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.agents_ui.form.permissions.secrets = mode;
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });

    theme::section(
        locale.text("agents.permissions").to_owned(),
        None,
        v_flex()
            .w_full()
            .gap(px(12.0))
            .child(switches)
            .child(git_modes)
            .child(client_checks)
            .child(tools_note)
            .child(widgets::field(
                locale.text("agents.paths_hint").to_owned(),
                None,
                Textarea::new(&inputs.paths).h(px(72.0)),
                cx,
            ))
            .child(widgets::field(
                locale.text("agents.writable_roots").to_owned(),
                Some(locale.text("agents.writable_roots_hint").to_owned().into()),
                Textarea::new(&inputs.writable_roots).h(px(56.0)),
                cx,
            ))
            .child(two_columns(
                wide,
                widgets::field(locale.text("agents.network"), None, net_select, cx),
                widgets::field(locale.text("agents.secrets"), None, sec_select, cx),
            ))
            .child(render_limits(locale, inputs, wide, cx)),
        cx,
    )
}

fn render_limits(locale: Locale, inputs: &FormInputs, wide: bool, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    let unlimited = locale.text("agents.unlimited").to_owned();
    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("agents.limits").to_owned()),
        )
        .child(two_columns(
            wide,
            widgets::field(
                locale.text("agents.max_turns").to_owned(),
                None,
                NumberInput::new(&inputs.max_turns)
                    .placeholder(unlimited.clone())
                    .small(),
                cx,
            ),
            widgets::field(
                locale.text("agents.max_runtime").to_owned(),
                None,
                NumberInput::new(&inputs.max_runtime)
                    .placeholder(unlimited.clone())
                    .small(),
                cx,
            ),
        ))
        .child(two_columns(
            wide,
            widgets::field(
                locale.text("agents.max_tool_calls").to_owned(),
                None,
                NumberInput::new(&inputs.max_tool_calls)
                    .placeholder(unlimited.clone())
                    .small(),
                cx,
            ),
            widgets::field(
                locale.text("agents.max_instances").to_owned(),
                None,
                NumberInput::new(&inputs.max_instances).small(),
                cx,
            ),
        ))
        .child(widgets::field(
            locale.text("agents.max_questions").to_owned(),
            None,
            NumberInput::new(&inputs.max_questions)
                .placeholder(unlimited)
                .small(),
            cx,
        ))
}
