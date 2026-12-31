//! Global Inbox: Antigravity-style cross-project view of pending approvals, agent questions,
//! and recent workflow runs across all open workspaces.

use crate::theme::px;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{AttentionItem, AttentionKind, Mode, SaioApp};
use crate::i18n::Locale;
use crate::model::{RunStatus, ThreadStatus};
use crate::run::thread::ThreadCommand;
use crate::store::{SearchOptions, ThreadSearchFilter};
use crate::theme::{self, Tone};
use crate::ui::{runs, threads};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Attention,
    Active,
    Recent,
    Archived,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Attention,
        Self::Active,
        Self::Recent,
        Self::Archived,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::All => "nav.inbox.filter.all",
            Self::Attention => "nav.inbox.filter.attention",
            Self::Active => "nav.inbox.filter.active",
            Self::Recent => "nav.inbox.filter.recent",
            Self::Archived => "nav.inbox.filter.archived",
        }
    }
}

#[derive(Clone)]
struct InboxSearchCache {
    query: String,
    project_filter: Option<PathBuf>,
    filter: Filter,
    revision: u64,
    threads: Vec<InboxThreadRow>,
    runs: Vec<InboxRunRow>,
}

#[derive(Default)]
pub struct State {
    pub filter: Filter,
    pub query: String,
    pub project_filter: Option<PathBuf>,
    search_input: Option<(Entity<InputState>, Subscription)>,
    cached_search: Option<InboxSearchCache>,
}

impl State {
    pub fn invalidate_inputs(&mut self) {
        self.search_input = None;
        self.cached_search = None;
    }

