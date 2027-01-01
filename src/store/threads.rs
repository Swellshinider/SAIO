use std::collections::HashSet;

use super::validate::{clean_model_override, clean_skill_overrides};
use super::*;

/// The newest threads of a project, see `Store::recent_threads`.
pub struct RecentThreads {
    pub threads: Vec<Thread>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub total: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub skipped: usize,
}

impl Store {
    // ---- Threads -----------------------------------------------------------

    pub fn build_thread_with_profile(
        &self,
        id: String,
        input: ThreadCreate,
        profile: &AgentProfile,
    ) -> Result<Thread> {
        if !profile.enabled {
            return Err(Error::Validation("agent_disabled"));
        }
        let model_override = clean_model_override(input.model_override)?;
        let (title, title_is_default) = match input.title.as_deref().map(clean_thread_title) {
            Some(t) if !t.is_empty() => (t, false),
            _ => (String::new(), true),
        };
        let permission_mode = if input.chat_mode.is_saio_assistant() {
            PermissionMode::ReadOnly
        } else if input.permission_mode == Some(PermissionMode::Plan) {
            PermissionMode::Plan
        } else {
            PermissionMode::default_for(profile)
        };
        let location = if input.chat_mode.is_saio_assistant() {
            ExecutionLocation::Local
        } else {
            input.location
        };
        let effort = if input.effort == ReasoningEffort::Default {
            profile.model_policy.effort
        } else {
            input.effort
        };
        let budget = ThreadBudget::from_project_budget(&self.budget()?);
        let now = self.now()?;
        Ok(Thread {
            id,
            title,
            title_is_default,
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            provider_id: profile.model_policy.provider.clone(),
            profile_model: profile.model_policy.model.clone(),
            model_override,
            effort,
            location,
            permission_mode,
            chat_mode: input.chat_mode,
            skill_overrides: clean_skill_overrides(input.skill_overrides),
            instruction_overrides: clean_skill_overrides(input.instruction_overrides),
            task_id: input.task_id,
            status: ThreadStatus::Idle,
            active_turn: 0,
            session: None,
            usage: ThreadUsage::default(),
            budget,
            worktree_branch: None,
            base_commit: None,
            base_branch: None,
            worktree_checkpoint: None,
            queued_messages: Vec::new(),
            archived: false,
            created_at: now.clone(),
            updated_at: now,
            last_turn_at: None,
        })
    }

    /// Builds a direct-chat thread backed directly by a provider and model, without an `AgentProfile`.
    pub fn build_direct_chat_thread(
        &self,
        id: String,
        input: ThreadCreate,
        provider_id: &str,
        provider_name: &str,
        model: &str,
    ) -> Result<Thread> {
        let model = clean_model_override(Some(model.to_owned()))?
            .ok_or(Error::Validation("model_required"))?;
        let (title, title_is_default) = match input.title.as_deref().map(clean_thread_title) {
            Some(t) if !t.is_empty() => (t, false),
            _ => (String::new(), true),
        };
        let permission_mode = if input.chat_mode.is_saio_assistant() {
            PermissionMode::ReadOnly
        } else if input.permission_mode == Some(PermissionMode::Plan) {
            PermissionMode::Plan
        } else {
            PermissionMode::default_for_provider(provider_id)
        };
        let location = if input.chat_mode.is_saio_assistant() {
            ExecutionLocation::Local
        } else {
            input.location
        };
        let budget = ThreadBudget::from_project_budget(&self.budget()?);
        let now = self.now()?;
        Ok(Thread {
            id,
            title,
            title_is_default,
            profile_id: String::new(),
            profile_name: provider_name.to_owned(),
            provider_id: provider_id.to_owned(),
            profile_model: model,
            model_override: None,
            effort: input.effort,
            location,
            permission_mode,
            chat_mode: input.chat_mode,
            skill_overrides: clean_skill_overrides(input.skill_overrides),
            instruction_overrides: clean_skill_overrides(input.instruction_overrides),
            task_id: input.task_id,
            status: ThreadStatus::Idle,
            active_turn: 0,
            session: None,
            usage: ThreadUsage::default(),
            budget,
            worktree_branch: None,
            base_commit: None,
            base_branch: None,
            worktree_checkpoint: None,
            queued_messages: Vec::new(),
            archived: false,
            created_at: now.clone(),
            updated_at: now,
            last_turn_at: None,
        })
    }

    #[cfg(test)]
    pub fn build_thread(&self, id: String, input: ThreadCreate) -> Result<Thread> {
        let profile = self.agent(&input.profile_id)?;
        self.build_thread_with_profile(id, input, &profile)
    }

