//! Streaming events, inline approval routing, budget rollup, and turn completion for subagents.

use super::*;
use crate::subagents::MAX_RESULT_CHARS;

impl Worker {
    pub(in crate::run::thread) fn handle_subagent_event(
        &mut self,
        subagent_id: &str,
        epoch: u64,
        event: SessionEvent,
    ) {
        let Some(live_epoch) = self.subagents.get(subagent_id).map(|s| s.epoch) else {
            return;
        };
        if live_epoch != epoch {
            return;
        }
        match event {
            SessionEvent::Started { .. } => {}
            SessionEvent::TextDelta { turn, text } => {
                self.append_subagent_streaming_item(subagent_id, turn, &text, false);
            }
            SessionEvent::ReasoningDelta { turn, text } => {
                self.append_subagent_streaming_item(subagent_id, turn, &text, true);
            }
            SessionEvent::ToolStarted {
                turn,
                call_id,
                name,
                summary,
                input,
            } => {
                self.handle_subagent_tool_started(
                    subagent_id,
                    turn,
                    &call_id,
                    &name,
                    &summary,
                    &input,
                );
            }
            SessionEvent::ToolUpdated {
                turn,
                call_id,
                output,
                state,
            } => {
                self.handle_subagent_tool_updated(
                    subagent_id,
                    turn,
                    &call_id,
                    output.as_deref(),
                    state,
                );
            }
            SessionEvent::FileChanged {
                turn,
                path,
                kind,
                diff,
            } => {
                self.handle_subagent_file_changed(subagent_id, turn, &path, kind, diff.as_deref());
            }
            SessionEvent::ApprovalRequested {
                turn,
                request_id,
                action,
                description,
            } => {
                self.handle_subagent_approval_requested(
                    subagent_id,
                    turn,
                    request_id,
                    action,
                    &description,
                );
            }
            SessionEvent::UsageUpdated { turn, usage } => {
                self.handle_subagent_usage_updated(subagent_id, turn, usage);
            }
            SessionEvent::TurnCompleted { turn, usage } => {
                self.finish_subagent_turn(subagent_id, turn, usage, false);
            }
            SessionEvent::TurnInterrupted { turn, usage } => {
                self.finish_subagent_turn(subagent_id, turn, usage, true);
            }
            SessionEvent::TurnFailed {
                turn,
                code,
                detail,
                usage,
            } => {
                if self
                    .subagents
                    .get(subagent_id)
                    .is_some_and(|s| s.active_turn == Some(turn))
                {
                    self.fail_subagent_turn(subagent_id, code, detail.as_deref(), usage);
                }
            }
            SessionEvent::SessionClosed { reason } => {
                let was_active = self
                    .subagents
                    .get(subagent_id)
                    .is_some_and(|s| s.active_turn.is_some());
                if was_active {
                    if let Some(code) = reason {
                        self.fail_subagent_turn(subagent_id, code, None, None);
                    } else {
                        let turn = self
                            .subagents
                            .get(subagent_id)
                            .and_then(|s| s.active_turn)
                            .unwrap_or(1);
                        self.finish_subagent_turn(subagent_id, turn, None, true);
                    }
                }
                self.subagents.remove(subagent_id);
            }
        }
    }

