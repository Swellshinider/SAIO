//! Pure task logic and the save, move and run actions behind the board.

use super::*;

pub(super) fn group(tasks: &[Task]) -> Vec<Vec<&Task>> {
    TaskStatus::ALL
        .iter()
        .map(|status| tasks.iter().filter(|t| t.status == *status).collect())
        .collect()
}

/// The tasks the board shows: `query` is looked up in titles and labels, ignoring case.
pub(super) fn filtered(mut tasks: Vec<Task>, query: &str, priority: Option<Priority>) -> Vec<Task> {
    let query = query.trim().to_lowercase();
    if query.is_empty() && priority.is_none() {
        return tasks;
    }
    let has = |text: &str| text.to_lowercase().contains(&query);
    tasks.retain(|t| {
        priority.is_none_or(|p| t.priority == p)
            && (has(&t.title) || t.labels.iter().any(|l| has(l)))
    });
    tasks
}

impl State {
    /// A saved task must be on the board: filters that would hide it are cleared.
    pub(super) fn reveal(&mut self, task: &Task) {
        if filtered(vec![task.clone()], &self.query, self.priority).is_empty() {
            self.query.clear();
            self.priority = None;
            self.search_input = None;
        }
    }
}

pub(super) fn move_to(current: TaskStatus, target: TaskStatus) -> Option<TaskStatus> {
    (current != target).then_some(target)
}

pub(super) fn split_labels(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn date(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

pub(super) fn label(locale: Locale, prefix: &str, key: &str) -> String {
    locale.text(&format!("{prefix}.{key}")).to_owned()
}

pub(super) fn priority_tone(priority: Priority) -> Tone {
    match priority {
        Priority::Low | Priority::Medium => Tone::Neutral,
        Priority::High => Tone::Warning,
        Priority::Critical => Tone::Danger,
    }
}

pub(super) fn status_tone(status: TaskStatus) -> Tone {
    match status {
        TaskStatus::Open => Tone::Neutral,
        TaskStatus::InProgress => Tone::Info,
        TaskStatus::Blocked => Tone::Danger,
        TaskStatus::Done => Tone::Success,
    }
}

pub(super) fn open_task(state: &mut State, id: String) {
    state.selected = Some(id);
    state.confirm_delete = false;
    state.run = None;
}

pub(super) fn start_run(state: &mut State, cx: &mut Ctx, task_id: &str, flow_id: &str) -> bool {
    let Some(app_store) = cx.app_store else {
        let err = Error::Validation("app_db_unavailable");
        cx.fail(&err);
        state.problem = Some(runs::Refusal::for_error(err.code()));
        return false;
    };
    if let Some(reason) = runs::check_start(&cx.ws.store, app_store, task_id, flow_id) {
        cx.toasts.push(reason.text(cx.locale), Tone::Danger);
        state.problem = Some(reason);
        state.run = None;
        state.flow = None;
        return true;
    }
    // The run gets a conversation when an agent can own one.
    let opens_thread = app_store
        .agents()
        .is_ok_and(|agents| agents.iter().any(|a| a.enabled));
    let started = match cx.runner {
        Some(runner) => runner.start(RunTaskSource::Existing(task_id.to_owned()), flow_id),
        None => Err(Error::Validation("invalid_state")),
    };
    match started {
        Ok(()) => {
            state.problem = None;
            state.selected = None;
            if opens_thread {
                state.go_to_threads = true;
            } else {
                state.go_to_runs = true;
            }
        }
        Err(error) => {
            cx.fail(&error);
            state.problem = Some(runs::Refusal::for_error(error.code()));
        }
    }
    false
}

pub(super) fn run_info(cx: &mut Ctx, task_id: &str) -> RunInfo {
    let flows = cx
        .app_store
        .and_then(|store| cx.handle(runs::startable_flows(store)))
        .map(|(flows, _)| flows.into_iter().map(|f| (f.id, f.name)).collect())
        .unwrap_or_default();
    let active = cx
        .handle(cx.ws.store.active_run())
        .is_some_and(|run| run.is_some());
    let linked_threads = cx.ws.store.threads_for_task(task_id).unwrap_or_default();
    RunInfo {
        flows,
        active,
        linked_threads,
    }
}

pub(super) fn run_blocked(cx: &Ctx, task: &Task, run: &RunInfo) -> Option<&'static str> {
    if cx.runner.is_none() {
        Some("runs.start.unavailable")
    } else if run.active || cx.runner.is_some_and(|r| r.starting()) {
        Some("runs.start.busy")
    } else if !runs::startable(task) {
        Some("runs.task.done")
    } else if run.flows.is_empty() {
        Some("runs.task.no_workflow")
    } else {
        None
    }
}

pub(super) fn save_form_action(app: &mut SaioApp, root: &Path, cx: &mut Context<SaioApp>) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let ProjectEntry {
        mode: Mode::Project(ws),
        screens,
        ..
    } = &mut app.projects[i]
    else {
        return;
    };
    let Some(form) = &screens.tasks.form else {
        return;
    };
    let saved = match &form.id {
        Some(id) => ws.store.update_task(id, form.to_input()),
        None => ws.store.create_task(form.to_input()),
    };
    match saved {
        Ok(task) => {
            app.toasts
                .push(app.locale.text("common.saved"), Tone::Success);
            screens.tasks.reveal(&task);
            screens.tasks.form = None;
            screens.tasks.inputs = None;
            screens.tasks.tasks = None;
            screens.threads.refresh();
            app.refresh_project_summary(root);
        }
        Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
    }
    cx.notify();
}

