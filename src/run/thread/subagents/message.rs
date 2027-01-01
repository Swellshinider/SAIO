//! Follow-up message dispatch (`subagent_message`) with full monotone permission narrowing,
//! concurrency/budget/policy re-validation, and verified Git worktree resume.

use super::spawn::{build_subagent_preamble, narrow_mode, narrow_permissions};
use super::*;
use crate::subagents::ipc::write_response_or_err;
use crate::subagents::{DEFAULT_WAIT_SECONDS, MAX_TASK_CHARS, MAX_WAIT_SECONDS};

impl Worker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_subagent_message(
        &mut self,
        parent_thread_id: &str,
        ipc_dir: &Path,
        request_id: String,
        subagent_id: &str,
        raw_message: &str,
        background: bool,
        timeout_seconds: Option<u64>,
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
        let cleaned = sanitize_multiline(&self.redactor, raw_message.trim(), MAX_TASK_CHARS);
        if cleaned.trim().is_empty() {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "empty_message", "Message is empty."),
            );
            return;
        }
        let Ok(parent_thread) = self.store.thread(parent_thread_id) else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "not_found", "Parent thread not found."),
            );
            return;
        };
        if parent_thread.status == ThreadStatus::BudgetExceeded
            || parent_thread.budget.exhausted.is_some()
            || parent_thread
                .budget
                .hard_exceeded(&parent_thread.usage)
                .is_some()
        {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "thread_budget_exceeded",
                    "Parent conversation reached its budget limit.",
                ),
            );
            return;
        }
        let Ok(mut sub) = self.store.subagent(subagent_id) else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "subagent_not_found",
                    format!("Unknown subagent {subagent_id}"),
                ),
            );
            return;
        };
        if sub.parent_thread_id != parent_thread_id {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "subagent_not_found",
                    format!("Unknown subagent {subagent_id}"),
                ),
            );
            return;
        }
        if sub.status.is_active()
            || self
                .subagents
                .get(subagent_id)
                .is_some_and(LiveSubagent::is_active)
        {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "thread_active",
                    "Subagent is still running; wait for it or stop it first.",
                ),
            );
            return;
        }

        // Enforce single-writer exclusivity on shared inherited workspaces.
        if sub.access == SubagentAccess::ReadWrite && sub.workspace == SubagentWorkspace::Inherit {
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
                        "Another write subagent is already running on the shared workspace.",
                    ),
                );
                return;
            }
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
        let parent_memory = parent_live.memory;

        // Re-validate provider readiness, profile availability, and monotone permission narrowing
        // against the parent conversation's CURRENT permissions and mode (fail-closed).
        let Some(app_store) = self.app_store.as_ref() else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    "app_db_unavailable",
                    "App database unavailable.",
                ),
            );
            return;
        };
        let providers_list = match app_store.providers() {
            Ok(list) => list,
            Err(_) => {
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(
                        request_id,
                        "app_db_unavailable",
                        "Failed to read providers.",
                    ),
                );
                return;
            }
        };
        if let Some(code) = providers::not_ready(&providers_list, &sub.provider_id) {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    code,
                    format!("Provider '{}' is not ready.", sub.provider_id),
                ),
            );
            return;
        }

        let mut profile = if !sub.profile_id.is_empty() {
            let Ok(found) = app_store.agent(&sub.profile_id) else {
                // Fail closed if the backing profile was deleted.
                if let Some(mut stale) = self.subagents.remove(subagent_id) {
                    stale.deny_pending_and_shutdown("not_found");
                }
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(
                        request_id,
                        "not_found",
                        "Subagent's backing agent profile no longer exists.",
                    ),
                );
                return;
            };
            if !found.enabled {
                if let Some(mut stale) = self.subagents.remove(subagent_id) {
                    stale.deny_pending_and_shutdown("agent_disabled");
                }
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(
                        request_id,
                        "agent_disabled",
                        format!("Agent profile '{}' is disabled.", found.name),
                    ),
                );
                return;
            }
            let mut p = found;
            p.model_policy.model = sub.model.clone();
            p
        } else {
            direct_chat_profile(
                &sub.provider_id,
                &sub.profile_name,
                &sub.model,
                &parent_policy,
            )
        };

        let narrowed = match narrow_permissions(
            &parent_profile.permissions,
            parent_mode,
            &profile.permissions,
            sub.access,
        ) {
            Ok(perms) => perms,
            Err(code) => {
                // Parent narrowed to Plan/ReadOnly or profile narrowed: close stale live session.
                if let Some(mut stale) = self.subagents.remove(subagent_id) {
                    stale.deny_pending_and_shutdown(code);
                }
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(
                        request_id,
                        code,
                        "Cannot continue a write subagent from a read-only or Plan conversation.",
                    ),
                );
                return;
            }
        };
        profile.permissions = narrowed;
        let effective_mode = narrow_mode(
            parent_mode,
            sub.access,
            &profile.permissions,
            &profile.model_policy.provider,
        );

        let next_turn = sub.active_turn.saturating_add(1);
        let Ok(now) = self.store.now() else {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(request_id, "storage", "Failed to read timestamp."),
            );
            return;
        };

        // Reuse an already-open idle session ONLY if permissions, mode, and policy still match.
        let can_reuse_live = self.subagents.get(subagent_id).is_some_and(|live| {
            live.session.is_some()
                && live.permission_mode == effective_mode
                && live.profile.permissions == profile.permissions
                && live.policy == parent_policy
                && (sub.workspace != SubagentWorkspace::Worktree
                    || live.workdir.join(".git").exists())
        });
        if !can_reuse_live && let Some(mut stale) = self.subagents.remove(subagent_id) {
            stale.deny_pending_and_shutdown("session_replaced");
        }

        sub.active_turn = next_turn;
        sub.permission_mode = effective_mode;
        sub.background = background;
        sub.notified_parent = !background;
        sub.usage.turns = sub.usage.turns.saturating_add(1);
        sub.error_code = None;
        sub.error_detail = None;
        sub.finished_at = None;
        sub.updated_at = now.clone();
        sub.status = if can_reuse_live {
            SubagentStatus::Running
        } else {
            SubagentStatus::Opening
        };

        if let Err(err) = self.store.atomic(|store| {
            store.save_subagent(&sub)?;
            let seq = store.next_subagent_seq(subagent_id)?;
            store.save_subagent_item(&ThreadItem {
                id: store.new_id("si")?,
                thread_id: subagent_id.to_owned(),
                turn: next_turn,
                seq,
                created_at: now.clone(),
                kind: ThreadItemKind::OperatorMessage {
                    text: cleaned.clone(),
                    attachments: Vec::new(),
                },
            })
        }) {
            write_response_or_err(
                ipc_dir,
                &IpcResponse::err(
                    request_id,
                    err.code(),
                    "Failed to persist follow-up message.",
                ),
            );
            return;
        }

        if can_reuse_live {
            let send_res = {
                let live = self.subagents.get_mut(subagent_id).unwrap();
                live.background = background;
                live.start_turn_state(next_turn);
                let mode = live.permission_mode;
                let effort = live.session_effort;
                live.session.as_mut().ok_or("session_closed").and_then(|s| {
                    s.send_turn(SessionTurn {
                        turn: next_turn,
                        text: cleaned.clone(),
                        permission_mode: mode,
                        effort,
                    })
                })
            };
            if let Err(code) = send_res {
                self.fail_subagent_turn(subagent_id, code, None, None);
                write_response_or_err(
                    ipc_dir,
                    &IpcResponse::err(request_id, code, "Failed to send message to subagent."),
                );
                return;
            }
            self.emit_changed(parent_thread_id);
        } else {
            let (prior_items, _) = self
                .store
                .subagent_items_lenient(subagent_id)
                .unwrap_or_default();
            let (skills, instructions) = if profile.id.is_empty() {
                (
                    crate::skills::ResolvedSkills::default(),
                    crate::skills::ResolvedSkills::default(),
                )
            } else {
                (
                    self.resolve_thread_skills(&profile, &ThreadSkillOverrides::default()),
                    self.resolve_thread_instructions(&profile, &ThreadSkillOverrides::default()),
                )
            };
            let preamble = build_subagent_preamble(
                &sub,
                &profile,
                &parent_policy,
                &skills,
                &instructions,
                parent_memory,
                &self.redactor,
            );
            let history_msg = build_history_prompt(&self.redactor, &prior_items, None, &cleaned)
                .unwrap_or_else(|| format!("Follow-up message:\n{cleaned}"));
            let full_prompt = format!("{preamble}\n\n{history_msg}");

            let (session_model_override, session_effort) = self.resolve_model_and_effort(
                &profile.model_policy.provider,
                &sub.model,
                sub.effort,
            );
            let epoch = self.next_epoch;
            self.next_epoch += 1;
            let live = LiveSubagent {
                id: subagent_id.to_owned(),
                parent_thread_id: parent_thread_id.to_owned(),
                epoch,
                session: None,
                opening: true,
                workdir: parent_workdir.clone(),
                profile: profile.clone(),
                policy: parent_policy.clone(),
                permission_mode: effective_mode,
                session_effort,
                access: sub.access,
                workspace: sub.workspace,
                background,
                active_turn: Some(next_turn),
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
                pending_first_turn: Some(full_prompt),
                cancel_requested: false,
            };
            self.subagents.insert(subagent_id.to_owned(), live);
            self.emit_changed(parent_thread_id);

            let endpoint = self.local_endpoint(&profile);
            let backend = self.backend.clone();
            let tx = self.tx.clone();
            let open_sub_id = subagent_id.to_owned();
            let open_parent_id = parent_thread_id.to_owned();
            let open_workspace = sub.workspace;
            let open_branch = sub.worktree_branch.clone();
            let open_base = sub.base_commit.clone();
            let open_checkpoint = sub.worktree_checkpoint.clone();

            std::thread::spawn(move || {
                let outcome = (|| -> std::result::Result<SubagentOpenOutcome, Failure> {
                    // Verify and resume existing worktree via Vcs instead of blindly trusting disk.
                    let (workdir, updated_checkpoint) =
                        if open_workspace == SubagentWorkspace::Worktree {
                            let expected_branch = format!("saio/{open_parent_id}/{open_sub_id}");
                            let (Some(base), Some(cp)) =
                                (open_base.as_deref(), open_checkpoint.as_deref())
                            else {
                                return Err("worktree_failed");
                            };
                            if open_branch.as_deref() != Some(expected_branch.as_str()) {
                                return Err("worktree_failed");
                            }
                            let vcs = backend.vcs_with_policy(&parent_policy);
                            let spec = TreeSpec {
                                run_id: open_sub_id.clone(),
                                name: open_sub_id.clone(),
                                branch: Some(expected_branch),
                                start: None,
                                base: base.to_owned(),
                                merge: Vec::new(),
                            };
                            let dir = vcs.resume_worktree(&spec, Some(cp))?;
                            let refreshed_cp = vcs.checkpoint_worktree(&dir).ok();
                            (dir, refreshed_cp)
                        } else {
                            (parent_workdir, None)
                        };

                    let (ev_tx, ev_rx) = mpsc::channel();
                    let session = backend.open_session(
                        SessionOpen {
                            thread_id: open_sub_id.clone(),
                            profile,
                            model_override: session_model_override,
                            effort: session_effort,
                            policy: parent_policy,
                            permission_mode: effective_mode,
                            workdir: workdir.clone(),
                            memory: parent_memory,
                            config_mcp: None,
                            subagents: None,
                            endpoint,
                        },
                        ev_tx,
                    )?;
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
                        worktree_branch: None,
                        base_commit: None,
                        worktree_checkpoint: updated_checkpoint,
                        created_new_worktree: false,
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

        if background {
            let payload = self.subagent_summary_json(&sub, false);
            write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, payload));
        } else {
            let secs = timeout_seconds
                .unwrap_or(DEFAULT_WAIT_SECONDS)
                .clamp(1, MAX_WAIT_SECONDS);
            self.pending_waits.insert(
                request_id.clone(),
                PendingWait {
                    request_id,
                    parent_thread_id: parent_thread_id.to_owned(),
                    ipc_dir: ipc_dir.to_path_buf(),
                    subagent_ids: vec![subagent_id.to_owned()],
                    wait_all: true,
                    deadline: Instant::now() + Duration::from_secs(secs),
                    single_target: true,
                },
            );
        }
    }
}
