//! Profiles, skills, live sessions, worktrees and the file list.

use super::*;

impl Worker {
    pub(super) fn validate_runnable_profile(
        &self,
        profile_id: &str,
        model_override: Option<&str>,
    ) -> Result<(AgentProfile, ToolPolicy)> {
        let app_store = self
            .app_store
            .as_ref()
            .ok_or(Error::Validation("provider_not_runnable"))?;
        let profile = app_store.agent(profile_id)?;
        if !profile.enabled {
            return Err(Error::Validation("agent_disabled"));
        }
        if let Some(code) =
            providers::not_ready(&app_store.providers()?, &profile.model_policy.provider)
        {
            return Err(Error::Validation(code));
        }
        if let Some(model) = model_override
            && !agent::safe_model(model)
        {
            return Err(Error::Validation("model_required"));
        }
        let policy = self.store.tool_policy()?;
        Ok((profile, policy))
    }

    /// The address of a local server provider's server, as the app database holds it now.
    pub(super) fn local_endpoint(&self, profile: &AgentProfile) -> Option<String> {
        let provider = &profile.model_policy.provider;
        self.app_store
            .as_ref()
            .filter(|_| providers::is_local(provider))
            .and_then(|store| store.provider(provider).ok())
            .and_then(|provider| provider.endpoint)
    }

    pub(super) fn resolve_thread_skills(
        &self,
        profile: &AgentProfile,
        overrides: &ThreadSkillOverrides,
    ) -> crate::skills::ResolvedSkills {
        let all = self
            .app_store
            .as_ref()
            .and_then(|s| s.skills_lenient().ok())
            .map(|(list, _)| list)
            .unwrap_or_default();
        crate::skills::resolve_skills(&all, profile, Some(overrides))
    }