pub(super) fn move_task_action(
    app: &mut SaioApp,
    root: &Path,
    task_id: &str,
    target: TaskStatus,
    cx: &mut Context<SaioApp>,
) {
    let Some(i) = app.entry_index(root) else {
        return;
    };
    let ProjectEntry {
        mode: Mode::Project(ws),
        screens,
        ..
    } = &mut app.projects[i]
    else {
        return;
    };
    let current = screens
        .tasks
        .tasks
        .as_ref()
        .and_then(|list| list.iter().find(|t| t.id == task_id))
        .map(|t| t.status)
        .or_else(|| {
            ws.store
                .tasks()
                .ok()?
                .into_iter()
                .find(|t| t.id == task_id)
                .map(|t| t.status)
        });
    if let Some(status) = current.and_then(|c| move_to(c, target)) {
        match ws.store.set_task_status(task_id, status) {
            Ok(_) => {
                screens.tasks.tasks = None;
                screens.threads.refresh();
                app.refresh_project_summary(root);
            }
            Err(err) => app.toasts.push(error_text(app.locale, &err), Tone::Danger),
        }
        cx.notify();
    }
}

pub(super) fn ensure_form_inputs(
    app: &mut SaioApp,
    index: usize,
    window: &mut Window,
    cx: &mut Context<SaioApp>,
) {
    if app.projects[index].screens.tasks.inputs.is_some() {
        return;
    }
    let Some(form) = &app.projects[index].screens.tasks.form else {
        return;
    };
    let root = app.projects[index].root.clone();
    let title = cx.new(|cx| InputState::new(window, cx).default_value(form.title.clone()));
    let description =
        cx.new(|cx| TextareaState::new(window, cx).default_value(form.description.clone()));
    let criteria = cx.new(|cx| TextareaState::new(window, cx).default_value(form.criteria.clone()));
    let labels = cx.new(|cx| InputState::new(window, cx).default_value(form.labels.clone()));

    let mut subs = Vec::new();
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &title,
            window,
            move |app, inp, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    if let Some(i) = app.entry_index(&r)
                        && let Some(form) = &mut app.projects[i].screens.tasks.form
                    {
                        form.title = inp.read(cx).value().to_string();
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    save_form_action(app, &r, cx);
                }
                _ => {}
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &description,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.description = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root.to_path_buf();
        subs.push(cx.subscribe_in(
            &criteria,
            window,
            move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.criteria = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
    }
    {
        let r = root;
        subs.push(
            cx.subscribe_in(&labels, window, move |app, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(i) = app.entry_index(&r)
                    && let Some(form) = &mut app.projects[i].screens.tasks.form
                {
                    form.labels = inp.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        );
    }

    title.update(cx, |s, cx| s.focus(window, cx));
    app.projects[index].screens.tasks.inputs = Some(FormInputs {
        title,
        description,
        criteria,
        labels,
        _subs: subs,
    });
}
