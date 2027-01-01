//! Profiles, skills, live sessions, worktrees and the file list.

use super::*;

/// Synthesizes an internal writable `AgentProfile` for direct-chat conversations that run
/// against a provider and model without a configured agent profile.
pub(crate) fn direct_chat_profile(
    provider_id: &str,
    provider_name: &str,
    model: &str,
    policy: &ToolPolicy,
) -> AgentProfile {
    let network = if policy.network_mode == NetworkMode::Unrestricted {
        NetworkMode::Unrestricted
    } else {
        NetworkMode::Disabled
    };
    // Codex refuses a writable sandbox with network enabled unless `git.push` is permitted;
    // Codex interactive sessions still run in `Ask` mode, so every command asks the operator.
    let allow_push = provider_id == "codex" && network == NetworkMode::Unrestricted;
    AgentProfile {
        id: String::new(),
        name: provider_name.to_owned(),
        description: String::new(),
        role: "chat".into(),
        version: 1,
        enabled: true,
        model_policy: ModelPolicy {
            provider: provider_id.to_owned(),
            model: model.to_owned(),
            effort: ReasoningEffort::Default,
            fallbacks: Vec::new(),
        },
        instructions: Instructions {
            preset: String::new(),
            custom: None,
        },
        permissions: AgentPermissions {
            filesystem: FilesystemPermissions {
                read: true,
                write: true,
                delete: true,
                allowed_paths: vec!["**".into()],
            },
            shell_execute: true,
            git: GitPermissions {
                read: true,
                commit: true,
                push: allow_push,
                pull_request: false,
            },
            network,
            secrets: SecretsMode::None,
            tools: Vec::new(),
            can_ask: false,
            guarded_shell: true,
            load_user_config: false,
            writable_roots: Vec::new(),
        },
        limits: AgentLimits::default(),
        output_schema: String::new(),
        skill_ids: Vec::new(),
        excluded_skill_ids: Vec::new(),
        instruction_ids: Vec::new(),
        excluded_instruction_ids: Vec::new(),
        updated_at: String::new(),
        versions: Vec::new(),
    }
}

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

    /// Validates a direct-chat `(provider_id, model)` target against enabled/available providers
    /// and returns a synthesized `AgentProfile`, provider display name, and project `ToolPolicy`.
    pub(super) fn validate_direct_chat_target(
        &self,
        provider_id: &str,
        model: &str,
    ) -> Result<(AgentProfile, String, ToolPolicy)> {
        let app_store = self
            .app_store
            .as_ref()
            .ok_or(Error::Validation("provider_not_runnable"))?;
        let providers_list = app_store.providers()?;
        if let Some(code) = providers::not_ready(&providers_list, provider_id) {
            return Err(Error::Validation(code));
        }
        let model = model.trim();
        if !agent::safe_model(model)
            || !providers::is_known_model_in(&providers_list, provider_id, model)
        {
            return Err(Error::Validation("model_required"));
        }
        let provider_name = providers::provider_name(&providers_list, provider_id);
        let policy = self.store.tool_policy()?;
        let profile = direct_chat_profile(provider_id, &provider_name, model, &policy);
        Ok((profile, provider_name, policy))
    }

    /// Resolves the runtime `(AgentProfile, ToolPolicy)` for either a direct-chat thread
    /// (`profile_id.is_empty()`) or a legacy/workflow-hosted thread with a configured profile.
    pub(super) fn resolve_thread_runtime(
        &self,
        thread: &Thread,
    ) -> Result<(AgentProfile, ToolPolicy)> {
        if thread.is_direct_chat() {
            let (profile, _, policy) =
                self.validate_direct_chat_target(&thread.provider_id, thread.effective_model())?;
            Ok((profile, policy))
        } else {
            self.validate_runnable_profile(&thread.profile_id, thread.model_override.as_deref())
        }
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

    /// Builds the compact subagent delegation note injected into eligible parent preambles.
    pub(super) fn build_parent_subagents_note(&self, use_subagents: bool) -> Option<String> {
        if !use_subagents {
            return None;
        }
        let profiles = self
            .app_store
            .as_ref()
            .and_then(|s| s.agents().ok())
            .unwrap_or_default();
        let providers_list = self
            .app_store
            .as_ref()
            .and_then(|s| s.providers().ok())
            .unwrap_or_default();
        Some(crate::subagents::build_prompt_note(
            &profiles,
            &providers_list,
            self.limits().max_concurrent_subagents,
            &self.redactor,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_live_session(
        &mut self,
        thread_id: &str,
        profile: &AgentProfile,
        policy: &ToolPolicy,
        model_override: Option<String>,
        effort: ReasoningEffort,
        permission_mode: PermissionMode,
        chat_mode: ChatMode,
        workdir: PathBuf,
        skills_fingerprint: String,
        instructions_fingerprint: String,
        use_memory: bool,
        config_mcp: Option<PathBuf>,
        use_subagents: bool,
    ) -> Result<LiveSession> {
        let epoch = self.next_epoch;
        self.next_epoch += 1;
        let (ev_tx, ev_rx) = mpsc::channel();
        let config_endpoint = self.local_endpoint(profile);
        let providers_list = self
            .app_store
            .as_ref()
            .and_then(|s| s.providers().ok())
            .unwrap_or_default();
        let raw_model = model_override
            .as_deref()
            .unwrap_or(&profile.model_policy.model);
        let (resolved_model, effort_in_model) = providers::resolve_native_model(
            &providers_list,
            &profile.model_policy.provider,
            raw_model,
            effort,
        );
        let session_model_override = if effort_in_model {
            Some(resolved_model)
        } else {
            model_override.clone()
        };
        let session_effort = if effort_in_model {
            ReasoningEffort::Default
        } else if let Some(meta) =
            providers::find_model(&providers_list, &profile.model_policy.provider, raw_model)
        {
            if !meta.supports_effort() || effort == ReasoningEffort::Default {
                ReasoningEffort::Default
            } else {
                meta.effective_effort(Some(effort))
                    .unwrap_or(ReasoningEffort::Default)
            }
        } else {
            effort
        };
        let (subagent_token, subagent_ipc) = if use_subagents {
            match crate::subagents::ipc::reset_ipc_dir(&self.root, thread_id) {
                Ok(dir) => (Some(agent::nonce()), Some(dir)),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };
        let config = SessionOpen {
            thread_id: thread_id.to_owned(),
            profile: profile.clone(),
            model_override: session_model_override,
            effort: session_effort,
            policy: policy.clone(),
            permission_mode,
            workdir: workdir.clone(),
            memory: use_memory,
            config_mcp: config_mcp.clone(),
            subagents: subagent_token.clone(),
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
            chat_mode,
            model_override,
            effort,
            session_effort,
            skills_fingerprint,
            instructions_fingerprint,
            memory: use_memory,
            config_mcp,
            subagents_enabled: subagent_token.is_some(),
            subagent_token,
            subagent_ipc,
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
                .filter(|pid| !pid.is_empty())
                .and_then(|pid| app_store.agent(pid).ok())
                .or_else(|| {
                    thread_id
                        .and_then(|tid| self.store.thread(tid).ok())
                        .filter(|th| !th.is_direct_chat())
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
