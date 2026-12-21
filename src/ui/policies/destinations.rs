//! Settings → Limits and tools: per-project authorized external destinations and OS-encrypted
//! secret references. Secret values are never read back or rendered in the UI.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use crate::app::{Mode, SaioApp};
use crate::model::{DestinationKind, ProjectDestination, SecretMeta};
use crate::theme;
use crate::theme::px;

pub(super) fn render_destinations_section(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let locale = app.locale;
    let s = theme::surfaces(cx);
    let Mode::Project(ws) = &app.projects[index].mode else {
        return div().into_any_element();
    };
    let destinations: Vec<ProjectDestination> = ws.store.destinations().unwrap_or_default();
    let secrets: Vec<SecretMeta> = ws.store.secret_metas().unwrap_or_default();

    let mut body = v_flex().w_full().gap(px(10.0));
    if destinations.is_empty() {
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(s.muted)
                .child(locale.text("policies.destinations.empty").to_owned()),
        );
    } else {
        for dest in destinations {
            let kind_label = match &dest.kind {
                DestinationKind::HttpApi { base_url, .. } => format!("HTTP · {base_url}"),
                DestinationKind::DiscordWebhook { .. } => "Discord webhook".to_owned(),
            };
            body = body.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(s.canvas)
                    .border_1()
                    .border_color(s.border)
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(s.text)
                            .child(format!("{} — {kind_label}", dest.name)),
                    )
                    .child(theme::chip(
                        if dest.enabled {
                            locale.text("common.enabled").to_owned()
                        } else {
                            locale.text("common.disabled").to_owned()
                        },
                        cx,
                    )),
            );
        }
    }

    body = body.child(
        v_flex()
            .w_full()
            .pt(px(6.0))
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(s.text)
                    .child(locale.text("policies.secrets.title").to_owned()),
            )
            .child(if secrets.is_empty() {
                div()
                    .text_size(px(12.0))
                    .text_color(s.muted)
                    .child(locale.text("policies.secrets.empty").to_owned())
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .children(secrets.into_iter().map(|sec| {
                        div()
                            .text_size(px(12.0))
                            .text_color(s.muted)
                            .child(format!("{} ({})", sec.name, sec.id))
                    }))
                    .into_any_element()
            }),
    );

    theme::card(cx)
        .w_full()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.text)
                .child(locale.text("policies.destinations.title").to_owned()),
        )
        .child(body)
        .into_any_element()
}