    #[cfg(test)]
    pub fn create_thread(&self, input: ThreadCreate) -> Result<Thread> {
        let id = self.new_id("th")?;
        let thread = self.build_thread(id, input)?;
        self.put(THREAD, &thread.id, &thread)?;
        Ok(thread)
    }

    #[cfg(test)]
    pub fn create_thread_from(&self, app_store: &Store, input: ThreadCreate) -> Result<Thread> {
        let profile = app_store.agent(&input.profile_id)?;
        let id = self.new_id("th")?;
        let thread = self.build_thread_with_profile(id, input, &profile)?;
        self.put(THREAD, &thread.id, &thread)?;
        Ok(thread)
    }

    pub fn thread(&self, id: &str) -> Result<Thread> {
        self.get(THREAD, id)
    }

    pub fn save_thread(&self, thread: &Thread) -> Result<()> {
        self.put(THREAD, &thread.id, thread)
    }

    /// Threads of the project, newest updated first, capped at `limit`.
    /// Corrupted documents are skipped and counted, never blocking the listing or inflating `total`.
    pub fn recent_threads(&self, limit: usize, include_archived: bool) -> Result<RecentThreads> {
        let filter = if include_archived {
            "1 = 1"
        } else {
            "CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.archived'), 0) = 0 ELSE 1 END"
        };
        let query_sql = format!(
            "SELECT data FROM docs WHERE kind = ?1 AND ({filter})
             ORDER BY CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.updated_at'), '') ELSE '' END DESC,
                      rowid DESC"
        );
        let mut statement = self.conn.prepare(&query_sql)?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        let (mut threads, mut total, mut skipped) = (Vec::new(), 0usize, 0usize);
        for row in rows {
            match serde_json::from_str::<Thread>(&row?) {
                Ok(thread) => {
                    total += 1;
                    if threads.len() < limit {
                        threads.push(thread);
                    }
                }
                Err(_) => skipped += 1,
            }
        }
        Ok(RecentThreads {
            threads,
            total,
            skipped,
        })
    }

