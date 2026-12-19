//! Seeded runs for the screens' tests, here and in the shell.

use super::*;
use crate::run::fake::ScriptedGit;

pub const RUN_STATUSES: [RunStatus; 7] = [
    RunStatus::Queued,
    RunStatus::Running,
    RunStatus::AwaitingApproval,
    RunStatus::Interrupted,
    RunStatus::Succeeded,
    RunStatus::Failed,
    RunStatus::Cancelled,
];

pub const NODE_STATUSES: [NodeStatus; 10] = [
    NodeStatus::Pending,
    NodeStatus::Ready,
    NodeStatus::Running,
    NodeStatus::AwaitingApproval,
    NodeStatus::AwaitingAnswer,
    NodeStatus::Succeeded,
    NodeStatus::Failed,
    NodeStatus::Skipped,
    NodeStatus::Blocked,
    NodeStatus::AwaitingResume,
];

pub const EVENT_KINDS: [EventKind; 38] = [
    EventKind::RunCreated,
    EventKind::RunStarted,
    EventKind::RunResumed,
    EventKind::RunInterrupted,
    EventKind::RunSucceeded,
    EventKind::RunFailed,
    EventKind::RunCancelled,
    EventKind::NodeStarted,
    EventKind::NodeSucceeded,
    EventKind::NodeFailed,
    EventKind::NodeRetried,
    EventKind::NodeBlocked,
    EventKind::NodeSkipped,
    EventKind::Rework,
    EventKind::ApprovalRequested,
    EventKind::ApprovalApproved,
    EventKind::ApprovalRejected,
    EventKind::PlanChangesRequested,
    EventKind::ApprovalExpired,
    EventKind::ApprovalWithdrawn,
    EventKind::BudgetWarning,
    EventKind::BudgetExceeded,
    EventKind::Warning,
    EventKind::Drift,
    EventKind::Reconciled,
    EventKind::BranchPushed,
    EventKind::PullRequestOpened,
    EventKind::PullRequestMerged,
    EventKind::CiWaiting,
    EventKind::CiPassed,
    EventKind::CiFailed,
    EventKind::BaseBranchSynced,
    EventKind::QuestionAsked,
    EventKind::QuestionAnswered,
    EventKind::QuestionDeclined,
    EventKind::LimitExtended,
    EventKind::AgentPaused,
    EventKind::AgentResumed,
];

pub const APPROVAL_ACTIONS: [ApprovalAction; 6] = [
    ApprovalAction::StartNode,
    ApprovalAction::Gate,
    ApprovalAction::Budget,
    ApprovalAction::Push,
    ApprovalAction::OpenPullRequest,
    ApprovalAction::MergePullRequest,
];

/// Every code a run's steps and causes can carry: the failure codes of the backend, the
/// engine and Git. `every_failure_code_in_the_run_module_is_in_the_list` keeps it whole.
pub const CODES: [&str; 47] = [
    "timeout",
    "cancelled",
    "limit_exceeded",
    "client_failed",
    "session_unavailable",
    "client_missing",
    "client_unsafe",
    "client_mismatch",
    "invalid_report",
    "agy_repo_config",
    "permission_not_enforceable",
    "log_failed",
    "worktree_failed",
    "command_unsupported",
    "command_missing",
    "command_denied",
    "tests_failed",
    "approval_rejected",
    "approval_expired",
    "rework_exhausted",
    "changes_requested",
    "commit_failed",
    "merge_conflict",
    "git_missing",
    "not_a_git_repo",
    "git_failed",
    "git_timeout",
    "git_setup_unsafe",
    "remote_failed",
    "push_failed",
    "pr_failed",
    "pr_merge_failed",
    "ci_failed",
    "ci_timeout",
    "ci_check_failed",
    "budget_exceeded",
    "budget_stopped",
    "stalled",
    "approval_unreadable",
    "crashed",
    "node_not_runnable",
    "flow_invalid",
    "empty_plan",
    "too_many_items",
    "invalid_decision",
    "no_plan_items",
    "not_chosen",
];

/// What an event's detail can be, besides a code or a number.
pub const NOTES: [&str; 11] = [
    "integration",
    "push",
    "pull_request",
    "merge",
    "after_stop",
    "uncommitted_changes",
    "updated",
    "up_to_date",
    "base_sync_skipped_dirty",
    "base_sync_diverged",
    "base_sync_detached",
];

