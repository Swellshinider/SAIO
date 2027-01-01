//! The worker loop, notices and command dispatch.

use super::*;

impl Worker {
    pub(super) fn run_loop(mut self, rx: Receiver<Msg>, closing: Arc<AtomicBool>) {
        let mut last_tick = Instant::now();
        loop {
            let poll = if self.sessions.values().any(|s| s.active_turn.is_some())
                || self.active_subagent_count() > 0
            {
                Duration::from_millis(50)
            } else {
                TICK_INTERVAL
            };
            let wait = poll.saturating_sub(last_tick.elapsed());
            match rx.recv_timeout(wait) {
                Ok(Msg::Command(ThreadCommand::Shutdown)) => {
                    self.shutdown_all();
                    break;
                }
                Ok(Msg::Command(cmd)) => {
                    let was_admit = admits(&cmd);
                    if closing.load(Ordering::SeqCst) {
                        if was_admit {
                            self.dec_admitting();
                        }
                        self.shutdown_all();
                        break;
                    }
                    self.handle_command(cmd);
                    // Sync active count BEFORE clearing admitting to avoid any TOCTOU dip in `busy()`.
                    self.sync_active_count();
                    if was_admit {
                        self.dec_admitting();
                    }
                }
                Ok(Msg::Event {
                    thread_id,
                    epoch,
                    event,
                }) => {
                    if closing.load(Ordering::SeqCst) {
                        self.shutdown_all();
                        break;
                    }
                    self.handle_event(&thread_id, epoch, event);
                    self.sync_active_count();
                }
                Ok(Msg::SubagentOpened {
                    subagent_id,
                    epoch,
                    result,
                }) => {
                    if closing.load(Ordering::SeqCst) {
                        if let Ok(out) = result {
                            self.discard_open_outcome(&subagent_id, out);
                        }
                        self.shutdown_all();
                        break;
                    }
                    self.on_subagent_opened(&subagent_id, epoch, result);
                    self.sync_active_count();
                }
                Ok(Msg::SubagentEvent {
                    subagent_id,
                    epoch,
                    event,
                }) => {
                    if closing.load(Ordering::SeqCst) {
                        self.shutdown_all();
                        break;
                    }
                    self.handle_subagent_event(&subagent_id, epoch, event);
                    self.sync_active_count();
                }
                Ok(Msg::GitFinished { thread_id, result }) => {
                    if let Some((item_id, handle)) = self.git_jobs.remove(&thread_id) {
                        let _ = handle.join();
                        self.finish_git_job(&thread_id, &item_id, result);
                    }
                    self.sync_active_count();
                }
                Err(RecvTimeoutError::Timeout) => {
                    if closing.load(Ordering::SeqCst) {
                        self.shutdown_all();
                        break;
                    }
                    last_tick = Instant::now();
                    self.tick();
                    self.sync_active_count();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.shutdown_all();
                    break;
                }
            }
            // Ensure continuous streaming events never starve subagent IPC polling,
            // wait timeouts, interrupt grace timers, or runtime budget accounting.
            if last_tick.elapsed() >= poll {
                if closing.load(Ordering::SeqCst) {
                    self.shutdown_all();
                    break;
                }
                last_tick = Instant::now();
                self.tick();
                self.sync_active_count();
            }
        }
        self.admitting.store(0, Ordering::SeqCst);
        self.active.store(0, Ordering::SeqCst);
    }

