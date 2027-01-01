//! Starting threads, sending and queueing messages, stopping turns, approvals and archiving.

use super::*;

impl Worker {
    pub(super) fn start_thread(
        &mut self,
        mut input: ThreadCreate,
        raw_text: &str,
        raw_attachments: &[String],
    ) -> Result<()> {
        let cleaned =
            sanitize_multiline(&self.redactor, raw_text.trim(), MAX_OPERATOR_MESSAGE_CHARS);
        if cleaned.trim().is_empty() {
            return Err(Error::Validation("empty_message"));
        }
        let chat_mode = input.chat_mode;
        if chat_mode.is_saio_assistant() {
            input.location = ExecutionLocation::Local;
            input.permission_mode = Some(PermissionMode::ReadOnly);
        }
        if !chat_mode.is_saio_assistant()
            && input.location == ExecutionLocation::Local
            && self.has_active_local_writer(None)?
        {
            return Err(Error::Validation("local_turn_active"));
        }
        let direct = input.profile_id.is_empty();
        let (profile, policy, direct_meta) = if direct {
            let provider_id = input
                .provider_id
                .as_deref()
                .ok_or(Error::Validation("provider_not_runnable"))?;
            let model = input
                .model_override
                .as_deref()
                .ok_or(Error::Validation("model_required"))?;
            let (profile, provider_name, policy) =
                self.validate_direct_chat_target(provider_id, model)?;
            (
                profile,
                policy,
                Some((
                    provider_id.to_owned(),
                    provider_name,
                    model.trim().to_owned(),
                )),
            )
        } else {
            let (profile, policy) =
                self.validate_runnable_profile(&input.profile_id, input.model_override.as_deref())?;
            (profile, policy, None)
        };
        let permission_mode = if chat_mode.is_saio_assistant() {
            PermissionMode::ReadOnly
        } else if input.permission_mode == Some(PermissionMode::Plan) {
            PermissionMode::Plan
        } else {
            PermissionMode::default_for(&profile)
        };
        let config_mcp = match chat_mode {
            ChatMode::Config => Some(
                self.config_dir()
                    .ok_or(Error::Validation("app_db_unavailable"))?,
            ),
            ChatMode::Help | ChatMode::Project => None,
        };
        let use_memory = !chat_mode.is_saio_assistant() && self.limits().project_memory;
        let use_subagents = !chat_mode.is_saio_assistant() && self.limits().subagents_enabled;
        // Before anything is made on disk: check session support and static attachment rules so
        // an unsupported backend or denied/malformed attachment never creates and discards a tree.
        if !self.backend.sessions_supported() {
            return Err(Error::Validation("session_unsupported"));
        }
        let max = self.limits().max_attachments;
        file_context::precheck_attachments(raw_attachments, &profile, &policy, max)
            .map_err(Error::Validation)?;

        // Cheap refusals are behind: from here the conversation is saved and shown, then the
        // client is started, which can take many seconds.
        // The worktree comes first, as the session works in it, and goes again on any failure.
        let thread_id = self.store.new_id("th")?;
        let location = input.location;
        let model_override = if direct {
            None
        } else {
            input.model_override.clone()
        };
        let mut thread = match direct_meta {
            Some((provider_id, provider_name, model)) => self.store.build_direct_chat_thread(
                thread_id.clone(),
                input,
                &provider_id,
                &provider_name,
                &model,
            )?,
            None => self
                .store
                .build_thread_with_profile(thread_id.clone(), input, &profile)?,
        };
        let effort = thread.effort;
        let worktree = location == ExecutionLocation::Worktree;
        let workdir = if worktree {
            self.ensure_worktree(&mut thread)?
        } else {
            self.root.clone()
        };
        let undo = |worker: &Self| {
            if worktree {
                worker.discard_worktree(&thread_id);
            }
        };
        let (file_block, attachment_meta) = match file_context::build_file_context(
            &workdir,
            raw_attachments,
            &profile,
            &policy,
            &self.redactor,
            &agent::nonce(),
            max,
        ) {
            Ok(Some((block, meta))) => (Some(block), meta),
            Ok(None) => (None, Vec::new()),
            Err(code) => {
                undo(self);
                return Err(Error::Validation(code));
            }
        };
        let (resolved_skills, resolved_instructions) = if chat_mode.is_saio_assistant() {
            (
                crate::skills::ResolvedSkills::default(),
                crate::skills::ResolvedSkills::default(),
            )
        } else {
            (
                self.resolve_thread_skills(&profile, &thread.skill_overrides),
                self.resolve_thread_instructions(&profile, &thread.instruction_overrides),
            )
        };
        let skills_fp = crate::skills::fingerprint(&resolved_skills);
        let instructions_fp = crate::skills::fingerprint(&resolved_instructions);
        thread.chat_mode = chat_mode;
        thread.permission_mode = permission_mode;
        if thread.title.is_empty() {
            thread.title = derive_title_from_message(&cleaned);
            thread.title_is_default = false;
        }
        let now = thread.updated_at.clone();
        thread.status = ThreadStatus::Running;
        thread.active_turn = 1;
        thread.usage.turns = 1;
        thread.last_turn_at = Some(now.clone());
        let message_item = ThreadItem {
            id: self.store.new_id("ti")?,
            thread_id: thread_id.clone(),
            turn: 1,
            seq: 1,
            created_at: now,
            kind: ThreadItemKind::OperatorMessage {
                text: cleaned.clone(),
                attachments: attachment_meta,
            },
        };
        if let Err(err) = self.store.atomic(|store| {
            store.save_thread(&thread)?;
            store.save_thread_item(&message_item)
        }) {
            undo(self);
            return Err(err);
        }
        self.emit_created(&thread_id);

        let mut live = match self.open_live_session(
            &thread_id,
            &profile,
            &policy,
            model_override,
            effort,
            permission_mode,
            chat_mode,
            workdir,
            skills_fp,
            instructions_fp,
            use_memory,
            config_mcp,
            use_subagents,
        ) {
            Ok(live) => live,
            // The conversation is already on screen: the failure shows in it, and the next
            // message tries again.
            Err(err) => {
                self.fail_active_turn(&thread_id, None, err.code(), None, None);
                self.emit_failed(Some(&thread_id), err, None);
                return Ok(());
            }
        };
        if self.stopped_while_opening(&thread_id) {
            live.deny_pending_and_shutdown("interrupted");
            return Ok(());
        }

        live.start_turn_state(1, permission_mode);
        let preamble = match chat_mode {
            ChatMode::Config => build_config_preamble(&self.store, &self.root, &self.redactor),
            ChatMode::Help => build_help_preamble(
                self.app_store.as_ref(),
                &self.store,
                self.config_dir().as_deref(),
                &self.root,
                &self.redactor,
            ),
            ChatMode::Project => {
                let sub_note = self.build_parent_subagents_note(live.subagents_enabled);
                build_session_preamble_with_guidance(
                    &profile,
                    &policy,
                    permission_mode,
                    &resolved_skills,
                    &resolved_instructions,
                    live.memory,
                    sub_note.as_deref(),
                    &self.redactor,
                )
            }
        };
        let first_turn_text = match file_block {
            Some(files) => format!("{preamble}\n\n{files}\n\nOperator message:\n{cleaned}"),
            None => format!("{preamble}\n\nOperator message:\n{cleaned}"),
        };
        let session_effort = live.session_effort;
        let send_res = live.session.send_turn(SessionTurn {
            turn: 1,
            text: first_turn_text,
            permission_mode,
            effort: session_effort,
        });
        self.sessions.insert(thread_id.clone(), live);
        if let Err(code) = send_res {
            let dead = self.sessions.remove(&thread_id);
            self.fail_active_turn(&thread_id, dead, code, None, None);
            self.emit_failed(Some(&thread_id), Error::Validation(code), None);
        }
        Ok(())
    }