/// An agent that retries, one that waits for a decision, a gate and a join.
pub fn flow_nodes(profile: &str) -> Vec<FlowNode> {
    let mut a = FlowNode::new("a", NodeKind::Agent);
    a.profile_id = Some(profile.into());
    a.on_failure = OnFailure {
        action: FailureAction::Retry,
        max_retries: 2,
    };
    let mut b = FlowNode::new("b", NodeKind::Agent);
    b.profile_id = Some(profile.into());
    b.depends_on = vec!["a".into()];
    b.on_failure = OnFailure {
        action: FailureAction::AwaitDecision,
        max_retries: 0,
    };
    let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
    gate.depends_on = vec!["b".into()];
    let mut join = FlowNode::new("join", NodeKind::Join);
    join.depends_on = vec!["gate".into()];
    vec![a, b, gate, join]
}

/// One run per status (ids `run-seed0` and on, oldest first), with steps in every status,
/// failures with every code, an event of every kind and approvals. Returns the ids.
pub fn seed_runs(store: &Store, app_store: &Store, task: &str, flow: &str) -> Vec<String> {
    let (template, _) = crate::run::prepare_with_guidance(
        store,
        app_store,
        &ScriptedGit::default(),
        &crate::run::fake::ready_providers(),
        &[],
        &[],
        crate::run::RunTaskSource::Existing(task.to_owned()),
        flow,
        None,
    )
    .unwrap();
    let mut ids = Vec::new();
    for (i, status) in RUN_STATUSES.into_iter().enumerate() {
        let mut run = template.clone();
        run.id = format!("run-seed{i}");
        run.status = status;
        run.created_at = format!("2026-05-0{}T10:{:02}:00Z", i + 1, i);
        run.branch = format!("saio/{}-{}", run.task.id, run.id);
        run.totals = RunTotals {
            cost_usd: 0.5 * i as f64,
            tokens: 1000 * i as u64,
            agent_runs: i as u32,
            runtime_seconds: 75 * i as u64,
        };
        for (j, node) in run.nodes.iter_mut().enumerate() {
            node.status = NODE_STATUSES[(i + j * 2) % NODE_STATUSES.len()];
            node.attempts = j as u32;
            node.instances = j as u32;
            node.finished = j as u32 / 2;
            if node.status == NodeStatus::AwaitingAnswer {
                // The agent's own text: long, with the marks a label must not read as markup.
                let question = format!(
                    "Which database? [a link](http://example.test) **bold** `code`
{}",
                    "A long question that goes on. ".repeat(40)
                );
                node.agent_instances = vec![AgentInstance {
                    status: InstanceStatus::AwaitingAnswer,
                    question: Some(question),
                    asked: 1,
                    ..AgentInstance::default()
                }];
            }
            if node.status == NodeStatus::AwaitingResume {
                node.agent_instances = vec![AgentInstance {
                    status: InstanceStatus::AwaitingResume,
                    session: Some("thread-seed".into()),
                    checkpoint: Some("gitdir: seed".into()),
                    native_recovery: true,
                    ..AgentInstance::default()
                }];
            }
            if matches!(node.status, NodeStatus::Failed | NodeStatus::Blocked) {
                node.failure = Some(CODES[(i * 4 + j) % CODES.len()].to_owned());
            }
        }
        // A code a newer SAIO might write.
        if i == 5 {
            run.nodes[0].status = NodeStatus::Blocked;
            run.nodes[0].failure = Some("from_the_future".to_owned());
        }
        if status == RunStatus::Failed {
            run.cause = Some("budget_exceeded".into());
        }
        if !status.is_active() {
            run.finished_at = Some("2026-05-01T12:00:00Z".into());
        }
        store.save_run(&run).unwrap();
        for (k, kind) in EVENT_KINDS.into_iter().enumerate() {
            let details = [
                None,
                Some("7"),
                Some(CODES[k % CODES.len()]),
                Some(NOTES[k % NOTES.len()]),
                Some("zz_new"),
            ];
            let node = (k % 2 == 0).then_some("a");
            let actor = [Actor::System, Actor::Operator, Actor::Agent][k % 3];
            store
                .add_event(&run.id, actor, kind, node, details[k % details.len()])
                .unwrap();
        }
        if status == RunStatus::AwaitingApproval {
            for action in APPROVAL_ACTIONS {
                store
                    .save_approval(&Approval {
                        id: store.new_id("ap").unwrap(),
                        run_id: run.id.clone(),
                        node_id: Some("gate".into()),
                        action,
                        branch: Some(run.branch.clone()),
                        status: ApprovalStatus::Pending,
                        requested_at: "2026-05-03T10:00:00Z".into(),
                        expires_at: Some("2026-05-04T10:00:00Z".into()),
                        decided_at: None,
                        decided_by: None,
                    })
                    .unwrap();
            }
        }
        ids.push(run.id);
    }
    // The template was queued, which is active, and every seeded run has its own status.
    store.remove(crate::store::RUN, &template.id).unwrap();
    ids
}