    fn append_subagent_streaming_item(
        &mut self,
        subagent_id: &str,
        turn: u32,
        delta: &str,
        reasoning: bool,
    ) {
        let Some(live) = self.subagents.get_mut(subagent_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let parent_id = live.parent_thread_id.clone();
        let existing_id = if reasoning {
            live.streaming_reasoning_id.clone()
        } else {
            live.streaming_message_id.clone()
        };
        if let Some(item_id) = existing_id
            && let Ok(mut item) = self
                .store
                .get::<ThreadItem>(crate::store::SUBAGENT_ITEM, &item_id)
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
            let _ = self.store.save_subagent_item(&item);
            self.emit_changed(&parent_id);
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
        let Ok(seq) = self.store.next_subagent_seq(subagent_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("si") else {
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
            thread_id: subagent_id.to_owned(),
            turn,
            seq,
            created_at: now,
            kind,
        };
        if self.store.save_subagent_item(&item).is_ok() {
            if let Some(live) = self.subagents.get_mut(subagent_id) {
                if reasoning {
                    live.streaming_reasoning_id = Some(id);
                    live.reasoning_redactor = fresh_redactor;
                } else {
                    live.streaming_message_id = Some(id);
                    live.message_redactor = fresh_redactor;
                }
            }
            self.emit_changed(&parent_id);
        }
    }

    fn handle_subagent_tool_started(
        &mut self,
        subagent_id: &str,
        turn: u32,
        call_id: &str,
        name: &str,
        summary: &str,
        input: &str,
    ) {
        let Some(live) = self.subagents.get_mut(subagent_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let parent_id = live.parent_thread_id.clone();
        let prev_msg = live.streaming_message_id.take();
        let prev_reason = live.streaming_reasoning_id.take();
        live.message_redactor = StreamRedactor::default();
        live.reasoning_redactor = StreamRedactor::default();
        self.close_subagent_streaming_id(prev_msg.as_deref());
        self.close_subagent_streaming_id(prev_reason.as_deref());

        let Ok(seq) = self.store.next_subagent_seq(subagent_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("si") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id: id.clone(),
            thread_id: subagent_id.to_owned(),
            turn,
            seq,
            created_at: now.clone(),
            kind: ThreadItemKind::ToolCall {
                call_id: sanitize_line(&self.redactor, call_id, MAX_NAME_CHARS),
                name: sanitize_line(&self.redactor, name, MAX_NAME_CHARS),
                summary: sanitize_line(&self.redactor, summary, MAX_SUMMARY_CHARS),
                input: sanitize_multiline(&self.redactor, input, MAX_TOOL_IO_CHARS),
                output: None,
                state: ToolItemState::Running,
            },
        };
        if self.store.save_subagent_item(&item).is_ok() {
            if let Some(live) = self.subagents.get_mut(subagent_id) {
                live.tool_items.insert(call_id.to_owned(), id);
            }
            if let Ok(mut sub) = self.store.subagent(subagent_id) {
                sub.tool_calls_count = sub.tool_calls_count.saturating_add(1);
                sub.updated_at = now;
                let _ = self.store.save_subagent(&sub);
            }
            self.emit_changed(&parent_id);
        }
    }

    fn handle_subagent_tool_updated(
        &mut self,
        subagent_id: &str,
        turn: u32,
        call_id: &str,
        output: Option<&str>,
        state: ToolItemState,
    ) {
        let (parent_id, item_id) = {
            let Some(live) = self.subagents.get(subagent_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            (
                live.parent_thread_id.clone(),
                live.tool_items.get(call_id).cloned(),
            )
        };
        let Some(item_id) = item_id else {
            return;
        };
        if let Ok(mut item) = self
            .store
            .get::<ThreadItem>(crate::store::SUBAGENT_ITEM, &item_id)
        {
            if let ThreadItemKind::ToolCall {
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
            }
            let _ = self.store.save_subagent_item(&item);
            self.emit_changed(&parent_id);
        }
    }

    fn handle_subagent_file_changed(
        &mut self,
        subagent_id: &str,
        turn: u32,
        path: &str,
        kind: FileChangeKind,
        diff: Option<&str>,
    ) {
        let Some(parent_id) = self
            .subagents
            .get(subagent_id)
            .filter(|s| s.active_turn == Some(turn))
            .map(|s| s.parent_thread_id.clone())
        else {
            return;
        };
        let clean_path = sanitize_line(&self.redactor, path, MAX_SUMMARY_CHARS);
        let Ok(seq) = self.store.next_subagent_seq(subagent_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("si") else {
            return;
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        let item = ThreadItem {
            id,
            thread_id: subagent_id.to_owned(),
            turn,
            seq,
            created_at: now.clone(),
            kind: ThreadItemKind::FileChange {
                path: clean_path.clone(),
                kind,
                diff: diff
                    .map(|d| sanitize_multiline(&self.redactor, d, MAX_DIFF_CHARS))
                    .filter(|d| !d.is_empty()),
            },
        };
        if self.store.save_subagent_item(&item).is_ok() {
            if let Ok(mut sub) = self.store.subagent(subagent_id)
                && !clean_path.is_empty()
                && !sub.changed_files.contains(&clean_path)
            {
                sub.changed_files.push(clean_path);
                sub.updated_at = now;
                let _ = self.store.save_subagent(&sub);
            }
            self.emit_changed(&parent_id);
        }
    }

    fn handle_subagent_approval_requested(
        &mut self,
        subagent_id: &str,
        turn: u32,
        request_id: String,
        action: ThreadApprovalAction,
        description: &str,
    ) {
        let (parent_id, decision) = {
            let Some(live) = self.subagents.get_mut(subagent_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            if request_id.trim().is_empty() || !live.seen_request_ids.insert(request_id.clone()) {
                if let Some(session) = live.session.as_mut() {
                    let _ = session.respond_approval(ApprovalReply {
                        request_id,
                        turn,
                        approved: false,
                        reason: Some("approval_stale"),
                    });
                }
                return;
            }
            let d = evaluate_effect(
                &action,
                &live.profile,
                &live.policy,
                live.permission_mode,
                &live.workdir,
            );
            (live.parent_thread_id.clone(), d)
        };

        let sub_title = self
            .store
            .subagent(subagent_id)
            .map(|s| s.title)
            .unwrap_or_else(|_| "Subagent".into());
        let parent_turn = self
            .store
            .thread(&parent_id)
            .map(|t| t.active_turn.max(1))
            .unwrap_or(1);
        let safe_action = sanitize_action(&self.redactor, &action);
        let safe_desc = sanitize_multiline(&self.redactor, description, MAX_SUMMARY_CHARS * 4);
        let Ok(now) = self.store.now() else {
            return;
        };
        let Ok(seq) = self.store.next_thread_seq(&parent_id) else {
            return;
        };
        let Ok(id) = self.store.new_id("ti") else {
            return;
        };
        // Namespace request_id on the parent stream so it never collides with parent requests.
        let routed_id = format!("{subagent_id}:{request_id}");

        match decision {
            EffectDecision::PolicyDenied(reason) => {
                let item = ThreadItem {
                    id,
                    thread_id: parent_id.clone(),
                    turn: parent_turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: routed_id,
                        turn: parent_turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::PolicyDenied,
                        decided_at: Some(now),
                        reason: Some(reason.to_owned()),
                        subagent_id: Some(subagent_id.to_owned()),
                        subagent_title: Some(sub_title),
                    },
                };
                let _ = self.store.save_thread_item(&item);
                let reply_res = self
                    .subagents
                    .get_mut(subagent_id)
                    .and_then(|l| l.session.as_mut())
                    .map(|s| {
                        s.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: false,
                            reason: Some(reason),
                        })
                    })
                    .unwrap_or(Ok(()));
                if let Err(code) = reply_res {
                    self.fail_subagent_turn(subagent_id, code, None, None);
                    return;
                }
                self.emit_changed(&parent_id);
            }
            EffectDecision::Allow => {
                let reply_res = self
                    .subagents
                    .get_mut(subagent_id)
                    .and_then(|l| l.session.as_mut())
                    .map(|s| {
                        s.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: true,
                            reason: None,
                        })
                    })
                    .unwrap_or(Ok(()));
                if let Err(code) = reply_res {
                    self.fail_subagent_turn(subagent_id, code, None, None);
                }
            }
            EffectDecision::Ask => {
                let item = ThreadItem {
                    id: id.clone(),
                    thread_id: parent_id.clone(),
                    turn: parent_turn,
                    seq,
                    created_at: now.clone(),
                    kind: ThreadItemKind::Approval {
                        request_id: routed_id.clone(),
                        turn: parent_turn,
                        action: safe_action,
                        description: safe_desc,
                        status: ThreadApprovalStatus::Pending,
                        decided_at: None,
                        reason: None,
                        subagent_id: Some(subagent_id.to_owned()),
                        subagent_title: Some(sub_title),
                    },
                };
                let saved = self.store.atomic(|store| {
                    store.save_thread_item(&item)?;
                    if let Ok(mut sub) = store.subagent(subagent_id) {
                        sub.status = SubagentStatus::AwaitingApproval;
                        sub.updated_at = now.clone();
                        store.save_subagent(&sub)?;
                    }
                    Ok(())
                });
                if saved.is_ok() {
                    if let Some(live) = self.subagents.get_mut(subagent_id) {
                        live.pause_active_timer();
                        live.pending_approvals
                            .insert(request_id, PendingApproval { turn, item_id: id });
                    }
                    self.emit_changed(&parent_id);
                } else {
                    if let Some(live) = self.subagents.get_mut(subagent_id)
                        && let Some(session) = live.session.as_mut()
                    {
                        let _ = session.respond_approval(ApprovalReply {
                            request_id,
                            turn,
                            approved: false,
                            reason: Some("storage"),
                        });
                    }
                    self.fail_subagent_turn(subagent_id, "storage", None, None);
                }
            }
        }
    }

    /// Routes an operator Approve/Deny click on a subagent approval card (`<subagent_id>:<req_id>`).
    pub(in crate::run::thread) fn resolve_subagent_approval(
        &mut self,
        parent_thread_id: &str,
        routed_request_id: &str,
        approved: bool,
    ) -> Result<()> {
        let Some((subagent_id, inner_id)) = routed_request_id.split_once(':') else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(live) = self.subagents.get_mut(subagent_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        if live.parent_thread_id != parent_thread_id {
            return Err(Error::Validation("approval_stale"));
        }
        let Some(active_turn) = live.active_turn else {
            return Err(Error::Validation("approval_stale"));
        };
        let Some(pending) = live.pending_approvals.remove(inner_id) else {
            return Err(Error::Validation("approval_stale"));
        };
        if pending.turn != active_turn {
            return Err(Error::Validation("approval_stale"));
        }

        let now = self.store.now()?;
        let mut item: ThreadItem = self
            .store
            .get(crate::store::THREAD_ITEM, &pending.item_id)?;
        if let ThreadItemKind::Approval {
            status, decided_at, ..
        } = &mut item.kind
        {
            if *status != ThreadApprovalStatus::Pending {
                return Err(Error::Validation("approval_decided"));
            }
            *status = if approved {
                ThreadApprovalStatus::Approved
            } else {
                ThreadApprovalStatus::Denied
            };
            *decided_at = Some(now.clone());
        } else {
            return Err(Error::Validation("invalid_state"));
        }

        let still_waiting = !live.pending_approvals.is_empty();
        if !still_waiting {
            live.resume_active_timer();
        }
        self.store.atomic(|store| {
            store.save_thread_item(&item)?;
            if !still_waiting
                && let Ok(mut sub) = store.subagent(subagent_id)
                && sub.status == SubagentStatus::AwaitingApproval
            {
                sub.status = SubagentStatus::Running;
                sub.updated_at = now.clone();
                store.save_subagent(&sub)?;
            }
            Ok(())
        })?;

        let reply = ApprovalReply {
            request_id: inner_id.to_owned(),
            turn: pending.turn,
            approved,
            reason: (!approved).then_some("operator_denied"),
        };
        let send_res = self
            .subagents
            .get_mut(subagent_id)
            .and_then(|l| l.session.as_mut())
            .ok_or("session_closed")
            .and_then(|s| s.respond_approval(reply));
        if let Err(code) = send_res {
            self.fail_subagent_turn(subagent_id, code, None, None);
            return Err(Error::Validation(code));
        }

        self.emit_changed(parent_thread_id);
        Ok(())
    }

    fn handle_subagent_usage_updated(&mut self, subagent_id: &str, turn: u32, delta: ThreadUsage) {
        let Some(live) = self.subagents.get_mut(subagent_id) else {
            return;
        };
        if live.active_turn != Some(turn) {
            return;
        }
        let parent_id = live.parent_thread_id.clone();
        let clean_delta = ThreadUsage {
            turns: 0,
            input_tokens: delta.input_tokens,
            output_tokens: delta.output_tokens,
            total_tokens: delta.total_tokens,
            cost_usd: delta.cost_usd,
            runtime_seconds: 0,
        };
        live.turn_usage_recorded.add(&clean_delta);
        if let Ok(mut sub) = self.store.subagent(subagent_id) {
            sub.usage.add(&clean_delta);
            if let Ok(now) = self.store.now() {
                sub.updated_at = now;
            }
            let _ = self.store.save_subagent(&sub);
        }
        self.charge_parent_usage(&parent_id, &clean_delta);
    }

    /// Charges subagent usage into the owning parent thread and enforces the parent's budget.
    pub(super) fn charge_parent_usage(&mut self, parent_thread_id: &str, delta: &ThreadUsage) {
        let Ok(mut thread) = self.store.thread(parent_thread_id) else {
            return;
        };
        thread.usage.add(delta);
        if let Ok(now) = self.store.now() {
            thread.updated_at = now;
        }
        let exceeded = self.evaluate_budget_state(&mut thread);
        let _ = self.store.save_thread(&thread);
        if let Some(dim) = exceeded {
            self.enforce_budget_exceeded(parent_thread_id, dim);
        } else {
            self.emit_changed(parent_thread_id);
        }
    }

    pub(super) fn finish_subagent_turn(
        &mut self,
        subagent_id: &str,
        turn: u32,
        usage: Option<ThreadUsage>,
        interrupted: bool,
    ) {
        let state = {
            let Some(live) = self.subagents.get_mut(subagent_id) else {
                return;
            };
            if live.active_turn != Some(turn) {
                return;
            }
            let parent_id = live.parent_thread_id.clone();
            let prev_msg = live.streaming_message_id.take();
            let prev_reason = live.streaming_reasoning_id.take();
            live.message_redactor = StreamRedactor::default();
            live.reasoning_redactor = StreamRedactor::default();
            let pending = std::mem::take(&mut live.pending_approvals);
            let tool_ids: Vec<String> = live.tool_items.drain().map(|(_, v)| v).collect();
            let (total_active_secs, remainder_secs) = live.take_uncharged_secs();
            let recorded_so_far = std::mem::take(&mut live.turn_usage_recorded);
            let interrupt_was_sent = live.interrupt_requested.take().is_some();
            let workdir = live.workdir.clone();
            let workspace = live.workspace;
            live.active_turn = None;
            live.idle_since = Some(Instant::now());
            live.seen_request_ids.clear();
            (
                parent_id,
                prev_msg,
                prev_reason,
                pending,
                tool_ids,
                total_active_secs,
                remainder_secs,
                recorded_so_far,
                interrupt_was_sent,
                workdir,
                workspace,
            )
        };
        let (
            parent_id,
            prev_msg,
            prev_reason,
            pending,
            tool_ids,
            total_active_secs,
            remainder_secs,
            recorded_so_far,
            interrupt_was_sent,
            workdir,
            workspace,
        ) = state;

        self.close_subagent_streaming_id(prev_msg.as_deref());
        self.close_subagent_streaming_id(prev_reason.as_deref());
        self.withdraw_pending_items(pending.values().map(|p| p.item_id.as_str()));
        self.fail_subagent_running_tools(tool_ids.iter().map(String::as_str));

        let Ok(mut sub) = self.store.subagent(subagent_id) else {
            return;
        };
        let (delta, summary_usage) =
            reconcile_turn_usage(usage, &recorded_so_far, total_active_secs, remainder_secs);
        sub.usage.add(&delta);

        // Extract the subagent's final message from this turn as its bounded result summary.
        let result_text = self.extract_subagent_turn_result(subagent_id, turn);
        if let Some(text) = result_text {
            sub.result_summary = Some(text);
        }

        // For worktree subagents, collect changed files against base commit.
        if workspace == SubagentWorkspace::Worktree
            && let Some(base) = sub.base_commit.as_deref()
            && let Ok(changes) = self.backend.vcs().changes(&workdir, base)
        {
            sub.changed_files = changes
                .files
                .into_iter()
                .take(40)
                .map(|f| sanitize_line(&self.redactor, &f.path, MAX_SUMMARY_CHARS))
                .collect();
        }

        sub.status = if interrupted || interrupt_was_sent {
            SubagentStatus::Cancelled
        } else {
            SubagentStatus::Completed
        };
        let Ok(now) = self.store.now() else {
            return;
        };
        sub.updated_at = now.clone();
        sub.finished_at = Some(now.clone());

        let _ = self.store.atomic(|store| {
            store.save_subagent(&sub)?;
            let seq = store.next_subagent_seq(subagent_id)?;
            store.save_subagent_item(&ThreadItem {
                id: store.new_id("si")?,
                thread_id: subagent_id.to_owned(),
                turn,
                seq,
                created_at: now,
                kind: ThreadItemKind::TurnSummary {
                    usage: summary_usage,
                    interrupted: interrupted || interrupt_was_sent,
                },
            })
        });

        self.charge_parent_usage(&parent_id, &delta);
        let consumed_by_wait = self.check_pending_waits_for(subagent_id);
        let covered_by_wait = self.is_covered_by_pending_wait(subagent_id);
        let parent_budget_ok = self.store.thread(&parent_id).is_ok_and(|t| {
            t.status != ThreadStatus::BudgetExceeded && t.budget.exhausted.is_none()
        });
        if !consumed_by_wait
            && !covered_by_wait
            && parent_budget_ok
            && sub.background
            && !sub.notified_parent
            && !interrupt_was_sent
        {
            self.enqueue_subagent_wakeup(&parent_id, subagent_id);
        }
        self.emit_changed(&parent_id);
    }

    pub(super) fn fail_subagent_turn(
        &mut self,
        subagent_id: &str,
        code: Failure,
        detail: Option<&str>,
        usage: Option<ThreadUsage>,
    ) {
        let extracted = self.subagents.remove(subagent_id).map(|mut live| {
            let parent_id = live.parent_thread_id.clone();
            let turn = live.active_turn.take().unwrap_or(1);
            let prev_msg = live.streaming_message_id.take();
            let prev_reason = live.streaming_reasoning_id.take();
            let pending = std::mem::take(&mut live.pending_approvals);
            let tool_ids: Vec<String> = live.tool_items.drain().map(|(_, v)| v).collect();
            let (total_secs, rem_secs) = live.take_uncharged_secs();
            let recorded = std::mem::take(&mut live.turn_usage_recorded);
            live.deny_pending_and_shutdown(code);
            (
                parent_id,
                turn,
                prev_msg,
                prev_reason,
                pending,
                tool_ids,
                total_secs,
                rem_secs,
                recorded,
            )
        });

        let Ok(mut sub) = self.store.subagent(subagent_id) else {
            return;
        };
        let parent_id = sub.parent_thread_id.clone();
        let (turn, delta) = if let Some((
            _,
            turn,
            prev_msg,
            prev_reason,
            pending,
            tool_ids,
            total_secs,
            rem_secs,
            recorded,
        )) = extracted
        {
            self.close_subagent_streaming_id(prev_msg.as_deref());
            self.close_subagent_streaming_id(prev_reason.as_deref());
            self.withdraw_pending_items(pending.values().map(|p| p.item_id.as_str()));
            self.fail_subagent_running_tools(tool_ids.iter().map(String::as_str));
            let (delta, _) = reconcile_turn_usage(usage, &recorded, total_secs, rem_secs);
            (turn, delta)
        } else {
            (sub.active_turn.max(1), ThreadUsage::default())
        };

        sub.usage.add(&delta);
        sub.status = SubagentStatus::Failed;
        sub.error_code = Some(code.to_owned());
        sub.error_detail = detail
            .map(|d| sanitize_line(&self.redactor, d, MAX_SUMMARY_CHARS))
            .filter(|d| !d.is_empty());
        let Ok(now) = self.store.now() else {
            return;
        };
        sub.updated_at = now.clone();
        sub.finished_at = Some(now.clone());

        let _ = self.store.atomic(|store| {
            store.save_subagent(&sub)?;
            let seq = store.next_subagent_seq(subagent_id)?;
            store.save_subagent_item(&ThreadItem {
                id: store.new_id("si")?,
                thread_id: subagent_id.to_owned(),
                turn,
                seq,
                created_at: now,
                kind: ThreadItemKind::Error {
                    code: code.to_owned(),
                    detail: sub.error_detail.clone(),
                },
            })
        });

        self.charge_parent_usage(&parent_id, &delta);
        let consumed_by_wait = self.check_pending_waits_for(subagent_id);
        let covered_by_wait = self.is_covered_by_pending_wait(subagent_id);
        let parent_budget_ok = self.store.thread(&parent_id).is_ok_and(|t| {
            t.status != ThreadStatus::BudgetExceeded && t.budget.exhausted.is_none()
        });
        if !consumed_by_wait
            && !covered_by_wait
            && parent_budget_ok
            && sub.background
            && !sub.notified_parent
        {
            self.enqueue_subagent_wakeup(&parent_id, subagent_id);
        }
        self.emit_changed(&parent_id);
    }

    fn extract_subagent_turn_result(&self, subagent_id: &str, turn: u32) -> Option<String> {
        let (items, _) = self.store.subagent_items_lenient(subagent_id).ok()?;
        let mut parts: Vec<String> = Vec::new();
        for item in items.iter().filter(|i| i.turn == turn) {
            if let ThreadItemKind::AgentMessage { text, .. } = &item.kind {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_owned());
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        let joined = parts.join("\n\n");
        let clean = sanitize_multiline(&self.redactor, &joined, MAX_RESULT_CHARS);
        (!clean.trim().is_empty()).then_some(clean)
    }

    pub(super) fn close_subagent_streaming_items(&self, live: &LiveSubagent) {
        self.close_subagent_streaming_id(live.streaming_message_id.as_deref());
        self.close_subagent_streaming_id(live.streaming_reasoning_id.as_deref());
    }

    fn close_subagent_streaming_id(&self, item_id: Option<&str>) {
        let Some(id) = item_id else {
            return;
        };
        if let Ok(mut item) = self
            .store
            .get::<ThreadItem>(crate::store::SUBAGENT_ITEM, id)
        {
            let changed = match &mut item.kind {
                ThreadItemKind::AgentMessage { streaming, .. }
                | ThreadItemKind::Reasoning { streaming, .. }
                    if *streaming =>
                {
                    *streaming = false;
                    true
                }
                _ => false,
            };
            if changed {
                let _ = self.store.save_subagent_item(&item);
            }
        }
    }

    pub(super) fn fail_subagent_running_tools<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        for id in ids {
            if let Ok(mut item) = self
                .store
                .get::<ThreadItem>(crate::store::SUBAGENT_ITEM, id)
                && let ThreadItemKind::ToolCall { state, .. } = &mut item.kind
                && *state == ToolItemState::Running
            {
                *state = ToolItemState::Failed;
                let _ = self.store.save_subagent_item(&item);
            }
        }
    }
}
