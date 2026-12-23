//! Free helpers over a run and its flow graph.

use super::*;
use crate::run::dynamic::race;

/// What an agent job cost, finished or failed: a cost that is not a number counts as nothing.
pub(super) fn spent(outcome: &Outcome) -> (f64, u64) {
    let (cost, tokens) = match outcome {
        Outcome::Agent(Ok(r)) => (r.cost_usd, r.tokens),
        Outcome::Agent(Err(f)) => (f.cost_usd, f.tokens),
        _ => (None, None),
    };
    let cost = cost.filter(|c| c.is_finite() && *c > 0.0);
    (cost.unwrap_or(0.0), tokens.unwrap_or(0))
}

pub(super) fn charge(run: &mut Run, outcome: &Outcome) {
    let (cost, tokens) = spent(outcome);
    run.totals.cost_usd += cost;
    run.totals.tokens += tokens;
}

pub(super) fn add_usage(instance: &mut AgentInstance, usage: AgentUsage, cost: Option<f64>) {
    instance.usage.turns = instance.usage.turns.saturating_add(usage.turns);
    instance.usage.tool_calls = instance.usage.tool_calls.saturating_add(usage.tool_calls);
    instance.usage.seconds = instance.usage.seconds.saturating_add(usage.seconds);
    instance.spent_usd += cost
        .filter(|cost| cost.is_finite() && *cost > 0.0)
        .unwrap_or(0.0);
}

pub(super) fn checkpoint_worktrees(run: &Run) -> Vec<String> {
    run.nodes
        .iter()
        .flat_map(|node| {
            node.agent_instances
                .iter()
                .enumerate()
                .filter(|(_, instance)| instance.checkpoint.is_some())
                .map(|(index, _)| tree_name(&node.node_id, index as u32))
                .chain(node.conflict.iter().map(|c| c.tree.clone()))
        })
        .collect()
}

pub(super) fn live(run: &Run) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::AwaitingApproval)
}

/// The run ended for good.
pub(super) fn over(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
    )
}

/// Who a node's transitions are recorded as: the runner for its own steps.
pub(super) fn node_actor(run: &Run, i: usize) -> Actor {
    match run.flow_node(&run.nodes[i].node_id).map(|n| n.kind) {
        Some(NodeKind::Integration | NodeKind::SourceControl) => Actor::System,
        _ => Actor::Agent,
    }
}

/// Every node `id` waits for, directly or not, in flow order.
fn ancestors<'a>(nodes: &'a [FlowNode], id: &str) -> Vec<&'a FlowNode> {
    let mut found = upstream(nodes, id);
    found.retain(|node| node.id != id);
    found
}

/// A step that puts the writers' work on the run branch: an integration, or a source control
/// step that commits.
pub(in crate::run) fn joins(node: &FlowNode) -> bool {
    match node.kind {
        NodeKind::Integration => true,
        NodeKind::SourceControl => node.config.commits(),
        _ => false,
    }
}

/// The agent a join names for its conflicts. A name left on a step that no longer joins, or
/// whose conflicts wait for the operator, has no control to change it and counts for nothing.
pub(crate) fn conflict_agent(node: &FlowNode) -> Option<&str> {
    node.config
        .conflict_profile_id
        .as_deref()
        .filter(|_| joins(node) && node.config.on_conflict != ConflictPolicy::Ask)
}

/// A source control step with instructions for its commit message and pull request. The editor
/// asks it for an agent.
pub(crate) fn has_instructions(node: &FlowNode) -> bool {
    node.kind == NodeKind::SourceControl
        && joins(node)
        && !node.config.prompt_template.trim().is_empty()
}

/// Such a step with its agent named, which the engine runs. A stored step may hold a template
/// left from another kind and no agent: it publishes without one.
pub(crate) fn writes_text(node: &FlowNode) -> bool {
    has_instructions(node) && node.profile_id.is_some()
}

