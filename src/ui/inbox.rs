//! Global Inbox: Antigravity-style cross-project view of pending approvals, agent questions,
//! interrupted sessions, and recent workflow runs across all open workspaces.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{AttentionItem, AttentionKind, Mode, SaioApp};
use crate::i18n::Locale;
use crate::model::{RunStatus, ThreadStatus};
use crate::theme::{self, Tone};
use crate::ui::{runs, threads};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Attention,
    Active,
    Recent,
}

impl Filter {
    pub const ALL: [Self; 4] = [Self::All, Self::Attention, Self::Active, Self::Recent];

    fn key(self) -> &'static str {
        match self {
            Self::All => "nav.inbox.filter.all",
            Self::Attention => "nav.inbox.filter.attention",
            Self::Active => "nav.inbox.filter.active",
            Self::Recent => "nav.inbox.filter.recent",
        }
    }
}

#[derive(Default)]
pub struct State {
    pub filter: Filter,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InboxRunRow {
    pub project_root: PathBuf,
    pub project_name: String,
    pub run_id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    pub created_at: String,
    pub cost_usd: f64,
    pub attention_count: usize,
}

/// Collects all pending attention items across open projects, newest first.
pub(crate) fn collect_attention(app: &SaioApp) -> Vec<AttentionItem> {
    let mut items: Vec<AttentionItem> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .flat_map(|e| e.attention_items.iter().cloned())
        .collect();
    items.sort_by(|a, b| b.at.cmp(&a.at));
    items
}

/// Collects recent runs across all open projects, filtered by `filter`, newest first.
pub(crate) fn collect_runs(app: &SaioApp, filter: Filter) -> Vec<InboxRunRow> {
    let mut rows: Vec<InboxRunRow> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .flat_map(|entry| {
            let root = entry.root.clone();
            let name = entry.name();
            entry.sidebar_runs.iter().map(move |r| InboxRunRow {
                project_root: root.clone(),
                project_name: name.clone(),
                run_id: r.id.clone(),
                task_title: r.task_title.clone(),
                workflow_name: r.workflow_name.clone(),
                status: r.status,
                created_at: r.created_at.clone(),
                cost_usd: r.cost_usd,
                attention_count: r.attention_count,
            })
        })
        .filter(|row| match filter {
            Filter::All | Filter::Recent => true,
            Filter::Attention => {
                row.attention_count > 0 || row.status == RunStatus::AwaitingApproval
            }
            Filter::Active => matches!(
                row.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::AwaitingApproval
            ),
        })
        .collect();
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    rows
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InboxThreadRow {
    pub project_root: PathBuf,
    pub project_name: String,
    pub thread_id: String,
    pub title: String,
    pub profile_name: String,
    pub status: ThreadStatus,
    pub updated_at: String,
    pub attention_count: usize,
}

/// Collects recent threads across all open projects, filtered by `filter`, newest first.
pub(crate) fn collect_threads(app: &SaioApp, filter: Filter) -> Vec<InboxThreadRow> {
    let mut rows: Vec<InboxThreadRow> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .flat_map(|entry| {
            let root = entry.root.clone();
            let name = entry.name();
            entry.sidebar_threads.iter().map(move |t| InboxThreadRow {
                project_root: root.clone(),
                project_name: name.clone(),
                thread_id: t.id.clone(),
                title: t.title.clone(),
                profile_name: t.profile_name.clone(),
                status: t.status,
                updated_at: t.updated_at.clone(),
                attention_count: t.attention_count,
            })
        })
        .filter(|row| match filter {
            Filter::All | Filter::Recent => true,
            Filter::Attention => {
                row.attention_count > 0 || row.status == ThreadStatus::AwaitingApproval
            }
            Filter::Active => row.status.is_active(),
        })
        .collect();
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    rows
}

fn attention_summary(locale: Locale, kind: &AttentionKind) -> String {
    match kind {
        AttentionKind::Approval { action, node_id } => {
            let key = format!("runs.approval.{}", action.key());
            let label = locale.text(&key);
            match node_id {
                Some(node) => locale.format(
                    "runs.approvals.for_node",
                    &[("action", label), ("node", node)],
                ),
                None => label.to_owned(),
            }
        }
        AttentionKind::Question { node_id, preview } => {
            let head = locale.format("nav.inbox.attention.question", &[("node", node_id)]);
            if preview.is_empty() {
                head
            } else {
                format!("{head} · {preview}")
            }
        }
        AttentionKind::InterruptedAgent { node_id } => {
            locale.format("nav.inbox.attention.interrupted", &[("node", node_id)])
        }
        AttentionKind::ThreadApproval { preview, .. } => {
            let head = locale.text("nav.inbox.attention.thread_approval");
            if preview.is_empty() {
                head.to_owned()
            } else {
                format!("{head} · {preview}")
            }
        }
    }
}

pub fn render(app: &SaioApp, cx: &mut Context<SaioApp>) -> AnyElement {
    let s = theme::surfaces(cx);
    let locale = app.locale;
    let filter = app.inbox.filter;
    let attention = collect_attention(app);
    let thread_rows = if filter == Filter::Attention {
        Vec::new()
    } else {
        collect_threads(app, filter)
    };
    let run_rows = if filter == Filter::Attention {
        Vec::new()
    } else {
        collect_runs(app, filter)
    };
    let (running, total_attention) = app.fleet_summary();
    let has_open_project = app
        .projects
        .iter()
        .any(|e| matches!(e.mode, Mode::Project(_)));
    let fallback_root = app
        .current()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .or_else(|| {
            app.projects
                .iter()
                .find(|e| matches!(e.mode, Mode::Project(_)))
        })
        .map(|e| e.root.clone());

    let summary_text = locale.format(
        "nav.inbox.summary",
        &[
            ("attention", &total_attention.to_string()),
            ("running", &running.to_string()),
        ],
    );

    let filter_bar = h_flex()
        .items_center()
        .gap(px(4.0))
        .children(Filter::ALL.into_iter().map(|f| {
            let active = filter == f;
            div()
                .id(SharedString::from(format!("inbox-filter-{f:?}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::WIDGET_RADIUS))
                .cursor_pointer()
                .bg(if active {
                    s.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .hover(|st| st.bg(if active { s.active_row } else { s.hover }))
                .text_xs()
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { s.text } else { s.secondary })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.inbox.filter = f;
                    cx.notify();
                }))
                .child(locale.text(f.key()).to_owned())
        }));

    let header = v_flex()
        .w_full()
        .gap(px(12.0))
        .child(
            h_flex()
                .w_full()
                .items_start()
                .justify_between()
                .gap(px(16.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(22.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(s.text)
                                .child(locale.text("nav.inbox").to_owned()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(s.muted)
                                .child(locale.text("nav.inbox.subtitle").to_owned()),
                        ),
                )
                .when(running > 0 || total_attention > 0, |row| {
                    row.child(theme::chip(summary_text, cx))
                }),
        )
        .child(filter_bar);

    let show_attention = matches!(filter, Filter::All | Filter::Attention) && !attention.is_empty();
    let show_threads = !thread_rows.is_empty() && filter != Filter::Attention;
    let show_runs = !run_rows.is_empty() && filter != Filter::Attention;

    let mut content = v_flex()
        .w_full()
        .max_w(px(860.0))
        .gap(px(24.0))
        .child(header);

    if show_attention {
        let warn = theme::tone_colors(Tone::Warning, cx);
        let mut list = v_flex().w_full().gap(px(8.0));
        for (idx, item) in attention.iter().enumerate() {
            let root = item.project_root.clone();
            let run_id = item.run_id.clone();
            let thread_target = match &item.kind {
                AttentionKind::ThreadApproval { thread_id, .. } => Some(thread_id.clone()),
                _ => None,
            };
            let reason = attention_summary(locale, &item.kind);
            list = list.child(
                h_flex()
                    .id(("inbox-attention", idx))
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .rounded(px(theme::CARD_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(warn.border)
                    .hover(|st| st.bg(s.hover))
                    .cursor_pointer()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(tid) = thread_target.clone() {
                            app.open_thread(root.clone(), tid, cx);
                        } else {
                            app.open_run(root.clone(), run_id.clone(), cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .pt(px(5.0))
                                    .child(theme::status_dot(Tone::Warning, cx)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(s.text)
                                                    .truncate()
                                                    .child(item.task_title.clone()),
                                            )
                                            .child(theme::chip(item.project_name.clone(), cx)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(s.secondary)
                                            .truncate()
                                            .child(reason),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(warn.fg)
                                    .child(locale.text("nav.inbox.review").to_owned()),
                            )
                            .child(
                                Icon::new(theme::icon::CHEVRON_RIGHT)
                                    .xsmall()
                                    .text_color(s.muted),
                            ),
                    ),
            );
        }

        content = content.child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(s.secondary)
                                .child(locale.text("nav.inbox.waiting").to_owned()),
                        )
                        .child(theme::tone_chip(
                            Tone::Warning,
                            attention.len().to_string(),
                            cx,
                        )),
                )
                .child(list),
        );
    }

    if show_threads {
        let mut rows = v_flex()
            .w_full()
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .overflow_hidden();

        for (idx, row) in thread_rows.iter().enumerate() {
            let root = row.project_root.clone();
            let tid = row.thread_id.clone();
            let tone = threads::thread_tone(row.status);
            let status_label = threads::status_label(locale, row.status);
            let title = if row.title.is_empty() {
                locale.text("threads.untitled").to_owned()
            } else {
                row.title.clone()
            };
            let meta = format!(
                "{} · {}",
                row.profile_name,
                runs::format_minute(&row.updated_at),
            );
            let indicator: AnyElement = if row.status == ThreadStatus::Running {
                Spinner::new().xsmall().into_any_element()
            } else {
                theme::status_dot(tone, cx).into_any_element()
            };

            rows = rows.child(
                h_flex()
                    .id(("inbox-thread", idx))
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .when(idx > 0, |el| el.border_t_1().border_color(s.border))
                    .hover(|st| st.bg(s.hover))
                    .cursor_pointer()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_thread(root.clone(), tid.clone(), cx);
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.0))
                            .child(indicator)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(s.text)
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .child(theme::chip(row.project_name.clone(), cx)),
                                    )
                                    .child(
                                        div().text_xs().text_color(s.muted).truncate().child(meta),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(theme::badge(tone, status_label, cx)),
                    ),
            );
        }

        content = content.child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.secondary)
                        .child(locale.text("nav.inbox.threads").to_owned()),
                )
                .child(rows),
        );
    }

    if show_runs {
        let mut rows = v_flex()
            .w_full()
            .rounded(px(theme::CARD_RADIUS))
            .bg(s.surface)
            .border_1()
            .border_color(s.border)
            .overflow_hidden();

        for (idx, row) in run_rows.iter().enumerate() {
            let root = row.project_root.clone();
            let run_id = row.run_id.clone();
            let tone = runs::run_tone(row.status);
            let status_label = runs::status_label(locale, row.status);
            let meta = format!(
                "{} · {} · {}",
                row.workflow_name,
                runs::format_money(row.cost_usd),
                runs::format_minute(&row.created_at),
            );

            let indicator: AnyElement = if row.status == RunStatus::Running {
                Spinner::new().xsmall().into_any_element()
            } else {
                theme::status_dot(tone, cx).into_any_element()
            };

            rows = rows.child(
                h_flex()
                    .id(("inbox-run", idx))
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .when(idx > 0, |el| el.border_t_1().border_color(s.border))
                    .hover(|st| st.bg(s.hover))
                    .cursor_pointer()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_run(root.clone(), run_id.clone(), cx);
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.0))
                            .child(indicator)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(s.text)
                                                    .truncate()
                                                    .child(row.task_title.clone()),
                                            )
                                            .child(theme::chip(row.project_name.clone(), cx)),
                                    )
                                    .child(
                                        div().text_xs().text_color(s.muted).truncate().child(meta),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(theme::badge(tone, status_label, cx)),
                    ),
            );
        }

        content = content.child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.secondary)
                        .child(locale.text("nav.inbox.activity").to_owned()),
                )
                .child(rows),
        );
    }

    if !show_attention && !show_threads && !show_runs {
        let cta: Option<AnyElement> = if let Some(root) = fallback_root {
            Some(
                Button::new("inbox-empty-new-thread")
                    .primary()
                    .small()
                    .icon(theme::icon::PLUS)
                    .label(locale.text("nav.new_thread").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_new_thread(root.clone(), cx);
                    }))
                    .into_any_element(),
            )
        } else if !has_open_project {
            Some(
                Button::new("inbox-empty-add-project")
                    .primary()
                    .small()
                    .icon(theme::icon::PLUS)
                    .label(locale.text("nav.add_project").to_owned())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.prompt_add_project(window, cx);
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };

        content = content.child(theme::empty_state(
            theme::icon::INBOX,
            locale.text("nav.inbox.empty_title").to_owned(),
            locale.text("nav.inbox.empty_body").to_owned(),
            cta,
            cx,
        ));
    }

    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .items_center()
        .px(px(32.0))
        .py(px(28.0))
        .child(content)
        .child(div().h(px(20.0)))
        .into_any_element()
}
