//! Git actions on a thread's worktree: changes, diffs and approved jobs.

use super::*;

impl Worker {
    pub(super) fn git_action(&mut self, command: ThreadCommand, thread_id: &str) -> Result<()> {
        let mut thread = self.store.thread(thread_id)?;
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
            if thread.location == ExecutionLocation::Local {
                return Err(Error::Validation("git_action_local_unsupported"));
            }
        }
        match command {
            ThreadCommand::RefreshChanges { .. } => self.refresh_changes(&mut thread),
            ThreadCommand::LoadDiff { path, .. } => {
                let (dir, base) = self.changes_target(&mut thread)?;
                let diff = self
                    .backend
                    .vcs()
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
                let (dir, _) = self.changes_target(&mut thread)?;
                self.backend
                    .vcs()
                    .commit_message(
                        &dir,
                        &Author {
                            name: "SAIO".into(),
                            email: "saio@saio.invalid".into(),
                        },
                        &message,
                    )
                    .map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread)
            }
            ThreadCommand::Merge { .. } => {
                let base_branch = thread
                    .base_branch
                    .clone()
                    .filter(|b| crate::run::git::is_safe_branch(b))
                    .ok_or(Error::Validation("base_branch_unknown"))?;
                // A Local turn works in the very checkout the merge changes.
                if self.store.has_active_local_thread(None)? {
                    return Err(Error::Validation("local_turn_active"));
                }
                let (dir, _) = self.changes_target(&mut thread)?;
                let branch = thread
                    .worktree_branch
                    .as_deref()
                    .ok_or(Error::Validation("worktree_failed"))?;
                self.backend
                    .vcs()
                    .merge_into_base(&dir, branch, &base_branch)
                    .map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread)
            }
            ThreadCommand::Discard { .. } => {
                let (dir, _) = self.changes_target(&mut thread)?;
                self.backend
                    .vcs()
                    .discard(&dir)
                    .map_err(Error::Validation)?;
                self.emit_changed(thread_id);
                self.refresh_changes(&mut thread)
            }
            ThreadCommand::RequestGit { action, .. } => self.request_git(&mut thread, action),
            ThreadCommand::ApproveGit { request_id, .. } => {
                self.resolve_git(&thread, &request_id, true)
            }
            ThreadCommand::DenyGit { request_id, .. } => {
                self.resolve_git(&thread, &request_id, false)
            }
            _ => unreachable!(),
        }
    }

    fn changes_target(&self, thread: &mut Thread) -> Result<(PathBuf, String)> {
        if thread.location == ExecutionLocation::Local {
            return Ok((self.root.clone(), "HEAD".into()));
        }
        let dir = self.ensure_worktree(thread)?;
        self.store.save_thread(thread)?;
        let base = thread
            .base_commit
            .clone()
            .ok_or(Error::Validation("worktree_failed"))?;
        Ok((dir, base))
    }

    fn refresh_changes(&self, thread: &mut Thread) -> Result<()> {
        let (dir, base) = self.changes_target(thread)?;
        let changes = self
            .backend
            .vcs()
            .changes(&dir, &base)
            .map_err(Error::Validation)?;
        let _ = self.notices.send(ThreadNotice::Changes {
            thread_id: thread.id.clone(),
            changes,
        });
        Ok(())
    }

    fn request_git(&self, thread: &mut Thread, action: GitJobAction) -> Result<()> {
        let (items, _) = self.store.thread_items_lenient(&thread.id)?;
        if items.iter().any(|item| {
            matches!(
                item.kind,
                ThreadItemKind::GitJob {
                    status: GitJobStatus::Pending | GitJobStatus::Approved,
                    ..
                }
            )
        }) {
            return Err(Error::Validation("invalid_state"));
        }
        self.changes_target(thread)?;
        let branch = thread
            .worktree_branch
            .clone()
            .ok_or(Error::Validation("worktree_failed"))?;
        let head = self
            .backend
            .vcs()
            .branch_head(&branch)
            .map_err(Error::Validation)?;
        let item = ThreadItem {
            id: self.store.new_id("ti")?,
            thread_id: thread.id.clone(),
            turn: thread.active_turn,
            seq: self.store.next_thread_seq(&thread.id)?,
            created_at: self.store.now()?,
            kind: ThreadItemKind::GitJob {
                request_id: self.store.new_id("git")?,
                action,
                branch,
                head,
                status: GitJobStatus::Pending,
                decided_at: None,
                detail: None,
            },
        };
        self.store.save_thread_item(&item)?;
        self.emit_changed(&thread.id);
        Ok(())
    }

    fn resolve_git(&mut self, thread: &Thread, request_id: &str, approved: bool) -> Result<()> {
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
            || self
                .backend
                .vcs()
                .branch_head(branch)
                .map_err(Error::Validation)?
                != *head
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
        let (backend, tx) = (self.backend.clone(), self.tx.clone());
        let thread_id = thread.id.clone();
        let title = sanitize_line(&self.redactor, &thread.title, thread.title.chars().count());
        let body = format!("SAIO thread {} on branch {}.", thread.id, branch);
        let handle = std::thread::spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| {
                let vcs = backend.vcs();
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
                            vcs.push(&branch)?;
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
                            vcs.open_pull_request(&branch, &title, &body)?;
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
