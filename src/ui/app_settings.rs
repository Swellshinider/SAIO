//! Global App Settings: Appearance (theme and language), Updates, Conversations and Providers.
//! It does not depend on the selected project.

use std::ops::RangeInclusive;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, NumberInput, NumberInputEvent};
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{providers, widgets};
use crate::app::SaioApp;
use crate::i18n::Locale;
use crate::project::{Registry, ThemePreference};
use crate::theme::{self, Tone};
use crate::update::{self, UpdateState};

/// The number fields of the Conversations section, made on first render.
pub struct ConversationInputs {
    queued: Entity<InputState>,
    attachments: Entity<InputState>,
    idle: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// One conversation limit in the `Registry`.
type Limit = fn(&mut Registry) -> &mut u32;

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let appearance = appearance(app, cx);
    let updates = updates(app, cx);
    let conversations = conversations(app, window, cx);
    let providers = providers::render(app, cx);

    let body = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(theme::section(
            locale.text("app_settings.appearance").to_owned(),
            Some(
                locale
                    .text("app_settings.appearance_hint")
                    .to_owned()
                    .into(),
            ),
            appearance,
            cx,
        ))
        .child(theme::section(
            locale.text("app_settings.updates").to_owned(),
            Some(locale.text("app_settings.updates_hint").to_owned().into()),
            updates,
            cx,
        ))
        .child(theme::section(
            locale.text("app_settings.conversations").to_owned(),
            Some(
                locale
                    .text("app_settings.conversations_hint")
                    .to_owned()
                    .into(),
            ),
            conversations,
            cx,
        ))
        .child(theme::section(
            locale.text("settings.providers").to_owned(),
            Some(locale.text("providers.intro").to_owned().into()),
            providers,
            cx,
        ));

    theme::page(
        locale.text("nav.settings").to_owned(),
        Some(locale.text("app_settings.subtitle").to_owned().into()),
        None,
        body,
        cx,
    )
}

fn updates(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let current = format!("SAIO {}", update::current_version_label());

    let (status_tone, status_label) = match &app.update_state {
        UpdateState::Idle => (Tone::Neutral, locale.text("update.status.idle").to_owned()),
        UpdateState::Checking => (Tone::Info, locale.text("update.status.checking").to_owned()),
        UpdateState::UpToDate { .. } => (
            Tone::Success,
            locale.text("update.status.up_to_date").to_owned(),
        ),
        UpdateState::Available(info) => (
            Tone::Info,
            locale.format("update.status.available", &[("version", &info.version)]),
        ),
        UpdateState::Downloading {
            downloaded, total, ..
        } => {
            let label = match total
                .filter(|t| *t > 0)
                .map(|t| ((*downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as u8)
            {
                Some(pct) => locale.format("update.downloading_pct", &[("pct", &pct.to_string())]),
                None => locale.text("update.downloading").to_owned(),
            };
            (Tone::Info, label)
        }
        UpdateState::Verifying(_) => (Tone::Info, locale.text("update.verifying").to_owned()),
        UpdateState::ReadyToRestart(staged) => (
            Tone::Success,
            locale.format(
                "update.status.ready",
                &[("version", &staged.release.version)],
            ),
        ),
        UpdateState::ManualInstallRequired(staged) => (
            Tone::Warning,
            locale.format(
                "update.status.manual",
                &[("version", &staged.release.version)],
            ),
        ),
        UpdateState::Failed { code, .. } => (
            Tone::Danger,
            locale.text(&format!("error.{code}")).to_owned(),
        ),
    };

    let primary_action = match &app.update_state {
        UpdateState::Available(info) => {
            let release = info.clone();
            Some(
                Button::new("app-updates-download")
                    .debug_selector(|| "app-updates-download".into())
                    .primary()
                    .small()
                    .label(locale.text("update.download").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.download_update(release.clone(), cx);
                    })),
            )
        }
        UpdateState::ReadyToRestart(_) => Some(
            Button::new("app-updates-restart")
                .debug_selector(|| "app-updates-restart".into())
                .primary()
                .small()
                .label(locale.text("update.restart_now").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.request_restart_to_update(cx);
                })),
        ),
        _ => None,
    };

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.text)
                                .child(current),
                        )
                        .child(theme::badge(status_tone, status_label, cx)),
                ),
        )
        .child(widgets::checkbox(
            "app-updates-check-startup",
            locale.text("update.check_on_startup").to_owned(),
            app.registry.check_updates_on_startup,
            cx.listener(|app, checked: &bool, _, cx| {
                app.set_check_updates_on_startup(*checked);
                cx.notify();
            }),
        ))
        .child(widgets::checkbox(
            "app-updates-show-notes",
            locale.text("update.show_notes_after_update").to_owned(),
            app.registry.show_release_notes_after_update,
            cx.listener(|app, checked: &bool, _, cx| {
                app.set_show_release_notes_after_update(*checked);
                cx.notify();
            }),
        ))
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("app-updates-check-now")
                        .debug_selector(|| "app-updates-check-now".into())
                        .secondary()
                        .small()
                        .disabled(app.update_state.is_busy())
                        .label(locale.text("update.check_now").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.check_for_updates(cx);
                        })),
                )
                .child(
                    Button::new("app-updates-release-notes")
                        .debug_selector(|| "app-updates-release-notes".into())
                        .secondary()
                        .small()
                        .label(locale.text("update.release_notes").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.open_release_notes(cx);
                        })),
                )
                .when_some(primary_action, |row, btn| row.child(btn)),
        )
}

