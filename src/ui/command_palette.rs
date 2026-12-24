//! Global Command Palette (`Ctrl+K` / `Cmd+K`) for rapid keyboard-first navigation,
//! project switching, live attention jumps, and workspace actions.

use crate::theme::px;
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::{AgentsHubTab, GlobalView, Mode, SaioApp, SettingsTab, Tab};
use crate::i18n::Locale;
use crate::project::ThemePreference;
use crate::store::{SearchOptions, ThreadSearchFilter};
use crate::theme::{self, Tone};
use crate::ui::app_settings::Section;
use crate::ui::threads;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteAction {
    JumpAttention(PathBuf),
    OpenInbox,
    OpenAgents,
    OpenRoles,
    NewRole,
    OpenWorkflows,
    OpenSkills,
    OpenInstructions,
    NewInstruction,
    OpenInstruction(String),
    NewSkill,
    ImportSkill,
    OpenSkill(String),
    OpenAppSettings(Section),
    GoTab(Tab, SettingsTab),
    OpenThread(PathBuf, String),
    OpenTask(PathBuf, String),
    OpenRun(PathBuf, String),
    SelectProject(PathBuf),
    OpenRecent(PathBuf),
    AddProject,
    NewTask,
    StartRun,
    NewAgent,
    NewWorkflow,
    ToggleSidebar,
    ToggleSidebarSearch,
    ToggleInspector,
    SetTheme(ThemePreference),
    SetLocale(Locale),
    CheckForUpdates,
    OpenReleaseNotes,
}

#[derive(Clone)]
pub struct PaletteItem {
    pub group: &'static str,
    pub label: String,
    pub detail: Option<String>,
    pub keywords: String,
    pub icon: IconName,
    pub shortcut: Option<&'static str>,
    pub active: bool,
    pub attention: bool,
    /// True for deep search hits already matched by `Store::search_project` (e.g. message body).
    pub pre_matched: bool,
    pub action: PaletteAction,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    input: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    cached_query: String,
    cached_revision: u64,
    cached_locale: Option<Locale>,
    cached_search_items: Vec<PaletteItem>,
}

impl State {
    pub fn open(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<SaioApp>) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        let placeholder = locale.text("nav.palette.placeholder").to_owned();
        if let Some(input) = &self.input {
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let sub = cx.subscribe_in(
                &input,
                window,
                |app, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let q = input.read(cx).value().to_string();
                        app.palette.query = q;
                        app.palette.selected = 0;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        app.palette_confirm(window, cx);
                    }
                    _ => {}
                },
            );
            input.update(cx, |state, cx| state.focus(window, cx));
            self.input = Some(input);
            self.subscription = Some(sub);
        }
        cx.notify();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.selected = 0;
        self.cached_query.clear();
        self.cached_search_items.clear();
    }

    /// Drops the cached `InputState` so the next open picks up an updated locale placeholder.
    pub fn invalidate_input(&mut self) {
        self.close();
        self.input = None;
        self.subscription = None;
        self.cached_locale = None;
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<SaioApp>) {
        if let Some(input) = &self.input {
            input.update(cx, |state, cx| {
                if !state.focus_handle(cx).is_focused(window) {
                    state.focus(window, cx);
                }
            });
        }
    }

    pub fn move_selection(&mut self, delta: isize, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(count - 1) as isize;
        self.selected = (current + delta).rem_euclid(count as isize) as usize;
    }
}

