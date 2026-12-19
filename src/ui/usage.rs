//! Subscription usage: the section of a provider's card and the chip in a conversation.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::*;

use crate::app::SaioApp;
use crate::i18n::Locale;
use crate::model::{Provider, ProviderKind, ProviderUsage, UsageWindow};
use crate::run::usage;
use crate::theme::px;
use crate::theme::{self, Tone};

const DAY: u32 = 1440;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `5 h limit`, `Weekly limit`, led by the model group when the client splits them.
fn label(locale: Locale, window: &UsageWindow) -> String {
    let period = match window.minutes {
        10_080 => locale.text("providers.usage.weekly").to_owned(),
        m if m % DAY == 0 => {
            locale.format("providers.usage.days", &[("n", &(m / DAY).to_string())])
        }
        m => locale.format("providers.usage.hours", &[("n", &(m / 60).to_string())]),
    };
    match &window.scope {
        Some(scope) => format!("{scope} · {period}"),
        None => period,
    }
}

/// `2 d 3 h`, `2 h 10 min` or `5 min`, rounded up to the minute.
fn span(seconds: i64) -> String {
    let minutes = (seconds + 59) / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

fn reset(locale: Locale, window: &UsageWindow, now: i64) -> Option<String> {
    let at = window.resets_at?;
    Some(if at > now {
        locale.format("providers.usage.resets_in", &[("time", &span(at - now))])
    } else {
        // The snapshot is older than the window it measured.
        locale.text("providers.usage.reset_passed").to_owned()
    })
}

fn used(locale: Locale, window: &UsageWindow) -> String {
    locale.format(
        "providers.usage.used",
        &[("percent", &window.used_percent.to_string())],
    )
}

fn checked(locale: Locale, usage: &ProviderUsage) -> String {
    let at = super::providers::minute(&usage.checked_at);
    locale.format("providers.usage.checked", &[("at", &at)])
}

/// The most used window that has not reset since it was measured.
fn top(usage: &ProviderUsage, now: i64) -> Option<&UsageWindow> {
    usage
        .windows
        .iter()
        .filter(|w| w.resets_at.is_none_or(|at| at > now))
        .max_by_key(|w| w.used_percent)
}

fn ask(app: &mut SaioApp, id: &str, cx: &mut Context<SaioApp>) {
    let roots = app.project_roots();
    app.providers_ui.query_usage(id, &roots);
    app.notify_wake();
    cx.notify();
}

/// The card section of a native client the operator enabled.
pub(super) fn section(
    app: &SaioApp,
    idx: usize,
    provider: &Provider,
    cx: &mut Context<SaioApp>,
) -> Div {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let note = |text: String| div().text_xs().text_color(s.muted).child(text);

    let refresh: AnyElement = if app.providers_ui.is_querying(&provider.id) {
        Spinner::new().small().into_any_element()
    } else {
        Button::new(("provider-usage", idx))
            .ghost()
            .xsmall()
            .icon(theme::icon::REFRESH)
            .label(locale.text("providers.usage.refresh").to_owned())
            .on_click({
                let id = provider.id.clone();
                cx.listener(move |app, _, _, cx| ask(app, &id, cx))
            })
            .into_any_element()
    };
    let mut column = v_flex().w_full().gap(px(8.0)).child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(theme::subheading(
                locale.text("providers.usage.title").to_owned(),
                cx,
            ))
            .child(refresh),
    );

    if let Some(usage) = &provider.usage {
        let now = now();
        for window in &usage.windows {
            let tone = match window.used_percent {
                90.. => Tone::Danger,
                75.. => Tone::Warning,
                _ => Tone::Info,
            };
            let fill = theme::tone_colors(tone, cx).fg;
            let detail = match reset(locale, window, now) {
                Some(reset) => format!("{} · {reset}", used(locale, window)),
                None => used(locale, window),
            };
            column = column.child(
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(s.secondary)
                                    .child(label(locale, window)),
                            )
                            .child(note(detail)),
                    )
                    .child(theme::token_bar(
                        &[(f32::from(window.used_percent) / 100.0, fill)],
                        8.0,
                        window.used_percent >= 100,
                        cx,
                    )),
            );
        }
        let mut footer = checked(locale, usage);
        if let Some(plan) = &usage.plan {
            footer = format!("{plan} · {footer}");
        }
        column = column.child(note(footer));
    } else {
        column = column.child(note(locale.text("providers.usage.never").to_owned()));
    }
    if let Some(code) = app.providers_ui.usage_error(&provider.id) {
        let answered = matches!(code, usage::FAILED | usage::UNAVAILABLE);
        column = column.child(if answered && provider.usage.is_some() {
            // The bars above still say something: a note, not an alarm.
            note(locale.text("providers.usage.stale").to_owned()).into_any_element()
        } else {
            theme::notice(
                Tone::Warning,
                locale.text(&format!("error.{code}")).to_owned(),
                cx,
            )
            .into_any_element()
        });
    }
    column
}

