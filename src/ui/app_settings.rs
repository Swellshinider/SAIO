//! Global App Settings shows one section at a time (Appearance, Conversations, Providers,
//! Updates). It does not depend on the selected project.

use crate::theme::px;
use std::ops::RangeInclusive;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, NumberInput, NumberInputEvent};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{providers, widgets};
use crate::app::SaioApp;
use crate::i18n::Locale;
use crate::project::{Registry, ThemePreference, ZOOM_LEVELS};
use crate::theme::{self, Tone};
use crate::update::{self, UpdateState};

/// Space for the controls and page padding when Settings uses its compact navigation.
pub(crate) const MIN_CONTENT_WIDTH: f32 = 340.0;
const SECTION_NAV_WIDTH: f32 = 208.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    Conversations,
    Providers,
    Updates,
}

impl Section {
    const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Conversations,
        Self::Providers,
        Self::Updates,
    ];

    /// Debug selector of the sub sidebar item.
    fn id(self) -> &'static str {
        match self {
            Self::Appearance => "app-settings-appearance",
            Self::Conversations => "app-settings-conversations",
            Self::Providers => "app-settings-providers",
            Self::Updates => "app-settings-updates",
        }
    }

    pub(crate) fn title_key(self) -> &'static str {
        match self {
            Self::Appearance => "app_settings.appearance",
            Self::Conversations => "app_settings.conversations",
            Self::Providers => "settings.providers",
            Self::Updates => "app_settings.updates",
        }
    }

    fn hint_key(self) -> &'static str {
        match self {
            Self::Appearance => "app_settings.appearance_hint",
            Self::Conversations => "app_settings.conversations_hint",
            Self::Providers => "providers.intro",
            Self::Updates => "app_settings.updates_hint",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Appearance => Icon::new(theme::icon::PALETTE),
            Self::Conversations => Icon::new(gpui_kit::assets::IconName::MessageSquare),
            Self::Providers => Icon::new(theme::icon::PROVIDER),
            Self::Updates => Icon::new(theme::icon::REFRESH),
        }
    }
}

/// The number fields of the Conversations section, made on first render.
pub struct ConversationInputs {
    queued: Entity<InputState>,
    attachments: Entity<InputState>,
    idle: Entity<InputState>,
    max_subagents: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// One conversation limit in the `Registry`.
type Limit = fn(&mut Registry) -> &mut u32;

pub fn render(
    app: &mut SaioApp,
    available_width: f32,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let section = app.app_settings_section;
    let body = match section {
        Section::Appearance => appearance(app, cx).into_any_element(),
        Section::Conversations => conversations(app, window, cx).into_any_element(),
        Section::Providers => providers::render(app, window, cx),
        Section::Updates => updates(app, cx).into_any_element(),
    };
    let compact = available_width < MIN_CONTENT_WIDTH + SECTION_NAV_WIDTH;
    let page = div()
        // The id keeps one scroll position per section.
        .id(section.id().to_owned() + "-page")
        .flex_1()
        .min_size_0()
        .size_full()
        .child(theme::page(
            locale.text(section.title_key()).to_owned(),
            Some(locale.text(section.hint_key()).to_owned().into()),
            None,
            body,
            cx,
        ));

    div()
        .flex()
        .when(compact, |layout| layout.flex_col())
        .size_full()
        .child(section_nav(app, compact, cx))
        .child(page)
        .into_any_element()
}

fn section_nav(app: &SaioApp, compact: bool, cx: &mut Context<SaioApp>) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;

    div()
        .flex()
        .flex_shrink_0()
        .tab_group()
        .gap(px(2.0))
        .border_color(s.border)
        .when(compact, |nav| {
            nav.w_full().flex_wrap().p(px(8.0)).border_b_1()
        })
        .when(!compact, |nav| {
            nav.flex_col()
                .w(px(SECTION_NAV_WIDTH))
                .h_full()
                .px(px(12.0))
                .py(px(24.0))
                .border_r_1()
                .child(
                    div()
                        .px(px(10.0))
                        .pb(px(14.0))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("nav.settings").to_owned()),
                )
        })
        .children(Section::ALL.map(|section| {
            let selected = app.app_settings_section == section;
            Button::new(section.id())
                .debug_selector(move || section.id().into())
                .small()
                .ghost()
                .selected(selected)
                .toggled(selected)
                .label(locale.text(section.title_key()).to_owned())
                .when(!compact, |button| {
                    // The button centers its content, so a spacer pushes it to the left.
                    button.w_full().icon(section.icon()).child(div().flex_1())
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.app_settings_section = section;
                    app.refresh_usage_on_entry();
                    cx.notify();
                }))
        }))
}

/// One setting: its name and hint on the left, its control on the right. A narrow window
/// moves the control below.
fn row(
    title: impl Into<SharedString>,
    hint: Option<&str>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let s = theme::surfaces(cx);
    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .py(px(16.0))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(200.0))
                .gap(px(4.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.text)
                        .child(title.into()),
                )
                .when_some(hint, |col, hint| {
                    col.child(
                        div()
                            .max_w(px(theme::TEXT_WIDTH))
                            .text_xs()
                            .text_color(s.muted)
                            .child(hint.to_owned()),
                    )
                }),
        )
        .child(control)
}

