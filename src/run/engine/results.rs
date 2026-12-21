//! What finished jobs do to a run: outcomes, approvals, budget and stopping.

use super::*;

impl Engine {
    // ---- Results ---------------------------------------------------------------

    /// An agent that was told to stop, in a run that has since ended, still spent what it spent.
    pub(super) fn charge_late(&self, run_id: &str, outcome: &Outcome) -> Result<()> {
        if spent(outcome) == (0.0, 0) {
            return Ok(());
        }
        self.store.atomic(|store| {
            let mut run = store.run(run_id)?;
            charge(&mut run, outcome);
            store.save_run(&run)
        })?;
        let _ = self.notices.send(Notice::Changed(run_id.to_owned()));
        Ok(())
    }

    pub(super) fn keep_on_shutdown(&self, done: &Finished) -> Result<()> {
        self.store.atomic(|store| {
            let mut run = store.run(&done.run_id)?;
            charge(&mut run, &done.outcome);
            store.save_run(&run)
        })
    }

    pub(super) fn apply_outcome(&mut self, run: &mut Run, done: Finished) -> Result<()> {
        let Some(i) = run.node_index(&done.node_id) else {
            return Ok(());
        };
        let state = &run.nodes[i];
        if state.round != done.round
            || !matches!(
                state.status,
                NodeStatus::Running | NodeStatus::AwaitingAnswer
            )
        {
            return Ok(());
        }
        let index = done.instance as usize;
        match done.outcome {
            Outcome::Agent(Ok(result)) if result.question.is_some() => {
                let max_questions = max_questions(run, &done.node_id);
                let state = &mut run.nodes[i];
                let instance = &mut state.agent_instances[index];
                if !questions_available(max_questions, instance) {
                    return self.finish_instance(run, i, index, Some("invalid_report"));
                }
                add_usage(instance, result.usage, result.cost_usd);
                instance.status = InstanceStatus::AwaitingAnswer;
                instance.question = result.question;
                instance.question_id = done.dispatch;
                instance.checkpoint = result.checkpoint;
                instance.asked = instance.asked.saturating_add(1);
                state.status = NodeStatus::AwaitingAnswer;
                return self.event(
                    run,
                    Actor::Agent,
                    EventKind::QuestionAsked,
                    Some(&done.node_id),
                    Some(&(done.instance + 1).to_string()),
                );
            }
            Outcome::Agent(Ok(result)) => {
                let state = &mut run.nodes[i];
                add_usage(
                    &mut state.agent_instances[index],
                    result.usage,
                    result.cost_usd,
                );
                // One reviewer asking for changes is enough to ask for them.
                if result.verdict == Some(Verdict::ChangesRequested) || state.verdict.is_none() {
                    state.verdict = result.verdict.or(state.verdict);
                }
                if let Some(report_text) = result.report.as_deref() {
                    self.record_agent_outputs(run, i, report_text);
                }
                run.nodes[i].reports.extend(result.report);
                let has_pending_files = !result.file_changes.is_empty()
                    || run.file_changes.iter().any(|c| {
                        c.node_id == done.node_id
                            && matches!(
                                c.status,
                                FileWriteStatus::Conflict | FileWriteStatus::AwaitingReview
                            )
                    });
                if has_pending_files {
                    let node_id = done.node_id.clone();
                    let pending = result.file_changes;
                    let all_finished = run.nodes[i].finished + 1 >= run.nodes[i].instances;
                    if self.record_file_changes(run, i, &node_id, pending, all_finished)? {
                        let state = &mut run.nodes[i];
                        if let Some(inst) = state.agent_instances.get_mut(index) {
                            inst.status = InstanceStatus::Finished;
                        }
                        state.finished += 1;
                        return Ok(());
                    }
                }
                return self.finish_instance(run, i, index, None);
            }
            Outcome::Agent(Err(failure)) => {
                let instance = &mut run.nodes[i].agent_instances[index];
                add_usage(instance, failure.usage, failure.cost_usd);
                if failure.code == LIMIT {
                    instance.checkpoint = failure.checkpoint;
                }
                return self.finish_instance(run, i, index, Some(failure.code));
            }
            Outcome::Tests(Ok(result)) if result.passed => {
                run.nodes[i].outputs.insert(
                    "passed".into(),
                    TypedValue::new(
                        ValueType::Boolean,
                        serde_json::Value::Bool(true),
                        Taint::Trusted,
                    ),
                );
                if let Some(ref r) = result.report {
                    run.nodes[i].outputs.insert(
                        "report".into(),
                        TypedValue::new(
                            ValueType::Text,
                            serde_json::Value::String(r.clone()),
                            Taint::UntrustedExternal,
                        ),
                    );
                }
                run.nodes[i].reports.extend(result.report);
                run.nodes[i].finished += 1;
            }
            Outcome::Tests(Ok(result)) => {
                run.nodes[i].outputs.insert(
                    "passed".into(),
                    TypedValue::new(
                        ValueType::Boolean,
                        serde_json::Value::Bool(false),
                        Taint::Trusted,
                    ),
                );
                if let Some(ref r) = result.report {
                    run.nodes[i].outputs.insert(
                        "report".into(),
                        TypedValue::new(
                            ValueType::Text,
                            serde_json::Value::String(r.clone()),
                            Taint::UntrustedExternal,
                        ),
                    );
                }
                run.nodes[i].reports.extend(result.report);
                if has_downstream_checks_condition(run, &done.node_id) {
                    run.nodes[i].finished += 1;
                } else {
                    // A failing test is deterministic: never retried.
                    self.event(
                        run,
                        Actor::Agent,
                        EventKind::NodeFailed,
                        Some(&done.node_id),
                        Some("tests_failed"),
                    )?;
                    return self.block(run, i, "tests_failed");
                }
            }
            // The tests could not run at all (a timeout, a crash). That is the
            // runtime failing, not the tests, so the node's failure action applies.
            Outcome::Tests(Err(code))
            | Outcome::Integration(Err(code))
            | Outcome::Remote(Err(code))
            | Outcome::Push(Err(code))
            | Outcome::PullRequest(Err(code))
            | Outcome::CiWait(Err(code))
            | Outcome::Merge(Err(code)) => {
                let state = &mut run.nodes[i];
                state.failure = Some(code.to_owned());
                state.finished += 1;
            }
            Outcome::Action(result) => {
                return self.finish_action(run, i, &done.node_id, result);
            }
            Outcome::Integration(Ok(drift)) => {
                if drift {
                    self.drift(run, &done.node_id, "integration")?;
                }
                run.run_branch_created = true;
                run.nodes[i].finished += 1;
            }
            Outcome::Remote(Ok(remote)) => return self.after_remote(run, i, remote),
            Outcome::Push(Ok(pr_exists)) => {
                let node_id = done.node_id.clone();
                self.event(
                    run,
                    Actor::System,
                    EventKind::BranchPushed,
                    Some(&node_id),
                    None,
                )?;
                let config = flow_node(run, i)?.config;
                if pr_exists {
                    self.event(
                        run,
                        Actor::System,
                        EventKind::Reconciled,
                        Some(&node_id),
                        Some("pull_request"),
                    )?;
                    match config.sc_action {
                        SourceControlAction::PublishPr => {
                            run.nodes[i].finished += 1;
                        }
                        SourceControlAction::Full if !config.merge_pr => {
                            run.nodes[i].finished += 1;
                        }
                        SourceControlAction::Full | SourceControlAction::WaitCiAndMerge => {
                            return self.proceed_to_ci_or_merge(run, i);
                        }
                    }
                } else {
                    // The pull request is its own action with its own approval.
                    return self.ask(run, i, ApprovalAction::OpenPullRequest);
                }
            }
            Outcome::PullRequest(Ok(())) => {
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::PullRequestOpened, node, None)?;
                let config = flow_node(run, i)?.config;
                if config.sc_action == SourceControlAction::Full && config.merge_pr {
                    return self.proceed_to_ci_or_merge(run, i);
                }
                run.nodes[i].finished += 1;
            }
            Outcome::CiWait(Ok(PrChecksStatus::Passed)) => {
                run.nodes[i].ci_passed = Some(true);
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::CiPassed, node, None)?;
                return self.ask(run, i, ApprovalAction::MergePullRequest);
            }
            Outcome::CiWait(Ok(PrChecksStatus::Failed { summary })) => {
                run.nodes[i].ci_passed = Some(false);
                run.nodes[i].reports.push(summary);
                let node_id = done.node_id.clone();
                self.event(
                    run,
                    Actor::System,
                    EventKind::CiFailed,
                    Some(&node_id),
                    None,
                )?;
                if has_downstream_checks_condition(run, &node_id) {
                    run.nodes[i].finished += 1;
                } else if run.flow.rework_edges.iter().any(|e| e.from == node_id) {
                    return self.rework(run, i);
                } else {
                    return self.block(run, i, "ci_failed");
                }
            }
            Outcome::CiWait(Ok(PrChecksStatus::Pending)) => {
                let state = &mut run.nodes[i];
                state.failure = Some("ci_timeout".to_owned());
                state.finished += 1;
            }
            Outcome::Merge(Ok(())) => {
                if run.nodes[i].ci_passed.is_none() {
                    run.nodes[i].ci_passed = Some(true);
                }
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::PullRequestMerged, node, None)?;
                return self.after_merge_or_sync(run, i);
            }
            Outcome::BaseSync(Ok(outcome)) => {
                let node = Some(done.node_id.as_str());
                match outcome {
                    SyncOutcome::Updated => {
                        self.event(
                            run,
                            Actor::System,
                            EventKind::BaseBranchSynced,
                            node,
                            Some("updated"),
                        )?;
                    }
                    SyncOutcome::AlreadyUpToDate => {
                        self.event(
                            run,
                            Actor::System,
                            EventKind::BaseBranchSynced,
                            node,
                            Some("up_to_date"),
                        )?;
                    }
                    SyncOutcome::SkippedDirty => {
                        self.event(
                            run,
                            Actor::System,
                            EventKind::Warning,
                            node,
                            Some("base_sync_skipped_dirty"),
                        )?;
                    }
                    SyncOutcome::SkippedDiverged => {
                        self.event(
                            run,
                            Actor::System,
                            EventKind::Warning,
                            node,
                            Some("base_sync_diverged"),
                        )?;
                    }
                    SyncOutcome::SkippedDetached => {
                        self.event(
                            run,
                            Actor::System,
                            EventKind::Warning,
                            node,
                            Some("base_sync_detached"),
                        )?;
                    }
                }
                run.nodes[i].finished += 1;
            }
            Outcome::BaseSync(Err(code)) => {
                // The PR is already merged on the remote; never fail the node over local sync.
                let node = Some(done.node_id.as_str());
                self.event(run, Actor::System, EventKind::Warning, node, Some(code))?;
                run.nodes[i].finished += 1;
            }
        }
        // The node ends when its last instance does, so retries rerun it whole.
        if run.nodes[i].finished < run.nodes[i].instances {
            return Ok(());
        }
        if run.nodes[i].failure.is_some() {
            self.node_failed(run, i)
        } else {
            self.node_succeeded(run, i)
        }
    }

    pub(super) fn finish_instance(
        &mut self,
        run: &mut Run,
        i: usize,
        index: usize,
        failure: Option<Failure>,
    ) -> Result<()> {
        let state = &mut run.nodes[i];
        let instance = &mut state.agent_instances[index];
        instance.status = InstanceStatus::Finished;
        instance.stopped_at_limit = failure == Some(LIMIT);
        if !instance.stopped_at_limit {
            instance.checkpoint = None;
        }
        if let Some(failure) = failure {
            // The first failure names the node's, but any other outranks a limit stop:
            // extending the limit would leave that one behind.
            if matches!(state.failure.as_deref(), None | Some(LIMIT)) {
                state.failure = Some(failure.to_owned());
            }
        }
        state.finished += 1;
        state.status = state.agent_status();
        if state.finished < state.instances {
            Ok(())
        } else if state.failure.is_some() {
            self.node_failed(run, i)
        } else {
            self.node_succeeded(run, i)
        }
    }

    fn node_succeeded(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let node = flow_node(run, i)?;
        if node.kind == NodeKind::Condition {
            return match dynamic::condition_agent_choice(run, &node) {
                Ok(choice) => self.apply_condition_choice(run, i, &node, choice, Actor::Agent),
                Err(code) => self.block(run, i, code),
            };
        }
        if run.nodes[i].verdict == Some(Verdict::ChangesRequested)
            && !has_downstream_review_condition(run, &run.nodes[i].node_id)
        {
            return self.rework(run, i);
        }
        run.nodes[i].status = NodeStatus::Succeeded;
        let id = run.nodes[i].node_id.clone();
        // A later start of a revised step builds on this result, not on the one sent back.
        let reports = run.nodes[i].reports.clone();
        if let Some(revision) = run.plan_revisions.iter_mut().rfind(|r| r.target == id) {
            revision.previous_reports = reports;
        }
        let by = node_actor(run, i);
        self.event(run, by, EventKind::NodeSucceeded, Some(&id), None)
    }

    /// Applies the matched branch of a `Condition` node: either loops back to an ancestor
    /// (respecting `branch.max_loops` via `run.condition_loops`) or marks the Condition
    /// `Succeeded` so its chosen forward target activates while other branches are skipped.
    pub(super) fn apply_condition_choice(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
        choice: String,
        actor: Actor,
    ) -> Result<()> {
        let Some(branch) = node
            .config
            .condition
            .branches
            .iter()
            .find(|b| b.when == choice)
            .cloned()
        else {
            return self.block(run, i, "invalid_decision");
        };
        run.nodes[i].decision = Some(NodeDecision {
            choice: branch.when.clone(),
            count: None,
        });
        let is_ancestor = !branch.target.is_empty()
            && upstream(&run.flow.nodes, &node.id)
                .iter()
                .any(|n| n.id != node.id && n.id == branch.target);
        if is_ancestor {
            let key = format!("{}->{}", node.id, branch.target);
            let max = branch.max_loops.unwrap_or(1);
            let used = run.condition_loops.get(&key).copied().unwrap_or(0);
            if used >= max {
                return self.block(run, i, "rework_exhausted");
            }
            let loop_number = used + 1;
            run.condition_loops.insert(key, loop_number);
            let findings = condition_rework_feedback(run, node);
            run.rework_notes.push(ReworkNote {
                from: node.id.clone(),
                to: branch.target.clone(),
                loop_number,
                findings,
            });
            let extra = run.rework_notes.len().saturating_sub(MAX_REWORK_NOTES);
            run.rework_notes.drain(..extra);
            for node_id in downstream(&run.flow.nodes, &branch.target) {
                if let Some(j) = run.node_index(&node_id) {
                    self.cancel_flights(&run.id, Some(&node_id));
                    self.withdraw_approvals(run, Some(&node_id))?;
                    run.nodes[j].reset();
                }
            }
            let loops = loop_number.to_string();
            return self.event(
                run,
                Actor::System,
                EventKind::Rework,
                Some(&branch.target),
                Some(&loops),
            );
        }
        run.nodes[i].status = NodeStatus::Succeeded;
        self.event(run, actor, EventKind::NodeSucceeded, Some(&node.id), None)
    }

    /// The project's `HEAD` is not the base commit. Recorded, never fixed: the
    /// run works from the base commit and does not rebase.
    fn drift(&mut self, run: &Run, node_id: &str, at: &str) -> Result<()> {
        self.event(
            run,
            Actor::System,
            EventKind::Drift,
            Some(node_id),
            Some(at),
        )
    }

    /// What the source control step found on the remote decides what it asks.
    fn after_remote(&mut self, run: &mut Run, i: usize, remote: Remote) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let config = flow_node(run, i)?.config;
        if remote.drift {
            self.drift(run, &id, "push")?;
        }
        match config.sc_action {
            SourceControlAction::PublishPr => {
                for (done, what) in [
                    (remote.pushed, "push"),
                    (remote.pull_request, "pull_request"),
                ] {
                    if done {
                        let kind = EventKind::Reconciled;
                        self.event(run, Actor::System, kind, Some(&id), Some(what))?;
                    }
                }
                if !remote.pushed {
                    self.ask(run, i, ApprovalAction::Push)
                } else if !remote.pull_request {
                    self.ask(run, i, ApprovalAction::OpenPullRequest)
                } else {
                    run.nodes[i].finished += 1;
                    self.node_succeeded(run, i)
                }
            }
            SourceControlAction::WaitCiAndMerge => {
                if remote.merged {
                    self.event(
                        run,
                        Actor::System,
                        EventKind::Reconciled,
                        Some(&id),
                        Some("merge"),
                    )?;
                    if run.nodes[i].ci_passed.is_none() {
                        run.nodes[i].ci_passed = Some(true);
                    }
                    self.after_merge_or_sync(run, i)
                } else {
                    self.proceed_to_ci_or_merge(run, i)
                }
            }
            SourceControlAction::Full => {
                for (done, what) in [
                    (remote.pushed, "push"),
                    (remote.pull_request, "pull_request"),
                    (remote.merged, "merge"),
                ] {
                    if done {
                        let kind = EventKind::Reconciled;
                        self.event(run, Actor::System, kind, Some(&id), Some(what))?;
                    }
                }
                if !remote.pushed {
                    self.ask(run, i, ApprovalAction::Push)
                } else if !remote.pull_request {
                    self.ask(run, i, ApprovalAction::OpenPullRequest)
                } else if !remote.merged && config.merge_pr {
                    self.proceed_to_ci_or_merge(run, i)
                } else if remote.merged {
                    if config.wait_for_ci && run.nodes[i].ci_passed.is_none() {
                        run.nodes[i].ci_passed = Some(true);
                    }
                    self.after_merge_or_sync(run, i)
                } else {
                    run.nodes[i].finished += 1;
                    self.node_succeeded(run, i)
                }
            }
        }
    }

    fn proceed_to_ci_or_merge(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let config = flow_node(run, i)?.config;
        if config.wait_for_ci {
            let id = run.nodes[i].node_id.clone();
            self.event(run, Actor::System, EventKind::CiWaiting, Some(&id), None)?;
            self.start_ci_wait(run, i)
        } else {
            self.ask(run, i, ApprovalAction::MergePullRequest)
        }
    }

    fn start_ci_wait(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let node = flow_node(run, i)?;
        let poll_seconds = node.config.ci_poll_seconds.min(3600);
        let timeout_minutes = node.config.ci_timeout_minutes.clamp(1, 24 * 60);
        let timeout_seconds = u64::from(timeout_minutes) * 60;
        run.nodes[i].status = NodeStatus::Running;
        let round = run.nodes[i].round;
        let launch = Launch::CiWait {
            branch: run.branch.clone(),
            poll_seconds,
            timeout_seconds,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            Some(timeout_minutes.saturating_mul(60)),
            cancel,
        );
        self.stage(flight, launch);
        Ok(())
    }

    fn after_merge_or_sync(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let node = flow_node(run, i)?;
        if node.config.update_base_branch && !run.base_branch.is_empty() {
            run.nodes[i].status = NodeStatus::Running;
            let round = run.nodes[i].round;
            let launch = Launch::BaseSync {
                base_branch: run.base_branch.clone(),
            };
            self.stage_single(run, &node, round, launch);
            Ok(())
        } else {
            run.nodes[i].finished += 1;
            self.node_succeeded(run, i)
        }
    }

    /// Waits for the operator before an external effect, in every mode, unless the step
    /// is set to go ahead on its own.
    fn ask(&mut self, run: &mut Run, i: usize, action: ApprovalAction) -> Result<()> {
        let config = flow_node(run, i)?.config;
        if config.skip_approval {
            return self.start_effect(run, i, action);
        }
        self.request_node_approval(run, i, action, config.expiry_hours)
    }

    /// Does just the one effect: a push, a pull request or its merge.
    fn start_effect(&mut self, run: &mut Run, i: usize, action: ApprovalAction) -> Result<()> {
        let node = flow_node(run, i)?;
        let launch = match action {
            ApprovalAction::Push => Launch::Push {
                branch: run.branch.clone(),
                force: node.config.force_push,
            },
            ApprovalAction::MergePullRequest => Launch::Merge {
                branch: run.branch.clone(),
                method: node.config.merge_method,
            },
            _ => {
                let description: String = run
                    .task
                    .as_ref()
                    .map(|t| t.description.chars().take(4000).collect())
                    .unwrap_or_default();
                Launch::PullRequest {
                    branch: run.branch.clone(),
                    base: run.base_branch.clone(),
                    title: run.display_title(),
                    body: format!("{description}\n\nSAIO run {}", run.id),
                }
            }
        };
        run.nodes[i].status = NodeStatus::Running;
        let round = run.nodes[i].round;
        self.stage_single(run, &node, round, launch);
        Ok(())
    }

    fn node_failed(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let code = run.nodes[i].failure.clone().unwrap_or_default();
        let by = node_actor(run, i);
        self.event(run, by, EventKind::NodeFailed, Some(&id), Some(&code))?;
        let on_failure = flow_node(run, i)?.on_failure;
        // A failure that the same start would only repeat is not tried again.
        if on_failure.action == FailureAction::Retry
            && run.nodes[i].attempts < on_failure.max_retries
            && !DETERMINISTIC.contains(&code.as_str())
        {
            let attempts = run.nodes[i].attempts + 1;
            run.nodes[i].reset_for_retry();
            run.nodes[i].attempts = attempts;
            self.event(
                run,
                Actor::System,
                EventKind::NodeRetried,
                Some(&id),
                Some(&attempts.to_string()),
            )
        } else {
            self.block(run, i, &code)
        }
    }

    pub(super) fn block(&mut self, run: &mut Run, i: usize, code: &str) -> Result<()> {
        run.nodes[i].status = NodeStatus::Blocked;
        run.nodes[i].failure = Some(code.to_owned());
        let id = run.nodes[i].node_id.clone();
        self.event(
            run,
            Actor::System,
            EventKind::NodeBlocked,
            Some(&id),
            Some(code),
        )
    }

    /// A reviewer asked for changes: send the run back along one of the node's
    /// rework edges that has loops left. Each loop starts its nodes fresh.
    fn rework(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let from_here: Vec<usize> = (0..run.flow.rework_edges.len())
            .filter(|&e| run.flow.rework_edges[e].from == id)
            .collect();
        if from_here.is_empty() {
            return self.block(run, i, "changes_requested");
        }
        let Some(&e) = from_here
            .iter()
            .find(|&&e| run.rework_loops[e] < run.flow.rework_edges[e].max_loops)
        else {
            return self.block(run, i, "rework_exhausted");
        };
        let edge = run.flow.rework_edges[e].clone();
        run.rework_loops[e] += 1;
        // What the reviewer (or CI) asked for outlives the reset that follows, for the prompts
        // of the nodes that run again.
        let is_sc = flow_node(run, i)?.kind == NodeKind::SourceControl;
        let findings = if is_sc {
            ci_failure_text(&run.nodes[i].reports)
        } else {
            findings_text(&run.nodes[i].reports)
        };
        run.rework_notes.push(ReworkNote {
            from: id.clone(),
            to: edge.to.clone(),
            loop_number: run.rework_loops[e],
            findings,
        });
        let extra = run.rework_notes.len().saturating_sub(MAX_REWORK_NOTES);
        run.rework_notes.drain(..extra);
        for node_id in downstream(&run.flow.nodes, &edge.to) {
            if let Some(j) = run.node_index(&node_id) {
                self.cancel_flights(&run.id, Some(&node_id));
                self.withdraw_approvals(run, Some(&node_id))?;
                run.nodes[j].reset();
            }
        }
        let loops = run.rework_loops[e].to_string();
        self.event(
            run,
            Actor::System,
            EventKind::Rework,
            Some(&edge.to),
            Some(&loops),
        )
    }

    // ---- Approvals -------------------------------------------------------------

    pub(super) fn request_node_approval(
        &mut self,
        run: &mut Run,
        i: usize,
        action: ApprovalAction,
        expiry_hours: Option<u32>,
    ) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let approval = self.new_approval(run, Some(&id), action, expiry_hours)?;
        run.nodes[i].status = NodeStatus::AwaitingApproval;
        run.nodes[i].approval_id = Some(approval);
        Ok(())
    }

    fn new_approval(
        &mut self,
        run: &Run,
        node_id: Option<&str>,
        action: ApprovalAction,
        expiry_hours: Option<u32>,
    ) -> Result<String> {
        let approval = Approval {
            id: self.store.new_id("ap")?,
            run_id: run.id.clone(),
            node_id: node_id.map(str::to_owned),
            action,
            branch: matches!(
                action,
                ApprovalAction::Push
                    | ApprovalAction::OpenPullRequest
                    | ApprovalAction::MergePullRequest
            )
            .then(|| run.branch.clone()),
            status: ApprovalStatus::Pending,
            requested_at: self.store.now()?,
            expires_at: expiry_hours
                .map(|h| self.store.now_plus_hours(h))
                .transpose()?,
            decided_at: None,
            decided_by: None,
        };
        self.store.save_approval(&approval)?;
        self.event(
            run,
            Actor::System,
            EventKind::ApprovalRequested,
            node_id,
            Some(action.key()),
        )?;
        Ok(approval.id)
    }

    /// Applies a decision once, and its effect on the node or the run.
    pub(super) fn resolve(
        &mut self,
        run: &mut Run,
        mut approval: Approval,
        decision: Decision,
    ) -> Result<()> {
        let (status, kind, by) = match decision {
            Decision::Approved => (
                ApprovalStatus::Approved,
                EventKind::ApprovalApproved,
                Actor::Operator,
            ),
            Decision::Rejected => (
                ApprovalStatus::Rejected,
                EventKind::ApprovalRejected,
                Actor::Operator,
            ),
            Decision::Expired => (
                ApprovalStatus::Expired,
                EventKind::ApprovalExpired,
                Actor::System,
            ),
        };
        approval.status = status;
        approval.decided_at = Some(self.store.now()?);
        approval.decided_by = (by == Actor::Operator).then(actor);
        self.store.save_approval(&approval)?;
        self.event(run, by, kind, approval.node_id.as_deref(), None)?;

        let approved = decision == Decision::Approved;
        let reason = if approved {
            ""
        } else if decision == Decision::Expired {
            "approval_expired"
        } else {
            "approval_rejected"
        };
        if matches!(
            approval.action,
            ApprovalAction::ApplyFiles | ApprovalAction::ResolveFileConflict
        ) {
            let Some(i) = approval
                .node_id
                .as_deref()
                .and_then(|id| run.node_index(id))
            else {
                return Ok(());
            };
            let node_id = run.nodes[i].node_id.clone();
            run.nodes[i].approval_id = None;
            if !approved {
                crate::run::workspace::reject_file_writes(&node_id, &mut run.file_changes);
                self.event(
                    run,
                    Actor::Operator,
                    EventKind::FileRejected,
                    Some(&node_id),
                    None,
                )?;
                return self.block(run, i, reason);
            }
            let Some(root) = self.backend.project_root() else {
                return self.block(run, i, "worktree_failed");
            };
            let (applied, conflicts) = match crate::run::workspace::resolve_file_writes(
                root,
                &run.id,
                &node_id,
                &mut run.file_changes,
                None,
            ) {
                Ok(counts) => counts,
                Err(code) => return self.block(run, i, code),
            };
            if conflicts > 0 {
                self.event(
                    run,
                    Actor::System,
                    EventKind::FileConflict,
                    Some(&node_id),
                    Some(&conflicts.to_string()),
                )?;
                return self.request_node_approval(
                    run,
                    i,
                    ApprovalAction::ResolveFileConflict,
                    None,
                );
            }
            if applied > 0 {
                self.event(
                    run,
                    Actor::Operator,
                    EventKind::FileApplied,
                    Some(&node_id),
                    Some(&applied.to_string()),
                )?;
            }
            run.nodes[i].status = NodeStatus::Succeeded;
            return self.event(
                run,
                Actor::Operator,
                EventKind::NodeSucceeded,
                Some(&node_id),
                None,
            );
        }
        if approval.action == ApprovalAction::Budget {
            run.budget_approval = None;
            if !approved {
                self.stop_run(
                    run,
                    RunStatus::Failed,
                    Some("budget_stopped"),
                    Actor::System,
                )?;
            }
            return Ok(());
        }
        let Some(i) = approval
            .node_id
            .as_deref()
            .and_then(|id| run.node_index(id))
        else {
            return Ok(());
        };
        if run.nodes[i].approval_id.as_deref() != Some(approval.id.as_str()) {
            return Ok(()); // the node moved on without it
        }
        run.nodes[i].approval_id = None;
        if !approved {
            return self.block(run, i, reason);
        }
        match approval.action {
            ApprovalAction::Gate => {
                run.nodes[i].status = NodeStatus::Succeeded;
                let id = run.nodes[i].node_id.clone();
                self.event(
                    run,
                    Actor::Operator,
                    EventKind::NodeSucceeded,
                    Some(&id),
                    None,
                )
            }
            ApprovalAction::Push
            | ApprovalAction::OpenPullRequest
            | ApprovalAction::MergePullRequest => self.start_effect(run, i, approval.action),
            _ => {
                run.nodes[i].cleared = true;
                run.nodes[i].status = NodeStatus::Ready;
                Ok(())
            }
        }
    }

    pub(super) fn expire_approvals(&mut self, run: &mut Run) -> Result<()> {
        let (approvals, _) = self.store.approvals_lenient(&run.id)?;
        // A gate whose approval cannot be read can never be answered, and must not open.
        let lost = run
            .nodes
            .iter()
            .filter_map(|node| node.approval_id.as_ref())
            .chain(&run.budget_approval)
            .any(|id| approvals.iter().all(|a| &a.id != id));
        if lost {
            let cause = Some("approval_unreadable");
            return self.stop_run(run, RunStatus::Failed, cause, Actor::System);
        }
        let now = self.store.now()?;
        for approval in approvals {
            let due = approval.expires_at.as_ref().is_some_and(|at| *at <= now);
            if approval.status == ApprovalStatus::Pending && due {
                self.resolve(run, approval, Decision::Expired)?;
            }
        }
        Ok(())
    }

    pub(super) fn withdraw_approvals(&mut self, run: &Run, node_id: Option<&str>) -> Result<()> {
        // One that cannot be read cannot be decided either, so it is left as it is.
        for mut approval in self.store.approvals_lenient(&run.id)?.0 {
            let wanted = node_id.is_none() || approval.node_id.as_deref() == node_id;
            if approval.status == ApprovalStatus::Pending && wanted {
                approval.status = ApprovalStatus::Withdrawn;
                self.store.save_approval(&approval)?;
                self.event(
                    run,
                    Actor::System,
                    EventKind::ApprovalWithdrawn,
                    approval.node_id.as_deref(),
                    None,
                )?;
            }
        }
        Ok(())
    }

    // ---- Budget ----------------------------------------------------------------

    pub(super) fn check_budget(&mut self, run: &mut Run) -> Result<()> {
        // A run with nothing left to start has nothing left to spend on.
        if run.nodes.iter().all(|n| n.status.satisfies_dependents()) {
            return Ok(());
        }
        let budget = &run.budget;
        let totals = &run.totals;
        let share = |used: f64, limit: f64| if limit > 0.0 { used / limit } else { 1.0 };
        // The flow's own budget can only tighten the project's.
        let cost_limit = budget.max_cost_per_task.min(run.flow.settings.budget_usd);
        let cost = share(totals.cost_usd, cost_limit);
        let tokens = share(totals.tokens as f64, budget.max_total_tokens as f64);
        let time = share(
            totals.runtime_seconds as f64,
            f64::from(budget.max_runtime_minutes) * 60.0,
        );
        let runs = share(
            f64::from(totals.agent_runs),
            f64::from(budget.max_agent_runs),
        );
        // The run count is a limit on starting an agent, see `check_run_limit`.
        if cost >= 1.0 || tokens >= 1.0 || time >= 1.0 {
            return self.budget_exceeded(run);
        }
        let threshold = f64::from(budget.warning_threshold_percent) / 100.0;
        let reached = [cost, tokens, time, runs].iter().any(|r| *r >= threshold);
        if run.budget_noticed || !reached {
            return Ok(());
        }
        run.budget_noticed = true;
        let action = run.budget.on_threshold;
        self.event(run, Actor::System, EventKind::BudgetWarning, None, None)?;
        match action {
            BudgetAction::Warn => Ok(()),
            BudgetAction::Stop => self.stop_run(
                run,
                RunStatus::Failed,
                Some("budget_stopped"),
                Actor::System,
            ),
            BudgetAction::PauseForApproval => {
                run.budget_approval =
                    Some(self.new_approval(run, None, ApprovalAction::Budget, None)?);
                Ok(())
            }
        }
    }

    pub(super) fn budget_exceeded(&mut self, run: &mut Run) -> Result<()> {
        self.event(run, Actor::System, EventKind::BudgetExceeded, None, None)?;
        self.stop_run(
            run,
            RunStatus::Failed,
            Some("budget_exceeded"),
            Actor::System,
        )
    }

    // ---- Ending ----------------------------------------------------------------

    /// Ends a run as failed or cancelled. Running agents are stopped, open
    /// approvals withdrawn, and nodes that never finished are left out.
    pub(super) fn stop_run(
        &mut self,
        run: &mut Run,
        status: RunStatus,
        cause: Option<&str>,
        by: Actor,
    ) -> Result<()> {
        self.cancel_flights(&run.id, None);
        self.withdraw_approvals(run, None)?;
        run.debug.paused_at_node = None;
        run.debug.resume_node = None;
        for node in &mut run.nodes {
            node.status = match node.status {
                NodeStatus::Running if status == RunStatus::Failed => NodeStatus::Failed,
                NodeStatus::Pending
                | NodeStatus::Ready
                | NodeStatus::Running
                | NodeStatus::AwaitingApproval
                | NodeStatus::AwaitingAnswer => NodeStatus::Skipped,
                other => other,
            };
            node.approval_id = None;
        }
        run.budget_approval = None;
        run.status = status;
        run.cause = cause.map(str::to_owned);
        run.finished_at = Some(self.store.now()?);
        let kind = if status == RunStatus::Failed {
            EventKind::RunFailed
        } else {
            EventKind::RunCancelled
        };
        self.event(run, by, kind, None, cause)?;
        if status == RunStatus::Failed
            && let Some(task_id) = run.task_id()
        {
            let _ = self.store.set_task_status(task_id, TaskStatus::Blocked);
        }
        Ok(())
    }

    /// Tells the jobs to stop. They stay listed until they end, or the watchdog
    /// gives up on them, so the concurrency limit sees the processes that exist.
    pub(super) fn cancel_flights(&mut self, run_id: &str, node_id: Option<&str>) {
        let hit = |f: &Flight| f.run_id == run_id && node_id.is_none_or(|id| f.node_id == id);
        let deadline = self.backend.seconds() + WATCHDOG_GRACE_SECONDS;
        for flight in self.flights.iter_mut().filter(|f| hit(f)) {
            flight.cancel.store(true, Ordering::SeqCst);
            flight.stopping = true;
            flight.deadline = Some(deadline);
        }
        self.staged.retain(|s| !hit(&s.flight));
    }

    pub(super) fn event(
        &self,
        run: &Run,
        actor: Actor,
        kind: EventKind,
        node_id: Option<&str>,
        detail: Option<&str>,
    ) -> Result<()> {
        self.store.add_event(&run.id, actor, kind, node_id, detail)
    }
}