/// Builds the full unfiltered list of commands available for the current application state.
pub fn build_items(app: &SaioApp) -> Vec<PaletteItem> {
    let locale = app.locale();
    let t = |key| locale.text(key).to_owned();
    let mut items = Vec::new();

    // 1. Live attention jumps (approvals / questions across open projects).
    for entry in &app.projects {
        if entry.attention_count > 0 {
            items.push(PaletteItem {
                group: "nav.palette.group.attention",
                label: locale.format("nav.palette.open_attention", &[("name", &entry.name())]),
                detail: Some(entry.root.display().to_string()),
                keywords: format!("approval question attention run {}", entry.name()),
                icon: theme::icon::BELL,
                shortcut: None,
                active: false,
                attention: true,
                pre_matched: false,
                action: PaletteAction::JumpAttention(entry.root.clone()),
            });
        }
    }

    // 2. Navigation (global Inbox + active project views).
    let (_, total_attention) = app.fleet_summary();
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("nav.palette.open_inbox"),
        detail: None,
        keywords: format!("{} inbox notifications approvals activity", t("nav.inbox")),
        icon: theme::icon::INBOX,
        shortcut: None,
        active: app.global_view == GlobalView::Inbox,
        attention: total_attention > 0,
        pre_matched: false,
        action: PaletteAction::OpenInbox,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("nav.agents"),
        detail: None,
        keywords: format!(
            "{} agents profiles models roles skills instructions",
            t("nav.agents")
        ),
        icon: theme::icon::ROBOT,
        shortcut: None,
        active: app.global_view == GlobalView::AgentsHub
            && app.agents_hub_tab == AgentsHubTab::Agents,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenAgents,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("agents_hub.tab.roles"),
        detail: Some(t("nav.agents")),
        keywords: format!("{} roles agents", t("agents_hub.tab.roles")),
        icon: theme::icon::ROLES,
        shortcut: None,
        active: app.global_view == GlobalView::AgentsHub
            && app.agents_hub_tab == AgentsHubTab::Roles,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenRoles,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("nav.workflows"),
        detail: None,
        keywords: format!("{} workflows graph canvas flow", t("nav.workflows")),
        icon: theme::icon::WORKFLOW,
        shortcut: None,
        active: app.global_view == GlobalView::Workflows,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenWorkflows,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("nav.skills"),
        detail: Some(t("nav.agents")),
        keywords: format!(
            "{} skills global prompts tokens instructions",
            t("nav.skills")
        ),
        icon: theme::icon::SKILLS,
        shortcut: None,
        active: app.global_view == GlobalView::AgentsHub
            && app.agents_hub_tab == AgentsHubTab::Skills,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenSkills,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.palette.new_agent"),
        detail: Some(t("nav.agents")),
        keywords: "agent profile create new".into(),
        icon: theme::icon::ROBOT,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::NewAgent,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("roles.new"),
        detail: Some(t("nav.agents")),
        keywords: format!("{} role create new", t("roles.new")),
        icon: theme::icon::ROLES,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::NewRole,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.palette.new_workflow"),
        detail: Some(t("nav.workflows")),
        keywords: "workflow graph create new".into(),
        icon: theme::icon::WORKFLOW,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::NewWorkflow,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("skills.new"),
        detail: Some(t("nav.skills")),
        keywords: format!("{} {} skill create new", t("skills.new"), t("nav.skills")),
        icon: theme::icon::PLUS,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::NewSkill,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("skills.import"),
        detail: Some(t("nav.skills")),
        keywords: format!("{} skill markdown import md", t("skills.import")),
        icon: theme::icon::FOLDER_OPEN,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::ImportSkill,
    });
    for (label, action) in [
        ("instructions.title", PaletteAction::OpenInstructions),
        ("instructions.new", PaletteAction::NewInstruction),
    ] {
        items.push(PaletteItem {
            group: "nav.palette.group.actions",
            label: t(label),
            detail: None,
            keywords: format!("{} instructions custom rules agents", t(label)),
            icon: theme::icon::SKILLS,
            shortcut: None,
            active: false,
            attention: false,
            pre_matched: false,
            action,
        });
    }
    if let Ok(list) = app.instructions() {
        for item in list {
            items.push(PaletteItem {
                group: "instructions.palette_group",
                label: item.name.clone(),
                detail: Some(item.description),
                keywords: format!("{} instructions", item.name),
                icon: theme::icon::SKILLS,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::OpenInstruction(item.id),
            });
        }
    }
    if let Ok(skill_list) = app.skills() {
        for sk in skill_list {
            let stats = crate::skills::stats_for_skill(&sk);
            let tok = format!("{} tok", crate::skills::format_tokens(stats.total_tokens));
            items.push(PaletteItem {
                group: "nav.palette.group.skills",
                label: sk.name.clone(),
                detail: Some(tok),
                keywords: format!(
                    "skill {} {} {} {}",
                    sk.name,
                    sk.description,
                    sk.category,
                    sk.tags.join(" ")
                ),
                icon: theme::icon::SKILLS,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::OpenSkill(sk.id),
            });
        }
    }
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("nav.settings"),
        detail: None,
        keywords: format!(
            "{} {} {} {} {} app preferences appearance theme language providers claude codex antigravity agy",
            t("nav.settings"),
            t("app_settings.appearance"),
            t("settings.providers"),
            t("header.theme"),
            t("header.language"),
        ),
        icon: theme::icon::SETTINGS,
        shortcut: None,
        active: app.global_view == GlobalView::Settings
            && app.app_settings_section == Section::Appearance,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenAppSettings(Section::Appearance),
    });
    for (section, icon, keywords) in [
        (
            Section::Conversations,
            theme::icon::ROBOT,
            "chat message limits",
        ),
        (
            Section::Providers,
            theme::icon::PROVIDER,
            "providers claude codex antigravity agy",
        ),
        (
            Section::Updates,
            theme::icon::REFRESH,
            "updates auto update",
        ),
    ] {
        let label = t(section.title_key());
        let settings = t("nav.settings");
        items.push(PaletteItem {
            group: "nav.palette.group.navigation",
            keywords: format!("{label} {settings} {keywords}"),
            label,
            detail: Some(settings),
            icon,
            shortcut: None,
            active: app.global_view == GlobalView::Settings && app.app_settings_section == section,
            attention: false,
            pre_matched: false,
            action: PaletteAction::OpenAppSettings(section),
        });
    }
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("update.check_now"),
        detail: Some(t("app_settings.updates")),
        keywords: format!(
            "{} {} update upgrade version release check",
            t("update.check_now"),
            t("app_settings.updates"),
        ),
        icon: theme::icon::REFRESH,
        shortcut: None,
        active: false,
        attention: app.update_state.shows_titlebar_button(),
        pre_matched: false,
        action: PaletteAction::CheckForUpdates,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.navigation",
        label: t("update.release_notes"),
        detail: Some(t("app_settings.updates")),
        keywords: format!(
            "{} {} patch notes changelog release version",
            t("update.release_notes"),
            t("app_settings.updates"),
        ),
        icon: theme::icon::INFO,
        shortcut: None,
        active: app.global_view == GlobalView::ReleaseNotes,
        attention: false,
        pre_matched: false,
        action: PaletteAction::OpenReleaseNotes,
    });

    let current_project = app
        .current()
        .filter(|entry| matches!(entry.mode, Mode::Project(_)));
    if let Some(entry) = current_project {
        for (tab, stab, key, icon, kw) in [
            (
                Tab::Threads,
                SettingsTab::Policies,
                "nav.palette.new_thread",
                theme::icon::PLUS,
                "chat thread conversation home start composer new run",
            ),
            (
                Tab::Tasks,
                SettingsTab::Policies,
                "nav.tasks",
                theme::icon::CHECK_CIRCLE,
                "board kanban",
            ),
            (
                Tab::Runs,
                SettingsTab::Policies,
                "runs.title",
                theme::icon::PLAY,
                "triggers task automation runs",
            ),
            (
                Tab::Settings,
                SettingsTab::Policies,
                "settings.policies",
                theme::icon::POLICY,
                "budget tools limits",
            ),
            (
                Tab::Settings,
                SettingsTab::Memory,
                "settings.memory",
                theme::icon::MEMORY,
                "project memory notes",
            ),
        ] {
            let active = app.global_view == GlobalView::Project
                && entry.tab == tab
                && (tab != Tab::Settings || entry.settings_tab == stab);
            items.push(PaletteItem {
                group: "nav.palette.group.navigation",
                label: t(key),
                detail: None,
                keywords: format!("{} {kw}", t(key)),
                icon,
                shortcut: None,
                active,
                attention: false,
                pre_matched: false,
                action: PaletteAction::GoTab(tab, stab),
            });
        }
    }

    // 3. Actions.
    if current_project.is_some() {
        items.push(PaletteItem {
            group: "nav.palette.group.actions",
            label: t("nav.palette.new_task"),
            detail: None,
            keywords: "create task issue".into(),
            icon: theme::icon::PLUS,
            shortcut: None,
            active: false,
            attention: false,
            pre_matched: false,
            action: PaletteAction::NewTask,
        });
        items.push(PaletteItem {
            group: "nav.palette.group.actions",
            label: t("nav.palette.start_run"),
            detail: None,
            keywords: "run workflow execute start".into(),
            icon: theme::icon::PLAY,
            shortcut: None,
            active: false,
            attention: false,
            pre_matched: false,
            action: PaletteAction::StartRun,
        });
    }
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.add_project"),
        detail: None,
        keywords: "open folder workspace add".into(),
        icon: theme::icon::FOLDER_OPEN,
        shortcut: None,
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::AddProject,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.palette.toggle_sidebar"),
        detail: None,
        keywords: "sidebar rail collapse expand".into(),
        icon: theme::icon::SIDEBAR_CLOSE,
        shortcut: Some(crate::app::SIDEBAR_SHORTCUT),
        active: false,
        attention: false,
        pre_matched: false,
        action: PaletteAction::ToggleSidebar,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.palette.toggle_sidebar_search"),
        detail: None,
        keywords: "search filter sidebar recents conversations history".into(),
        icon: theme::icon::SEARCH,
        shortcut: Some(if cfg!(target_os = "macos") {
            "⌘⇧F"
        } else {
            "Ctrl+Shift+F"
        }),
        active: app.sidebar_search_open,
        attention: false,
        pre_matched: false,
        action: PaletteAction::ToggleSidebarSearch,
    });
    items.push(PaletteItem {
        group: "nav.palette.group.actions",
        label: t("nav.palette.toggle_inspector"),
        detail: None,
        keywords: "inspector right panel steps log events".into(),
        icon: theme::icon::INSPECTOR_CLOSE,
        shortcut: Some(if cfg!(target_os = "macos") {
            "⌘\\"
        } else {
            "Ctrl+\\"
        }),
        active: app.inspector_open,
        attention: false,
        pre_matched: false,
        action: PaletteAction::ToggleInspector,
    });

    // 4. Open projects & recent closed projects.
    for entry in &app.projects {
        if matches!(entry.mode, Mode::Closing(_)) {
            continue;
        }
        let selected = app.selected.as_ref() == Some(&entry.root);
        items.push(PaletteItem {
            group: "nav.palette.group.projects",
            label: entry.name(),
            detail: Some(entry.root.display().to_string()),
            keywords: format!("project switch {}", entry.root.display()),
            icon: theme::icon::FOLDER,
            shortcut: None,
            active: selected,
            attention: entry.attention_count > 0,
            pre_matched: false,
            action: PaletteAction::SelectProject(entry.root.clone()),
        });
    }
    for recent in app.valid_recents() {
        let path = PathBuf::from(&recent.path);
        if app.entry(&path).is_some() {
            continue;
        }
        items.push(PaletteItem {
            group: "nav.palette.group.projects",
            label: recent.name.clone(),
            detail: Some(recent.path.clone()),
            keywords: format!("recent project open {}", recent.path),
            icon: theme::icon::FOLDER_OPEN,
            shortcut: None,
            active: false,
            attention: false,
            pre_matched: false,
            action: PaletteAction::OpenRecent(path),
        });
    }

    // 5. Recent conversations (when no search query is active; live queries use deep SQLite search).
    let mut recent_threads: Vec<(PathBuf, String, &crate::app::SidebarThread)> = app
        .projects
        .iter()
        .filter(|e| matches!(e.mode, Mode::Project(_)))
        .flat_map(|e| {
            let root = e.root.clone();
            let pname = e.name();
            e.sidebar_threads
                .iter()
                .map(move |th| (root.clone(), pname.clone(), th))
        })
        .collect();
    recent_threads.sort_by(|a, b| b.2.updated_at.cmp(&a.2.updated_at));
    for (root, pname, th) in recent_threads.into_iter().take(5) {
        let label = if th.title.is_empty() {
            t("threads.untitled")
        } else {
            th.title.clone()
        };
        let status = threads::status_label(locale, th.status);
        items.push(PaletteItem {
            group: "nav.palette.group.conversations",
            label,
            detail: Some(format!("{pname} · {status}")),
            keywords: format!("conversation thread chat {pname} {}", th.profile_name),
            icon: theme::icon::ROBOT,
            shortcut: None,
            active: false,
            attention: th.attention_count > 0,
            pre_matched: false,
            action: PaletteAction::OpenThread(root, th.id.clone()),
        });
    }

    // 6. Appearance & language preferences.
    let current_theme = app.registry.theme;
    for (pref, icon) in [
        (ThemePreference::System, theme::icon::PALETTE),
        (ThemePreference::Dark, theme::icon::MOON),
        (ThemePreference::Light, theme::icon::SUN),
    ] {
        let label = format!(
            "{}: {}",
            locale.text("header.theme"),
            locale.text(&format!("header.theme.{}", pref.key()))
        );
        items.push(PaletteItem {
            group: "nav.palette.group.preferences",
            label,
            detail: None,
            keywords: format!("theme appearance dark light system {}", pref.key()),
            icon,
            shortcut: None,
            active: current_theme == pref,
            attention: false,
            pre_matched: false,
            action: PaletteAction::SetTheme(pref),
        });
    }
    for loc in Locale::ALL {
        items.push(PaletteItem {
            group: "nav.palette.group.preferences",
            label: format!("{}: {}", locale.text("header.language"), loc.label()),
            detail: None,
            keywords: format!("language locale {} {}", loc.code(), loc.label()),
            icon: theme::icon::GLOBE,
            shortcut: None,
            active: locale == loc,
            attention: false,
            pre_matched: false,
            action: PaletteAction::SetLocale(loc),
        });
    }

    items
}