    fn dec_admitting(&self) {
        let _ = self
            .admitting
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                Some(v.saturating_sub(1))
            });
    }

    fn sync_active_count(&self) {
        let count = self
            .sessions
            .values()
            .filter(|s| s.active_turn.is_some())
            .count();
        self.active.store(
            count + self.git_jobs.len() + self.active_subagent_count(),
            Ordering::SeqCst,
        );
    }

    pub(super) fn emit_created(&self, thread_id: &str) {
        let _ = self
            .notices
            .send(ThreadNotice::Created(thread_id.to_owned()));
    }

    pub(super) fn emit_changed(&self, thread_id: &str) {
        let _ = self
            .notices
            .send(ThreadNotice::Changed(thread_id.to_owned()));
    }

    pub(super) fn emit_archived(&self, thread_id: &str) {
        let _ = self
            .notices
            .send(ThreadNotice::Archived(thread_id.to_owned()));
    }

    pub(super) fn emit_deleted(&self, thread_id: &str) {
        let _ = self
            .notices
            .send(ThreadNotice::Deleted(thread_id.to_owned()));
    }

    pub(super) fn emit_saio_config_changed(&self) {
        let _ = self.notices.send(ThreadNotice::SaioConfigChanged);
    }

    pub(super) fn emit_failed(
        &self,
        thread_id: Option<&str>,
        error: Error,
        restore_text: Option<String>,
    ) {
        self.emit_failed_with_attachments(thread_id, error, restore_text, Vec::new());
    }

    fn emit_failed_with_attachments(
        &self,
        thread_id: Option<&str>,
        error: Error,
        restore_text: Option<String>,
        restore_attachments: Vec<String>,
    ) {
        let _ = self.notices.send(ThreadNotice::Failed {
            thread_id: thread_id.map(str::to_owned),
            error,
            restore_text,
            restore_attachments,
        });
    }

    fn handle_command(&mut self, cmd: ThreadCommand) {
        match cmd {
            ThreadCommand::StartThread {
                input,
                text,
                attachments,
            } => {
                if let Err(err) = self.start_thread(input, &text, &attachments) {
                    self.emit_failed_with_attachments(None, err, Some(text), attachments);
                }
            }
            ThreadCommand::SendMessage {
                thread_id,
                text,
                attachments,
            } => {
                if let Err(err) = self.send_message(&thread_id, &text, &attachments) {
                    self.emit_failed_with_attachments(
                        Some(&thread_id),
                        err,
                        Some(text),
                        attachments,
                    );
                }
            }
            ThreadCommand::QueueMessage {
                thread_id,
                text,
                attachments,
                auto_send_if_idle,
            } => {
                if let Err(err) =
                    self.queue_message(&thread_id, &text, &attachments, auto_send_if_idle)
                {
                    self.emit_failed_with_attachments(
                        Some(&thread_id),
                        err,
                        Some(text),
                        attachments,
                    );
                }
            }
            ThreadCommand::ListFiles {
                thread_id,
                profile_id,
            } => {
                self.list_files(thread_id.as_deref(), profile_id.as_deref());
            }
            ThreadCommand::UpdateQueuedMessage {
                thread_id,
                message_id,
                text,
            } => {
                if let Err(err) = self.update_queued_message(&thread_id, &message_id, &text) {
                    self.emit_failed(Some(&thread_id), err, Some(text));
                }
            }
            ThreadCommand::RemoveQueuedMessage {
                thread_id,
                message_id,
            } => {
                if let Err(err) = self.remove_queued_message(&thread_id, &message_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::ClearQueue { thread_id } => {
                if let Err(err) = self.clear_queue(&thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::SendNextQueued { thread_id } => {
                if let Err(err) = self.dispatch_next_queued(&thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Rename { thread_id, title } => {
                match self.store.rename_thread(&thread_id, &title) {
                    Ok(_) => self.emit_changed(&thread_id),
                    Err(err) => self.emit_failed(Some(&thread_id), err, None),
                }
            }
            ThreadCommand::UpdateControls {
                thread_id,
                provider_id,
                model_override,
                effort,
            } => {
                if self
                    .sessions
                    .get(&thread_id)
                    .is_some_and(|s| s.active_turn.is_some())
                {
                    self.emit_failed(Some(&thread_id), Error::Validation("thread_active"), None);
                    return;
                }
                let updated = (|| -> crate::error::Result<()> {
                    let app_store = self
                        .app_store
                        .as_ref()
                        .ok_or(Error::Validation("app_db_unavailable"))?;
                    let thread = self.store.thread(&thread_id)?;
                    if thread.is_direct_chat() {
                        let target_provider = provider_id
                            .as_deref()
                            .unwrap_or(thread.provider_id.as_str());
                        let target_model = model_override
                            .as_deref()
                            .unwrap_or_else(|| thread.effective_model());
                        let (_, provider_name, _) =
                            self.validate_direct_chat_target(target_provider, target_model)?;
                        self.store.update_direct_chat_controls(
                            &thread_id,
                            target_provider,
                            &provider_name,
                            target_model,
                            effort,
                        )?;
                    } else {
                        let profile = app_store.agent(&thread.profile_id)?;
                        self.store.update_thread_controls_with_profile(
                            &thread_id,
                            model_override,
                            effort,
                            &profile,
                        )?;
                    }
                    Ok(())
                })();
                match updated {
                    Ok(()) => self.emit_changed(&thread_id),
                    Err(err) => self.emit_failed(Some(&thread_id), err, None),
                }
            }
            ThreadCommand::UpdateSkills {
                thread_id,
                overrides,
            } => {
                if self
                    .sessions
                    .get(&thread_id)
                    .is_some_and(|s| s.active_turn.is_some())
                {
                    self.emit_failed(Some(&thread_id), Error::Validation("thread_active"), None);
                    return;
                }
                match self.store.update_thread_skills(&thread_id, overrides) {
                    Ok(_) => self.emit_changed(&thread_id),
                    Err(err) => self.emit_failed(Some(&thread_id), err, None),
                }
            }
            ThreadCommand::UpdateInstructions {
                thread_id,
                overrides,
            } => {
                if self
                    .sessions
                    .get(&thread_id)
                    .is_some_and(|s| s.active_turn.is_some())
                {
                    self.emit_failed(Some(&thread_id), Error::Validation("thread_active"), None);
                    return;
                }
                match self.store.update_thread_instructions(&thread_id, overrides) {
                    Ok(_) => self.emit_changed(&thread_id),
                    Err(err) => self.emit_failed(Some(&thread_id), err, None),
                }
            }
            ThreadCommand::SetPermissionMode { thread_id, mode } => {
                if let Err(err) = self.set_permission_mode(&thread_id, mode) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::SetChatMode { thread_id, mode } => {
                if let Err(err) = self.set_chat_mode(&thread_id, mode) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::ApprovePlan {
                thread_id,
                proposal_id,
                build_profile_id,
                note,
            } => {
                if let Err(err) = self.approve_plan(
                    &thread_id,
                    &proposal_id,
                    build_profile_id.as_deref(),
                    note.as_deref(),
                ) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::DismissPlan {
                thread_id,
                proposal_id,
            } => {
                if let Err(err) = self.dismiss_plan(&thread_id, &proposal_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Stop { thread_id } => {
                if let Err(err) = self.stop_turn(&thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::StopSubagent {
                thread_id,
                subagent_id,
            } => {
                if let Err(err) = self.stop_subagent(&thread_id, &subagent_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Approve {
                thread_id,
                request_id,
            } => {
                if let Err(err) = self.resolve_approval(&thread_id, &request_id, true) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Deny {
                thread_id,
                request_id,
            } => {
                if let Err(err) = self.resolve_approval(&thread_id, &request_id, false) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::ExtendBudget {
                thread_id,
                dimension,
                delta,
            } => match self
                .store
                .extend_thread_budget(&thread_id, dimension, delta)
            {
                Ok(_) => self.emit_changed(&thread_id),
                Err(err) => self.emit_failed(Some(&thread_id), err, None),
            },
            ThreadCommand::Archive { thread_id } => {
                if let Err(err) = self.archive_thread(&thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Unarchive { thread_id } => {
                if let Err(err) = self.unarchive_thread(&thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Delete {
                thread_id,
                delete_branch,
            } => {
                if let Err(err) = self.delete_thread(&thread_id, delete_branch) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            command @ (ThreadCommand::RefreshChanges { .. }
            | ThreadCommand::LoadDiff { .. }
            | ThreadCommand::Commit { .. }
            | ThreadCommand::Merge { .. }
            | ThreadCommand::Discard { .. }
            | ThreadCommand::RequestGit { .. }
            | ThreadCommand::ApproveGit { .. }
            | ThreadCommand::DenyGit { .. }) => {
                let thread_id = match &command {
                    ThreadCommand::RefreshChanges { thread_id }
                    | ThreadCommand::LoadDiff { thread_id, .. }
                    | ThreadCommand::Commit { thread_id, .. }
                    | ThreadCommand::Merge { thread_id }
                    | ThreadCommand::Discard { thread_id }
                    | ThreadCommand::RequestGit { thread_id, .. }
                    | ThreadCommand::ApproveGit { thread_id, .. }
                    | ThreadCommand::DenyGit { thread_id, .. } => thread_id.clone(),
                    _ => unreachable!(),
                };
                if let Err(err) = self.git_action(command, &thread_id) {
                    self.emit_failed(Some(&thread_id), err, None);
                }
            }
            ThreadCommand::Shutdown => self.shutdown_all(),
        }
    }
}