/// The steps whose work `id` builds on: its ancestors and what the loops among them repeated.
pub(super) fn work_before<'a>(
    nodes: &'a [FlowNode],
    drawn: &[FlowNode],
    id: &str,
) -> Vec<&'a FlowNode> {
    let before = ancestors(nodes, id);
    let repeated: Vec<String> = before
        .iter()
        .map(|n| dynamic::loops::body(drawn, n))
        .filter(|body| !body.iter().any(|b| b == id))
        .flatten()
        .collect();
    nodes
        .iter()
        .filter(|n| repeated.contains(&n.id) || before.iter().any(|b| b.id == n.id))
        .collect()
}

/// `from` and the nodes it depends on, directly or not.
pub(in crate::run) fn upstream<'a>(nodes: &'a [FlowNode], from: &str) -> Vec<&'a FlowNode> {
    let mut wanted = vec![from.to_owned()];
    loop {
        let before = wanted.len();
        let deps: Vec<&String> = nodes
            .iter()
            .filter(|n| wanted.contains(&n.id))
            .flat_map(|n| &n.depends_on)
            .collect();
        let new: Vec<String> = deps
            .into_iter()
            .filter(|d| !wanted.contains(*d))
            .cloned()
            .collect();
        wanted.extend(new);
        if wanted.len() == before {
            return nodes.iter().filter(|n| wanted.contains(&n.id)).collect();
        }
    }
}

/// The reports of the steps `id` comes after, in flow order, for its prompt.
pub(super) fn upstream_reports(run: &Run, id: &str) -> Vec<(String, Vec<String>)> {
    ancestors(&race::graph(run), id)
        .iter()
        .filter_map(|node| {
            let reports = &run.node(&node.id)?.reports;
            (!reports.is_empty()).then(|| (node.id.clone(), reports.clone()))
        })
        .collect()
}

/// What reviewers asked for at earlier reworks that concerns `id`, newest first: the
/// notes whose rework target `id` is, or comes after.
pub(super) fn feedback_for(run: &Run, id: &str) -> Vec<(String, u32, String)> {
    run.rework_notes
        .iter()
        .rev()
        .filter(|note| {
            downstream(&run.flow.nodes, &note.to)
                .iter()
                .any(|n| n == id)
        })
        .map(|note| (note.from.clone(), note.loop_number, note.findings.clone()))
        .collect()
}