/// Resolves filtered command items plus cached cross-project SQLite search hits for conversations,
/// tasks, and runs.
pub fn resolve_items(app: &mut SaioApp) -> Vec<PaletteItem> {
    let query = app.palette.query.trim().to_owned();
    let base = filter_items(build_items(app), &query);
    if query.is_empty() {
        return base;
    }

    let locale = app.locale();
    let cache_valid = app.palette.cached_query == query
        && app.palette.cached_revision == app.search_revision
        && app.palette.cached_locale == Some(locale);
    if !cache_valid {
        let opts = SearchOptions {
            thread_filter: ThreadSearchFilter::All,
            include_messages: true,
            limit_per_kind: 8,
        };
        let mut thread_hits = Vec::new();
        let mut task_hits = Vec::new();
        let mut run_hits = Vec::new();

        for entry in &app.projects {
            let Mode::Project(ws) = &entry.mode else {
                continue;
            };
            let Ok(res) = ws.store.search_project(&query, &opts) else {
                continue;
            };
            let pname = entry.name();
            let root = entry.root.clone();

            for th in res.threads {
                let label = if th.title.is_empty() {
                    locale.text("threads.untitled").to_owned()
                } else {
                    th.title
                };
                let status = threads::status_label(locale, th.status);
                let mut detail = format!("{pname} · {status}");
                if let Some(snippet) = th.snippet {
                    detail.push_str(" · ");
                    detail.push_str(&snippet);
                }
                thread_hits.push((
                    th.updated_at,
                    PaletteItem {
                        group: "nav.palette.group.conversations",
                        label,
                        detail: Some(detail),
                        keywords: String::new(),
                        icon: theme::icon::ROBOT,
                        shortcut: None,
                        active: false,
                        attention: th.status == crate::model::ThreadStatus::AwaitingApproval,
                        pre_matched: true,
                        action: PaletteAction::OpenThread(root.clone(), th.id),
                    },
                ));
            }
            for task in res.tasks {
                let status = locale
                    .text(&format!("tasks.status.{}", task.status.key()))
                    .to_owned();
                let mut detail = format!("{pname} · {status}");
                if let Some(snippet) = task.snippet {
                    detail.push_str(" · ");
                    detail.push_str(&snippet);
                }
                task_hits.push((
                    task.updated_at,
                    PaletteItem {
                        group: "nav.palette.group.tasks",
                        label: task.title,
                        detail: Some(detail),
                        keywords: String::new(),
                        icon: theme::icon::CHECK_CIRCLE,
                        shortcut: None,
                        active: false,
                        attention: false,
                        pre_matched: true,
                        action: PaletteAction::OpenTask(root.clone(), task.id),
                    },
                ));
            }
            for run in res.runs {
                let (_, status) = crate::ui::runs::run_badge(locale, run.status, run.blocked);
                run_hits.push((
                    run.created_at,
                    PaletteItem {
                        group: "nav.palette.group.runs",
                        label: format!("{} · {}", run.task_title, run.workflow_name),
                        detail: Some(format!("{pname} · {status}")),
                        keywords: String::new(),
                        icon: theme::icon::PLAY,
                        shortcut: None,
                        active: false,
                        attention: run.status == crate::model::RunStatus::AwaitingApproval,
                        pre_matched: true,
                        action: PaletteAction::OpenRun(root.clone(), run.id),
                    },
                ));
            }
        }

        thread_hits.sort_by(|a, b| b.0.cmp(&a.0));
        task_hits.sort_by(|a, b| b.0.cmp(&a.0));
        run_hits.sort_by(|a, b| b.0.cmp(&a.0));

        let mut search_items = Vec::new();
        search_items.extend(thread_hits.into_iter().take(12).map(|(_, i)| i));
        search_items.extend(task_hits.into_iter().take(8).map(|(_, i)| i));
        search_items.extend(run_hits.into_iter().take(8).map(|(_, i)| i));

        app.palette.cached_query = query;
        app.palette.cached_revision = app.search_revision;
        app.palette.cached_locale = Some(locale);
        app.palette.cached_search_items = search_items;
    }

    // Deduplicate recent conversations that also appear in deep search hits.
    let mut out: Vec<PaletteItem> = base
        .into_iter()
        .filter(|i| i.group != "nav.palette.group.conversations")
        .collect();
    out.extend(app.palette.cached_search_items.iter().cloned());
    out
}

