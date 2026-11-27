//! Screens. Each module owns one area, its catalog files (`i18n/<locale>/<area>.json`)
//! and its state, and exposes `State` and `show`. The shell in `app.rs` calls them.

pub mod agents;
pub mod policies;
pub mod providers;
pub mod runs;
pub mod setup;
pub mod tasks;
pub mod widgets;
pub mod workflows;

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::error::{Error, Result};
use crate::i18n::Locale;
use crate::project::Workspace;
use crate::run::Runner;
use crate::theme::{self, Tone};

const TOAST_LIFETIME: Duration = Duration::from_secs(4);
const TOAST_WIDTH: f32 = 360.0;
const MAX_TOASTS: usize = 4;

/// Short messages shown over the corner of the window.
#[derive(Default)]
pub struct Toasts(Vec<(String, Tone, Instant)>);

impl Toasts {
    pub fn push(&mut self, text: impl Into<String>, tone: Tone) {
        self.0
            .push((text.into(), tone, Instant::now() + TOAST_LIFETIME));
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.0.retain(|(_, _, until)| *until > now);
        if self.0.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -20.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(TOAST_WIDTH);
                ui.spacing_mut().item_spacing.y = 8.0;
                // The newest are the ones that matter when many pile up.
                let shown = self.0.len().saturating_sub(MAX_TOASTS);
                for (text, tone, _) in &self.0[shown..] {
                    theme::notice(ui, *tone, text);
                }
            });
    }
}

/// What a project screen receives: the open project, the language, the toasts, the
/// project folder (where runs keep their logs) and the runner, when it could start.
pub struct Ctx<'a> {
    pub ws: &'a Workspace,
    pub locale: Locale,
    pub toasts: &'a mut Toasts,
    pub root: &'a Path,
    pub runner: Option<&'a Runner>,
}

impl Ctx<'_> {
    pub fn t<'k>(&self, key: &'k str) -> &'k str {
        self.locale.text(key)
    }

    /// A success toast with the translation of `key`.
    pub fn ok(&mut self, key: &str) {
        self.toasts.push(self.locale.text(key), Tone::Success);
    }

    /// An error toast with the translation of `error.<code>`.
    pub fn fail(&mut self, error: &Error) {
        self.toasts
            .push(error_text(self.locale, error), Tone::Danger);
    }

    /// Unwraps `result`, showing the error as a toast on failure.
    pub fn handle<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|error| self.fail(&error)).ok()
    }
}

pub fn error_text(locale: Locale, error: &Error) -> String {
    locale.text(&format!("error.{}", error.code())).to_owned()
}
