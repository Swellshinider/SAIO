//! App Settings → Providers: which providers are enabled and whether the native clients answer.
//! SAIO makes no calls to hosted providers. Test runs `<client> --version` (and lists a local
//! server's models over loopback), and Refresh asks the client for its subscription limits
//! (`run::usage`).

use crate::theme::px;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{error_text, widgets};
use crate::app::SaioApp;
use crate::error::{Error, Result};
use crate::model::{Provider, ProviderKind, ProviderStatus};
use crate::providers::{self, CheckResult};
use crate::run::{recovery_profile, usage};
use crate::store::Store;
use crate::theme::{self, Tone};

/// The least time between two automatic usage queries of a provider.
const USAGE_PAUSE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderTab {
    #[default]
    Subscription,
    Local,
    ApiKey,
}

#[derive(Default)]
pub struct State {
    pub(crate) tab: ProviderTab,
    /// Checks still running, by provider id.
    pending: Vec<(String, Receiver<CheckResult>)>,
    /// Usage queries still running, by provider id.
    usage_pending: Vec<(String, Receiver<usage::Query>)>,
    usage_asked: HashMap<String, Instant>,
    /// Why the last query of a provider failed.
    usage_errors: HashMap<String, &'static str>,
    /// The endpoint field of each local server, by provider id.
    endpoints: HashMap<String, Entity<InputState>>,
}

