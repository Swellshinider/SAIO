//! Turn completion, failures, budgets, cleanup, idle ticks and shutdown.

use super::*;

impl Worker {
    pub(super) fn finish_turn(
        &mut self,
        thread_id: &str,
        turn: u32,
        usage: Option<ThreadUsage>,
        interrupted: bool,
    ) {
        let state = {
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
            let pending = std::mem::take(&mut live.pending_approvals);
            let tool_ids: Vec<String> = live.tool_items.drain().map(|(_, v)| v).collect();
            let (total_active_secs, remainder_secs) = live.take_uncharged_secs();
            let recorded_so_far = std::mem::take(&mut live.turn_usage_recorded);
            let interrupt_was_sent = live.interrupt_requested.take().is_some();
            live.active_turn = None;
            live.idle_since = Some(Instant::now());
            live.seen_request_ids.clear();
            (
                prev_msg,
                prev_reason,
                pending,
                tool_ids,
                total_active_secs,
                remainder_secs,
                recorded_so_far,
                interrupt_was_sent,
            )
        };
        let (
            prev_msg,
            prev_reason,
            pending,
            tool_ids,
            total_active_secs,
            remainder_secs,
            recorded_so_far,
            interrupt_was_sent,
        ) = state;
        let stop_was_queued = self.take_stop_requested(thread_id);
        if stop_was_queued {
            self.stop_consumed_by_finish.insert(thread_id.to_owned());
        }
        let stop_requested = interrupt_was_sent || stop_was_queued;
        self.close_streaming_item(prev_msg.as_deref());
        self.close_streaming_item(prev_reason.as_deref());
        self.withdraw_pending_items(pending.values().map(|p| p.item_id.as_str()));
        self.fail_running_tool_items(tool_ids.iter().map(String::as_str));

        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let (delta_for_thread, summary_usage) =
            reconcile_turn_usage(usage, &recorded_so_far, total_active_secs, remainder_secs);
        thread.usage.add(&delta_for_thread);

        let budget_stop = self.evaluate_budget_state(&mut thread);
        if let Some(dim) = budget_stop {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
        } else if interrupted {
            thread.status = ThreadStatus::Interrupted;
        } else {
            thread.status = ThreadStatus::Idle;
        }

        let Ok(now) = self.store.now() else {
            return;
        };
        thread.updated_at = now.clone();
        let saved = self.store.atomic(|store| {
            store.save_thread(&thread)?;
            let mut next_seq = store.next_thread_seq(thread_id)?;
            let summary_item = ThreadItem {
                id: store.new_id("ti")?,
                thread_id: thread_id.to_owned(),
                turn,
                seq: next_seq,
                created_at: now.clone(),
                kind: ThreadItemKind::TurnSummary {
                    usage: summary_usage,
                    interrupted,
                },
            };
            next_seq = next_seq.saturating_add(1);
            store.save_thread_item(&summary_item)?;
            if !interrupted && thread.permission_mode == PermissionMode::Plan {
                let (items, _) = store.thread_items_lenient(thread_id)?;
                let has_agent_message = items.iter().any(|item| {
                    item.turn == turn
                        && matches!(
                            &item.kind,
                            ThreadItemKind::AgentMessage { text, .. } if !text.trim().is_empty()
                        )
                });
                if has_agent_message {
                    update_pending_plan_proposals(
                        store,
                        thread_id,
                        PlanProposalStatus::Superseded,
                        &now,
                    )?;
                    let proposal_item = ThreadItem {
                        id: store.new_id("ti")?,
                        thread_id: thread_id.to_owned(),
                        turn,
                        seq: next_seq,
                        created_at: now.clone(),
                        kind: ThreadItemKind::PlanProposal {
                            proposal_id: store.new_id("pp")?,
                            turn,
                            status: PlanProposalStatus::Pending,
                            decided_at: None,
                            build_profile_id: None,
                        },
                    };
                    store.save_thread_item(&proposal_item)?;
                }
            }
            Ok(())
        });
        self.emit_changed(thread_id);
        if thread.chat_mode == ChatMode::Config {
            self.emit_saio_config_changed();
        }
        if let Err(err) = saved {
            self.emit_failed(Some(thread_id), err, None);
            return;
        }
        if interrupted || stop_requested {
            self.paused_queues.insert(thread_id.to_owned());
        } else {
            self.paused_queues.remove(thread_id);
        }
        if !interrupted && !stop_requested && thread.status == ThreadStatus::Idle {
            self.try_dispatch_subagent_wakeup(thread_id);
        }
        if !interrupted
            && !stop_requested
            && thread.status == ThreadStatus::Idle
            && !self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some())
            && !thread.queued_messages.is_empty()
            && !self.git_jobs.contains_key(thread_id)
            && let Err(err) = self.dispatch_next_queued(thread_id)
        {
            self.emit_failed(Some(thread_id), err, None);
        }
    }

    pub(super) fn fail_active_turn(
        &mut self,
        thread_id: &str,
        mut removed: Option<LiveSession>,
        code: Failure,
        detail: Option<&str>,
        usage: Option<ThreadUsage>,
    ) {
        self.cancel_pending_waits_for_thread(thread_id, code, "Parent turn failed.");
        let extracted = if let Some(ref mut live) = removed {
            Some(extract_live_cleanup(live, false))
        } else {
            self.sessions
                .get_mut(thread_id)
                .map(|live| extract_live_cleanup(live, true))
        };

        let (turn, total_active_secs, remainder_secs, recorded_so_far) =
            if let Some((turn, msg, reason, pending, tool_ids, total_secs, rem_secs, rec)) =
                extracted
            {
                self.close_streaming_item(msg.as_deref());
                self.close_streaming_item(reason.as_deref());
                self.withdraw_pending_items(pending.values().map(|p| p.item_id.as_str()));
                self.fail_running_tool_items(tool_ids.iter().map(String::as_str));
                (turn, total_secs, rem_secs, rec)
            } else {
                (0, 0, 0, ThreadUsage::default())
            };

        let Ok(mut thread) = self.store.thread(thread_id) else {
            return;
        };
        let turn = if turn > 0 { turn } else { thread.active_turn };
        let (delta_for_thread, _) =
            reconcile_turn_usage(usage, &recorded_so_far, total_active_secs, remainder_secs);
        thread.usage.add(&delta_for_thread);

        if let Some(dim) = self.evaluate_budget_state(&mut thread) {
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
        } else {
            thread.status = ThreadStatus::Idle;
        }
        let Ok(now) = self.store.now() else {
            return;
        };
        thread.updated_at = now.clone();
        let safe_detail = detail
            .map(|d| sanitize_line(&self.redactor, d, MAX_SUMMARY_CHARS))
            .filter(|d| !d.is_empty());
        let err_item = self.store.next_thread_seq(thread_id).ok().and_then(|seq| {
            self.store.new_id("ti").ok().map(|id| ThreadItem {
                id,
                thread_id: thread_id.to_owned(),
                turn,
                seq,
                created_at: now,
                kind: ThreadItemKind::Error {
                    code: code.to_owned(),
                    detail: safe_detail,
                },
            })
        });
        let _ = self.store.atomic(|store| {
            store.save_thread(&thread)?;
            if let Some(item) = &err_item {
                store.save_thread_item(item)?;
            }
            Ok(())
        });
        self.paused_queues.insert(thread_id.to_owned());
        self.emit_changed(thread_id);
    }

    pub(super) fn enforce_budget_exceeded(&mut self, thread_id: &str, dim: BudgetDimension) {
        self.stop_all_subagents_for_thread(thread_id, true);
        let mut remainder_secs = 0u64;
        if let Some(mut live) = self.sessions.remove(thread_id) {
            let (_, rem) = live.take_uncharged_secs();
            remainder_secs = rem;
            let _ = live.session.interrupt();
            live.deny_pending_and_shutdown("budget_exceeded");
            self.close_streaming_item(live.streaming_message_id.as_deref());
            self.close_streaming_item(live.streaming_reasoning_id.as_deref());
            self.withdraw_pending_items(
                live.pending_approvals.values().map(|p| p.item_id.as_str()),
            );
            self.fail_running_tool_items(live.tool_items.values().map(String::as_str));
        }
        if let Ok(mut thread) = self.store.thread(thread_id) {
            thread.usage.runtime_seconds =
                thread.usage.runtime_seconds.saturating_add(remainder_secs);
            thread.budget.exhausted = Some(dim);
            thread.status = ThreadStatus::BudgetExceeded;
            if let Ok(now) = self.store.now() {
                thread.updated_at = now;
            }
            let _ = self.store.save_thread(&thread);
        }
        self.emit_changed(thread_id);
    }

    pub(super) fn reconcile_interrupted(
        &mut self,
        thread_id: &str,
        mut removed: Option<LiveSession>,
        usage: Option<ThreadUsage>,
    ) {
        self.cancel_pending_waits_for_thread(thread_id, "interrupted", "Parent turn interrupted.");
        let remainder_secs = removed
            .as_mut()
            .map_or(0, |live| live.take_uncharged_secs().1);
        if let Ok(mut thread) = self.store.thread(thread_id) {
            if let Some(mut u) = usage {
                u.turns = 0;
                u.runtime_seconds = 0;
                thread.usage.add(&u);
            }
            thread.usage.runtime_seconds =
                thread.usage.runtime_seconds.saturating_add(remainder_secs);
            let Ok(now) = self.store.now() else {
                return;
            };
            let (mut items, _) = self
                .store
                .thread_items_lenient(thread_id)
                .unwrap_or_default();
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
                    ThreadItemKind::ToolCall { state, .. } if *state == ToolItemState::Running => {
                        *state = ToolItemState::Failed;
                        dirty = true;
                    }
                    ThreadItemKind::Approval {
                        status,
                        decided_at,
                        subagent_id,
                        ..
                    } if *status == ThreadApprovalStatus::Pending && subagent_id.is_none() => {
                        *status = ThreadApprovalStatus::Withdrawn;
                        *decided_at = Some(now.clone());
                        dirty = true;
                    }
                    _ => {}
                }
                if dirty {
                    let _ = self.store.save_thread_item(item);
                }
            }
            thread.status = ThreadStatus::Interrupted;
            thread.updated_at = now;
            let _ = self.store.save_thread(&thread);
            self.emit_changed(thread_id);
        }
    }

    pub(super) fn close_streaming_item(&self, item_id: Option<&str>) {
        let Some(id) = item_id else {
            return;
        };
        if let Ok(mut item) = self.store.get::<ThreadItem>(crate::store::THREAD_ITEM, id) {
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
                let _ = self.store.save_thread_item(&item);
            }
        }
    }

    pub(super) fn withdraw_pending_items<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        let Ok(now) = self.store.now() else {
            return;
        };
        for id in ids {
            if let Ok(mut item) = self.store.get::<ThreadItem>(crate::store::THREAD_ITEM, id)
                && let ThreadItemKind::Approval {
                    status, decided_at, ..
                } = &mut item.kind
                && *status == ThreadApprovalStatus::Pending
            {
                *status = ThreadApprovalStatus::Withdrawn;
                *decided_at = Some(now.clone());
                let _ = self.store.save_thread_item(&item);
            }
        }
    }

    fn fail_running_tool_items<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        for id in ids {
            if let Ok(mut item) = self.store.get::<ThreadItem>(crate::store::THREAD_ITEM, id)
                && let ThreadItemKind::ToolCall { state, .. } = &mut item.kind
                && *state == ToolItemState::Running
            {
                *state = ToolItemState::Failed;
                let _ = self.store.save_thread_item(&item);
            }
        }
    }

    pub(super) fn tick(&mut self) {
        let now = Instant::now();
        let idle_timeout = self.limits().idle_timeout;
        let mut timed_out_interrupts = Vec::new();
        let mut timed_out_idle = Vec::new();
        let mut budget_runtime_exceeded = Vec::new();

        for (thread_id, live) in &mut self.sessions {
            if let Some(requested) = live.interrupt_requested
                && now.duration_since(requested) >= self.interrupt_grace
            {
                timed_out_interrupts.push(thread_id.clone());
                continue;
            }
            if live.active_turn.is_none()
                && let Some(since) = live.idle_since
                && now.duration_since(since) >= idle_timeout
            {
                timed_out_idle.push(thread_id.clone());
                continue;
            }
            // Charge elapsed active runtime seconds ONLY while running (paused during approvals).
            if live.active_turn.is_some() && live.pending_approvals.is_empty() {
                let elapsed = live.total_active_secs();
                if elapsed > live.turn_charged_secs {
                    let delta = elapsed - live.turn_charged_secs;
                    live.turn_charged_secs = elapsed;
                    if let Ok(mut thread) = self.store.thread(thread_id) {
                        thread.usage.runtime_seconds =
                            thread.usage.runtime_seconds.saturating_add(delta);
                        let exceeded = if let Some(dim) = thread.budget.hard_exceeded(&thread.usage)
                        {
                            Some(dim)
                        } else if !thread.budget.warning_noticed
                            && let Some(dim) = thread.budget.warning_dimension(&thread.usage)
                        {
                            thread.budget.warning_noticed = true;
                            match thread.budget.on_threshold {
                                BudgetAction::Warn => None,
                                BudgetAction::PauseForApproval | BudgetAction::Stop => Some(dim),
                            }
                        } else {
                            None
                        };
                        let _ = self.store.save_thread(&thread);
                        if let Some(dim) = exceeded {
                            budget_runtime_exceeded.push((thread_id.clone(), dim));
                        }
                    }
                }
            }
        }

        for thread_id in timed_out_interrupts {
            self.stop_all_subagents_for_thread(&thread_id, true);
            let mut removed = self.sessions.remove(&thread_id);
            if let Some(ref mut dead) = removed {
                dead.deny_pending_and_shutdown("interrupt_timeout");
            }
            self.reconcile_interrupted(&thread_id, removed, None);
        }
        for thread_id in timed_out_idle {
            if let Some(mut live) = self.sessions.remove(&thread_id) {
                live.deny_pending_and_shutdown("idle_timeout");
            }
        }
        for (thread_id, dim) in budget_runtime_exceeded {
            self.enforce_budget_exceeded(&thread_id, dim);
        }
        self.tick_subagents();
    }

    pub(super) fn shutdown_all(&mut self) {
        self.shutdown_all_subagents();
        let sessions: Vec<(String, LiveSession)> = self.sessions.drain().collect();
        for (_, mut live) in sessions {
            live.deny_pending_and_shutdown("shutdown");
        }
        let jobs: Vec<_> = self.git_jobs.drain().collect();
        for (thread_id, (item_id, handle)) in jobs {
            let result = handle.join().unwrap_or(Err("invalid_state"));
            self.finish_git_job(&thread_id, &item_id, result);
        }
        let _ = self.store.interrupt_threads();
    }
}

