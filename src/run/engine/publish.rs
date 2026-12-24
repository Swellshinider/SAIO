//! The source control step: what it does with the run branch and the remote.

use super::*;
use crate::run::dynamic::Refusal;

/// The most a join reports of what it changed.
const MAX_CHANGES_BYTES: usize = 64 * 1024;

/// The changed files and patch of the run branch in `dir` against `base`. Best effort: empty
/// when Git cannot tell.
pub(super) fn changes_text(vcs: &dyn Vcs, dir: &std::path::Path, base: &str) -> String {
    let read = || -> std::result::Result<String, Failure> {
        let files = vcs.changes(dir, base)?.files;
        let mut text = String::new();
        for f in &files {
            let (kind, added, deleted) = (f.kind, f.additions, f.deletions);
            text.push_str(&format!("{kind:?} {} +{added} -{deleted}\n", f.path));
        }
        for f in &files {
            if text.len() >= MAX_CHANGES_BYTES {
                break;
            }
            text.push_str(&vcs.file_diff(dir, base, &f.path)?.text);
        }
        text.truncate(text.floor_char_boundary(MAX_CHANGES_BYTES));
        Ok(text)
    };
    read().unwrap_or_default()
}

/// What a source control step needs before it, looked at by `dynamic::check`.
pub(in crate::run) fn check(
    nodes: &[FlowNode],
    profiles: &[AgentProfile],
) -> std::result::Result<(), Refusal> {
    for node in nodes.iter().filter(|n| n.kind == NodeKind::SourceControl) {
        let before = work_before(nodes, nodes, &node.id);
        let publishes = |n: &&FlowNode| n.kind == NodeKind::SourceControl && n.config.opens_pr();
        let changes_files = |n: &&FlowNode| {
            n.kind == NodeKind::Agent
                && profiles
                    .iter()
                    .any(|p| Some(&p.id) == n.profile_id.as_ref() && writes(p))
        };
        let rule = if !joins(node) && !before.iter().any(publishes) {
            "merge_needs_publish"
        } else if !before.iter().any(changes_files) {
            "publish_needs_writer"
        } else {
            continue;
        };
        return Err(Refusal {
            node: node.id.clone(),
            rule,
        });
    }
    Ok(())
}

impl Engine {
    /// First look at the remote, so a push or pull request that already
    /// happened is not asked for again.
    pub(super) fn launch_remote(
        &mut self,
        run: &mut Run,
        i: usize,
        node: &FlowNode,
    ) -> Result<bool> {
        let round = self.begin_single(run, i, node)?;
        self.stage_remote(run, node, round);
        Ok(true)
    }

    pub(super) fn stage_remote(&mut self, run: &Run, node: &FlowNode, round: u32) {
        let launch = Launch::Remote {
            branch: run.branch.clone(),
            base: run.base_commit.clone(),
            merge: node.config.merges(),
            pull_request: node.config.opens_pr(),
        };
        self.stage_single(run, node, round, launch);
    }

    /// What the source control step found on the remote decides what it asks.
    pub(super) fn after_remote(&mut self, run: &mut Run, i: usize, remote: Remote) -> Result<()> {
        let id = run.nodes[i].node_id.clone();
        let config = flow_node(run, i)?.config;
        run.nodes[i].publishing.head = remote.head.filter(|_| !config.skip_approval);
        if remote.drift {
            self.drift(run, &id, "push")?;
        }
        // A push seen on the remote may hold any step's merge commit.
        if remote.pushed {
            forget_rewords(run);
        }
        let mut reconciled = vec![(remote.merged, "merge")];
        if config.commits() {
            reconciled.insert(0, (remote.pushed, "push"));
            reconciled.insert(1, (remote.pull_request, "pull_request"));
        }
        for (done, what) in reconciled {
            if done {
                let kind = EventKind::Reconciled;
                self.event(run, Actor::System, kind, Some(&id), Some(what))?;
            }
        }
        if config.pushes() && !remote.pushed {
            self.ask(run, i, ApprovalAction::Push)
        } else if config.opens_pr() && !remote.pull_request {
            self.ask(run, i, ApprovalAction::OpenPullRequest)
        } else if remote.merged {
            // A merge of an earlier step's pull request is taken to have passed its checks.
            if (config.waits_ci() || !config.commits()) && run.nodes[i].ci_passed.is_none() {
                run.nodes[i].ci_passed = Some(true);
            }
            self.after_merge_or_sync(run, i)
        } else if config.waits_ci() || config.merges() {
            self.proceed_to_ci_or_merge(run, i)
        } else {
            run.nodes[i].finished += 1;
            self.node_succeeded(run, i)
        }
    }

    pub(super) fn proceed_to_ci_or_merge(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let config = flow_node(run, i)?.config;
        if config.waits_ci() {
            let id = run.nodes[i].node_id.clone();
            self.event(run, Actor::System, EventKind::CiWaiting, Some(&id), None)?;
            self.start_ci_wait(run, i)
        } else {
            self.ask(run, i, ApprovalAction::MergePullRequest)
        }
    }

    pub(super) fn start_ci_wait(&mut self, run: &mut Run, i: usize) -> Result<()> {
        let node = flow_node(run, i)?;
        let poll_seconds = node.config.ci_poll_seconds.min(3600);
        let timeout_minutes = node
            .config
            .ci_timeout_minutes
            .map(|minutes| minutes.clamp(1, 24 * 60));
        let timeout_seconds = timeout_minutes.map(|minutes| u64::from(minutes) * 60);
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
            timeout_minutes.map(|minutes| minutes.saturating_mul(60)),
            cancel,
        );
        self.stage(flight, launch);
        Ok(())
    }

    pub(super) fn after_merge_or_sync(&mut self, run: &mut Run, i: usize) -> Result<()> {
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
    pub(super) fn ask(&mut self, run: &mut Run, i: usize, action: ApprovalAction) -> Result<()> {
        let config = flow_node(run, i)?.config;
        if config.skip_approval {
            return self.start_effect(run, i, action);
        }
        self.request_node_approval(run, i, action, config.expiry_hours)
    }

    /// Does just the one effect: a push, a pull request or its merge.
    pub(super) fn start_effect(
        &mut self,
        run: &mut Run,
        i: usize,
        action: ApprovalAction,
    ) -> Result<()> {
        let node = flow_node(run, i)?;
        let launch = match action {
            ApprovalAction::Push => {
                forget_rewords(run);
                Launch::Push {
                    branch: run.branch.clone(),
                    force: node.config.force_push,
                    pull_request: node.config.opens_pr(),
                    approved: run.nodes[i].publishing.head.clone(),
                }
            }
            ApprovalAction::MergePullRequest => Launch::Merge {
                branch: run.branch.clone(),
                method: node.config.merge_method,
            },
            _ => {
                let text = publication(run, &node.id);
                Launch::PullRequest {
                    branch: run.branch.clone(),
                    base: run.base_branch.clone(),
                    title: text.title,
                    body: text.body,
                }
            }
        };
        run.nodes[i].status = NodeStatus::Running;
        let round = run.nodes[i].round;
        self.stage_single(run, &node, round, launch);
        Ok(())
    }
}