/// Lowercases and folds common Latin diacritics so queries like `aparencia` or `configuracoes`
/// match localized labels (`Aparência`, `Configurações`) naturally in `pt-BR` and `es`.
fn fold_search_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.to_lowercase().chars() {
        let mapped = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        };
        out.push(mapped);
    }
    out
}

/// Filters `items` case- and accent-insensitively across label, detail and keywords (all
/// whitespace terms must match).
pub fn filter_items(items: Vec<PaletteItem>, query: &str) -> Vec<PaletteItem> {
    let folded = fold_search_text(query);
    let terms: Vec<&str> = folded
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .collect();
    if terms.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|item| {
            if item.pre_matched {
                return true;
            }
            let haystack = fold_search_text(&format!(
                "{} {} {}",
                item.label,
                item.detail.as_deref().unwrap_or_default(),
                item.keywords,
            ));
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

/// Renders the centered Command Palette overlay when open.
pub fn render(
    app: &mut SaioApp,
    _window: &mut Window,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    if !app.palette.open {
        return None;
    }
    let input = app.palette.input.clone()?;
    let s = theme::surfaces(cx);
    let locale = app.locale();
    let items = resolve_items(app);
    let selected = if items.is_empty() {
        0
    } else {
        app.palette.selected.min(items.len() - 1)
    };

    let mut list = v_flex().w_full().py(px(6.0));
    if items.is_empty() {
        list = list.child(
            div()
                .w_full()
                .py(px(28.0))
                .text_center()
                .text_sm()
                .text_color(s.muted)
                .child(locale.text("nav.palette.empty").to_owned()),
        );
    } else {
        let mut last_group: Option<&'static str> = None;
        for (idx, item) in items.into_iter().enumerate() {
            if last_group != Some(item.group) {
                last_group = Some(item.group);
                list = list.child(
                    div()
                        .px(px(14.0))
                        .pt(px(if idx == 0 { 4.0 } else { 10.0 }))
                        .pb(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(s.muted)
                        .child(locale.text(item.group).to_owned()),
                );
            }
            let is_selected = idx == selected;
            let action = item.action.clone();
            let row_bg = if is_selected {
                s.active_row
            } else {
                hsla(0.0, 0.0, 0.0, 0.0)
            };
            let icon_color = if item.attention {
                theme::tone_colors(Tone::Warning, cx).fg
            } else if is_selected {
                s.text
            } else {
                s.muted
            };

            list = list.child(
                div()
                    .id(("palette-item", idx))
                    .mx(px(6.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(row_bg)
                    .hover(|style| style.bg(s.hover))
                    .cursor_pointer()
                    .on_mouse_move(cx.listener(move |app, _, _, cx| {
                        if app.palette.selected != idx {
                            app.palette.selected = idx;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.execute_palette_action(action.clone(), window, cx);
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(Icon::new(item.icon).small().text_color(icon_color))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(if is_selected {
                                                        FontWeight::MEDIUM
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(s.text)
                                                    .truncate()
                                                    .child(item.label),
                                            )
                                            .when_some(item.detail, |col, detail| {
                                                col.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(s.muted)
                                                        .truncate()
                                                        .child(detail),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_shrink_0()
                                    .when(item.active, |row| {
                                        row.child(
                                            Icon::new(theme::icon::CHECK)
                                                .xsmall()
                                                .text_color(s.accent),
                                        )
                                    })
                                    .when_some(item.shortcut, |row, key| {
                                        row.child(Kbd::label(key))
                                    }),
                            ),
                    ),
            );
        }
    }

    let overlay_bg = cx.theme().overlay;

    Some(
        div()
            .id("command-palette-backdrop")
            .debug_selector(|| "command-palette-backdrop".into())
            .occlude()
            .absolute()
            .inset_0()
            .bg(overlay_bg)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(88.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| {
                    app.close_palette(window, cx);
                }),
            )
            .capture_action(cx.listener(|app, _: &MoveDown, _, cx| {
                let count = resolve_items(app).len();
                app.palette.move_selection(1, count);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|app, _: &MoveUp, _, cx| {
                let count = resolve_items(app).len();
                app.palette.move_selection(-1, count);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                let count = resolve_items(app).len();
                match event.keystroke.key.as_str() {
                    "down" => {
                        app.palette.move_selection(1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "up" => {
                        app.palette.move_selection(-1, count);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "enter" => {
                        app.palette_confirm(window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(
                v_flex()
                    .id("command-palette-card")
                    .debug_selector(|| "command-palette-card".into())
                    .w(px(560.0))
                    .max_w(px(620.0))
                    .rounded(px(theme::MODAL_RADIUS))
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border_strong)
                    .shadow_xl()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, _, window, cx| {
                            app.palette.focus_input(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(s.border)
                            .child(Icon::new(theme::icon::SEARCH).small().text_color(s.muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&input).appearance(false).bordered(false)),
                            )
                            .child(Kbd::label("Esc")),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_h(px(380.0))
                            .overflow_y_scrollbar()
                            .child(list),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn filtering_matches_all_terms_case_insensitively() {
        let items = vec![
            PaletteItem {
                group: "nav.palette.group.navigation",
                label: "Tasks".into(),
                detail: None,
                keywords: "kanban board".into(),
                icon: theme::icon::CHECK_CIRCLE,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::GoTab(Tab::Tasks, SettingsTab::Policies),
            },
            PaletteItem {
                group: "nav.palette.group.preferences",
                label: "Theme: Dark".into(),
                detail: None,
                keywords: "appearance dark".into(),
                icon: theme::icon::MOON,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::SetTheme(ThemePreference::Dark),
            },
        ];
        assert_eq!(filter_items(items.clone(), "").len(), 2);
        let dark = filter_items(items.clone(), "THEM dar");
        assert_eq!(dark.len(), 1);
        assert_eq!(
            dark[0].action,
            PaletteAction::SetTheme(ThemePreference::Dark)
        );
        assert!(filter_items(items, "nonexistent").is_empty());

        let pt_items = vec![
            PaletteItem {
                group: "nav.palette.group.navigation",
                label: "Provedores".into(),
                detail: Some("Configurações".into()),
                keywords: "Provedores Configurações providers claude codex antigravity agy".into(),
                icon: theme::icon::PROVIDER,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::OpenAppSettings(Section::Appearance),
            },
            PaletteItem {
                group: "nav.palette.group.navigation",
                label: "Configurações".into(),
                detail: None,
                keywords: "Configurações Aparência Provedores".into(),
                icon: theme::icon::SETTINGS,
                shortcut: None,
                active: false,
                attention: false,
                pre_matched: false,
                action: PaletteAction::OpenAppSettings(Section::Appearance),
            },
        ];
        assert_eq!(filter_items(pt_items.clone(), "provedores").len(), 2);
        assert_eq!(filter_items(pt_items.clone(), "configuracoes").len(), 2);
        assert_eq!(filter_items(pt_items, "aparencia").len(), 1);
    }
}
