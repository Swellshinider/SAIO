use super::*;

impl SaioApp {
    /// Processes runner notices, provider checks, background project opens/closes,
    /// folder picker results, recent probes, and close-guard transitions.
    /// Runs even when the window is minimized or hidden.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        self.poll_folder_pick(cx);
        self.poll_recents_probe();
        self.poll_opening_projects();
        self.projects
            .retain(|entry| !matches!(&entry.mode, Mode::Closing(worker) if worker.is_finished()));

        let mut soonest: Option<Duration> = None;
        if self.poll_updates() {
            soonest = Some(FAST_POLL);
        }
        self.refresh_usage_after_turns();
        if self.poll_providers() {
            soonest = Some(FAST_POLL);
        }
        let mut any_changed = false;
        let mut any_config_changed = false;
        for entry in &mut self.projects {
            let (cadence, refreshed, config_changed) =
                entry.tick(&self.wake, self.locale, &mut self.toasts);
            if let Some(cadence) = cadence {
                soonest = Some(soonest.map_or(cadence, |cur| cur.min(cadence)));
            }
            if refreshed {
                any_changed = true;
            }
            if config_changed {
                any_config_changed = true;
            }
        }
        if any_config_changed {
            self.reload_external_config(cx);
            any_changed = true;
        }
        if any_changed {
            self.bump_search_revision();
        }
        self.call_operator(cx);
        if self.recents_probe.is_some()
            || self
                .projects
                .iter()
                .any(|entry| matches!(entry.mode, Mode::Opening(_) | Mode::Closing(_)))
        {
            soonest = Some(soonest.map_or(FAST_POLL, |cur| cur.min(FAST_POLL)));
        } else if self.folder_pick.is_some() || self.skill_file_job.is_some() {
            soonest = Some(soonest.map_or(LIVE_POLL, |cur| cur.min(LIVE_POLL)));
        }

        // Check if active work ended while the close guard was asking.
        if self.quit == Quit::Asking && !self.work_in_progress() {
            self.leave();
            soonest = Some(FAST_POLL);
        }
        if self.quit == Quit::Stopping && self.projects.is_empty() {
            self.finish_quit_from_tick(cx);
        }

        if let Some(root) = self.project_close.clone()
            && self
                .entry(&root)
                .is_some_and(|entry| !entry.work_in_progress())
        {
            self.close_project(root);
            soonest = Some(FAST_POLL);
        }