impl State {
    /// Stores every finished check. A check whose thread died is dropped.
    pub(crate) fn poll(&mut self, store: &Store) -> Vec<Result<Provider>> {
        let mut done = Vec::new();
        self.pending
            .retain(|(_, receiver)| match receiver.try_recv() {
                Ok(result) => {
                    // A local server's address may have changed while it was checked.
                    let current = store.provider(&result.provider_id).map(|p| p.endpoint);
                    if current.is_ok_and(|endpoint| endpoint == result.endpoint) {
                        done.push(store.record_check(
                            &result.provider_id,
                            result.status,
                            result.version,
                            result.models,
                        ));
                    }
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
        self.usage_pending
            .retain(|(id, receiver)| match receiver.try_recv() {
                Ok(Ok((windows, plan))) => {
                    self.usage_errors.remove(id);
                    done.push(store.record_usage(id, windows, plan));
                    false
                }
                Ok(Err(code)) => {
                    self.usage_errors.insert(id.clone(), code);
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
        done
    }

    /// Asks a provider for its subscription limits, unless it is being asked.
    /// `projects` are the open ones, whose folders cannot supply the client.
    pub(crate) fn query_usage(&mut self, id: &str, projects: &[PathBuf]) {
        if !self.is_querying(id) {
            self.usage_asked.insert(id.to_owned(), Instant::now());
            self.usage_pending
                .push((id.to_owned(), usage::spawn_query(id, projects)));
        }
    }

    /// Asks again for the enabled providers that answered before, not too often.
    pub(crate) fn refresh_usage(&mut self, list: &[Provider], projects: &[PathBuf]) {
        for provider in list.iter().filter(|p| p.enabled && p.usage.is_some()) {
            if self
                .usage_asked
                .get(&provider.id)
                .is_none_or(|at| at.elapsed() >= USAGE_PAUSE)
            {
                self.query_usage(&provider.id, projects);
            }
        }
    }

    /// Asks every enabled native client now, whatever it answered or was asked before.
    /// `usage` is `None` until the first answer, so a client never asked is included.
    pub(crate) fn refresh_usage_now(&mut self, list: &[Provider], projects: &[PathBuf]) {
        for provider in list
            .iter()
            .filter(|p| p.enabled && p.kind == ProviderKind::NativeClient)
        {
            self.query_usage(&provider.id, projects);
        }
    }

    pub(super) fn is_querying(&self, id: &str) -> bool {
        self.usage_pending.iter().any(|(pending, _)| pending == id)
    }

    pub(super) fn usage_error(&self, id: &str) -> Option<&'static str> {
        self.usage_errors.get(id).copied()
    }

    fn is_checking(&self, id: &str) -> bool {
        self.pending.iter().any(|(pending, _)| pending == id)
    }

    /// Starts a provider's check, unless one is running.
    fn check(&mut self, provider: &Provider) {
        if !self.is_checking(&provider.id) {
            let receiver = providers::spawn_check(&provider.id, provider.endpoint.as_deref());
            self.pending.push((provider.id.clone(), receiver));
        }
    }

    /// Starts a provider's check now, dropping one that was running for an older address.
    fn recheck(&mut self, provider: &Provider) {
        self.pending.retain(|(id, _)| id != &provider.id);
        self.check(provider);
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.usage_pending.is_empty()
    }
}

fn status_tone(status: ProviderStatus) -> Tone {
    match status {
        ProviderStatus::Configured => Tone::Neutral,
        ProviderStatus::Available => Tone::Success,
        ProviderStatus::Unavailable => Tone::Danger,
    }
}

fn kind_key(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::NativeClient => "providers.kind.native_client",
        ProviderKind::LocalServer => "providers.kind.local_server",
        ProviderKind::Api => "providers.kind.api_key",
    }
}

/// `2026-05-01T12:30:45Z` as `2026-05-01 12:30`.
pub(super) fn minute(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

/// The provider tabs (Subscription, Local and API Key), shown in a section of App Settings.
pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let active_tab = app.providers_ui.tab;

    let tabs = h_flex().items_center().gap(px(4.0)).children(
        [
            (
                ProviderTab::Subscription,
                "providers-tab-subscription",
                "providers.tab.subscription",
                theme::icon::PROVIDER,
            ),
            (
                ProviderTab::Local,
                "providers-tab-local",
                "providers.tab.local",
                theme::icon::ROBOT,
            ),
            (
                ProviderTab::ApiKey,
                "providers-tab-api-key",
                "providers.tab.api_key",
                theme::icon::KEY,
            ),
        ]
        .into_iter()
        .map(|(tab, id, key, icon)| {
            let selected = active_tab == tab;
            h_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .gap(px(6.0))
                .items_center()
                .cursor_pointer()
                .bg(if selected {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.providers_ui.tab = tab;
                    // An unsaved address is dropped; the field shows the stored one again.
                    app.providers_ui.endpoints.clear();
                    app.refresh_usage_on_entry();
                    cx.notify();
                }))
                .child(
                    Icon::new(icon)
                        .xsmall()
                        .text_color(if selected { s.text } else { s.muted }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { s.text } else { s.secondary })
                        .child(locale.text(key).to_owned()),
                )
        }),
    );

    let tab_body: AnyElement = match active_tab {
        ProviderTab::Subscription | ProviderTab::Local => match app.providers() {
            Ok(list) => {
                let kind = if active_tab == ProviderTab::Local {
                    ProviderKind::LocalServer
                } else {
                    ProviderKind::NativeClient
                };
                let mut stack = v_flex().w_full().gap(px(theme::SECTION_GAP));
                if kind == ProviderKind::LocalServer {
                    stack = stack.child(theme::notice(
                        Tone::Info,
                        locale.text("providers.local.intro").to_owned(),
                        cx,
                    ));
                }
                for (idx, provider) in list.iter().enumerate().filter(|(_, p)| p.kind == kind) {
                    let checking = app.providers_ui.is_checking(&provider.id);
                    let usage_section = (provider.enabled
                        && provider.kind == ProviderKind::NativeClient)
                        .then(|| super::usage::section(app, idx, provider, cx));
                    let endpoint = (kind == ProviderKind::LocalServer)
                        .then(|| render_endpoint(app, idx, provider, window, cx));
                    stack = stack.child(
                        render_card(idx, provider, checking, locale, cx)
                            .children(endpoint)
                            .children(usage_section),
                    );
                }
                stack.into_any_element()
            }
            Err(e) => theme::notice(Tone::Danger, error_text(locale, &e), cx).into_any_element(),
        },
        ProviderTab::ApiKey => render_api_key_tab(locale, cx).into_any_element(),
    };

    v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(
            div()
                .w_full()
                .pb(px(10.0))
                .border_b_1()
                .border_color(s.border)
                .child(tabs),
        )
        .child(tab_body)
        .into_any_element()
}

fn render_api_key_tab(locale: crate::i18n::Locale, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    let mut stack = v_flex()
        .w_full()
        .gap(px(theme::SECTION_GAP))
        .child(theme::notice(
            Tone::Info,
            locale.text("providers.api.intro").to_owned(),
            cx,
        ));
    for entry in providers::api_catalog() {
        stack = stack.child(
            theme::card(cx)
                .w_full()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .text_size(px(16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(s.text)
                                        .child(entry.name),
                                )
                                .child(theme::chip(
                                    locale.text(kind_key(ProviderKind::Api)).to_owned(),
                                    cx,
                                )),
                        )
                        .child(theme::badge(
                            Tone::Neutral,
                            locale.text("providers.api.coming_soon").to_owned(),
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(s.muted)
                                .child(locale.text("providers.api.env_label").to_owned()),
                        )
                        .child(theme::mono_chip(entry.env_var, cx)),
                ),
        );
    }
    stack
}

fn render_card(
    idx: usize,
    provider: &Provider,
    checking: bool,
    locale: crate::i18n::Locale,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let id = provider.id.clone();
    let kind = provider.kind;
    let enabled = provider.enabled;
    let status = provider.status;
    let id_toggle = id.clone();
    let toggled = provider.clone();

    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(provider.name.clone()),
                )
                .child(theme::chip(locale.text(kind_key(kind)).to_owned(), cx)),
        )
        .child(widgets::toggle_switch(
            ("provider-enable", idx),
            locale
                .text(if enabled {
                    "common.enabled"
                } else {
                    "common.disabled"
                })
                .to_owned(),
            enabled,
            false,
            cx.listener(move |app, next: &bool, _, cx| {
                let saved = match &app.app_store {
                    Some(store) => store.set_provider_enabled(&id_toggle, *next),
                    None => Err(Error::Validation("invalid_state")),
                };
                if saved.is_ok() && *next && kind != ProviderKind::Api {
                    app.providers_ui.check(&toggled);
                }
                if let Err(err) = saved {
                    app.toasts.push(error_text(app.locale, &err), Tone::Danger);
                }
                app.providers_changed();
                app.notify_wake();
                cx.notify();
            }),
        ));

    // Facts grid.
    let mut facts = v_flex().w_full().gap(px(8.0)).child(
        h_flex()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .w(px(140.0))
                    .text_sm()
                    .text_color(s.muted)
                    .child(locale.text("providers.status_label").to_owned()),
            )
            .child(theme::badge(
                status_tone(status),
                locale
                    .text(&format!("providers.status.{}", status.key()))
                    .to_owned(),
                cx,
            )),
    );
    if let Some(version) = &provider.version {
        facts = facts.child(
            h_flex()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .w(px(140.0))
                        .text_sm()
                        .text_color(s.muted)
                        .child(locale.text("providers.version").to_owned()),
                )
                .child(theme::mono_chip(version.clone(), cx)),
        );
    }
    facts = facts.child(
        h_flex()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .w(px(140.0))
                    .text_sm()
                    .text_color(s.muted)
                    .child(locale.text("providers.checked_label").to_owned()),
            )
            .child(div().text_sm().text_color(s.secondary).child(
                match &provider.last_checked_at {
                    Some(at) => minute(at),
                    None => locale.text("providers.never_checked").to_owned(),
                },
            )),
    );

    let tested = provider.clone();

    let controls: Div = {
        let test_row: AnyElement = if checking {
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(Spinner::new().small())
                .child(
                    div()
                        .text_sm()
                        .text_color(s.secondary)
                        .child(locale.text("providers.checking").to_owned()),
                )
                .into_any_element()
        } else {
            Button::new(("provider-test", idx))
                .secondary()
                .small()
                .icon(theme::icon::REFRESH)
                .label(locale.text("providers.test").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.providers_ui.check(&tested);
                    app.notify_wake();
                    cx.notify();
                }))
                .into_any_element()
        };

        // A local server keeps no client session to recover.
        let recovery_block = (kind == ProviderKind::NativeClient)
            .then(|| render_recovery(idx, provider, locale, cx));
        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(test_row)
            .children(recovery_block)
    };

    let models: Vec<String> = if kind == ProviderKind::LocalServer {
        provider.models.clone()
    } else {
        providers::models_for(&provider.id)
            .iter()
            .map(|m| m.name.to_owned())
            .collect()
    };
    let none_key = if kind == ProviderKind::LocalServer {
        "providers.local.models_none"
    } else {
        "providers.models_none"
    };
    let models_block = v_flex()
        .w_full()
        .pt(px(4.0))
        .gap(px(8.0))
        .child(theme::subheading(
            locale.text("providers.models").to_owned(),
            cx,
        ))
        .child(if models.is_empty() {
            div()
                .text_sm()
                .text_color(s.muted)
                .child(locale.text(none_key).to_owned())
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(6.0))
                .children(models.into_iter().map(|m| theme::mono_chip(m, cx)))
                .into_any_element()
        });

    theme::card(cx)
        .w_full()
        .gap(px(14.0))
        .child(header)
        .child(facts)
        .child(controls)
        .child(models_block)
}

