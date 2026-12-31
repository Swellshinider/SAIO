//! Engine helpers for persistent queue draining and resume admission.

use super::*;
use crate::run::{Admission, RunTaskSource, RunThreadTarget, StartRequest, prepare_or_enqueue};

impl Engine {
    /// Checks the persistent queue for the oldest eligible request and admits it when slots
    /// are available and the queue is not paused.
    pub(super) fn try_drain_queue(&mut self) {
        if self.queue_paused || self.closing.load(Ordering::SeqCst) {
            return;
        }
        loop {
            let entry = match self.store.next_eligible_queued() {
                Ok(Some(entry)) => entry,
                _ => break,
            };
            if let Some(resume_id) = entry.resume_run_id.clone() {
                let resumed = self.update(&resume_id, |me, run| {
                    if run.status != RunStatus::Interrupted {
                        let _ = me.store.remove_queued_run(&entry.id);
                        return Ok(());
                    }
                    if !me.store.can_admit_run(&run.flow.id, Some(&run.id))? {
                        return Err(Error::Validation("run_active"));
                    }
                    me.store.remove_queued_run(&entry.id)?;
                    run.status = RunStatus::Running;
                    me.event(run, Actor::System, EventKind::RunResumed, None, None)
                });
                let _ = self.notices.send(Notice::QueueChanged);
                if resumed.is_err() {
                    break;
                }
                continue;
            }
            // Regular queued start: need app_db path to resolve pinned workflow version and providers.
            let Some(app_db) = self.app_db.clone() else {
                break;
            };
            let task = match &entry.task {
                QueuedTaskSource::Existing { task_id } => RunTaskSource::Existing(task_id.clone()),
                QueuedTaskSource::None => RunTaskSource::None {
                    inputs: entry.run_inputs.clone(),
                    trigger: entry.trigger.clone(),
                },
            };
            let thread_target = entry.thread_target.clone().map(|t| match t {
                QueuedThreadTarget::Existing { thread_id } => {
                    RunThreadTarget::Existing { thread_id }
                }
                QueuedThreadTarget::New {
                    profile_id,
                    title,
                    location,
                } => RunThreadTarget::New {
                    profile_id,
                    title,
                    location,
                },
            });
            let req = StartRequest {
                flow_id: entry.flow_id.clone(),
                flow_version: Some(entry.flow_version),
                task,
                thread_target,
                queue_if_full: false,
                from_queue_id: Some(entry.id.clone()),
            };
            let admitted = Store::open_app(&app_db).and_then(|app_store| {
                let providers = app_store.providers()?;
                let skills = app_store
                    .skills_lenient()
                    .map(|(list, _)| list)
                    .unwrap_or_default();
                let instructions = app_store
                    .instructions_lenient()
                    .map(|(list, _)| list)
                    .unwrap_or_default();
                prepare_or_enqueue(
                    &self.store,
                    &app_store,
                    self.backend.vcs(),
                    &providers,
                    &skills,
                    &instructions,
                    req,
                )
            });
            match admitted {
                Ok(Admission::Started(run, thread_id)) => {
                    let run_id = run.id.clone();
                    let _ = self.notices.send(Notice::QueueChanged);
                    if let Some(thread_id) = thread_id {
                        let _ = self.notices.send(Notice::ThreadRunStarted {
                            run_id: run_id.clone(),
                            thread_id,
                            operator: false,
                        });
                    }
                    let _ = self.command(Command::Begin(run_id));
                }
                Ok(Admission::Queued(_)) => break,
                Err(Error::Validation("run_active")) => break,
                Err(error) => {
                    // Remove permanently invalid queued entry so it does not stall later entries.
                    let _ = self.store.remove_queued_run(&entry.id);
                    let _ = self.notices.send(Notice::QueueChanged);
                    let notice = match self
                        .app_db
                        .as_deref()
                        .and_then(|app_db| Store::open_app(app_db).ok())
                    {
                        Some(app_store) => crate::run::start_refusal_notice_with_stores(
                            &self.store,
                            &app_store,
                            &entry.flow_id,
                            Some(entry.flow_version),
                            error,
                            true,
                            false,
                        ),
                        None => Notice::StartRefused {
                            error,
                            issue: None,
                            flow_id: entry.flow_id.clone(),
                            flow_name: None,
                            background: true,
                            claim: false,
                        },
                    };
                    let _ = self.notices.send(notice);
                }
            }
        }
    }
}
