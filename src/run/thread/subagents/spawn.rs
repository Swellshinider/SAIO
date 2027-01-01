//! Subagent validation, target resolution, monotone permission narrowing,
//! and asynchronous session/worktree opening.

use super::*;
use crate::run::session::is_allowed_path;
use crate::subagents::{DEFAULT_WAIT_SECONDS, MAX_TASK_CHARS, MAX_TITLE_CHARS, MAX_WAIT_SECONDS};

pub(super) struct SpawnParams {
    pub task: String,
    pub title: Option<String>,
    pub profile: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: ReasoningEffort,
    pub access: SubagentAccess,
    pub workspace: SubagentWorkspace,
    pub background: bool,
    pub timeout_seconds: Option<u64>,
}

fn is_unrestricted_paths(paths: &[String]) -> bool {
    paths.iter().any(|p| matches!(p.trim(), "**" | "**/*"))
}

/// Fail-closed monotone intersection of two `allowed_paths` allowlists.
/// Empty allowlists mean "no path allowed" (matching `is_allowed_path`).
fn intersect_allowed_paths(parent: &[String], target: &[String]) -> Vec<String> {
    if parent.is_empty() || target.is_empty() {
        return Vec::new();
    }
    if is_unrestricted_paths(parent) {
        return target.to_vec();
    }
    if is_unrestricted_paths(target) {
        return parent.to_vec();
    }
    let mut out = Vec::new();
    for p in parent {
        let probe = p.trim().trim_end_matches("/**").trim_end_matches("/*");
        if !probe.is_empty() && is_allowed_path(probe, target) && !out.contains(p) {
            out.push(p.clone());
        }
    }
    for t in target {
        let probe = t.trim().trim_end_matches("/**").trim_end_matches("/*");
        if !probe.is_empty() && is_allowed_path(probe, parent) && !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}

/// Monotone permission intersection: a subagent can never exceed its parent's effective
/// permissions, the target profile's permissions, or the requested `access` level.
pub(super) fn narrow_permissions(
    parent_perms: &AgentPermissions,
    parent_mode: PermissionMode,
    target_perms: &AgentPermissions,
    access: SubagentAccess,
) -> std::result::Result<AgentPermissions, &'static str> {
    let parent_can_write = !parent_mode.is_read_only() && parent_perms.can_write();
    if access == SubagentAccess::ReadWrite && !parent_can_write {
        return Err("subagent_write_denied");
    }
    let allowed_paths = intersect_allowed_paths(
        &parent_perms.filesystem.allowed_paths,
        &target_perms.filesystem.allowed_paths,
    );
    if access == SubagentAccess::ReadOnly {
        let mut ro = AgentPermissions::read_only();
        ro.filesystem.read = parent_perms.filesystem.read && target_perms.filesystem.read;
        ro.git.read = parent_perms.git.read && target_perms.git.read;
        ro.filesystem.allowed_paths = allowed_paths;
        return Ok(ro);
    }

    let out = AgentPermissions {
        filesystem: FilesystemPermissions {
            read: parent_perms.filesystem.read && target_perms.filesystem.read,
            write: parent_perms.filesystem.write && target_perms.filesystem.write,
            delete: parent_perms.filesystem.delete && target_perms.filesystem.delete,
            allowed_paths,
        },
        shell_execute: parent_perms.shell_execute && target_perms.shell_execute,
        git: GitPermissions {
            read: parent_perms.git.read && target_perms.git.read,
            commit: parent_perms.git.commit && target_perms.git.commit,
            push: parent_perms.git.push && target_perms.git.push,
            pull_request: parent_perms.git.pull_request && target_perms.git.pull_request,
        },
        network: match (parent_perms.network, target_perms.network) {
            (NetworkMode::Unrestricted, NetworkMode::Unrestricted) => NetworkMode::Unrestricted,
            _ => NetworkMode::Disabled,
        },
        secrets: SecretsMode::None,
        tools: parent_perms
            .tools
            .iter()
            .filter(|t| target_perms.tools.contains(t))
            .cloned()
            .collect(),
        can_ask: false,
        guarded_shell: parent_perms.guarded_shell || target_perms.guarded_shell,
        load_user_config: parent_perms.load_user_config && target_perms.load_user_config,
        writable_roots: Vec::new(),
    };
    if !out.can_write() {
        return Err("subagent_write_denied");
    }
    Ok(out)
}

