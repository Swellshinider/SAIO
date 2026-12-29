//! What a worker thread runs for a job, outside any transaction.

use super::*;

/// What a worker thread does. Git work happens here, never in a transaction.
pub(in crate::run) enum Launch {
    /// A worktree (or directory snapshot), the agent, then a commit / file collection / discard.
    Agent {
        job: Box<AgentJob>,
        tree: TreeSpec,
        commit: Option<Author>,
        continuation: Option<Continuation>,
        workspace_mode: WorkspaceMode,
        file_output: FileOutputPolicy,
    },
    Tests {
        job: TestJob,
        tree: TreeSpec,
        workspace_mode: WorkspaceMode,
        denied_paths: Vec<String>,
    },
    /// The run branch with the worker branches merged into it.
    Integration {
        tree: TreeSpec,
        base: String,
        /// Also report what the run branch changes.
        changes: bool,
    },
    /// An agent resolving a join's conflict in its open worktree. It never makes, commits
    /// or discards the tree.
    Resolve {
        job: Box<AgentJob>,
        /// The run branch.
        branch: String,
        conflict: MergeConflict,
    },
    /// Commits a resolved conflict and merges what is left.
    Conclude {
        run_id: String,
        branch: String,
        conflict: MergeConflict,
        base: String,
        changes: bool,
    },
    /// What the remote already has, before anything is pushed.
    Remote {
        branch: String,
        base: String,
        merge: bool,
        /// The step has a pull request of its own, so it is looked for.
        pull_request: bool,
    },
    Push {
        branch: String,
        force: bool,
        /// Ask whether a pull request exists, which needs `gh`.
        pull_request: bool,
        /// Where the branch was when the push was approved: moved on, nothing is sent.
        approved: Option<String>,
    },
    /// Replace the message of the merge commit a join made.
    Reword {
        branch: String,
        commit: String,
        message: String,
    },
    PullRequest {
        branch: String,
        /// The branch it targets, empty for the repository's default.
        base: String,
        title: String,
        body: String,
    },
    CiWait {
        branch: String,
        poll_seconds: u32,
        timeout_seconds: Option<u64>,
    },
    Merge {
        branch: String,
        method: MergeMethod,
    },
    BaseSync {
        base_branch: String,
    },
    Action {
        job: Box<crate::run::nodes::ActionJob>,
        effect_id: String,
    },
}

pub(in crate::run) struct Continuation {
    pub(super) checkpoint: Option<String>,
}

impl Launch {
    pub(super) fn kind(&self) -> JobKind {
        match self {
            Self::Agent { .. } => JobKind::Agent,
            Self::Tests { .. } => JobKind::Tests,
            Self::Integration { .. } | Self::Conclude { .. } => JobKind::Integration,
            Self::Resolve { .. } => JobKind::Agent,
            Self::Remote { .. } => JobKind::Remote,
            Self::Push { .. } => JobKind::Push,
            Self::PullRequest { .. } => JobKind::PullRequest,
            Self::CiWait { .. } => JobKind::CiWait,
            Self::Merge { .. } => JobKind::Merge,
            Self::BaseSync { .. } => JobKind::BaseSync,
            Self::Action { .. } => JobKind::Action,
            Self::Reword { .. } => JobKind::Reword,
        }
    }
}

