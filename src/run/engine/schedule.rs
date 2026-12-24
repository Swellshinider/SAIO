//! Starting what is ready: advancing a run, its nodes and their launches.

use super::loops;
use super::*;

impl Engine {
    // ---- Scheduling ------------------------------------------------------------

    pub(super) fn advance(&mut self, run: &mut Run) -> Result<()> {
        if !live(run) {
            return Ok(());
        }
        self.expire_approvals(run)?;
        if !live(run) {
            return Ok(());
        }
        self.check_budget(run)?;
        while live(run) {
            let mut progressed = self.advance_loops(run)?;
            for i in 0..run.nodes.len() {
                if run.nodes[i].status == NodeStatus::Pending && self.can_start(run, i)? {
                    run.nodes[i].status = NodeStatus::Ready;
                    progressed = true;
                }
            }
            for i in 0..run.nodes.len() {
                if !live(run) {
                    break;
                }
                progressed |= match run.nodes[i].status {
                    NodeStatus::Ready => self.start_node(run, i)?,
                    NodeStatus::Running | NodeStatus::AwaitingAnswer
                        if !run.nodes[i].agent_instances.is_empty() =>
                    {
                        self.top_up(run, i)?
                    }
                    _ => false,
                };
            }
            if !progressed {
                break;
            }
        }
        self.check_run_limit(run)?;
        self.settle(run)
    }

    /// The run limit never stops an agent that is already running. It fails the
    /// run once nothing is running and an agent still waits for a run to spend.
    fn check_run_limit(&mut self, run: &mut Run) -> Result<()> {
        // An answered node is not held by the run limit: it continues a start already counted.
        let waiting = run.nodes.iter().any(|n| {
            n.status == NodeStatus::Ready
                || (n.status == NodeStatus::Running
                    && n.agent_instances
                        .iter()
                        .any(|a| a.status == InstanceStatus::Queued))
        });
        let pending_question = run
            .nodes
            .iter()
            .any(|n| n.status == NodeStatus::AwaitingAnswer);
        let idle = !self.jobs().any(|f| f.run_id == run.id);
        if live(run)
            && run.budget_approval.is_none()
            && run.agent_runs_exhausted()
            && idle
            && waiting
            && !pending_question
            // A join held by an open conflict waits for the operator, not for a run.
            && run.nodes.iter().all(|n| n.conflict.is_none())
        {
            return self.budget_exceeded(run);
        }
        Ok(())
    }

    /// Derives the run's status from its nodes and mirrors it on the task.
    fn settle(&mut self, run: &mut Run) -> Result<()> {
        if !live(run) {
            return Ok(());
        }
        let any = |status| run.nodes.iter().any(|n| n.status == status);
        let busy = self.jobs().any(|job| job.run_id == run.id && !job.stopping);
        let waiting = any(NodeStatus::Ready)
            || run.nodes.iter().any(|n| {
                n.status == NodeStatus::Running
                    && n.agent_instances
                        .iter()
                        .any(|a| a.status == InstanceStatus::Queued)
            });
        let waiting_for_global_slot = waiting
            && self.agent_jobs() >= run.budget.max_concurrency.max(1) as usize
            && self.agent_jobs() > self.run_agent_jobs(&run.id);
        // A join can wait for a stopped job of the run branch's worktree to end, and anything
        // ready for the slot of a stopped agent.
        let held = self
            .jobs()
            .any(|job| job.run_id == run.id && job.stopping && (job.holds_run_tree || waiting));
        let next = if busy || held || waiting_for_global_slot {
            RunStatus::Running
        } else if run.nodes.iter().all(|n| n.status.satisfies_dependents()) {
            RunStatus::Succeeded
        } else if any(NodeStatus::AwaitingApproval)
            || any(NodeStatus::AwaitingAnswer)
            || any(NodeStatus::Blocked)
            || run.budget_approval.is_some()
        {
            RunStatus::AwaitingApproval
        } else {
            // Nothing runs and nothing can: a bug, never a wait.
            return self.stop_run(run, RunStatus::Failed, Some("stalled"), Actor::System);
        };
        let blocked = any(NodeStatus::Blocked);
        let previous = run.status;
        run.status = next;
        if next == RunStatus::Succeeded {
            // A budget hold raised for nodes that then did not need to start is moot.
            self.withdraw_approvals(run, None)?;
            run.budget_approval = None;
            run.finished_at = Some(self.store.now()?);
            self.event(run, Actor::System, EventKind::RunSucceeded, None, None)?;
        }
        if previous != next {
            let task_status = match next {
                RunStatus::Running => Some(TaskStatus::InProgress),
                RunStatus::AwaitingApproval if blocked => Some(TaskStatus::Blocked),
                _ => None,
            };
            if let Some(status) = task_status
                && let Some(task_id) = run.task_id()
            {
                // The task may have been deleted meanwhile. The run goes on without it.
                let _ = self.store.set_task_status(task_id, status);
            }
        }
        Ok(())
    }

