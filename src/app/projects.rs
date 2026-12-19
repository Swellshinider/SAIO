use super::*;

impl SaioApp {
    pub(super) fn add_entry(&mut self, root: PathBuf) {
        self.projects.push(ProjectEntry::new(root));
        self.load_entry(self.projects.len() - 1);
    }

    #[cfg(test)]
    pub(crate) fn add_project(&mut self, root: PathBuf) {
        if self.entry(&root).is_none() {
            self.add_entry(root.clone());
        }
        self.select(root);
    }

    #[cfg(test)]
    pub(crate) fn retry(&mut self, index: usize) {
        if index >= self.projects.len()
            || !matches!(self.projects[index].mode, Mode::Unavailable(_))
        {
            return;
        }
        let old = &self.projects[index].root;
        if let Ok(root) = project::canonical(old)
            && old != &root
        {
            if let Some(entry) = self.entry(&root) {
                if !matches!(entry.mode, Mode::Closing(_)) {
                    self.projects.remove(index);
                    self.select(root);
                }
                return;
            }
            self.projects[index].root = root.clone();
            self.selected = Some(root);
        }
        self.load_entry(index);
        self.save_session();
    }

    fn load_entry(&mut self, index: usize) {
        match project::open(&self.projects[index].root) {
            Ok(workspace) => self.open(index, workspace),
            Err(Error::NotInitialized) => self.projects[index].mode = Mode::Setup,
            Err(error) => self.projects[index].mode = Mode::Unavailable(error),
        }
    }

    pub(crate) fn open(&mut self, index: usize, workspace: Workspace) {
        let root = self.projects[index].root.clone();
        let db = project::db_path(&root);
        let backend = (self.backend)(&root);
        let runner = Runner::spawn(&db, &self.app_db, backend.clone());
        let threads = ThreadSupervisor::spawn(&db, &self.app_db, &root, backend.clone());
        let wake = self.wake.clone();
        let automation = AutomationHandle::start(
            db,
            self.app_db.clone(),
            root,
            backend,
            Arc::new(move || wake.notify()),
        );
        self.attach_opened(index, workspace, runner, threads, automation);
        self.bump_search_revision();
    }

