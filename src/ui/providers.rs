//! Settings → Providers: which providers are enabled and whether the native clients answer.
//! SAIO makes no provider calls. Test runs `<client> --version` and nothing else.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, RichText};

use super::Ctx;
use crate::error::Result;
use crate::model::{Provider, ProviderKind, ProviderStatus};
use crate::providers::{self, CheckResult};
use crate::store::Store;
use crate::theme::{self, Tone};

const COLUMN: f32 = 640.0;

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
    let ws = cx.ws;
    let Some(providers) = cx.handle(ws.store.providers()) else {
        return;
    };
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            ui.set_max_width(COLUMN);
            theme::heading(ui, cx.t("settings.providers"));
            ui.label(theme::muted(ui, cx.t("providers.intro")));
            ui.add_space(8.0);
            for provider in &providers {
                row(state, ui, cx, provider);
                ui.add_space(8.0);
            }
        });
}

fn row(state: &mut State, ui: &mut egui::Ui, cx: &mut Ctx, provider: &Provider) {
    let ws = cx.ws;
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(&provider.name).strong());
            ui.label(theme::muted(ui, cx.t(kind_key(provider.kind))));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut enabled = provider.enabled;
                let label = cx.t(if enabled {
                    "common.enabled"
                } else {
                    "common.disabled"
                });
                if ui.checkbox(&mut enabled, label).changed() {
                    cx.handle(ws.store.set_provider_enabled(&provider.id, enabled));
                }
            });
        });
        ui.horizontal(|ui| {
            let status = provider.status;
            theme::badge(
                ui,
                status_tone(status),
                cx.t(&format!("providers.status.{}", status.key())),
            );
            if let Some(version) = &provider.version {
                ui.label(RichText::new(version).monospace());
            }
        });
        let checked = match &provider.last_checked_at {
            Some(at) => cx
                .locale
                .format("providers.last_checked", &[("date", &minute(at))]),
            None => cx.t("providers.never_checked").to_owned(),
        };
        ui.label(theme::muted(ui, checked));

        if provider.kind == ProviderKind::NativeClient {
            if state.is_checking(&provider.id) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(cx.t("providers.checking"));
                });
            } else if ui.button(cx.t("providers.test")).clicked() {
                state
                    .pending
                    .push((provider.id.clone(), providers::spawn_check(&provider.id)));
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        } else {
            ui.label(theme::muted(ui, cx.t("providers.api_note")));
        }

        ui.add_space(4.0);
        ui.label(RichText::new(cx.t("providers.models")).strong());
        let models = providers::models_for(&provider.id);
        if models.is_empty() {
            ui.label(theme::muted(ui, cx.t("providers.models_none")));
        } else {
            let names: Vec<_> = models.iter().map(|m| m.name).collect();
            ui.label(RichText::new(names.join(", ")).monospace());
        }
    });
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
