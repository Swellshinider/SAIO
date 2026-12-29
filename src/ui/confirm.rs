//! The modal every confirmation is asked in, and the one the screen on show is asking.

use crate::theme::px;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{AgentsHubTab, GlobalView, Mode, SaioApp, Tab};
use crate::theme;

/// What one confirmation asks.
pub(crate) struct Confirm {
    /// Prefix of the element ids: `<id>-backdrop`, `<id>-cancel` and `<id>-confirm`.
    pub id: &'static str,
    pub title: String,
    pub prompt: String,
    /// The name of what is acted on.
    pub subject: Option<String>,
    /// Options or notes under the question.
    pub extra: Option<AnyElement>,
    /// The label of the button that changes nothing.
    pub back: String,
    pub accept: String,
    /// The action cannot run now, so its button is disabled.
    pub blocked: bool,
}

/// `close` forgets the question: on the back button, on a click outside and after `accept`.
pub(crate) fn dialog(
    ask: Confirm,
    close: impl Fn(&mut SaioApp) + 'static,
    accept: impl Fn(&mut SaioApp, &mut Context<SaioApp>) + 'static,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let overlay_bg = cx.theme().overlay;
    let close = Rc::new(close);
    let (close_back, close_outside) = (close.clone(), close.clone());
    let id = ask.id;

    let card = theme::card(cx)
        .w(px(460.0))
        .gap(px(14.0))
        .shadow_xl()
        .child(
            div()
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(ask.title),
        )
        .child(
            v_flex()
                .gap(px(4.0))
                .child(div().text_sm().text_color(s.secondary).child(ask.prompt))
                .when_some(ask.subject, |col, subject| {
                    col.child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .truncate()
                            .child(subject),
                    )
                }),
        )
        .when_some(ask.extra, |card, extra| card.child(extra))
        .child(
            h_flex()
                .w_full()
                .pt(px(8.0))
                .border_t_1()
                .border_color(s.border)
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new(SharedString::from(format!("{id}-cancel")))
                        .debug_selector(move || format!("{id}-cancel"))
                        .secondary()
                        .label(ask.back)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            close_back(app);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-confirm")))
                        .debug_selector(move || format!("{id}-confirm"))
                        .danger()
                        .label(ask.accept)
                        .disabled(ask.blocked)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            accept(app, cx);
                            close(app);
                            cx.notify();
                        })),
                ),
        );

    div()
        .id(SharedString::from(format!("{id}-backdrop")))
        .debug_selector(move || format!("{id}-backdrop"))
        .occlude()
        .absolute()
        .inset_0()
        .bg(overlay_bg)
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                close_outside(app);
                cx.notify();
            }),
        )
        .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
        .into_any_element()
}

/// The confirmation the screen on show is waiting on, drawn over the whole window.
pub(crate) fn render(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> Option<AnyElement> {
    match app.global_view {
        GlobalView::AgentsHub => match app.agents_hub_tab {
            AgentsHubTab::Roles => super::roles::render_confirm(app, cx),
            AgentsHubTab::Skills => super::skills::render_confirm(app, cx),
            AgentsHubTab::Instructions => super::instructions::render_confirm(app, cx),
            AgentsHubTab::Agents => super::agents::render_confirm(app, cx),
        },
        GlobalView::Workflows => super::workflows::render_confirm(app, cx),
        GlobalView::Project => {
            let index = app.entry_index(app.selected.as_ref()?)?;
            let entry = &app.projects[index];
            if !matches!(entry.mode, Mode::Project(_)) {
                return None;
            }
            match entry.tab {
                Tab::Threads => super::threads::render_confirm(app, index, cx),
                Tab::Tasks => super::tasks::render_confirm(app, index, cx),
                Tab::Runs => super::automations::render_confirm(app, index, cx),
                Tab::Settings => super::policies::render_confirm(app, index, cx),
            }
        }
        _ => None,
    }
}
