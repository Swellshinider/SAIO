//! Settings → Limits and tools: per-project authorized external destinations and OS-encrypted
//! secret references. Secret values are never read back or rendered in the UI.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{Mode, SaioApp};
use crate::model::{DestinationKind, HttpMethod, ProjectDestination, SecretMeta};
use crate::secrets::{OsSecrets, SecretBackend};
use crate::theme::px;
use crate::theme::{self, Tone};
use crate::ui::confirm::{self, Confirm};
use crate::ui::{error_text, widgets};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DestKindOpt {
    #[default]
    DiscordWebhook,
    HttpApi,
}

#[derive(Default)]
pub(super) struct DestinationsState {
    secret_name: Option<Entity<InputState>>,
    secret_value: Option<Entity<InputState>>,
    dest_name: Option<Entity<InputState>>,
    dest_base_url: Option<Entity<InputState>>,
    dest_auth_header: Option<Entity<InputState>>,
    dest_kind: DestKindOpt,
    dest_secret_id: Option<String>,
    confirm_delete_dest: Option<(String, String)>,
    confirm_delete_secret: Option<(String, String)>,
}

pub(super) fn ensure_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    let st = &mut app.projects[index].screens.policies.destinations;
    if st.secret_name.is_none() {
        st.secret_name =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("DISCORD_WEBHOOK")));
    }
    if st.secret_value.is_none() {
        st.secret_value = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("••••••••")
                .masked(true)
        }));
    }
    if st.dest_name.is_none() {
        st.dest_name = Some(cx.new(|cx| InputState::new(window, cx).placeholder("Alerts")));
    }
    if st.dest_base_url.is_none() {
        st.dest_base_url =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("https://api.example.com")));
    }
    if st.dest_auth_header.is_none() {
        st.dest_auth_header =
            Some(cx.new(|cx| InputState::new(window, cx).default_value("Authorization")));
    }
}

pub(super) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let st = &app.projects[index].screens.policies.destinations;
    if let Some((id, name)) = st.confirm_delete_dest.clone() {
        let root_c = root.clone();
        let ask = Confirm {
            id: "policies-dest-delete",
            title: locale.text("policies.destinations.delete_title").to_owned(),
            prompt: locale.text("policies.destinations.delete_body").to_owned(),
            subject: Some(name),
            extra: None,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("common.delete").to_owned(),
            blocked: false,
        };
        return Some(confirm::dialog(
            ask,
            move |app| {
                if let Some(i) = app.entry_index(&root_c) {
                    app.projects[i]
                        .screens
                        .policies
                        .destinations
                        .confirm_delete_dest = None;
                }
            },
            move |app, cx| {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i]
                        .screens
                        .policies
                        .destinations
                        .confirm_delete_dest = None;
                    if let Mode::Project(ws) = &app.projects[i].mode {
                        match ws.store.delete_destination(&id) {
                            Ok(()) => app.toasts.push(
                                app.locale.text("policies.destinations.deleted"),
                                Tone::Success,
                            ),
                            Err(e) => app.toasts.push(error_text(app.locale, &e), Tone::Danger),
                        }
                        cx.notify();
                    }
                }
            },
            cx,
        ));
    }
    if let Some((id, name)) = st.confirm_delete_secret.clone() {
        let root_c = root.clone();
        let ask = Confirm {
            id: "policies-secret-delete",
            title: locale.text("policies.secrets.delete_title").to_owned(),
            prompt: locale.text("policies.secrets.delete_body").to_owned(),
            subject: Some(name),
            extra: None,
            back: locale.text("common.cancel").to_owned(),
            accept: locale.text("common.delete").to_owned(),
            blocked: false,
        };
        return Some(confirm::dialog(
            ask,
            move |app| {
                if let Some(i) = app.entry_index(&root_c) {
                    app.projects[i]
                        .screens
                        .policies
                        .destinations
                        .confirm_delete_secret = None;
                }
            },
            move |app, cx| {
                if let Some(i) = app.entry_index(&root) {
                    app.projects[i]
                        .screens
                        .policies
                        .destinations
                        .confirm_delete_secret = None;
                    let proj_root = app.projects[i].root.clone();
                    if let Mode::Project(ws) = &app.projects[i].mode {
                        let _ = OsSecrets.delete(&proj_root, &id);
                        match ws.store.delete_secret_meta(&id) {
                            Ok(()) => {
                                let dest_st = &mut app.projects[i].screens.policies.destinations;
                                if dest_st.dest_secret_id.as_deref() == Some(id.as_str()) {
                                    dest_st.dest_secret_id = None;
                                }
                                app.toasts.push(
                                    app.locale.text("policies.secrets.deleted"),
                                    Tone::Success,
                                );
                            }
                            Err(e) => app.toasts.push(error_text(app.locale, &e), Tone::Danger),
                        }
                        cx.notify();
                    }
                }
            },
            cx,
        ));
    }
    None
}

