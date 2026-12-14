//! Settings → Memory: the notes agents saved in the project's `.saio/memory/` folder, each with
//! a Remove button. Entries are untrusted agent text, so they render as plain text.

use crate::theme::px;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::error_text;
use crate::app::SaioApp;
use crate::error::Error;
use crate::memory::{self, Entry};
use crate::theme::{self, Tone};

/// How long a read of the folder is reused. Agents write to it while the tab is open, and a
/// frame must not read up to 200 files.
const FRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct State {
    entries: Vec<Entry>,
    error: Option<Error>,
    read_at: Option<Instant>,
}

impl State {
    fn load(&mut self, root: &Path) {
        if self.read_at.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        (self.entries, self.error) = match memory::list(root) {
            Ok(entries) => (entries, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        self.read_at = Some(Instant::now());
    }
}

pub fn render(app: &mut SaioApp, index: usize, cx: &mut Context<SaioApp>) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    app.projects[index].screens.memory.load(&root);
    let state = &app.projects[index].screens.memory;
    let s = theme::surfaces(cx);

    let mut body = v_flex().w_full().gap(px(12.0));
    if !app.registry.project_memory {
        body = body.child(theme::notice(
            Tone::Info,
            locale.text("memory.disabled").to_owned(),
            cx,
        ));
    }
    if let Some(error) = &state.error {
        body = body.child(theme::notice(Tone::Danger, error_text(locale, error), cx));
    } else if state.entries.is_empty() {
        body = body.child(theme::empty_state(
            theme::icon::MEMORY,
            locale.text("memory.empty_title").to_owned(),
            locale.text("memory.empty_body").to_owned(),
            None,
            cx,
        ));
    } else {
        let (count, max) = (
            state.entries.len().to_string(),
            memory::MAX_ENTRIES.to_string(),
        );
        body = body
            .child(div().text_xs().text_color(s.muted).child(locale.format(
                "memory.count",
                &[("count", count.as_str()), ("max", max.as_str())],
            )))
            .children(state.entries.iter().map(|entry| {
                let (id, project) = (entry.id.clone(), root.clone());
                theme::card(cx).w_full().p(px(14.0)).child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.0))
                                .child(div().text_sm().text_color(s.text).child(entry.text.clone()))
                                .child(div().text_xs().text_color(s.muted).child(entry.id.clone())),
                        )
                        .child(
                            Button::new(SharedString::from(format!("memory-remove-{id}")))
                                .danger()
                                .xsmall()
                                .icon(theme::icon::TRASH)
                                .label(locale.text("memory.remove").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(i) = app.entry_index(&project) {
                                        match memory::delete(&project, &id) {
                                            Ok(()) | Err(Error::NotFound) => {}
                                            Err(error) => app
                                                .toasts
                                                .push(error_text(app.locale, &error), Tone::Danger),
                                        }
                                        app.projects[i].screens.memory.read_at = None;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            }));
    }

    theme::page(
        locale.text("settings.memory").to_owned(),
        Some(locale.text("memory.hint").to_owned().into()),
        None,
        body,
        cx,
    )
}
