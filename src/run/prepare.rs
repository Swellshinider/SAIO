//! Run preparation: checks that a workflow can run, resolves its active project version,
//! determines whether Git is required, and either admits the run or enqueues it atomically.

use std::collections::BTreeMap;

use super::*;

/// Request to start (or enqueue when at capacity) a workflow run.
#[derive(Clone, Debug)]
pub struct StartRequest {
    pub flow_id: String,
    /// Explicit version override (used when draining a pinned queue entry).
    pub flow_version: Option<u32>,
    pub task: RunTaskSource,
    pub thread_target: Option<RunThreadTarget>,
    /// When `true`, requests that exceed project or workflow concurrency limits are persisted
    /// into `run_queue` instead of failing with `run_active`.
    pub queue_if_full: bool,
    /// Existing queue entry id to delete in the same transaction once this run is admitted.
    pub from_queue_id: Option<String>,
}

/// Outcome of `prepare_or_enqueue`.
#[derive(Clone, Debug)]
pub enum Admission {
    Started(Box<Run>, Option<String>),
    Queued(Box<RunQueueEntry>),
}

/// Whether executing `flow` with `agents` requires a Git repository with at least one commit.
///
/// Only operations that depend on version control (`Integration`, `SourceControl`, or an agent
/// profile granted `git.commit`, `git.push`, or `git.pull_request`) require Git.
pub fn flow_requires_git(flow: &WorkflowDefinition, agents: &[AgentProfile]) -> bool {
    for node in &flow.nodes {
        if matches!(node.kind, NodeKind::Integration | NodeKind::SourceControl) {
            return true;
        }
        if node.kind == NodeKind::GitHub && node.config.github.op.requires_git() {
            return true;
        }
        if node.kind == NodeKind::Agent
            && let Some(profile) = agents
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
        {
            let g = &profile.permissions.git;
            if g.commit || g.push || g.pull_request {
                return true;
            }
        }
    }
    false
}

/// Checks that `flow_id` can run on `task_id` and creates the run, queued.
#[cfg(test)]
pub fn prepare(store: &Store, vcs: &dyn Vcs, task_id: &str, flow_id: &str) -> Result<Run> {
    let (run, _) = prepare_with(
        store,
        vcs,
        &fake::ready_providers(),
        RunTaskSource::Existing(task_id.to_owned()),
        flow_id,
        None,
    )?;
    Ok(run)
}

#[cfg(test)]
pub fn prepare_with(
    store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    prepare_with_skills(
        store,
        vcs,
        provider_list,
        &[],
        task_source,
        flow_id,
        thread_target,
    )
}