pub(super) fn render_destinations_section(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let root = app.projects[index].root.clone();
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };
    let destinations: Vec<ProjectDestination> = ws.store.destinations().unwrap_or_default();
    let secrets: Vec<SecretMeta> = ws.store.secret_metas().unwrap_or_default();
    let st = &app.projects[index].screens.policies.destinations;

    let mut body = v_flex().w_full().gap(px(10.0));
    if destinations.is_empty() {
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(s.muted)
                .child(locale.text("policies.destinations.empty").to_owned()),
        );
    } else {
        for (di, dest) in destinations.iter().enumerate() {
            let kind_label = match &dest.kind {
                DestinationKind::HttpApi { base_url, .. } => format!("HTTP · {base_url}"),
                DestinationKind::DiscordWebhook { .. } => "Discord webhook".to_owned(),
            };
            let did = dest.id.clone();
            let dname = dest.name.clone();
            let r_del = root.clone();
            body = body.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(s.canvas)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .truncate()
                            .child(format!("{} — {kind_label}", dest.name)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(theme::chip(
                                if dest.enabled {
                                    locale.text("common.enabled").to_owned()
                                } else {
                                    locale.text("common.disabled").to_owned()
                                },
                                cx,
                            ))
                            .child(
                                Button::new(("pol-dest-del", di))
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::TRASH)
                                    .tooltip(locale.text("common.delete").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(i) = app.entry_index(&r_del) {
                                            app.projects[i]
                                                .screens
                                                .policies
                                                .destinations
                                                .confirm_delete_dest =
                                                Some((did.clone(), dname.clone()));
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            );
        }
    }

    // Add destination form.
    if let (Some(name_i), Some(url_i), Some(hdr_i)) = (
        st.dest_name.as_ref(),
        st.dest_base_url.as_ref(),
        st.dest_auth_header.as_ref(),
    ) {
        let cur_kind = st.dest_kind;
        let valid_sec = st
            .dest_secret_id
            .as_deref()
            .filter(|id| secrets.iter().any(|s| s.id == *id))
            .map(str::to_owned);
        let cur_sec = valid_sec.clone().unwrap_or_default();
        let sec_label = if let Some(found) = secrets.iter().find(|sec| sec.id == cur_sec) {
            found.name.clone()
        } else if cur_kind == DestKindOpt::HttpApi {
            locale.text("common.none").to_owned()
        } else {
            locale
                .text("policies.destinations.select_secret")
                .to_owned()
        };

        let discord_label = locale.text("policies.destinations.kind_discord").to_owned();
        let http_label = locale.text("policies.destinations.kind_http").to_owned();
        let none_label = locale.text("common.none").to_owned();

        let view_k = cx.entity().clone();
        let root_k = root.clone();
        let d_lbl_menu = discord_label.clone();
        let h_lbl_menu = http_label.clone();
        let kind_btn = Button::new("pol-dest-kind")
            .secondary()
            .xsmall()
            .label(match cur_kind {
                DestKindOpt::DiscordWebhook => discord_label,
                DestKindOpt::HttpApi => http_label,
            })
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let v1 = view_k.clone();
                let r1 = root_k.clone();
                let v2 = view_k.clone();
                let r2 = root_k.clone();
                menu.item(
                    PopupMenuItem::new(d_lbl_menu.clone())
                        .checked(cur_kind == DestKindOpt::DiscordWebhook)
                        .on_click(move |_, _, cx| {
                            v1.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r1) {
                                    app.projects[i].screens.policies.destinations.dest_kind =
                                        DestKindOpt::DiscordWebhook;
                                    cx.notify();
                                }
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(h_lbl_menu.clone())
                        .checked(cur_kind == DestKindOpt::HttpApi)
                        .on_click(move |_, _, cx| {
                            v2.update(cx, |app, cx| {
                                if let Some(i) = app.entry_index(&r2) {
                                    app.projects[i].screens.policies.destinations.dest_kind =
                                        DestKindOpt::HttpApi;
                                    cx.notify();
                                }
                            });
                        }),
                )
            });

        let view_s = cx.entity().clone();
        let root_s = root.clone();
        let sec_menu = secrets.clone();
        let sec_btn = Button::new("pol-dest-secret")
            .secondary()
            .xsmall()
            .label(sec_label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                if cur_kind == DestKindOpt::HttpApi {
                    let vn = view_s.clone();
                    let rn = root_s.clone();
                    menu = menu.item(
                        PopupMenuItem::new(none_label.clone())
                            .checked(cur_sec.is_empty())
                            .on_click(move |_, _, cx| {
                                vn.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&rn) {
                                        app.projects[i]
                                            .screens
                                            .policies
                                            .destinations
                                            .dest_secret_id = None;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                for sec in &sec_menu {
                    let v = view_s.clone();
                    let r = root_s.clone();
                    let sid = sec.id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(sec.name.clone())
                            .checked(cur_sec == sec.id)
                            .on_click(move |_, _, cx| {
                                v.update(cx, |app, cx| {
                                    if let Some(i) = app.entry_index(&r) {
                                        app.projects[i]
                                            .screens
                                            .policies
                                            .destinations
                                            .dest_secret_id = Some(sid.clone());
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });

        let root_add = root.clone();
        let valid_sec_ids: Vec<String> = secrets.iter().map(|s| s.id.clone()).collect();
        body = body.child(
            v_flex()
                .w_full()
                .p(px(10.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .bg(s.canvas)
                .border_1()
                .border_color(s.border)
                .child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .gap(px(8.0))
                        .child(div().flex_1().child(widgets::field(
                            locale.text("policies.destinations.name").to_owned(),
                            None,
                            Input::new(name_i).small(),
                            cx,
                        )))
                        .child(widgets::field(
                            locale.text("policies.destinations.kind").to_owned(),
                            None,
                            kind_btn,
                            cx,
                        ))
                        .child(widgets::field(
                            locale.text("policies.destinations.secret").to_owned(),
                            None,
                            sec_btn,
                            cx,
                        )),
                )
                .when(cur_kind == DestKindOpt::HttpApi, |col| {
                    col.child(
                        h_flex()
                            .w_full()
                            .gap(px(8.0))
                            .child(div().flex_1().child(widgets::field(
                                locale.text("policies.destinations.base_url").to_owned(),
                                None,
                                Input::new(url_i).small(),
                                cx,
                            )))
                            .child(div().flex_1().child(widgets::field(
                                locale.text("policies.destinations.auth_header").to_owned(),
                                None,
                                Input::new(hdr_i).small(),
                                cx,
                            ))),
                    )
                })
                .child(
                    Button::new("pol-dest-add")
                        .primary()
                        .xsmall()
                        .label(locale.text("policies.destinations.add").to_owned())
                        .on_click(cx.listener(move |app, _, window, cx| {
                            let Some(i) = app.entry_index(&root_add) else {
                                return;
                            };
                            let (kind, name_v, url_v, hdr_v, sec_id) = {
                                let st = &app.projects[i].screens.policies.destinations;
                                (
                                    st.dest_kind,
                                    st.dest_name
                                        .as_ref()
                                        .map(|e| e.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    st.dest_base_url
                                        .as_ref()
                                        .map(|e| e.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    st.dest_auth_header
                                        .as_ref()
                                        .map(|e| e.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    st.dest_secret_id
                                        .clone()
                                        .filter(|id| valid_sec_ids.contains(id))
                                        .unwrap_or_default(),
                                )
                            };
                            let dest_kind = match kind {
                                DestKindOpt::DiscordWebhook => {
                                    DestinationKind::DiscordWebhook { secret_id: sec_id }
                                }
                                DestKindOpt::HttpApi => DestinationKind::HttpApi {
                                    base_url: url_v.trim().to_owned(),
                                    allowed_methods: HttpMethod::ALL.to_vec(),
                                    secret_id: (!sec_id.is_empty()).then_some(sec_id),
                                    auth_header: hdr_v.trim().to_owned(),
                                },
                            };
                            let dest = ProjectDestination {
                                name: name_v,
                                kind: dest_kind,
                                enabled: true,
                                ..ProjectDestination::default()
                            };
                            if let Mode::Project(ws) = &app.projects[i].mode {
                                match ws.store.save_destination(&dest) {
                                    Ok(_) => {
                                        if let Some(inp) = app.projects[i]
                                            .screens
                                            .policies
                                            .destinations
                                            .dest_name
                                            .clone()
                                        {
                                            inp.update(cx, |s, cx| {
                                                s.set_value(String::new(), window, cx)
                                            });
                                        }
                                        app.toasts.push(
                                            app.locale.text("policies.destinations.created"),
                                            Tone::Success,
                                        );
                                    }
                                    Err(e) => {
                                        app.toasts.push(error_text(app.locale, &e), Tone::Danger)
                                    }
                                }
                                cx.notify();
                            }
                        })),
                ),
        );
    }

    // Secrets list + create form (masked input cleared immediately on save).
    let mut secrets_col = v_flex().w_full().pt(px(8.0)).gap(px(6.0)).child(
        div()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(s.text)
            .child(locale.text("policies.secrets.title").to_owned()),
    );
    if secrets.is_empty() {
        secrets_col = secrets_col.child(
            div()
                .text_size(px(12.0))
                .text_color(s.muted)
                .child(locale.text("policies.secrets.empty").to_owned()),
        );
    } else {
        for (si, sec) in secrets.iter().enumerate() {
            let sid = sec.id.clone();
            let sname = sec.name.clone();
            let r_sdel = root.clone();
            secrets_col = secrets_col.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(s.muted)
                            .truncate()
                            .child(format!("{} ({})", sec.name, sec.id)),
                    )
                    .child(
                        Button::new(("pol-sec-del", si))
                            .ghost()
                            .xsmall()
                            .icon(theme::icon::TRASH)
                            .tooltip(locale.text("common.delete").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(i) = app.entry_index(&r_sdel) {
                                    app.projects[i]
                                        .screens
                                        .policies
                                        .destinations
                                        .confirm_delete_secret = Some((sid.clone(), sname.clone()));
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
    }
    if let (Some(sn_i), Some(sv_i)) = (st.secret_name.as_ref(), st.secret_value.as_ref()) {
        let root_sadd = root.clone();
        secrets_col = secrets_col.child(
            h_flex()
                .w_full()
                .items_end()
                .gap(px(8.0))
                .child(div().flex_1().child(widgets::field(
                    locale.text("policies.secrets.name").to_owned(),
                    None,
                    Input::new(sn_i).small(),
                    cx,
                )))
                .child(div().flex_1().child(widgets::field(
                    locale.text("policies.secrets.value").to_owned(),
                    None,
                    Input::new(sv_i).small(),
                    cx,
                )))
                .child(
                    Button::new("pol-sec-add")
                        .primary()
                        .small()
                        .label(locale.text("policies.secrets.add").to_owned())
                        .on_click(cx.listener(move |app, _, window, cx| {
                            let Some(i) = app.entry_index(&root_sadd) else {
                                return;
                            };
                            let (sname, sval) = {
                                let st = &app.projects[i].screens.policies.destinations;
                                (
                                    st.secret_name
                                        .as_ref()
                                        .map(|e| e.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    st.secret_value
                                        .as_ref()
                                        .map(|e| e.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                )
                            };
                            if sval.is_empty() {
                                app.toasts.push(
                                    error_text(
                                        app.locale,
                                        &crate::error::Error::Validation("secret_not_found"),
                                    ),
                                    Tone::Danger,
                                );
                                cx.notify();
                                return;
                            }
                            let proj_root = app.projects[i].root.clone();
                            let meta_res = {
                                let Mode::Project(ws) = &app.projects[i].mode else {
                                    return;
                                };
                                ws.store.save_secret_meta(&SecretMeta {
                                    name: sname,
                                    ..SecretMeta::default()
                                })
                            };
                            match meta_res {
                                Ok(saved) => {
                                    if let Err(e) = OsSecrets.put(&proj_root, &saved.id, &sval) {
                                        if let Mode::Project(ws) = &app.projects[i].mode {
                                            let _ = ws.store.delete_secret_meta(&saved.id);
                                        }
                                        app.toasts.push(error_text(app.locale, &e), Tone::Danger);
                                    } else {
                                        if let Some(inp) = app.projects[i]
                                            .screens
                                            .policies
                                            .destinations
                                            .secret_name
                                            .clone()
                                        {
                                            inp.update(cx, |s, cx| {
                                                s.set_value(String::new(), window, cx)
                                            });
                                        }
                                        if let Some(inp) = app.projects[i]
                                            .screens
                                            .policies
                                            .destinations
                                            .secret_value
                                            .clone()
                                        {
                                            inp.update(cx, |s, cx| {
                                                s.set_value(String::new(), window, cx)
                                            });
                                        }
                                        app.toasts.push(
                                            app.locale.text("policies.secrets.created"),
                                            Tone::Success,
                                        );
                                    }
                                }
                                Err(e) => app.toasts.push(error_text(app.locale, &e), Tone::Danger),
                            }
                            cx.notify();
                        })),
                ),
        );
    }

    theme::card(cx)
        .w_full()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("policies.destinations.title").to_owned()),
        )
        .child(body)
        .child(secrets_col)
        .into_any_element()
}
