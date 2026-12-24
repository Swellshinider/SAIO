//! Screens and shared UI context. Each module owns one area, its catalog files
//! (`i18n/<locale>/<area>.json`) and its state. The shell in `app.rs` hosts them.

pub(crate) mod activity;
pub mod agents;
pub mod agents_hub;
pub mod app_settings;
pub mod automations;
pub mod changes;
pub mod command_palette;
pub mod confirm;
pub mod inbox;
pub mod instructions;
pub mod markdown;
pub mod memory;
pub(crate) mod plan_revision;
pub mod policies;
pub mod providers;
pub mod release_notes;
pub mod roles;
pub mod run_card;
pub mod runs;
pub mod settings;
pub mod setup;
pub mod skills;
pub mod tasks;
pub mod threads;
pub mod usage;
pub mod widgets;
pub mod workflows;

use std::path::Path;

use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::*;

use crate::error::{Error, Result};
use crate::i18n::Locale;
use crate::project::Workspace;
use crate::run::Runner;
use crate::store::Store;
use crate::theme::Tone;

const MAX_PENDING_TOASTS: usize = 8;

/// Queued toast messages flushed into `gpui-component`'s native `Root` notification host.
/// Also records a bounded history for headless tests.
#[derive(Default)]
pub struct Toasts {
    pending: Vec<(String, Tone)>,
    #[cfg(test)]
    seen: Vec<(String, Tone)>,
}

impl Toasts {
    pub fn push(&mut self, text: impl Into<String>, tone: Tone) {
        let text = text.into();
        #[cfg(test)]
        self.seen.push((text.clone(), tone));
        if self.pending.len() >= MAX_PENDING_TOASTS {
            self.pending.remove(0);
        }
        self.pending.push((text, tone));
    }

    /// Pushes queued messages into the active GPUI window's notification stack.
    pub fn flush(&mut self, window: &mut Window, cx: &mut App) {
        for (text, tone) in self.pending.drain(..) {
            let kind = match tone {
                Tone::Success => NotificationType::Success,
                Tone::Warning => NotificationType::Warning,
                Tone::Danger => NotificationType::Error,
                Tone::Info | Tone::Neutral => NotificationType::Info,
            };
            window.push_notification(Notification::new().with_type(kind).message(text), cx);
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.seen.len()
    }
}

/// What a project screen receives: the open project, the language, the toasts, the
/// project folder (where runs keep their logs) and the runner, when it could start.
pub struct Ctx<'a> {
    pub ws: &'a Workspace,
    pub app_store: Option<&'a Store>,
    pub locale: Locale,
    pub toasts: &'a mut Toasts,
    pub root: &'a Path,
    pub runner: Option<&'a Runner>,
}

impl Ctx<'_> {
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
