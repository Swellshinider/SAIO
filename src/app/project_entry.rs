use super::*;
use crate::model::AutomationPhase;

/// Starts what a trigger fired and records when, for the Automations screen.
fn fire(
    store: &Store,
    runner: &Runner,
    screen: &mut ui::runs::State,
    fired: crate::run::triggers::FiredTrigger,
) {
    let _ = store.mark_trigger_fired(&fired.trigger_id);
    let _ = runner.start_trigger(fired);
    screen.mark_stale();
}

impl ProjectEntry {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            automation: None,
            runner: None,
            threads: None,
            triggers: crate::run::triggers::TriggerEvaluator::default(),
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
            start_errors: Vec::new(),
            next_start_error_id: 1,
            cached_tool_policy: None,
            policy_gen: 0,
            admitting: false,
            wired: false,
            drawn: None,
            expanded: false,
        }
    }

    /// Records a refused workflow start so it stays visible in Inbox until dismissed or a run
    /// of that workflow succeeds. Deduplicates identical entries and keeps at most 5.
    pub(crate) fn record_start_refusal(
        &mut self,
        flow_id: String,
        flow_name: String,
        refusal: ui::runs::Refusal,
    ) {
        self.start_errors
            .retain(|e| !(e.flow_id == flow_id && e.refusal == refusal));
        let id = self.next_start_error_id;
        self.next_start_error_id = self.next_start_error_id.saturating_add(1);
        let at = match &self.mode {
            Mode::Project(ws) => ws.store.now().unwrap_or_default(),
            _ => String::new(),
        };
        self.start_errors.insert(
            0,
            StartErrorRecord {
                id,
                flow_id,
                flow_name,
                refusal,
                at,
            },
        );
        self.start_errors.truncate(5);
    }

    pub(crate) fn dismiss_start_error(&mut self, id: u64) {
        self.start_errors.retain(|e| e.id != id);
    }

    /// Updates the cached `ToolPolicy` without querying SQLite per frame.
    pub(crate) fn set_cached_tool_policy(&mut self, policy: crate::model::ToolPolicy) {
        if self.cached_tool_policy.as_ref() != Some(&policy) {
            self.cached_tool_policy = Some(policy);
            self.policy_gen = self.policy_gen.wrapping_add(1);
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
            self.cached_tool_policy = None;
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
            let active_res = store.active_runs();
            let active_live = active_res.as_ref().map_or(true, |list| !list.is_empty());
            let active_list = active_res.unwrap_or_default();
            let mut active_approvals: Vec<(String, Vec<crate::model::Approval>)> = Vec::new();
            for run in &active_list {
                let pending = store
                    .approvals_lenient(&run.id)
                    .map(|(list, _)| {
                        list.into_iter()
                            .filter(|a| a.status == ApprovalStatus::Pending)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if !pending.is_empty() {
                    active_approvals.push((run.id.clone(), pending));
                }
            }
            let tool_policy = store.tool_policy().ok();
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
                active_list,
                active_approvals,
                tool_policy,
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
            active_list,
            active_approvals,
            tool_policy,
        )) = snapshot
        else {
            self.run_live = self.run_in_progress();
            self.thread_live = self.thread_in_progress();
            self.live = self.run_live || self.thread_live;
            return;
        };
        if let Some(policy) = tool_policy {
            self.set_cached_tool_policy(policy);
        }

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
        let running = usize::from(self.runner.as_ref().is_some_and(Runner::admitting))
            + active_list
                .iter()
                .filter(|run| matches!(run.status, RunStatus::Queued | RunStatus::Running))
                .count();
        self.working = turns + running;
        self.sidebar_open_tasks = open_tasks.len();
        self.inbox_tasks = open_tasks;
        self.sidebar_total_runs = recent.total;
        self.sidebar_total_threads = total_live_threads;
        self.sidebar_total_archived_threads = total_archived_threads;

        let mut items = Vec::new();
        let mut active_attention = 0usize;
        let mut run_attention = 0usize;
        let mut thread_attention = 0usize;
        let mut run_attn_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();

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

        for run in &active_list {
            let title = run.display_title();
            if let Some((_, list)) = active_approvals.iter().find(|(rid, _)| rid == &run.id) {
                for ap in list {
                    active_attention += 1;
                    run_attention += 1;
                    *run_attn_counts.entry(run.id.clone()).or_insert(0) += 1;
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: title.clone(),
                        kind: AttentionKind::Approval {
                            action: ap.action,
                            node_id: ap.node_id.clone(),
                        },
                        at: ap.requested_at.clone(),
                    });
                }
            }
            for node in &run.nodes {
                if node.status == NodeStatus::Blocked {
                    active_attention += 1;
                    run_attention += 1;
                    *run_attn_counts.entry(run.id.clone()).or_insert(0) += 1;
                    items.push(AttentionItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        run_id: run.id.clone(),
                        task_title: title.clone(),
                        kind: AttentionKind::BlockedStep {
                            node_id: node.node_id.clone(),
                        },
                        at: run.updated_at.clone(),
                    });
                }
                if node.status == NodeStatus::AwaitingAnswer {
                    for inst in &node.agent_instances {
                        if let Some(q) = inst.question.as_deref() {
                            active_attention += 1;
                            run_attention += 1;
                            *run_attn_counts.entry(run.id.clone()).or_insert(0) += 1;
                            let preview: String = logs::plain(q).chars().take(100).collect();
                            items.push(AttentionItem {
                                project_root: project_root.clone(),
                                project_name: project_name.clone(),
                                run_id: run.id.clone(),
                                task_title: title.clone(),
                                kind: AttentionKind::Question {
                                    node_id: node.node_id.clone(),
                                    preview,
                                },
                                at: run.updated_at.clone(),
                            });
                        }
                    }
                }
            }
        }

        for err in &self.start_errors {
            active_attention += 1;
            run_attention += 1;
            items.push(AttentionItem {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                run_id: String::new(),
                task_title: err.flow_name.clone(),
                kind: AttentionKind::RunStartFailed {
                    id: err.id,
                    refusal: err.refusal.clone(),
                },
                at: err.at.clone(),
            });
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
                let attn = run_attn_counts.get(&run.id).copied().unwrap_or(0);
                let title = run.display_title();
                SidebarRun {
                    blocked: run.is_blocked(),
                    cost_unreported: run.cost_unreported(),
                    id: run.id,
                    task_title: title,
                    workflow_name: run.flow.name,
                    status: run.status,
                    created_at: run.created_at,
                    cost_usd: run.totals.cost_usd,
                    attention_count: attn,
                }
            })
            .collect();
    }

    pub(super) fn counting_down(&self) -> bool {
        self.automation
            .as_ref()
            .is_some_and(|a| matches!(a.status().phase, AutomationPhase::Waiting { .. }))
    }

    pub(super) fn wire(&mut self, wake: &Arc<WakeSignal>) {
        if !self.wired && (self.runner.is_some() || self.threads.is_some()) {
            if let Some(runner) = &self.runner {
                self.triggers.self_writes = runner.self_writes();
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

    /// Takes what the runner and thread supervisor report; returns `(cadence, changed, config_changed)`.
    pub(super) fn tick(
        &mut self,
        wake: &Arc<WakeSignal>,
        locale: Locale,
        toasts: &mut Toasts,
    ) -> (Option<Duration>, bool, bool) {
        self.wire(wake);
        let mut next_poll: Option<Duration> = None;
        let mut changed = false;
        let mut config_changed = false;

        let runner_notices = self
            .runner
            .as_ref()
            .map(|runner| runner.notices().collect::<Vec<_>>())
            .unwrap_or_default();
        for notice in runner_notices {
            changed = true;
            // A refusal the picker repeats is not said again.
            let mut said = false;
            // Only a refused claim concerns the picker.
            let claim = matches!(notice, Notice::StartRefused { claim: true, .. });
            let background = matches!(
                notice,
                Notice::BackgroundFailed(_)
                    | Notice::StartRefused {
                        background: true,
                        ..
                    }
            );
            if let Notice::StartRefused {
                error, claim: true, ..
            } = &notice
                && let Some(automation) = &self.automation
            {
                said = error.code() != "task_not_open" && !automation.new_refusal(error.code());
                automation.notify_start_refused(error.code().to_owned());
            }
            match notice {
                Notice::ThreadRunStarted {
                    run_id,
                    thread_id,
                    operator,
                } => {
                    if let Mode::Project(ws) = &self.mode
                        && let Ok(run) = ws.store.run(&run_id)
                    {
                        self.start_errors.retain(|e| e.flow_id != run.flow.id);
                        if let (Some(automation), Some(task_id)) =
                            (&self.automation, run.task_id().map(str::to_owned))
                        {
                            automation.notify_run_started(run.id.clone(), task_id.clone());
                            automation.notify_run_status(run.id, run.status, task_id);
                        }
                    }
                    if operator {
                        // The start dialog and Run now leave the operator on Automations.
                        if self.tab == Tab::Runs && self.screens.runs.following() {
                            // Selected, not followed: that would clear the composer draft,
                            // which this start never used.
                            self.tab = Tab::Threads;
                            self.screens.threads.select_thread(thread_id.clone());
                        }
                        self.screens.runs.changed();
                    } else {
                        self.screens.runs.mark_stale();
                    }
                    self.screens.tasks.refresh();
                    self.screens.threads.on_run_changed(&run_id);
                    self.screens
                        .threads
                        .on_thread_run_started(thread_id, operator);
                }
                notice @ (Notice::Changed(_) | Notice::Started(_)) => {
                    // Only a run the operator asked for stops being awaited.
                    let (id, started) = match notice {
                        Notice::Started(id) => (id, true),
                        Notice::Changed(id) => (id, false),
                        _ => unreachable!(),
                    };
                    if let Mode::Project(ws) = &self.mode
                        && let Ok(run) = ws.store.run(&id)
                    {
                        if started {
                            self.start_errors.retain(|e| e.flow_id != run.flow.id);
                        }
                        if let (Some(automation), Some(task_id)) =
                            (&self.automation, run.task_id().map(str::to_owned))
                        {
                            automation.notify_run_started(run.id.clone(), task_id.clone());
                            automation.notify_run_status(run.id.clone(), run.status, task_id);
                        }
                        if matches!(run.status, RunStatus::Succeeded | RunStatus::Failed)
                            && let Some(runner) = &self.runner
                        {
                            let fired = self.triggers.on_run_finished(
                                &ws.store,
                                &run.id,
                                &run.flow.id,
                                run.status,
                                &run.trigger.chain,
                            );
                            for trig in fired {
                                fire(&ws.store, runner, &mut self.screens.runs, trig);
                            }
                        }
                    }
                    if started {
                        self.screens.runs.changed();
                    } else {
                        self.screens.runs.mark_stale();
                    }
                    self.screens.tasks.refresh();
                    self.screens.threads.on_run_changed(&id);
                }
                Notice::StartQueued => {
                    // It starts later, on its own: nothing waits to move to it.
                    self.screens.runs.refused();
                    self.screens.runs.mark_stale();
                }
                Notice::QueueChanged => {
                    self.screens.runs.mark_stale();
                }
                Notice::StartRefused {
                    error,
                    issue,
                    flow_id,
                    flow_name,
                    ..
                } => {
                    if error.code() == "task_not_open" {
                        continue;
                    }
                    let refusal = issue
                        .as_ref()
                        .map(ui::runs::Refusal::for_permission)
                        .unwrap_or_else(|| ui::runs::Refusal::for_error(error.code()));
                    let title = flow_name
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| {
                            if error.code() == "workflow_not_found" {
                                locale.text("runs.page.deleted_workflow").to_owned()
                            } else {
                                flow_id.clone()
                            }
                        });
                    self.record_start_refusal(flow_id, title, refusal.clone());
                    if !said {
                        let text = refusal.text(locale);
                        toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                    }
                    if !claim {
                        self.screens.runs.refusal(&refusal);
                    }
                    self.screens.runs.mark_stale();
                    if !background && !claim {
                        self.screens.runs.refused();
                        self.screens.threads.on_run_failed();
                    }
                    if self.tab == Tab::Threads {
                        self.screens.threads.refusal(refusal);
                    }
                }
                Notice::Failed(error) | Notice::BackgroundFailed(error) => {
                    // Only the picker claims a task, and losing that race is not the
                    // operator's problem: it looks again at the next check.
                    if error.code() == "task_not_open" {
                        continue;
                    }
                    if !said {
                        let text = ui::error_text(locale, &error);
                        toasts.push(format!("{} · {text}", self.name()), Tone::Danger);
                    }
                    // A refused claim is said by the task automation itself.
                    if !claim {
                        self.screens.runs.problem(error.code());
                    }
                    self.screens.runs.mark_stale();
                    // Only the task automation claims, so a refused claim is background too.
                    if !background && !claim {
                        self.screens.runs.refused();
                        self.screens.threads.on_run_failed();
                    }
                    if self.tab == Tab::Threads {
                        self.screens.threads.problem(error.code());
                    }
                }
            }
        }
        if let (Mode::Project(ws), Some(runner)) = (&self.mode, &self.runner) {
            let denied = ws
                .store
                .tool_policy()
                .map(|p| p.denied_paths)
                .unwrap_or_default();
            let fired =
                self.triggers
                    .poll(&self.root, &ws.store, &denied, std::time::Instant::now());
            for trig in fired {
                changed = true;
                fire(&ws.store, runner, &mut self.screens.runs, trig);
            }
            if crate::run::triggers::TriggerEvaluator::has_active_triggers(&ws.store) {
                next_poll = Some(Duration::from_secs(2));
                if let Some((head_sig, kind)) =
                    crate::run::triggers::TriggerEvaluator::read_git_head_signature(&self.root)
                {
                    let git_fired = self.triggers.on_git_head(&ws.store, &head_sig, kind);
                    for trig in git_fired {
                        changed = true;
                        fire(&ws.store, runner, &mut self.screens.runs, trig);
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
                        .and_then(|runner| {
                            runner.start(crate::run::RunTaskSource::Claim(task_id), &workflow_id)
                        });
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
            config_changed |= self.thread_notice(notice, locale, toasts);
        }

        // The Task Picker's countdown is on screen while it waits.
        if self.counting_down() {
            next_poll = Some(next_poll.map_or(COUNTDOWN_POLL, |p| p.min(COUNTDOWN_POLL)));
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
        (cadence, refreshed, config_changed)
    }

    pub(super) fn thread_notice(
        &mut self,
        notice: ThreadNotice,
        locale: Locale,
        toasts: &mut Toasts,
    ) -> bool {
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
            ThreadNotice::SaioConfigChanged => {
                self.screens.policies.reload_if_clean();
                self.screens.runs.automation_changed();
                self.screens.runs.mark_stale();
                self.screens.tasks.refresh();
                self.screens.threads.refresh();
                return true;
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
        false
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
