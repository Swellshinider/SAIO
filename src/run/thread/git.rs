//! Git actions on a thread's worktree: changes, diffs and approved jobs.

use super::*;

impl Worker {
    pub(super) fn git_action(&mut self, command: ThreadCommand, thread_id: &str) -> Result<()> {
        let mut thread = self.store.thread(thread_id)?;
        // The project's policy decides hooks, signing and the remote of this Git action.
        let vcs = self.backend.vcs_with_policy(&self.store.tool_policy()?);
        let read_only = matches!(
            command,
            ThreadCommand::RefreshChanges { .. } | ThreadCommand::LoadDiff { .. }
        );
        // Even a read only look would rebuild the worktree that archive removed.
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if !read_only {
            if thread.status.is_active()
                || self.has_active_subagents_for_thread(thread_id)
                || self
                    .sessions
                    .get(thread_id)
                    .is_some_and(|s| s.active_turn.is_some())
                || (self.git_jobs.contains_key(thread_id)
                    && !matches!(
                        command,
                        ThreadCommand::ApproveGit { .. } | ThreadCommand::DenyGit { .. }
                    ))
            {
                return Err(Error::Validation("thread_active"));
            }
            // A Local thread works in the project checkout: it has changes, not a branch.
            if thread.location == ExecutionLocation::Local
                && !matches!(
                    command,
                    ThreadCommand::Commit { .. } | ThreadCommand::Discard { .. }
                )
            {
                return Err(Error::Validation("git_action_local_unsupported"));
            }
            if thread.location == ExecutionLocation::Local
                && self.has_active_local_writer(Some(thread_id))?
            {
                return Err(Error::Validation("local_turn_active"));
            }
        }
        match command {
            ThreadCommand::RefreshChanges { .. } => self.refresh_changes(&mut thread, &*vcs),
            ThreadCommand::LoadDiff { path, .. } => {
                let (dir, base) = self.changes_target(&mut thread, &*vcs)?;
                let diff = vcs
                    .file_diff(&dir, &base, &path)
                    .map_err(Error::Validation)?;
                let _ = self.notices.send(ThreadNotice::Diff {
                    thread_id: thread.id,
                    diff,
                });
                Ok(())
            }
            ThreadCommand::Commit { message, .. } => {
                let message = sanitize_multiline(&self.redactor, message.trim(), 4000);
                if message.trim().is_empty() {
                    return Err(Error::Validation("empty_message"));
                }
                let (dir, _) = self.changes_target(&mut thread, &*vcs)?;
                vcs.commit_message(
                    &dir,
                    &Author {
                        name: "SAIO".into(),
                        email: "saio@saio.invalid".into(),
                    },
                    &message,
                )
                .map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread, &*vcs)
            }
            ThreadCommand::Merge { .. } => {
                let base_branch = thread
                    .base_branch
                    .clone()
                    .filter(|b| crate::run::git::is_safe_branch(b))
                    .ok_or(Error::Validation("base_branch_unknown"))?;
                // A Local turn or Local write subagent works in the very checkout the merge changes.
                if self.has_active_local_writer(None)? {
                    return Err(Error::Validation("local_turn_active"));
                }
                let (dir, _) = self.changes_target(&mut thread, &*vcs)?;
                let branch = thread
                    .worktree_branch
                    .as_deref()
                    .ok_or(Error::Validation("worktree_failed"))?;
                vcs.merge_into_base(&dir, branch, &base_branch)
                    .map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread, &*vcs)
            }
            ThreadCommand::Discard { .. } => {
                let (dir, _) = self.changes_target(&mut thread, &*vcs)?;
                vcs.discard(&dir).map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread, &*vcs)
            }
            ThreadCommand::RequestGit { action, .. } => self.request_git(&mut thread, action, vcs),
            ThreadCommand::ApproveGit { request_id, .. } => {
                self.resolve_git(&thread, &request_id, true, vcs)
            }
            ThreadCommand::DenyGit { request_id, .. } => {
                self.resolve_git(&thread, &request_id, false, vcs)
            }
            _ => unreachable!(),
        }
    }

    fn changes_target(&self, thread: &mut Thread, vcs: &dyn Vcs) -> Result<(PathBuf, String)> {
        if thread.location == ExecutionLocation::Local {
            return Ok((self.root.clone(), "HEAD".into()));
        }
        let dir = self.ensure_worktree_with_vcs(thread, vcs)?;
        self.store.save_thread(thread)?;
        let base = thread
            .base_commit
            .clone()
            .ok_or(Error::Validation("worktree_failed"))?;
        Ok((dir, base))
    }

    fn refresh_changes(&self, thread: &mut Thread, vcs: &dyn Vcs) -> Result<()> {
        let (dir, base) = self.changes_target(thread, vcs)?;
        let changes = vcs.changes(&dir, &base).map_err(Error::Validation)?;
        let _ = self.notices.send(ThreadNotice::Changes {
            thread_id: thread.id.clone(),
            changes,
        });
        Ok(())
    }

    /// The operator's Push or Open PR: a job bound to the branch's current head, run at once.
    fn request_git(
        &mut self,
        thread: &mut Thread,
        action: GitJobAction,
        vcs: Arc<dyn Vcs>,
    ) -> Result<()> {
        let (items, _) = self.store.thread_items_lenient(&thread.id)?;
        if items.iter().any(|item| {
            matches!(
                item.kind,
                ThreadItemKind::GitJob {
                    status: GitJobStatus::Approved,
                    ..
                }
            )
        }) {
            return Err(Error::Validation("invalid_state"));
        }
        // A job still pending never ran (it waited for a confirmation, or its branch could not be
        // read): the new click replaces it.
        for mut item in items {
            if let ThreadItemKind::GitJob {
                status: status @ GitJobStatus::Pending,
                ..
            } = &mut item.kind
            {
                *status = GitJobStatus::Withdrawn;
                self.store.save_thread_item(&item)?;
            }
        }
        self.changes_target(thread, &*vcs)?;
        let branch = thread
            .worktree_branch
            .clone()
            .ok_or(Error::Validation("worktree_failed"))?;
        let head = vcs.branch_head(&branch).map_err(Error::Validation)?;
        let request_id = self.store.new_id("git")?;
        let item = ThreadItem {
            id: self.store.new_id("ti")?,
            thread_id: thread.id.clone(),
            turn: thread.active_turn,
            seq: self.store.next_thread_seq(&thread.id)?,
            created_at: self.store.now()?,
            kind: ThreadItemKind::GitJob {
                request_id: request_id.clone(),
                action,
                branch,
                head,
                status: GitJobStatus::Pending,
                decided_at: None,
                detail: None,
            },
        };
        self.store.save_thread_item(&item)?;
        self.resolve_git(thread, &request_id, true, vcs)
    }

    fn resolve_git(
        &mut self,
        thread: &Thread,
        request_id: &str,
        approved: bool,
        vcs: Arc<dyn Vcs>,
    ) -> Result<()> {
        let (items, _) = self.store.thread_items_lenient(&thread.id)?;
        let mut item = items.into_iter().find(|item| matches!(&item.kind,
            ThreadItemKind::GitJob { request_id: id, status: GitJobStatus::Pending, .. } if id == request_id
        )).ok_or(Error::Validation("git_approval_stale"))?;
        if self.git_jobs.contains_key(&thread.id) {
            return Err(Error::Validation("thread_active"));
        }
        let ThreadItemKind::GitJob {
            action,
            branch,
            head,
            status,
            decided_at,
            ..
        } = &mut item.kind
        else {
            unreachable!()
        };
        *decided_at = Some(self.store.now()?);
        if !approved {
            *status = GitJobStatus::Denied;
            self.store.save_thread_item(&item)?;
            self.emit_changed(&thread.id);
            return Ok(());
        }
        if thread.worktree_branch.as_deref() != Some(branch.as_str())
            || !crate::run::git::is_safe_branch(branch)
            || vcs.branch_head(branch).map_err(Error::Validation)? != *head
        {
            *status = GitJobStatus::Withdrawn;
            self.store.save_thread_item(&item)?;
            self.emit_changed(&thread.id);
            return Err(Error::Validation("git_approval_stale"));
        }
        *status = GitJobStatus::Approved;
        let (action, branch, head) = (*action, branch.clone(), head.clone());
        self.store.save_thread_item(&item)?;
        self.emit_changed(&thread.id);
        let tx = self.tx.clone();
        let thread_id = thread.id.clone();
        let title = sanitize_line(&self.redactor, &thread.title, thread.title.chars().count());
        let body = format!("SAIO thread {} on branch {}.", thread.id, branch);
        let base = thread
            .base_branch
            .clone()
            .filter(|b| crate::run::git::is_safe_branch(b))
            .unwrap_or_default();
        let handle = std::thread::spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| {
                // Recheck on the worker before any remote call as well as at approval.
                if vcs.branch_head(&branch)? != head {
                    return Err("git_approval_stale");
                }
                let pushed = vcs.remote_has(&branch)?;
                if vcs.branch_head(&branch)? != head {
                    return Err("git_approval_stale");
                }
                match action {
                    GitJobAction::Push => {
                        if !pushed {
                            vcs.push(&branch, false)?;
                        }
                    }
                    GitJobAction::PullRequest => {
                        if !pushed {
                            return Err("remote_failed");
                        }
                        if !vcs.pull_request_exists(&branch)? {
                            if vcs.branch_head(&branch)? != head {
                                return Err("git_approval_stale");
                            }
                            vcs.open_pull_request(&branch, &base, &title, &body)?;
                        }
                    }
                }
                Ok(())
            });
            let code = match action {
                GitJobAction::Push => "push_failed",
                GitJobAction::PullRequest => "pr_failed",
            };
            let result = std::panic::catch_unwind(work).unwrap_or(Err(code));
            let _ = tx.send(Msg::GitFinished { thread_id, result });
            result
        });
        self.git_jobs.insert(thread.id.clone(), (item.id, handle));
        Ok(())
    }

    pub(super) fn finish_git_job(
        &self,
        thread_id: &str,
        item_id: &str,
        result: std::result::Result<(), Failure>,
    ) {
        let saved = (|| {
            let mut item: ThreadItem = self.store.get(crate::store::THREAD_ITEM, item_id)?;
            if let ThreadItemKind::GitJob { status, detail, .. } = &mut item.kind {
                *status = match result {
                    Ok(()) => GitJobStatus::Done,
                    Err("git_approval_stale") => GitJobStatus::Withdrawn,
                    Err(_) => GitJobStatus::Failed,
                };
                *detail = result.err().map(str::to_owned);
            }
            self.store.save_thread_item(&item)
        })();
        match saved.and_then(|()| result.map_err(Error::Validation)) {
            Ok(()) => self.emit_changed(thread_id),
            Err(error) => {
                self.emit_changed(thread_id);
                self.emit_failed(Some(thread_id), error, None);
            }
        }
    }
}