/// A card of settings rows split by hairlines.
fn rows(items: impl IntoIterator<Item = Div>, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    theme::card(cx).w_full().py(px(0.0)).children(
        items
            .into_iter()
            .enumerate()
            .map(|(i, item)| item.when(i > 0, |item| item.border_t_1().border_color(s.border))),
    )
}

fn updates(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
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

    let version = row(
        current,
        None,
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(theme::badge(status_tone, status_label, cx))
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
        cx,
    );
    let check_startup = row(
        locale.text("update.check_on_startup").to_owned(),
        None,
        widgets::toggle_switch(
            "app-updates-check-startup",
            "",
            app.registry.check_updates_on_startup,
            false,
            cx.listener(|app, checked: &bool, _, cx| {
                app.set_check_updates_on_startup(*checked);
                cx.notify();
            }),
        ),
        cx,
    );
    let show_notes = row(
        locale.text("update.show_notes_after_update").to_owned(),
        None,
        widgets::toggle_switch(
            "app-updates-show-notes",
            "",
            app.registry.show_release_notes_after_update,
            false,
            cx.listener(|app, checked: &bool, _, cx| {
                app.set_show_release_notes_after_update(*checked);
                cx.notify();
            }),
        ),
        cx,
    );

    rows([version, check_startup, show_notes], cx)
}

fn appearance(app: &SaioApp, cx: &mut Context<SaioApp>) -> Div {
    let locale = app.locale;
    let current_theme = app.registry.theme;

    let themes = h_flex().flex_wrap().items_center().gap(px(6.0)).children(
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
        .flex_wrap()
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

    let entity = cx.entity().clone();
    let current_zoom = app.registry.zoom;
    let zoom = Button::new("app-zoom")
        .debug_selector(|| "app-zoom".into())
        .secondary()
        .small()
        .label(format!("{current_zoom}%"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for level in ZOOM_LEVELS {
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{level}%"))
                        .checked(level == current_zoom)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |app, cx| app.set_zoom(level, cx));
                        }),
                );
            }
            menu
        });

    let theme_row = row(locale.text("header.theme").to_owned(), None, themes, cx);
    let language_row = row(
        locale.text("header.language").to_owned(),
        None,
        languages,
        cx,
    );
    let remember_window_row = div().w_full().py(px(16.0)).child(widgets::checkbox(
        "app-remember-window",
        locale.text("app_settings.remember_window").to_owned(),
        app.registry.remember_window,
        cx.listener(|app, checked: &bool, _, cx| {
            app.set_remember_window(*checked);
            cx.notify();
        }),
    ));
    let zoom_row = row(
        locale.text("app_settings.zoom").to_owned(),
        Some(locale.text("app_settings.zoom_hint")),
        zoom,
        cx,
    );
    rows([theme_row, language_row, remember_window_row, zoom_row], cx)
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
        let max_subagents = number(
            reg.max_concurrent_subagents,
            |r| &mut r.max_concurrent_subagents,
            1,
            1..=16,
        );
        app.conversation_inputs = Some(ConversationInputs {
            queued,
            attachments,
            idle,
            max_subagents,
            _subs: subs,
        });
    }
    let Some(inputs) = &app.conversation_inputs else {
        return div();
    };
    let locale = app.locale;
    let number = |key: &str, input: &Entity<InputState>, cx: &mut Context<SaioApp>| {
        row(
            locale.text(key).to_owned(),
            None,
            div().w(px(140.0)).child(NumberInput::new(input).small()),
            cx,
        )
    };
    let queued = number("app_settings.max_queued", &inputs.queued, cx);
    let attachments = number("app_settings.max_attachments", &inputs.attachments, cx);
    let idle = number("app_settings.idle_minutes", &inputs.idle, cx);

    let shortcut = row(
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
    );
    let memory = row(
        locale.text("app_settings.project_memory").to_owned(),
        Some(locale.text("app_settings.project_memory_hint")),
        widgets::toggle_switch(
            "app-project-memory",
            "",
            app.registry.project_memory,
            false,
            cx.listener(|app, checked: &bool, _, cx| {
                let checked = *checked;
                app.set_conversation_limits(|r| r.project_memory = checked);
                cx.notify();
            }),
        ),
        cx,
    );
    let subagents = row(
        locale.text("app_settings.subagents_enabled").to_owned(),
        Some(locale.text("app_settings.subagents_enabled_hint")),
        widgets::toggle_switch(
            "app-subagents-enabled",
            "",
            app.registry.subagents_enabled,
            false,
            cx.listener(|app, checked: &bool, _, cx| {
                let checked = *checked;
                app.set_conversation_limits(|r| r.subagents_enabled = checked);
                cx.notify();
            }),
        ),
        cx,
    );
    let max_subagents = row(
        locale
            .text("app_settings.max_concurrent_subagents")
            .to_owned(),
        Some(locale.text("app_settings.max_concurrent_subagents_hint")),
        div().w(px(140.0)).child(
            NumberInput::new(&inputs.max_subagents)
                .small()
                .disabled(!app.registry.subagents_enabled),
        ),
        cx,
    );

    rows(
        [
            shortcut,
            queued,
            attachments,
            idle,
            memory,
            subagents,
            max_subagents,
        ],
        cx,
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