    pub fn invalidate_cache(&mut self) {
        self.cached_search = None;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InboxRunRow {
    pub project_root: PathBuf,
    pub project_name: String,
    pub run_id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    pub blocked: bool,
    pub created_at: String,
    pub cost_usd: f64,
    pub cost_unreported: bool,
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
                blocked: r.blocked,
                created_at: r.created_at.clone(),
                cost_usd: r.cost_usd,
                cost_unreported: r.cost_unreported,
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
            Filter::Archived => false,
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
    pub archived: bool,
    pub updated_at: String,
    pub attention_count: usize,
    pub snippet: Option<String>,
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
            let source = if filter == Filter::Archived {
                &entry.sidebar_archived_threads
            } else {
                &entry.sidebar_threads
            };
            source.iter().map(move |t| InboxThreadRow {
                project_root: root.clone(),
                project_name: name.clone(),
                thread_id: t.id.clone(),
                title: t.title.clone(),
                profile_name: t.profile_name.clone(),
                status: t.status,
                archived: t.archived,
                updated_at: t.updated_at.clone(),
                attention_count: t.attention_count,
                snippet: None,
            })
        })
        .filter(|row| match filter {
            Filter::All | Filter::Recent => true,
            Filter::Attention => {
                row.attention_count > 0 || row.status == ThreadStatus::AwaitingApproval
            }
            Filter::Active => row.status.is_active(),
            Filter::Archived => row.archived,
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
        AttentionKind::BlockedStep { node_id } => {
            locale.format("nav.inbox.attention.blocked", &[("node", node_id)])
        }
        AttentionKind::ThreadApproval { preview, .. } => {
            let head = locale.text("nav.inbox.attention.thread_approval");
            if preview.is_empty() {
                head.to_owned()
            } else {
                format!("{head} · {preview}")
            }
        }
        AttentionKind::RunStartFailed { refusal, .. } => refusal.text(locale),
    }
}

fn ensure_search_input(
    app: &mut SaioApp,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Entity<InputState> {
    if let Some((input, _)) = &app.inbox.search_input {
        return input.clone();
    }
    let placeholder = app.locale.text("nav.inbox.search_placeholder").to_owned();
    let initial = app.inbox.query.clone();
    let input = cx.new(|cx| {
        let mut st = InputState::new(window, cx).placeholder(placeholder);
        if !initial.is_empty() {
            st.set_value(initial, window, cx);
        }
        st
    });
    let sub = cx.subscribe_in(
        &input,
        window,
        |app, input, event: &InputEvent, _window, cx| {
            if let InputEvent::Change = event {
                let q = input.read(cx).value().to_string();
                if app.inbox.query != q {
                    app.inbox.query = q;
                    app.inbox.cached_search = None;
                    cx.notify();
                }
            }
        },
    );
    app.inbox.search_input = Some((input.clone(), sub));
    input
}

fn collect_filtered_items(app: &mut SaioApp) -> (Vec<InboxThreadRow>, Vec<InboxRunRow>) {
    let filter = app.inbox.filter;
    let query = app.inbox.query.trim().to_owned();
    let project_filter = app.inbox.project_filter.clone();

    if query.is_empty() {
        let threads = if filter == Filter::Attention {
            Vec::new()
        } else {
            collect_threads(app, filter)
                .into_iter()
                .filter(|r| project_filter.as_ref().is_none_or(|p| p == &r.project_root))
                .collect()
        };
        let runs = if matches!(filter, Filter::Attention | Filter::Archived) {
            Vec::new()
        } else {
            collect_runs(app, filter)
                .into_iter()
                .filter(|r| project_filter.as_ref().is_none_or(|p| p == &r.project_root))
                .collect()
        };
        return (threads, runs);
    }

    let cache_valid = app.inbox.cached_search.as_ref().is_some_and(|c| {
        c.query == query
            && c.project_filter == project_filter
            && c.filter == filter
            && c.revision == app.search_revision
    });
    if !cache_valid {
        let thread_filter = match filter {
            Filter::All => ThreadSearchFilter::All,
            Filter::Recent => ThreadSearchFilter::ActiveOnly,
            Filter::Attention => ThreadSearchFilter::AttentionOnly,
            Filter::Active => ThreadSearchFilter::RunningOnly,
            Filter::Archived => ThreadSearchFilter::ArchivedOnly,
        };
        let opts = SearchOptions {
            thread_filter,
            include_messages: true,
            limit_per_kind: 25,
        };
        let mut threads = Vec::new();
        let mut runs = Vec::new();
        for entry in &app.projects {
            if project_filter.as_ref().is_some_and(|p| p != &entry.root) {
                continue;
            }
            let Mode::Project(ws) = &entry.mode else {
                continue;
            };
            let Ok(res) = ws.store.search_project(&query, &opts) else {
                continue;
            };
            let pname = entry.name();
            for th in res.threads {
                let attn = entry
                    .sidebar_threads
                    .iter()
                    .find(|t| t.id == th.id)
                    .map_or(0, |t| t.attention_count);
                let keep = match filter {
                    Filter::All | Filter::Recent => true,
                    Filter::Attention => {
                        !th.archived && (attn > 0 || th.status == ThreadStatus::AwaitingApproval)
                    }
                    Filter::Active => !th.archived && th.status.is_active(),
                    Filter::Archived => th.archived,
                };
                if keep {
                    threads.push(InboxThreadRow {
                        project_root: entry.root.clone(),
                        project_name: pname.clone(),
                        thread_id: th.id,
                        title: th.title,
                        profile_name: th.profile_name,
                        status: th.status,
                        archived: th.archived,
                        updated_at: th.updated_at,
                        attention_count: attn,
                        snippet: th.snippet,
                    });
                }
            }
            if !matches!(filter, Filter::Archived | Filter::Attention) {
                for r in res.runs {
                    let keep = match filter {
                        Filter::All | Filter::Recent => true,
                        Filter::Active => matches!(
                            r.status,
                            RunStatus::Queued | RunStatus::Running | RunStatus::AwaitingApproval
                        ),
                        Filter::Attention | Filter::Archived => false,
                    };
                    if keep {
                        runs.push(InboxRunRow {
                            project_root: entry.root.clone(),
                            project_name: pname.clone(),
                            run_id: r.id,
                            task_title: r.task_title,
                            workflow_name: r.workflow_name,
                            status: r.status,
                            blocked: r.blocked,
                            created_at: r.created_at,
                            cost_usd: r.cost_usd,
                            cost_unreported: r.cost_unreported,
                            attention_count: 0,
                        });
                    }
                }
            }
        }
        threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        runs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        app.inbox.cached_search = Some(InboxSearchCache {
            query,
            project_filter,
            filter,
            revision: app.search_revision,
            threads,
            runs,
        });
    }

    app.inbox
        .cached_search
        .as_ref()
        .map(|c| (c.threads.clone(), c.runs.clone()))
        .unwrap_or_default()
}

pub fn render(app: &mut SaioApp, window: &mut Window, cx: &mut Context<SaioApp>) -> AnyElement {
    let search_input = ensure_search_input(app, window, cx);
    let (thread_rows, run_rows) = collect_filtered_items(app);

    let s = theme::surfaces(cx);
    let locale = app.locale;
    let filter = app.inbox.filter;
    let query = app.inbox.query.trim().to_owned();
    let project_filter = app.inbox.project_filter.clone();
    let open_projects: Vec<(PathBuf, String)> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .map(|e| (e.root.clone(), e.name()))
        .collect();
    let attention: Vec<AttentionItem> = collect_attention(app)
        .into_iter()
        .filter(|item| {
            project_filter
                .as_ref()
                .is_none_or(|p| p == &item.project_root)
        })
        .filter(|item| {
            if query.is_empty() {
                return true;
            }
            let q = query.to_lowercase();
            item.task_title.to_lowercase().contains(&q)
                || item.project_name.to_lowercase().contains(&q)
        })
        .collect();
    let (running, total_attention) = app.fleet_summary();
    let has_open_project = !open_projects.is_empty();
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
                    app.inbox.cached_search = None;
                    cx.notify();
                }))
                .child(locale.text(f.key()).to_owned())
        }));

    let project_label = project_filter
        .as_ref()
        .and_then(|root| open_projects.iter().find(|(p, _)| p == root))
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| locale.text("nav.inbox.all_projects").to_owned());
    let app_handle = cx.entity().clone();
    let all_projects_label = locale.text("nav.inbox.all_projects").to_owned();
    let selected_proj = project_filter.clone();
    let project_picker = Button::new("inbox-project-filter")
        .secondary()
        .small()
        .icon(theme::icon::FOLDER)
        .label(project_label)
        .dropdown_menu(move |mut menu, _, _| {
            let h_all = app_handle.clone();
            menu = menu.item(
                PopupMenuItem::new(all_projects_label.clone())
                    .checked(selected_proj.is_none())
                    .on_click(move |_, _, cx| {
                        h_all.update(cx, |app, cx| {
                            app.inbox.project_filter = None;
                            app.inbox.cached_search = None;
                            cx.notify();
                        });
                    }),
            );
            for (root, name) in &open_projects {
                let h = app_handle.clone();
                let r = root.clone();
                let checked = selected_proj.as_ref() == Some(root);
                menu = menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                    move |_, _, cx| {
                        h.update(cx, |app, cx| {
                            app.inbox.project_filter = Some(r.clone());
                            app.inbox.cached_search = None;
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });

    let search_toolbar = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(filter_bar)
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .w(px(240.0))
                        .h(px(30.0))
                        .px(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded(px(theme::WIDGET_RADIUS))
                        .bg(s.surface)
                        .border_1()
                        .border_color(s.border)
                        .child(Icon::new(theme::icon::SEARCH).xsmall().text_color(s.muted))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&search_input)
                                    .xsmall()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                        )
                        .when(!query.is_empty(), |row| {
                            row.child(
                                Button::new("inbox-search-clear")
                                    .ghost()
                                    .xsmall()
                                    .icon(theme::icon::CLOSE)
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.inbox.query.clear();
                                        app.inbox.cached_search = None;
                                        if let Some((inp, _)) = &app.inbox.search_input {
                                            inp.update(cx, |st, cx| st.set_value("", window, cx));
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .when(has_open_project, |row| row.child(project_picker)),
        );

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
        .child(search_toolbar);

    let show_attention = matches!(filter, Filter::All | Filter::Attention) && !attention.is_empty();
    let show_threads = !thread_rows.is_empty() && filter != Filter::Attention;
    let show_runs = !run_rows.is_empty() && !matches!(filter, Filter::Attention | Filter::Archived);

    let mut content = v_flex()
        .w_full()
        .max_w(px(860.0))
        .gap(px(24.0))
        .child(header);

    if show_attention {
        let warn = theme::tone_colors(Tone::Warning, cx);
        let danger = theme::tone_colors(Tone::Danger, cx);
        let mut list = v_flex().w_full().gap(px(8.0));
        for (idx, item) in attention.iter().enumerate() {
            let root = item.project_root.clone();
            let run_id = item.run_id.clone();
            let thread_target = match &item.kind {
                AttentionKind::ThreadApproval { thread_id, .. } => Some(thread_id.clone()),
                _ => None,
            };
            let start_err_id = match &item.kind {
                AttentionKind::RunStartFailed { id, .. } => Some(*id),
                _ => None,
            };
            let is_error = start_err_id.is_some();
            let dot_tone = if is_error {
                Tone::Danger
            } else {
                Tone::Warning
            };
            let border_color = if is_error { danger.border } else { warn.border };
            let reason = attention_summary(locale, &item.kind);
            let root_for_dismiss = root.clone();
            let trailing: AnyElement = if let Some(err_id) = start_err_id {
                Button::new(("inbox-dismiss-start-err", err_id as usize))
                    .ghost()
                    .xsmall()
                    .label(locale.text("runs.dismiss").to_owned())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(i) = app.entry_index(&root_for_dismiss) {
                            app.projects[i].dismiss_start_error(err_id);
                            app.projects[i].refresh_summary(app.locale);
                            app.inbox.invalidate_cache();
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            } else {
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
                    )
                    .into_any_element()
            };
            let row = h_flex()
                .id(("inbox-attention", idx))
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .rounded(px(theme::CARD_RADIUS))
                .bg(s.surface)
                .border_1()
                .border_color(border_color)
                .when(!is_error, |el| {
                    el.hover(|st| st.bg(s.hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(tid) = thread_target.clone() {
                                app.open_thread(root.clone(), tid, cx);
                            } else {
                                app.open_run(root.clone(), run_id.clone(), cx);
                            }
                        }))
                })
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .gap(px(12.0))
                        .child(div().pt(px(5.0)).child(theme::status_dot(dot_tone, cx)))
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
                                        .text_color(if is_error { danger.fg } else { s.secondary })
                                        .when(!is_error, |d| d.truncate())
                                        .child(reason),
                                ),
                        ),
                )
                .child(trailing);
            list = list.child(row);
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
                                    )
                                    .when_some(row.snippet.clone(), |col, snippet| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(s.secondary)
                                                .truncate()
                                                .child(snippet),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(8.0))
                            .when(row.archived, |actions| {
                                let r_restore = row.project_root.clone();
                                let tid_restore = row.thread_id.clone();
                                actions.child(
                                    Button::new(("inbox-restore", idx))
                                        .secondary()
                                        .xsmall()
                                        .label(locale.text("nav.inbox.restore").to_owned())
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(i) = app.entry_index(&r_restore)
                                                && let Some(sup) = &app.projects[i].threads
                                            {
                                                sup.send(ThreadCommand::Unarchive {
                                                    thread_id: tid_restore.clone(),
                                                });
                                                app.toasts.push(
                                                    app.locale.text("nav.inbox.restored"),
                                                    Tone::Success,
                                                );
                                                app.schedule_poll_if_needed(cx);
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                            .child(theme::badge(tone, status_label, cx)),
                    ),
            );
        }

        let section_title = if filter == Filter::Archived {
            locale.text("nav.inbox.archived_threads").to_owned()
        } else {
            locale.text("nav.inbox.threads").to_owned()
        };
        content = content.child(
            v_flex()
                .w_full()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(s.secondary)
                        .child(section_title),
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
            let (tone, status_label) = runs::run_badge(locale, row.status, row.blocked);
            let meta = format!(
                "{} · {} · {}",
                row.workflow_name,
                runs::run_cost(locale, row.cost_usd, row.cost_unreported),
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

    let tasks: Vec<_> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .filter(|e| project_filter.as_ref().is_none_or(|p| p == &e.root))
        .flat_map(|e| {
            e.inbox_tasks
                .iter()
                .map(move |task| (e.root.clone(), e.name(), task.clone()))
        })
        .filter(|(_, project, task)| {
            let query = query.to_lowercase();
            query.is_empty()
                || project.to_lowercase().contains(&query)
                || task.title.to_lowercase().contains(&query)
                || task.description.to_lowercase().contains(&query)
        })
        .collect();
    let show_tasks = filter == Filter::All && !tasks.is_empty();
    if show_tasks {
        let mut list = v_flex().w_full().gap(px(6.0));
        for (idx, (root, project, task)) in tasks.into_iter().enumerate() {
            list = list.child(
                h_flex()
                    .id(("inbox-open-task", idx))
                    .debug_selector(move || format!("inbox-open-task-{idx}"))
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .rounded(px(theme::CARD_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border)
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(s.hover))
                    .child(
                        Icon::new(theme::icon::CHECK_CIRCLE)
                            .small()
                            .text_color(s.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(s.text)
                            .child(task.title.clone()),
                    )
                    .child(div().text_xs().text_color(s.muted).child(project))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_thread_from_task(root.clone(), task.clone(), cx)
                    })),
            );
        }
        content = content.child(
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.text)
                        .child(locale.text("nav.inbox.open_tasks").to_owned()),
                )
                .child(list),
        );
    }
    if !show_attention && !show_threads && !show_runs && !show_tasks {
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

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