/// The most used window of a conversation's provider. The tooltip has the others, a click
/// asks again. `None` when the provider cannot be asked.
// ponytail: not narrowed to the thread's model group; do it if Antigravity users ask.
pub(super) fn chip(
    app: &SaioApp,
    providers: &[Provider],
    id: &str,
    cx: &mut Context<SaioApp>,
) -> Option<Button> {
    let provider = providers
        .iter()
        .find(|p| p.id == id && p.enabled && p.kind == ProviderKind::NativeClient)?;
    let locale = app.locale;
    let now = now();
    let mut text = locale.text("providers.usage.title").to_owned();
    let mut lines = Vec::new();
    if let Some(usage) = &provider.usage {
        if let Some(top) = top(usage, now) {
            text = format!("{}% · {}", top.used_percent, label(locale, top));
        }
        for window in &usage.windows {
            let mut line = format!("{}: {}", label(locale, window), used(locale, window));
            if let Some(reset) = reset(locale, window, now) {
                line = format!("{line}, {reset}");
            }
            lines.push(line);
        }
        lines.push(checked(locale, usage));
    } else {
        lines.push(locale.text("providers.usage.never").to_owned());
    }
    if let Some(code) = app.providers_ui.usage_error(id) {
        lines.push(locale.text(&format!("error.{code}")).to_owned());
    }
    let querying = app.providers_ui.is_querying(id);
    if querying {
        text = locale.text("providers.checking").to_owned();
    }
    Some(
        Button::new("thread-reply-usage")
            .debug_selector(|| "thread-reply-usage".into())
            .ghost()
            .xsmall()
            .label(text)
            .tooltip(lines.join("\n"))
            .disabled(querying)
            .on_click({
                let id = id.to_owned();
                cx.listener(move |app, _, _, cx| ask(app, &id, cx))
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn windows_read_as_time_left() {
        assert_eq!(span(1), "1 min");
        assert_eq!(span(7800), "2 h 10 min");
        assert_eq!(span(2 * 86_400 + 3 * 3600), "2 d 3 h");
        let window = |minutes, resets_at| UsageWindow {
            scope: None,
            minutes,
            used_percent: 63,
            resets_at,
        };
        let locale = Locale::English;
        assert_eq!(label(locale, &window(300, None)), "5 h limit");
        assert_eq!(label(locale, &window(10_080, None)), "Weekly limit");
        assert_eq!(
            reset(locale, &window(300, Some(60)), 0).as_deref(),
            Some("resets in 1 min")
        );
        assert_eq!(
            reset(locale, &window(300, Some(60)), 61).as_deref(),
            Some("reset since the last check")
        );
        assert_eq!(reset(locale, &window(300, None), 0), None);
    }

    #[test]
    fn a_window_that_reset_is_not_the_top_one() {
        let window = |used_percent, resets_at| UsageWindow {
            scope: None,
            minutes: 300,
            used_percent,
            resets_at,
        };
        let usage = ProviderUsage {
            windows: vec![
                window(100, Some(10)),
                window(40, Some(100)),
                window(5, None),
            ],
            plan: None,
            checked_at: String::new(),
        };
        assert_eq!(top(&usage, 50).map(|w| w.used_percent), Some(40));
        assert_eq!(top(&usage, 500).map(|w| w.used_percent), Some(5));
    }
}
