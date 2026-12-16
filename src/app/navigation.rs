use super::*;

impl SaioApp {
    pub(crate) fn open_inbox(&mut self, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Inbox;
        cx.notify();
    }

    pub(crate) fn open_agents_hub(&mut self, tab: AgentsHubTab, cx: &mut Context<Self>) {
        self.global_config_changed();
        self.agents_hub_tab = tab;
        self.global_view = GlobalView::AgentsHub;
        cx.notify();
    }

    pub(crate) fn open_workflows(&mut self, cx: &mut Context<Self>) {
        self.global_config_changed();
        self.global_view = GlobalView::Workflows;
        cx.notify();
    }

    pub(crate) fn open_instructions(&mut self, cx: &mut Context<Self>) {
        self.open_agents_hub(AgentsHubTab::Instructions, cx);
    }

    pub(crate) fn open_skills(&mut self, cx: &mut Context<Self>) {
        self.open_agents_hub(AgentsHubTab::Skills, cx);
    }

    pub(crate) fn open_app_settings(&mut self, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Settings;
        self.refresh_usage_on_entry();
        cx.notify();
    }

    /// Asks the enabled clients for their subscription limits when the Subscription tab of
    /// Providers comes on screen.
    pub(crate) fn refresh_usage_on_entry(&mut self) {
        if self.global_view == GlobalView::Settings
            && self.app_settings_section == ui::app_settings::Section::Providers
            && self.providers_ui.tab == ui::providers::ProviderTab::Subscription
            && let Ok(list) = self.providers()
        {
            let roots = self.project_roots();
            self.providers_ui.refresh_usage_now(&list, &roots);
            self.notify_wake();
        }
    }

    /// Selects the project and shows one of its screens (Tasks, Runs or Settings).
    pub(crate) fn open_project_tab(&mut self, root: PathBuf, tab: Tab, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = tab;
        }
        cx.notify();
    }

    pub(crate) fn open_new_thread(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.open_new();
        }
        cx.notify();
    }

    pub(crate) fn open_new_workflow(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.open_new_workflow();
        }
        cx.notify();
    }

    pub(crate) fn open_thread(&mut self, root: PathBuf, thread_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx].screens.threads.select_thread(thread_id);
        }
        cx.notify();
    }

    pub(crate) fn open_thread_from_task(
        &mut self,
        root: PathBuf,
        task: crate::model::Task,
        cx: &mut Context<Self>,
    ) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        let locale = self.locale;
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Threads;
            self.projects[idx]
                .screens
                .threads
                .open_from_task(&task, locale);
        }
        cx.notify();
    }

    pub(crate) fn open_task(&mut self, root: PathBuf, task_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Tasks;
            self.projects[idx].screens.tasks.select_task(task_id);
        }
        cx.notify();
    }

    pub(crate) fn open_threads_following_run(&mut self, root: &Path) {
        self.global_view = GlobalView::Project;
        if let Some(index) = self.entry_index(root) {
            self.projects[index].screens.runs.follow_next();
            self.projects[index]
                .screens
                .threads
                .follow_next_thread_run();
            self.projects[index].tab = Tab::Threads;
            self.wake.notify();
        }
    }

    pub(crate) fn open_run(&mut self, root: PathBuf, run_id: String, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            self.projects[idx].tab = Tab::Runs;
            self.projects[idx].screens.runs.select_run(run_id);
        }
        cx.notify();
    }

    pub(crate) fn open_active_run(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.global_view = GlobalView::Project;
        self.select(root.clone());
        if let Some(idx) = self.entry_index(&root) {
            if let Some(AttentionKind::ThreadApproval { thread_id, .. }) = self.projects[idx]
                .attention_items
                .first()
                .map(|item| item.kind.clone())
            {
                self.projects[idx].tab = Tab::Threads;
                self.projects[idx].screens.threads.select_thread(thread_id);
                cx.notify();
                return;
            }
            let target_run = self.projects[idx]
                .attention_items
                .iter()
                .find(|item| !item.run_id.is_empty())
                .map(|item| item.run_id.clone())
                .or_else(|| {
                    self.projects[idx]
                        .sidebar_runs
                        .iter()
                        .find(|r| r.status.is_active())
                        .map(|r| r.id.clone())
                })
                .or_else(|| {
                    let Mode::Project(ws) = &self.projects[idx].mode else {
                        return None;
                    };
                    ws.store.active_run().ok().flatten().map(|r| r.id)
                });
            if target_run.is_none()
                && let Some(active_th) = self.projects[idx]
                    .sidebar_threads
                    .iter()
                    .find(|t| t.status.is_active())
                    .map(|t| t.id.clone())
            {
                self.projects[idx].tab = Tab::Threads;
                self.projects[idx].screens.threads.select_thread(active_th);
                cx.notify();
                return;
            }
            self.projects[idx].tab = Tab::Runs;
            if let Some(run_id) = target_run {
                self.projects[idx].screens.runs.select_run(run_id);
            } else {
                self.projects[idx].screens.runs.entered();
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn complete_setup(
        &mut self,
        root: &Path,
        workspace: Workspace,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.entry_index(root) {
            self.open(index, workspace);
            self.save_session();
            self.schedule_poll_if_needed(cx);
            cx.notify();
        }
    }

    pub(crate) fn open_runs_following(&mut self, root: &Path) {
        self.global_view = GlobalView::Project;
        if let Some(index) = self.entry_index(root) {
            self.projects[index].screens.runs.follow_next();
            self.projects[index].tab = Tab::Runs;
            self.wake.notify();
        }
    }

    pub fn window_title(&self) -> String {
        match self.current() {
            Some(ProjectEntry {
                mode: Mode::Project(ws),
                ..
            }) => self
                .locale
                .format("app.window_title", &[("name", &ws.info.name)]),
            _ => "SAIO".into(),
        }
    }

    pub(crate) fn work_in_progress(&self) -> bool {
        self.projects.iter().any(ProjectEntry::work_in_progress)
    }

    pub(crate) fn fleet_summary(&self) -> (usize, usize) {
        let mut running = 0;
        let mut attention = 0;
        for entry in &self.projects {
            if entry.live {
                running += 1;
            }
            attention += entry.attention_count;
        }
        (running, attention)
    }
}