    fn attach_opened(
        &mut self,
        index: usize,
        workspace: Workspace,
        runner: crate::error::Result<Runner>,
        threads: crate::error::Result<ThreadSupervisor>,
        automation: crate::error::Result<AutomationHandle>,
    ) {
        let entry = &mut self.projects[index];
        if let Ok(now) = workspace.store.now() {
            self.registry.touch(&workspace.info, &now);
            self.cached_recents = None;
            self.recents_probe = None;
        }
        match runner {
            Ok(runner) => {
                runner.set_project_memory(self.registry.project_memory);
                entry.runner = Some(runner);
            }
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        match threads {
            Ok(threads) => {
                threads.set_limits(ThreadLimits::from_registry(&self.registry));
                entry.threads = Some(threads);
            }
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        match automation {
            Ok(automation) => entry.automation = Some(automation),
            Err(error) => self
                .toasts
                .push(ui::error_text(self.locale, &error), Tone::Danger),
        }
        entry.mode = Mode::Project(Box::new(workspace));
        entry.setup = ui::setup::State::default();
        entry.wired = false;
        entry.wire(&self.wake);
        entry.refresh_summary(self.locale);
    }

    /// Opens a folder on a background thread so canonicalization, lock acquisition,
    /// SQLite WAL open, and `Runner::spawn` never block the GPUI UI thread.
    pub(crate) fn start_open_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            return;
        }
        self.global_view = GlobalView::Project;
        if let Some(existing) = self
            .projects
            .iter()
            .find(|entry| entry.root == path && !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
        {
            self.select(existing);
            cx.notify();
            return;
        }
        if self
            .projects
            .iter()
            .any(|entry| entry.root == path && matches!(entry.mode, Mode::Closing(_)))
        {
            self.toasts
                .push(self.locale.text("nav.project_closing"), Tone::Warning);
            cx.notify();
            return;
        }

        let existing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let closing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let worker = self.spawn_open_worker(path.clone(), existing_roots, closing_roots, false);
        let mut entry = ProjectEntry::new(path.clone());
        entry.mode = Mode::Opening(worker);
        entry.expanded = true;
        self.projects.push(entry);
        self.selected = Some(path);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    /// Retries an unavailable project on a background thread without touching already-open entries.
    pub(crate) fn start_retry_project(&mut self, index: usize, cx: &mut Context<Self>) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving)
            || index >= self.projects.len()
            || !matches!(self.projects[index].mode, Mode::Unavailable(_))
        {
            return;
        }
        let path = self.projects[index].root.clone();
        let existing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .enumerate()
            .filter(|(i, entry)| *i != index && !matches!(entry.mode, Mode::Closing(_)))
            .map(|(_, entry)| entry.root.clone())
            .collect();
        let closing_roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|entry| matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
            .collect();
        let worker = self.spawn_open_worker(path, existing_roots, closing_roots, true);
        self.projects[index].mode = Mode::Opening(worker);
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    /// Initializes a new project from Setup on a background thread (including optional copy-from,
    /// default seeding, and `Runner::spawn`) so clicking Create never freezes the UI.
    pub(crate) fn start_create_project(
        &mut self,
        root: PathBuf,
        request: project::CreateRequest,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.quit, Quit::Stopping | Quit::Leaving) {
            return;
        }
        let Some(index) = self.entry_index(&root) else {
            return;
        };
        if !matches!(self.projects[index].mode, Mode::Setup) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let backend = self.backend.clone();
        let app_db = self.app_db.clone();
        let wake = self.wake.clone();
        let wake_fail = self.wake.clone();
        let create_root = root.clone();
        if thread::Builder::new()
            .name("saio-project-create".into())
            .spawn(move || {
                let outcome = match project::create(&create_root, request) {
                    Ok(workspace) => {
                        if stop.load(Ordering::SeqCst) {
                            drop(workspace);
                            return;
                        }
                        let db = project::db_path(&create_root);
                        let b = (backend)(&create_root);
                        let runner = Runner::spawn(&db, &app_db, b.clone());
                        let threads =
                            ThreadSupervisor::spawn(&db, &app_db, &create_root, b.clone());
                        let wake_auto = wake.clone();
                        let automation = AutomationHandle::start(
                            db,
                            app_db.clone(),
                            create_root.clone(),
                            b,
                            Arc::new(move || wake_auto.notify()),
                        );
                        OpenOutcome::Opened(Box::new(OpenedWorkspace {
                            root: create_root,
                            automation,
                            runner,
                            threads,
                            workspace: Box::new(workspace),
                        }))
                    }
                    Err(error) => OpenOutcome::CreateFailed { error },
                };
                let _ = tx.send(outcome);
                wake.notify();
            })
            .is_err()
        {
            wake_fail.notify();
        }
        self.projects[index].mode = Mode::Opening(OpeningWorker {
            rx,
            creating: true,
            retrying: false,
            cancelled,
        });
        self.schedule_poll_if_needed(cx);
        cx.notify();
    }

    fn spawn_open_worker(
        &self,
        path: PathBuf,
        existing_roots: Vec<PathBuf>,
        closing_roots: Vec<PathBuf>,
        retrying: bool,
    ) -> OpeningWorker {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let backend = self.backend.clone();
        let app_db = self.app_db.clone();
        let wake = self.wake.clone();
        let wake_fail = self.wake.clone();
        if thread::Builder::new()
            .name("saio-project-open".into())
            .spawn(move || {
                let outcome = match project::canonical(&path) {
                    Err(error) => OpenOutcome::InvalidPath(error),
                    Ok(canon) => {
                        if stop.load(Ordering::SeqCst) {
                            return;
                        }
                        if closing_roots.iter().any(|closing| closing == &canon) {
                            OpenOutcome::Closing
                        } else if existing_roots.iter().any(|existing| existing == &canon) {
                            OpenOutcome::Duplicate(canon)
                        } else {
                            match project::open(&canon) {
                                Ok(workspace) => {
                                    if stop.load(Ordering::SeqCst) {
                                        drop(workspace);
                                        return;
                                    }
                                    let db = project::db_path(&canon);
                                    let b = (backend)(&canon);
                                    let runner = Runner::spawn(&db, &app_db, b.clone());
                                    let threads =
                                        ThreadSupervisor::spawn(&db, &app_db, &canon, b.clone());
                                    let wake_auto = wake.clone();
                                    let automation = AutomationHandle::start(
                                        db,
                                        app_db.clone(),
                                        canon.clone(),
                                        b,
                                        Arc::new(move || wake_auto.notify()),
                                    );
                                    OpenOutcome::Opened(Box::new(OpenedWorkspace {
                                        root: canon,
                                        automation,
                                        runner,
                                        threads,
                                        workspace: Box::new(workspace),
                                    }))
                                }
                                Err(Error::NotInitialized) => OpenOutcome::Setup { root: canon },
                                Err(error) => OpenOutcome::Unavailable { root: canon, error },
                            }
                        }
                    }
                };
                let _ = tx.send(outcome);
                wake.notify();
            })
            .is_err()
        {
            wake_fail.notify();
        }
        OpeningWorker {
            rx,
            creating: false,
            retrying,
            cancelled,
        }
    }