/// A local server's address: the field and its Save button. Saving a new address checks the
/// server again when the provider is on.
fn render_endpoint(
    app: &mut SaioApp,
    idx: usize,
    provider: &Provider,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let input = app
        .providers_ui
        .endpoints
        .entry(provider.id.clone())
        .or_insert_with(|| {
            let value = provider.endpoint.clone().unwrap_or_default();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("http://127.0.0.1:8080")
                    .default_value(value)
            })
        })
        .clone();
    let id = provider.id.clone();
    let field = input.clone();
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_sm()
                .text_color(s.muted)
                .child(locale.text("providers.local.endpoint").to_owned()),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(Input::new(&input).small()))
                .child(
                    Button::new(("provider-endpoint-save", idx))
                        .secondary()
                        .small()
                        .label(locale.text("common.save").to_owned())
                        .on_click(cx.listener(move |app, _, window, cx| {
                            let raw = field.read(cx).value().to_string();
                            let saved = match &app.app_store {
                                Some(store) => store.set_provider_endpoint(&id, &raw),
                                None => Err(Error::Validation("invalid_state")),
                            };
                            match saved {
                                Ok(provider) => {
                                    // The field shows the address as it was stored.
                                    let stored = provider.endpoint.clone().unwrap_or_default();
                                    field.update(cx, |state, cx| {
                                        state.set_value(stored, window, cx)
                                    });
                                    if provider.enabled {
                                        app.providers_ui.recheck(&provider);
                                    }
                                }
                                Err(err) => {
                                    app.toasts.push(error_text(app.locale, &err), Tone::Danger)
                                }
                            }
                            app.providers_changed();
                            app.notify_wake();
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("providers.local.endpoint_hint").to_owned()),
        )
}

fn render_recovery(
    idx: usize,
    provider: &Provider,
    locale: crate::i18n::Locale,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let id = provider.id.clone();
    let version = provider.version.clone().unwrap_or_default();
    let supported = recovery_profile::supported(&id, &version);

    let mut box_col = v_flex()
        .w_full()
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(s.elevated)
        .border_1()
        .border_color(s.border)
        .gap(px(8.0));

    if let Some(home) = recovery_profile::owned(&id) {
        box_col = box_col.child(
            div()
                .text_xs()
                .text_color(s.secondary)
                .child(locale.text("providers.recovery.instructions").to_owned()),
        );
        if let Some(command) = recovery_profile::login_command(&id, &home) {
            let cmd_copy = command.clone();
            let enabled = recovery_profile::enabled(&id);
            // Whether a project's folder overlaps the home is checked when a run uses it.
            let recovery_ready = supported && enabled;
            let id_sw = id.clone();
            let ver_sw = version.clone();

            box_col = box_col
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(s.text)
                                .truncate()
                                .child(command),
                        )
                        .child(
                            Button::new(("provider-copy-login", idx))
                                .ghost()
                                .xsmall()
                                .icon(theme::icon::COPY)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        cmd_copy.clone(),
                                    ));
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(widgets::toggle_switch(
                            ("provider-recovery-enable", idx),
                            locale.text("providers.recovery.enable").to_owned(),
                            enabled,
                            !(supported || enabled),
                            cx.listener(move |app, next: &bool, _, cx| {
                                if !recovery_profile::set_enabled(&id_sw, &ver_sw, *next) {
                                    app.toasts.push(
                                        app.locale.text("providers.recovery.failed"),
                                        Tone::Danger,
                                    );
                                }
                                cx.notify();
                            }),
                        ))
                        .when(recovery_ready, |row| {
                            row.child(theme::badge(
                                Tone::Success,
                                locale.text("providers.recovery.ready").to_owned(),
                                cx,
                            ))
                        }),
                );
        } else {
            box_col = box_col.child(theme::notice(
                Tone::Danger,
                locale.text("providers.recovery.failed").to_owned(),
                cx,
            ));
        }
    } else {
        let id_prep = id.clone();
        box_col = box_col.child(
            Button::new(("provider-recovery-prepare", idx))
                .secondary()
                .small()
                .label(locale.text("providers.recovery.prepare").to_owned())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !recovery_profile::prepare(&id_prep) {
                        app.toasts
                            .push(app.locale.text("providers.recovery.failed"), Tone::Danger);
                    }
                    cx.notify();
                })),
        );
    }

    if !supported {
        box_col = box_col.child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child(locale.text("providers.recovery.unverified").to_owned()),
        );
    }
    box_col
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::tests::Scratch;
    use core::prelude::v1::test;
    use std::sync::mpsc;

    #[test]
    fn labels_exist_for_every_variant() {
        for locale in Locale::ALL {
            let keys = [ProviderKind::NativeClient, ProviderKind::LocalServer]
                .map(|k| kind_key(k).to_owned())
                .into_iter()
                .chain(
                    [
                        ProviderStatus::Configured,
                        ProviderStatus::Available,
                        ProviderStatus::Unavailable,
                    ]
                    .map(|s| format!("providers.status.{}", s.key())),
                );
            for key in keys {
                assert_ne!(locale.text(&key), key);
            }
        }
    }

    #[test]
    fn entering_the_tab_asks_every_enabled_native_client_once() {
        let mut list = providers::catalog();
        list[0].enabled = true;
        list[1].enabled = true;
        let mut state = State::default();
        state.usage_asked.insert(list[0].id.clone(), Instant::now());
        state.refresh_usage_now(&list, &[]);
        state.refresh_usage_now(&list, &[]);
        let native = |p: &&Provider| p.enabled && p.kind == ProviderKind::NativeClient;
        assert_eq!(
            state.usage_pending.len(),
            list.iter().filter(native).count()
        );
        assert!(list.iter().filter(native).all(|p| state.is_querying(&p.id)));
        assert!(
            list.iter()
                .filter(|p| !p.enabled)
                .all(|p| !state.is_querying(&p.id))
        );
    }

    #[test]
    fn a_usage_answer_is_recorded_and_a_failure_keeps_the_last_one() {
        let dir = Scratch::new("providers-usage");
        let store = Store::open_app(&dir.app_db()).unwrap();
        store.set_provider_enabled("codex", true).unwrap();
        let window = crate::model::UsageWindow {
            scope: None,
            minutes: 300,
            used_percent: 63,
            resets_at: Some(1),
        };
        let mut state = State::default();
        for answer in [
            Ok((vec![window.clone()], Some("plus".into()))),
            Err(usage::FAILED),
        ] {
            let (tx, rx) = mpsc::channel();
            tx.send(answer).unwrap();
            state.usage_pending.push(("codex".into(), rx));
            state.poll(&store);
        }
        let codex = store.provider("codex").unwrap();
        assert!(codex.enabled);
        assert_eq!(codex.usage.unwrap().windows, [window]);
        assert_eq!(state.usage_error("codex"), Some(usage::FAILED));
        assert!(!state.has_pending());
    }

    #[test]
    fn a_provider_stored_without_usage_still_reads() {
        let old = r#"{"id":"codex","name":"Codex","kind":"native_client","enabled":true,
            "status":"available","last_checked_at":null,"version":null}"#;
        assert_eq!(serde_json::from_str::<Provider>(old).unwrap().usage, None);
    }

    #[test]
    fn minute_slices_the_iso_string() {
        assert_eq!(minute("2026-05-01T12:30:45.123Z"), "2026-05-01 12:30");
        assert_eq!(minute("short"), "short");
    }

    #[test]
    fn a_check_of_an_address_that_changed_meanwhile_is_dropped() {
        let dir = Scratch::new("providers-poll-stale");
        let store = Store::open_app(&dir.app_db()).unwrap();
        store
            .set_provider_endpoint("lm-studio", "http://127.0.0.1:5555")
            .unwrap();
        let (old_tx, old_rx) = mpsc::channel();
        old_tx
            .send(CheckResult {
                provider_id: "lm-studio".into(),
                status: ProviderStatus::Available,
                version: Some("2".into()),
                models: vec!["qwen3".into()],
                endpoint: Some("http://127.0.0.1:1234".into()),
            })
            .unwrap();
        let mut state = State {
            pending: vec![("lm-studio".into(), old_rx)],
            ..State::default()
        };
        assert!(state.poll(&store).is_empty());
        assert!(!state.is_checking("lm-studio"));
        let lm = store.provider("lm-studio").unwrap();
        assert_eq!(lm.status, ProviderStatus::Configured);
        assert!(lm.models.is_empty());
    }

    #[test]
    fn poll_records_finished_checks_and_keeps_waiting_ones() {
        let dir = Scratch::new("providers-poll");
        let store = Store::open_app(&dir.app_db()).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let (_wait_tx, wait_rx) = mpsc::channel();
        let (dead_tx, dead_rx) = mpsc::channel::<CheckResult>();
        drop(dead_tx);
        done_tx
            .send(CheckResult {
                provider_id: "codex".into(),
                status: ProviderStatus::Available,
                version: Some("codex 1.0".into()),
                models: Vec::new(),
                endpoint: None,
            })
            .unwrap();
        let mut state = State {
            pending: vec![
                ("codex".into(), done_rx),
                ("claude-code".into(), wait_rx),
                ("antigravity".into(), dead_rx),
            ],
            ..State::default()
        };

        let results = state.poll(&store);
        assert_eq!(results.len(), 1);
        assert!(state.is_checking("claude-code"));
        assert!(!state.is_checking("codex") && !state.is_checking("antigravity"));
        let codex = store.provider("codex").unwrap();
        assert_eq!(codex.status, ProviderStatus::Available);
        assert_eq!(codex.version.as_deref(), Some("codex 1.0"));
        assert!(codex.last_checked_at.is_some());
        assert_eq!(
            store.provider("claude-code").unwrap().status,
            ProviderStatus::Configured
        );
    }
}