#[cfg(test)]
pub fn prepare_with_skills(
    store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    global_skills: &[Skill],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    prepare_with_guidance(
        store,
        store,
        vcs,
        provider_list,
        global_skills,
        &[],
        task_source,
        flow_id,
        thread_target,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_with_guidance(
    store: &Store,
    app_store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    global_skills: &[Skill],
    global_instructions: &[AgentInstruction],
    task_source: RunTaskSource,
    flow_id: &str,
    thread_target: Option<RunThreadTarget>,
) -> Result<(Run, Option<String>)> {
    let req = StartRequest {
        flow_id: flow_id.to_owned(),
        flow_version: None,
        task: task_source,
        thread_target,
        queue_if_full: false,
        from_queue_id: None,
    };
    match prepare_or_enqueue(
        store,
        app_store,
        vcs,
        provider_list,
        global_skills,
        global_instructions,
        req,
    )? {
        Admission::Started(run, thread_id) => Ok((*run, thread_id)),
        Admission::Queued(_) => Err(Error::Validation("run_active")),
    }
}

/// Validates a start request outside any transaction for Git checks, then atomically admits the
/// run or persists it in `run_queue` when `req.queue_if_full` is enabled and limits are full.
#[allow(clippy::too_many_arguments)]
pub fn prepare_or_enqueue(
    store: &Store,
    app_store: &Store,
    vcs: &dyn Vcs,
    provider_list: &[Provider],
    global_skills: &[Skill],
    global_instructions: &[AgentInstruction],
    req: StartRequest,
) -> Result<Admission> {
    let (flow, agents) = app_store.snapshot(|app| {
        let flow = match req.flow_version {
            Some(version) => app.flow_at_version(&req.flow_id, version),
            None => store.resolve_project_flow(app, &req.flow_id),
        }
        .map_err(|err| match err {
            Error::NotFound => Error::Validation("workflow_not_found"),
            other => other,
        })?;
        Ok((flow, app.agents()?))
    })?;

    // The task picker step is fed by the run's task, so no start goes without one.
    if matches!(req.task, RunTaskSource::None { .. }) && flow.picker_seconds().is_some() {
        return Err(Error::Validation("task_required"));
    }

    let requires_git = flow_requires_git(&flow, &agents);
    let (repo, workspace_mode) = if requires_git {
        let repo = vcs.inspect().map_err(Error::Validation)?;
        (Some(repo), WorkspaceMode::GitWorktree)
    } else {
        match vcs.inspect() {
            Ok(repo) => (Some(repo), WorkspaceMode::GitWorktree),
            Err(_) => (None, WorkspaceMode::DirectorySnapshot),
        }
    };
    let gh = vcs.gh_available();
    let base_branch = if repo.is_some() {
        vcs.current_branch()
            .ok()
            .flatten()
            .filter(|b| git::is_safe_branch(b))
            .unwrap_or_default()
    } else {
        String::new()
    };

    store.atomic(|store| {
        // Checked in the transaction that marks the task in progress, so two starts cannot
        // claim it.
        // A task in the queue is taken too.
        if let RunTaskSource::Claim(task_id) = &req.task
            && (!store
                .find::<Task>(store::TASK, task_id)?
                .is_some_and(|t| t.status == TaskStatus::Open)
                || store.queued_task_ids()?.contains(task_id))
        {
            return Err(Error::Validation("task_not_open"));
        }
        let policy = store.tool_policy()?;
        if flow::has_errors(&flow::validate(&FlowInput::from_definition(&flow), &agents)) {
            return Err(Error::Validation("flow_invalid"));
        }
        dynamic::check(&flow.nodes, &agents).map_err(|_| Error::Validation("node_not_runnable"))?;

        let mut profiles: Vec<AgentProfile> = Vec::new();
        for node in &flow.nodes {
            let is_condition_agent = node.kind == NodeKind::Condition
                && node.config.condition.mode == ConditionMode::AgentDecision
                && node.profile_id.is_some();
            let writes_text = engine::step_writes_text(node);
            if node.kind == NodeKind::GitHub
                && node.config.github.op != GitHubOp::CreateBranch
                && !gh
            {
                return Err(Error::Validation("gh_missing"));
            }
            if node.kind == NodeKind::SourceControl {
                if node.config.needs_gh() && !gh {
                    return Err(Error::Validation("gh_missing"));
                }
                let contacts_remote = node.config.pushes() || node.config.needs_gh();
                if contacts_remote && !git::is_safe_remote(&policy.remote) {
                    return Err(Error::Validation("remote_invalid"));
                }
                if node.config.ci_poll_seconds > 3600
                    || node.config.ci_timeout_minutes.is_some_and(|m| m > 1440)
                {
                    return Err(Error::Validation("node_not_runnable"));
                }
            }
            // The agent chosen to resolve a join's conflicts has to be ready too.
            if let Some(id) = engine::conflict_agent(node) {
                let profile = agents
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or(Error::Validation("flow_invalid"))?;
                if !profile.enabled {
                    return Err(Error::Validation("agent_disabled"));
                }
                let files = &profile.permissions.filesystem;
                if !files.write && !files.delete {
                    return Err(Error::Validation("conflict_no_agent"));
                }
                let provider = &profile.model_policy.provider;
                if let Some(code) = providers::not_ready(provider_list, provider) {
                    return Err(Error::Validation(code));
                }
                let client = agent::Client::for_provider(provider)
                    .ok_or(Error::Validation("provider_not_runnable"))?;
                let (narrowed, allowed) = engine::resolver_profile(profile, &policy);
                agent::runnable(client, &narrowed, &allowed).map_err(Error::Validation)?;
                if !profiles.iter().any(|p| p.id == id) {
                    profiles.push(profile.clone());
                }
            }
            if node.kind != NodeKind::Agent && !is_condition_agent && !writes_text {
                continue;
            }
            let profile = agents
                .iter()
                .find(|p| Some(&p.id) == node.profile_id.as_ref())
                .ok_or(Error::Validation("flow_invalid"))?;
            if !profile.enabled {
                return Err(Error::Validation("agent_disabled"));
            }
            if let Some(code) = providers::not_ready(provider_list, &profile.model_policy.provider)
            {
                return Err(Error::Validation(code));
            }
            let client = agent::Client::for_provider(&profile.model_policy.provider)
                .ok_or(Error::Validation("provider_not_runnable"))?;
            let (effective, effective_policy) = if is_condition_agent {
                (
                    condition_router_profile(profile),
                    condition_router_policy(&policy),
                )
            } else if writes_text {
                (
                    engine::writer_profile(profile),
                    condition_router_policy(&policy),
                )
            } else {
                (profile.clone(), policy.clone())
            };
            agent::runnable(client, &effective, &effective_policy).map_err(Error::Validation)?;
            if !profiles.iter().any(|p| p.id == profile.id) {
                profiles.push(profile.clone());
            }
        }

        // Validate target existing thread before creating a task, queue entry, or run.
        let existing_thread = match &req.thread_target {
            Some(RunThreadTarget::Existing { thread_id }) => {
                let thread = store.thread(thread_id)?;
                if thread.archived {
                    return Err(Error::Validation("thread_archived"));
                }
                if thread.status.is_active() {
                    return Err(Error::Validation("thread_active"));
                }
                Some(thread)
            }
            _ => None,
        };

        // Check concurrency limits inside the same transaction.
        let can_start = store.can_admit_run(&flow.id, None)?;
        if !can_start {
            if !req.queue_if_full {
                return Err(Error::Validation("run_active"));
            }
            let (task_q, run_inputs, trigger) = match req.task {
                RunTaskSource::Existing(task_id) | RunTaskSource::Claim(task_id) => {
                    let _: Task = store.get(store::TASK, &task_id)?;
                    (
                        QueuedTaskSource::Existing { task_id },
                        BTreeMap::new(),
                        RunTriggerMeta::default(),
                    )
                }
                RunTaskSource::Create(input) => {
                    let created = store.create_task(input)?;
                    (
                        QueuedTaskSource::Existing {
                            task_id: created.id,
                        },
                        BTreeMap::new(),
                        RunTriggerMeta::default(),
                    )
                }
                RunTaskSource::None { inputs, trigger } => {
                    (QueuedTaskSource::None, inputs, trigger)
                }
            };
            let thread_target = req.thread_target.map(|t| match t {
                RunThreadTarget::Existing { thread_id } => {
                    QueuedThreadTarget::Existing { thread_id }
                }
                RunThreadTarget::New {
                    profile_id,
                    title,
                    location,
                } => QueuedThreadTarget::New {
                    profile_id,
                    title,
                    location,
                },
            });
            let entry = store.enqueue_run(RunQueueEntry {
                id: String::new(),
                seq: 0,
                flow_id: flow.id.clone(),
                flow_version: flow.version,
                task: task_q,
                run_inputs,
                trigger,
                thread_target,
                resume_run_id: None,
                enqueued_at: String::new(),
            })?;
            return Ok(Admission::Queued(Box::new(entry)));
        }

        let (task, run_inputs, trigger) = match req.task {
            RunTaskSource::Existing(task_id) => (
                Some(store.get::<Task>(store::TASK, &task_id)?),
                BTreeMap::new(),
                RunTriggerMeta::default(),
            ),
            RunTaskSource::Claim(task_id) => (
                Some(store.get::<Task>(store::TASK, &task_id)?),
                BTreeMap::new(),
                RunTriggerMeta {
                    kind: RunTriggerKind::Automation,
                    ..Default::default()
                },
            ),
            RunTaskSource::Create(input) => (
                Some(store.create_task(input)?),
                BTreeMap::new(),
                RunTriggerMeta::default(),
            ),
            RunTaskSource::None { inputs, trigger } => (None, inputs, trigger),
        };

        let now = store.now()?;
        let id = store.new_id("run")?;
        let branch = if workspace_mode == WorkspaceMode::GitWorktree {
            match &task {
                Some(t) => git::run_branch(&t.id, &id).ok_or(Error::Validation("invalid_state"))?,
                None => git::ad_hoc_run_branch(&id).ok_or(Error::Validation("invalid_state"))?,
            }
        } else {
            String::new()
        };
        let skills = crate::skills::snapshot_for_run(global_skills, &profiles);
        let instructions = crate::instructions::snapshot_for_run(global_instructions, &profiles);
        let endpoints = provider_list
            .iter()
            .filter(|p| providers::is_local(&p.id))
            .filter(|p| profiles.iter().any(|a| a.model_policy.provider == p.id))
            .filter_map(|p| Some((p.id.clone(), p.endpoint.clone()?)))
            .collect();
        for profile in &mut profiles {
            providers::resolve_profile_execution(provider_list, profile);
        }
        let run = Run {
            id,
            branch,
            run_branch_created: false,
            base_commit: repo.as_ref().map(|r| r.head.clone()).unwrap_or_default(),
            base_branch: base_branch.clone(),
            task,
            run_inputs,
            trigger,
            workspace_mode,
            file_changes: Vec::new(),
            nodes: flow.nodes.iter().map(|n| NodeState::new(&n.id)).collect(),
            rework_loops: vec![0; flow.rework_edges.len()],
            condition_loops: Default::default(),
            rework_notes: Vec::new(),
            plan_revisions: Vec::new(),
            flow,
            profiles,
            skills,
            instructions,
            budget: store.budget()?,
            tool_policy: policy,
            endpoints,
            status: RunStatus::Queued,
            totals: RunTotals::default(),
            budget_noticed: false,
            budget_approval: None,
            effects: Vec::new(),
            cause: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            finished_at: None,
        };
        store.save_run(&run)?;
        if let Some(qid) = req.from_queue_id.as_deref() {
            let _ = store.remove_queued_run(qid);
        }
        if let Some(task_id) = run.task_id() {
            store.set_task_status(task_id, TaskStatus::InProgress)?;
        }
        store.add_event(&run.id, Actor::Operator, EventKind::RunCreated, None, None)?;
        if repo.as_ref().is_some_and(|r| r.dirty) {
            let detail = Some("uncommitted_changes");
            store.add_event(&run.id, Actor::System, EventKind::Warning, None, detail)?;
        }

        // Every run has a conversation to happen in, when an agent can own one.
        let target = req.thread_target.or_else(|| {
            preferred_thread_profile(&agents, &run.flow).map(|profile_id| RunThreadTarget::New {
                profile_id,
                title: None,
                location: ExecutionLocation::Worktree,
            })
        });
        let attached_thread = match (target, existing_thread) {
            (Some(RunThreadTarget::Existing { .. }), Some(mut thread)) => {
                if let Some(run_task_id) = run.task_id() {
                    let needs_link = match thread.task_id.as_deref() {
                        None => true,
                        Some(tid) => store.find::<Task>(store::TASK, tid)?.is_none(),
                    };
                    if needs_link {
                        thread.task_id = Some(run_task_id.to_owned());
                    }
                }
                thread.updated_at = now.clone();
                store.save_thread(&thread)?;
                let seq = store.next_thread_seq(&thread.id)?;
                add_run_card(store, &thread, seq, &run.id, now)?;
                Some(thread.id)
            }
            (
                Some(RunThreadTarget::New {
                    profile_id,
                    title,
                    location,
                }),
                _,
            ) => {
                let profile = agents
                    .iter()
                    .find(|a| a.id == profile_id)
                    .ok_or(Error::NotFound)?;
                Some(create_run_thread(store, &run, profile, title, location)?)
            }
            _ => None,
        };

        Ok(Admission::Started(Box::new(run), attached_thread))
    })
}

/// The agent that owns a run's new conversation: the first enabled one the workflow's steps
/// use, else any enabled one.
fn preferred_thread_profile(agents: &[AgentProfile], flow: &WorkflowDefinition) -> Option<String> {
    let enabled = |id: &str| agents.iter().any(|a| a.enabled && a.id == id);
    flow.nodes
        .iter()
        .filter_map(|n| n.profile_id.as_deref())
        .find(|id| enabled(id))
        .map(str::to_owned)
        .or_else(|| agents.iter().find(|a| a.enabled).map(|a| a.id.clone()))
}

/// A new conversation holding the card of `run`. Called inside a transaction.
fn create_run_thread(
    store: &Store,
    run: &Run,
    profile: &AgentProfile,
    title: Option<String>,
    location: ExecutionLocation,
) -> Result<String> {
    // A worktree needs Git, so without it the conversation works in the project folder.
    let location = match run.workspace_mode {
        WorkspaceMode::GitWorktree => location,
        WorkspaceMode::DirectorySnapshot => ExecutionLocation::Local,
    };
    let thread = store.build_thread_with_profile(
        store.new_id("th")?,
        ThreadCreate {
            profile_id: profile.id.clone(),
            provider_id: None,
            title: title.or_else(|| Some(run.display_title())),
            model_override: None,
            effort: profile.model_policy.effort,
            location,
            task_id: run.task_id().map(str::to_owned),
            skill_overrides: ThreadSkillOverrides::default(),
            instruction_overrides: Default::default(),
            permission_mode: None,
            chat_mode: crate::model::ChatMode::Project,
        },
        profile,
    )?;
    store.save_thread(&thread)?;
    add_run_card(store, &thread, 1, &run.id, store.now()?)?;
    Ok(thread.id)
}

fn add_run_card(
    store: &Store,
    thread: &Thread,
    seq: u64,
    run_id: &str,
    created_at: String,
) -> Result<()> {
    store.save_thread_item(&ThreadItem {
        id: store.new_id("ti")?,
        thread_id: thread.id.clone(),
        turn: thread.active_turn,
        seq,
        created_at,
        kind: ThreadItemKind::RunCard {
            run_id: run_id.to_owned(),
        },
    })
}

/// The conversation that hosts `run_id`, made now when it has none (an older run, or its
/// conversation was deleted). `None` when there is none and no agent is enabled to own one.
pub fn host_thread(store: &Store, agents: &[AgentProfile], run_id: &str) -> Result<Option<String>> {
    store.atomic(|store| {
        if let Some(thread) = store.run_host_thread(run_id)? {
            return Ok(Some(thread.id));
        }
        let run = store.run(run_id)?;
        let Some(profile) = preferred_thread_profile(agents, &run.flow)
            .and_then(|id| agents.iter().find(|a| a.id == id))
        else {
            return Ok(None);
        };
        create_run_thread(store, &run, profile, None, ExecutionLocation::Worktree).map(Some)
    })
}
