//! Persistent run queue strip shown on the Runs screen when requests are queued or paused.

use super::*;
use crate::theme::px;

pub(super) fn render_queue_strip(
    data: &Data,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if data.queue.is_empty() && !data.queue_state.paused {
        return None;
    }
    let s = theme::surfaces(cx);
    let warn = theme::tone_colors(Tone::Warning, cx);
    let count = data.queue.len().to_string();
    let heading = if data.queue_state.paused {
        locale.format("runs.queue.paused_title", &[("count", &count)])
    } else {
        locale.format("runs.queue.title", &[("count", &count)])
    };
    let mut card = v_flex()
        .id("runs-queue-strip")
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .gap(px(8.0))
        .bg(s.surface)
        .border_b_1()
        .border_color(if data.queue_state.paused {
            warn.border
        } else {
            s.border
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if data.queue_state.paused {
                            warn.fg
                        } else {
                            s.secondary
                        })
                        .child(heading),
                )
                .when(data.queue_state.paused, |row| {
                    let root_resume = root.to_path_buf();
                    row.child(
                        Button::new("runs-queue-resume")
                            .primary()
                            .xsmall()
                            .label(locale.text("runs.queue.resume").to_owned())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                dispatch_act(
                                    app,
                                    &root_resume,
                                    Act::Send(Command::ResumeQueue),
                                    cx,
                                );
                            })),
                    )
                }),
        );

    for (idx, entry) in data.queue.iter().enumerate() {
        let flow_name = data
            .flows
            .iter()
            .find(|f| f.id == entry.flow_id)
            .map_or(entry.flow_id.as_str(), |f| f.name.as_str());
        let label = format!("#{} {} v{}", idx + 1, flow_name, entry.flow_version);
        let qid = entry.id.clone();
        let qlabel = label.clone();
        let root_cancel = root.to_path_buf();
        card = card.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(s.text)
                        .truncate()
                        .child(label),
                )
                .child(
                    Button::new(ElementId::Name(format!("queue-cancel-{}", entry.id).into()))
                        .ghost()
                        .xsmall()
                        .label(locale.text("common.cancel").to_owned())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(i) = app.entry_index(&root_cancel) {
                                app.projects[i].screens.runs.confirm_cancel_queued =
                                    Some((qid.clone(), qlabel.clone()));
                                cx.notify();
                            }
                        })),
                ),
        );
    }

    Some(card.into_any_element())
}
