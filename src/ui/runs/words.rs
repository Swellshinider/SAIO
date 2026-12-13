//! Labels, tones and formatting of run statuses, events, money and times.

use super::*;

// ---- Words -----------------------------------------------------------------

pub(super) fn status_key(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Running => "running",
        RunStatus::AwaitingApproval => "awaiting_approval",
        RunStatus::Interrupted => "interrupted",
        RunStatus::Succeeded => "succeeded",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
    }
}

pub(super) fn node_status_key(status: NodeStatus) -> &'static str {
    match status {
        NodeStatus::Pending => "pending",
        NodeStatus::Ready => "ready",
        NodeStatus::Running => "running",
        NodeStatus::AwaitingApproval => "awaiting_approval",
        NodeStatus::AwaitingAnswer => "awaiting_answer",
        NodeStatus::AwaitingResume => "awaiting_resume",
        NodeStatus::Succeeded => "succeeded",
        NodeStatus::Failed => "failed",
        NodeStatus::Skipped => "skipped",
        NodeStatus::Blocked => "blocked",
    }
}

pub(super) fn actor_key(actor: Actor) -> &'static str {
    match actor {
        Actor::Operator => "operator",
        Actor::Agent => "agent",
        Actor::System => "system",
    }
}

pub(super) fn event_key(kind: EventKind) -> &'static str {
    match kind {
        EventKind::RunCreated => "run_created",
        EventKind::RunStarted => "run_started",
        EventKind::RunResumed => "run_resumed",
        EventKind::RunInterrupted => "run_interrupted",
        EventKind::AgentPaused => "agent_paused",
        EventKind::AgentResumed => "agent_resumed",
        EventKind::RunSucceeded => "run_succeeded",
        EventKind::RunFailed => "run_failed",
        EventKind::RunCancelled => "run_cancelled",
        EventKind::NodeStarted => "node_started",
        EventKind::NodeSucceeded => "node_succeeded",
        EventKind::NodeFailed => "node_failed",
        EventKind::NodeRetried => "node_retried",
        EventKind::NodeBlocked => "node_blocked",
        EventKind::NodeSkipped => "node_skipped",
        EventKind::Rework => "rework",
        EventKind::ApprovalRequested => "approval_requested",
        EventKind::ApprovalApproved => "approval_approved",
        EventKind::ApprovalRejected => "approval_rejected",
        EventKind::PlanChangesRequested => "plan_changes_requested",
        EventKind::ApprovalExpired => "approval_expired",
        EventKind::ApprovalWithdrawn => "approval_withdrawn",
        EventKind::BudgetWarning => "budget_warning",
        EventKind::BudgetExceeded => "budget_exceeded",
        EventKind::Warning => "warning",
        EventKind::Drift => "drift",
        EventKind::Reconciled => "reconciled",
        EventKind::BranchPushed => "branch_pushed",
        EventKind::PullRequestOpened => "pull_request_opened",
        EventKind::PullRequestMerged => "pull_request_merged",
        EventKind::QuestionAsked => "question_asked",
        EventKind::QuestionAnswered => "question_answered",
        EventKind::LimitExtended => "limit_extended",
        EventKind::QuestionDeclined => "question_declined",
    }
}

/// The translation of `<prefix>.<code>`, or the code itself for one this version does not
/// know, such as a code a newer SAIO wrote to the project.
pub(crate) fn lookup(locale: Locale, prefix: &str, code: &str) -> String {
    let key = format!("{prefix}.{code}");
    let text = locale.text(&key);
    if text == key {
        logs::plain(code)
    } else {
        text.to_owned()
    }
}

/// What an event's detail says: a code to translate, or a number the kind gives a meaning.
pub(super) fn event_detail(locale: Locale, kind: EventKind, detail: &str) -> String {
    if detail.parse::<u32>().is_ok() {
        let key = match kind {
            EventKind::NodeRetried => "runs.note.attempt",
            EventKind::Rework => "runs.note.loop",
            EventKind::NodeFailed => "runs.note.command",
            EventKind::LimitExtended => "runs.note.extended",
            _ => return detail.to_owned(),
        };
        return locale.format(key, &[("n", detail)]);
    }
    match kind {
        EventKind::ApprovalRequested => lookup(locale, "runs.approval", detail),
        EventKind::NodeFailed
        | EventKind::NodeBlocked
        | EventKind::NodeSkipped
        | EventKind::RunFailed
        | EventKind::RunCancelled => lookup(locale, "runs.code", detail),
        _ => lookup(locale, "runs.note", detail),
    }
}

