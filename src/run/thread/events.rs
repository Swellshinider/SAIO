//! Session events: streaming, tools, files, approvals and usage.

use super::*;

impl Worker {
    pub(super) fn handle_event(&mut self, thread_id: &str, epoch: u64, event: SessionEvent) {
        let Some(live_epoch) = self.sessions.get(thread_id).map(|s| s.epoch) else {
            return;
        };
        if live_epoch != epoch {
            return;
        }
        match event {
            SessionEvent::Started { session_ref } => {
                if let Ok(mut thread) = self.store.thread(thread_id) {
                    thread.session = session_ref;
                    if let Ok(now) = self.store.now() {
                        thread.updated_at = now;
                    }
                    let _ = self.store.save_thread(&thread);
                    self.emit_changed(thread_id);
                }
            }
            SessionEvent::TextDelta { turn, text } => {
                self.append_streaming_item(thread_id, turn, &text, false);
            }
            SessionEvent::ReasoningDelta { turn, text } => {
                self.append_streaming_item(thread_id, turn, &text, true);
            }
            SessionEvent::ToolStarted {
                turn,
                call_id,
                name,
                summary,
                input,
            } => {
                self.handle_tool_started(thread_id, turn, &call_id, &name, &summary, &input);
            }
            SessionEvent::ToolUpdated {
                turn,
                call_id,
                output,
                state,
            } => {
                self.handle_tool_updated(thread_id, turn, &call_id, output.as_deref(), state);
            }
            SessionEvent::FileChanged {
                turn,
                path,
                kind,
                diff,
            } => {
                self.handle_file_changed(thread_id, turn, &path, kind, diff.as_deref());
            }
            SessionEvent::ApprovalRequested {
                turn,
                request_id,
                action,
                description,
            } => {
                self.handle_approval_requested(thread_id, turn, request_id, action, &description);
            }
            SessionEvent::UsageUpdated { turn, usage } => {
                self.handle_usage_updated(thread_id, turn, usage);
            }
            SessionEvent::TurnCompleted { turn, usage } => {
                self.finish_turn(thread_id, turn, usage, false);
            }
            SessionEvent::TurnInterrupted { turn, usage } => {
                self.finish_turn(thread_id, turn, usage, true);
            }
            SessionEvent::TurnFailed {
                turn,
                code,
                detail,
                usage,
            } => {
                if self
                    .sessions
                    .get(thread_id)
                    .is_some_and(|s| s.active_turn == Some(turn))
                {
                    self.fail_active_turn(thread_id, None, code, detail.as_deref(), usage);
                }
            }
            SessionEvent::SessionClosed { reason } => {
                let removed = self.sessions.remove(thread_id);
                let was_active = removed.as_ref().is_some_and(|s| s.active_turn.is_some());
                if was_active {
                    if let Some(code) = reason {
                        self.fail_active_turn(thread_id, removed, code, None, None);
                    } else {
                        self.reconcile_interrupted(thread_id, removed, None);
                    }
                }
            }
        }
    }

    fn append_streaming_item(&mut self, thread_id: &str, turn: u32, delta: &str, reasoning: bool) {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let existing_id = if reasoning {
            live.streaming_reasoning_id.clone()
        } else {
            live.streaming_message_id.clone()
        };
        if let Some(item_id) = existing_id
            && let Ok(mut item) = self
                .store
                .get::<ThreadItem>(crate::store::THREAD_ITEM, &item_id)
        {
            match &mut item.kind {
                ThreadItemKind::AgentMessage { text, streaming } if !reasoning => {
                    live.message_redactor
                        .push(&self.redactor, text, delta, MAX_MESSAGE_CHARS);
                    *streaming = true;
                }
                ThreadItemKind::Reasoning { summary, streaming } if reasoning => {
                    live.reasoning_redactor.push(
                        &self.redactor,
                        summary,
                        delta,
                        MAX_REASONING_CHARS,
                    );
                    *streaming = true;
                }
                _ => {}
            }
            let _ = self.store.save_thread_item(&item);
            self.emit_changed(thread_id);
            return;
        }

        let cap = if reasoning {
            MAX_REASONING_CHARS
        } else {
            MAX_MESSAGE_CHARS
        };
        let mut fresh_redactor = StreamRedactor::default();
        let mut initial = String::new();
        fresh_redactor.push(&self.redactor, &mut initial, delta, cap);
        if initial.is_empty() {
            return;
        }
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let kind = if reasoning {
            ThreadItemKind::Reasoning {
                summary: initial,
                streaming: true,
            }
        } else {
            ThreadItemKind::AgentMessage {
                text: initial,
                streaming: true,
            }
        };
        let item = ThreadItem {
            id: id.clone(),
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind,
        };
        if self.store.save_thread_item(&item).is_ok() {
            if let Some(live) = self.sessions.get_mut(thread_id) {
                if reasoning {
                    live.streaming_reasoning_id = Some(id);
                    live.reasoning_redactor = fresh_redactor;
                } else {
                    live.streaming_message_id = Some(id);
                    live.message_redactor = fresh_redactor;
                }
            }
            self.emit_changed(thread_id);
        }
    }

