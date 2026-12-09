//! In-app Patch Notes / Release Notes screen and SAIO brand emblem for the update hover card.
//!
//! Release notes fetched from GitHub Releases are untrusted Markdown and always render through
//! SAIO's safe Markdown renderer (`crate::ui::markdown::render`, ADR-0019).

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{GlobalView, SaioApp};
use crate::theme::{self, Tone};
use crate::ui::{markdown, widgets};
use crate::update::{
    self, ApplyMode, CURRENT_VERSION, ReleaseInfo, UpdateState, format_release_date,
    is_allowed_release_page_url,
};

/// Clean geometric SAIO emblem rendered natively in GPUI, matching `assets/icons/saio.svg`.
pub fn brand_emblem(size_px: f32, _cx: &App) -> Div {
    let radius = (size_px * 0.22).round();
    let ring = (size_px * 0.44).round();
    let core = (size_px * 0.20).round();
    let node = (size_px * 0.16).round();
    let pad = (size_px * 0.14).round();

    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .relative()
        .rounded(px(radius))
        .bg(rgb(0x181B22))
        .border_1()
        .border_color(rgb(0x2F3645))
        .flex()
        .items_center()
        .justify_center()
        // Top workflow node
        .child(
            div()
                .absolute()
                .top(px(pad))
                .left(px((size_px - node) * 0.5))
                .w(px(node))
                .h(px(node))
                .rounded_full()
                .bg(rgb(0x6BA0FF)),
        )
        // Bottom-left workflow node
        .child(
            div()
                .absolute()
                .bottom(px(pad))
                .left(px(pad))
                .w(px(node))
                .h(px(node))
                .rounded_full()
                .bg(rgb(0x4E82EE)),
        )
        // Bottom-right workflow node
        .child(
            div()
                .absolute()
                .bottom(px(pad))
                .right(px(pad))
                .w(px(node))
                .h(px(node))
                .rounded_full()
                .bg(rgb(0x4E82EE)),
        )
        // Central orchestrator hub
        .child(
            div()
                .w(px(ring))
                .h(px(ring))
                .rounded_full()
                .bg(rgb(0xE8EEF9))
                .border_2()
                .border_color(rgb(0x3E74E6))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(core))
                        .h(px(core))
                        .rounded_full()
                        .bg(rgb(0x3E74E6)),
                ),
        )
}

pub fn render(app: &mut SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let release: Option<ReleaseInfo> = app
        .update_state
        .release()
        .cloned()
        .or_else(|| app.cached_release_notes.clone());

    let display_version = release
        .as_ref()
        .map(|r| r.version.clone())
        .unwrap_or_else(|| CURRENT_VERSION.to_owned());
    let title = format!("SAIO {display_version}");

    let show_after = app.registry.show_release_notes_after_update;
    let release_url = release
        .as_ref()
        .map(|r| r.release_url.clone())
        .filter(|u| is_allowed_release_page_url(u));

    let header_actions = h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("release-notes-back")
                .debug_selector(|| "release-notes-back".into())
                .secondary()
                .small()
                .icon(theme::icon::ARROW_LEFT)
                .label(locale.text("common.back").to_owned())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.global_view = GlobalView::Project;
                    cx.notify();
                })),
        )
        .when_some(release_url, |row, url| {
            row.child(
                Button::new("release-notes-copy-url")
                    .debug_selector(|| "release-notes-copy-url".into())
                    .secondary()
                    .small()
                    .icon(theme::icon::COPY)
                    .label(locale.text("update.copy_release_url").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                        app.toasts
                            .push(app.locale.text("common.copied"), Tone::Success);
                        cx.notify();
                    })),
            )
        });

    let mut content = v_flex()
        .w_full()
        .max_w(px(theme::STREAM_MAX_WIDTH))
        .gap(px(16.0));

    // VS Code-style checkbox & release metadata strip right below the title.
    let mut meta_col = v_flex().w_full().gap(px(8.0)).child(widgets::checkbox(
        "release-notes-show-after-update",
        locale.text("update.show_notes_after_update").to_owned(),
        show_after,
        cx.listener(|app, checked: &bool, _, cx| {
            app.set_show_release_notes_after_update(*checked);
            cx.notify();
        }),
    ));

    if let Some(info) = &release {
        let mut meta_line = h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .text_xs()
            .text_color(s.muted);
        if !info.published_at.is_empty() {
            let formatted_date = format_release_date(&info.published_at, locale);
            meta_line =
                meta_line.child(locale.format("update.release_date", &[("date", &formatted_date)]));
        }
        meta_line = meta_line.child(locale.format(
            "update.current_version",
            &[("version", &update::current_version_label())],
        ));
        meta_col = meta_col.child(meta_line);
    }
    content = content.child(meta_col);

    // Contextual action banner when an update is available, downloading, or ready to apply.
    if let Some(banner) = render_update_banner(app, cx) {
        content = content.child(banner);
    }

    // Main release notes body rendered via SAIO's safe Markdown renderer.
    let notes_card = match release {
        Some(info) if !info.notes_markdown.trim().is_empty() => theme::card(cx)
            .w_full()
            .p(px(20.0))
            .gap(px(12.0))
            .child(markdown::render(
                "release-notes-md",
                &info.notes_markdown,
                false,
                locale,
                cx,
            )),
        _ => theme::card(cx)
            .w_full()
            .p(px(24.0))
            .gap(px(12.0))
            .child(
                div()
                    .text_sm()
                    .text_color(s.secondary)
                    .child(locale.text("update.notes_empty").to_owned()),
            )
            .child(
                h_flex().child(
                    Button::new("release-notes-check-now")
                        .debug_selector(|| "release-notes-check-now".into())
                        .primary()
                        .small()
                        .disabled(app.update_state.is_busy())
                        .label(locale.text("update.check_now").to_owned())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.check_for_updates(cx);
                        })),
                ),
            ),
    };
    content = content.child(notes_card);

    theme::page(
        title,
        Some(locale.text("update.notes_subtitle").to_owned().into()),
        Some(header_actions.into_any_element()),
        content,
        cx,
    )
}