    fn start_node(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        let node = flow_node(run, i)?;
        if run.budget_approval.is_some() {
            return Ok(false);
        }
        if run.nodes[i].conflict.is_some() {
            return self.start_conflict(run, i, &node);
        }
        if run.nodes[i].publishing.pending.is_some() {
            return self.start_publishing(run, i, &node);
        }
        if node.kind == NodeKind::HumanApproval {
            self.request_node_approval(run, i, ApprovalAction::Gate, node.config.expiry_hours)?;
            return Ok(true);
        }
        // The task is already on the run; the card only marks where the workflow begins.
        if node.kind == NodeKind::TaskPicker {
            self.succeed(run, i)?;
            return Ok(true);
        }
        // What a dynamic node does is settled before it asks for anything: a node that is left
        // out or cannot start does not ask for an approval.
        if let Some(reason) = dynamic::left_out(run, &node) {
            run.nodes[i].status = NodeStatus::Skipped;
            run.nodes[i].skip_reason = Some(reason.to_owned());
            self.event(
                run,
                Actor::System,
                EventKind::NodeSkipped,
                Some(&node.id),
                Some(reason),
            )?;
            return Ok(true);
        }
        let mut count = 0;
        let condition_agent = is_condition_agent(&node);
        if node.kind == NodeKind::Agent {
            match dynamic::instances(run, &node) {
                Instances::Run(n) => count = n,
                Instances::Block(code) => {
                    self.block(run, i, code)?;
                    return Ok(true);
                }
            }
        } else if condition_agent {
            count = 1;
        }
        let executes =
            matches!(node.kind, NodeKind::Agent | NodeKind::TestPipeline) || condition_agent;
        let manual = run.flow.settings.mode == FlowMode::Manual;
        if (node.approval_required || (executes && manual)) && !run.nodes[i].cleared {
            self.request_node_approval(
                run,
                i,
                ApprovalAction::StartNode,
                node.config.expiry_hours,
            )?;
            return Ok(true);
        }
        match node.kind {
            NodeKind::Join => self.succeed(run, i),
            NodeKind::DynamicFanout => {
                match dynamic::plan_items(run, &node) {
                    Ok(items) => {
                        let list = serde_json::to_value(&items).unwrap_or_default();
                        self.output(
                            run,
                            i,
                            "items",
                            ValueType::List,
                            list,
                            Taint::UntrustedAgent,
                        );
                        run.nodes[i].items = items;
                        self.succeed(run, i)?;
                    }
                    Err(code) => self.block(run, i, code)?,
                }
                Ok(true)
            }
            NodeKind::OrchestratorDecision => {
                match dynamic::decision(run, &node) {
                    Ok(decision) => {
                        let choice = decision.choice.clone().into();
                        self.output(
                            run,
                            i,
                            "choice",
                            ValueType::Text,
                            choice,
                            Taint::UntrustedAgent,
                        );
                        run.nodes[i].decision = Some(decision);
                        self.succeed(run, i)?;
                    }
                    Err(code) => self.block(run, i, code)?,
                }
                Ok(true)
            }
            NodeKind::Condition if !condition_agent => {
                match dynamic::evaluate_condition(run, &node) {
                    Ok(choice) => {
                        self.apply_condition_choice(run, i, &node, choice, Actor::System)?;
                    }
                    Err(code) => self.block(run, i, code)?,
                }
                Ok(true)
            }
            NodeKind::Loop => self.run_loop_node(run, i, &node),
            NodeKind::File => self.run_file_node(run, i, &node),
            NodeKind::Transform => self.run_transform_node(run, i, &node),
            NodeKind::Command
            | NodeKind::HttpRequest
            | NodeKind::GitHub
            | NodeKind::DiscordWebhook => self.launch_action(run, i, &node),
            NodeKind::TestPipeline => self.launch_tests(run, i, &node),
            NodeKind::Integration | NodeKind::SourceControl if joins(&node) => {
                self.launch_join(run, i, &node)
            }
            NodeKind::SourceControl => self.launch_remote(run, i, &node),
            NodeKind::Agent | NodeKind::Condition => {
                if self.run_agent_jobs(&run.id) >= concurrency_limit(run)
                    || self.agent_jobs() >= run.budget.max_concurrency.max(1) as usize
                    || run.agent_runs_exhausted()
                {
                    return Ok(false);
                }
                let state = &mut run.nodes[i];
                state.status = NodeStatus::Running;
                state.round += 1;
                state.dispatch = state.dispatch.saturating_add(1).max(state.round);
                state.agent_log_round = state.dispatch;
                state.cleared = false;
                state.approval_id = None;
                state.instances = count;
                state
                    .agent_instances
                    .resize(count as usize, AgentInstance::default());
                state.launched = 0;
                state.finished = 0;
                state.failure = None;
                state.verdict = None;
                state.reports.clear();
                self.event(
                    run,
                    Actor::System,
                    EventKind::NodeStarted,
                    Some(&node.id),
                    None,
                )?;
                self.top_up(run, i)?;
                Ok(true)
            }
            _ => Err(Error::Validation("node_not_runnable")),
        }
    }

