//! Bounded, sanitized, redacted Markdown exports: a conversation transcript and a run summary.
//!
//! All text passes through SAIO's redactor and control/invisible-character stripping before
//! formatting so secrets, terminal escapes, and bidi override characters never reach the
//! clipboard. Raw contents of `@file` attachments are never persisted and never exported:
//! only their relative workspace paths appear. A run summary holds the run's facts and each
//! step's outcome, never its reports or logs.

use std::fmt::Write as _;

use crate::i18n::Locale;
use crate::model::{
    GitJobAction, GitJobStatus, Run, Thread, ThreadApprovalAction, ThreadItem, ThreadItemKind,
};
use crate::run::redact::Redactor;
use crate::run::session::{sanitize_line, sanitize_multiline};

/// Maximum UTF-8 byte length of an exported transcript (512 KiB).
pub const MAX_EXPORT_BYTES: usize = 512 * 1024;
/// Maximum character length of a single exported line or summary field.
const MAX_LINE_CHARS: usize = 400;
/// Maximum character length of a single exported body block (operator/agent/reasoning).
const MAX_BODY_CHARS: usize = 32_000;

/// Formats `thread` and its ordered `items` as a bounded, redacted Markdown document.
pub fn format_thread_markdown(thread: &Thread, items: &[ThreadItem], locale: Locale) -> String {
    let redactor = Redactor::new(std::iter::empty());
    let clean_line = |text: &str| sanitize_line(&redactor, text, MAX_LINE_CHARS);
    let clean_body = |text: &str| sanitize_multiline(&redactor, text, MAX_BODY_CHARS);

    let title = if thread.title.trim().is_empty() {
        locale.text("threads.untitled").to_owned()
    } else {
        clean_line(&thread.title)
    };
    let status = locale
        .text(&format!("threads.status.{}", thread.status.key()))
        .to_owned();
    let location = locale
        .text(&format!("threads.location.{}", thread.location.key()))
        .to_owned();
    let profile = clean_line(&thread.profile_name);
    let model = clean_line(thread.effective_model());

    let mut out = String::new();
    let _ = writeln!(out, "# {title}\n");
    let _ = writeln!(
        out,
        "- {}: {profile} (`{model}`)",
        locale.text("threads.composer.agent")
    );
    let _ = writeln!(
        out,
        "- {}: {location}",
        locale.text("threads.inspector.location")
    );
    let _ = writeln!(out, "- {}: {status}", locale.text("threads.export.status"));
    if let Some(branch) = thread.worktree_branch.as_deref() {
        let _ = writeln!(
            out,
            "- {}: `{}`",
            locale.text("threads.inspector.branch"),
            clean_line(branch)
        );
    }
    let _ = writeln!(
        out,
        "- {}: {}\n",
        locale.text("threads.export.updated"),
        clean_line(&thread.updated_at)
    );

    let truncated_note = format!("\n---\n\n_{}_\n", locale.text("threads.export.truncated"));
    let budget = MAX_EXPORT_BYTES.saturating_sub(truncated_note.len());
    let mut truncated = false;

    for item in items {
        let mut block = String::new();
        match &item.kind {
            ThreadItemKind::OperatorMessage { text, attachments } => {
                let _ = writeln!(block, "## {}\n", locale.text("threads.export.you"));
                if !attachments.is_empty() {
                    let _ = writeln!(block, "**{}:**", locale.text("threads.export.attachments"));
                    for att in attachments {
                        let path = clean_line(&att.path);
                        if att.truncated {
                            let _ = writeln!(
                                block,
                                "- `{path}` ({})",
                                locale.text("threads.files.truncated")
                            );
                        } else {
                            let _ = writeln!(block, "- `{path}`");
                        }
                    }
                    block.push('\n');
                }
                let body = clean_body(text);
                if !body.trim().is_empty() {
                    block.push_str(body.trim_end());
                    block.push_str("\n\n");
                }
            }
            ThreadItemKind::AgentMessage { text, .. } => {
                let _ = writeln!(block, "## {profile}\n");
                let body = clean_body(text);
                if !body.trim().is_empty() {
                    block.push_str(body.trim_end());
                    block.push_str("\n\n");
                }
            }
            ThreadItemKind::Reasoning { summary, .. } => {
                let body = clean_body(summary);
                if !body.trim().is_empty() {
                    let _ = writeln!(block, "> **{}**", locale.text("threads.item.reasoning"));
                    for line in body.trim_end().lines() {
                        let _ = writeln!(block, "> {line}");
                    }
                    block.push('\n');
                }
            }
            ThreadItemKind::ToolCall {
                name,
                summary,
                state,
                ..
            } => {
                let state_label = locale
                    .text(&format!("threads.tool.{}", state.key()))
                    .to_owned();
                let name = clean_line(name);
                let summary = clean_line(summary);
                let tool_label = locale.text("threads.export.tool");
                if summary.is_empty() {
                    let _ = writeln!(block, "- {tool_label} `{name}` ({state_label})\n");
                } else {
                    let _ = writeln!(
                        block,
                        "- {tool_label} `{name}` ({state_label}): {summary}\n"
                    );
                }
            }
            ThreadItemKind::FileChange { path, kind, .. } => {
                let kind_label = locale
                    .text(&format!("threads.file.{}", kind.key()))
                    .to_owned();
                let _ = writeln!(block, "- {kind_label}: `{}`\n", clean_line(path));
            }
            ThreadItemKind::Approval {
                action,
                description,
                status,
                ..
            } => {
                let action_label = locale
                    .text(&format!("threads.approval.action.{}", action.key()))
                    .to_owned();
                let status_label = locale
                    .text(&format!("threads.approval.status.{}", status.key()))
                    .to_owned();
                let target = approval_target(action);
                let desc = clean_line(description);
                let detail = if !desc.is_empty() {
                    desc
                } else {
                    clean_line(target)
                };
                if detail.is_empty() {
                    let _ = writeln!(block, "- {action_label} [{status_label}]\n");
                } else {
                    let _ = writeln!(block, "- {action_label} [{status_label}]: {detail}\n");
                }
            }
            ThreadItemKind::GitJob {
                action,
                branch,
                status,
                detail,
                ..
            } => {
                let action_label = match action {
                    GitJobAction::Push => locale.text("threads.git.push"),
                    GitJobAction::PullRequest => locale.text("threads.git.pull_request"),
                };
                let status_key = match status {
                    GitJobStatus::Pending => "pending",
                    GitJobStatus::Approved => "approved",
                    GitJobStatus::Denied => "denied",
                    GitJobStatus::Done => "done",
                    GitJobStatus::Failed => "failed",
                    GitJobStatus::Withdrawn => "withdrawn",
                };
                let status_label = locale
                    .text(&format!("threads.git.status.{status_key}"))
                    .to_owned();
                let branch = clean_line(branch);
                match detail.as_deref().map(clean_line).filter(|d| !d.is_empty()) {
                    Some(note) => {
                        let _ = writeln!(
                            block,
                            "- {action_label} `{branch}` [{status_label}]: {note}\n"
                        );
                    }
                    None => {
                        let _ = writeln!(block, "- {action_label} `{branch}` [{status_label}]\n");
                    }
                }
            }
            ThreadItemKind::RunCard { run_id } => {
                let card = locale.format("threads.run_card", &[("id", &clean_line(run_id))]);
                let _ = writeln!(block, "- {card}\n");
            }
            ThreadItemKind::SubagentCard { subagent_id } => {
                let card = locale.format(
                    "threads.subagent.export_card",
                    &[("id", &clean_line(subagent_id))],
                );
                let _ = writeln!(block, "- {card}\n");
            }
            ThreadItemKind::SubagentNotification {
                title,
                status,
                summary,
                ..
            } => {
                let status_label = locale
                    .text(&format!("threads.subagent.status.{}", status.key()))
                    .to_owned();
                let title = clean_line(title);
                let summary = clean_line(summary);
                let heading = locale.format(
                    "threads.subagent.wakeup_notice",
                    &[("title", &title), ("status", &status_label)],
                );
                if summary.is_empty() {
                    let _ = writeln!(block, "- {heading}\n");
                } else {
                    let _ = writeln!(block, "- {heading}: {summary}\n");
                }
            }
            ThreadItemKind::PlanProposal { status, .. } => {
                let plan_label = locale.text("threads.export.plan");
                let status_label = locale
                    .text(&format!("threads.plan.status.{}", status.key()))
                    .to_owned();
                let _ = writeln!(block, "- {plan_label} [{status_label}]\n");
            }
            ThreadItemKind::Error { code, detail } => {
                let code_clean = clean_line(code);
                let code_key = format!("error.{code_clean}");
                let translated = locale.text(&code_key);
                let msg = if translated == code_key {
                    code_clean
                } else {
                    translated.to_owned()
                };
                match detail.as_deref().map(clean_line).filter(|d| !d.is_empty()) {
                    Some(d) => {
                        let _ = writeln!(
                            block,
                            "- **{}:** {msg} ({d})\n",
                            locale.text("threads.export.error")
                        );
                    }
                    None => {
                        let _ = writeln!(
                            block,
                            "- **{}:** {msg}\n",
                            locale.text("threads.export.error")
                        );
                    }
                }
            }
            ThreadItemKind::TurnSummary { .. } => {}
        }

        if block.is_empty() {
            continue;
        }
        if out.len().saturating_add(block.len()) > budget {
            let remaining = budget.saturating_sub(out.len());
            if remaining > 0 {
                let cut = floor_char_boundary(&block, remaining);
                out.push_str(&block[..cut]);
            }
            truncated = true;
            break;
        }
        out.push_str(&block);
    }

    if truncated {
        out.push_str(&truncated_note);
    }
    out
}

