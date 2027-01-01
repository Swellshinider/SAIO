//! Subagent orchestration inside `ThreadSupervisor`.
//!
//! Handles file-based IPC requests from `saio --subagent-mcp`, spawns child interactive
//! sessions off the supervisor thread, routes streaming events and inline approvals,
//! rolls usage into the parent thread's budget, and triggers reactive wakeups when
//! background subagents finish.

use super::*;
use crate::subagents::ipc::{IpcOp, IpcRequest, IpcResponse, take_requests, write_response_or_err};
use serde_json::{Value, json};

mod events;
mod message;
mod spawn;
mod wakeup;

/// Live runtime state for one subagent owned by a parent conversation.
pub(in crate::run::thread) struct LiveSubagent {
    pub id: String,
    pub parent_thread_id: String,
    pub epoch: u64,
    pub session: Option<Box<dyn InteractiveSession>>,
    /// True while the background thread is creating the worktree / opening the client session.
    pub opening: bool,
    pub workdir: PathBuf,
    pub profile: AgentProfile,
    pub policy: ToolPolicy,
    pub permission_mode: PermissionMode,
    pub session_effort: ReasoningEffort,
    pub access: SubagentAccess,
    pub workspace: SubagentWorkspace,
    pub background: bool,
    pub active_turn: Option<u32>,
    pub active_segment_started: Option<Instant>,
    pub turn_active_elapsed: Duration,
    pub turn_charged_secs: u64,
    pub turn_usage_recorded: ThreadUsage,
    pub idle_since: Option<Instant>,
    pub interrupt_requested: Option<Instant>,
    pub streaming_message_id: Option<String>,
    pub message_redactor: StreamRedactor,
    pub streaming_reasoning_id: Option<String>,
    pub reasoning_redactor: StreamRedactor,
    pub tool_items: HashMap<String, String>,
    pub pending_approvals: HashMap<String, PendingApproval>,
    pub seen_request_ids: HashSet<String>,
    /// Prompt to dispatch as soon as `Msg::SubagentOpened` arrives.
    pub pending_first_turn: Option<String>,
    /// True if Stop was requested while `opening` was still in progress.
    pub cancel_requested: bool,
}

impl LiveSubagent {
    pub(super) fn start_turn_state(&mut self, turn: u32) {
        self.active_turn = Some(turn);
        self.active_segment_started = Some(Instant::now());
        self.turn_active_elapsed = Duration::ZERO;
        self.turn_charged_secs = 0;
        self.turn_usage_recorded = ThreadUsage::default();
        self.idle_since = None;
        self.interrupt_requested = None;
        self.streaming_message_id = None;
        self.message_redactor = StreamRedactor::default();
        self.streaming_reasoning_id = None;
        self.reasoning_redactor = StreamRedactor::default();
        self.tool_items.clear();
        self.pending_approvals.clear();
        self.seen_request_ids.clear();
    }

    pub(super) fn pause_active_timer(&mut self) {
        if let Some(started) = self.active_segment_started.take() {
            self.turn_active_elapsed += started.elapsed();
        }
    }

    pub(super) fn resume_active_timer(&mut self) {
        if self.active_turn.is_some()
            && self.pending_approvals.is_empty()
            && self.active_segment_started.is_none()
        {
            self.active_segment_started = Some(Instant::now());
        }
    }

    pub(super) fn total_active_secs(&self) -> u64 {
        let extra = self
            .active_segment_started
            .map_or(Duration::ZERO, |s| s.elapsed());
        (self.turn_active_elapsed + extra).as_secs()
    }

    pub(super) fn take_uncharged_secs(&mut self) -> (u64, u64) {
        self.pause_active_timer();
        let total = self.turn_active_elapsed.as_secs();
        let remainder = total.saturating_sub(self.turn_charged_secs);
        self.turn_charged_secs = total;
        (total, remainder)
    }

    pub(super) fn is_active(&self) -> bool {
        !self.cancel_requested && (self.opening || self.active_turn.is_some())
    }

    pub(super) fn deny_pending_and_shutdown(&mut self, reason: &'static str) {
        if let Some(session) = self.session.as_mut() {
            for (request_id, pending) in &self.pending_approvals {
                let _ = session.respond_approval(ApprovalReply {
                    request_id: request_id.clone(),
                    turn: pending.turn,
                    approved: false,
                    reason: Some(reason),
                });
            }
            session.shutdown();
        }
        self.session = None;
    }
}

