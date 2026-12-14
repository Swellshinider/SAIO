use super::*;

impl SaioApp {
    /// Triggers the OS native directory picker without blocking the UI.
    ///
    /// On Windows, runs `IFileOpenDialog` on a dedicated STA thread without cross-thread
    /// owner attachment and delivers the selected path before releasing COM objects and
    /// calling `CoUninitialize()`, avoiding multi-second Windows Shell teardown stalls.
    pub(crate) fn prompt_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_active() || self.picking_folder {
            return;
        }
        let prompt = self.locale.text("nav.choose_folder").to_owned();
        self.picking_folder = true;

        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = pick_folder_windows(prompt, self.wake.clone()) {
                self.folder_pick = Some(rx);
                self.schedule_poll_if_needed(cx);
            } else {
                self.picking_folder = false;
            }
            cx.notify();
        }

        #[cfg(any(not(target_os = "windows"), test))]
        {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(prompt.into()),
            });
            cx.spawn_in(window, async move |weak, cx| {
                let picked = receiver
                    .await
                    .ok()
                    .and_then(|res| res.ok())
                    .flatten()
                    .and_then(|paths| paths.into_iter().next());
                let _ = weak.update(cx, |app, cx| {
                    app.picking_folder = false;
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.start_open_project(path, cx);
                    } else {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.palette.invalidate_input();
        self.sidebar_search_input = None;
        self.inbox.invalidate_inputs();
        self.instructions_ui.invalidate_inputs();
        for entry in &mut self.projects {
            entry.screens.threads.invalidate_inputs();
            entry.refresh_summary(locale);
            entry.screens.runs.invalidate_inputs();
        }
        self.bump_search_revision();
        self.registry.locale = Some(locale.code().to_owned());
        self.registry.save();
    }

    pub(crate) fn set_theme(
        &mut self,
        preference: ThemePreference,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.registry.theme = preference;
        self.registry.save();
        theme::apply(preference, window, cx);
        cx.notify();
    }

    pub(crate) fn set_zoom(&mut self, percent: u32, cx: &mut Context<Self>) {
        if percent == self.registry.zoom {
            return;
        }
        self.registry.zoom = percent;
        self.registry.save();
        theme::set_zoom(percent, cx);
        // Resizable panels keep their size in window pixels: make them anew.
        self.sidebar_resize = None;
        for entry in &mut self.projects {
            entry.screens.runs.reset_split();
            entry.screens.threads.reset_split();
            entry.screens.workflows.reset_split();
        }
        cx.notify();
    }

    /// Ctrl+wheel (Cmd on macOS) steps the zoom, one level per notch. Returns whether the
    /// event was taken: the workflow canvas keeps the wheel over it for its own zoom.
    pub(crate) fn zoom_wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) -> bool {
        if !ev.modifiers.secondary(cx) || self.over_workflow_canvas(ev.position) {
            return false;
        }
        let steps = match ev.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / TOUCHPAD_STEP,
        };
        if steps * self.zoom_scroll < 0.0 {
            self.zoom_scroll = 0.0;
        }
        self.zoom_scroll += steps;
        if self.zoom_scroll.abs() >= 1.0 {
            let up = self.zoom_scroll > 0.0;
            self.zoom_scroll = 0.0;
            self.set_zoom(project::step_zoom(self.registry.zoom, up), cx);
        }
        true
    }

    fn over_workflow_canvas(&self, at: Point<Pixels>) -> bool {
        self.global_view == GlobalView::Project
            && self
                .selected
                .as_deref()
                .and_then(|root| self.entry_index(root))
                .map(|i| &self.projects[i])
                .filter(|e| e.tab == Tab::Settings && e.settings_tab == SettingsTab::Workflows)
                .is_some_and(|e| e.screens.workflows.canvas_contains(at))
    }

    pub(crate) fn set_sidebar_open(&mut self, open: bool) {
        if self.sidebar_open != open {
            self.sidebar_open = open;
            self.registry.sidebar_collapsed = !open;
            self.registry.save();
        }
    }

    pub(crate) fn set_recents_collapsed(&mut self, collapsed: bool) {
        if self.recents_collapsed != collapsed {
            self.recents_collapsed = collapsed;
            self.registry.recents_collapsed = collapsed;
            self.registry.save();
        }
    }

    pub(crate) fn bump_search_revision(&mut self) {
        self.search_revision = self.search_revision.wrapping_add(1);
        self.sidebar_search_cache = None;
        self.inbox.invalidate_cache();
    }

    pub(crate) fn open_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.sidebar_search_open = true;
        let input = self.ensure_sidebar_search_input(window, cx);
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn close_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_search_open = false;
        self.sidebar_search_query.clear();
        self.sidebar_search_cache = None;
        if let Some((input, _)) = &self.sidebar_search_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn ensure_sidebar_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.sidebar_search_input {
            return input.clone();
        }
        let placeholder = self
            .locale
            .text("nav.sidebar.search_placeholder")
            .to_owned();
        let initial = self.sidebar_search_query.clone();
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
                    if app.sidebar_search_query != q {
                        app.sidebar_search_query = q;
                        app.sidebar_search_cache = None;
                        cx.notify();
                    }
                }
            },
        );
        self.sidebar_search_input = Some((input.clone(), sub));
        input
    }

    pub(crate) fn sidebar_has_active_filter(&self) -> bool {
        self.sidebar_scope != SidebarScope::AllProjects
            || self.sidebar_filter != SidebarThreadFilter::All
    }

    /// Collects sidebar Recents rows according to scope, status filter, and optional inline search
    /// query. Search queries are cached by `(query, scope, filter, selected, search_revision)` so
    /// rendering never queries SQLite per frame.
    pub(crate) fn collect_sidebar_recents(&mut self) -> (Vec<SidebarRecentsRow>, usize, usize) {
        let query = self.sidebar_search_query.trim().to_owned();
        let scope = self.sidebar_scope;
        let filter = self.sidebar_filter;
        let selected = self.selected.clone();

        if !query.is_empty() {
            let cache_valid = self.sidebar_search_cache.as_ref().is_some_and(|c| {
                c.query == query
                    && c.scope == scope
                    && c.filter == filter
                    && c.selected == selected
                    && c.revision == self.search_revision
            });
            if !cache_valid {
                let mut rows = Vec::new();
                let thread_filter = match filter {
                    SidebarThreadFilter::All => ThreadSearchFilter::All,
                    SidebarThreadFilter::Active => ThreadSearchFilter::RunningOnly,
                    SidebarThreadFilter::Attention => ThreadSearchFilter::AttentionOnly,
                    SidebarThreadFilter::Guided => ThreadSearchFilter::GuidedOnly,
                    SidebarThreadFilter::Archived => ThreadSearchFilter::ArchivedOnly,
                };
                let opts = SearchOptions {
                    thread_filter,
                    include_messages: true,
                    limit_per_kind: 25,
                };
                for entry in &self.projects {
                    if scope == SidebarScope::SelectedProject
                        && selected.as_ref() != Some(&entry.root)
                    {
                        continue;
                    }
                    let Mode::Project(ws) = &entry.mode else {
                        continue;
                    };
                    let Ok(res) = ws.store.search_project(&query, &opts) else {
                        continue;
                    };
                    let project_name = entry.name();
                    for hit in res.threads {
                        let attn = entry
                            .sidebar_threads
                            .iter()
                            .find(|t| t.id == hit.id)
                            .map_or(0, |t| t.attention_count);
                        if !matches_sidebar_filter(
                            filter,
                            hit.status,
                            hit.archived,
                            hit.has_guide,
                            attn,
                        ) {
                            continue;
                        }
                        rows.push(SidebarRecentsRow {
                            project_root: entry.root.clone(),
                            project_name: project_name.clone(),
                            id: hit.id,
                            title: hit.title,
                            profile_name: hit.profile_name,
                            status: hit.status,
                            archived: hit.archived,
                            has_guide: hit.has_guide,
                            updated_at: hit.updated_at,
                            attention_count: attn,
                            snippet: hit.snippet,
                        });
                    }
                }
                rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                self.sidebar_search_cache = Some(SidebarSearchCache {
                    query,
                    scope,
                    filter,
                    selected,
                    revision: self.search_revision,
                    rows,
                });
            }
            let rows = self
                .sidebar_search_cache
                .as_ref()
                .map(|c| c.rows.clone())
                .unwrap_or_default();
            let count = rows.len();
            return (rows, count, count);
        }

        let mut rows = Vec::new();
        let mut total_available = 0usize;
        let mut total_loaded = 0usize;
        for entry in &self.projects {
            if scope == SidebarScope::SelectedProject && selected.as_ref() != Some(&entry.root) {
                continue;
            }
            if !matches!(entry.mode, Mode::Project(_)) {
                continue;
            }
            let project_name = entry.name();
            let (source, entry_total) = if filter == SidebarThreadFilter::Archived {
                (
                    &entry.sidebar_archived_threads,
                    entry.sidebar_total_archived_threads,
                )
            } else {
                (&entry.sidebar_threads, entry.sidebar_total_threads)
            };
            total_available += entry_total;
            total_loaded += source.len();
            for th in source {
                if !matches_sidebar_filter(
                    filter,
                    th.status,
                    th.archived,
                    th.has_guide,
                    th.attention_count,
                ) {
                    continue;
                }
                rows.push(SidebarRecentsRow {
                    project_root: entry.root.clone(),
                    project_name: project_name.clone(),
                    id: th.id.clone(),
                    title: th.title.clone(),
                    profile_name: th.profile_name.clone(),
                    status: th.status,
                    archived: th.archived,
                    has_guide: th.has_guide,
                    updated_at: th.updated_at.clone(),
                    attention_count: th.attention_count,
                    snippet: None,
                });
            }
        }
        rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        (rows, total_available, total_loaded)
    }

    pub(crate) fn set_inspector_open(&mut self, open: bool) {
        if self.inspector_open != open {
            self.inspector_open = open;
            self.registry.inspector_collapsed = !open;
            self.registry.save();
        }
    }

    pub(crate) fn remember_inspector_width(&mut self, width: f32) {
        let stored = self.registry.inspector_width.unwrap_or(INSPECTOR_DEFAULT);
        if (width - stored).abs() >= 1.0 && INSPECTOR_RANGE.contains(&width) {
            self.inspector_width = width;
            self.registry.inspector_width = Some(width);
            self.registry.save();
        } else if INSPECTOR_RANGE.contains(&width) {
            self.inspector_width = width;
        }
    }

    /// Persists a settled sidebar width when inside `SIDEBAR_RANGE` and not squeezed by a narrow window.
    pub(crate) fn remember_sidebar_width(&mut self, width: f32, room: f32) {
        let stored = self.registry.sidebar_width.unwrap_or(SIDEBAR_DEFAULT);
        let squeezed = width < stored && width >= room - 1.0;
        if (width - stored).abs() >= 1.0 && SIDEBAR_RANGE.contains(&width) && !squeezed {
            self.sidebar_width = width;
            self.registry.sidebar_width = Some(width);
            self.registry.save();
        } else if SIDEBAR_RANGE.contains(&width) && !squeezed {
            self.sidebar_width = width;
        }
    }

    pub(crate) fn palette_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        let items = command_palette::resolve_items(self);
        if let Some(item) = items.get(self.palette.selected.min(items.len().saturating_sub(1))) {
            let action = item.action.clone();
            self.execute_palette_action(action, window, cx);
        }
    }

    pub(crate) fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette.close();
        window.focus(&self.focus_handle, cx);
        match action {
            PaletteAction::JumpAttention(root) => {
                self.open_active_run(root, cx);
                return;
            }
            PaletteAction::OpenInbox => {
                self.global_view = GlobalView::Inbox;
            }
            PaletteAction::OpenInstructions => {
                self.instructions_ui.open_list();
                self.open_instructions(cx);
            }
            PaletteAction::NewInstruction => {
                self.instructions_ui.open_new();
                self.open_instructions(cx);
            }
            PaletteAction::OpenInstruction(id) => {
                self.instructions_ui.open_detail(id);
                self.open_instructions(cx);
            }
            PaletteAction::OpenSkills => {
                self.skills_ui.open_list();
                self.open_skills(cx);
            }
            PaletteAction::NewSkill => {
                self.skills_ui.open_new();
                self.open_skills(cx);
            }
            PaletteAction::ImportSkill => {
                self.skills_ui.open_import();
                self.open_skills(cx);
            }
            PaletteAction::OpenSkill(id) => {
                self.skills_ui.open_detail(id);
                self.open_skills(cx);
            }
            PaletteAction::OpenAppSettings(section) => {
                self.global_view = GlobalView::Settings;
                self.app_settings_section = section;
            }
            PaletteAction::GoTab(tab, stab) => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = tab;
                    self.projects[idx].settings_tab = stab;
                    if tab == Tab::Threads {
                        self.projects[idx].screens.threads.open_new();
                    }
                }
            }
            PaletteAction::OpenThread(root, thread_id) => {
                self.open_thread(root, thread_id, cx);
                return;
            }
            PaletteAction::OpenTask(root, task_id) => {
                self.open_task(root, task_id, cx);
                return;
            }
            PaletteAction::OpenRun(root, run_id) => {
                self.open_run(root, run_id, cx);
                return;
            }
            PaletteAction::SelectProject(root) => {
                self.global_view = GlobalView::Project;
                self.select(root);
            }
            PaletteAction::OpenRecent(root) => {
                self.start_open_project(root, cx);
                return;
            }
            PaletteAction::AddProject => self.prompt_add_project(window, cx),
            PaletteAction::NewTask => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Tasks;
                    self.projects[idx].screens.tasks.open_new();
                }
            }
            PaletteAction::StartRun => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Runs;
                    self.projects[idx].screens.runs.open_start_dialog();
                }
            }
            PaletteAction::NewAgent => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Settings;
                    self.projects[idx].settings_tab = SettingsTab::Agents;
                    if matches!(self.projects[idx].mode, Mode::Project(_)) {
                        let providers = self.providers().unwrap_or_default();
                        self.projects[idx].screens.agents.open_new(&providers);
                    }
                }
            }
            PaletteAction::NewWorkflow => {
                self.global_view = GlobalView::Project;
                if let Some(idx) = self.current_index() {
                    self.projects[idx].tab = Tab::Settings;
                    self.projects[idx].settings_tab = SettingsTab::Workflows;
                    self.projects[idx].screens.workflows.open_new();
                }
            }
            PaletteAction::ToggleSidebar => {
                self.set_sidebar_open(!self.sidebar_open);
            }
            PaletteAction::ToggleSidebarSearch => {
                self.open_sidebar_search(window, cx);
                return;
            }
            PaletteAction::ToggleInspector => {
                self.set_inspector_open(!self.inspector_open);
            }
            PaletteAction::SetTheme(pref) => {
                self.set_theme(pref, Some(window), cx);
                return;
            }
            PaletteAction::SetLocale(locale) => self.set_locale(locale),
            PaletteAction::CheckForUpdates => {
                self.check_for_updates(cx);
                return;
            }
            PaletteAction::OpenReleaseNotes => {
                self.open_release_notes(cx);
                return;
            }
        }
        cx.notify();
    }
}