/// Formats the outcome of `run` as a short, redacted Markdown summary: what it was, how it
/// ended, what it cost and what each step did. Reports and logs are not included.
pub fn format_run_markdown(run: &Run, locale: Locale) -> String {
    let redactor = Redactor::new(std::iter::empty());
    let line = |text: &str| sanitize_line(&redactor, text, MAX_LINE_CHARS);
    let cost = if run.totals.cost_usd == 0.0 && run.cost_unreported() {
        locale.text("threads.usage.cost_unavailable").to_owned()
    } else {
        format!("${:.2}", run.totals.cost_usd)
    };
    let seconds = run.totals.runtime_seconds;

    let mut out = format!("# {}\n\n", line(&run.display_title()));
    let mut fact = |label: &str, value: String| {
        let _ = writeln!(out, "- {}: {value}", locale.text(label));
    };
    // The run header says "Blocked" for a run that waits only on a blocked step.
    let status = if run.is_blocked() {
        "blocked"
    } else {
        run.status.key()
    };
    fact(
        "runs.export.status",
        locale.text(&format!("runs.status.{status}")).to_owned(),
    );
    fact("runs.export.workflow", line(&run.flow.name));
    fact("runs.meta.started", line(&run.created_at));
    if let Some(at) = &run.finished_at {
        fact("runs.meta.finished", line(at));
    }
    if !run.branch.is_empty() {
        fact("runs.meta.branch", format!("`{}`", line(&run.branch)));
    }
    if !run.base_commit.is_empty() {
        let base: String = run.base_commit.chars().take(10).collect();
        fact("runs.meta.base", format!("`{}`", line(&base)));
    }
    if let Some(cause) = &run.cause {
        fact("runs.export.cause", format!("`{}`", line(cause)));
    }
    fact("runs.totals.cost", cost);
    fact("runs.totals.tokens", run.totals.tokens.to_string());
    fact("runs.totals.agent_runs", run.totals.agent_runs.to_string());
    fact(
        "runs.totals.runtime",
        format!("{}m {:02}s", seconds / 60, seconds % 60),
    );

    let _ = writeln!(out, "\n## {}\n", locale.text("runs.export.steps"));
    for (index, node) in run.nodes.iter().enumerate() {
        let flow_node = run.flow_node(&node.node_id);
        let kind = flow_node.map_or(String::new(), |n| {
            locale
                .text(&format!("workflows.kind.{}", n.kind.key()))
                .to_owned()
        });
        let agent = flow_node
            .and_then(|n| n.profile_id.as_ref())
            .and_then(|id| run.profiles.iter().find(|p| p.id == *id))
            .map_or(String::new(), |p| format!(" ({})", line(&p.name)));
        let _ = write!(
            out,
            "{}. **{}{agent}**: {}",
            index + 1,
            if kind.is_empty() {
                line(&node.node_id)
            } else {
                kind
            },
            locale.text(&format!("runs.node_status.{}", node.status.key())),
        );
        if let Some(verdict) = node.verdict {
            let key = match verdict {
                crate::model::Verdict::Approved => "approved",
                crate::model::Verdict::ChangesRequested => "changes_requested",
            };
            let _ = write!(out, ", {}", locale.text(&format!("runs.verdict.{key}")));
        }
        if let Some(code) = &node.failure {
            let _ = write!(out, ", `{}`", line(code));
        }
        out.push('\n');
    }
    out
}

