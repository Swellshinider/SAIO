//! Settings → Providers: which providers are enabled and whether the native clients answer.
//! SAIO makes no provider calls. Test runs `<client> --version` and nothing else.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, RichText};

use super::{Ctx, error_text};
use crate::error::Result;
use crate::model::{Provider, ProviderKind, ProviderStatus};
use crate::providers::{self, CheckResult};
use crate::run::recovery_profile;
use crate::store::Store;
use crate::theme::{self, Tone};

#[derive(Default)]
pub struct State {
    /// Checks still running, by provider id.
    pending: Vec<(String, Receiver<CheckResult>)>,
}

impl State {
    /// Stores every finished check. A check whose thread died is dropped.
    fn poll(&mut self, store: &Store) -> Vec<Result<Provider>> {
        let mut done = Vec::new();
        self.pending
            .retain(|(_, receiver)| match receiver.try_recv() {
                Ok(result) => {
                    done.push(store.record_check(
                        &result.provider_id,
                        result.status,
                        result.version,
                    ));
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
        done
    }

    fn is_checking(&self, id: &str) -> bool {
        self.pending.iter().any(|(pending, _)| pending == id)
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
        ProviderKind::Api => "providers.kind.api",
        ProviderKind::NativeClient => "providers.kind.native_client",
    }
}

/// `2026-05-01T12:30:45Z` as `2026-05-01 12:30`.
fn minute(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

/// Stores finished checks. The shell calls it every frame, so a result is kept even when
/// the operator has left this screen.
pub fn tick(state: &mut State, ctx: &egui::Context, cx: &mut Ctx) {
    for result in state.poll(&cx.ws.store) {
        cx.handle(result);
    }
    if !state.pending.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

pub fn show(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx) {
    let (title, intro) = (
        cx.t("settings.providers").to_owned(),
        cx.t("providers.intro").to_owned(),
    );
    theme::page(
        ui,
        theme::PAGE_FORM,
        &title,
        Some(&intro),
        |_| {},
        |ui| {
            // Drawn in place: a toast here would repeat on every frame.
            match cx.ws.store.providers() {
                Ok(providers) => {
                    for provider in &providers {
                        row(state, ui, cx, provider);
                    }
                }
                Err(e) => theme::notice(ui, Tone::Danger, &error_text(cx.locale, &e)),
            }
        },
    );
}

fn row(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx, provider: &Provider) {
    let ws = cx.ws;
    theme::section(ui, "", None, |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::semibold(&provider.name, 17.0));
            ui.label(theme::muted(ui, cx.t(kind_key(provider.kind))));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut enabled = provider.enabled;
                let label = cx.t(if enabled {
                    "common.enabled"
                } else {
                    "common.disabled"
                });
                if theme::switch(ui, label, &mut enabled).changed() {
                    let saved = ws.store.set_provider_enabled(&provider.id, enabled);
                    // A client that is switched on is tested at once: a run needs it checked.
                    if saved.is_ok()
                        && enabled
                        && provider.kind == ProviderKind::NativeClient
                        && !state.is_checking(&provider.id)
                    {
                        state
                            .pending
                            .push((provider.id.clone(), providers::spawn_check(&provider.id)));
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                    cx.handle(saved);
                }
            });
        });
        ui.add_space(4.0);

        let muted = theme::palette(ui).muted;
        egui::Grid::new(("provider_facts", &provider.id))
            .num_columns(2)
            .spacing([24.0, 8.0])
            .show(ui, |ui| {
                ui.label(RichText::new(cx.t("providers.status_label")).color(muted));
                let status = provider.status;
                theme::badge(
                    ui,
                    status_tone(status),
                    cx.t(&format!("providers.status.{}", status.key())),
                );
                ui.end_row();
                if let Some(version) = &provider.version {
                    ui.label(RichText::new(cx.t("providers.version")).color(muted));
                    ui.label(RichText::new(version).monospace());
                    ui.end_row();
                }
                ui.label(RichText::new(cx.t("providers.checked_label")).color(muted));
                ui.label(match &provider.last_checked_at {
                    Some(at) => minute(at),
                    None => cx.t("providers.never_checked").to_owned(),
                });
                ui.end_row();
            });

        ui.add_space(8.0);
        if provider.kind == ProviderKind::NativeClient {
            if state.is_checking(&provider.id) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(cx.t("providers.checking"));
                });
            } else if ui
                .add(theme::secondary_button(cx.t("providers.test")))
                .clicked()
            {
                state
                    .pending
                    .push((provider.id.clone(), providers::spawn_check(&provider.id)));
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            recovery(ui, cx, provider);
        } else {
            ui.label(theme::muted(ui, cx.t("providers.api_note")));
        }

