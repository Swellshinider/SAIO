//! Unified project Settings workspace: a calm top sub-navigation strip hosting Agents,
//! Workflows, Limits and tools, and Memory so the main sidebar stays uncluttered.

use crate::theme::px;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;

use crate::app::{SaioApp, SettingsTab};
use crate::theme;
use crate::ui;

const TABS: [(SettingsTab, &str, gpui_kit::component::IconName); 4] = [
    (SettingsTab::Agents, "settings.agents", theme::icon::ROBOT),
    (
        SettingsTab::Workflows,
        "settings.workflows",
        theme::icon::WORKFLOW,
    ),
    (
        SettingsTab::Policies,
        "settings.policies",
        theme::icon::POLICY,
    ),
    (SettingsTab::Memory, "settings.memory", theme::icon::MEMORY),
];

pub fn render(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let active = app.projects[index].settings_tab;
    let workflow_canvas_open =
        active == SettingsTab::Workflows && app.projects[index].screens.workflows.is_editing();

    let body = match active {
        SettingsTab::Agents => ui::agents::render(app, index, window, cx),
        SettingsTab::Workflows => ui::workflows::render(app, index, window, cx),
        SettingsTab::Policies => ui::policies::render(app, index, window, cx),
        SettingsTab::Memory => ui::memory::render(app, index, cx),
    };

    // Give the full vertical viewport to the interactive GPU workflow canvas editor.
    if workflow_canvas_open {
        return body;
    }

    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let project_name = app.projects[index].name();

    let nav_pills = h_flex()
        .items_center()
        .gap(px(4.0))
        .children(TABS.into_iter().map(|(stab, key, icon)| {
            let selected = active == stab;
            let r = root.clone();
            h_flex()
                .id(SharedString::from(format!("settings-subtab-{stab:?}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .gap(px(6.0))
                .items_center()
                .cursor_pointer()
                .bg(if selected {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if selected { s.active_row } else { s.hover }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(i) = app.entry_index(&r) {
                        app.projects[i].settings_tab = stab;
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(icon)
                        .xsmall()
                        .text_color(if selected { s.text } else { s.muted }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { s.text } else { s.secondary })
                        .child(locale.text(key).to_owned()),
                )
        }));

    v_flex()
        .size_full()
        .child(
            h_flex()
                .w_full()
                .h(px(48.0))
                .flex_shrink_0()
                .px(px(28.0))
                .border_b_1()
                .border_color(s.border)
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(nav_pills)
                .child(
                    div()
                        .text_xs()
                        .text_color(s.muted)
                        .truncate()
                        .child(format!(
                            "{} · {project_name}",
                            locale.text("nav.project_settings")
                        )),
                ),
        )
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}