fn appearance(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let current_theme = app.registry.theme;

    let row = |label: &str| {
        h_flex().w_full().items_center().gap(px(16.0)).child(
            div()
                .w(px(140.0))
                .flex_shrink_0()
                .text_sm()
                .text_color(s.muted)
                .child(label.to_owned()),
        )
    };

    let themes = h_flex().items_center().gap(px(6.0)).children(
        [
            (ThemePreference::System, theme::icon::PALETTE),
            (ThemePreference::Light, theme::icon::SUN),
            (ThemePreference::Dark, theme::icon::MOON),
        ]
        .into_iter()
        .map(|(pref, icon)| {
            let selected = current_theme == pref;
            let id = format!("app-theme-{}", pref.key());
            Button::new(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .small()
                .icon(icon)
                .label(
                    locale
                        .text(&format!("header.theme.{}", pref.key()))
                        .to_owned(),
                )
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.secondary())
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.set_theme(pref, Some(window), cx);
                }))
        }),
    );

    let languages = h_flex()
        .items_center()
        .gap(px(6.0))
        .children(Locale::ALL.map(|loc| {
            let selected = locale == loc;
            let id = format!("app-locale-{}", loc.code());
            Button::new(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .small()
                .label(loc.label())
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.secondary())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.set_locale(loc);
                    cx.notify();
                }))
        }));

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(row(locale.text("header.theme")).child(themes))
        .child(row(locale.text("header.language")).child(languages))
}

