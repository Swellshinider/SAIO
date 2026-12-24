//! What a conversation borrows from this screen to follow and control its runs.

use super::*;

impl State {
    /// Makes `run_id` the loaded run. Marking it as shown keeps the next read from dropping the
    /// step that is picked right after.
    pub(crate) fn focus(&mut self, run_id: &str) {
        if self.selected.as_deref() != Some(run_id) {
            self.select_run(run_id.to_owned());
        }
        self.last_shown = Some(run_id.to_owned());
    }

    pub(crate) fn selected_run(&self) -> Option<String> {
        self.selected.clone()
    }

    pub(crate) fn pick_step(&mut self, node: &str) {
        self.node = Some(node.to_owned());
        self.log_file = None;
        self.stale = true;
    }

    /// The step on screen, when `run_id` is the loaded run.
    pub(crate) fn shown_step(&self, run_id: &str) -> Option<&str> {
        let data = self.data.as_ref()?;
        (data.shown_id() == Some(run_id))
            .then_some(data.node.as_deref())
            .flatten()
    }

    pub(crate) fn dismiss_conflict_confirm(&mut self) -> bool {
        self.conflicts.confirm.take().is_some()
    }
}

/// Reads the store when the loaded run is due, and tries again later when it cannot.
pub(super) fn read(app: &mut SaioApp, index: usize, cx: &mut Context<SaioApp>) {
    let locale = app.locale;
    let root = app.projects[index].root.clone();
    let next_wait = {
        let app_store = app.app_store.as_ref();
        let toasts = &mut app.toasts;
        let ProjectEntry {
            root: project_root,
            runner,
            mode,
            screens,
            ..
        } = &mut app.projects[index];
        match mode {
            Mode::Project(ws) => screens.runs.refresh(&mut Ctx {
                ws,
                app_store,
                locale,
                toasts,
                root: project_root,
                runner: runner.as_ref(),
            }),
            _ => None,
        }
    };

    // If initial load failed (`data.is_none()`), schedule a one-shot retry timer.
    let needs_retry_timer = app.projects[index].screens.runs.data.is_none();
    if needs_retry_timer && app.projects[index].screens.runs.retry_task.is_none() {
        let wait = next_wait.unwrap_or(RETRY);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(idx) = app.entry_index(&root) {
                    app.projects[idx].screens.runs.retry_task = None;
                    cx.notify();
                }
            });
        });
        app.projects[index].screens.runs.retry_task = Some(task);
    } else if !needs_retry_timer {
        app.projects[index].screens.runs.retry_task = None;
    }
}

/// Keeps what the run cards of the open conversation need: the focused run, the limit inputs,
/// what agents changed in conflicts, and following new output in `chat`.
pub(crate) fn sync(
    app: &mut SaioApp,
    index: usize,
    cards: &[(Run, Vec<Approval>)],
    chat: &ScrollHandle,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    // A conflict question stays only while its step is on screen and still stopped.
    let conflicts = &mut app.projects[index].screens.runs.conflicts;
    if conflicts.confirm.as_ref().is_some_and(|(run, node, _)| {
        !cards
            .iter()
            .any(|(r, _)| r.id == *run && can_retry(r, node))
    }) {
        conflicts.confirm = None;
    }
    if cards.is_empty() {
        return;
    }
    read(app, index, cx);
    let shown: Vec<&Run> = cards.iter().map(|(run, _)| run).collect();
    sync_extend_inputs(app, index, &shown, window, cx);
    let root = app.projects[index].root.clone();
    for (run, approvals) in cards {
        super::conflict::load_changes(app, index, run, approvals, &root, cx);
    }
    let runs = &app.projects[index].screens.runs;
    let focused = shown
        .into_iter()
        .find(|run| runs.data.as_ref().and_then(Data::shown_id) == Some(run.id.as_str()));
    if let Some(run) = focused {
        follow_output(app, index, run, chat, cx);
    }
}

/// What a run waits for the operator to approve, with every way of answering.
pub(crate) fn approvals(
    app: &SaioApp,
    index: usize,
    run: &Run,
    approvals: &[Approval],
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    // Only pending ones: a rejected gate is redone from its card.
    let pending: Vec<Approval> = approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .cloned()
        .collect();
    let mut blocks = render_approvals(app, index, run, &pending, root, app.locale, cx);
    // Records of the focused run that could not be read are said, not silently missing.
    let data = app.projects[index].screens.runs.data.as_ref();
    if let Some(skipped) = data
        .filter(|d| d.shown_id() == Some(run.id.as_str()) && d.skipped > 0)
        .map(|d| d.skipped.to_string())
    {
        let text = app.locale.format("runs.skipped", &[("count", &skipped)]);
        blocks.push(theme::notice(Tone::Warning, text, cx).into_any_element());
    }
    blocks
}

pub(crate) fn conflicts(
    run: &Run,
    root: &Path,
    locale: Locale,
    cx: &mut Context<SaioApp>,
) -> Vec<AnyElement> {
    super::conflict::render_conflicts(run, root, locale, cx)
}

/// The buttons of each stopped step, by step.
pub(crate) fn step_actions(
    app: &SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    cx: &mut Context<SaioApp>,
) -> Vec<(String, Div)> {
    run.nodes
        .iter()
        .filter_map(|node| {
            // A step stopped on a conflict is retried from its conflict card.
            let conflicted = node
                .conflict
                .as_ref()
                .is_some_and(|c| c.state == ConflictState::Open);
            let row =
                render_step_actions(app, index, run, node, root, app.locale, !conflicted, cx)?;
            Some((node.node_id.clone(), row))
        })
        .collect()
}

/// The picked step of the focused run, its log picker, and with `open` what its agent is doing.
/// `said` are the steps whose failure the caller already states. `None` for any other run.
pub(crate) fn activity(
    app: &mut SaioApp,
    index: usize,
    run: &Run,
    root: &Path,
    open: bool,
    said: &[String],
    cx: &mut Context<SaioApp>,
) -> Option<(String, Option<AnyElement>, Option<AnyElement>)> {
    let locale = app.locale;
    let data = app.projects[index].screens.runs.data.as_ref()?;
    if data.shown_id() != Some(run.id.as_str()) {
        return None;
    }
    let node = data.node.clone()?;
    let (files, shown) = (data.log.files.clone(), data.log.shown.clone());
    let picker = render_file_picker(&files, shown.as_ref(), root, locale, cx);
    let body = open.then(|| render_agent_stream(app, index, run, root, locale, said, cx));
    Some((node, picker, body))
}

/// Overview, log and events of the focused run. `None` while `run_id` is not the loaded one.
pub(crate) fn inspector(
    app: &mut SaioApp,
    index: usize,
    run_id: &str,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    let runs = &app.projects[index].screens.runs;
    let run = runs
        .data
        .as_ref()?
        .run()
        .filter(|run| run.id == run_id)?
        .clone();
    let tab = runs.inspector_tab;
    let (root, locale) = (app.projects[index].root.clone(), app.locale);
    Some(render_inspector_pane(
        app, index, &run, &root, locale, tab, cx,
    ))
}

pub(crate) fn render_conflict_confirm(
    app: &SaioApp,
    index: usize,
    cx: &mut Context<SaioApp>,
) -> Option<AnyElement> {
    super::conflict::render_confirm(app, index, cx)
}