fn render_update_banner(app: &SaioApp, cx: &mut Context<SaioApp>) -> Option<Div> {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    match &app.update_state {
        UpdateState::Available(info) => {
            let release = info.clone();
            Some(
                theme::card(cx).w_full().p(px(14.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.0))
                                .min_w_0()
                                .child(brand_emblem(32.0, cx))
                                .child(
                                    v_flex()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .child(locale.format(
                                                    "update.available_banner",
                                                    &[("version", &info.version)],
                                                )),
                                        )
                                        .child(
                                            div().text_xs().text_color(s.muted).child(
                                                locale.text("update.verify_hint").to_owned(),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            Button::new("release-notes-download")
                                .debug_selector(|| "release-notes-download".into())
                                .primary()
                                .small()
                                .label(locale.text("update.download").to_owned())
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.download_update(release.clone(), cx);
                                })),
                        ),
                ),
            )
        }
        UpdateState::Downloading {
            downloaded, total, ..
        } => {
            let pct = total
                .filter(|t| *t > 0)
                .map(|t| ((*downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as u8);
            let label = match pct {
                Some(p) => locale.format("update.downloading_pct", &[("pct", &p.to_string())]),
                None => locale.text("update.downloading").to_owned(),
            };
            Some(theme::notice(Tone::Info, label, cx))
        }
        UpdateState::Verifying(_) => Some(theme::notice(
            Tone::Info,
            locale.text("update.verifying").to_owned(),
            cx,
        )),
        UpdateState::ReadyToRestart(staged) => {
            let version = staged.release.version.clone();
            Some(
                theme::card(cx).w_full().p(px(14.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.0))
                                .min_w_0()
                                .child(brand_emblem(32.0, cx))
                                .child(
                                    v_flex()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(s.text)
                                                .child(
                                                    locale.text("update.restart_title").to_owned(),
                                                ),
                                        )
                                        .child(div().text_xs().text_color(s.muted).child(
                                            locale.format(
                                                "update.ready_banner",
                                                &[("version", &version)],
                                            ),
                                        )),
                                ),
                        )
                        .child(
                            Button::new("release-notes-restart")
                                .debug_selector(|| "release-notes-restart".into())
                                .primary()
                                .small()
                                .label(locale.text("update.restart_now").to_owned())
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.request_restart_to_update(cx);
                                })),
                        ),
                ),
            )
        }
        UpdateState::ManualInstallRequired(staged) => {
            let cmd = match &staged.apply_mode {
                ApplyMode::ManualInstall { command_hint } => command_hint.clone(),
                _ => staged.artifact_path.display().to_string(),
            };
            let cmd_copy = cmd.clone();
            Some(
                theme::card(cx)
                    .w_full()
                    .p(px(14.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.text)
                            .child(locale.text("update.manual_install_title").to_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(s.secondary)
                            .child(locale.text("update.manual_install_hint").to_owned()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(theme::mono_chip(cmd, cx))
                            .child(
                                Button::new("release-notes-copy-cmd")
                                    .debug_selector(|| "release-notes-copy-cmd".into())
                                    .secondary()
                                    .small()
                                    .icon(theme::icon::COPY)
                                    .label(locale.text("update.copy_command").to_owned())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            cmd_copy.clone(),
                                        ));
                                        app.toasts
                                            .push(app.locale.text("common.copied"), Tone::Success);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
        }
        UpdateState::Failed { code, .. } => Some(theme::notice(
            Tone::Danger,
            locale.text(&format!("error.{code}")).to_owned(),
            cx,
        )),
        UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate { .. } => None,
    }
}
