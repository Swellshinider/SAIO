use super::*;

impl ProjectEntry {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            automation: None,
            runner: None,
            threads: None,
            mode: Mode::Setup,
            tab: Tab::Threads,
            settings_tab: SettingsTab::Policies,
            screens: Screens::default(),
            setup: ui::setup::State::default(),
            live: false,
            run_live: false,
            thread_live: false,
            working: 0,
            attention_count: 0,
            run_attention: 0,
            thread_attention: 0,
            sidebar_threads: Vec::new(),
            sidebar_archived_threads: Vec::new(),
            sidebar_total_threads: 0,
            sidebar_total_archived_threads: 0,
            sidebar_threads_expanded: false,
            sidebar_threads_limit: SIDEBAR_RUNS_PAGE,
            sidebar_runs: Vec::new(),
            sidebar_total_runs: 0,
            sidebar_open_tasks: 0,
            inbox_tasks: Vec::new(),
            sidebar_runs_limit: SIDEBAR_RUNS_PAGE,
            attention_items: Vec::new(),
            admitting: false,
            wired: false,
            drawn: None,
            expanded: false,
        }
    }

    pub(crate) fn name(&self) -> String {
        match &self.mode {
            Mode::Project(ws) => ws.info.name.clone(),
            _ => self.root.file_name().map_or_else(
                || self.root.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        }
    }

    pub(crate) fn status(&self, locale: Locale) -> Option<&str> {
        match &self.mode {
            Mode::Opening(worker) if worker.creating => Some(locale.text("nav.project_creating")),
            Mode::Opening(_) => Some(locale.text("nav.project_opening")),
            Mode::Setup => Some(locale.text("nav.project_loading")),
            Mode::Unavailable(Error::Locked) => Some(locale.text("nav.project_locked")),
            Mode::Unavailable(_) => Some(locale.text("nav.project_unavailable")),
            Mode::Closing(_) => Some(locale.text("nav.project_closing")),
            Mode::Project(_) if self.attention_count > 0 => {
                Some(locale.text("runs.status.awaiting_approval"))
            }
            Mode::Project(_) if self.live => Some(locale.text("runs.status.running")),
            Mode::Project(_) => None,
        }
    }

    /// A workflow run is active or preparing.
    pub(crate) fn run_in_progress(&self) -> bool {
        let (Some(runner), Mode::Project(ws)) = (&self.runner, &self.mode) else {
            return false;
        };
        runner.admitting() || ws.store.active_run().map_or(true, |run| run.is_some())
    }

    /// A thread turn is active, awaiting approval, or being admitted.
    pub(crate) fn thread_in_progress(&self) -> bool {
        let (Some(sup), Mode::Project(ws)) = (&self.threads, &self.mode) else {
            return false;
        };
        sup.busy() || ws.store.has_active_thread().unwrap_or(true)
    }

    /// Either a workflow run or an interactive thread turn is active (gates close confirmation).
    pub(crate) fn work_in_progress(&self) -> bool {
        self.run_in_progress() || self.thread_in_progress()
    }

    pub(crate) fn refresh_summary(&mut self, locale: Locale) {
        let Mode::Project(ws) = &self.mode else {
            self.live = false;
            self.run_live = false;
            self.thread_live = false;
            self.working = 0;
            self.attention_count = 0;
            self.run_attention = 0;
            self.thread_attention = 0;
            self.sidebar_threads.clear();
            self.sidebar_archived_threads.clear();
            self.sidebar_total_threads = 0;
            self.sidebar_total_archived_threads = 0;
            self.sidebar_runs.clear();
            self.sidebar_total_runs = 0;
            self.sidebar_open_tasks = 0;
            self.inbox_tasks.clear();
            self.attention_items.clear();
            return;
        };

        let project_root = self.root.clone();
        let project_name = ws.info.name.clone();
        let run_limit = self.sidebar_runs_limit;
        let thread_limit = self.sidebar_threads_limit;

        let snapshot = ws.store.snapshot(|store| {
            let recent = store.recent_runs(run_limit)?;
            let all_threads = store.recent_threads(usize::MAX, true)?;
            let active_threads = store.active_threads().unwrap_or_default();
            let mut thread_approvals = Vec::new();
            // Only a non-archived thread asking for an approval has a transcript worth reading here.
            let git_waiting = store.threads_with_pending_git_job().unwrap_or_default();
            let mut live_threads = Vec::new();
            let mut archived_threads = Vec::new();
            for th in all_threads.threads {
                if th.archived {
                    archived_threads.push(th);
                    continue;
                }
                if (th.status == ThreadStatus::AwaitingApproval || git_waiting.contains(&th.id))
                    && let Ok((items, _)) = store.thread_items_lenient(&th.id)
                {
                    for item in items {
                        let description = match item.kind {
                            ThreadItemKind::Approval {
                                status: ThreadApprovalStatus::Pending,
                                description,
                                ..
                            } => Some(description),
                            ThreadItemKind::GitJob {
                                status: GitJobStatus::Pending,
                                action,
                                branch,
                                ..
                            } => Some(locale.format(
                                match action {
                                    GitJobAction::Push => "threads.git.confirm_push",
                                    GitJobAction::PullRequest => "threads.git.confirm_pull_request",
                                },
                                &[("branch", &branch)],
                            )),
                            _ => None,
                        };
                        if let Some(description) = description {
                            thread_approvals.push((
                                th.id.clone(),
                                th.title.clone(),
                                description,
                                item.created_at,
                            ));
                        }
                    }
                }
                live_threads.push(th);
            }
            let total_live_threads = live_threads.len();
            let total_archived_threads = archived_threads.len();
            live_threads.truncate(thread_limit);
            archived_threads.truncate(thread_limit);
            let open_tasks = store
                .tasks()
                .map(|list| {
                    list.into_iter()
                        .filter(|t| t.status != TaskStatus::Done)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let active_res = store.active_run();
            let active_live = active_res.as_ref().map_or(true, Option::is_some);
            let active = active_res.ok().flatten();
            let active_approvals = match &active {
                Some(run) => store
                    .approvals_lenient(&run.id)
                    .map(|(list, _)| {
                        list.into_iter()
                            .filter(|a| a.status == ApprovalStatus::Pending)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            Ok((
                recent,
                live_threads,
                total_live_threads,
                archived_threads,
                total_archived_threads,
                active_threads,
                thread_approvals,
                open_tasks,
                active_live,
                active,
                active_approvals,
            ))
        });

        let Ok((
            recent,
            live_threads,
            total_live_threads,
            archived_threads,
            total_archived_threads,
            active_threads,
            thread_approvals,
            open_tasks,
            active_live,
            active,
            active_approvals,
        )) = snapshot
        else {
            self.run_live = self.run_in_progress();
            self.thread_live = self.thread_in_progress();
            self.live = self.run_live || self.thread_live;
            return;
        };

        let run_live = self.runner.as_ref().is_some_and(Runner::admitting) || active_live;
        let thread_live =
            self.threads.as_ref().is_some_and(ThreadSupervisor::busy) || !active_threads.is_empty();
        self.run_live = run_live;
        self.thread_live = thread_live;
        self.live = run_live || thread_live;
        // The whole list, not the page the sidebar shows, and no run or turn that only waits.
        let turns = active_threads
            .iter()
            .filter(|th| th.status == ThreadStatus::Running)
            .count();
        let running = self.runner.as_ref().is_some_and(Runner::admitting)
            || active
                .as_ref()
                .is_some_and(|run| matches!(run.status, RunStatus::Queued | RunStatus::Running));
        self.working = turns + usize::from(running);
        self.sidebar_open_tasks = open_tasks.len();
        self.inbox_tasks = open_tasks;
        self.sidebar_total_runs = recent.total;
        self.sidebar_total_threads = total_live_threads;
        self.sidebar_total_archived_threads = total_archived_threads;

        let mut items = Vec::new();
        let mut active_attention = 0usize;
        let mut run_attention = 0usize;
        let mut thread_attention = 0usize;
        let active_id = active.as_ref().map(|r| r.id.clone());

        let mut thread_attn_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (tid, title, desc, at) in thread_approvals {
            active_attention += 1;
            thread_attention += 1;
            *thread_attn_counts.entry(tid.clone()).or_insert(0) += 1;
            let preview: String = logs::plain(&desc).chars().take(100).collect();
            items.push(AttentionItem {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                run_id: String::new(),
                task_title: title,
                kind: AttentionKind::ThreadApproval {
                    thread_id: tid,
                    preview,
                },
                at,
            });
        }

        if let Some(run) = &active {
            for ap in &active_approvals {
                active_attention += 1;
                run_attention += 1;
                items.push(AttentionItem {
                    project_root: project_root.clone(),
                    project_name: project_name.clone(),
                    run_id: run.id.clone(),
                    task_title: run.task.title.clone(),
                    kind: AttentionKind::Approval {
                        action: ap.action,
                        node_id: ap.node_id.clone(),
                    },
                    at: ap.requested_at.clone(),
                });
            }
            for node in &run.nodes {
                if node.status == NodeStatus::AwaitingAnswer {
                    for inst in &node.agent_instances {
                        if let Some(q) = inst.question.as_deref() {
                            active_attention += 1;
                            run_attention += 1;
                            let preview: String = logs::plain(q).chars().take(100).collect();
                            items.push(AttentionItem {
                                project_root: project_root.clone(),
                                project_name: project_name.clone(),
                                run_id: run.id.clone(),
                                task_title: run.task.title.clone(),
                                kind: AttentionKind::Question {
                                    node_id: node.node_id.clone(),
                                    preview,
                                },
                                at: run.updated_at.clone(),
                            });
                        }
                    }
                }
                if node
                    .agent_instances
                    .iter()
                    .any(|a| a.status == InstanceStatus::AwaitingResume)
                {
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: run.task.title.clone(),
                        kind: AttentionKind::InterruptedAgent {
                            node_id: node.node_id.clone(),
                        },
                        at: run.updated_at.clone(),
                    });
                }
            }
        }

        // Also surface recoverable interrupted runs in the Inbox.
        for run in &recent.runs {
            if run.status != RunStatus::Interrupted {
                continue;
            }
            for node in &run.nodes {
                if node
                    .agent_instances
                    .iter()
                    .any(|a| a.status == InstanceStatus::AwaitingResume)
                {
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: run.task.title.clone(),
                        kind: AttentionKind::InterruptedAgent {
                            node_id: node.node_id.clone(),
                        },
                        at: run.updated_at.clone(),
                    });
                }
            }
        }

        self.attention_count = active_attention;
        self.run_attention = run_attention;
        self.thread_attention = thread_attention;
        self.attention_items = items;
        self.sidebar_threads = live_threads
            .into_iter()
            .map(|th| {
                let attn = thread_attn_counts.get(&th.id).copied().unwrap_or(0);
                SidebarThread {
                    id: th.id,
                    title: th.title,
                    profile_name: th.profile_name,
                    status: th.status,
                    archived: th.archived,
                    updated_at: th.updated_at,
                    attention_count: attn,
                }
            })
            .collect();
        self.sidebar_archived_threads = archived_threads
            .into_iter()
            .map(|th| SidebarThread {
                id: th.id,
                title: th.title,
                profile_name: th.profile_name,
                status: th.status,
                archived: th.archived,
                updated_at: th.updated_at,
                attention_count: 0,
            })
            .collect();
        self.sidebar_runs = recent
            .runs
            .into_iter()
            .map(|run| {
                let attn = if active_id.as_deref() == Some(run.id.as_str()) {
                    run_attention
                } else {
                    0
                };
                SidebarRun {
                    blocked: run.is_blocked(),
                    cost_unreported: run.cost_unreported(),
                    id: run.id,
                    task_title: run.task.title,
                    workflow_name: run.flow.name,
                    status: run.status,
                    created_at: run.created_at,
                    cost_usd: run.totals.cost_usd,
                    attention_count: attn,
                }
            })
            .collect();
    }

    pub(super) fn wire(&mut self, wake: &Arc<WakeSignal>) {
        if !self.wired && (self.runner.is_some() || self.threads.is_some()) {
            if let Some(runner) = &self.runner {
                let wake = wake.clone();
                runner.on_notice(Arc::new(move || wake.notify()));
            }
            if let Some(threads) = &self.threads {
                let wake = wake.clone();
                threads.on_notice(Arc::new(move || wake.notify()));
            }
            self.wired = true;
        }
    }

    /// Takes what the runner and thread supervisor report; returns `(cadence, changed)`.
    pub(super) fn tick(
        &mut self,
        wake: &Arc<WakeSignal>,
        locale: Locale,
        toasts: &mut Toasts,
    ) -> (Option<Duration>, bool) {
        self.wire(wake);
        let next_poll: Option<Duration> = None;
        let mut changed = false;

        if let Some(runner) = &self.runner {
            for notice in runner.notices() {
                changed = true;
                match notice {
                    Notice::ThreadRunStarted { run_id, thread_id } => {
                        if let (Some(automation), Mode::Project(ws)) =
                            (&self.automation, &self.mode)
                            && let Ok(run) = ws.store.run(&run_id)
                        {
                            automation.notify_run_started(run.id.clone(), run.task.id.clone());
                            automation.notify_run_status(run.id, run.status, run.task.id);
                        }
                        self.screens.runs.changed(&run_id);
                        self.screens.tasks.refresh();
                        self.screens.threads.on_thread_run_started(thread_id);
                    }
                    Notice::Changed(id) => {
                        if let (Some(automation), Mode::Project(ws)) =
                            (&self.automation, &self.mode)
                            && let Ok(run) = ws.store.run(&id)
                        {
                            automation.notify_run_started(run.id.clone(), run.task.id.clone());
                            automation.notify_run_status(run.id, run.status, run.task.id);
                        }
                        self.screens.runs.changed(&id);
                        self.screens.tasks.refresh();
                        self.screens.threads.on_run_changed(&id);
                    }
                    Notice::Failed(error) => {
                        if let Some(automation) = &self.automation {
                            automation.notify_start_refused(error.code().to_owned());
                        }
                        let text = ui::error_text(locale, &error);
                        toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                        self.screens.runs.problem(error.code());
                        self.screens.runs.refused();
                        self.screens.threads.on_run_failed();
                        if self.tab == Tab::Threads {
                            self.screens.threads.problem(error.code());
                        }
                    }
                }
            }
        }
        let automation_notices = self
            .automation
            .as_ref()
            .map(AutomationHandle::drain_notices)
            .unwrap_or_default();
        for notice in automation_notices {
            changed = true;
            match notice {
                AutomationNotice::TriggerRun {
                    task_id,
                    workflow_id,
                } => {
                    let started = self
                        .runner
                        .as_ref()
                        .ok_or(Error::Validation("invalid_state"))
                        .and_then(|runner| runner.start(&task_id, &workflow_id));
                    if let Err(err) = started
                        && let Some(automation) = &self.automation
                    {
                        automation.notify_start_refused(err.code().to_owned());
                    }
                }
                AutomationNotice::Changed => {
                    self.screens.runs.automation_changed();
                    self.screens.tasks.refresh();
                }
            }
        }
        let notices = self
            .threads
            .as_ref()
            .map(|threads| threads.notices().collect::<Vec<_>>())
            .unwrap_or_default();
        for notice in notices {
            changed = true;
            self.thread_notice(notice, locale, toasts);
        }

        let run_admitting = self.runner.as_ref().is_some_and(Runner::admitting);
        let thread_busy = self.threads.as_ref().is_some_and(ThreadSupervisor::busy);
        let admitting = run_admitting || thread_busy;
        let refreshed = self.admitting != admitting || changed;
        if refreshed {
            self.refresh_summary(locale);
        }
        self.admitting = admitting;
        let cadence = if admitting {
            Some(FAST_POLL)
        } else if self.live {
            Some(next_poll.map_or(LIVE_POLL, |p| p.min(LIVE_POLL)))
        } else {
            next_poll
        };
        (cadence, refreshed)
    }

    pub(super) fn thread_notice(
        &mut self,
        notice: ThreadNotice,
        locale: Locale,
        toasts: &mut Toasts,
    ) {
        match notice {
            ThreadNotice::Created(id) => {
                self.screens.threads.on_thread_created(id);
                self.screens.tasks.refresh();
            }
            ThreadNotice::Changed(id) => {
                self.screens.threads.changed(&id);
            }
            ThreadNotice::Archived(id) => {
                self.screens.threads.on_thread_archived(&id);
                self.screens.tasks.refresh();
            }
            ThreadNotice::Deleted(id) => {
                self.screens.threads.on_thread_archived(&id);
                self.screens.tasks.refresh();
                toasts.push(locale.text("threads.deleted"), Tone::Success);
            }
            ThreadNotice::Changes { thread_id, changes } => {
                self.screens.threads.changes.on_changes(&thread_id, changes);
            }
            ThreadNotice::Diff { thread_id, diff } => {
                self.screens.threads.changes.on_diff(&thread_id, diff);
            }
            ThreadNotice::Files {
                thread_id,
                files,
                truncated,
            } => {
                self.screens
                    .threads
                    .on_files(thread_id.as_deref(), files, truncated);
            }
            ThreadNotice::Failed {
                thread_id,
                error,
                restore_text,
                restore_attachments,
            } => {
                let text = ui::error_text(locale, &error);
                toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                if let Some(id) = thread_id.as_deref() {
                    self.screens.threads.changes.failed(id, error.code());
                }
                if thread_id.as_deref() == self.screens.threads.shown_thread_id() {
                    self.screens.threads.problem(error.code());
                }
                if let Some(draft) = restore_text {
                    self.screens.threads.restore_failed_draft(
                        thread_id.as_deref(),
                        draft,
                        restore_attachments,
                    );
                } else if thread_id.is_none() {
                    self.screens.threads.on_start_failed();
                }
                if let Some(id) = thread_id {
                    self.screens.threads.changed(&id);
                }
            }
        }
    }

    pub(super) fn stop(&mut self, wake: &Arc<WakeSignal>) {
        match &self.mode {
            Mode::Project(_) => {
                let Mode::Project(workspace) = std::mem::replace(&mut self.mode, Mode::Setup)
                else {
                    unreachable!()
                };
                let automation = self.automation.take();
                let runner = self.runner.take();
                let threads = self.threads.take();
                if let Some(automation) = &automation {
                    automation.request_shutdown();
                }
                if let Some(runner) = &runner {
                    runner.request_shutdown();
                }
                if let Some(threads) = &threads {
                    threads.request_shutdown();
                }
                self.live = false;
                self.run_live = false;
                self.thread_live = false;
                self.working = 0;
                self.attention_count = 0;
                self.run_attention = 0;
                self.thread_attention = 0;
                self.sidebar_threads.clear();
                self.sidebar_archived_threads.clear();
                self.sidebar_runs.clear();
                self.attention_items.clear();
                let wake = wake.clone();
                self.mode = Mode::Closing(thread::spawn(move || {
                    drop(automation);
                    drop(runner);
                    drop(threads);
                    drop(workspace);
                    wake.notify();
                }));
            }
            Mode::Opening(_) => {
                let Mode::Opening(worker) = std::mem::replace(&mut self.mode, Mode::Setup) else {
                    unreachable!()
                };
                worker.cancelled.store(true, Ordering::SeqCst);
                self.live = false;
                self.run_live = false;
                self.thread_live = false;
                self.working = 0;
                self.attention_count = 0;
                self.run_attention = 0;
                self.thread_attention = 0;
                self.sidebar_threads.clear();
                self.sidebar_archived_threads.clear();
                self.sidebar_runs.clear();
                self.attention_items.clear();
                let wake = wake.clone();
                self.mode = Mode::Closing(thread::spawn(move || {
                    if let Ok(OpenOutcome::Opened(opened)) = worker.rx.recv() {
                        drop(opened);
                    }
                    wake.notify();
                }));
            }
            _ => {}
        }
    }
}
