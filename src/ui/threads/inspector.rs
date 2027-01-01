//! Collapsible thread inspector.

use super::overview::render_thread_overview;
use super::subagents_inspector::render_subagents_inspector;
use super::*;
use crate::theme::px;

// ---- Collapsible Thread Inspector ------------------------------------------

pub(super) fn render_thread_inspector(
    app: &mut SaioApp,
    index: usize,
    thread: &Thread,
    items: &[ThreadItem],
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let changes_open = app.projects[index].screens.threads.changes.open;
    let threads = &app.projects[index].screens.threads;
    let run_id = threads
        .focused_run
        .clone()
        .filter(|id| threads.cached_runs.contains_key(id));
    let has_subagents = !threads.cached_subagent_order.is_empty();
    let active_subagents = threads
        .cached_subagents
        .values()
        .filter(|sub| sub.status.is_active())
        .count();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TabKind {
        Overview,
        Changes,
        Run,
        Subagents,
    }

    let mut tab_kinds = vec![TabKind::Overview, TabKind::Changes];
    let mut tabs = vec![
        UiTab::new().label(locale.text("threads.changes.overview").to_owned()),
        UiTab::new().label(locale.text("threads.changes.title").to_owned()),
    ];
    if run_id.is_some() {
        tab_kinds.push(TabKind::Run);
        tabs.push(UiTab::new().label(locale.text("threads.inspector.run").to_owned()));
    }
    if has_subagents {
        tab_kinds.push(TabKind::Subagents);
        let sub_label = if active_subagents > 0 {
            format!(
                "{} ({active_subagents})",
                locale.text("threads.inspector.subagents")
            )
        } else {
            locale.text("threads.inspector.subagents").to_owned()
        };
        tabs.push(UiTab::new().label(sub_label));
    }

    let active_tab = if changes_open {
        TabKind::Changes
    } else if threads.subagents_tab && has_subagents {
        TabKind::Subagents
    } else if threads.run_tab && run_id.is_some() {
        TabKind::Run
    } else {
        TabKind::Overview
    };
    let selected_index = tab_kinds.iter().position(|k| *k == active_tab).unwrap_or(0);
    let click_kinds = tab_kinds.clone();

    let tab_bar = TabBar::new("thread-inspector-tabs")
        .underline()
        .xsmall()
        .selected_index(selected_index)
        .children(tabs)
        .on_click(cx.listener(move |app, selected: &usize, _, cx| {
            if let Some(index) = app.entry_index(&root) {
                let kind = click_kinds
                    .get(*selected)
                    .copied()
                    .unwrap_or(TabKind::Overview);
                app.projects[index].screens.threads.run_tab = kind == TabKind::Run;
                app.projects[index].screens.threads.subagents_tab = kind == TabKind::Subagents;
                changes::select_tab(app, index, kind == TabKind::Changes, cx);
                cx.notify();
            }
        }));
    let body = match active_tab {
        TabKind::Changes => changes::render(app, index, thread, items, window, cx),
        TabKind::Subagents => render_subagents_inspector(app, index, thread, cx),
        TabKind::Run => {
            let run_id = run_id.unwrap();
            div()
                .debug_selector(|| "thread-inspector-run".into())
                .size_full()
                .children(runs::inspector(app, index, &run_id, cx))
                .into_any_element()
        }
        TabKind::Overview => {
            let profile = inputs::effective_chat_profile(
                &app.projects[index].screens.threads,
                &app.registry,
                Some(thread),
            );
            let policy = app.projects[index].screens.threads.cached_policy.clone();
            let linked_task = thread.task_id.as_deref().and_then(|tid| {
                app.projects[index]
                    .screens
                    .threads
                    .cached_tasks
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .find(|t| t.id == tid)
                    .cloned()
            });
            let all_skills = app.skills().unwrap_or_default();
            let all_instructions = app.instructions().unwrap_or_default();
            let skill_budget = app.skill_budget();
            let model_meta = app.projects[index]
                .screens
                .threads
                .cached_providers
                .as_deref()
                .and_then(|list| {
                    providers::find_model(list, &thread.provider_id, thread.effective_model())
                });
            render_thread_overview(
                thread,
                model_meta.as_ref(),
                profile.as_ref(),
                policy.as_ref(),
                linked_task.as_ref(),
                &all_skills,
                &all_instructions,
                &skill_budget,
                &app.projects[index].root,
                locale,
                cx,
            )
        }
    };
    v_flex()
        .size_full()
        .min_w_0()
        .bg(s.sidebar)
        .child(
            div()
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(12.0))
                .child(tab_bar),
        )
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}