/// Runs one job to its outcome.
pub(in crate::run) fn execute(
    backend: &dyn Backend,
    vcs: &dyn Vcs,
    launch: Launch,
    cancel: &AtomicBool,
) -> Outcome {
    let moved = |base: &str| -> std::result::Result<bool, Failure> {
        Ok(!base.is_empty() && vcs.head()? != base)
    };
    let stopped = || cancel.load(Ordering::SeqCst);
    match launch {
        Launch::Agent {
            mut job,
            tree,
            commit,
            continuation,
            workspace_mode,
            file_output,
        } => Outcome::Agent((|| -> std::result::Result<AgentResult, AgentFailure> {
            // A stop that came before this thread started leaves nothing behind.
            if stopped() {
                return Err("cancelled".into());
            }
            if workspace_mode == WorkspaceMode::DirectorySnapshot {
                let root = backend.project_root().ok_or("worktree_failed")?;
                job.workdir = if continuation.is_some() {
                    crate::run::workspace::resume_workspace(
                        root,
                        &tree.run_id,
                        &tree.name,
                        &job.policy.denied_paths,
                    )?
                } else {
                    crate::run::workspace::create_workspace(
                        root,
                        &tree.run_id,
                        &tree.name,
                        &job.policy.denied_paths,
                    )?
                };
                let result = backend.run_agent(&job);
                let mut result = match result {
                    Ok(result) => result,
                    Err(mut failure) => {
                        if failure.code == LIMIT && !stopped() {
                            failure.checkpoint = Some(tree.name.clone());
                        }
                        return Err(failure);
                    }
                };
                if stopped() {
                    return Err(AgentFailure {
                        cost_usd: result.cost_usd,
                        tokens: result.tokens,
                        usage: result.usage,
                        .."cancelled".into()
                    });
                }
                if result.question.is_some() {
                    result.checkpoint = Some(tree.name.clone());
                } else if commit.is_some() {
                    let changes = crate::run::workspace::collect_workspace_changes(
                        root,
                        &tree.run_id,
                        &job.node_id,
                        &tree.name,
                        &job.workdir,
                        &job.policy.denied_paths,
                        file_output,
                    )
                    .map_err(|code| AgentFailure {
                        code,
                        cost_usd: result.cost_usd,
                        tokens: result.tokens,
                        usage: result.usage,
                        ..code.into()
                    })?;
                    result.file_changes = changes;
                }
                return Ok(result);
            }
            job.workdir = if let Some(continuation) = continuation {
                vcs.resume_worktree(&tree, continuation.checkpoint.as_deref())?
            } else {
                vcs.worktree(&tree)?
            };
            // The backend sees the stop signal at once, so once it is made it is called.
            let result = backend.run_agent(&job);
            // Commits a writer's work and says where to continue from.
            let keep = |dir: &std::path::Path| -> std::result::Result<String, Failure> {
                if let Some(author) = &commit {
                    let message = format!("saio: {} {}", tree.run_id, tree.name);
                    vcs.commit(dir, author, &message)?;
                }
                vcs.checkpoint_worktree(dir)
            };
            let mut result = match result {
                Ok(result) => result,
                Err(mut failure) => {
                    if failure.code == LIMIT && !stopped() {
                        match keep(&job.workdir) {
                            Ok(checkpoint) => failure.checkpoint = Some(checkpoint),
                            Err(code) => failure.code = code,
                        }
                    }
                    return Err(failure);
                }
            };
            if stopped() {
                return Err(AgentFailure {
                    cost_usd: result.cost_usd,
                    tokens: result.tokens,
                    usage: result.usage,
                    .."cancelled".into()
                });
            }
            let kept = if result.question.is_some() {
                keep(&job.workdir).map(|checkpoint| result.checkpoint = Some(checkpoint))
            } else if let Some(author) = &commit {
                let message = format!("saio: {} {}", tree.run_id, tree.name);
                vcs.commit(&job.workdir, author, &message)
            } else {
                vcs.discard(&job.workdir)
            };
            // What the agent spent counts even when keeping its work failed.
            kept.map_err(|code| AgentFailure {
                code,
                cost_usd: result.cost_usd,
                tokens: result.tokens,
                usage: result.usage,
                ..code.into()
            })?;
            Ok(result)
        })()),
        Launch::Tests {
            mut job,
            tree,
            workspace_mode,
            denied_paths,
        } => Outcome::Tests((|| {
            if stopped() {
                return Err("cancelled");
            }
            job.workdir = if workspace_mode == WorkspaceMode::DirectorySnapshot {
                let root = backend.project_root().ok_or("worktree_failed")?;
                crate::run::workspace::create_workspace(
                    root,
                    &tree.run_id,
                    &tree.name,
                    &denied_paths,
                )?
            } else {
                vcs.worktree(&tree)?
            };
            backend.run_tests(&job)
        })()),
        Launch::Integration {
            tree,
            base,
            changes,
        } => Outcome::Integration((|| {
            let drift = moved(&base)?;
            if stopped() {
                return Err("cancelled");
            }
            // Where the run branch was, to tell the commit this join makes.
            let before = match &tree.start {
                Some(branch) if changes => vcs.branch_head(branch)?,
                _ => base.clone(),
            };
            let branch = tree.branch.clone().unwrap_or_default();
            let (dir, conflict) = vcs.join(&tree)?;
            let (changes, tip) = if changes && conflict.is_none() {
                let tip = vcs.branch_head(&branch)?;
                let tip = (tip != before).then_some(tip);
                (publish::changes_text(vcs, &dir, &base), tip)
            } else {
                (String::new(), None)
            };
            Ok(Joined {
                drift,
                changes,
                tip,
                conflict: conflict.map(Box::new),
            })
        })()),
        Launch::Conclude {
            run_id,
            branch,
            conflict,
            base,
            changes,
        } => Outcome::Integration((|| {
            let drift = moved(&base)?;
            if stopped() {
                return Err("cancelled");
            }
            let (dir, conflict) = vcs.conclude_merge(&run_id, &branch, &conflict)?;
            // A concluded merge is always a new commit.
            let (changes, tip) = if changes && conflict.is_none() {
                let tip = vcs.branch_head(&branch)?;
                (publish::changes_text(vcs, &dir, &base), Some(tip))
            } else {
                (String::new(), None)
            };
            Ok(Joined {
                drift,
                changes,
                tip,
                conflict: conflict.map(Box::new),
            })
        })()),
        Launch::Resolve {
            mut job,
            branch,
            conflict,
        } => Outcome::Agent((|| -> std::result::Result<AgentResult, AgentFailure> {
            if stopped() {
                return Err("cancelled".into());
            }
            job.workdir = vcs.conflict_tree(&job.run_id, &branch, &conflict)?;
            let result = backend.run_agent(&job)?;
            let checked = if stopped() {
                Err("cancelled")
            } else if result.question.is_some() {
                Err("invalid_report")
            } else {
                vcs.check_merge(&job.run_id, &branch, &conflict)
            };
            match checked {
                Ok(()) => Ok(result),
                Err(code) => Err(AgentFailure {
                    cost_usd: result.cost_usd,
                    tokens: result.tokens,
                    usage: result.usage,
                    ..code.into()
                }),
            }
        })()),
        Launch::Remote {
            branch,
            base,
            merge,
            pull_request: look,
        } => Outcome::Remote((|| {
            let drift = moved(&base)?;
            // Asked first: GitHub may delete a merged branch, which would look unpushed.
            let merged = merge && vcs.pull_request_merged(&branch)?;
            // Read before the push is asked for, which is bound to it.
            let head = (!merged).then(|| vcs.branch_head(&branch)).transpose()?;
            let pushed = merged || vcs.remote_has(&branch)?;
            let pull_request = merged || (look && pushed && vcs.pull_request_exists(&branch)?);
            Ok(Remote {
                head,
                drift,
                pushed,
                pull_request,
                merged,
            })
        })()),
        Launch::Push {
            branch,
            force,
            pull_request,
            approved,
        } => Outcome::Push((|| {
            if stopped() {
                return Err("cancelled");
            }
            // Repeating it after an interruption must not push twice.
            if !vcs.remote_has(&branch)? {
                match &approved {
                    Some(head) if vcs.branch_head(&branch)? != *head => {
                        return Err(APPROVAL_MOVED);
                    }
                    Some(head) => vcs.push_commit(&branch, head, force)?,
                    None => vcs.push(&branch, force)?,
                }
            }
            let pr_exists = pull_request && vcs.pull_request_exists(&branch).unwrap_or(false);
            Ok(pr_exists)
        })()),
        Launch::Reword {
            branch,
            commit,
            message,
        } => Outcome::Reword((|| {
            if stopped() {
                return Err("cancelled");
            }
            vcs.reword(&branch, &commit, &message)
        })()),
        Launch::PullRequest {
            branch,
            base,
            title,
            body,
        } => Outcome::PullRequest((|| {
            if stopped() {
                return Err("cancelled");
            }
            if !vcs.pull_request_exists(&branch)? {
                vcs.open_pull_request(&branch, &base, &title, &body)?;
            }
            Ok(())
        })()),
        Launch::CiWait {
            branch,
            poll_seconds,
            timeout_seconds,
        } => Outcome::CiWait((|| {
            const NO_CHECKS_GRACE_SECONDS: u64 = 60;
            let started = Instant::now();
            let start_clock = backend.seconds();
            let no_checks_limit = timeout_seconds.map_or(NO_CHECKS_GRACE_SECONDS, |max| {
                max.min(NO_CHECKS_GRACE_SECONDS)
            });
            let mut saw_checks = false;
            loop {
                if stopped() {
                    return Err("cancelled");
                }
                let no_checks = match vcs.pr_checks(&branch)? {
                    PrChecksStatus::Passed => return Ok(PrChecksStatus::Passed),
                    PrChecksStatus::Failed { summary } => {
                        return Ok(PrChecksStatus::Failed { summary });
                    }
                    PrChecksStatus::Pending => {
                        saw_checks = true;
                        false
                    }
                    PrChecksStatus::NoChecks => {
                        if saw_checks {
                            return Err("ci_check_failed");
                        }
                        true
                    }
                };
                let elapsed = started
                    .elapsed()
                    .as_secs()
                    .max(backend.seconds().saturating_sub(start_clock));
                if no_checks && elapsed >= no_checks_limit {
                    return Err("ci_check_failed");
                }
                if timeout_seconds.is_some_and(|max| elapsed >= max) {
                    return Err("ci_timeout");
                }
                if poll_seconds == 0 {
                    thread::yield_now();
                    continue;
                }
                let limit = if no_checks {
                    Some(no_checks_limit)
                } else {
                    timeout_seconds
                };
                let remaining = limit.map_or(u64::MAX, |max| max.saturating_sub(elapsed));
                let wait = Duration::from_secs(u64::from(poll_seconds).min(remaining));
                let wake = Instant::now() + wait;
                while Instant::now() < wake {
                    if stopped() {
                        return Err("cancelled");
                    }
                    let waited = backend.seconds().saturating_sub(start_clock);
                    if no_checks && waited >= no_checks_limit {
                        break;
                    }
                    if !no_checks && timeout_seconds.is_some_and(|max| waited >= max) {
                        return Err("ci_timeout");
                    }
                    let slice = wake
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(100));
                    if !slice.is_zero() {
                        thread::sleep(slice);
                    }
                }
            }
        })()),
        Launch::Merge { branch, method } => Outcome::Merge((|| {
            if stopped() {
                return Err("cancelled");
            }
            if !vcs.pull_request_merged(&branch)? {
                vcs.merge_pull_request(&branch, method)?;
            }
            Ok(())
        })()),
        Launch::BaseSync { base_branch } => Outcome::BaseSync((|| {
            if stopped() {
                return Err("cancelled");
            }
            vcs.sync_base_branch(&base_branch)
        })()),
        Launch::Action { job, effect_id } => {
            if stopped() {
                return Outcome::Action(Err((effect_id, "cancelled")));
            }
            match backend.execute_action(&job, cancel) {
                Ok(res) => Outcome::Action(Ok((effect_id, res))),
                Err(code) => Outcome::Action(Err((effect_id, code))),
            }
        }
    }
}
