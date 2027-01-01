use super::*;

impl SaioApp {
    pub fn launch(
        requested: Option<PathBuf>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let desired = requested
            .clone()
            .or_else(|| registry.selected_project.clone());
        let roots = requested.map_or_else(|| registry.open_projects.clone(), |root| vec![root]);
        let mut app = Self::empty(locale, registry, backend, updater, app_db, cx);
        for root in roots {
            let root = project::canonical(&root).unwrap_or(root);
            if app.entry(&root).is_none() {
                app.add_entry(root);
            }
        }
        let selected = desired
            .map(|root| project::canonical(&root).unwrap_or(root))
            .filter(|root| app.entry(root).is_some())
            .or_else(|| app.projects.first().map(|entry| entry.root.clone()));
        if let Some(root) = selected {
            app.select(root);
        }
        let upgraded = app
            .registry
            .last_seen_version
            .as_deref()
            .is_some_and(|prev| update::is_newer_version(prev, update::CURRENT_VERSION));
        if app.registry.last_seen_version.as_deref() != Some(update::CURRENT_VERSION) {
            app.registry.last_seen_version = Some(update::CURRENT_VERSION.to_owned());
            app.registry.save();
        }
        if upgraded && app.registry.show_release_notes_after_update {
            app.open_release_notes(cx);
        }
        if app.registry.check_updates_on_startup {
            app.updater.check();
            app.update_state = UpdateState::Checking;
        }
        app.ensure_recents_probe();
        app.schedule_poll_if_needed(cx);
        app
    }

    pub(super) fn empty(
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater_backend: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut toasts = Toasts::default();
        let app_store = match Store::open_app(&app_db) {
            Ok(store) => Some(store),
            Err(error) => {
                toasts.push(ui::error_text(locale, &error), Tone::Danger);
                None
            }
        };
        let wake = WakeSignal::new();
        // In production, worker threads (`Runner::on_notice` and background shutdown) wake
        // GPUI's foreground loop immediately via this task. Under `#[gpui_kit::test]`, GPUI's
        // deterministic `TestScheduler` rejects cross-thread `Waker::wake()` calls from
        // external OS threads, so tests drive `tick` on the test thread via `pump_until`.
        #[cfg(not(test))]
        let wake_task = {
            let wait_signal = wake.clone();
            cx.spawn(async move |weak, cx| {
                loop {
                    wait_signal.wait().await;
                    let keep_going = weak
                        .update(cx, |app, cx| {
                            app.tick(cx);
                        })
                        .is_ok();
                    if !keep_going {
                        break;
                    }
                }
            })
        };
        #[cfg(test)]
        let wake_task = Task::ready(());
        theme::set_zoom(registry.zoom, cx);
        let sidebar_width = registry
            .sidebar_width
            .filter(|w| SIDEBAR_RANGE.contains(w))
            .unwrap_or(SIDEBAR_DEFAULT);
        let inspector_width = registry
            .inspector_width
            .filter(|w| INSPECTOR_RANGE.contains(w))
            .unwrap_or(INSPECTOR_DEFAULT);

        let wake_for_updater = wake.clone();
        #[cfg(test)]
        let update_storage = app_db
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| UpdateStorage::in_dir(p.to_path_buf()))
            .unwrap_or_else(UpdateStorage::from_current_config);
        #[cfg(not(test))]
        let update_storage = UpdateStorage::from_current_config();
        let cached_release_notes = update_storage
            .notes_cache
            .as_deref()
            .and_then(update::load_cached_release_notes_from);
        let updater = UpdateHandle::with_storage(
            updater_backend,
            update_storage,
            Arc::new(move || wake_for_updater.notify()),
        );