    pub(crate) fn ensure_recents_probe(&mut self) {
        if self.cached_recents.is_some() || self.recents_probe.is_some() {
            return;
        }
        if self.registry.projects.is_empty() {
            self.cached_recents = Some(Vec::new());
            return;
        }
        #[cfg(test)]
        {
            let valid = self
                .registry
                .projects
                .iter()
                .filter(|r| project::is_initialized(Path::new(&r.path)))
                .cloned()
                .collect();
            self.cached_recents = Some(valid);
        }
        #[cfg(not(test))]
        {
            let projects = self.registry.projects.clone();
            let wake = self.wake.clone();
            let (tx, rx) = mpsc::channel();
            if thread::Builder::new()
                .name("saio-recents-probe".into())
                .spawn(move || {
                    let valid: Vec<project::Recent> = projects
                        .into_iter()
                        .filter(|r| project::is_initialized(Path::new(&r.path)))
                        .collect();
                    let _ = tx.send(valid);
                    wake.notify();
                })
                .is_ok()
            {
                self.recents_probe = Some(rx);
            } else {
                self.cached_recents = Some(Vec::new());
            }
        }
    }

    pub(crate) fn recents_loaded(&self) -> bool {
        self.cached_recents.is_some()
    }

    pub(crate) fn valid_recents(&self) -> &[project::Recent] {
        self.cached_recents.as_deref().unwrap_or(&[])
    }

    pub(super) fn poll_recents_probe(&mut self) {
        let Some(rx) = &self.recents_probe else {
            return;
        };
        match rx.try_recv() {
            Ok(valid) => {
                self.cached_recents = Some(valid);
                self.recents_probe = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.cached_recents = Some(Vec::new());
                self.recents_probe = None;
            }
        }
    }