    pub(super) fn resolve_thread_instructions(
        &self,
        profile: &AgentProfile,
        overrides: &ThreadSkillOverrides,
    ) -> crate::skills::ResolvedSkills {
        let all = self
            .app_store
            .as_ref()
            .and_then(|s| s.instructions_lenient().ok())
            .map(|(list, _)| list)
            .unwrap_or_default();
        crate::instructions::resolve_instructions(&all, profile, Some(overrides))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_live_session(
        &mut self,
        thread_id: &str,
        profile: &AgentProfile,
        policy: &ToolPolicy,
        model_override: Option<String>,
        permission_mode: PermissionMode,
        workdir: PathBuf,
        skills_fingerprint: String,
        instructions_fingerprint: String,
    ) -> Result<LiveSession> {
        let epoch = self.next_epoch;
        self.next_epoch += 1;
        let (ev_tx, ev_rx) = mpsc::channel();
        let limits = self.limits();
        let config_endpoint = self.local_endpoint(profile);
        let config = SessionOpen {
            thread_id: thread_id.to_owned(),
            profile: profile.clone(),
            model_override: model_override.clone(),
            policy: policy.clone(),
            permission_mode,
            workdir: workdir.clone(),
            memory: limits.project_memory,
            endpoint: config_endpoint.clone(),
        };
        let session = self
            .backend
            .open_session(config, ev_tx)
            .map_err(Error::Validation)?;
        let bridge_tx = self.tx.clone();
        let bridge_thread = thread_id.to_owned();
        std::thread::spawn(move || {
            for event in ev_rx {
                if bridge_tx
                    .send(Msg::Event {
                        thread_id: bridge_thread.clone(),
                        epoch,
                        event,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(LiveSession {
            epoch,
            session,
            workdir,
            profile: profile.clone(),
            policy: policy.clone(),
            permission_mode,
            model_override,
            skills_fingerprint,
            instructions_fingerprint,
            memory: limits.project_memory,
            endpoint: config_endpoint,
            active_turn: None,
            active_segment_started: None,
            turn_active_elapsed: Duration::ZERO,
            turn_charged_secs: 0,
            turn_usage_recorded: ThreadUsage::default(),
            idle_since: None,
            interrupt_requested: None,
            streaming_message_id: None,
            message_redactor: StreamRedactor::default(),
            streaming_reasoning_id: None,
            reasoning_redactor: StreamRedactor::default(),
            tool_items: HashMap::new(),
            pending_approvals: HashMap::new(),
            seen_request_ids: HashSet::new(),
        })
    }

    /// Makes the thread's worktree on first use, then verifies and reuses it. The branch, base
    /// and checkpoint are set on `thread` for the caller to save. A later turn never makes the
    /// tree again, and never resumes it without a checkpoint: both would replace a tree that
    /// holds the agent's work.
    ///
    /// ponytail: Git runs on the supervisor's thread, so a slow checkout delays every thread
    /// of the project. Move it to a worker if that is noticed.
    pub(super) fn ensure_worktree(&self, thread: &mut Thread) -> Result<PathBuf> {
        let vcs = self.backend.vcs_with_policy(&self.store.tool_policy()?);
        self.ensure_worktree_with_vcs(thread, &*vcs)
    }

    pub(super) fn ensure_worktree_with_vcs(
        &self,
        thread: &mut Thread,
        vcs: &dyn Vcs,
    ) -> Result<PathBuf> {
        if thread.worktree_branch.is_none() {
            let base = vcs.inspect().map_err(Error::Validation)?.head;
            let base_branch = vcs
                .current_branch()
                .map_err(Error::Validation)?
                .filter(|branch| crate::run::git::is_safe_branch(branch));
            let spec = tree_spec(&thread.id, &base);
            let made = vcs.worktree(&spec).and_then(|dir| {
                vcs.checkpoint_worktree(&dir)
                    .map(|checkpoint| (dir, checkpoint))
            });
            let (dir, checkpoint) = match made {
                Ok(made) => made,
                Err(code) => {
                    self.discard_worktree(&thread.id);
                    return Err(Error::Validation(code));
                }
            };
            thread.worktree_branch = spec.branch;
            thread.base_commit = Some(base);
            thread.base_branch = base_branch;
            thread.worktree_checkpoint = Some(checkpoint);
            return Ok(dir);
        }
        let (Some(base), Some(checkpoint)) = (&thread.base_commit, &thread.worktree_checkpoint)
        else {
            return Err(Error::Validation("worktree_failed"));
        };
        let spec = tree_spec(&thread.id, base);
        if thread.worktree_branch != spec.branch {
            return Err(Error::Validation("worktree_failed"));
        }
        let dir = vcs
            .resume_worktree(&spec, Some(checkpoint))
            .map_err(Error::Validation)?;
        // The folder may have been rebuilt from the branch, so the registration is noted again.
        thread.worktree_checkpoint =
            Some(vcs.checkpoint_worktree(&dir).map_err(Error::Validation)?);
        Ok(dir)
    }

    /// Undoes a worktree that was made and never saved: the folder, then its branch.
    ///
    /// ponytail: a crash between making the tree and saving the thread leaves them behind;
    /// nothing sweeps those. Add a sweep of `th-*` folders without a thread if it matters.
    pub(super) fn discard_worktree(&self, thread_id: &str) {
        let vcs = self.backend.vcs();
        vcs.remove_worktrees(thread_id, &|| true);
        if let Some(branch) = tree_spec(thread_id, "").branch {
            let _ = vcs.delete_branch(&branch, false);
        }
    }

    /// Saves what the agent left in the worktree on the thread's branch, then removes the
    /// folder. The branch stays. A worktree that is already gone needs nothing. One that cannot
    /// be verified, committed or removed is kept and the thread is not archived; the operator
    /// saves what they need from the folder and deletes it by hand (see `error.worktree_failed`).
    pub(super) fn retire_worktree(&self, thread: &Thread) -> Result<()> {
        if thread.worktree_branch.is_none()
            || std::fs::symlink_metadata(tree_dir(&self.root, &thread.id)).is_err()
        {
            return Ok(());
        }
        let (Some(base), Some(checkpoint)) = (&thread.base_commit, &thread.worktree_checkpoint)
        else {
            return Err(Error::Validation("worktree_failed"));
        };
        let vcs = self.backend.vcs_with_policy(&self.store.tool_policy()?);
        let dir = vcs
            .resume_worktree(&tree_spec(&thread.id, base), Some(checkpoint))
            .map_err(Error::Validation)?;
        let author = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        vcs.commit(&dir, &author, "saio: save thread changes")
            .map_err(Error::Validation)?;
        self.remove_tree_folder(&*vcs, &thread.id)
    }

    /// Removes the thread's worktree folder, keeping the branch. A client that has just stopped
    /// can still hold its folder for a moment. If it does not let go, the caller keeps the thread
    /// (the work is already on the branch, and a second try commits nothing new) rather than
    /// reporting a folder removed that is not.
    pub(super) fn remove_tree_folder(&self, vcs: &dyn Vcs, thread_id: &str) -> Result<()> {
        for attempt in 0..TREE_REMOVE_TRIES {
            if attempt > 0 {
                std::thread::sleep(TREE_REMOVE_PAUSE);
            }
            if vcs.remove_worktrees(thread_id, &|| true) {
                return Ok(());
            }
        }
        Err(Error::Validation("worktree_busy"))
    }

    pub(super) fn list_files(&self, thread_id: Option<&str>, profile_id: Option<&str>) {
        // Fail closed when tool policy cannot be read or the profile lacks read permission.
        let Ok(policy) = self.store.tool_policy() else {
            let _ = self.notices.send(ThreadNotice::Files {
                thread_id: thread_id.map(str::to_owned),
                files: Vec::new(),
                truncated: false,
            });
            return;
        };
        let profile = self.app_store.as_ref().and_then(|app_store| {
            profile_id
                .and_then(|pid| app_store.agent(pid).ok())
                .or_else(|| {
                    thread_id
                        .and_then(|tid| self.store.thread(tid).ok())
                        .and_then(|th| app_store.agent(&th.profile_id).ok())
                })
        });
        if profile
            .as_ref()
            .is_some_and(|p| !p.permissions.filesystem.read)
        {
            let _ = self.notices.send(ThreadNotice::Files {
                thread_id: thread_id.map(str::to_owned),
                files: Vec::new(),
                truncated: false,
            });
            return;
        }
        let allowed_paths = profile.map(|p| p.permissions.filesystem.allowed_paths);
        let workdir = thread_id
            .and_then(|tid| self.store.thread(tid).ok())
            .and_then(|th| {
                if th.location == ExecutionLocation::Worktree && !th.archived {
                    let wt_root = self.root.join(crate::project::DIR).join("worktrees");
                    let tid_dir = wt_root.join(&th.id);
                    let dir = tid_dir.join(&th.id);
                    let safe_dir = [
                        self.root.join(crate::project::DIR),
                        wt_root,
                        tid_dir,
                        dir.clone(),
                    ]
                    .iter()
                    .all(|p| {
                        std::fs::symlink_metadata(p)
                            .is_ok_and(|m| m.is_dir() && !crate::run::session::is_link_meta(&m))
                    });
                    if safe_dir && dir.join(".git").exists() {
                        Some(dir)
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .unwrap_or_else(|| self.root.clone());
        let listed =
            file_context::list_workspace_files(&workdir, &policy, allowed_paths.as_deref());
        let _ = self.notices.send(ThreadNotice::Files {
            thread_id: thread_id.map(str::to_owned),
            files: listed.files,
            truncated: listed.truncated,
        });
    }
}