/// The findings of a reviewer's reports as lines of `path: message`, bounded in count and
/// size. A report that is not a review report is kept as text, cut short.
pub(super) fn findings_text(reports: &[String]) -> String {
    const MAX_FINDINGS: usize = 30;
    let mut lines: Vec<String> = Vec::new();
    for text in reports {
        match report::validate(report::REVIEW, text) {
            Ok(report::Report::Review(review)) => {
                for finding in review.findings {
                    let message = one_line(&finding.message, 600);
                    let path = one_line(&finding.path, 200);
                    lines.push(if path.is_empty() {
                        message
                    } else {
                        format!("{path}: {message}")
                    });
                }
            }
            _ => lines.push(one_line(text, 600)),
        }
    }
    lines.truncate(MAX_FINDINGS);
    if lines.is_empty() {
        return "(the reviewer gave no findings)".into();
    }
    let mut text = String::new();
    for line in lines {
        if text.len() + line.len() + 1 > MAX_NOTE_BYTES {
            text.push_str("(more findings were left out)");
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    text.trim_end().to_owned()
}

/// Whether `node` is a `Condition` node that runs its own AI router agent.
pub(super) fn is_condition_agent(node: &FlowNode) -> bool {
    node.kind == NodeKind::Condition
        && node.config.condition.mode == ConditionMode::AgentDecision
        && node.profile_id.is_some()
}

/// Whether a downstream `Condition` evaluates `ReviewApproved` from `node_id` (directly or transitively).
pub(super) fn has_downstream_review_condition(run: &Run, node_id: &str) -> bool {
    run.flow.nodes.iter().any(|n| {
        n.kind == NodeKind::Condition
            && n.config.condition.mode == ConditionMode::Rule
            && n.config.condition.rule == ConditionRule::ReviewApproved
            && dynamic::review_source(&run.flow.nodes, &run.profiles, &n.id)
                .is_some_and(|s| s.id == node_id)
    })
}

/// Whether a downstream `Condition` evaluates `ChecksPassed` from `node_id` (directly or transitively).
pub(super) fn has_downstream_checks_condition(run: &Run, node_id: &str) -> bool {
    run.flow.nodes.iter().any(|n| {
        n.kind == NodeKind::Condition
            && n.config.condition.mode == ConditionMode::Rule
            && n.config.condition.rule == ConditionRule::ChecksPassed
            && dynamic::checks_source(&run.flow.nodes, &n.id).is_some_and(|s| s.id == node_id)
    })
}

/// Failing command output from a `TestPipeline`'s `TestReport.v1`, bounded for rework prompts.
pub(super) fn test_failure_text(reports: &[String]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for text in reports {
        match serde_json::from_str::<report::TestReport>(text) {
            Ok(test_report) if test_report.version == report::TEST => {
                for res in test_report.results.into_iter().filter(|r| !r.passed) {
                    let cmd = one_line(&res.command, 200);
                    let exit = res
                        .exit_code
                        .map_or_else(|| "unknown".into(), |c| c.to_string());
                    let out = one_line(&res.output, 600);
                    if out.is_empty() {
                        lines.push(format!("{cmd} (exit {exit})"));
                    } else {
                        lines.push(format!("{cmd} (exit {exit}): {out}"));
                    }
                }
            }
            _ => lines.push(one_line(text, 600)),
        }
    }
    if lines.is_empty() {
        return "(the test pipeline reported no failure details)".into();
    }
    let mut text = String::new();
    for line in lines {
        if text.len() + line.len() + 1 > MAX_NOTE_BYTES {
            text.push_str("(more test output was left out)");
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    text.trim_end().to_owned()
}

/// Failing CI check summary from a `SourceControl` node, bounded for rework prompts.
pub(super) fn ci_failure_text(reports: &[String]) -> String {
    let mut text = String::new();
    for report in reports {
        for line in report.lines() {
            let line = one_line(line, 600);
            if line.is_empty() {
                continue;
            }
            if text.len() + line.len() + 1 > MAX_NOTE_BYTES {
                if text.len() + 28 <= MAX_NOTE_BYTES {
                    text.push_str("(more checks were left out)");
                }
                return text.trim_end().to_owned();
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        "(CI checks failed with no details)".into()
    } else {
        trimmed.to_owned()
    }
}

fn decision_reason_text(reports: &[String]) -> String {
    for text in reports {
        if let Ok(report::Report::Decision(made)) = report::validate(report::DECISION, text) {
            let reason = one_line(&made.reason, 600);
            if !reason.is_empty() {
                return reason;
            }
        }
    }
    "(condition requested rework)".into()
}

/// Rework feedback carried onto the run when a `Condition` branch loops back to an ancestor.
pub(super) fn condition_rework_feedback(run: &Run, node: &FlowNode) -> String {
    let cond = &node.config.condition;
    let graph = race::graph(run);
    match (cond.mode, cond.rule) {
        (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
            let reports = dynamic::review_source(&graph, &run.profiles, &node.id)
                .and_then(|s| run.node(&s.id))
                .map_or(&[][..], |s| s.reports.as_slice());
            findings_text(reports)
        }
        (ConditionMode::Rule, ConditionRule::ChecksPassed) => {
            let source = dynamic::checks_source(&graph, &node.id);
            let reports = source
                .and_then(|s| run.node(&s.id))
                .map_or(&[][..], |s| s.reports.as_slice());
            if source.is_some_and(|s| s.kind == NodeKind::SourceControl) {
                ci_failure_text(reports)
            } else {
                test_failure_text(reports)
            }
        }
        (ConditionMode::AgentDecision, _) if node.profile_id.is_some() => {
            let reports = run.node(&node.id).map_or(&[][..], |s| s.reports.as_slice());
            decision_reason_text(reports)
        }
        _ => {
            let reports = dynamic::decision_source(&graph, &run.profiles, &node.id)
                .and_then(|s| run.node(&s.id))
                .map_or(&[][..], |s| s.reports.as_slice());
            decision_reason_text(reports)
        }
    }
}

/// What the run may still spend, when it is above nothing: the cap of a client
/// that can limit its own cost.
pub(super) fn budget_left(run: &Run) -> Option<f64> {
    let limit = run
        .budget
        .max_cost_per_task
        .min(run.flow.settings.budget_usd);
    let left = limit - run.totals.cost_usd;
    (left.is_finite() && left > 0.0).then_some(left)
}

/// A join comes before this node, so the run branch exists for it.
pub(super) fn after_join(run: &Run, id: &str) -> bool {
    work_before(&race::graph(run), &run.flow.nodes, id)
        .iter()
        .any(|n| joins(n))
}

/// A profile that may write or delete files has its changes kept, whatever its role.
/// The rest have theirs discarded.
pub(super) fn writes(profile: &AgentProfile) -> bool {
    let files = &profile.permissions.filesystem;
    files.write || files.delete
}

/// Questions an instance of `node_id` may ask: its profile's limit.
pub(super) fn max_questions(run: &Run, node_id: &str) -> Option<u32> {
    run.flow_node(node_id)
        .and_then(|node| node.profile_id.as_ref())
        .and_then(|id| run.profiles.iter().find(|p| &p.id == id))
        .map_or(Some(0), |profile| profile.limits.max_questions)
}

pub(super) fn questions_available(limit: Option<u32>, instance: &AgentInstance) -> bool {
    limit.is_none_or(|limit| instance.asked < limit && instance.history.len() < MAX_ANSWER_HISTORY)
}

/// The profile's name as author, with an address that cannot be a real one.
pub(super) fn author(profile: &AgentProfile) -> Author {
    let name = one_line(&profile.name, 100).replace(['<', '>'], "");
    let local = if is_safe_name(&profile.id) {
        profile.id.as_str()
    } else {
        "agent"
    };
    Author {
        name: if name.is_empty() {
            local.to_owned()
        } else {
            name
        },
        email: format!("{local}@saio.invalid"),
    }
}

/// Branches of the writing instances upstream of `id` that succeeded, on this item or an earlier
/// one of their loop, in flow order.
pub(super) fn writer_branches(run: &Run, id: &str) -> Vec<String> {
    let mut branches = Vec::new();
    let beaten = race::beaten(run);
    for node in work_before(&race::graph(run), &run.flow.nodes, id) {
        let profile = run
            .profiles
            .iter()
            .find(|p| Some(&p.id) == node.profile_id.as_ref());
        let writer = node.kind == NodeKind::Agent && profile.is_some_and(writes);
        // A step left out on this item still has the work of the earlier ones, unless its whole
        // loop was left out.
        let loop_left_out = || {
            dynamic::loops::owner(&run.flow.nodes, &node.id)
                .and_then(|owner| run.node(&owner.id))
                .is_some_and(|s| s.status == NodeStatus::Skipped)
        };
        // A step that only served the losing side of a race keeps what earlier items did.
        let lost = beaten.contains(&node.id);
        let state = run.node(&node.id);
        let instances = state.map_or(0, |n| match n.status {
            NodeStatus::Succeeded if lost => n.loop_instances,
            NodeStatus::Succeeded => n.instances.max(n.loop_instances),
            NodeStatus::Skipped if !loop_left_out() => n.loop_instances,
            _ => 0,
        });
        // A step the operator skipped also has what its successful instances did.
        let finished = state
            .filter(|n| n.status == NodeStatus::Skipped && n.skip_reason.is_none())
            .filter(|_| !lost && !loop_left_out())
            .map_or(&[][..], |n| &n.agent_instances);
        if writer {
            let done = |n: &u32| finished.get(*n as usize).is_some_and(|a| a.succeeded);
            let all = instances.max(finished.len() as u32);
            branches.extend(
                (0..all)
                    .filter(|n| *n < instances || done(n))
                    .map(|n| worker_branch(&run.id, &node.id, n)),
            );
        }
    }
    branches
}

/// The writer branches `id` does not already get from the run branch: those no join before it
/// has merged. A join that did not succeed merged nothing.
pub(super) fn unjoined_branches(run: &Run, id: &str) -> Vec<String> {
    let joined: Vec<String> = work_before(&race::graph(run), &run.flow.nodes, id)
        .iter()
        .filter(|n| joins(n))
        .filter(|n| {
            run.node(&n.id)
                .is_some_and(|s| s.status == NodeStatus::Succeeded)
        })
        .flat_map(|n| writer_branches(run, &n.id))
        .collect();
    let mut branches = writer_branches(run, id);
    branches.retain(|b| !joined.contains(b));
    branches
}

/// What the next start of `target` builds on when `from` sends the run back to it: how many
/// instances of a writer that succeeded, and whether a join already put their work on the run
/// branch. Read before the reset that follows.
pub(super) fn kept_work(run: &Run, target: &str, from: &str) -> (u32, bool) {
    let writer = run.flow_node(target).is_some_and(|n| {
        let mut profiles = run.profiles.iter();
        n.kind == NodeKind::Agent
            && profiles
                .find(|p| Some(&p.id) == n.profile_id.as_ref())
                .is_some_and(writes)
    });
    let Some(state) = run.node(target) else {
        return (0, false);
    };
    if !writer
        || run.workspace_mode != WorkspaceMode::GitWorktree
        || state.status != NodeStatus::Succeeded
    {
        return (0, false);
    }
    let branch = worker_branch(&run.id, target, 0);
    // The step sending the run back has joined already: a source control step whose CI failed.
    let joined = run.flow.nodes.iter().any(|n| {
        joins(n)
            && (n.id == from
                || run
                    .node(&n.id)
                    .is_some_and(|s| s.status == NodeStatus::Succeeded))
            && writer_branches(run, &n.id).contains(&branch)
    });
    (state.instances, joined)
}

pub(super) fn flow_node(run: &Run, i: usize) -> Result<FlowNode> {
    run.flow_node(&run.nodes[i].node_id)
        .cloned()
        .ok_or(Error::Validation("flow_invalid"))
}

/// Most agents at once: the flow's limit, never above the project's, and at least one.
pub(super) fn concurrency_limit(run: &Run) -> usize {
    run.flow
        .settings
        .max_concurrency
        .min(run.budget.max_concurrency)
        .max(1) as usize
}

/// Every dependency is done or left out, or is a loop that is on an item of this repeated step.
/// A dependency that is not in the flow cannot block.
pub(super) fn dependencies_done(run: &Run, i: usize) -> bool {
    run.flow_node(&run.nodes[i].node_id).is_some_and(|node| {
        node.depends_on.iter().all(|id| {
            run.node(id).is_none_or(|n| n.status.satisfies_dependents())
                || (dynamic::loops::repeating(run, id)
                    && dynamic::loops::owner(&run.flow.nodes, &node.id)
                        .is_some_and(|owner| owner.id == *id))
        })
    })
}

pub(super) fn blocked_node(run: &Run, node_id: &str) -> Result<usize> {
    match run.node_index(node_id) {
        Some(i) if live(run) && run.nodes[i].status == NodeStatus::Blocked => Ok(i),
        _ => Err(Error::Validation("invalid_state")),
    }
}

/// `from` and every node that depends on it, directly or not.
pub(in crate::run) fn downstream(nodes: &[FlowNode], from: &str) -> Vec<String> {
    let mut found = vec![from.to_owned()];
    loop {
        let before = found.len();
        for node in nodes {
            let after = node.depends_on.iter().any(|d| found.contains(d));
            if after && !found.contains(&node.id) {
                found.push(node.id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}