pub(super) fn narrow_mode(
    parent_mode: PermissionMode,
    access: SubagentAccess,
    effective_perms: &AgentPermissions,
    provider_id: &str,
) -> PermissionMode {
    if access == SubagentAccess::ReadOnly
        || parent_mode.is_read_only()
        || !effective_perms.can_write()
    {
        return PermissionMode::ReadOnly;
    }
    // Never escalate from Ask to Auto.
    let provider_default = PermissionMode::default_for_provider(provider_id);
    if parent_mode == PermissionMode::Ask || provider_default == PermissionMode::Ask {
        PermissionMode::Ask
    } else {
        PermissionMode::Auto
    }
}

fn derive_subagent_title(title: Option<&str>, task: &str, redactor: &Redactor) -> String {
    if let Some(raw) = title {
        let clean = sanitize_line(redactor, raw.trim(), MAX_TITLE_CHARS);
        if !clean.is_empty() {
            return clean;
        }
    }
    let clean = sanitize_line(redactor, task.trim(), 48);
    if clean.is_empty() {
        "Subagent".into()
    } else {
        clean
    }
}

pub(super) fn build_subagent_preamble(
    sub: &SubagentRun,
    profile: &AgentProfile,
    policy: &ToolPolicy,
    resolved_skills: &crate::skills::ResolvedSkills,
    resolved_instructions: &crate::skills::ResolvedSkills,
    memory: bool,
    redactor: &Redactor,
) -> String {
    let base = build_session_preamble_with_guidance(
        profile,
        policy,
        sub.permission_mode,
        resolved_skills,
        resolved_instructions,
        memory,
        None,
        redactor,
    );
    let scope_note = match sub.workspace {
        SubagentWorkspace::Inherit => {
            "You are running as a delegated subagent sharing the parent conversation's workspace."
        }
        SubagentWorkspace::Worktree => {
            "You are running as a delegated subagent in your own isolated Git worktree."
        }
    };
    format!(
        "{base}\n\n# Subagent instructions\n\
         {scope_note} Focus strictly on the delegated task and return a clear, concise, \
         self-contained final summary with concrete file paths, line numbers, findings, or \
         changes made so the parent agent can act without re-reading everything you inspected."
    )
}