    /// A node that ends the moment it starts: a join, or a fan-out or decision that read its
    /// upstream report.
    pub(super) fn succeed(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        run.nodes[i].status = NodeStatus::Succeeded;
        let id = run.nodes[i].node_id.clone();
        let event = EventKind::NodeSucceeded;
        self.event(run, Actor::System, event, Some(&id), None)?;
        Ok(true)
    }

    /// Stages the instances of a running agent node that fit under the limits.
    fn top_up(&mut self, run: &mut Run, i: usize) -> Result<bool> {
        let node = flow_node(run, i)?;
        let mut staged_any = false;
        while live(run)
            && run.budget_approval.is_none()
            && matches!(
                run.nodes[i].status,
                NodeStatus::Running | NodeStatus::AwaitingAnswer
            )
        {
            let state = &run.nodes[i];
            let continuation = state
                .agent_instances
                .iter()
                .position(|a| a.status == InstanceStatus::Answered);
            let Some(index) = continuation.or_else(|| {
                state
                    .agent_instances
                    .iter()
                    .position(|a| a.status == InstanceStatus::Queued)
            }) else {
                break;
            };
            let on_node = self
                .jobs()
                .filter(|f| f.kind == JobKind::Agent && f.run_id == run.id && f.node_id == node.id)
                .count();
            let answered = continuation.is_some();
            if on_node >= node.spawn.concurrency_cap.max(1) as usize
                || self.run_agent_jobs(&run.id) >= concurrency_limit(run)
                || self.agent_jobs() >= run.budget.max_concurrency.max(1) as usize
                || (run.agent_runs_exhausted() && !answered)
            {
                break;
            }
            let is_condition = node.kind == NodeKind::Condition;
            let mut profile = run
                .profiles
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .cloned()
                .ok_or(Error::Validation("flow_invalid"))?;
            let job_policy = if is_condition {
                profile = super::super::condition_router_profile(&profile);
                super::super::condition_router_policy(&run.tool_policy)
            } else {
                run.tool_policy.clone()
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let run_budget = budget_left(run);
            let state = &mut run.nodes[i];
            let progress = &mut state.agent_instances[index];
            if !answered {
                progress.budget_usd = run_budget;
            }
            let timeout_seconds = node
                .timeout_seconds
                .into_iter()
                .chain(profile.limits.max_runtime_seconds)
                .min()
                .map(|seconds| seconds.saturating_sub(progress.usage.seconds));
            profile.limits.max_turns = profile.limits.max_turns.map(|turns| {
                turns
                    .saturating_add(progress.extra_limit)
                    .saturating_sub(progress.usage.turns)
            });
            profile.limits.max_tool_calls = profile.limits.max_tool_calls.map(|calls| {
                calls
                    .saturating_add(progress.extra_limit)
                    .saturating_sub(progress.usage.tool_calls)
            });
            let budget_left_usd = match (run_budget, progress.budget_usd) {
                (Some(current), Some(start)) => Some(current.min(start - progress.spent_usd)),
                (current, _) => current,
            };
            let failure = if timeout_seconds == Some(0) {
                Some("timeout")
            } else if profile.limits.max_turns == Some(0) {
                Some(LIMIT)
            } else if budget_left_usd.is_some_and(|usd| usd <= 0.0) {
                Some("budget_exceeded")
            } else {
                None
            };
            if let Some(code) = failure {
                self.finish_instance(run, i, index, Some(code))?;
                staged_any = true;
                continue;
            }
            let instance = index as u32;
            let asking = profile.permissions.can_ask
                && questions_available(profile.limits.max_questions, progress);
            let recover_work =
                answered || progress.checkpoint.is_some() || progress.resume_worktree;
            let continuation = recover_work.then(|| Continuation {
                checkpoint: progress.checkpoint.clone(),
            });
            let history = progress.history.clone();
            let kept = writes(&profile) && instance < state.kept_instances;
            let own = kept && !(state.kept_joined && run.run_branch_created);
            let stopped_at_limit = progress.stopped_at_limit;
            let round = state.round;
            let dispatch = if progress.started {
                state.dispatch = state.dispatch.saturating_add(1);
                state.dispatch
            } else {
                state.launched += 1;
                progress.started = true;
                state.agent_log_round
            };
            progress.status = InstanceStatus::Running;
            progress.resume_worktree = recover_work;
            progress.dispatch = dispatch;
            state.status = state.agent_status();
            let loop_start = writes(&profile)
                .then(|| loops::writer_start(run, &node.id, instance))
                .flatten();
            // A recovered worktree already has the work before it, and resumes only with
            // nothing to merge. Every other agent sees it, joined or not.
            let merge = if recover_work {
                Vec::new()
            } else {
                let (run_branch, later) = loops::carried(run, &node.id, loop_start.is_some());
                // A writer going on from its own branch still gets what was joined meanwhile.
                run_branch
                    .or_else(|| (own && run.run_branch_created).then(|| run.branch.clone()))
                    .into_iter()
                    .chain(unjoined_branches(run, &node.id))
                    .chain(later)
                    .collect()
            };
            let tree = TreeSpec {
                run_id: run.id.clone(),
                name: tree_name(&node.id, instance),
                branch: Some(worker_branch(&run.id, &node.id, instance)),
                // Later stages, and rework rounds of writers once integration has created the
                // run branch, build incrementally on `run.branch` instead of starting from scratch.
                start: if recover_work {
                    Some(worker_branch(&run.id, &node.id, instance))
                } else if after_join(run, &node.id) || (run.run_branch_created && writes(&profile))
                {
                    loop_start.or_else(|| Some(run.branch.clone()))
                } else {
                    loop_start
                },
                base: run.base_commit.clone(),
                merge,
            };
            let commit = (!is_condition && writes(&profile)).then(|| author(&profile));
            // A plan item goes to its own instance, which is not shown the others, and an
            // agent that a decision reads is told what it may choose.
            let items = dynamic::items_of(run, &node);
            let repeated = dynamic::loops::current_item(run, &node.id)
                .filter(|_| items.is_empty())
                .map(|(at, of, item)| (at + 1, of, dynamic::loops::work_item(&item.value)));
            let item = items
                .get(instance as usize)
                .map(|i| (instance as usize + 1, items.len(), i))
                .or(repeated.as_ref().map(|(at, of, item)| (*at, *of, item)));
            let options = dynamic::options_for(run, &node);
            let condition_branches = dynamic::condition_branches_for(run, &node);
            let condition_criteria = is_condition
                .then_some(node.config.condition.criteria.as_str())
                .filter(|c| !c.trim().is_empty());
            let mut upstream = upstream_reports(run, &node.id);
            if item.is_some() {
                let hidden = if repeated.is_some() {
                    dynamic::loops::hidden(run, &node.id)
                } else {
                    dynamic::hidden_from_item(run, &node)
                };
                upstream.retain(|(id, _)| !hidden.contains(id));
            }
            let (step_instructions, step_instructions_untrusted) =
                if !node.config.prompt_template.trim().is_empty() {
                    let ctx = crate::run::expr::ExprContext::from_run(run, &node.id);
                    match crate::run::expr::render_template(
                        &node.config.prompt_template,
                        &ctx,
                        crate::run::expr::SinkKind::Prompt,
                    ) {
                        Ok((extra, taint)) => (
                            (!extra.trim().is_empty()).then_some(extra),
                            taint.is_untrusted(),
                        ),
                        Err(code) => {
                            self.block(run, i, code)?;
                            return Ok(true);
                        }
                    }
                } else {
                    (None, false)
                };
            let resolved_skills = crate::skills::resolve_run_skills(&run.skills, &profile);
            let memory = self.memory.load(Ordering::SeqCst);
            let mut prompt = agent::prompt(
                run.task.as_ref(),
                &profile,
                &upstream,
                &feedback_for(run, &node.id),
                &agent::Dynamic {
                    revisions: run
                        .plan_revisions
                        .iter()
                        .rev()
                        .filter(|r| r.target == node.id && !r.settled)
                        .collect(),
                    item,
                    repeated: repeated.is_some(),
                    earlier_work: kept,
                    options: &options,
                    condition_branches: &condition_branches,
                    condition_criteria,
                    nonce: None,
                    tools: assigned(&profile, &job_policy).collect(),
                    asking,
                    skills: resolved_skills,
                    instructions: crate::instructions::resolve_run_instructions(
                        &run.instructions,
                        &profile,
                    ),
                    memory,
                    step_instructions: step_instructions.as_deref(),
                    step_instructions_untrusted,
                    run_inputs: (!run.run_inputs.is_empty()).then_some(&run.run_inputs),
                },
            );
            agent::append_question_history(&mut prompt, &history);
            if stopped_at_limit {
                prompt.push_str(agent::LIMIT_NOTE);
            }
            let endpoint = run.endpoints.get(&profile.model_policy.provider).cloned();
            let job = AgentJob {
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                instance,
                round: dispatch,
                workdir: PathBuf::new(),
                read_only_root: false,
                timeout_seconds,
                policy: job_policy,
                prompt,
                budget_left_usd,
                profile,
                cancel: cancel.clone(),
                asking,
                memory,
                endpoint,
            };
            run.totals.agent_runs += 1;
            let launch = Launch::Agent {
                job: Box::new(job),
                tree,
                commit,
                continuation,
                workspace_mode: run.workspace_mode,
                file_output: node.config.file_output,
            };
            let key = (round, instance);
            let flight = self.new_flight(run, &node.id, key, &launch, timeout_seconds, cancel);
            self.stage(flight, launch);
            staged_any = true;
        }
        Ok(staged_any)
    }

    /// Starts a node that runs one job: a test pipeline, integration or source
    /// control. Returns the round its job reports under.
    pub(super) fn begin_single(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<u32> {
        let state = &mut run.nodes[i];
        state.status = NodeStatus::Running;
        state.round += 1;
        state.cleared = false;
        state.approval_id = None;
        (state.instances, state.launched, state.finished) = (1, 1, 0);
        state.failure = None;
        state.verdict = None;
        state.reports.clear();
        let round = state.round;
        self.event(
            run,
            Actor::System,
            EventKind::NodeStarted,
            Some(&node.id),
            None,
        )?;
        Ok(round)
    }

    /// Stages the one job of a node that runs one.
    pub(super) fn stage_single(&mut self, run: &Run, node: &FlowNode, round: u32, launch: Launch) {
        let cancel = Arc::new(AtomicBool::new(false));
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            node.timeout_seconds,
            cancel,
        );
        self.stage(flight, launch);
    }

    /// The run branch, built in its own worktree from the base commit (or resumed from
    /// the existing run branch) with the upstream writers not yet on it merged in. An integration
    /// is only this; a source control step goes on to the remote.
    fn launch_join(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        // The run branch has one worktree: two joins at once would remove each other's,
        // and an open conflict keeps it.
        if run.nodes.iter().any(|n| n.conflict.is_some()) || self.run_tree_busy(run) {
            return Ok(false);
        }
        let round = self.begin_single(run, i, node)?;
        run.nodes[i].publishing.pending = None;
        let tree = TreeSpec {
            run_id: run.id.clone(),
            name: tree_name(&node.id, 0),
            branch: Some(run.branch.clone()),
            start: run.run_branch_created.then(|| run.branch.clone()),
            base: run.base_commit.clone(),
            merge: unjoined_branches(run, &node.id),
        };
        let launch = Launch::Integration {
            tree,
            base: run.base_commit.clone(),
            changes: writes_text(node),
        };
        self.stage_single(run, node, round, launch);
        Ok(true)
    }

    fn launch_tests(&mut self, run: &mut Run, i: usize, node: &FlowNode) -> Result<bool> {
        let round = self.begin_single(run, i, node)?;
        let denied = &run.tool_policy.denied_commands;
        if let Some(index) = node
            .config
            .commands
            .iter()
            .position(|c| is_denied(c, denied))
        {
            // The position, not the text: a command may carry a secret.
            self.event(
                run,
                Actor::System,
                EventKind::NodeFailed,
                Some(&node.id),
                Some(&index.to_string()),
            )?;
            self.block(run, i, "command_denied")?;
            return Ok(true);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let job = TestJob {
            node_id: node.id.clone(),
            commands: node.config.commands.clone(),
            denied_commands: denied.clone(),
            workdir: PathBuf::new(),
            timeout_seconds: node.timeout_seconds,
            cancel: cancel.clone(),
        };
        // The tests run on the work they follow: the run branch when there is
        // one, with every upstream writer's branch merged in. They never commit.
        let tree = TreeSpec {
            run_id: run.id.clone(),
            name: tree_name(&node.id, 0),
            branch: None,
            start: after_join(run, &node.id).then(|| run.branch.clone()),
            base: run.base_commit.clone(),
            merge: unjoined_branches(run, &node.id)
                .into_iter()
                .chain(loops::carried(run, &node.id, false).1)
                .collect(),
        };
        let launch = Launch::Tests {
            job,
            tree,
            workspace_mode: run.workspace_mode,
            denied_paths: run.tool_policy.denied_paths.clone(),
        };
        let flight = self.new_flight(
            run,
            &node.id,
            (round, 0),
            &launch,
            node.timeout_seconds,
            cancel,
        );
        self.stage(flight, launch);
        Ok(true)
    }
}
