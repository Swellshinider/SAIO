//! Automations: what starts work on its own, and the runs as references to their
//! conversations.
//!
//! The lists are cached and read again only on entry, on a runner notice, after the screen's
//! own changes and when a trigger fires, never every frame. The task automation settings and
//! the start dialog belong to [`super::runs`].

mod list;
mod tasks;
mod triggers;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::confirm::{self, Confirm};
use super::{error_text, run_card, runs, widgets};
use crate::app::{Mode, SaioApp};
use crate::run::Command;
use crate::theme::px;
use crate::theme::{self, Tone};

/// The width the column of sections stops growing at.
const COLUMN_WIDTH: f32 = 780.0;

/// A question the screen is waiting on, with the id and the name of what it is about.
pub(super) enum Ask {
    DeleteTrigger(String, String),
    CancelQueued(String, String),
    CancelRun(String, String),
    /// A form has unsaved edits, and this is what the operator was doing when asked.
    Discard(Then),
}

/// What to do once the open form is gone.
#[derive(Clone, Copy)]
pub(crate) enum Then {
    Close,
    StartRun,
}

#[derive(Default)]
pub struct State {
    list: Option<list::List>,
    stale: bool,
    /// The last read failed, so it is not tried again until something changes.
    failed: bool,
    /// The open create or edit form. It is left only through `leave`.
    editor: Option<triggers::Editor>,
    confirm: Option<Ask>,
}

impl State {
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Forgets the question on top, on Escape.
    pub(super) fn dismiss(&mut self) -> bool {
        self.confirm.take().is_some()
    }
}

/// Closes the open form and goes on to `then`, asking first when edits would be lost. False
/// when there is no form and nothing else to do.
pub(crate) fn leave(
    app: &mut SaioApp,
    index: usize,
    then: Then,
    cx: &mut Context<SaioApp>,
) -> bool {
    let screen = &app.projects[index].screens.runs;
    let editor = screen.page.editor.as_ref();
    let open = editor.is_some() || screen.automation.open;
    if !open && matches!(then, Then::Close) {
        return false;
    }
    if editor.is_some_and(|form| form.dirty(cx)) || screen.automation.dirty() {
        app.projects[index].screens.runs.page.confirm = Some(Ask::Discard(then));
    } else {
        finish(app, index, then);
    }
    cx.notify();
    true
}

fn finish(app: &mut SaioApp, index: usize, then: Then) {
    let screen = &mut app.projects[index].screens.runs;
    screen.page.editor = None;
    screen.page.confirm = None;
    if screen.automation.open {
        screen.automation.close();
    }
    if matches!(then, Then::StartRun) {
        screen.open_start_dialog();
    }
}

/// Runs `change` on the screen state of the project at `root`.
fn update(
    app: &mut SaioApp,
    root: &Path,
    cx: &mut Context<SaioApp>,
    change: impl FnOnce(&mut State),
) {
    if let Some(i) = app.entry_index(root) {
        change(&mut app.projects[i].screens.runs.page);
        cx.notify();
    }
}

fn click(
    root: &Path,
    cx: &mut Context<SaioApp>,
    act: impl Fn(&mut SaioApp, &PathBuf, &mut Window, &mut Context<SaioApp>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let root = root.to_path_buf();
    cx.listener(move |app, _: &ClickEvent, window, cx| {
        cx.stop_propagation();
        act(app, &root, window, cx);
    })
}

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let s = theme::surfaces(cx);

    {
        let entry = &mut app.projects[index];
        if let Mode::Project(ws) = &entry.mode {
            entry
                .screens
                .runs
                .automation
                .refresh(&ws.store, app.app_store.as_ref());
        }
    }
    runs::automation::sync_entities(app, index, window, cx);
    list::refresh(app, index);

    let header = h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(22.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("runs.title").to_owned()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(s.muted)
                        .child(locale.text("runs.page.subtitle").to_owned()),
                ),
        )
        .child(
            Button::new("automations-new-trigger")
                .debug_selector(|| "automations-new-trigger".into())
                .primary()
                .small()
                .icon(theme::icon::PLUS)
                .label(locale.text("runs.triggers.new").to_owned())
                .on_click(click(&root, cx, |app, root, window, cx| {
                    triggers::open_editor(app, root, None, window, cx);
                })),
        );

    let mut column = v_flex()
        .w_full()
        .max_w(px(COLUMN_WIDTH))
        .gap(px(24.0))
        .child(header);

    if let Some(text) = app.projects[index].screens.runs.problem_text(locale) {
        let r_dismiss = root.clone();
        column = column.child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(theme::notice(Tone::Danger, text, cx)),
                )
                .child(
                    Button::new("automations-dismiss-problem")
                        .ghost()
                        .small()
                        .label(locale.text("runs.dismiss").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&r_dismiss) {
                                app.projects[i].screens.runs.dismiss_problem();
                                cx.notify();
                            }
                        })),
                ),
        );
    }
    let skipped = app.projects[index]
        .screens
        .runs
        .page
        .list
        .as_ref()
        .map_or(0, |list| list.skipped);
    if skipped > 0 {
        let text = locale.format("runs.skipped", &[("count", &skipped.to_string())]);
        column = column.child(theme::notice(Tone::Warning, text, cx));
    }

    column = column
        .child(tasks::section(app, index, &root, cx))
        .child(triggers::section(app, index, &root, cx))
        .child(list::section(app, index, &root, cx));

    let mut page = v_flex().relative().size_full().bg(s.canvas).child(
        div()
            .id("automations-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .px(px(24.0))
                    .py(px(24.0))
                    .child(column),
            ),
    );
    if let Some(modal) = tasks::modal(app, index, &root, cx)
        .or_else(|| triggers::modal(app, index, &root, cx))
        .or_else(|| runs::render_start_dialog(app, index, cx))
    {
        page = page.child(modal);
    }
    page.into_any_element()
}