impl Worker {
    pub(super) fn handle_subagent_spawn(
        &mut self,
        parent_thread_id: &str,
        ipc_dir: &Path,
        request_id: String,
        params: SpawnParams,
    ) {
        if !self.limits().subagents_enabled {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "subagent_disabled",
                    "Subagents are disabled in App Settings -> Conversations.",
                ),
            );
            return;
        }

        let max_concurrent = self.limits().max_concurrent_subagents;
        let current_active = self
            .subagents
            .values()
            .filter(|s| s.parent_thread_id == parent_thread_id && s.is_active())
            .count();
        if current_active >= max_concurrent {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "subagent_limit_reached",
                    format!(
                        "At most {max_concurrent} concurrent subagents may run per conversation; \
                         wait for or stop an active subagent first."
                    ),
                ),
            );
            return;
        }

        let Some(parent_live) = self.sessions.get(parent_thread_id) else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "session_closed", "Parent session is not open."),
            );
            return;
        };
        let parent_workdir = parent_live.workdir.clone();
        let parent_profile = parent_live.profile.clone();
        let parent_policy = parent_live.policy.clone();
        let parent_mode = parent_live.permission_mode;
        let parent_turn = parent_live.active_turn.unwrap_or(1);
        let parent_memory = parent_live.memory;
        let parent_effort = parent_live.effort;

        // Check concurrent write access on shared inherited workspace.
        if params.access == SubagentAccess::ReadWrite
            && params.workspace == SubagentWorkspace::Inherit
        {
            let shared_writer_active = self.subagents.values().any(|s| {
                s.parent_thread_id == parent_thread_id
                    && s.is_active()
                    && s.access == SubagentAccess::ReadWrite
                    && s.workspace == SubagentWorkspace::Inherit
            });
            if shared_writer_active {
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(
                        request_id,
                        "subagent_workspace_busy",
                        "Another write subagent is already running on the shared workspace. \
                         Wait for it to finish or pass workspace: \"worktree\" for parallel writes.",
                    ),
                );
                return;
            }
        }

        let resolved = match self.resolve_subagent_target(
            &parent_profile,
            &parent_policy,
            parent_mode,
            parent_effort,
            &params,
        ) {
            Ok(resolved) => resolved,
            Err((code, msg)) => {
                write_response_or_err(ipc_dir, &IpcResponse::err(request_id, code, msg));
                return;
            }
        };

        let cleaned_task = sanitize_multiline(&self.redactor, params.task.trim(), MAX_TASK_CHARS);
        if cleaned_task.trim().is_empty() {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "empty_message", "Task prompt is empty."),
            );
            return;
        }
        let title = derive_subagent_title(params.title.as_deref(), &cleaned_task, &self.redactor);

        let Ok(subagent_id) = self.store.new_id("sa") else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "storage", "Failed to allocate subagent id."),
            );
            return;
        };
        let Ok(now) = self.store.now() else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "storage", "Failed to read timestamp."),
            );
            return;
        };

        let sub_run = SubagentRun {
            id: subagent_id.clone(),
            parent_thread_id: parent_thread_id.to_owned(),
            parent_turn,
            title: title.clone(),
            profile_id: resolved.profile.id.clone(),
            profile_name: resolved.profile.name.clone(),
            provider_id: resolved.profile.model_policy.provider.clone(),
            model: resolved.effective_model.clone(),
            effort: resolved.effort,
            access: params.access,
            workspace: params.workspace,
            background: params.background,
            permission_mode: resolved.permission_mode,
            status: SubagentStatus::Opening,
            active_turn: 1,
            task: cleaned_task.clone(),
            result_summary: None,
            error_code: None,
            error_detail: None,
            usage: ThreadUsage {
                turns: 1,
                ..ThreadUsage::default()
            },
            tool_calls_count: 0,
            worktree_branch: None,
            base_commit: None,
            worktree_checkpoint: None,
            changed_files: Vec::new(),
            notified_parent: !params.background,
            created_at: now.clone(),
            updated_at: now.clone(),
            finished_at: None,
        };

        // Persist SubagentRun, initial task message in SUBAGENT_ITEM, and SubagentCard in parent.
        let save_res = self.store.atomic(|store| {
            store.save_subagent(&sub_run)?;
            store.save_subagent_item(&ThreadItem {
                id: store.new_id("si")?,
                thread_id: subagent_id.clone(),
                turn: 1,
                seq: 1,
                created_at: now.clone(),
                kind: ThreadItemKind::OperatorMessage {
                    text: cleaned_task.clone(),
                    attachments: Vec::new(),
                },
            })?;
            let seq = store.next_thread_seq(parent_thread_id)?;
            store.save_thread_item(&ThreadItem {
                id: store.new_id("ti")?,
                thread_id: parent_thread_id.to_owned(),
                turn: parent_turn,
                seq,
                created_at: now.clone(),
                kind: ThreadItemKind::SubagentCard {
                    subagent_id: subagent_id.clone(),
                },
            })?;
            Ok(())
        });
        if let Err(err) = save_res {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, err.code(), "Failed to persist subagent."),
            );
            return;
        }

        let (resolved_skills, resolved_instructions) = if resolved.profile.id.is_empty() {
            (
                crate::skills::ResolvedSkills::default(),
                crate::skills::ResolvedSkills::default(),
            )
        } else {
            (
                self.resolve_thread_skills(&resolved.profile, &ThreadSkillOverrides::default()),
                self.resolve_thread_instructions(
                    &resolved.profile,
                    &ThreadSkillOverrides::default(),
                ),
            )
        };
        let preamble = build_subagent_preamble(
            &sub_run,
            &resolved.profile,
            &parent_policy,
            &resolved_skills,
            &resolved_instructions,
            parent_memory,
            &self.redactor,
        );
        let first_turn_text = format!("{preamble}\n\nDelegated task:\n{cleaned_task}");

        let epoch = self.next_epoch;
        self.next_epoch += 1;
        let live = LiveSubagent {
            id: subagent_id.clone(),
            parent_thread_id: parent_thread_id.to_owned(),
            epoch,
            session: None,
            opening: true,
            workdir: parent_workdir.clone(),
            profile: resolved.profile.clone(),
            policy: parent_policy.clone(),
            permission_mode: resolved.permission_mode,
            session_effort: resolved.session_effort,
            access: params.access,
            workspace: params.workspace,
            background: params.background,
            active_turn: Some(1),
            active_segment_started: Some(Instant::now()),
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
            pending_first_turn: Some(first_turn_text),
            cancel_requested: false,
        };
        self.subagents.insert(subagent_id.clone(), live);
        self.emit_changed(parent_thread_id);

        if params.background {
            let payload = self.subagent_summary_json(&sub_run, false);
            write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, payload));
        } else {
            let secs = params
                .timeout_seconds
                .unwrap_or(DEFAULT_WAIT_SECONDS)
                .clamp(1, MAX_WAIT_SECONDS);
            self.pending_waits.insert(
                request_id.clone(),
                PendingWait {
                    request_id,
                    parent_thread_id: parent_thread_id.to_owned(),
                    ipc_dir: ipc_dir.to_path_buf(),
                    subagent_ids: vec![subagent_id.clone()],
                    wait_all: true,
                    deadline: Instant::now() + Duration::from_secs(secs),
                    single_target: true,
                },
            );
        }

        // Open the client session (and optional Git worktree) on a worker thread so parallel
        // subagents start concurrently without stalling the supervisor event loop.
        let parent_branch = self
            .store
            .thread(parent_thread_id)
            .ok()
            .and_then(|t| t.worktree_branch);
        let endpoint = self.local_endpoint(&resolved.profile);
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let open_sub_id = subagent_id.clone();
        let open_parent_id = parent_thread_id.to_owned();
        let open_workspace = params.workspace;
        let open_policy = parent_policy;
        let open_profile = resolved.profile;
        let open_model_override = resolved.session_model_override;
        let open_effort = resolved.session_effort;
        let open_mode = resolved.permission_mode;

        std::thread::spawn(move || {
            let outcome = (|| -> std::result::Result<SubagentOpenOutcome, Failure> {
                let (workdir, worktree_branch, base_commit, worktree_checkpoint) =
                    if open_workspace == SubagentWorkspace::Worktree {
                        let vcs = backend.vcs_with_policy(&open_policy);
                        let base = match parent_branch
                            .as_deref()
                            .and_then(|b| vcs.branch_head(b).ok())
                        {
                            Some(head) => head,
                            None => vcs.inspect()?.head,
                        };
                        let spec = TreeSpec {
                            run_id: open_sub_id.clone(),
                            name: open_sub_id.clone(),
                            branch: Some(format!("saio/{open_parent_id}/{open_sub_id}")),
                            start: parent_branch,
                            base: base.clone(),
                            merge: Vec::new(),
                        };
                        let dir = vcs.worktree(&spec)?;
                        let checkpoint = match vcs.checkpoint_worktree(&dir) {
                            Ok(cp) => cp,
                            Err(code) => {
                                let _ = vcs.remove_worktrees(&open_sub_id, &|| true);
                                if let Some(b) = &spec.branch {
                                    let _ = vcs.delete_branch(b, true);
                                }
                                return Err(code);
                            }
                        };
                        (dir, spec.branch, Some(base), Some(checkpoint))
                    } else {
                        (parent_workdir, None, None, None)
                    };

                let (ev_tx, ev_rx) = mpsc::channel();
                let session = match backend.open_session(
                    SessionOpen {
                        thread_id: open_sub_id.clone(),
                        profile: open_profile,
                        model_override: open_model_override,
                        effort: open_effort,
                        policy: open_policy.clone(),
                        permission_mode: open_mode,
                        workdir: workdir.clone(),
                        memory: parent_memory,
                        config_mcp: None,
                        // Subagents never get `saio_subagents` (depth limit = 1).
                        subagents: None,
                        endpoint,
                    },
                    ev_tx,
                ) {
                    Ok(session) => session,
                    Err(code) => {
                        if open_workspace == SubagentWorkspace::Worktree {
                            let vcs = backend.vcs_with_policy(&open_policy);
                            let _ = vcs.remove_worktrees(&open_sub_id, &|| true);
                            if let Some(branch) = &worktree_branch {
                                let _ = vcs.delete_branch(branch, true);
                            }
                        }
                        return Err(code);
                    }
                };

                let bridge_tx = tx.clone();
                let bridge_sub = open_sub_id.clone();
                std::thread::spawn(move || {
                    for event in ev_rx {
                        if bridge_tx
                            .send(Msg::SubagentEvent {
                                subagent_id: bridge_sub.clone(),
                                epoch,
                                event,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                });

                Ok(SubagentOpenOutcome {
                    workdir,
                    worktree_branch,
                    base_commit,
                    worktree_checkpoint,
                    created_new_worktree: open_workspace == SubagentWorkspace::Worktree,
                    session,
                })
            })();

            let _ = tx.send(Msg::SubagentOpened {
                subagent_id: open_sub_id,
                epoch,
                result: outcome,
            });
        });
    }

    pub(in crate::run::thread) fn on_subagent_opened(
        &mut self,
        subagent_id: &str,
        epoch: u64,
        result: std::result::Result<SubagentOpenOutcome, Failure>,
    ) {
        let Some(live) = self.subagents.get_mut(subagent_id) else {
            if let Ok(outcome) = result {
                self.discard_open_outcome(subagent_id, outcome);
            }
            return;
        };
        if live.epoch != epoch {
            if let Ok(outcome) = result {
                self.discard_open_outcome(subagent_id, outcome);
            }
            return;
        }
        live.opening = false;
        if live.cancel_requested {
            let parent_id = live.parent_thread_id.clone();
            if let Ok(outcome) = result {
                self.discard_open_outcome(subagent_id, outcome);
            }
            let _ = self.stop_subagent(&parent_id, subagent_id);
            return;
        }

        let outcome = match result {
            Ok(outcome) => outcome,
            Err(code) => {
                self.fail_subagent_turn(subagent_id, code, None, None);
                return;
            }
        };

        let parent_id = live.parent_thread_id.clone();
        live.workdir = outcome.workdir;
        live.session = Some(outcome.session);
        let turn_num = live.active_turn.unwrap_or(1);
        let mode = live.permission_mode;
        let effort = live.session_effort;
        let text = live.pending_first_turn.take().unwrap_or_default();

        if let Ok(mut sub) = self.store.subagent(subagent_id) {
            sub.status = SubagentStatus::Running;
            if outcome.worktree_branch.is_some() {
                sub.worktree_branch = outcome.worktree_branch;
                sub.base_commit = outcome.base_commit;
            }
            if outcome.worktree_checkpoint.is_some() {
                sub.worktree_checkpoint = outcome.worktree_checkpoint;
            }
            if let Ok(now) = self.store.now() {
                sub.updated_at = now;
            }
            let _ = self.store.save_subagent(&sub);
        }

        let send_res = self
            .subagents
            .get_mut(subagent_id)
            .and_then(|live| live.session.as_mut())
            .ok_or("session_closed")
            .and_then(|session| {
                session.send_turn(SessionTurn {
                    turn: turn_num,
                    text,
                    permission_mode: mode,
                    effort,
                })
            });
        if let Err(code) = send_res {
            self.fail_subagent_turn(subagent_id, code, None, None);
            return;
        }
        self.emit_changed(&parent_id);
    }

    pub(super) fn resolve_model_and_effort(
        &self,
        provider_id: &str,
        raw_model: &str,
        effort: ReasoningEffort,
    ) -> (Option<String>, ReasoningEffort) {
        let providers_list = self
            .app_store
            .as_ref()
            .and_then(|s| s.providers().ok())
            .unwrap_or_default();
        let (resolved_model, effort_in_model) =
            providers::resolve_native_model(&providers_list, provider_id, raw_model, effort);
        if effort_in_model {
            (Some(resolved_model), ReasoningEffort::Default)
        } else if let Some(meta) = providers::find_model(&providers_list, provider_id, raw_model) {
            let clamped = if !meta.supports_effort() || effort == ReasoningEffort::Default {
                ReasoningEffort::Default
            } else {
                meta.effective_effort(Some(effort))
                    .unwrap_or(ReasoningEffort::Default)
            };
            (None, clamped)
        } else {
            (None, effort)
        }
    }

    fn resolve_subagent_target(
        &self,
        parent_profile: &AgentProfile,
        policy: &ToolPolicy,
        parent_mode: PermissionMode,
        parent_effort: ReasoningEffort,
        params: &SpawnParams,
    ) -> std::result::Result<ResolvedSubagentTarget, (&'static str, String)> {
        let app_store = self
            .app_store
            .as_ref()
            .ok_or(("app_db_unavailable", "App database unavailable.".to_owned()))?;
        let providers_list = app_store
            .providers()
            .map_err(|_| ("app_db_unavailable", "Failed to read providers.".to_owned()))?;

        let (mut profile, effective_model, requested_effort) = if let Some(profile_ref) =
            params.profile.as_deref()
        {
            let agents = app_store.agents().map_err(|_| {
                (
                    "app_db_unavailable",
                    "Failed to read agent profiles.".to_owned(),
                )
            })?;
            let found = agents
                .into_iter()
                .find(|a| a.id == profile_ref || a.name.eq_ignore_ascii_case(profile_ref))
                .ok_or((
                    "not_found",
                    format!("Unknown agent profile '{profile_ref}'. Call subagent_catalog to list profiles."),
                ))?;
            if !found.enabled {
                return Err((
                    "agent_disabled",
                    format!("Agent profile '{}' is disabled.", found.name),
                ));
            }
            let provider_id = found.model_policy.provider.clone();
            if let Some(code) = providers::not_ready(&providers_list, &provider_id) {
                return Err((code, format!("Provider '{provider_id}' is not ready.")));
            }
            let model = match params.model.as_deref() {
                Some(m) => {
                    if !agent::safe_model(m)
                        || !providers::is_known_model_in(&providers_list, &provider_id, m)
                    {
                        return Err((
                            "model_required",
                            format!("Unknown model '{m}' for provider '{provider_id}'."),
                        ));
                    }
                    m.to_owned()
                }
                None => found.model_policy.model.clone(),
            };
            let effort = if params.effort == ReasoningEffort::Default {
                found.model_policy.effort
            } else {
                params.effort
            };
            let mut p = found;
            p.model_policy.model = model.clone();
            (p, model, effort)
        } else {
            let (provider_id, model, effort) = match (
                params.provider.as_deref(),
                params.model.as_deref(),
            ) {
                (Some(prov), Some(m)) => {
                    if let Some(code) = providers::not_ready(&providers_list, prov) {
                        return Err((code, format!("Provider '{prov}' is not ready.")));
                    }
                    if !agent::safe_model(m)
                        || !providers::is_known_model_in(&providers_list, prov, m)
                    {
                        return Err((
                            "model_required",
                            format!("Unknown model '{m}' for provider '{prov}'."),
                        ));
                    }
                    (prov.to_owned(), m.to_owned(), params.effort)
                }
                (Some(prov), None) => {
                    if let Some(code) = providers::not_ready(&providers_list, prov) {
                        return Err((code, format!("Provider '{prov}' is not ready.")));
                    }
                    let first_model = providers::provider_models(&providers_list, prov)
                        .into_iter()
                        .next()
                        .map(|m| m.id)
                        .ok_or((
                            "model_required",
                            format!("No models discovered for provider '{prov}'."),
                        ))?;
                    (prov.to_owned(), first_model, params.effort)
                }
                (None, Some(m)) => {
                    if !agent::safe_model(m) {
                        return Err(("model_required", format!("Invalid model name '{m}'.")));
                    }
                    let parent_prov = &parent_profile.model_policy.provider;
                    if providers::not_ready(&providers_list, parent_prov).is_none()
                        && providers::is_known_model_in(&providers_list, parent_prov, m)
                    {
                        (parent_prov.clone(), m.to_owned(), params.effort)
                    } else {
                        let matches: Vec<String> = providers_list
                            .iter()
                            .filter(|p| {
                                providers::not_ready(&providers_list, &p.id).is_none()
                                    && providers::is_known_model_in(&providers_list, &p.id, m)
                            })
                            .map(|p| p.id.clone())
                            .collect();
                        match matches.as_slice() {
                            [only] => (only.clone(), m.to_owned(), params.effort),
                            [] => {
                                return Err((
                                    "model_required",
                                    format!(
                                        "Model '{m}' was not found on any enabled provider. Call subagent_catalog."
                                    ),
                                ));
                            }
                            _ => {
                                return Err((
                                    "model_required",
                                    format!(
                                        "Model '{m}' exists on multiple providers ({}); specify `provider`.",
                                        matches.join(", ")
                                    ),
                                ));
                            }
                        }
                    }
                }
                (None, None) => {
                    let parent_prov = parent_profile.model_policy.provider.clone();
                    if let Some(code) = providers::not_ready(&providers_list, &parent_prov) {
                        return Err((code, format!("Provider '{parent_prov}' is not ready.")));
                    }
                    let effort = if params.effort == ReasoningEffort::Default {
                        parent_effort
                    } else {
                        params.effort
                    };
                    (
                        parent_prov,
                        parent_profile.model_policy.model.clone(),
                        effort,
                    )
                }
            };
            let provider_name = providers::provider_name(&providers_list, &provider_id);
            let p = direct_chat_profile(&provider_id, &provider_name, &model, policy);
            (p, model, effort)
        };

        let narrowed = narrow_permissions(
            &parent_profile.permissions,
            parent_mode,
            &profile.permissions,
            params.access,
        )
        .map_err(|code| {
            (
                code,
                "Cannot spawn a read_write subagent from a read-only or Plan conversation."
                    .to_owned(),
            )
        })?;
        profile.permissions = narrowed;

        let permission_mode = narrow_mode(
            parent_mode,
            params.access,
            &profile.permissions,
            &profile.model_policy.provider,
        );
        let (session_model_override, session_effort) = self.resolve_model_and_effort(
            &profile.model_policy.provider,
            &effective_model,
            requested_effort,
        );

        Ok(ResolvedSubagentTarget {
            profile,
            effective_model,
            effort: requested_effort,
            permission_mode,
            session_model_override,
            session_effort,
        })
    }
}

struct ResolvedSubagentTarget {
    profile: AgentProfile,
    effective_model: String,
    effort: ReasoningEffort,
    permission_mode: PermissionMode,
    session_model_override: Option<String>,
    session_effort: ReasoningEffort,
}
