//! Unified global Agents hub: a calm top sub-navigation strip hosting Agents,
//! Roles, Skills and Instructions so the sidebar stays focused.

use crate::theme::px;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;

use crate::app::{AgentsHubTab, SaioApp};
use crate::theme;
use crate::ui;

const TABS: [(AgentsHubTab, &str, gpui_kit::component::IconName); 4] = [
    (
        AgentsHubTab::Agents,
        "agents_hub.tab.agents",
        theme::icon::ROBOT,
    ),
    (
        AgentsHubTab::Roles,
        "agents_hub.tab.roles",
        theme::icon::ROLES,
    ),
    (
        AgentsHubTab::Skills,
        "agents_hub.tab.skills",
        theme::icon::SKILLS,
    ),
    (
        AgentsHubTab::Instructions,
        "agents_hub.tab.instructions",
        theme::icon::MEMORY,
    ),
];

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let active = app.agents_hub_tab;
    let body = match active {
        AgentsHubTab::Agents => ui::agents::render(app, window, cx),
        AgentsHubTab::Roles => ui::roles::render(app, window, cx),
        AgentsHubTab::Skills => ui::skills::render(app, window, cx),
        AgentsHubTab::Instructions => ui::instructions::render(app, window, cx),
    };

    let s = theme::surfaces(cx);
    let locale = app.locale;

    let nav_pills = h_flex()
        .items_center()
        .gap(px(4.0))
        .children(TABS.into_iter().map(|(tab, key, icon)| {
            let selected = active == tab;
            let id = format!("agents-hub-tab-{tab:?}");
            h_flex()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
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
                    app.agents_hub_tab = tab;
                    cx.notify();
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
                        .child(locale.text("nav.agents").to_owned()),
                ),
        )
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}