        self.schedule_poll(soonest, cx);
        cx.notify();
    }

    /// Flags the window when something newly waits on the operator, or a conversation or
    /// run stops working. The system ignores it while the window is focused.
    pub(super) fn call_operator(&mut self, cx: &mut Context<Self>) {
        let waiting = self.projects.iter().map(|e| e.attention_count).sum();
        let working = self.projects.iter().map(|e| e.working).sum();
        let (was_waiting, was_working) = std::mem::replace(&mut self.seen_work, (waiting, working));
        // While the close question is up the work goes on, so only quitting is silent.
        let quitting = matches!(self.quit, Quit::Stopping | Quit::Leaving);
        if quitting || (waiting <= was_waiting && working >= was_working) {
            return;
        }
        if let Some(window) = self.window {
            #[cfg(test)]
            {
                self.attention_requests += 1;
            }
            // Deferred: a tick can run while that window is already being updated.
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.request_attention());
            });
        }
    }

    fn poll_updates(&mut self) -> bool {
        for UpdateEvent::State(next) in self.updater.drain() {
            if let Some(release) = next.release() {
                self.cached_release_notes = Some(release.clone());
            }
            if let UpdateState::Failed { code, .. } = &next
                && self.update_state.shows_titlebar_button()
            {
                self.toasts
                    .push(self.locale.text(&format!("error.{code}")), Tone::Danger);
            }
            self.update_state = next;
        }
        self.update_state.is_busy()
    }

    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_state.is_busy() {
            return;
        }
        self.update_state = UpdateState::Checking;
        self.updater.check();
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    pub(crate) fn download_update(&mut self, release: ReleaseInfo, cx: &mut Context<Self>) {
        if self.update_state.is_busy() {
            return;
        }
        self.update_state = UpdateState::Downloading {
            release: release.clone(),
            downloaded: 0,
            total: None,
        };
        self.updater.download(release);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    pub(crate) fn open_release_notes(&mut self, cx: &mut Context<Self>) {
        self.dismiss_update_popover();
        if self.global_view != GlobalView::ReleaseNotes {
            self.release_notes_return_view = self.global_view;
        }
        self.global_view = GlobalView::ReleaseNotes;
        cx.notify();
    }

    pub(crate) fn update_popover_open(&self) -> bool {
        self.update_button_hovered
            || self.update_card_hovered
            || self.update_popover_pinned
            || self.update_popover_close_task.is_some()
    }

    pub(crate) fn set_update_button_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.update_button_hovered == hovered {
            return;
        }
        self.update_button_hovered = hovered;
        self.sync_update_popover_hover(cx);
    }

    pub(crate) fn set_update_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.update_card_hovered == hovered {
            return;
        }
        self.update_card_hovered = hovered;
        self.sync_update_popover_hover(cx);
    }

    fn sync_update_popover_hover(&mut self, cx: &mut Context<Self>) {
        if self.update_button_hovered || self.update_card_hovered || self.update_popover_pinned {
            self.update_popover_close_task = None;
        } else if self.update_popover_close_task.is_none() {
            // Keep the hover card mounted briefly so moving from the title bar
            // button across the gap (or slightly diagonally) never closes it.
            self.update_popover_close_task = Some(cx.spawn(async move |app, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let _ = app.update(cx, |app, cx| {
                    app.update_popover_close_task = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(crate) fn dismiss_update_popover(&mut self) {
        self.update_button_hovered = false;
        self.update_card_hovered = false;
        self.update_popover_pinned = false;
        self.update_popover_close_task = None;
    }

    pub(crate) fn set_check_updates_on_startup(&mut self, enabled: bool) {
        self.registry.check_updates_on_startup = enabled;
        self.registry.save();
    }

    pub(crate) fn set_show_release_notes_after_update(&mut self, enabled: bool) {
        self.registry.show_release_notes_after_update = enabled;
        self.registry.save();
    }

    /// Changes the conversation limits and the project memory setting, saves them and applies
    /// them to every open project.
    pub(crate) fn set_conversation_limits(&mut self, change: impl FnOnce(&mut Registry)) {
        change(&mut self.registry);
        self.registry.save();
        let limits = ThreadLimits::from_registry(&self.registry);
        for entry in &self.projects {
            if let Some(threads) = &entry.threads {
                threads.set_limits(limits);
            }
            if let Some(runner) = &entry.runner {
                runner.set_project_memory(self.registry.project_memory);
            }
        }
    }

    pub(crate) fn request_restart_to_update(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.update_state.staged().cloned() else {
            return;
        };
        if matches!(staged.apply_mode, ApplyMode::ManualInstall { .. }) {
            self.open_release_notes(cx);
            return;
        }
        self.dismiss_update_popover();
        self.pending_update_apply = Some(staged);
        self.request_window_close(cx);
    }

    fn finish_quit_from_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.window {
            let app = cx.weak_entity();
            // A close request can tick while GPUI already has the window on the stack.
            cx.defer(move |cx| {
                let Some(app) = app.upgrade() else { return };
                if handle
                    .update(cx, |_, window, cx| {
                        app.update(cx, |app, cx| app.quit_after_shutdown(Some(window), cx));
                    })
                    .is_err()
                {
                    app.update(cx, |app, cx| app.quit_after_shutdown(None, cx));
                }
            });
        } else {
            self.quit_after_shutdown(None, cx);
        }
    }

    fn quit_after_shutdown(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        // A minimized window may never reach the render-time close fallback.
        if self.quit == Quit::Stopping && self.finalize_leaving(window) && !cfg!(test) {
            cx.quit();
        }
    }

    /// Finalizes `Quit::Leaving`, applying any staged update once all project locks are released.
    fn finalize_leaving(&mut self, window: Option<&Window>) -> bool {
        if let Some(window) = window {
            self.save_window_bounds(window);
        }
        if let Some(staged) = self.pending_update_apply.take()
            && let Err(err) = self.updater.apply_staged(&staged)
        {
            self.quit = Quit::Idle;
            self.pending_window_close = false;
            self.toasts.push(
                self.locale.text(&format!("error.{}", err.code)),
                Tone::Danger,
            );
            return false;
        }
        self.quit = Quit::Leaving;
        self.pending_window_close = true;
        #[cfg(test)]
        {
            self.window_close_issued = true;
        }
        true
    }

    fn save_window_bounds(&mut self, window: &Window) {
        // GPUI reports minimized windows through its visibility API.
        if self.registry.remember_window && window.is_visible() {
            self.registry.window_bounds = Some(window.window_bounds().into());
            self.registry.save();
        }
    }

    /// When the conversations stop working, asks for the subscription limits they moved.
    fn refresh_usage_after_turns(&mut self) {
        // Quitting stops the conversations, which is not a reason to start clients.
        if self.quit != Quit::Idle {
            return;
        }
        let working = self
            .projects
            .iter()
            .any(|e| e.threads.as_ref().is_some_and(ThreadSupervisor::busy));
        if std::mem::replace(&mut self.turns_running, working)
            && !working
            && let Ok(list) = self.providers()
        {
            let roots = self.project_roots();
            self.providers_ui.refresh_usage(&list, &roots);
        }
    }

    pub(crate) fn project_roots(&self) -> Vec<PathBuf> {
        self.projects.iter().map(|e| e.root.clone()).collect()
    }

    /// Stores finished provider checks, so a result is kept even when the operator has left
    /// the screen. Returns `true` while any check is still pending.
    fn poll_providers(&mut self) -> bool {
        let Some(store) = &self.app_store else {
            return false;
        };
        let done = self.providers_ui.poll(store);
        if !done.is_empty() {
            self.providers_changed();
        }
        for result in done {
            if let Err(error) = result {
                self.toasts
                    .push(ui::error_text(self.locale, &error), Tone::Danger);
            }
        }
        self.providers_ui.has_pending()
    }

    /// The app-wide providers.
    pub(crate) fn providers(&self) -> crate::error::Result<Vec<Provider>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("invalid_state"))?
            .providers()
    }

    /// The app-wide user-configured agent roles.
    pub(crate) fn roles(&self) -> crate::error::Result<Vec<AgentRole>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .roles()
    }

    /// The app-wide agent profiles.
    pub(crate) fn agents(&self) -> crate::error::Result<Vec<AgentProfile>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .agents()
    }

    /// One app-wide agent profile.
    pub(crate) fn agent(&self, id: &str) -> crate::error::Result<AgentProfile> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .agent(id)
    }

    /// The app-wide workflow definitions.
    pub(crate) fn flows(&self) -> crate::error::Result<Vec<WorkflowDefinition>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .flows()
    }

    pub(crate) fn instructions(&self) -> crate::error::Result<Vec<crate::model::AgentInstruction>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .instructions_lenient()
            .map(|(list, _)| list)
    }

    /// The app-wide global agent skills.
    pub(crate) fn skills(&self) -> crate::error::Result<Vec<Skill>> {
        self.app_store
            .as_ref()
            .ok_or(Error::Validation("app_db_unavailable"))?
            .skills_lenient()
            .map(|(list, _)| list)
    }

    /// The soft token budget configuration for global skill visualization.
    pub(crate) fn skill_budget(&self) -> SkillBudgetConfig {
        self.app_store
            .as_ref()
            .and_then(|store| store.skill_budget().ok())
            .unwrap_or_default()
    }

    /// Opens a native file dialog to import a `SKILL.md` file into the Skills import screen.
    pub(crate) fn prompt_import_skill_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_active() || self.skill_file_job.is_some() {
            return;
        }
        let prompt = self.locale.text("skills.import_choose_file").to_owned();
        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = pick_file_windows(prompt, self.wake.clone()) {
                self.skill_file_job = Some(SkillFileJob::Import(rx));
                self.schedule_poll_if_needed(cx);
            }
            cx.notify();
        }
        #[cfg(any(not(target_os = "windows"), test))]
        {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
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
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.finish_import_skill_file(&path, cx);
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn finish_import_skill_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        match crate::skills::load_skill_file(path) {
            Ok(_) => {
                if let Ok(raw) = std::fs::read_to_string(path) {
                    let fname = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
                    self.skills_ui.set_imported_file(fname, raw);
                    self.open_skills(cx);
                }
            }
            Err(err) => {
                self.toasts
                    .push(ui::error_text(self.locale, &err), Tone::Danger);
            }
        }
        cx.notify();
    }

    /// Opens a native save dialog to export `skill` as a `SKILL.md` file.
    pub(crate) fn prompt_export_skill_file(
        &mut self,
        skill: &Skill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_guard_active() || self.skill_file_job.is_some() {
            return;
        }
        let content = crate::skills::export_skill_markdown(skill);
        let default_name = format!("{}.md", skill.id);
        let prompt = self.locale.text("skills.export_md").to_owned();
        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = window;
            if let Some(rx) = save_file_windows(prompt, default_name, self.wake.clone()) {
                self.skill_file_job = Some(SkillFileJob::Export { rx, content });
                self.schedule_poll_if_needed(cx);
            }
            cx.notify();
        }
        #[cfg(any(not(target_os = "windows"), test))]
        {
            let start_dir = self
                .selected
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            let receiver = cx.prompt_for_new_path(&start_dir, Some(&default_name));
            let _ = prompt;
            cx.spawn_in(window, async move |weak, cx| {
                let picked = receiver.await.ok().and_then(|res| res.ok()).flatten();
                let _ = weak.update(cx, |app, cx| {
                    if app.quit == Quit::Idle
                        && let Some(path) = picked
                    {
                        app.finish_export_skill_file(&path, &content, cx);
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn finish_export_skill_file(
        &mut self,
        path: &Path,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        match std::fs::write(path, content) {
            Ok(()) => {
                self.toasts
                    .push(self.locale.text("skills.exported_md"), Tone::Success);
            }
            Err(_) => {
                self.toasts.push(self.locale.text("error.io"), Tone::Danger);
            }
        }
        cx.notify();
    }

    /// A provider was toggled or checked: every project reloads what it cached of them.
    pub(crate) fn providers_changed(&mut self) {
        for entry in &mut self.projects {
            entry.screens.threads.providers_changed();
        }
    }

    /// Global agents, roles, workflows, skills or instructions changed: refresh open projects.
    pub(crate) fn global_config_changed(&mut self) {
        self.workflows_ui.agents_changed();
        for entry in &mut self.projects {
            entry.screens.threads.context_changed();
            entry.screens.threads.refresh();
            entry.screens.tasks.refresh();
            entry.screens.runs.entered();
            // A saved or deleted workflow may change the picker's interval.
            if let Some(automation) = &entry.automation {
                automation.reload_config();
            }
        }
    }

    /// Reloads app preferences and refreshes all cached project/global views after an external
    /// configuration update (for example from the `/config` assistant).
    pub(crate) fn reload_external_config(&mut self, cx: &mut Context<Self>) {
        if self.registry.reload_preferences() {
            let next_locale = self
                .registry
                .locale
                .as_deref()
                .map(Locale::from_name)
                .unwrap_or_else(Locale::from_environment);
            if next_locale != self.locale {
                self.locale = next_locale;
                self.palette.invalidate_input();
                self.sidebar_search_input = None;
                self.inbox.invalidate_inputs();
                self.instructions_ui.invalidate_inputs();
                for entry in &mut self.projects {
                    entry.screens.threads.invalidate_inputs();
                    entry.screens.tasks.invalidate_inputs();
                    entry.screens.runs.invalidate_inputs();
                }
                self.bump_search_revision();
            }
            theme::apply(self.registry.theme, None, cx);
            theme::set_zoom(self.registry.zoom, cx);
            self.sidebar_resize = None;
            self.workflows_ui.reset_split();
            for entry in &mut self.projects {
                entry.screens.threads.reset_split();
            }
            self.conversation_inputs = None;
            self.set_conversation_limits(|_| {});
        }
        self.global_config_changed();
        self.providers_changed();
        let locale = self.locale;
        for entry in &mut self.projects {
            entry.screens.policies.reload_if_clean();
            entry.screens.runs.automation_changed();
            entry.screens.runs.mark_stale();
            entry.screens.tasks.refresh();
            entry.refresh_summary(locale);
        }
        cx.notify();
    }

    pub(crate) fn schedule_poll_if_needed(&mut self, cx: &mut Context<Self>) {
        let cadence = if self.recents_probe.is_some()
            || self.update_state.is_busy()
            || self.providers_ui.has_pending()
            || self.projects.iter().any(|e| {
                e.admitting
                    || e.threads.as_ref().is_some_and(ThreadSupervisor::busy)
                    || matches!(e.mode, Mode::Opening(_) | Mode::Closing(_))
            }) {
            Some(FAST_POLL)
        } else if self.folder_pick.is_some()
            || self.skill_file_job.is_some()
            || self.projects.iter().any(|e| e.live)
        {
            Some(LIVE_POLL)
        } else if self.projects.iter().any(ProjectEntry::counting_down) {
            Some(COUNTDOWN_POLL)
        } else {
            None
        };
        self.schedule_poll(cadence, cx);
    }

    fn schedule_poll(&mut self, cadence: Option<Duration>, cx: &mut Context<Self>) {
        let Some(delay) = cadence else {
            self.poll_task = None;
            return;
        };
        let bg = cx.background_executor().clone();
        self.poll_task = Some(cx.spawn(async move |weak, cx| {
            bg.timer(delay).await;
            let _ = weak.update(cx, |app, cx| app.tick(cx));
        }));
    }

    /// Invoked by `Window::on_window_should_close`. Returns `true` only when safe to close.
    pub fn handle_window_close_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.close_request(Some(window), cx) {
            self.pending_window_close = false;
            window.remove_window();
            cx.quit();
            return true;
        }
        window.focus(&self.focus_handle, cx);
        false
    }

    /// Test-friendly / windowless close request handler (mirrors minimized/hidden window passes).
    pub(crate) fn request_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.close_request(None, cx)
    }

    fn close_request(&mut self, window: Option<&Window>, cx: &mut Context<Self>) -> bool {
        if self.quit == Quit::Leaving {
            return true;
        }
        if self.quit == Quit::Idle {
            self.project_close = None;
            self.palette.close();
            if self.work_in_progress() {
                self.quit = Quit::Asking;
            } else {
                self.leave();
            }
        }
        if let Some(window) = window
            && self.quit == Quit::Stopping
            && self.projects.is_empty()
        {
            self.finalize_leaving(Some(window));
            cx.notify();
        } else {
            self.tick(cx);
        }
        self.quit == Quit::Leaving
    }

    pub(crate) fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if let Some(root) = self.project_close.take() {
            if answer == Answer::Stop {
                self.close_project(root);
            }
            self.tick(cx);
            return;
        }
        match answer {
            Answer::Stay => {
                self.quit = Quit::Idle;
                self.pending_update_apply = None;
            }
            Answer::Stop => self.leave(),
        }
        self.tick(cx);
    }

    pub(crate) fn leave(&mut self) {
        self.save_session();
        self.quit = Quit::Stopping;
        for entry in &mut self.projects {
            entry.stop(&self.wake);
        }
        self.projects
            .retain(|entry| matches!(entry.mode, Mode::Closing(_)));
    }

    pub(crate) fn request_project_close(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self
            .entry(&root)
            .is_some_and(ProjectEntry::work_in_progress)
        {
            self.project_close = Some(root);
        } else {
            self.close_project(root);
        }
        self.tick(cx);
    }

    pub(crate) fn close_project(&mut self, root: PathBuf) {
        self.project_close = None;
        self.bump_search_revision();
        if let Some(index) = self.entry_index(&root) {
            match self.projects[index].mode {
                Mode::Project(_) | Mode::Opening(_) => self.projects[index].stop(&self.wake),
                Mode::Closing(_) => return,
                _ => {
                    self.projects.remove(index);
                }
            }
        }
        if self.selected.as_ref() == Some(&root) {
            self.selected = None;
            if let Some(entry) = self
                .projects
                .iter()
                .find(|entry| !matches!(entry.mode, Mode::Closing(_)))
            {
                self.select(entry.root.clone());
                return;
            }
        }
        self.save_session();
    }
}