        Self {
            sidebar_open: !registry.sidebar_collapsed,
            sidebar_width,
            sidebar_resize: None,
            zoom_scroll: 0.0,
            recents_collapsed: registry.recents_collapsed,
            recents_expanded: false,
            sidebar_scope: SidebarScope::AllProjects,
            sidebar_filter: SidebarThreadFilter::All,
            sidebar_search_open: false,
            sidebar_search_query: String::new(),
            sidebar_search_input: None,
            sidebar_search_cache: None,
            search_revision: 0,
            inspector_open: !registry.inspector_collapsed,
            inspector_width,
            projects: Vec::new(),
            selected: None,
            global_view: GlobalView::Project,
            release_notes_return_view: GlobalView::Project,
            agents_hub_tab: AgentsHubTab::default(),
            inbox: ui::inbox::State::default(),
            agents_ui: ui::agents::State::default(),
            roles_ui: ui::roles::State::default(),
            skills_ui: ui::skills::State::default(),
            instructions_ui: ui::instructions::State::default(),
            workflows_ui: ui::workflows::State::default(),
            backend,
            app_db,
            app_store,
            providers_ui: ui::providers::State::default(),
            turns_running: false,
            seen_work: (0, 0),
            window: None,
            #[cfg(test)]
            attention_requests: 0,
            conversation_inputs: None,
            app_settings_section: Default::default(),
            locale,
            registry,
            toasts,
            title: String::new(),
            quit: Quit::Idle,
            project_close: None,
            palette: command_palette::State::default(),
            modal_focus: None,
            focus_before_modal: None,
            updater,
            update_state: UpdateState::Idle,
            cached_release_notes,
            update_button_hovered: false,
            update_card_hovered: false,
            update_popover_pinned: false,
            update_popover_close_task: None,
            pending_update_apply: None,
            focus_handle: cx.focus_handle(),
            focus_lost: None,
            wake,
            _wake_task: wake_task,
            poll_task: None,
            subscriptions: Vec::new(),
            cached_recents: None,
            recents_probe: None,
            picking_folder: false,
            folder_pick: None,
            skill_file_job: None,
            pending_activate: false,
            pending_window_close: false,
            #[cfg(test)]
            window_close_issued: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_for_test_with_updater(
            root,
            workspace,
            locale,
            registry,
            backend,
            Arc::new(update::FakeUpdateBackend::idle_up_to_date()),
            app_db,
            cx,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test_with_updater(
        root: PathBuf,
        workspace: Option<Workspace>,
        locale: Locale,
        registry: Registry,
        backend: BackendFactory,
        updater: Arc<dyn UpdateBackend>,
        app_db: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut app = Self::empty(locale, registry, backend, updater, app_db, cx);
        app.projects.push(ProjectEntry::new(root.clone()));
        if let Some(workspace) = workspace {
            app.open(0, workspace);
        }
        app.select(root);
        app.ensure_recents_probe();
        app
    }

    pub fn hold_subscription(&mut self, sub: Subscription) {
        self.subscriptions.push(sub);
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub(super) fn close_guard_active(&self) -> bool {
        self.quit != Quit::Idle || self.project_close.is_some()
    }

    pub(crate) fn modal_active(&self) -> bool {
        self.close_guard_active() || self.modal_focus.is_some()
    }

    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_active() {
            return;
        }
        self.ensure_recents_probe();
        self.schedule_poll_if_needed(cx);
        self.palette.open(self.locale, window, cx);
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.close();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn on_system_appearance_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.registry.theme == ThemePreference::System {
            theme::apply(ThemePreference::System, Some(window), cx);
            cx.notify();
        }
    }

    pub(crate) fn locale(&self) -> Locale {
        self.locale
    }

    pub(crate) fn notify_wake(&self) {
        self.wake.notify();
    }

    pub(crate) fn entry(&self, root: &Path) -> Option<&ProjectEntry> {
        self.projects
            .iter()
            .find(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
    }

    pub(crate) fn entry_index(&self, root: &Path) -> Option<usize> {
        self.projects
            .iter()
            .position(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
    }

    pub(crate) fn current(&self) -> Option<&ProjectEntry> {
        self.entry(self.selected.as_ref()?)
    }

    pub(crate) fn current_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.entry_index(selected)
    }

    pub(crate) fn select(&mut self, root: PathBuf) {
        if let Some(entry) = self
            .projects
            .iter_mut()
            .find(|entry| entry.root == root && !matches!(entry.mode, Mode::Closing(_)))
            && self.selected.as_ref() != Some(&root)
        {
            entry.drawn = None;
            entry.expanded = true;
            self.selected = Some(root);
            self.save_session();
        }
    }

    pub(crate) fn save_session(&mut self) {
        self.registry.open_projects = self
            .projects
            .iter()
            .filter(|entry| {
                !matches!(entry.mode, Mode::Closing(_))
                    && !matches!(&entry.mode, Mode::Opening(w) if !w.creating && !w.retrying)
            })
            .map(|entry| entry.root.clone())
            .collect();
        self.registry.selected_project = self
            .selected
            .as_ref()
            .filter(|root| self.registry.open_projects.contains(root))
            .cloned();
        self.registry.save();
    }
}