fn conversations(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> Div {
    if app.conversation_inputs.is_none() {
        let reg = &app.registry;
        let mut subs = Vec::new();
        let mut number = |value: u32, limit: Limit, step: u32, range: RangeInclusive<u32>| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
            subs.extend(bind_limit(&input, limit, step, range, window, cx));
            input
        };
        let queued = number(
            reg.max_queued_messages,
            |r| &mut r.max_queued_messages,
            1,
            1..=100,
        );
        let attachments = number(reg.max_attachments, |r| &mut r.max_attachments, 1, 1..=64);
        let idle = number(
            reg.idle_timeout_minutes,
            |r| &mut r.idle_timeout_minutes,
            5,
            1..=1440,
        );
        app.conversation_inputs = Some(ConversationInputs {
            queued,
            attachments,
            idle,
            _subs: subs,
        });
    }
    let Some(inputs) = &app.conversation_inputs else {
        return div();
    };
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let field = |key: &str, input: &Entity<InputState>, cx: &mut Context<SaioApp>| {
        widgets::field(
            locale.text(key).to_owned(),
            None,
            NumberInput::new(input).small(),
            cx,
        )
    };
    let numbers = h_flex()
        .w_full()
        .gap(px(16.0))
        .child(field("app_settings.max_queued", &inputs.queued, cx))
        .child(field(
            "app_settings.max_attachments",
            &inputs.attachments,
            cx,
        ))
        .child(field("app_settings.idle_minutes", &inputs.idle, cx));

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(numbers)
        .child(widgets::field(
            locale.text("app_settings.send_shortcut").to_owned(),
            None,
            h_flex()
                .flex_wrap()
                .gap(px(6.0))
                .children([true, false].into_iter().map(|send_with_enter| {
                    let shortcut = if cfg!(target_os = "macos") {
                        "Cmd+Enter"
                    } else {
                        "Ctrl+Enter"
                    };
                    Button::new(if send_with_enter {
                        "app-send-enter"
                    } else {
                        "app-send-modified-enter"
                    })
                    .debug_selector(move || {
                        if send_with_enter {
                            "app-send-enter".into()
                        } else {
                            "app-send-modified-enter".into()
                        }
                    })
                    .small()
                    .label(locale.format(
                        if send_with_enter {
                            "app_settings.send_enter"
                        } else {
                            "app_settings.send_modified_enter"
                        },
                        &[("shortcut", shortcut)],
                    ))
                    .when(app.registry.send_with_enter == send_with_enter, |b| {
                        b.primary()
                    })
                    .when(app.registry.send_with_enter != send_with_enter, |b| {
                        b.secondary()
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.registry.send_with_enter = send_with_enter;
                        app.registry.save();
                        cx.notify();
                    }))
                })),
            cx,
        ))
        .child(widgets::checkbox(
            "app-allow-unverified",
            locale.text("app_settings.allow_unverified").to_owned(),
            app.registry.allow_unverified_clients,
            cx.listener(|app, checked: &bool, _, cx| {
                let checked = *checked;
                app.set_conversation_limits(|r| r.allow_unverified_clients = checked);
                cx.notify();
            }),
        ))
        .child(
            div()
                .max_w(px(theme::TEXT_WIDTH))
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("app_settings.allow_unverified_hint").to_owned()),
        )
        .child(widgets::checkbox(
            "app-project-memory",
            locale.text("app_settings.project_memory").to_owned(),
            app.registry.project_memory,
            cx.listener(|app, checked: &bool, _, cx| {
                let checked = *checked;
                app.set_conversation_limits(|r| r.project_memory = checked);
                cx.notify();
            }),
        ))
        .child(
            div()
                .max_w(px(theme::TEXT_WIDTH))
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("app_settings.project_memory_hint").to_owned()),
        )
}

/// Saves a typed value inside `range` and steps with the arrows. Leaving the field shows the
/// saved value again, so an empty or out-of-range entry is never kept.
fn bind_limit(
    input: &Entity<InputState>,
    limit: Limit,
    step: u32,
    range: RangeInclusive<u32>,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> [Subscription; 2] {
    let typed = range.clone();
    [
        cx.subscribe_in(
            input,
            window,
            move |app, inp, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    if let Ok(v) = inp.read(cx).value().trim().parse::<u32>()
                        && typed.contains(&v)
                        && *limit(&mut app.registry) != v
                    {
                        app.set_conversation_limits(|r| *limit(r) = v);
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    let saved = limit(&mut app.registry).to_string();
                    inp.update(cx, |s, cx| s.set_value(saved, window, cx));
                }
                _ => {}
            },
        ),
        cx.subscribe_in(
            input,
            window,
            move |app, inp, ev: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *ev;
                let next =
                    widgets::step_u32(*limit(&mut app.registry), action, step, range.clone());
                app.set_conversation_limits(|r| *limit(r) = next);
                inp.update(cx, |s, cx| s.set_value(next.to_string(), window, cx));
                cx.notify();
            },
        ),
    ]
}
