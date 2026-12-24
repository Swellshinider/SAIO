//! Pure view models of a run (single source of truth for the UI and tests).

use super::*;

// ---- Pure presentation helpers (single source of truth for UI & tests) -----

/// Whether a step left anything to read: plan items, or a report that is not blank.
fn has_output(state: &NodeState) -> bool {
    !state.items.is_empty() || state.reports.iter().any(|r| !r.trim().is_empty())
}

/// The steps whose output stands for what `deps` produced: a dependency that produced something,
/// or else the steps behind it, the way the prompt of a step reads its ancestors.
fn sources<'a>(run: &'a Run, deps: &[String]) -> Vec<&'a NodeState> {
    fn walk<'a>(
        run: &'a Run,
        deps: &[String],
        seen: &mut Vec<String>,
        out: &mut Vec<&'a NodeState>,
    ) {
        for dep in deps {
            if seen.contains(dep) {
                continue;
            }
            seen.push(dep.clone());
            match run.node(dep) {
                Some(state) if has_output(state) => out.push(state),
                _ => {
                    if let Some(node) = run.flow.nodes.iter().find(|n| n.id == *dep) {
                        walk(run, &node.depends_on, seen, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(run, deps, &mut Vec::new(), &mut out);
    out
}

/// A plan item's description as plain text, cut at `SHOWN_DESCRIPTION` characters, and whether
/// it was cut.
pub(super) fn bounded_description(text: &str) -> (String, bool) {
    let head: String = text.chars().take(SHOWN_DESCRIPTION).collect();
    let lines: Vec<String> = head.lines().map(logs::plain).collect();
    (lines.join("\n"), text.chars().count() > SHOWN_DESCRIPTION)
}

/// Clean plain-text header notices for up to `FAILURE_NOTICES` failing/blocked steps, plus an
/// optional overflow note.
pub(crate) fn header_failure_notices(locale: Locale, run: &Run) -> (Vec<String>, Option<String>) {
    let failing: Vec<(&NodeState, &String)> = run
        .nodes
        .iter()
        .filter(|n| matches!(n.status, NodeStatus::Blocked | NodeStatus::Failed))
        .filter_map(|n| n.failure.as_ref().map(|code| (n, code)))
        .collect();
    let notices = failing
        .iter()
        .take(FAILURE_NOTICES)
        .map(|(node, code)| {
            locale.format(
                "runs.failure.node",
                &[
                    ("node", &logs::plain(&node.node_id)),
                    ("cause", &super::conflict::failure_text(locale, node, code)),
                ],
            )
        })
        .collect();
    let more = (failing.len() > FAILURE_NOTICES).then(|| {
        let count = (failing.len() - FAILURE_NOTICES).to_string();
        locale.format("runs.failure.more", &[("count", &count)])
    });
    (notices, more)
}

pub(super) fn header_meta_text(locale: Locale, run: &Run) -> String {
    let mut meta = vec![format!(
        "{}: {}",
        locale.text("runs.meta.started"),
        minute(&run.created_at)
    )];
    if let Some(at) = &run.finished_at {
        meta.push(format!(
            "{}: {}",
            locale.text("runs.meta.finished"),
            minute(at)
        ));
    }
    if !run.branch.is_empty() {
        meta.push(format!(
            "{}: {}",
            locale.text("runs.meta.branch"),
            run.branch
        ));
    }
    if !run.base_commit.is_empty() {
        let base: String = run.base_commit.chars().take(10).collect();
        meta.push(format!("{}: {base}", locale.text("runs.meta.base")));
    }
    meta.join(" · ")
}

pub(crate) struct PlanItemView {
    pub(crate) fold_key: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) cut_note: Option<String>,
    pub(crate) paths_line: Option<String>,
}

pub(crate) enum ApprovalBlock {
    Plan {
        heading: String,
        summary: Option<String>,
        items: Vec<PlanItemView>,
        more_items: Option<String>,
    },
    RawReport {
        node_heading: String,
        fold_key: String,
        raw_label: String,
        raw_text: String,
    },
    MoreReports(String),
}

pub(crate) struct ApprovalSubjectView {
    pub(crate) pr_title: Option<String>,
    pub(crate) step_line: Option<String>,
    /// The text that is about to leave the machine, as (label, plain text).
    pub(crate) publication: Vec<(String, String)>,
    pub(crate) blocks: Vec<ApprovalBlock>,
    pub(crate) no_output: Option<String>,
    pub(crate) budget_used: Option<String>,
}

fn build_plan_block(
    locale: Locale,
    node_id: &str,
    summary: Option<&str>,
    items: &[(&str, &str, &[String])],
    key_prefix: &str,
) -> ApprovalBlock {
    let clean_node = logs::plain(node_id);
    let heading = locale.format("runs.approvals.plan", &[("node", &clean_node)]);
    let summary = summary.map(logs::plain);
    let max_desc = SHOWN_DESCRIPTION.to_string();
    let built_items = items
        .iter()
        .take(MAX_PLAN_ITEMS)
        .enumerate()
        .map(|(n, (title, description, paths))| {
            let clean_title: String = format!("{}. {}", n + 1, logs::plain(title))
                .chars()
                .take(SHOWN_TITLE)
                .collect();
            let (desc, cut) = bounded_description(description);
            let cut_note = cut.then(|| locale.format("runs.text.cut", &[("count", &max_desc)]));
            let paths_line = (!paths.is_empty()).then(|| {
                let list: Vec<String> = paths.iter().map(|p| logs::plain(p)).collect();
                locale.format("runs.approvals.item_paths", &[("paths", &list.join(", "))])
            });
            PlanItemView {
                fold_key: format!("{key_prefix}:item:{n}"),
                title: clean_title,
                description: desc,
                cut_note,
                paths_line,
            }
        })
        .collect();
    let more_items = (items.len() > MAX_PLAN_ITEMS).then(|| {
        let count = (items.len() - MAX_PLAN_ITEMS).to_string();
        locale.format("runs.approvals.more_items", &[("count", &count)])
    });
    ApprovalBlock::Plan {
        heading,
        summary,
        items: built_items,
        more_items,
    }
}

pub(crate) fn build_approval_subject(
    locale: Locale,
    run: &Run,
    approval: &Approval,
) -> ApprovalSubjectView {
    let mut view = ApprovalSubjectView {
        pr_title: None,
        step_line: None,
        publication: Vec::new(),
        blocks: Vec::new(),
        no_output: None,
        budget_used: None,
    };

    match approval.action {
        ApprovalAction::Push | ApprovalAction::OpenPullRequest => {
            publication_of(locale, run, approval, &mut view);
        }
        ApprovalAction::MergePullRequest => {
            // The pull request may be an earlier step's: its title is the one an agent wrote.
            let written = run.nodes.iter().rev().find_map(|n| {
                let text = n.publishing.text.as_ref()?;
                Some(text.title.clone())
            });
            let title = logs::plain(&written.unwrap_or_else(|| run.display_title()));
            view.pr_title = Some(locale.format("runs.approvals.pr_title", &[("title", &title)]));
        }
        ApprovalAction::ApplyFiles | ApprovalAction::ResolveFileConflict => {
            if let Some(node_id) = approval.node_id.as_deref() {
                let matching: Vec<&PendingFileWrite> = run
                    .file_changes
                    .iter()
                    .filter(|f| {
                        f.node_id == node_id
                            && matches!(
                                f.status,
                                FileWriteStatus::AwaitingReview | FileWriteStatus::Conflict
                            )
                    })
                    .collect();
                if !matching.is_empty() {
                    let count = matching.len().to_string();
                    view.step_line =
                        Some(locale.format("runs.approvals.files_count", &[("count", &count)]));
                    for write in matching.iter().take(SHOWN_REPORTS) {
                        let fold_key =
                            format!("run:{}:ap:{}:file:{}", run.id, approval.id, write.rel_path);
                        let raw_label = if write.status == FileWriteStatus::Conflict {
                            locale.text("runs.file.conflict").to_owned()
                        } else {
                            locale.text("runs.file.awaiting_review").to_owned()
                        };
                        view.blocks.push(ApprovalBlock::RawReport {
                            node_heading: logs::plain(&write.rel_path),
                            fold_key,
                            raw_label,
                            raw_text: logs::plain(&write.diff),
                        });
                    }
                }
            }
        }
        ApprovalAction::Budget => {}
        ApprovalAction::ReviewConflict => {
            let conflict = approval.node_id.as_deref().and_then(|id| run.node(id));
            if let Some(conflict) = conflict.and_then(|n| n.conflict.as_ref()) {
                let files: Vec<String> = conflict
                    .files
                    .iter()
                    .take(SHOWN_ITEMS)
                    .map(|f| logs::plain(&f.path))
                    .collect();
                let mut files = files.join(", ");
                let more = conflict.files.len().saturating_sub(SHOWN_ITEMS);
                if more > 0 {
                    let count = more.to_string();
                    let more = locale.format("runs.conflict.more", &[("count", &count)]);
                    files = format!("{files} {more}");
                }
                view.step_line =
                    Some(locale.format("runs.conflict.review_files", &[("files", &files)]));
            }
        }
        ApprovalAction::Gate | ApprovalAction::StartNode => {
            if let Some(node) = approval
                .node_id
                .as_ref()
                .and_then(|id| run.flow.nodes.iter().find(|n| n.id == *id))
            {
                if approval.action == ApprovalAction::StartNode {
                    let kind = lookup(locale, "workflows.kind", node.kind.key());
                    let agent = node
                        .profile_id
                        .as_ref()
                        .and_then(|id| run.profiles.iter().find(|p| p.id == *id))
                        .map_or(String::new(), |p| format!(" ({})", logs::plain(&p.name)));
                    view.step_line = Some(locale.format(
                        "runs.approvals.step",
                        &[("kind", &format!("{kind}{agent}"))],
                    ));
                }
                let mut drawn = false;
                for src in sources(run, &node.depends_on) {
                    let base = format!("run:{}:ap:{}:{}", run.id, approval.id, src.node_id);
                    if !src.items.is_empty() {
                        let items: Vec<(&str, &str, &[String])> = src
                            .items
                            .iter()
                            .map(|i| (i.title.as_str(), i.description.as_str(), i.paths.as_slice()))
                            .collect();
                        view.blocks.push(build_plan_block(
                            locale,
                            &src.node_id,
                            None,
                            &items,
                            &base,
                        ));
                        drawn = true;
                        continue;
                    }
                    let reports: Vec<&String> = src
                        .reports
                        .iter()
                        .filter(|r| !r.trim().is_empty())
                        .collect();
                    for (n, text) in reports.iter().take(SHOWN_REPORTS).enumerate() {
                        let rep_key = format!("{base}:rep:{n}");
                        if let Ok(Report::Plan(plan)) = report::validate(report::PLAN, text) {
                            let items: Vec<(&str, &str, &[String])> = plan
                                .items
                                .iter()
                                .map(|i| {
                                    (i.title.as_str(), i.description.as_str(), i.paths.as_slice())
                                })
                                .collect();
                            view.blocks.push(build_plan_block(
                                locale,
                                &src.node_id,
                                Some(&plan.summary),
                                &items,
                                &rep_key,
                            ));
                        } else {
                            view.blocks.push(ApprovalBlock::RawReport {
                                node_heading: logs::plain(&src.node_id),
                                fold_key: rep_key,
                                raw_label: locale.text("runs.approvals.raw").to_owned(),
                                raw_text: (*text).clone(),
                            });
                        }
                    }
                    if reports.len() > SHOWN_REPORTS {
                        let count = (reports.len() - SHOWN_REPORTS).to_string();
                        view.blocks.push(ApprovalBlock::MoreReports(
                            locale.format("runs.approvals.more_reports", &[("count", &count)]),
                        ));
                    }
                    if !reports.is_empty() {
                        drawn = true;
                    }
                }
                if !drawn && !node.depends_on.is_empty() {
                    view.no_output = Some(locale.text("runs.approvals.no_output").to_owned());
                }
            }
        }
    }

    if matches!(
        approval.action,
        ApprovalAction::Budget
            | ApprovalAction::OpenPullRequest
            | ApprovalAction::Push
            | ApprovalAction::MergePullRequest
    ) {
        let used = money(run.totals.cost_usd);
        view.budget_used = Some(match run.cost_limit() {
            Some(limit) => locale.format(
                "runs.approvals.budget_used",
                &[("used", &used), ("limit", &money(limit))],
            ),
            None => locale.format("runs.approvals.budget_used_unlimited", &[("used", &used)]),
        });
    }

    view
}

/// The commit message, title and description of the step asking to push or to open the pull
/// request.
fn publication_of(locale: Locale, run: &Run, approval: &Approval, view: &mut ApprovalSubjectView) {
    let Some(id) = approval.node_id.as_deref() else {
        return;
    };
    let opens = run
        .flow_node(id)
        .is_some_and(|n| n.kind == NodeKind::SourceControl && n.config.opens_pr());
    let text = crate::run::publication(run, id);
    if let Some(message) = text.commit_message {
        view.publication.push((
            locale.text("runs.approvals.commit_message").to_owned(),
            logs::plain(&message),
        ));
    }
    if opens || approval.action == ApprovalAction::OpenPullRequest {
        let title = logs::plain(&text.title);
        view.pr_title = Some(locale.format("runs.approvals.pr_title", &[("title", &title)]));
        let (mut body, cut) = bounded_description(&text.body);
        if cut {
            let max = SHOWN_DESCRIPTION.to_string();
            body.push('\n');
            body.push_str(&locale.format("runs.text.cut", &[("count", &max)]));
        }
        view.publication
            .push((locale.text("runs.approvals.pr_body").to_owned(), body));
    }
}

pub(super) struct DynamicStepView {
    pub(super) node_id: String,
    pub(super) decision: Option<String>,
    pub(super) items_header: Option<String>,
    pub(super) items: Vec<String>,
    pub(super) more_items: Option<String>,
    pub(super) skipped: Option<String>,
}

pub(super) fn build_dynamic_steps(locale: Locale, run: &Run) -> Vec<DynamicStepView> {
    let shown =
        |text: &str, max: usize| -> String { logs::plain(text).chars().take(max).collect() };
    run.nodes
        .iter()
        .filter(|n| n.decision.is_some() || !n.items.is_empty() || n.skip_reason.is_some())
        .map(|node| {
            let decision = node.decision.as_ref().map(|d| {
                let branch_label = run
                    .flow_node(&node.node_id)
                    .filter(|n| n.kind == NodeKind::Condition)
                    .and_then(|n| {
                        n.config
                            .condition
                            .branches
                            .iter()
                            .find(|b| b.when == d.choice && !b.label.trim().is_empty())
                            .map(|b| b.label.as_str())
                    })
                    .unwrap_or(&d.choice);
                let choice = shown(branch_label, SHOWN_TITLE);
                match d.count {
                    Some(count) => locale.format(
                        "runs.dynamic.decision_count",
                        &[("choice", &choice), ("count", &count.to_string())],
                    ),
                    None => locale.format("runs.dynamic.decision", &[("choice", &choice)]),
                }
            });
            let (items_header, items, more_items) = if node.items.is_empty() {
                (None, Vec::new(), None)
            } else {
                let count = node.items.len().to_string();
                let header = locale.format("runs.dynamic.items", &[("count", &count)]);
                let listed = node
                    .items
                    .iter()
                    .take(SHOWN_ITEMS)
                    .enumerate()
                    .map(|(n, item)| format!("{}. {}", n + 1, shown(&item.title, SHOWN_TITLE)))
                    .collect();
                let more = node.items.len().saturating_sub(SHOWN_ITEMS);
                let more_line = (more > 0).then(|| {
                    let count = more.to_string();
                    locale.format("runs.dynamic.more", &[("count", &count)])
                });
                (Some(header), listed, more_line)
            };
            let skipped = node.skip_reason.as_ref().map(|reason| {
                let reason = lookup(locale, "runs.code", reason);
                locale.format("runs.dynamic.skipped", &[("reason", &reason)])
            });
            DynamicStepView {
                node_id: node.node_id.clone(),
                decision,
                items_header,
                items,
                more_items,
                skipped,
            }
        })
        .collect()
}

pub(super) fn test_step_finished(node: &NodeState) -> bool {
    matches!(
        node.status,
        NodeStatus::Succeeded | NodeStatus::Failed | NodeStatus::Blocked
    )
}

/// What one agent step of a finished run answered, as plain lines.
pub(crate) struct StepResult {
    pub node: String,
    pub lines: Vec<String>,
    pub cut: bool,
}

/// The answers of a run that succeeded, in flow order, for the conversation that started it.
pub(crate) fn build_run_result(locale: Locale, run: &Run) -> Vec<StepResult> {
    if run.status != RunStatus::Succeeded {
        return Vec::new();
    }
    run.flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Agent)
        .filter_map(|n| run.node(&n.id))
        .filter_map(|state| {
            let text: Vec<String> = state
                .reports
                .iter()
                .take(SHOWN_REPORTS)
                .map(|report| report_answer(locale, report))
                .filter(|answer| !answer.trim().is_empty())
                .collect();
            let text = text.join("\n");
            let lines: Vec<String> = text
                .lines()
                .take(SHOWN_RAW_LINES)
                .map(logs::plain)
                .collect();
            let cut = state.reports.len() > SHOWN_REPORTS || text.lines().count() > lines.len();
            (!lines.is_empty() || cut).then(|| StepResult {
                node: logs::plain(&state.node_id),
                cut,
                lines,
            })
        })
        .collect()
}

/// A report's summary, or a review's verdict and findings. Anything else is shown as it is.
fn report_answer(locale: Locale, report: &str) -> String {
    let value = serde_json::from_str::<serde_json::Value>(report).unwrap_or_default();
    if let Some(summary) = value["summary"].as_str() {
        return summary.to_owned();
    }
    let Some(verdict) = value["verdict"].as_str() else {
        return report.to_owned();
    };
    let mut lines = vec![lookup(locale, "runs.verdict", verdict)];
    let findings = value["findings"].as_array().into_iter().flatten();
    lines.extend(
        findings
            .filter_map(|f| f["message"].as_str())
            .map(|message| format!("- {message}")),
    );
    lines.join("\n")
}

pub(crate) fn format_raw_report_lines(raw: &str) -> (Vec<String>, bool) {
    let pretty = serde_json::from_str::<serde_json::Value>(raw)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| raw.to_owned());
    let total = pretty.lines().count();
    let lines = pretty
        .lines()
        .take(SHOWN_RAW_LINES)
        .map(logs::plain)
        .collect();
    (lines, total > SHOWN_RAW_LINES)
}
