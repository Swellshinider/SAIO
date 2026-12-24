//! The steps of a run card: picking one, acting on a stopped one, and its live activity.

use gpui_kit::component::tooltip::Tooltip;

use super::*;
use crate::theme::px;

/// The card the operator touched is the one followed.
pub(super) fn focus(app: &mut SaioApp, root: &Path, run_id: &str, cx: &mut Context<SaioApp>) {
    if let Some(i) = app.entry_index(root) {
        app.projects[i].screens.threads.focus_run(run_id);
        cx.notify();
    }
}

fn pick(app: &mut SaioApp, root: &Path, run_id: &str, node: &str, cx: &mut Context<SaioApp>) {
    focus(app, root, run_id, cx);
    if let Some(i) = app.entry_index(root) {
        let screens = &mut app.projects[i].screens;
        screens.runs.focus(run_id);
        screens.runs.pick_step(node);
        screens.threads.open_activity(run_id);
    }
}

pub(super) fn render_strip(
    app: &SaioApp,
    index: usize,
    item_id: &str,
    run: &Run,
    cx: &mut Context<SaioApp>,
) -> Div {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let picked = app.projects[index].screens.runs.shown_step(&run.id);
    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .children(run.nodes.iter().map(|node| {
            let indicator: AnyElement = if node.status == NodeStatus::Running {
                Spinner::new().xsmall().into_any_element()
            } else {
                theme::status_dot(runs::node_tone(node.status), cx).into_any_element()
            };
            let selected = picked == Some(node.node_id.as_str());
            let (root, run_id, node_id) = (root.clone(), run.id.clone(), node.node_id.clone());
            let test_id = format!("rc-step-{item_id}-{}", node.node_id);
            // The dot's colour said in words.
            let status = format!(
                "{}: {}",
                logs::plain(&node.node_id),
                runs::lookup(locale, "runs.node_status", node.status.key())
            );
            h_flex()
                .id(SharedString::from(format!(
                    "rc-{item_id}-step-{}",
                    node.node_id
                )))
                .debug_selector(move || test_id.clone())
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(if selected { s.active_row } else { s.elevated })
                .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                .cursor_pointer()
                .border_1()
                .border_color(if selected { s.border_strong } else { s.border })
                .tab_index(0)
                .focus_visible(|st| st.bg(s.hover).border_color(s.accent))
                .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx))
                .items_center()
                .gap(px(5.0))
                .on_click(cx.listener(move |app, _, _, cx| {
                    pick(app, &root, &run_id, &node_id, cx);
                }))
                .child(indicator)
                .child(
                    div()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(logs::plain(&node.node_id)),
                )
        }))
        .when(!run.branch.is_empty(), |row| {
            // A long branch name wraps inside the card.
            row.child(
                div()
                    .debug_selector(|| "rc-branch".into())
                    .max_w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .child(theme::mono_chip(logs::plain(&run.branch), cx)),
            )
        })
}

/// One row of buttons for each stopped step.
pub(super) fn render_actions(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    let s = theme::surfaces(cx);
    runs::step_actions(app, index, run, root, cx)
        .into_iter()
        .map(|(node, buttons)| {
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(s.secondary)
                        .child(logs::plain(&node)),
                )
                .child(div().flex_1().min_w_0().child(buttons))
                .into_any_element()
        })
        .collect()
}

/// What the picked step of the focused run is doing. It flows with the conversation, which is
/// the only scroll, and folds away once the run has ended.
pub(super) fn render_activity(
    app: &mut SaioApp,
    index: usize,
    item_id: &str,
    run: &Run,
    said: &[String],
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let root = app.projects[index].root.clone();
    let folds = &app.projects[index].screens.threads.folds;
    let default_open = run.status.is_active();
    let key = activity_fold(&run.id);
    let open = fold_open(folds, &key, default_open);
    let (node, picker, body) = runs::activity(app, index, run, &root, open, said, cx)?;
    let s = theme::surfaces(cx);
    let label = app.locale.format(
        "threads.run_card.activity",
        &[("node", &logs::plain(&node))],
    );
    let head = h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .child(
            h_flex()
                .id(SharedString::from(format!("rc-{item_id}-activity")))
                .debug_selector(|| "rc-activity-toggle".into())
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .rounded(px(6.0))
                .tab_index(0)
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|st| st.bg(s.hover).border_color(s.accent))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&root) {
                        let folds = &mut app.projects[i].screens.threads.folds;
                        toggle_fold(folds, key.clone(), default_open);
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(if open {
                        theme::icon::CHEVRON_DOWN
                    } else {
                        theme::icon::CHEVRON_RIGHT
                    })
                    .xsmall()
                    .text_color(s.muted),
                )
                .child(div().text_xs().text_color(s.secondary).child(label)),
        )
        .children(picker);
    Some(
        v_flex()
            .debug_selector(|| "rc-activity".into())
            .w_full()
            .gap(px(8.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(s.border)
            .child(head)
            .children(body)
            .into_any_element(),
    )
}