type LiveCleanup = (
    u32,
    Option<String>,
    Option<String>,
    HashMap<String, PendingApproval>,
    Vec<String>,
    u64,
    u64,
    ThreadUsage,
);

fn extract_live_cleanup(live: &mut LiveSession, keep_idle: bool) -> LiveCleanup {
    let turn = live.active_turn.take().unwrap_or(0);
    let prev_msg = live.streaming_message_id.take();
    let prev_reason = live.streaming_reasoning_id.take();
    live.message_redactor = StreamRedactor::default();
    live.reasoning_redactor = StreamRedactor::default();
    let pending = std::mem::take(&mut live.pending_approvals);
    let tool_ids: Vec<String> = live.tool_items.drain().map(|(_, v)| v).collect();
    let (total_secs, rem_secs) = live.take_uncharged_secs();
    let recorded = std::mem::take(&mut live.turn_usage_recorded);
    live.interrupt_requested = None;
    live.seen_request_ids.clear();
    if keep_idle {
        live.idle_since = Some(Instant::now());
    }
    (
        turn,
        prev_msg,
        prev_reason,
        pending,
        tool_ids,
        total_secs,
        rem_secs,
        recorded,
    )
}

/// Computes `(delta_to_add_to_thread, total_turn_summary)` without double-counting tokens/cost
/// already recorded via `UsageUpdated`, and without losing or doubling supervisor-measured runtime.
pub(super) fn reconcile_turn_usage(
    final_report: Option<ThreadUsage>,
    recorded_so_far: &ThreadUsage,
    total_active_secs: u64,
    remainder_secs: u64,
) -> (ThreadUsage, ThreadUsage) {
    let reported = final_report.unwrap_or_default();
    let rep_total_tokens = if reported.total_tokens > 0 {
        reported.total_tokens
    } else {
        reported.input_tokens.saturating_add(reported.output_tokens)
    };

    // If the client reported a final turn total, charge only the positive delta above what
    // `UsageUpdated` already recorded for this turn (preventing double-counting).
    let delta_in = reported
        .input_tokens
        .saturating_sub(recorded_so_far.input_tokens);
    let delta_out = reported
        .output_tokens
        .saturating_sub(recorded_so_far.output_tokens);
    let delta_tokens = rep_total_tokens.saturating_sub(recorded_so_far.total_tokens);
    let delta_cost = match (
        reported.cost_usd.filter(|c| c.is_finite() && *c >= 0.0),
        recorded_so_far.cost_usd,
    ) {
        (Some(rep), Some(rec)) => {
            let diff = rep - rec;
            (diff > 0.0).then_some(diff)
        }
        (Some(rep), None) => Some(rep),
        (None, _) => None,
    };

    // Runtime: prefer supervisor's measured active seconds; fall back to client report only if
    // the supervisor measured 0 (e.g. instant fake turns in tests).
    let summary_runtime = if total_active_secs > 0 {
        total_active_secs
    } else {
        reported.runtime_seconds
    };
    let delta_runtime = if total_active_secs > 0 {
        remainder_secs
    } else {
        reported.runtime_seconds
    };

    let delta_for_thread = ThreadUsage {
        turns: 0,
        input_tokens: delta_in,
        output_tokens: delta_out,
        total_tokens: delta_tokens,
        cost_usd: delta_cost,
        runtime_seconds: delta_runtime,
    };
    let summary_usage = ThreadUsage {
        turns: 0,
        input_tokens: recorded_so_far.input_tokens.saturating_add(delta_in),
        output_tokens: recorded_so_far.output_tokens.saturating_add(delta_out),
        total_tokens: recorded_so_far.total_tokens.saturating_add(delta_tokens),
        cost_usd: match (recorded_so_far.cost_usd, delta_cost) {
            (Some(a), Some(b)) => Some(a + b),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        },
        runtime_seconds: summary_runtime,
    };
    (delta_for_thread, summary_usage)
}

pub(super) fn sanitize_action(
    redactor: &Redactor,
    action: &ThreadApprovalAction,
) -> ThreadApprovalAction {
    match action {
        ThreadApprovalAction::WriteFile { path } => ThreadApprovalAction::WriteFile {
            path: sanitize_line(redactor, path, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::DeleteFile { path } => ThreadApprovalAction::DeleteFile {
            path: sanitize_line(redactor, path, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::ExecCommand { command } => ThreadApprovalAction::ExecCommand {
            command: sanitize_line(redactor, command, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::NetworkAccess { host } => ThreadApprovalAction::NetworkAccess {
            host: sanitize_line(redactor, host, MAX_SUMMARY_CHARS),
        },
        ThreadApprovalAction::ToolCall { tool, summary } => ThreadApprovalAction::ToolCall {
            tool: sanitize_line(redactor, tool, MAX_NAME_CHARS),
            summary: sanitize_line(redactor, summary, MAX_SUMMARY_CHARS),
        },
    }
}