    /// Non-archived threads linked to `task_id`, newest updated first.
    /// Corrupted documents are skipped leniently.
    pub fn threads_for_task(&self, task_id: &str) -> Result<Vec<Thread>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN COALESCE(json_extract(data, '$.archived'), 0) = 0
              AND json_extract(data, '$.task_id') = ?2
             ELSE 0 END
             ORDER BY COALESCE(json_extract(data, '$.updated_at'), '') DESC, rowid DESC",
        )?;
        let rows = statement.query_map(params![THREAD, task_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(thread) = serde_json::from_str::<Thread>(&row?) {
                out.push(thread);
            }
        }
        Ok(out)
    }

    /// Threads currently executing a turn or waiting on an inline approval.
    /// Lenient: unreadable documents are skipped so one damaged record never hides active threads.
    pub fn active_threads(&self) -> Result<Vec<Thread>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
             ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(thread) = serde_json::from_str::<Thread>(&row?) {
                out.push(thread);
            }
        }
        Ok(out)
    }

    /// True if any thread in the project has an active turn or pending approval.
    pub fn has_active_thread(&self) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
             ELSE 0 END",
            params![THREAD],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// True if another Local-mode thread currently owns the project checkout.
    pub fn has_active_local_thread(&self, exclude_id: Option<&str>) -> Result<bool> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
              AND json_extract(data, '$.location') = 'local'
             ELSE 0 END",
        )?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        for row in rows {
            let id = row?;
            if exclude_id != Some(id.as_str()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn rename_thread(&self, id: &str, title: &str) -> Result<Thread> {
        let title = clean_thread_title(title);
        if title.is_empty() {
            return Err(Error::Validation("title_required"));
        }
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        thread.title = title;
        thread.title_is_default = false;
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Updates the model and effort between turns, keeping permissions bound to the agent profile.
    pub fn update_thread_controls_with_profile(
        &self,
        id: &str,
        model_override: Option<String>,
        effort: ReasoningEffort,
        profile: &AgentProfile,
    ) -> Result<Thread> {
        let model_override = clean_model_override(model_override)?;
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.model_override = model_override;
        thread.effort = effort;
        if thread.permission_mode != PermissionMode::Plan {
            thread.permission_mode = PermissionMode::default_for(profile);
        }
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Updates provider, model, and effort between turns for a direct-chat thread.
    pub fn update_direct_chat_controls(
        &self,
        id: &str,
        provider_id: &str,
        provider_name: &str,
        model: &str,
        effort: ReasoningEffort,
    ) -> Result<Thread> {
        let model = clean_model_override(Some(model.to_owned()))?
            .ok_or(Error::Validation("model_required"))?;
        let mut thread = self.thread(id)?;
        if !thread.is_direct_chat() {
            return Err(Error::Validation("invalid_state"));
        }
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.provider_id = provider_id.to_owned();
        thread.profile_name = provider_name.to_owned();
        thread.profile_model = model;
        thread.model_override = None;
        thread.effort = effort;
        if thread.permission_mode != PermissionMode::Plan {
            thread.permission_mode = PermissionMode::default_for_provider(provider_id);
        }
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    #[cfg(test)]
    pub fn update_thread_controls(
        &self,
        id: &str,
        model_override: Option<String>,
    ) -> Result<Thread> {
        let thread = self.thread(id)?;
        let profile = self.agent(&thread.profile_id)?;
        self.update_thread_controls_with_profile(id, model_override, thread.effort, &profile)
    }

    /// Updates per-conversation global skill overrides while the thread is idle and unarchived.
    pub fn update_thread_skills(
        &self,
        id: &str,
        overrides: ThreadSkillOverrides,
    ) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.skill_overrides = clean_skill_overrides(overrides);
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    pub fn update_thread_instructions(
        &self,
        id: &str,
        overrides: ThreadSkillOverrides,
    ) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.instruction_overrides = clean_skill_overrides(overrides);
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    pub fn archive_thread(&self, id: &str) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        if !thread.archived {
            thread.archived = true;
            thread.status = ThreadStatus::Archived;
            thread.session = None;
            thread.queued_messages.clear();
            thread.updated_at = self.now()?;
            self.save_thread(&thread)?;
        }
        Ok(thread)
    }

    /// Permanently removes an idle conversation and its transcript.
    pub fn delete_thread(&self, id: &str) -> Result<()> {
        let thread = self.thread(id)?;
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        self.atomic(|store| {
            store.delete_subagents_for_thread(id)?;
            store.conn.execute(
                "DELETE FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END",
                params![THREAD_ITEM, id],
            )?;
            store.remove(THREAD, id)
        })
    }

    /// Restores an archived conversation to `Idle` (or `BudgetExceeded` if its budget was
    /// exhausted). A Worktree thread keeps its branch and checkpoint so the next turn rebuilds
    /// its worktree via `resume_worktree`.
    pub fn unarchive_thread(&self, id: &str) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if !thread.archived {
            return Err(Error::Validation("invalid_state"));
        }
        thread.archived = false;
        thread.status = if thread.budget.exhausted.is_some() {
            ThreadStatus::BudgetExceeded
        } else {
            ThreadStatus::Idle
        };
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    pub fn extend_thread_budget(
        &self,
        id: &str,
        dimension: BudgetDimension,
        delta: u64,
    ) -> Result<Thread> {
        if delta == 0 {
            return Err(Error::Validation("limits_invalid"));
        }
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        let usage = thread.usage.clone();
        thread.budget.extend(dimension, delta, &usage);
        if thread.status == ThreadStatus::BudgetExceeded && thread.budget.exhausted.is_none() {
            thread.status = ThreadStatus::Idle;
        }
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// The conversation whose transcript holds the card of `run_id`, archived or not.
    /// Unreadable documents are skipped.
    pub fn run_host_thread(&self, run_id: &str) -> Result<Option<Thread>> {
        let mut statement = self.conn.prepare(
            "SELECT t.data FROM docs i JOIN docs t ON t.kind = ?2 AND t.id =
                 CASE WHEN json_valid(i.data) THEN json_extract(i.data, '$.thread_id') END
             WHERE i.kind = ?1 AND CASE WHEN json_valid(i.data)
             THEN json_extract(i.data, '$.kind.type') = 'run_card'
              AND json_extract(i.data, '$.kind.run_id') = ?3
             ELSE 0 END ORDER BY i.rowid",
        )?;
        let rows = statement.query_map(params![THREAD_ITEM, THREAD, run_id], |row| {
            row.get::<_, String>(0)
        })?;
        for row in rows {
            if let Ok(thread) = serde_json::from_str::<Thread>(&row?) {
                return Ok(Some(thread));
            }
        }
        Ok(None)
    }

    /// Every run some conversation holds the card of, as `run_host_thread` finds them, read
    /// in one query.
    pub fn hosted_run_ids(&self) -> Result<HashSet<String>> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(i.data, '$.kind.run_id'), t.data
             FROM docs i JOIN docs t ON t.kind = ?2 AND t.id =
                 CASE WHEN json_valid(i.data) THEN json_extract(i.data, '$.thread_id') END
             WHERE i.kind = ?1 AND CASE WHEN json_valid(i.data)
             THEN json_extract(i.data, '$.kind.type') = 'run_card'
             ELSE 0 END",
        )?;
        let rows = statement.query_map(params![THREAD_ITEM, THREAD], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut hosted = HashSet::new();
        for row in rows {
            if let (Some(run_id), thread) = row?
                && serde_json::from_str::<Thread>(&thread).is_ok()
            {
                hosted.insert(run_id);
            }
        }
        Ok(hosted)
    }

    /// Ordered transcript items of `thread_id`, skipping unreadable documents leniently.
    pub fn thread_items_lenient(&self, thread_id: &str) -> Result<(Vec<ThreadItem>, usize)> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.thread_id') = ?2
                 AND json_extract(data, '$.kind.type') IS NOT 'guide_stage'
             ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![THREAD_ITEM, thread_id], |row| {
            row.get::<_, String>(0)
        })?;
        let (mut items, mut skipped) = (Vec::new(), 0);
        for row in rows {
            match serde_json::from_str::<ThreadItem>(&row?) {
                Ok(item) => items.push(item),
                Err(_) => skipped += 1,
            }
        }
        items.sort_by_key(|i| i.seq);
        Ok((items, skipped))
    }

    pub fn save_thread_item(&self, item: &ThreadItem) -> Result<()> {
        self.put(THREAD_ITEM, &item.id, item)
    }

    /// Unconsumed approvals never survive archive or process recovery.
    pub fn withdraw_thread_git_jobs(&self, thread_id: &str) -> Result<()> {
        let now = self.now()?;
        for mut item in self.thread_items_lenient(thread_id)?.0 {
            if let ThreadItemKind::GitJob {
                status, decided_at, ..
            } = &mut item.kind
                && matches!(*status, GitJobStatus::Pending | GitJobStatus::Approved)
            {
                *status = GitJobStatus::Withdrawn;
                *decided_at = Some(now.clone());
                self.save_thread_item(&item)?;
            }
        }
        Ok(())
    }

    /// Threads with a Git approval still waiting, found without reading any transcript.
    pub fn threads_with_pending_git_job(&self) -> Result<std::collections::HashSet<String>> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT json_extract(data, '$.thread_id') FROM docs WHERE kind = ?1
             AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.kind.type') = 'git_job'
              AND json_extract(data, '$.kind.status') = 'pending'
             ELSE 0 END",
        )?;
        let rows =
            statement.query_map(params![THREAD_ITEM], |row| row.get::<_, Option<String>>(0))?;
        let mut ids = std::collections::HashSet::new();
        for row in rows {
            ids.extend(row?);
        }
        Ok(ids)
    }

    pub fn next_thread_seq(&self, thread_id: &str) -> Result<u64> {
        let max_seq: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(CAST(json_extract(data, '$.seq') AS INTEGER))
                 FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END",
                params![THREAD_ITEM, thread_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(max_seq.map_or(1, |n| u64::try_from(n).unwrap_or(0).saturating_add(1)))
    }

    /// Marks every active thread `interrupted`, closes streaming items, and withdraws any
    /// pending inline approvals. Runs on project open under `.saio/lock` and on shutdown.
    pub fn interrupt_threads(&self) -> Result<Vec<String>> {
        self.atomic(|store| {
            let mut changed = Vec::new();
            let now = store.now()?;
            for mut thread in store.list_lenient::<Thread>(THREAD)?.0 {
                store.withdraw_thread_git_jobs(&thread.id)?;
                let was_active = thread.status.is_active();
                let stale_session = thread.session.as_ref().is_some_and(|s| !s.resumable);
                if !was_active && !stale_session {
                    continue;
                }
                if was_active {
                    let (mut items, _) = store.thread_items_lenient(&thread.id)?;
                    for item in &mut items {
                        let mut dirty = false;
                        match &mut item.kind {
                            ThreadItemKind::AgentMessage { streaming, .. }
                            | ThreadItemKind::Reasoning { streaming, .. }
                                if *streaming =>
                            {
                                *streaming = false;
                                dirty = true;
                            }
                            ThreadItemKind::ToolCall { state, .. }
                                if *state == ToolItemState::Running =>
                            {
                                *state = ToolItemState::Failed;
                                dirty = true;
                            }
                            ThreadItemKind::Approval {
                                status, decided_at, ..
                            } if *status == ThreadApprovalStatus::Pending => {
                                *status = ThreadApprovalStatus::Withdrawn;
                                *decided_at = Some(now.clone());
                                dirty = true;
                            }
                            _ => {}
                        }
                        if dirty {
                            store.save_thread_item(item)?;
                        }
                    }
                    thread.status = ThreadStatus::Interrupted;
                    thread.updated_at = now.clone();
                    changed.push(thread.id.clone());
                }
                if stale_session {
                    thread.session = None;
                }
                store.save_thread(&thread)?;
            }
            for parent_id in store.interrupt_subagents(&now)? {
                if !changed.contains(&parent_id) {
                    changed.push(parent_id);
                }
            }
            Ok(changed)
        })
    }
}