        theme::subheading(ui, cx.t("providers.models"));
        let models = providers::models_for(&provider.id);
        if models.is_empty() {
            ui.label(theme::muted(ui, cx.t("providers.models_none")));
        } else {
            ui.horizontal_wrapped(|ui| {
                for m in models {
                    theme::chip(ui, m.name);
                }
            });
        }
    });
}

fn recovery(ui: &mut egui::Ui, cx: &mut Ctx, provider: &Provider) {
    let id = &provider.id;
    let version = provider.version.as_deref().unwrap_or_default();
    let supported = recovery_profile::supported(id, version);
    if let Some(home) = recovery_profile::owned(id, cx.root) {
        ui.label(cx.t("providers.recovery.instructions"));
        if let Some(command) = recovery_profile::login_command(id, &home) {
            ui.add(egui::Label::new(RichText::new(command).monospace()).selectable(true));
            let mut enabled = recovery_profile::enabled(id, cx.root);
            ui.add_enabled_ui(supported || enabled, |ui| {
                if theme::switch(ui, cx.t("providers.recovery.enable"), &mut enabled).changed()
                    && !recovery_profile::set_enabled(id, cx.root, version, enabled)
                {
                    cx.toasts
                        .push(cx.t("providers.recovery.failed"), Tone::Danger);
                }
            });
            if recovery_profile::active(id, cx.root, version).is_some() {
                theme::badge(ui, Tone::Success, cx.t("providers.recovery.ready"));
            }
        } else {
            theme::notice(ui, Tone::Danger, cx.t("providers.recovery.failed"));
        }
    } else if ui
        .add(theme::secondary_button(cx.t("providers.recovery.prepare")))
        .clicked()
        && !recovery_profile::prepare(id, cx.root)
    {
        cx.toasts
            .push(cx.t("providers.recovery.failed"), Tone::Danger);
    }
    if !supported {
        ui.label(theme::muted(ui, cx.t("providers.recovery.unverified")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::project::{self, CreateRequest, tests::Scratch};
    use crate::ui::Toasts;
    use std::sync::mpsc;

    #[test]
    fn labels_exist_for_every_variant() {
        for locale in Locale::ALL {
            let keys = [ProviderKind::Api, ProviderKind::NativeClient]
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
    fn minute_slices_the_iso_string() {
        assert_eq!(minute("2026-05-01T12:30:45.123Z"), "2026-05-01 12:30");
        assert_eq!(minute("short"), "short");
    }

    fn workspace(label: &str) -> (Scratch, project::Workspace) {
        let dir = Scratch::new(label);
        let ws = project::create(
            &dir.0,
            CreateRequest {
                name: "Demo".into(),
                description: String::new(),
                copy: None,
                defaults: false,
            },
        )
        .unwrap();
        (dir, ws)
    }

    #[test]
    fn poll_records_finished_checks_and_keeps_waiting_ones() {
        let (_dir, ws) = workspace("providers-poll");
        let (done_tx, done_rx) = mpsc::channel();
        let (_wait_tx, wait_rx) = mpsc::channel();
        let (dead_tx, dead_rx) = mpsc::channel::<CheckResult>();
        drop(dead_tx);
        done_tx
            .send(CheckResult {
                provider_id: "codex".into(),
                status: ProviderStatus::Available,
                version: Some("codex 1.0".into()),
            })
            .unwrap();
        let mut state = State {
            pending: vec![
                ("codex".into(), done_rx),
                ("claude-code".into(), wait_rx),
                ("openai".into(), dead_rx),
            ],
        };

        let results = state.poll(&ws.store);
        assert_eq!(results.len(), 1);
        assert!(state.is_checking("claude-code"));
        assert!(!state.is_checking("codex") && !state.is_checking("openai"));
        let codex = ws.store.provider("codex").unwrap();
        assert_eq!(codex.status, ProviderStatus::Available);
        assert_eq!(codex.version.as_deref(), Some("codex 1.0"));
        assert!(codex.last_checked_at.is_some());
        assert_eq!(
            ws.store.provider("claude-code").unwrap().status,
            ProviderStatus::Configured
        );
    }

    #[test]
    fn renders_in_every_language() {
        let (_dir, ws) = workspace("providers-render");
        ws.store.set_provider_enabled("codex", true).unwrap();
        ws.store
            .record_check("codex", ProviderStatus::Available, Some("codex 1.0".into()))
            .unwrap();
        let mut state = State::default();
        let mut toasts = Toasts::default();
        for locale in Locale::ALL {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let mut cx = Ctx {
                        ws: &ws,
                        locale,
                        toasts: &mut toasts,
                        root: std::path::Path::new(""),
                        runner: None,
                    };
                    show(&mut state, ui, &mut cx);
                });
                output.textures_delta.clear();
            }
        }
        assert!(toasts.is_empty());
    }
}
