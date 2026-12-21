//! Compact local triggers banner on the Runs screen (lists triggers, Resume button when
//! fail-closed paused on reopen, and per-trigger enable/disable toggle).

use super::*;
use crate::model::{ProjectTrigger, TriggerState};
use crate::theme::px;

pub(super) fn render_triggers_strip(
    app: &SaioApp,
    index: usize,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let Mode::Project(ws) = &app.projects[index].mode else {
        return None;
    };
    let triggers: Vec<ProjectTrigger> = ws.store.triggers().unwrap_or_default();
    let state: TriggerState = ws.store.trigger_state().unwrap_or_default();
    if triggers.is_empty() && !state.paused {
        return None;
    }
    let s = theme::surfaces(cx);
    let enabled_count = triggers.iter().filter(|t| t.enabled).count();
    let title = if state.paused {
        locale.format(
            "runs.triggers.paused_title",
            &[("count", &enabled_count.to_string())],
        )
    } else {
        locale.format(
            "runs.triggers.title",
            &[("count", &enabled_count.to_string())],
        )
    };
    let root_resume = root.to_path_buf();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if state.paused {
                    theme::tone_colors(Tone::Warning, cx).fg
                } else {
                    s.text
                })
                .child(title),
        )
        .when(state.paused, |row| {
            row.child(
                Button::new("runs-triggers-resume")
                    .primary()
                    .xsmall()
                    .label(locale.text("runs.triggers.resume").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&root_resume)
                            && let Mode::Project(ws) = &app.projects[i].mode
                        {
                            let _ = ws.store.set_trigger_state(&TriggerState {
                                paused: false,
                                paused_reason: None,
                            });
                            cx.notify();
                        }
                    })),
            )
        });

    let mut strip = v_flex()
        .w_full()
        .px(px(14.0))
        .py(px(8.0))
        .gap(px(4.0))
        .bg(s.surface)
        .border_b_1()
        .border_color(s.border)
        .child(header);

    for trig in triggers.into_iter().take(6) {
        let tid = trig.id.clone();
        let next_enabled = !trig.enabled;
        let root_t = root.to_path_buf();
        let label = format!("{} · {}", trig.name, trig.spec.kind_key());
        strip = strip.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(s.muted)
                        .truncate()
                        .child(label),
                )
                .child(
                    Button::new(("runs-trigger-toggle", tid.len() ^ next_enabled as usize))
                        .ghost()
                        .xsmall()
                        .label(if trig.enabled {
                            locale.text("runs.triggers.disable").to_owned()
                        } else {
                            locale.text("runs.triggers.enable").to_owned()
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&root_t)
                                && let Mode::Project(ws) = &app.projects[i].mode
                                && let Ok(list) = ws.store.triggers()
                                && let Some(mut item) = list.into_iter().find(|t| t.id == tid)
                            {
                                item.enabled = next_enabled;
                                let _ = ws.store.save_trigger(&item);
                                cx.notify();
                            }
                        })),
                ),
        );
    }

    Some(strip.into_any_element())
}
