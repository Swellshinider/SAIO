//! The inspector pane of a run's detail and the log file picker.

use super::*;
use crate::theme::px;

pub(super) fn render_file_picker(
    files: &[LogFile],
    shown: Option<&LogFile>,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if files.len() < 2 {
        return None;
    }
    let name = move |file: &LogFile| {
        locale.format(
            "runs.log.file",
            &[
                ("instance", &file.instance.to_string()),
                ("round", &file.round.to_string()),
            ],
        )
    };
    let files_menu = files.to_vec();
    let shown_menu = shown.cloned();
    let root_menu = root.to_path_buf();
    let view = cx.entity().clone();
    Some(
        Button::new("runs-stream-file-picker")
            .debug_selector(|| "runs-stream-file-picker".into())
            .ghost()
            .xsmall()
            .dropdown_caret(true)
            .label(shown.map(name).unwrap_or_default())
            .dropdown_menu(move |mut menu, _win, _cx| {
                for file in &files_menu {
                    let checked = shown_menu.as_ref() == Some(file);
                    let picked = file.clone();
                    let root_item = root_menu.clone();
                    let view_item = view.clone();
                    menu = menu.item(PopupMenuItem::new(name(file)).checked(checked).on_click(
                        move |_, _, cx| {
                            view_item.update(cx, |app, cx| {
                                dispatch_act(app, &root_item, Act::Log(picked.clone()), cx);
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element(),
    )
}

pub(super) fn render_inspector_pane(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    locale: Locale,
    active_tab: InspectorTab,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let root_tab = root.to_path_buf();

    let tab_bar = TabBar::new("runs-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(active_tab.index())
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(idx) = app.entry_index(&root_tab) {
                app.projects[idx].screens.runs.inspector_tab = InspectorTab::from_index(*selected);
                cx.notify();
            }
        }))
        .children(
            InspectorTab::ALL
                .iter()
                .map(|t| UiTab::new().label(locale.text(t.key()).to_owned())),
        );

    let body = match active_tab {
        InspectorTab::Overview => render_overview(app, index, run, root, locale, cx),
        InspectorTab::Log => render_log_tab(app, index, run, root, locale, cx),
        InspectorTab::Events => render_events_tab(app, index, locale, cx),
    };

    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .border_l_1()
        .border_color(s.border)
        .child(
            h_flex()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .border_b_1()
                .border_color(s.border)
                .items_center()
                .child(tab_bar),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .p(px(14.0))
                .child(body),
        )
        .into_any_element()
}
