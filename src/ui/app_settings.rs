//! Global App Settings: Appearance (theme and language) and Providers. It does not depend on
//! the selected project.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::providers;
use crate::app::SaioApp;
use crate::i18n::Locale;
use crate::project::ThemePreference;
use crate::theme;

pub fn render(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let appearance = appearance(app, cx);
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