/// A section with its heading; `aside` sits at the end of the heading row.
fn section(title: &str, aside: Option<AnyElement>, body: impl IntoElement, cx: &App) -> Div {
    let s = theme::surfaces(cx);
    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(title.to_owned()),
                )
                .children(aside),
        )
        .child(body)
}

/// The box a section's rows are stacked in, or its one sentence when it has none.
fn rows(rows: Vec<AnyElement>, empty: &str, cx: &App) -> AnyElement {
    let s = theme::surfaces(cx);
    if rows.is_empty() {
        return theme::card(cx)
            .text_sm()
            .text_color(s.muted)
            .child(empty.to_owned())
            .into_any_element();
    }
    let mut list = theme::card(cx).p(px(0.0)).w_full().overflow_hidden();
    for (i, row) in rows.into_iter().enumerate() {
        list = list.child(
            div()
                .w_full()
                .when(i > 0, |row| row.border_t_1().border_color(s.border))
                .child(row),
        );
    }
    list.into_any_element()
}

/// A form over the screen. Escape and a click outside `close` it; `footer` stays in view while
/// a long `body` scrolls.
fn modal(
    title: String,
    body: impl IntoElement,
    footer: Div,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let overlay = cx.theme().overlay;
    let root = root.to_path_buf();
    div()
        .id("automations-modal")
        .debug_selector(|| "automations-modal".into())
        .occlude()
        .absolute()
        .inset_0()
        .p(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(overlay)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                if let Some(i) = app.entry_index(&root) {
                    leave(app, i, Then::Close, cx);
                }
            }),
        )
        .child(
            theme::card(cx)
                .w(px(520.0))
                .max_w_full()
                .max_h_full()
                .gap(px(14.0))
                .shadow_xl()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(title),
                )
                .child(
                    div()
                        .id("automations-modal-body")
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body),
                )
                .child(footer),
        )
        .into_any_element()
}

pub(crate) fn render_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let r_close = root.clone();
    let close = move |app: &mut SaioApp| {
        if let Some(i) = app.entry_index(&r_close) {
            app.projects[i].screens.runs.page.confirm = None;
        }
    };
    match app.projects[index].screens.runs.page.confirm.as_ref()? {
        Ask::DeleteTrigger(id, name) => {
            let id = id.clone();
            let ask = Confirm {
                id: "runs-trigger-delete",
                title: locale.text("runs.triggers.delete_title").to_owned(),
                prompt: locale.text("runs.triggers.delete_body").to_owned(),
                subject: Some(name.clone()),
                extra: None,
                back: locale.text("common.cancel").to_owned(),
                accept: locale.text("common.delete").to_owned(),
                blocked: false,
            };
            let accept = move |app: &mut SaioApp, cx: &mut Context<SaioApp>| {
                triggers::delete(app, &root, &id, cx);
            };
            Some(confirm::dialog(ask, close, accept, cx))
        }
        Ask::CancelQueued(id, label) => {
            let id = id.clone();
            let ask = Confirm {
                id: "runs-queue-cancel",
                title: locale.text("runs.queue.cancel_title").to_owned(),
                prompt: locale.text("runs.queue.cancel_body").to_owned(),
                subject: Some(label.clone()),
                extra: None,
                back: locale.text("runs.action.keep").to_owned(),
                accept: locale.text("runs.action.cancel_confirm").to_owned(),
                blocked: false,
            };
            let accept = move |app: &mut SaioApp, cx: &mut Context<SaioApp>| {
                runs::send(app, &root, Command::CancelQueued(id.clone()), cx);
            };
            Some(confirm::dialog(ask, close, accept, cx))
        }
        Ask::CancelRun(id, title) => {
            let id = id.clone();
            let accept = move |app: &mut SaioApp, cx: &mut Context<SaioApp>| {
                runs::send(app, &root, Command::Cancel(id.clone()), cx);
            };
            let title = title.clone();
            Some(run_card::cancel_dialog(locale, title, close, accept, cx))
        }
        Ask::Discard(then) => {
            let then = *then;
            let ask = Confirm {
                id: "automations-discard",
                title: locale.text("workflows.leave_title").to_owned(),
                prompt: locale.text("runs.page.discard_body").to_owned(),
                subject: None,
                extra: None,
                back: locale.text("workflows.keep_editing").to_owned(),
                accept: locale.text("workflows.leave").to_owned(),
                blocked: false,
            };
            let accept = move |app: &mut SaioApp, _: &mut Context<SaioApp>| {
                if let Some(i) = app.entry_index(&root) {
                    finish(app, i, then);
                }
            };
            Some(confirm::dialog(ask, close, accept, cx))
        }
    }
}