    fn handle_tool_started(
        &mut self,
        thread_id: &str,
        turn: u32,
        call_id: &str,
        name: &str,
        summary: &str,
        input: &str,
    ) {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let prev_msg = live.streaming_message_id.take();
        let prev_reason = live.streaming_reasoning_id.take();
        live.message_redactor = StreamRedactor::default();
        live.reasoning_redactor = StreamRedactor::default();
        self.close_streaming_item(prev_msg.as_deref());
        self.close_streaming_item(prev_reason.as_deref());

        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id: id.clone(),
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind: ThreadItemKind::ToolCall {
                call_id: sanitize_line(&self.redactor, call_id, MAX_NAME_CHARS),
                name: sanitize_line(&self.redactor, name, MAX_NAME_CHARS),
                summary: sanitize_line(&self.redactor, summary, MAX_SUMMARY_CHARS),
                input: sanitize_multiline(&self.redactor, input, MAX_TOOL_IO_CHARS),
                output: None,
                state: ToolItemState::Running,
            },
        };
        if self.store.save_thread_item(&item).is_ok() {
            if let Some(live) = self.sessions.get_mut(thread_id) {
                live.tool_items.insert(call_id.to_owned(), id);
            }
            self.emit_changed(thread_id);
        }
    }

    fn handle_tool_updated(
        &mut self,
        thread_id: &str,
        turn: u32,
        call_id: &str,
        output: Option<&str>,
        state: ToolItemState,
    ) {
        let (item_id, is_config_mode) = {
            let Some(live) = self.sessions.get(thread_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            (
                live.tool_items.get(call_id).cloned(),
                live.chat_mode == ChatMode::Config,
            )
        };
        let Some(item_id) = item_id else {
            return;
        };
        if let Ok(mut item) = self
            .store
            .get::<ThreadItem>(crate::store::THREAD_ITEM, &item_id)
        {
            let mut config_tool_done = false;
            if let ThreadItemKind::ToolCall {
                name,
                summary,
                input,
                output: slot,
                state: st,
                ..
            } = &mut item.kind
            {
                if let Some(text) = output {
                    let clean = sanitize_multiline(&self.redactor, text, MAX_TOOL_IO_CHARS);
                    *slot = (!clean.is_empty()).then_some(clean);
                }
                *st = state;
                if is_config_mode
                    && state == ToolItemState::Done
                    && is_saio_config_tool(name, summary, input)
                {
                    config_tool_done = true;
                }
            }
            let _ = self.store.save_thread_item(&item);
            self.emit_changed(thread_id);
            if config_tool_done {
                self.emit_saio_config_changed();
            }
        }
    }

    fn handle_file_changed(
        &mut self,
        thread_id: &str,
        turn: u32,
        path: &str,
        kind: FileChangeKind,
        diff: Option<&str>,
    ) {
        if !self
            .sessions
            .get(thread_id)
            .is_some_and(|s| s.active_turn == Some(turn))
        {
            return;
        }
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id,
            thread_id: thread_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind: ThreadItemKind::FileChange {
                path: sanitize_line(&self.redactor, path, MAX_SUMMARY_CHARS),
                kind,
                diff: diff
                    .map(|d| sanitize_multiline(&self.redactor, d, MAX_DIFF_CHARS))
                    .filter(|d| !d.is_empty()),
            },
        };
        if self.store.save_thread_item(&item).is_ok() {
            self.emit_changed(thread_id);
        }
    }

    fn handle_approval_requested(
        &mut self,
        thread_id: &str,
        turn: u32,
        request_id: String,
        action: ThreadApprovalAction,
        description: &str,
    ) {
        let decision = {
            let Some(live) = self.sessions.get_mut(thread_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            // Reject empty or replayed request IDs within the same turn (even after resolution).
            if request_id.trim().is_empty() || !live.seen_request_ids.insert(request_id.clone()) {
                let _ = live.session.respond_approval(ApprovalReply {
                    request_id,
                    turn,
                    approved: false,
                    reason: Some("approval_stale"),
                });
                return;
            }
            evaluate_effect(
                &action,
                &live.profile,
                &live.policy,
                live.permission_mode,
                &live.workdir,
            )
        };

        let safe_action = sanitize_action(&self.redactor, &action);
        let safe_desc = sanitize_multiline(&self.redactor, description, MAX_SUMMARY_CHARS * 4);
        let Ok(now) = self.store.now() else {
            return;
        };
        let Ok(seq) = self.store.next_thread_seq(thread_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };

        match decision {
            EffectDecision::PolicyDenied(reason) => {
                let item = ThreadItem {
                    id,
                    thread_id: thread_id.to_owned(),
                    turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: request_id.clone(),
                        turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::PolicyDenied,
                        decided_at: Some(now),
                        reason: Some(reason.to_owned()),
                        subagent_id: None,
                        subagent_title: None,
                    },
                };
                let _ = self.store.save_thread_item(&item);
                let reply_res = self
                    .sessions
                    .get_mut(thread_id)
                    .map(|live| {
                        live.session.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: false,
                            reason: Some(reason),
                        })
                    })
                    .unwrap_or(Ok(()));
                if let Err(code) = reply_res {
                    let mut dead = self.sessions.remove(thread_id);
                    if let Some(ref mut s) = dead {
                        s.deny_pending_and_shutdown(code);
                    }
                    self.fail_active_turn(thread_id, dead, code, None, None);
                    return;
                }
                self.emit_changed(thread_id);
            }
            EffectDecision::Allow => {
                let reply_res = self
                    .sessions
                    .get_mut(thread_id)
                    .map(|live| {
                        live.session.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: true,
                            reason: None,
                        })
                    })
                    .unwrap_or(Ok(()));
                if let Err(code) = reply_res {
                    let mut dead = self.sessions.remove(thread_id);
                    if let Some(ref mut s) = dead {
                        s.deny_pending_and_shutdown(code);
                    }
                    self.fail_active_turn(thread_id, dead, code, None, None);
                }
            }
            EffectDecision::Ask => {
                let item = ThreadItem {
                    id: id.clone(),
                    thread_id: thread_id.to_owned(),
                    turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: request_id.clone(),
                        turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::Pending,
                        decided_at: None,
                        reason: None,
                        subagent_id: None,
                        subagent_title: None,
                    },
                };
                let saved = self.store.thread(thread_id).and_then(|mut thread| {
                    thread.status = ThreadStatus::AwaitingApproval;
                    thread.updated_at = now;
                    self.store.atomic(|store| {
                        store.save_thread_item(&item)?;
                        store.save_thread(&thread)?;
                        Ok(())
                    })
                });
                if saved.is_ok() {
                    if let Some(live) = self.sessions.get_mut(thread_id) {
                        live.pause_active_timer();
                        live.pending_approvals
                            .insert(request_id, PendingApproval { turn, item_id: id });
                    }
                    self.emit_changed(thread_id);
                } else {
                    // Fail closed: deny to the session so it never hangs waiting on an unsaved prompt.
                    if let Some(live) = self.sessions.get_mut(thread_id) {
                        let _ = live.session.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: false,
                            reason: Some("storage"),
                        });
                    }
                    let mut dead = self.sessions.remove(thread_id);
                    if let Some(ref mut s) = dead {
                        s.deny_pending_and_shutdown("storage");
                    }
                    self.fail_active_turn(thread_id, dead, "storage", None, None);
                }
            }
        }
    }

    fn handle_usage_updated(&mut self, thread_id: &str, turn: u32, delta: ThreadUsage) {
        let Some(live) = self.sessions.get_mut(thread_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let clean_delta = ThreadUsage {
            turns: 0,
            input_tokens: delta.input_tokens,
            output_tokens: delta.output_tokens,
            total_tokens: delta.total_tokens,
            cost_usd: delta.cost_usd,
            runtime_seconds: 0, // Runtime is tracked by the supervisor's active timer.
        };
        live.turn_usage_recorded.add(&clean_delta);
        thread.usage.add(&clean_delta);
        if let Ok(now) = self.store.now() {
            thread.updated_at = now;
        }
        let action = self.evaluate_budget_state(&mut thread);
        let _ = self.store.save_thread(&thread);

        if let Some(dim) = action {
            self.enforce_budget_exceeded(thread_id, dim);
            return;
        }
        self.emit_changed(thread_id);
    }

    /// Evaluates hard limits and warning threshold actions (`Warn`, `PauseForApproval`, `Stop`).
    /// Returns `Some(dim)` when the active turn must be stopped/paused and held for extension.
    pub(super) fn evaluate_budget_state(&self, thread: &mut Thread) -> Option<BudgetDimension> {
        if let Some(dim) = thread.budget.hard_exceeded(&thread.usage) {
            return Some(dim);
        }
        if !thread.budget.warning_noticed
            && let Some(dim) = thread.budget.warning_dimension(&thread.usage)
        {
            thread.budget.warning_noticed = true;
            match thread.budget.on_threshold {
                BudgetAction::Warn => {}
                BudgetAction::PauseForApproval | BudgetAction::Stop => {
                    return Some(dim);
                }
            }
        }
        None
    }
}

fn is_saio_config_tool(name: &str, summary: &str, input: &str) -> bool {
    name.contains(crate::config_mcp::SERVER)
        || name.starts_with("saio_")
        || summary.contains(crate::config_mcp::SERVER)
        || (name == "call_mcp_tool" && input.contains(crate::config_mcp::SERVER))
}