fn approval_target(action: &ThreadApprovalAction) -> &str {
    match action {
        ThreadApprovalAction::WriteFile { path } | ThreadApprovalAction::DeleteFile { path } => {
            path
        }
        ThreadApprovalAction::ExecCommand { command } => command,
        ThreadApprovalAction::NetworkAccess { host } => host,
        ThreadApprovalAction::ToolCall { summary, .. } => summary,
    }
}

fn floor_char_boundary(text: &str, max_bytes: usize) -> usize {
    if max_bytes >= text.len() {
        return text.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ExecutionLocation, FileAttachment, FileChangeKind, PermissionMode, PlanProposalStatus,
        ThreadBudget, ThreadStatus, ThreadUsage, ToolItemState,
    };

    fn sample_thread() -> Thread {
        Thread {
            id: "th-1".into(),
            title: "Audit \u{202E}secrets".into(),
            title_is_default: false,
            profile_id: "ag-1".into(),
            profile_name: "Builder".into(),
            provider_id: "claude-code".into(),
            profile_model: "claude-sonnet-4-5".into(),
            model_override: None,
            effort: Default::default(),
            location: ExecutionLocation::Worktree,
            permission_mode: PermissionMode::Ask,
            chat_mode: crate::model::ChatMode::Project,
            skill_overrides: Default::default(),
            instruction_overrides: Default::default(),
            task_id: None,
            status: ThreadStatus::Idle,
            active_turn: 0,
            session: None,
            usage: ThreadUsage::default(),
            budget: ThreadBudget::default(),
            worktree_branch: Some("saio/th-1/th-1".into()),
            base_commit: Some("abc1234".into()),
            base_branch: Some("main".into()),
            worktree_checkpoint: None,
            queued_messages: Vec::new(),
            archived: false,
            created_at: "2026-12-09T08:00:00Z".into(),
            updated_at: "2026-12-09T08:05:00Z".into(),
            last_turn_at: None,
        }
    }

    #[test]
    fn formats_transcript_with_redaction_sanitization_and_attachment_paths_only() {
        let thread = sample_thread();
        let items = vec![
            ThreadItem {
                id: "ti-1".into(),
                thread_id: "th-1".into(),
                turn: 1,
                seq: 1,
                created_at: "2026-12-09T08:01:00Z".into(),
                kind: ThreadItemKind::OperatorMessage {
                    text: "Check token=sk-ant-api03-1234567890abcdefghijklmnop \x1b[31mnow\x1b[0m"
                        .into(),
                    attachments: vec![FileAttachment {
                        path: "src/main.rs".into(),
                        truncated: false,
                    }],
                },
            },
            ThreadItem {
                id: "ti-2".into(),
                thread_id: "th-1".into(),
                turn: 1,
                seq: 2,
                created_at: "2026-12-09T08:02:00Z".into(),
                kind: ThreadItemKind::AgentMessage {
                    text: "Found issue with ghp_1234567890abcdefghij1234567890abcdef".into(),
                    streaming: false,
                },
            },
            ThreadItem {
                id: "ti-3".into(),
                thread_id: "th-1".into(),
                turn: 1,
                seq: 3,
                created_at: "2026-12-09T08:02:30Z".into(),
                kind: ThreadItemKind::ToolCall {
                    call_id: "c1".into(),
                    name: "Read".into(),
                    summary: "src/main.rs".into(),
                    input: "secret=should-not-appear".into(),
                    output: Some("raw output".into()),
                    state: ToolItemState::Done,
                },
            },
            ThreadItem {
                id: "ti-4".into(),
                thread_id: "th-1".into(),
                turn: 1,
                seq: 4,
                created_at: "2026-12-09T08:03:00Z".into(),
                kind: ThreadItemKind::FileChange {
                    path: "src/main.rs".into(),
                    kind: FileChangeKind::Modified,
                    diff: Some("+secret".into()),
                },
            },
            ThreadItem {
                id: "ti-5".into(),
                thread_id: "th-1".into(),
                turn: 1,
                seq: 5,
                created_at: "2026-12-09T08:04:00Z".into(),
                kind: ThreadItemKind::PlanProposal {
                    proposal_id: "pp-1".into(),
                    turn: 1,
                    status: PlanProposalStatus::Approved,
                    decided_at: Some("2026-12-09T08:04:30Z".into()),
                    build_profile_id: Some("ag-1".into()),
                },
            },
        ];

        let md = format_thread_markdown(&thread, &items, Locale::English);
        assert!(md.contains("# Audit secrets"));
        assert!(!md.contains('\u{202E}'));
        assert!(!md.contains("\x1b[31m"));
        assert!(!md.contains("sk-ant-api03-"));
        assert!(!md.contains("ghp_1234567890"));
        assert!(!md.contains("should-not-appear"));
        assert!(md.contains("[redacted]"));
        assert!(md.contains("`src/main.rs`"));
        assert!(md.contains("`saio/th-1/th-1`"));
        assert!(md.contains("Tool `Read`"));
        assert!(md.contains("- Plan [Approved]"));

        // Non-English exports use localized Status, Updated, and Tool labels.
        let pt_md = format_thread_markdown(&thread, &items, Locale::PortugueseBrazil);
        assert!(!pt_md.contains("- Updated:"));
        assert!(!pt_md.contains("- Tool `"));
        assert!(pt_md.contains(Locale::PortugueseBrazil.text("threads.export.updated")));
        assert!(pt_md.contains(Locale::PortugueseBrazil.text("threads.export.tool")));
    }

    #[test]
    fn enforces_max_export_byte_bound() {
        let thread = sample_thread();
        let huge = "a".repeat(30_000);
        let items: Vec<ThreadItem> = (0..30)
            .map(|i| ThreadItem {
                id: format!("ti-{i}"),
                thread_id: "th-1".into(),
                turn: i + 1,
                seq: u64::from(i) + 1,
                created_at: "2026-12-09T08:01:00Z".into(),
                kind: ThreadItemKind::AgentMessage {
                    text: huge.clone(),
                    streaming: false,
                },
            })
            .collect();

        let md = format_thread_markdown(&thread, &items, Locale::English);
        assert!(md.len() <= MAX_EXPORT_BYTES);
        assert!(md.contains(Locale::English.text("threads.export.truncated")));
    }
}