/// A blocking MCP call (`subagent_spawn(background=false)`, `subagent_message(background=false)`,
/// or `subagent_wait`) waiting for one or more subagents to finish.
pub(in crate::run::thread) struct PendingWait {
    pub request_id: String,
    pub parent_thread_id: String,
    pub ipc_dir: PathBuf,
    pub subagent_ids: Vec<String>,
    pub wait_all: bool,
    pub deadline: Instant,
    /// True when the wait originated from `subagent_spawn` or `subagent_message` (single-target
    /// response shape) instead of `subagent_wait` (multi-target array shape).
    pub single_target: bool,
}

/// Outcome returned from the background thread that opened a subagent session (and optional worktree).
pub(in crate::run::thread) struct SubagentOpenOutcome {
    pub workdir: PathBuf,
    pub worktree_branch: Option<String>,
    pub base_commit: Option<String>,
    pub worktree_checkpoint: Option<String>,
    /// True when this open attempt freshly created a Git worktree (so discarding it cleans up
    /// the worktree and branch instead of leaving orphans).
    pub created_new_worktree: bool,
    pub session: Box<dyn InteractiveSession>,
}

impl Worker {
    /// True if `thread_id` currently has any opening, running, or awaiting-approval subagent.
    pub(in crate::run::thread) fn has_active_subagents_for_thread(&self, thread_id: &str) -> bool {
        self.subagents
            .values()
            .any(|s| s.parent_thread_id == thread_id && s.is_active())
    }

