//! Plan mode transitions: switching permission mode, approving and dismissing plan proposals.

use super::*;

impl Worker {
    pub(super) fn set_permission_mode(
        &mut self,
        thread_id: &str,
        mode: PermissionMode,
    ) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        self.ensure_thread_idle_for_plan(thread_id, &thread)?;
        let target_mode = if mode == PermissionMode::Plan {
            PermissionMode::Plan
        } else if thread.is_direct_chat() {
            PermissionMode::default_for_provider(&thread.provider_id)
        } else {
            let app_store = self
                .app_store
                .as_ref()
                .ok_or(Error::Validation("app_db_unavailable"))?;
            let profile = app_store.agent(&thread.profile_id)?;
            PermissionMode::default_for(&profile)
        };

        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.status.is_active() {
                return Err(Error::Validation("thread_active"));
            }
            if !matches!(
                thread.status,
                ThreadStatus::Idle | ThreadStatus::Interrupted
            ) {
                return Err(Error::Validation("invalid_state"));
            }
            let now = store.now()?;
            let dismissed = if target_mode != PermissionMode::Plan {
                update_pending_plan_proposals(
                    store,
                    thread_id,
                    PlanProposalStatus::Dismissed,
                    &now,
                )?
            } else {
                false
            };
            if thread.permission_mode != target_mode
                || thread.chat_mode != ChatMode::Project
                || dismissed
            {
                thread.chat_mode = ChatMode::Project;
                thread.permission_mode = target_mode;
                thread.updated_at = now;
                store.save_thread(&thread)?;
            }
            Ok(())
        })?;

        self.close_session_if_mode_changed(
            thread_id,
            ChatMode::Project,
            target_mode,
            "mode_changed",
        );
        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn set_chat_mode(&mut self, thread_id: &str, mode: ChatMode) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        self.ensure_thread_idle_for_plan(thread_id, &thread)?;
        let target_permission_mode = if mode.is_saio_assistant() {
            PermissionMode::ReadOnly
        } else if thread.is_direct_chat() {
            PermissionMode::default_for_provider(&thread.provider_id)
        } else {
            let app_store = self
                .app_store
                .as_ref()
                .ok_or(Error::Validation("app_db_unavailable"))?;
            let profile = app_store.agent(&thread.profile_id)?;
            PermissionMode::default_for(&profile)
        };

        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.status.is_active() {
                return Err(Error::Validation("thread_active"));
            }
            if !matches!(
                thread.status,
                ThreadStatus::Idle | ThreadStatus::Interrupted
            ) {
                return Err(Error::Validation("invalid_state"));
            }
            let now = store.now()?;
            let dismissed =
                if mode.is_saio_assistant() || target_permission_mode != PermissionMode::Plan {
                    update_pending_plan_proposals(
                        store,
                        thread_id,
                        PlanProposalStatus::Dismissed,
                        &now,
                    )?
                } else {
                    false
                };
            if thread.chat_mode != mode
                || thread.permission_mode != target_permission_mode
                || dismissed
            {
                thread.chat_mode = mode;
                thread.permission_mode = target_permission_mode;
                thread.updated_at = now;
                store.save_thread(&thread)?;
            }
            Ok(())
        })?;

        self.close_session_if_mode_changed(thread_id, mode, target_permission_mode, "mode_changed");
        self.emit_changed(thread_id);
        Ok(())
    }

    pub(super) fn approve_plan(
        &mut self,
        thread_id: &str,
        proposal_id: &str,
        build_profile_id: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        self.ensure_thread_idle_for_plan(thread_id, &thread)?;
        if thread.location == ExecutionLocation::Local
            && self.has_active_local_writer(Some(thread_id))?
        {
            return Err(Error::Validation("local_turn_active"));
        }
        if thread.budget.exhausted.is_some() || thread.budget.hard_exceeded(&thread.usage).is_some()
        {
            return Err(Error::Validation("thread_budget_exceeded"));
        }
        if !self.backend.sessions_supported() {
            return Err(Error::Validation("session_unsupported"));
        }

        let (target_profile, _) = if let Some(pid) = build_profile_id {
            self.validate_runnable_profile(pid, None)?
        } else {
            self.resolve_thread_runtime(&thread)?
        };
        if !target_profile.permissions.can_write() {
            return Err(Error::Validation("plan_profile_read_only"));
        }
        let target_mode = PermissionMode::default_for(&target_profile);
        let switch_profile = build_profile_id.is_some();

        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.status.is_active() {
                return Err(Error::Validation("thread_active"));
            }
            if !matches!(
                thread.status,
                ThreadStatus::Idle | ThreadStatus::Interrupted
            ) {
                return Err(Error::Validation("invalid_state"));
            }
            let (items, _) = store.thread_items_lenient(thread_id)?;
            let mut proposal_item = items
                .into_iter()
                .find(|item| {
                    matches!(
                        &item.kind,
                        ThreadItemKind::PlanProposal { proposal_id: id, .. } if id == proposal_id
                    )
                })
                .ok_or(Error::NotFound)?;

            let now = store.now()?;
            let ThreadItemKind::PlanProposal {
                status,
                decided_at,
                build_profile_id: recorded_profile,
                ..
            } = &mut proposal_item.kind
            else {
                unreachable!()
            };
            if *status != PlanProposalStatus::Pending {
                return Err(Error::Validation("approval_decided"));
            }
            *status = PlanProposalStatus::Approved;
            *decided_at = Some(now.clone());
            *recorded_profile = (!target_profile.id.is_empty()).then(|| target_profile.id.clone());

            if switch_profile {
                thread.profile_id = target_profile.id.clone();
                thread.profile_name = target_profile.name.clone();
                thread.provider_id = target_profile.model_policy.provider.clone();
                thread.profile_model = target_profile.model_policy.model.clone();
                thread.model_override = None;
            }
            thread.permission_mode = target_mode;
            thread.updated_at = now;

            store.save_thread_item(&proposal_item)?;
            store.save_thread(&thread)?;
            Ok(())
        })?;

        if let Some(mut live) = self.sessions.remove(thread_id) {
            live.deny_pending_and_shutdown("plan_approved");
        }
        // Notify the UI of the committed approval, mode, and profile change even if
        // starting the implementation turn fails below.
        self.emit_changed(thread_id);

        let base = "Plan approved. Implement the approved plan.";
        let message = match note
            .map(|n| sanitize_multiline(&self.redactor, n.trim(), MAX_OPERATOR_MESSAGE_CHARS))
            .filter(|n| !n.trim().is_empty())
        {
            Some(clean_note) => format!("{base}\n\n{clean_note}"),
            None => base.to_owned(),
        };
        self.send_message_inner(thread_id, &message, &[], None)
    }

    pub(super) fn dismiss_plan(&mut self, thread_id: &str, proposal_id: &str) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        self.ensure_thread_idle_for_plan(thread_id, &thread)?;
        let target_mode = if thread.is_direct_chat() {
            PermissionMode::default_for_provider(&thread.provider_id)
        } else {
            let app_store = self
                .app_store
                .as_ref()
                .ok_or(Error::Validation("app_db_unavailable"))?;
            let profile = app_store.agent(&thread.profile_id)?;
            PermissionMode::default_for(&profile)
        };

        self.store.atomic(|store| {
            let mut thread = store.thread(thread_id)?;
            if thread.archived {
                return Err(Error::Validation("thread_archived"));
            }
            if thread.status.is_active() {
                return Err(Error::Validation("thread_active"));
            }
            if !matches!(
                thread.status,
                ThreadStatus::Idle | ThreadStatus::Interrupted
            ) {
                return Err(Error::Validation("invalid_state"));
            }
            let (items, _) = store.thread_items_lenient(thread_id)?;
            let mut proposal_item = items
                .into_iter()
                .find(|item| {
                    matches!(
                        &item.kind,
                        ThreadItemKind::PlanProposal { proposal_id: id, .. } if id == proposal_id
                    )
                })
                .ok_or(Error::NotFound)?;

            let now = store.now()?;
            let ThreadItemKind::PlanProposal {
                status, decided_at, ..
            } = &mut proposal_item.kind
            else {
                unreachable!()
            };
            if *status != PlanProposalStatus::Pending {
                return Err(Error::Validation("approval_decided"));
            }
            *status = PlanProposalStatus::Dismissed;
            *decided_at = Some(now.clone());

            thread.permission_mode = target_mode;
            thread.updated_at = now;

            store.save_thread_item(&proposal_item)?;
            store.save_thread(&thread)?;
            Ok(())
        })?;

        self.close_session_if_mode_changed(
            thread_id,
            ChatMode::Project,
            target_mode,
            "mode_changed",
        );
        self.emit_changed(thread_id);
        Ok(())
    }

    fn ensure_thread_idle_for_plan(&self, thread_id: &str, thread: &Thread) -> Result<()> {
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active()
            || self.has_active_subagents_for_thread(thread_id)
            || self.git_jobs.contains_key(thread_id)
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
        {
            return Err(Error::Validation("thread_active"));
        }
        if !matches!(
            thread.status,
            ThreadStatus::Idle | ThreadStatus::Interrupted
        ) {
            return Err(Error::Validation("invalid_state"));
        }
        Ok(())
    }

    fn close_session_if_mode_changed(
        &mut self,
        thread_id: &str,
        target_chat_mode: ChatMode,
        target_mode: PermissionMode,
        reason: &'static str,
    ) {
        let should_close = self.sessions.get(thread_id).is_some_and(|live| {
            live.chat_mode != target_chat_mode
                || (live.permission_mode != target_mode
                    && !live
                        .session
                        .supports_mode_switch(live.permission_mode, target_mode))
        });
        if should_close && let Some(mut live) = self.sessions.remove(thread_id) {
            live.deny_pending_and_shutdown(reason);
        }
    }
}

/// Transitions every `Pending` `PlanProposal` item on `thread_id` to `new_status`.
pub(super) fn update_pending_plan_proposals(
    store: &Store,
    thread_id: &str,
    new_status: PlanProposalStatus,
    now: &str,
) -> Result<bool> {
    let mut changed = false;
    let (items, _) = store.thread_items_lenient(thread_id)?;
    for mut item in items {
        if let ThreadItemKind::PlanProposal {
            status, decided_at, ..
        } = &mut item.kind
            && *status == PlanProposalStatus::Pending
        {
            *status = new_status;
            *decided_at = Some(now.to_owned());
            store.save_thread_item(&item)?;
            changed = true;
        }
    }
    Ok(changed)
}