pub(crate) fn run_tone(status: RunStatus) -> Tone {
    match status {
        RunStatus::Queued | RunStatus::Cancelled => Tone::Neutral,
        RunStatus::Running => Tone::Info,
        RunStatus::AwaitingApproval | RunStatus::Interrupted => Tone::Warning,
        RunStatus::Succeeded => Tone::Success,
        RunStatus::Failed => Tone::Danger,
    }
}

pub(crate) fn status_label(locale: Locale, status: RunStatus) -> String {
    lookup(locale, "runs.status", status_key(status))
}

/// The status badge of a run, where a blocked one says so.
pub(crate) fn run_badge(locale: Locale, status: RunStatus, blocked: bool) -> (Tone, String) {
    if blocked {
        let label = lookup(locale, "runs.status", "blocked");
        return (Tone::Danger, label);
    }
    (run_tone(status), status_label(locale, status))
}

/// What a run spent. Zero from a client that reports no cost is not a price, so it says so.
pub(crate) fn run_cost(locale: Locale, usd: f64, unreported: bool) -> String {
    if unreported && usd == 0.0 {
        locale.text("threads.usage.cost_unavailable").to_owned()
    } else {
        money(usd)
    }
}

pub(crate) fn format_money(usd: f64) -> String {
    money(usd)
}

pub(crate) fn format_minute(iso: &str) -> String {
    minute(iso)
}

pub(crate) fn node_tone(status: NodeStatus) -> Tone {
    match status {
        NodeStatus::Pending | NodeStatus::Skipped => Tone::Neutral,
        NodeStatus::Ready | NodeStatus::Running => Tone::Info,
        NodeStatus::AwaitingApproval | NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume => {
            Tone::Warning
        }
        NodeStatus::Succeeded => Tone::Success,
        NodeStatus::Failed | NodeStatus::Blocked => Tone::Danger,
    }
}

/// `2026-05-01T12:30:45Z` as `2026-05-01 12:30`.
pub(super) fn minute(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
}

/// `2026-05-01T12:30:45Z` as `12:30:45`.
pub(super) fn clock(iso: &str) -> String {
    iso.get(11..19).unwrap_or(iso).to_owned()
}

pub(super) fn money(usd: f64) -> String {
    format!("${usd:.2}")
}

pub(super) fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

/// The cost a run may reach: the flow's own budget can only tighten the project's.
pub(super) fn cost_limit(run: &Run) -> f64 {
    run.budget
        .max_cost_per_task
        .min(run.flow.settings.budget_usd)
}

/// A client other than Claude Code does not report its cost.
fn reports_cost(provider: &str) -> bool {
    provider == "claude-code"
}

pub(crate) fn cost_unreported(run: &Run) -> bool {
    run.flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Agent)
        .filter_map(|n| {
            run.profiles
                .iter()
                .find(|p| Some(&p.id) == n.profile_id.as_ref())
        })
        .any(|p| !reports_cost(&p.model_policy.provider))
}

/// The step to show a log for when the operator has not picked one: the one that is
/// running, else one that needs attention, else the last that finished.
pub(super) fn default_node(run: &Run) -> Option<String> {
    let first = |status| run.nodes.iter().find(|n| n.status == status);
    first(NodeStatus::Running)
        .or_else(|| first(NodeStatus::Blocked))
        .or_else(|| first(NodeStatus::AwaitingApproval))
        .or_else(|| first(NodeStatus::AwaitingAnswer))
        .or_else(|| first(NodeStatus::AwaitingResume))
        .or_else(|| {
            run.nodes
                .iter()
                .rev()
                .find(|n| n.round > 0 || n.launched > 0)
        })
        .map(|n| n.node_id.clone())
}