    pub(super) fn poll_folder_pick(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.skill_file_job {
            let outcome = match job {
                SkillFileJob::Import(rx) => match rx.try_recv() {
                    Ok(picked) => Some(Ok(picked)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(())),
                },
                SkillFileJob::Export { rx, .. } => match rx.try_recv() {
                    Ok(picked) => Some(Ok(picked)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(())),
                },
            };
            if let Some(outcome) = outcome {
                let job = self.skill_file_job.take();
                if self.quit == Quit::Idle
                    && let Ok(Some(path)) = outcome
                {
                    self.pending_activate = true;
                    match job {
                        Some(SkillFileJob::Import(_)) => self.finish_import_skill_file(&path, cx),
                        Some(SkillFileJob::Export { content, .. }) => {
                            self.finish_export_skill_file(&path, &content, cx);
                        }
                        None => {}
                    }
                }
            }
        }
        let Some(rx) = &self.folder_pick else {
            return;
        };
        match rx.try_recv() {
            Ok(picked) => {
                self.folder_pick = None;
                self.picking_folder = false;
                if self.quit == Quit::Idle {
                    self.pending_activate = true;
                    if let Some(path) = picked {
                        self.start_open_project(path, cx);
                    }
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.folder_pick = None;
                self.picking_folder = false;
            }
        }
    }

    fn restore_selection_after_remove(&mut self) {
        self.selected = None;
        if let Some(root) = self
            .projects
            .iter()
            .find(|entry| !matches!(entry.mode, Mode::Closing(_)))
            .map(|entry| entry.root.clone())
        {
            self.select(root);
        }
    }

    fn select_or_restore(&mut self, root: PathBuf) {
        self.selected = None;
        self.select(root);
        if self.selected.is_none() {
            self.restore_selection_after_remove();
        }
    }

    pub(super) fn poll_opening_projects(&mut self) {
        let mut i = 0;
        while i < self.projects.len() {
            let received = match &self.projects[i].mode {
                Mode::Opening(worker) => match worker.rx.try_recv() {
                    Ok(outcome) => Some((Ok(outcome), worker.creating, worker.retrying)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some((Err(()), worker.creating, worker.retrying))
                    }
                },
                _ => None,
            };
            let Some((result, creating, retrying)) = received else {
                i += 1;
                continue;
            };

            let old_root = self.projects[i].root.clone();
            let was_selected = self.selected.as_ref() == Some(&old_root);

            match result {
                Ok(OpenOutcome::Opened(opened)) => {
                    let OpenedWorkspace {
                        root,
                        automation,
                        runner,
                        threads,
                        workspace,
                    } = *opened;
                    let other_idx = self.projects.iter().enumerate().position(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if let Some(other) = other_idx {
                        if matches!(self.projects[other].mode, Mode::Unavailable(_)) {
                            // Prefer the live opened workspace over a stale/racing Unavailable entry.
                            let other_selected = self.selected.as_ref() == Some(&root);
                            self.projects.remove(other);
                            if other < i {
                                i -= 1;
                            }
                            self.projects[i].root = root.clone();
                            self.projects[i].expanded = was_selected || other_selected;
                            if was_selected || other_selected {
                                self.selected = Some(root);
                            }
                            self.attach_opened(i, *workspace, runner, threads, automation);
                            self.bump_search_revision();
                            self.save_session();
                            i += 1;
                            continue;
                        }
                        let wake = self.wake.clone();
                        thread::spawn(move || {
                            drop(automation);
                            drop(runner);
                            drop(threads);
                            drop(workspace);
                            wake.notify();
                        });
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].expanded = was_selected;
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.attach_opened(i, *workspace, runner, threads, automation);
                    self.bump_search_revision();
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::Setup { root }) => {
                    let duplicate_elsewhere = self.projects.iter().enumerate().any(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if duplicate_elsewhere {
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].mode = Mode::Setup;
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.ensure_recents_probe();
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::Unavailable { root, error }) => {
                    let duplicate_elsewhere = self.projects.iter().enumerate().any(|(j, entry)| {
                        j != i && entry.root == root && !matches!(entry.mode, Mode::Closing(_))
                    });
                    if duplicate_elsewhere {
                        self.projects.remove(i);
                        if was_selected {
                            self.select_or_restore(root);
                        }
                        continue;
                    }
                    self.projects[i].root = root.clone();
                    self.projects[i].mode = Mode::Unavailable(error);
                    if was_selected {
                        self.selected = Some(root);
                    }
                    self.save_session();
                    i += 1;
                }
                Ok(OpenOutcome::CreateFailed { error }) => {
                    self.projects[i].mode = Mode::Setup;
                    self.toasts
                        .push(ui::error_text(self.locale, &error), Tone::Danger);
                    i += 1;
                }
                Ok(OpenOutcome::Duplicate(canon)) => {
                    self.projects.remove(i);
                    if was_selected {
                        self.select_or_restore(canon);
                    }
                }
                Ok(OpenOutcome::Closing) => {
                    if retrying {
                        self.projects[i].mode = Mode::Unavailable(Error::Locked);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                    }
                    self.toasts
                        .push(self.locale.text("nav.project_closing"), Tone::Warning);
                }
                Ok(OpenOutcome::InvalidPath(error)) => {
                    self.cached_recents = None;
                    self.recents_probe = None;
                    if retrying {
                        self.projects[i].mode = Mode::Unavailable(error);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                    }
                }
                Err(()) => {
                    let error = Error::Validation("invalid_state");
                    if creating {
                        self.projects[i].mode = Mode::Setup;
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                        i += 1;
                    } else if retrying {
                        self.projects[i].mode = Mode::Unavailable(error);
                        i += 1;
                    } else {
                        self.projects.remove(i);
                        if was_selected {
                            self.restore_selection_after_remove();
                        }
                        self.toasts
                            .push(ui::error_text(self.locale, &error), Tone::Danger);
                    }
                }
            }
        }
    }

    pub(crate) fn refresh_project_summary(&mut self, root: &Path) {
        if let Some(index) = self.entry_index(root) {
            self.projects[index].refresh_summary(self.locale);
        }
    }
}