    /// True if any Local conversation (other than `exclude_thread_id`) has an active turn OR
    /// an active `ReadWrite + Inherit` subagent mutating the project checkout.
    pub(in crate::run::thread) fn has_active_local_writer(
        &self,
        exclude_thread_id: Option<&str>,
    ) -> Result<bool> {
        if self.store.has_active_local_thread(exclude_thread_id)? {
            return Ok(true);
        }
        for sub in self.subagents.values() {
            if !sub.is_active()
                || sub.access != SubagentAccess::ReadWrite
                || sub.workspace != SubagentWorkspace::Inherit
            {
                continue;
            }
            if exclude_thread_id == Some(sub.parent_thread_id.as_str()) {
                continue;
            }
            if let Ok(parent) = self.store.thread(&sub.parent_thread_id)
                && parent.location == ExecutionLocation::Local
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Cancels and replies to every blocking `PendingWait` owned by `parent_thread_id`.
    pub(in crate::run::thread) fn cancel_pending_waits_for_thread(
        &mut self,
        parent_thread_id: &str,
        code: &'static str,
        message: &str,
    ) {
        let wait_keys: Vec<String> = self
            .pending_waits
            .iter()
            .filter(|(_, w)| w.parent_thread_id == parent_thread_id)
            .map(|(k, _)| k.clone())
            .collect();
        for key in wait_keys {
            if let Some(wait) = self.pending_waits.remove(&key) {
                write_response_or_err(
                    &wait.ipc_dir,
                    &IpcResponse::err(wait.request_id, code, message),
                );
            }
        }
    }

    /// Shuts down an unused `SubagentOpenOutcome` and removes any freshly created worktree/branch.
    pub(in crate::run::thread) fn discard_open_outcome(
        &self,
        subagent_id: &str,
        mut outcome: SubagentOpenOutcome,
    ) {
        outcome.session.shutdown();
        if outcome.created_new_worktree {
            let policy = self.store.tool_policy().unwrap_or_default();
            let vcs = self.backend.vcs_with_policy(&policy);
            let _ = vcs.remove_worktrees(subagent_id, &|| true);
            if let Some(branch) = outcome.worktree_branch.as_deref() {
                let _ = vcs.delete_branch(branch, true);
            }
        }
    }

    /// Number of currently active subagents across all conversations in this project.
    pub(in crate::run::thread) fn active_subagent_count(&self) -> usize {
        self.subagents.values().filter(|s| s.is_active()).count()
    }

    /// Polls IPC request directories, checks wait deadlines, charges active subagent runtime,
    /// closes idle subagent sessions, and dispatches pending reactive wakeups.
    pub(in crate::run::thread) fn tick_subagents(&mut self) {
        self.poll_subagent_ipc();
        self.expire_pending_waits();
        self.tick_subagent_timers_and_idle();
        self.flush_pending_wakeups();
    }

    fn poll_subagent_ipc(&mut self) {
        let targets: Vec<(String, String, PathBuf)> = self
            .sessions
            .iter()
            .filter_map(|(thread_id, live)| {
                let token = live.subagent_token.as_ref()?;
                let ipc = live.subagent_ipc.as_ref()?;
                Some((thread_id.clone(), token.clone(), ipc.clone()))
            })
            .collect();

        for (parent_thread_id, expected_token, ipc_dir) in targets {
            for req in take_requests(&ipc_dir) {
                if req.token != expected_token {
                    write_response_or_err(
                        &ipc_dir,
                        &IpcResponse::err(
                            req.request_id,
                            "approval_stale",
                            "invalid session token",
                        ),
                    );
                    continue;
                }
                self.handle_ipc_request(&parent_thread_id, &ipc_dir, req);
            }
        }
    }

    fn handle_ipc_request(&mut self, parent_thread_id: &str, ipc_dir: &Path, req: IpcRequest) {
        let request_id = req.request_id;
        match req.op {
            IpcOp::Catalog => {
                let data = self.subagent_catalog_json();
                write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, data));
            }
            IpcOp::List => {
                let data = self.subagent_list_json(parent_thread_id);
                write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, data));
            }
            IpcOp::Status { subagent_id } => {
                match self.subagent_status_json(parent_thread_id, &subagent_id) {
                    Ok(data) => {
                        write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, data));
                    }
                    Err((code, msg)) => {
                        write_response_or_err(ipc_dir, &IpcResponse::err(request_id, code, msg));
                    }
                }
            }
            IpcOp::Stop { subagent_id } => {
                let res = if subagent_id == "all" {
                    let count = self.stop_all_subagents_for_thread(parent_thread_id, true);
                    Ok(json!({"stopped": count}))
                } else {
                    self.stop_subagent(parent_thread_id, &subagent_id)
                        .map(|()| json!({"subagent_id": subagent_id, "status": "cancelled"}))
                };
                match res {
                    Ok(data) => {
                        write_response_or_err(ipc_dir, &IpcResponse::ok(request_id, data));
                    }
                    Err(err) => {
                        write_response_or_err(
                            ipc_dir,
                            &IpcResponse::err(request_id, err.code(), "failed to stop subagent"),
                        );
                    }
                }
            }
            IpcOp::Wait {
                subagent_ids,
                wait_all,
                timeout_seconds,
            } => {
                self.handle_subagent_wait(
                    parent_thread_id,
                    ipc_dir,
                    request_id,
                    subagent_ids,
                    wait_all,
                    timeout_seconds,
                );
            }
            IpcOp::Spawn {
                task,
                title,
                profile,
                provider,
                model,
                effort,
                access,
                workspace,
                background,
                timeout_seconds,
            } => {
                self.handle_subagent_spawn(
                    parent_thread_id,
                    ipc_dir,
                    request_id,
                    spawn::SpawnParams {
                        task,
                        title,
                        profile,
                        provider,
                        model,
                        effort,
                        access,
                        workspace,
                        background,
                        timeout_seconds,
                    },
                );
            }
            IpcOp::Message {
                subagent_id,
                message,
                background,
                timeout_seconds,
            } => {
                self.handle_subagent_message(
                    parent_thread_id,
                    ipc_dir,
                    request_id,
                    &subagent_id,
                    &message,
                    background,
                    timeout_seconds,
                );
            }
        }
    }

    fn subagent_catalog_json(&self) -> Value {
        let Some(app_store) = self.app_store.as_ref() else {
            return json!({"profiles": [], "providers": []});
        };
        let providers_list = app_store.providers().unwrap_or_default();
        let profiles: Vec<Value> = app_store
            .agents()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| {
                p.enabled
                    && providers::not_ready(&providers_list, &p.model_policy.provider).is_none()
            })
            .map(|p| {
                json!({
                    "id": p.id,
                    "name": p.name,
                    "role": p.role,
                    "description": p.description,
                    "provider": p.model_policy.provider,
                    "model": p.model_policy.model,
                    "effort": p.model_policy.effort.key(),
                    "can_write": p.permissions.can_write(),
                })
            })
            .collect();

        let enabled_providers: Vec<Value> = providers_list
            .iter()
            .filter(|p| providers::not_ready(&providers_list, &p.id).is_none())
            .map(|p| {
                let models: Vec<Value> = providers::provider_models(&providers_list, &p.id)
                    .into_iter()
                    .map(|m| {
                        let efforts: Vec<&str> =
                            m.supported_efforts.iter().map(|e| e.key()).collect();
                        json!({
                            "id": m.id,
                            "name": m.display_name,
                            "efforts": efforts,
                        })
                    })
                    .collect();
                json!({
                    "id": p.id,
                    "name": p.name,
                    "native_read_tools": p.id != "codex",
                    "models": models,
                })
            })
            .collect();

        json!({
            "max_concurrent_subagents": self.limits().max_concurrent_subagents,
            "profiles": profiles,
            "providers": enabled_providers,
        })
    }

    pub(super) fn subagent_summary_json(&self, sub: &SubagentRun, include_result: bool) -> Value {
        let mut obj = json!({
            "subagent_id": sub.id,
            "title": sub.title,
            "status": sub.status.key(),
            "provider": sub.provider_id,
            "model": sub.model,
            "effort": sub.effort.key(),
            "access": sub.access.key(),
            "workspace": sub.workspace.key(),
            "background": sub.background,
            "tool_calls": sub.tool_calls_count,
            "usage": {
                "turns": sub.usage.turns,
                "input_tokens": sub.usage.input_tokens,
                "output_tokens": sub.usage.output_tokens,
                "total_tokens": sub.usage.total_tokens,
                "cost_usd": sub.usage.cost_usd,
                "runtime_seconds": sub.usage.runtime_seconds,
            },
        });
        if !sub.profile_id.is_empty() {
            obj["profile_id"] = json!(sub.profile_id);
            obj["profile_name"] = json!(sub.profile_name);
        }
        if let Some(branch) = &sub.worktree_branch {
            obj["worktree_branch"] = json!(branch);
        }
        if !sub.changed_files.is_empty() {
            obj["changed_files"] = json!(sub.changed_files);
        }
        if let Some(code) = &sub.error_code {
            obj["error_code"] = json!(code);
        }
        if let Some(detail) = &sub.error_detail {
            obj["error_detail"] = json!(detail);
        }
        if include_result
            && let Some(summary) = &sub.result_summary
            && !summary.is_empty()
        {
            obj["result"] = json!(wakeup::wrap_untrusted_subagent_result(
                &self.redactor,
                &sub.id,
                &sub.title,
                summary,
                &agent::nonce(),
            ));
        }
        obj
    }

    fn subagent_status_json(
        &self,
        parent_thread_id: &str,
        subagent_id: &str,
    ) -> std::result::Result<Value, (&'static str, String)> {
        let sub = self.store.subagent(subagent_id).map_err(|_| {
            (
                "subagent_not_found",
                format!("unknown subagent {subagent_id}"),
            )
        })?;
        if sub.parent_thread_id != parent_thread_id {
            return Err((
                "subagent_not_found",
                format!("unknown subagent {subagent_id}"),
            ));
        }
        Ok(self.subagent_summary_json(&sub, sub.status.is_finished()))
    }

    fn subagent_list_json(&self, parent_thread_id: &str) -> Value {
        let list: Vec<Value> = self
            .store
            .subagents_for_thread(parent_thread_id)
            .unwrap_or_default()
            .iter()
            .map(|sub| self.subagent_summary_json(sub, false))
            .collect();
        json!({"subagents": list})
    }

    /// Stops one subagent owned by `parent_thread_id`. Attempts graceful interruption once
    /// when running; a second call or grace timeout forces immediate shutdown.
    pub(in crate::run::thread) fn stop_subagent(
        &mut self,
        parent_thread_id: &str,
        subagent_id: &str,
    ) -> Result<()> {
        let sub = self.store.subagent(subagent_id)?;
        if sub.parent_thread_id != parent_thread_id {
            return Err(Error::Validation("subagent_not_found"));
        }
        if let Some(live) = self.subagents.get_mut(subagent_id) {
            if live.opening {
                live.cancel_requested = true;
                if sub.status.is_active() {
                    let mut sub = sub;
                    let now = self.store.now()?;
                    sub.status = SubagentStatus::Cancelled;
                    sub.updated_at = now.clone();
                    sub.finished_at = Some(now);
                    let _ = self.store.save_subagent(&sub);
                    self.emit_changed(parent_thread_id);
                    self.check_pending_waits_for(subagent_id);
                }
                return Ok(());
            }
            if live.active_turn.is_some()
                && live.interrupt_requested.is_none()
                && let Some(session) = live.session.as_mut()
                && session.interrupt().is_ok()
            {
                live.interrupt_requested = Some(Instant::now());
                return Ok(());
            }
        }
        self.force_stop_subagent(parent_thread_id, subagent_id, "cancelled")
    }

    fn force_stop_subagent(
        &mut self,
        parent_thread_id: &str,
        subagent_id: &str,
        reason: &'static str,
    ) -> Result<()> {
        let mut sub = self.store.subagent(subagent_id)?;
        if sub.parent_thread_id != parent_thread_id {
            return Err(Error::Validation("subagent_not_found"));
        }
        let mut removed = self.subagents.remove(subagent_id);
        let remainder = if let Some(ref mut live) = removed {
            let (_, rem) = live.take_uncharged_secs();
            live.deny_pending_and_shutdown(reason);
            self.close_subagent_streaming_items(live);
            self.withdraw_pending_items(
                live.pending_approvals.values().map(|p| p.item_id.as_str()),
            );
            self.fail_subagent_running_tools(live.tool_items.values().map(String::as_str));
            rem
        } else {
            0
        };
        if sub.status.is_active() {
            let now = self.store.now()?;
            sub.usage.runtime_seconds = sub.usage.runtime_seconds.saturating_add(remainder);
            sub.status = SubagentStatus::Cancelled;
            sub.updated_at = now.clone();
            sub.finished_at = Some(now);
            let _ = self.store.save_subagent(&sub);
            if remainder > 0 {
                self.charge_parent_usage(
                    parent_thread_id,
                    &ThreadUsage {
                        runtime_seconds: remainder,
                        ..ThreadUsage::default()
                    },
                );
            }
            self.emit_changed(parent_thread_id);
            self.check_pending_waits_for(subagent_id);
        }
        Ok(())
    }

    /// Stops every active subagent owned by `parent_thread_id`.
    /// When `cancel_waits` is true, also resolves any pending blocking waits immediately.
    pub(in crate::run::thread) fn stop_all_subagents_for_thread(
        &mut self,
        parent_thread_id: &str,
        cancel_waits: bool,
    ) -> usize {
        self.pending_wakeups.remove(parent_thread_id);
        let ids: Vec<String> = self
            .subagents
            .values()
            .filter(|s| s.parent_thread_id == parent_thread_id && s.is_active())
            .map(|s| s.id.clone())
            .collect();
        let mut stopped = 0;
        for id in ids {
            if let Some(mut live) = self.subagents.remove(&id) {
                let (_, rem) = live.take_uncharged_secs();
                live.deny_pending_and_shutdown("cancelled");
                self.close_subagent_streaming_items(&live);
                self.withdraw_pending_items(
                    live.pending_approvals.values().map(|p| p.item_id.as_str()),
                );
                self.fail_subagent_running_tools(live.tool_items.values().map(String::as_str));
                if let Ok(mut sub) = self.store.subagent(&id)
                    && let Ok(now) = self.store.now()
                {
                    sub.usage.runtime_seconds = sub.usage.runtime_seconds.saturating_add(rem);
                    sub.status = SubagentStatus::Cancelled;
                    sub.updated_at = now.clone();
                    sub.finished_at = Some(now);
                    let _ = self.store.save_subagent(&sub);
                }
                if rem > 0 {
                    self.charge_parent_usage(
                        parent_thread_id,
                        &ThreadUsage {
                            runtime_seconds: rem,
                            ..ThreadUsage::default()
                        },
                    );
                }
                stopped += 1;
            }
        }
        if cancel_waits {
            self.cancel_pending_waits_for_thread(
                parent_thread_id,
                "interrupted",
                "stopped by operator",
            );
        }
        if stopped > 0 {
            self.emit_changed(parent_thread_id);
        }
        stopped
    }

    /// Shuts down all live/idle subagent sessions owned by `parent_thread_id` without removing
    /// worktrees yet (so a subsequent parent Git failure leaves subagent worktrees intact).
    pub(in crate::run::thread) fn shutdown_subagent_sessions_for_thread(
        &mut self,
        parent_thread_id: &str,
        reason: &'static str,
    ) {
        self.pending_wakeups.remove(parent_thread_id);
        self.cancel_pending_waits_for_thread(
            parent_thread_id,
            reason,
            "parent conversation closed",
        );
        let ids: Vec<String> = self
            .subagents
            .iter()
            .filter(|(_, s)| s.parent_thread_id == parent_thread_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(mut live) = self.subagents.remove(&id) {
                live.deny_pending_and_shutdown(reason);
            }
        }
    }

    /// Cleans up persisted subagent worktrees, branches (when `delete_branches`), and session
    /// directories after the parent thread's own Git retirement succeeded.
    pub(in crate::run::thread) fn cleanup_subagent_artifacts_for_thread(
        &mut self,
        parent_thread_id: &str,
        delete_branches: bool,
    ) {
        let subs = self
            .store
            .subagents_for_thread(parent_thread_id)
            .unwrap_or_default();
        let policy = self.store.tool_policy().unwrap_or_default();
        let vcs = self.backend.vcs_with_policy(&policy);
        for sub in subs {
            let expected_branch = format!("saio/{parent_thread_id}/{}", sub.id);
            if sub.workspace == SubagentWorkspace::Worktree
                && sub.worktree_branch.as_deref() == Some(expected_branch.as_str())
                && let (Some(base), Some(cp)) = (
                    sub.base_commit.as_deref(),
                    sub.worktree_checkpoint.as_deref(),
                )
            {
                let spec = TreeSpec {
                    run_id: sub.id.clone(),
                    name: sub.id.clone(),
                    branch: Some(expected_branch.clone()),
                    start: None,
                    base: base.to_owned(),
                    merge: Vec::new(),
                };
                if let Ok(verified_dir) = vcs.resume_worktree(&spec, Some(cp)) {
                    if !delete_branches {
                        let author = Author {
                            name: "SAIO".into(),
                            email: "saio@saio.invalid".into(),
                        };
                        let _ = vcs.commit_message(
                            &verified_dir,
                            &author,
                            &format!("Subagent: {}", sub.title),
                        );
                    }
                    let _ = vcs.remove_worktrees(&sub.id, &|| true);
                }
                if delete_branches {
                    let _ = vcs.delete_branch(&expected_branch, true);
                }
            }
            if let Ok(files) = crate::project::session_dir(&self.root, &sub.id) {
                let _ = std::fs::remove_dir_all(files);
            }
        }
    }

    pub(in crate::run::thread) fn shutdown_all_subagents(&mut self) {
        let waits: Vec<_> = self.pending_waits.drain().collect();
        for (_, wait) in waits {
            write_response_or_err(
                &wait.ipc_dir,
                &IpcResponse::err(
                    wait.request_id,
                    "session_closed",
                    "supervisor shutting down",
                ),
            );
        }
        let subs: Vec<_> = self.subagents.drain().collect();
        for (_, mut live) in subs {
            live.deny_pending_and_shutdown("shutdown");
        }
        self.pending_wakeups.clear();
    }

    fn tick_subagent_timers_and_idle(&mut self) {
        let now = Instant::now();
        let idle_timeout = self.limits().idle_timeout;
        let mut timed_out_interrupts = Vec::new();
        let mut timed_out_idle = Vec::new();
        let mut runtime_charges: Vec<(String, String, u64)> = Vec::new();

        for (id, live) in &mut self.subagents {
            if let Some(requested) = live.interrupt_requested
                && now.duration_since(requested) >= self.interrupt_grace
            {
                timed_out_interrupts.push(id.clone());
                continue;
            }
            if !live.is_active()
                && let Some(since) = live.idle_since
                && now.duration_since(since) >= idle_timeout
            {
                timed_out_idle.push(id.clone());
                continue;
            }
            if live.active_turn.is_some() && live.pending_approvals.is_empty() {
                let elapsed = live.total_active_secs();
                if elapsed > live.turn_charged_secs {
                    let delta = elapsed - live.turn_charged_secs;
                    live.turn_charged_secs = elapsed;
                    runtime_charges.push((id.clone(), live.parent_thread_id.clone(), delta));
                }
            }
        }

        for (sub_id, parent_id, delta) in runtime_charges {
            if let Ok(mut sub) = self.store.subagent(&sub_id) {
                sub.usage.runtime_seconds = sub.usage.runtime_seconds.saturating_add(delta);
                let _ = self.store.save_subagent(&sub);
            }
            self.charge_parent_usage(
                &parent_id,
                &ThreadUsage {
                    runtime_seconds: delta,
                    ..ThreadUsage::default()
                },
            );
        }

        for id in timed_out_interrupts {
            if let Some(parent_id) = self.subagents.get(&id).map(|s| s.parent_thread_id.clone()) {
                let _ = self.force_stop_subagent(&parent_id, &id, "interrupt_timeout");
            }
        }
        for id in timed_out_idle {
            if let Some(mut live) = self.subagents.remove(&id) {
                live.deny_pending_and_shutdown("idle_timeout");
            }
        }
    }
}