    /// Whether Stop was pressed while the client was opening: the turn then ends unsent, and
    /// the queued Stop command finds nothing left to do.
    pub(super) fn stopped_while_opening(&mut self, thread_id: &str) -> bool {
        let stopped = self.take_stop_requested(thread_id);
        if stopped {
            self.stop_consumed_by_finish.insert(thread_id.to_owned());
            self.reconcile_interrupted(thread_id, None, None);
        }
        stopped
    }

    pub(super) fn take_stop_requested(&self, thread_id: &str) -> bool {
        self.stop_requested
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread_id)
    }

    pub(super) fn send_message(
        &mut self,
        thread_id: &str,
        raw_text: &str,
        raw_attachments: &[String],
    ) -> Result<()> {
        self.send_message_inner(thread_id, raw_text, raw_attachments, None)
    }

    pub(super) fn queue_message(
        &mut self,
        thread_id: &str,
        raw_text: &str,
        raw_attachments: &[String],
        auto_send_if_idle: bool,
    ) -> Result<()> {
        let cleaned =
            sanitize_multiline(&self.redactor, raw_text.trim(), MAX_OPERATOR_MESSAGE_CHARS);
        if cleaned.trim().is_empty() {
            return Err(Error::Validation("empty_message"));
        }
        let thread = self.store.thread(thread_id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        let attachments = if raw_attachments.is_empty() {
            Vec::new()
        } else {
            let (profile, policy) = self.resolve_thread_runtime(&thread)?;
            let max = self.limits().max_attachments;
            file_context::precheck_attachments(raw_attachments, &profile, &policy, max)
                .map_err(Error::Validation)?
        };
        let is_busy = thread.status.is_active()
            || self.git_jobs.contains_key(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some());
        let other_local_active = thread.location == ExecutionLocation::Local
            && self.has_active_local_writer(Some(thread_id))?;
        let stop_pending = self
            .stop_requested
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(thread_id);
        if auto_send_if_idle
            && !is_busy
            && !other_local_active
            && !stop_pending
            && thread.status == ThreadStatus::Idle
            && thread.queued_messages.is_empty()
            && thread.budget.exhausted.is_none()
            && !self.paused_queues.contains(thread_id)
        {
            return self.send_message_inner(thread_id, raw_text, &attachments, None);
        }

        let max_queued = self.limits().max_queued;
        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.queued_messages.len() >= max_queued {
                return Err(Error::Validation("queue_full"));
            }
            let now = store.now()?;
            let id = store.new_id("qm")?;
            thread.queued_messages.push(QueuedMessage {
                id,
                text: cleaned.clone(),
                attachments: attachments.clone(),
                created_at: now.clone(),
            });
            thread.updated_at = now;
            store.save_thread(&thread)?;
            Ok(())
        })?;
        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn update_queued_message(
        &mut self,
        thread_id: &str,
        message_id: &str,
        raw_text: &str,
    ) -> Result<()> {
        let cleaned =
            sanitize_multiline(&self.redactor, raw_text.trim(), MAX_OPERATOR_MESSAGE_CHARS);
        if cleaned.trim().is_empty() {
            return Err(Error::Validation("empty_message"));
        }
        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            let Some(entry) = thread
                .queued_messages
                .iter_mut()
                .find(|m| m.id == message_id)
            else {
                return Err(Error::Validation("not_found"));
            };
            entry.text = cleaned.clone();
            thread.updated_at = store.now()?;
            store.save_thread(&thread)?;
            Ok(())
        })?;
        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn remove_queued_message(
        &mut self,
        thread_id: &str,
        message_id: &str,
    ) -> Result<()> {
        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            let before = thread.queued_messages.len();
            thread.queued_messages.retain(|m| m.id != message_id);
            if thread.queued_messages.len() == before {
                return Err(Error::Validation("not_found"));
            }
            thread.updated_at = store.now()?;
            store.save_thread(&thread)?;
            Ok(())
        })?;
        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn clear_queue(&mut self, thread_id: &str) -> Result<()> {
        let changed = self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.queued_messages.is_empty() {
                return Ok(false);
            }
            thread.queued_messages.clear();
            thread.updated_at = store.now()?;
            store.save_thread(&thread)?;
            Ok(true)
        })?;
        if changed {
            self.emit_changed(thread_id);
        }
        Ok(())
    }

    pub(super) fn dispatch_next_queued(&mut self, thread_id: &str) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        let Some(front) = thread.queued_messages.first().cloned() else {
            return Err(Error::Validation("not_found"));
        };
        self.send_message_inner(thread_id, &front.text, &front.attachments, Some(&front.id))
    }

    pub(super) fn send_message_inner(
        &mut self,
        thread_id: &str,
        raw_text: &str,
        raw_attachments: &[String],
        pop_queued_id: Option<&str>,
    ) -> Result<()> {
        let cleaned =
            sanitize_multiline(&self.redactor, raw_text.trim(), MAX_OPERATOR_MESSAGE_CHARS);
        if cleaned.trim().is_empty() {
            return Err(Error::Validation("empty_message"));
        }

        let mut thread = self.store.thread(thread_id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active()
            || self.git_jobs.contains_key(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        let chat_mode = thread.chat_mode;
        if !chat_mode.is_saio_assistant()
            && thread.location == ExecutionLocation::Local
            && self.has_active_local_writer(Some(thread_id))?
        {
            return Err(Error::Validation("local_turn_active"));
        }
        if thread.status == ThreadStatus::BudgetExceeded || thread.budget.exhausted.is_some() {
            return Err(Error::Validation("thread_budget_exceeded"));
        }
        if let Some(dim) = thread.budget.hard_exceeded(&thread.usage) {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
            thread.updated_at = self.store.now()?;
            self.store.save_thread(&thread)?;
            self.emit_changed(thread_id);
            return Err(Error::Validation("thread_budget_exceeded"));
        }

        let (profile, policy) = self.resolve_thread_runtime(&thread)?;
        if chat_mode.is_saio_assistant() {
            thread.permission_mode = PermissionMode::ReadOnly;
        } else if thread.permission_mode != PermissionMode::Plan {
            thread.permission_mode = PermissionMode::default_for(&profile);
        }
        let config_mcp = match chat_mode {
            ChatMode::Config => Some(
                self.config_dir()
                    .ok_or(Error::Validation("app_db_unavailable"))?,
            ),
            ChatMode::Help | ChatMode::Project => None,
        };
        let use_memory = !chat_mode.is_saio_assistant() && self.limits().project_memory;
        let use_subagents = !chat_mode.is_saio_assistant() && self.limits().subagents_enabled;
        if !self.backend.sessions_supported() {
            return Err(Error::Validation("session_unsupported"));
        }

        // A worktree thread is verified at every turn (and rebuilt from its branch if its folder
        // is gone), and what that recorded is saved before any session can use it.
        let workdir = if thread.location == ExecutionLocation::Worktree {
            let had_branch = thread.worktree_branch.is_some();
            let tree_gone = self
                .sessions
                .get(thread_id)
                .is_some_and(|live| !live.workdir.join(".git").exists());
            let dir = self.ensure_worktree(&mut thread)?;
            if let Err(err) = self.store.save_thread(&thread) {
                if !had_branch {
                    self.discard_worktree(thread_id);
                }
                return Err(err);
            }
            if tree_gone && let Some(mut old) = self.sessions.remove(thread_id) {
                old.deny_pending_and_shutdown("worktree_rebuilt");
            }
            dir
        } else {
            self.root.clone()
        };

        let (file_block, attachment_meta) = match file_context::build_file_context(
            &workdir,
            raw_attachments,
            &profile,
            &policy,
            &self.redactor,
            &agent::nonce(),
            self.limits().max_attachments,
        )
        .map_err(Error::Validation)?
        {
            Some((block, meta)) => (Some(block), meta),
            None => (None, Vec::new()),
        };

        let (resolved_skills, resolved_instructions) = if chat_mode.is_saio_assistant() {
            (
                crate::skills::ResolvedSkills::default(),
                crate::skills::ResolvedSkills::default(),
            )
        } else {
            (
                self.resolve_thread_skills(&profile, &thread.skill_overrides),
                self.resolve_thread_instructions(&profile, &thread.instruction_overrides),
            )
        };
        let skills_fp = crate::skills::fingerprint(&resolved_skills);
        let instructions_fp = crate::skills::fingerprint(&resolved_instructions);
        // Reuse existing live session only if profile, policy, model override, effort, resolved
        // skills, chat mode, MCP configuration, and permission mode match (or the live session
        // supports switching modes in place).
        let needs_new_session = match self.sessions.get(thread_id) {
            Some(live) => {
                live.profile != profile
                    || live.policy != policy
                    || live.model_override != thread.model_override
                    || live.effort != thread.effort
                    || live.skills_fingerprint != skills_fp
                    || live.instructions_fingerprint != instructions_fp
                    || live.memory != use_memory
                    || live.subagents_enabled != use_subagents
                    || live.chat_mode != chat_mode
                    || live.config_mcp != config_mcp
                    || live.endpoint != self.local_endpoint(&profile)
                    || (live.permission_mode != thread.permission_mode
                        && !live
                            .session
                            .supports_mode_switch(live.permission_mode, thread.permission_mode))
            }
            None => true,
        };
        // New processes get the current profile and boundaries plus bounded conversation
        // history. SQLite keeps only the operator's clean message. Results of the
        // workflow runs this thread hosts and attached workspace files ride along the same way.
        let (prior_items, _) = self.store.thread_items_lenient(thread_id)?;
        let run_context = build_run_context(
            &self.store,
            &self.redactor,
            &thread,
            &prior_items,
            needs_new_session,
        )?;
        let pending_sub_context = self.take_pending_subagent_context(thread_id);
        let combined_run_sub =
            join_context_blocks(run_context.as_deref(), pending_sub_context.as_deref());
        let extra_context = join_context_blocks(combined_run_sub.as_deref(), file_block.as_deref());
        let turn_text = if needs_new_session {
            let message = build_history_prompt(
                &self.redactor,
                &prior_items,
                extra_context.as_deref(),
                &cleaned,
            )
            .unwrap_or_else(|| match &extra_context {
                Some(context) => format!("{context}\n\nNew operator message:\n{cleaned}"),
                None => format!("New operator message:\n{cleaned}"),
            });
            let preamble = match chat_mode {
                ChatMode::Config => build_config_preamble(&self.store, &self.root, &self.redactor),
                ChatMode::Help => build_help_preamble(
                    self.app_store.as_ref(),
                    &self.store,
                    self.config_dir().as_deref(),
                    &self.root,
                    &self.redactor,
                ),
                ChatMode::Project => {
                    let sub_note = self.build_parent_subagents_note(use_subagents);
                    build_session_preamble_with_guidance(
                        &profile,
                        &policy,
                        thread.permission_mode,
                        &resolved_skills,
                        &resolved_instructions,
                        use_memory,
                        sub_note.as_deref(),
                        &self.redactor,
                    )
                }
            };
            format!("{preamble}\n\n{message}")
        } else {
            match extra_context {
                Some(context) => format!("{context}\n\n{cleaned}"),
                None => cleaned.clone(),
            }
        };

        let (next_turn, permission_mode) = self.store.atomic(|store| {
            // Reload inside the transaction so concurrent `Runner::start_for_thread` updates
            // (`task_id`, `RunCard` seq) are never clobbered by a stale `Thread` snapshot.
            let mut thread = store.thread(thread_id)?;
            if thread.chat_mode.is_saio_assistant() {
                thread.permission_mode = PermissionMode::ReadOnly;
            } else if thread.permission_mode != PermissionMode::Plan {
                thread.permission_mode = PermissionMode::default_for(&profile);
            }
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.status.is_active() {
                return Err(Error::Validation("thread_active"));
            }
            if !thread.chat_mode.is_saio_assistant()
                && thread.location == ExecutionLocation::Local
                && store.has_active_local_thread(Some(thread_id))?
            {
                return Err(Error::Validation("local_turn_active"));
            }
            if thread.status == ThreadStatus::BudgetExceeded || thread.budget.exhausted.is_some() {
                return Err(Error::Validation("thread_budget_exceeded"));
            }
            let next_turn = thread.active_turn.saturating_add(1);
            let now = store.now()?;
            if thread.title_is_default || thread.title.trim().is_empty() {
                let derived = derive_title_from_message(&cleaned);
                if !derived.is_empty() {
                    thread.title = derived;
                    thread.title_is_default = false;
                }
            }
            thread.active_turn = next_turn;
            thread.usage.turns = thread.usage.turns.saturating_add(1);
            thread.status = ThreadStatus::Running;
            thread.updated_at = now.clone();
            thread.last_turn_at = Some(now.clone());

            if let Some(qid) = pop_queued_id {
                let pos = thread
                    .queued_messages
                    .iter()
                    .position(|m| m.id == qid)
                    .ok_or(Error::Validation("not_found"))?;
                thread.queued_messages.remove(pos);
            }

            if thread.permission_mode == PermissionMode::Plan {
                update_pending_plan_proposals(
                    store,
                    thread_id,
                    PlanProposalStatus::Superseded,
                    &now,
                )?;
            }

            let seq = store.next_thread_seq(thread_id)?;
            store.save_thread_item(&ThreadItem {
                id: store.new_id("ti")?,
                thread_id: thread_id.to_owned(),
                turn: next_turn,
                seq,
                created_at: now.clone(),
                kind: ThreadItemKind::OperatorMessage {
                    text: cleaned.clone(),
                    attachments: attachment_meta,
                },
            })?;
            store.save_thread(&thread)?;
            Ok((next_turn, thread.permission_mode))
        })?;
        self.paused_queues.remove(thread_id);
        self.take_stop_requested(thread_id);
        self.stop_consumed_by_finish.remove(thread_id);

        if needs_new_session {
            self.emit_changed(thread_id);
            self.cancel_pending_waits_for_thread(
                thread_id,
                "session_replaced",
                "Parent session was replaced.",
            );
            if let Some(mut old) = self.sessions.remove(thread_id) {
                old.deny_pending_and_shutdown("session_replaced");
            }
            let mut live = match self.open_live_session(
                thread_id,
                &profile,
                &policy,
                thread.model_override.clone(),
                thread.effort,
                thread.permission_mode,
                chat_mode,
                workdir,
                skills_fp,
                instructions_fp,
                use_memory,
                config_mcp,
                use_subagents,
            ) {
                Ok(live) => live,
                Err(err) => {
                    // The message is in the history, so the composer does not get it back.
                    self.fail_active_turn(thread_id, None, err.code(), None, None);
                    self.emit_failed(Some(thread_id), err, None);
                    return Ok(());
                }
            };
            if self.stopped_while_opening(thread_id) {
                live.deny_pending_and_shutdown("interrupted");
                return Ok(());
            }
            self.sessions.insert(thread_id.to_owned(), live);
        }

        let send_res = {
            let live = self
                .sessions
                .get_mut(thread_id)
                .ok_or(Error::Validation("invalid_state"))?;
            live.start_turn_state(next_turn, permission_mode);
            let session_effort = live.session_effort;
            live.session.send_turn(SessionTurn {
                turn: next_turn,
                text: turn_text,
                permission_mode,
                effort: session_effort,
            })
        };

        if let Err(code) = send_res {
            let dead = self.sessions.remove(thread_id);
            self.fail_active_turn(thread_id, dead, code, None, None);
            return Err(Error::Validation(code));
        }

        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn stop_turn(&mut self, thread_id: &str) -> Result<()> {
        self.take_stop_requested(thread_id);
        self.paused_queues.insert(thread_id.to_owned());
        let stopped_subs = self.stop_all_subagents_for_thread(thread_id, true);
        let Some(live) = self.sessions.get_mut(thread_id) else {
            if self.stop_consumed_by_finish.remove(thread_id) || stopped_subs > 0 {
                return Ok(());
            }
            let thread = self.store.thread(thread_id)?;
            if thread.status.is_active() {
                self.reconcile_interrupted(thread_id, None, None);
                return Ok(());
            }
            return Err(Error::Validation("invalid_state"));
        };
        if live.active_turn.is_none() {
            if self.stop_consumed_by_finish.remove(thread_id) || stopped_subs > 0 {
                return Ok(());
            }
            return Err(Error::Validation("invalid_state"));
        }
        self.stop_consumed_by_finish.remove(thread_id);
        let interrupt_result = live.session.interrupt();
        if interrupt_result.is_ok() {
            live.interrupt_requested = Some(Instant::now());
            Ok(())
        } else {
            // Client cannot confirm interruption: deny pending approvals, close session & reconcile.
            let mut removed = self.sessions.remove(thread_id);
            if let Some(ref mut dead) = removed {
                dead.deny_pending_and_shutdown("interrupted");
            }
            self.reconcile_interrupted(thread_id, removed, None);
            Ok(())
        }
    }

    pub(super) fn resolve_approval(
        &mut self,
        thread_id: &str,
        request_id: &str,
        approved: bool,
    ) -> Result<()> {
        let is_parent_approval = self
            .sessions
            .get(thread_id)
            .is_some_and(|live| live.pending_approvals.contains_key(request_id));
        if !is_parent_approval && request_id.contains(':') {
            return self.resolve_subagent_approval(thread_id, request_id, approved);
        }
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(active_turn) = live.active_turn else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(pending) = live.pending_approvals.remove(request_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        if pending.turn != active_turn {
            return Err(Error::Validation("approval_stale"));
        }

        let now = self.store.now()?;
        let mut item: ThreadItem = self
            .store
            .get(crate::store::THREAD_ITEM, &pending.item_id)?;
        if let ThreadItemKind::Approval {
            status, decided_at, ..
        } = &mut item.kind
        {
            if *status != ThreadApprovalStatus::Pending {
                return Err(Error::Validation("approval_decided"));
            }
            *status = if approved {
                ThreadApprovalStatus::Approved
            } else {
                ThreadApprovalStatus::Denied
            };
            *decided_at = Some(now.clone());
        } else {
            return Err(Error::Validation("invalid_state"));
        }

        let mut thread = self.store.thread(thread_id)?;
        let still_waiting = !live.pending_approvals.is_empty();
        if !still_waiting {
            if thread.status == ThreadStatus::AwaitingApproval {
                thread.status = ThreadStatus::Running;
            }
            live.resume_active_timer();
        }
        thread.updated_at = now;
        self.store.atomic(|store| {
            store.save_thread_item(&item)?;
            store.save_thread(&thread)?;
            Ok(())
        })?;

        let reply = ApprovalReply {
            request_id: request_id.to_owned(),
            turn: pending.turn,
            approved,
            reason: (!approved).then_some("operator_denied"),
        };
        if let Err(code) = live.session.respond_approval(reply) {
            let mut dead = self.sessions.remove(thread_id);
            if let Some(ref mut s) = dead {
                s.deny_pending_and_shutdown(code);
            }
            self.fail_active_turn(thread_id, dead, code, None, None);
            return Err(Error::Validation(code));
        }

        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn archive_thread(&mut self, thread_id: &str) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        if thread.status.is_active()
            || self.git_jobs.contains_key(thread_id)
            || self.has_active_subagents_for_thread(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        self.shutdown_subagent_sessions_for_thread(thread_id, "archived");
        // The client holds the worktree, so it goes first. If the worktree then cannot be
        // saved, the thread stays as it was and the next message opens a new session.
        if let Some(mut live) = self.sessions.remove(thread_id) {
            live.deny_pending_and_shutdown("archived");
        }
        self.retire_worktree(&thread)?;
        self.store.atomic(|store| {
            store.withdraw_thread_git_jobs(thread_id)?;
            store.archive_thread(thread_id)?;
            Ok(())
        })?;
        self.paused_queues.remove(thread_id);
        self.take_stop_requested(thread_id);
        self.stop_consumed_by_finish.remove(thread_id);
        self.emit_changed(thread_id);
        self.emit_archived(thread_id);
        Ok(())
    }

    /// Removes an idle conversation for good. The worktree folder goes first (saved on its branch
    /// unless the branch is being deleted too), then the branch if asked, then the records, so a
    /// Git failure leaves the conversation as it was.
    pub(super) fn delete_thread(&mut self, thread_id: &str, delete_branch: bool) -> Result<()> {
        let thread = match self.store.thread(thread_id) {
            Ok(thread) => thread,
            // A second request for a thread that is already gone has nothing left to do.
            Err(Error::NotFound) => {
                self.emit_deleted(thread_id);
                return Ok(());
            }
            Err(err) => return Err(err),
        };
        if thread.status.is_active()
            || self.git_jobs.contains_key(thread_id)
            || self.has_active_subagents_for_thread(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        // `-D` only ever touches the branch SAIO made for this thread, never one a damaged
        // record happens to name.
        let owned_branch = tree_spec(thread_id, "").branch;
        if delete_branch
            && thread.worktree_branch.is_some()
            && thread.worktree_branch != owned_branch
        {
            return Err(Error::Validation("worktree_failed"));
        }
        self.shutdown_subagent_sessions_for_thread(thread_id, "deleted");
        if let Some(mut live) = self.sessions.remove(thread_id) {
            live.deny_pending_and_shutdown("deleted");
        }
        if delete_branch {
            if std::fs::symlink_metadata(tree_dir(&self.root, thread_id)).is_ok() {
                self.remove_tree_folder(self.backend.vcs(), thread_id)?;
            }
            if let Some(branch) = &thread.worktree_branch {
                self.backend
                    .vcs()
                    .delete_branch(branch, true)
                    .map_err(Error::Validation)?;
            }
        } else {
            self.retire_worktree(&thread)?;
        }
        // Only remove subagent worktrees/branches/IPC after parent Git cleanup succeeded,
        // so a parent Git failure leaves subagent artifacts intact.
        self.cleanup_subagent_artifacts_for_thread(thread_id, delete_branch);
        self.store.delete_thread(thread_id)?;
        // The client's own files for it: `agy` keeps the conversation there, unredacted.
        if let Ok(files) = crate::project::session_dir(&self.root, thread_id) {
            let _ = std::fs::remove_dir_all(files);
        }
        self.paused_queues.remove(thread_id);
        self.take_stop_requested(thread_id);
        self.stop_consumed_by_finish.remove(thread_id);
        self.emit_deleted(thread_id);
        Ok(())
    }

    pub(super) fn unarchive_thread(&mut self, thread_id: &str) -> Result<()> {
        if self.git_jobs.contains_key(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        self.store.unarchive_thread(thread_id)?;
        self.emit_changed(thread_id);
        Ok(())
    }
}
