//! What a worker thread runs for a job, outside any transaction.

use super::*;

/// What a worker thread does. Git work happens here, never in a transaction.
pub(in crate::run) enum Launch {
    /// A worktree, the agent, then a commit (a writer) or a discard (the rest).
    Agent {
        job: Box<AgentJob>,
        tree: TreeSpec,
        commit: Option<Author>,
        continuation: Option<Continuation>,
    },
    Tests {
        job: TestJob,
        tree: TreeSpec,
    },
    /// The run branch with the worker branches merged into it.
    Integration {
        tree: TreeSpec,
        base: String,
    },
    /// What the remote already has, before anything is pushed.
    Remote {
        branch: String,
        base: String,
        merge: bool,
    },
    Push {
        branch: String,
        force: bool,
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
        timeout_seconds: u64,
    },
    Merge {
        branch: String,
        method: MergeMethod,
    },
    BaseSync {
        base_branch: String,
    },
}

pub(in crate::run) struct Continuation {
    pub(super) checkpoint: Option<String>,
    pub(super) prompt: String,
    pub(super) reported_cost_usd: f64,
    pub(super) interrupted: bool,
}

impl Launch {
    pub(super) fn kind(&self) -> JobKind {
        match self {
            Self::Agent { .. } => JobKind::Agent,
            Self::Tests { .. } => JobKind::Tests,
            Self::Integration { .. } => JobKind::Integration,
            Self::Remote { .. } => JobKind::Remote,
            Self::Push { .. } => JobKind::Push,
            Self::PullRequest { .. } => JobKind::PullRequest,
            Self::CiWait { .. } => JobKind::CiWait,
            Self::Merge { .. } => JobKind::Merge,
            Self::BaseSync { .. } => JobKind::BaseSync,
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
        } => Outcome::Agent((|| -> std::result::Result<AgentResult, AgentFailure> {
            // A stop that came before this thread started leaves nothing behind.
            if stopped() {
                if let Some(continuation) = continuation.filter(|c| c.interrupted) {
                    return Err(AgentFailure {
                        checkpoint: continuation.checkpoint,
                        session: job.session.map(String::into_boxed_str),
                        .."cancelled".into()
                    });
                }
                return Err("cancelled".into());
            }
            let interrupted = continuation.as_ref().is_some_and(|c| c.interrupted);
            job.workdir = if interrupted {
                let checkpoint = continuation
                    .as_ref()
                    .and_then(|c| c.checkpoint.as_deref())
                    .ok_or("session_unavailable")?;
                vcs.resume_existing_worktree(&tree, checkpoint)
                    .map_err(|_| "session_unavailable")?
            } else if let Some(continuation) = &continuation {
                vcs.resume_worktree(&tree, continuation.checkpoint.as_deref())?
            } else {
                vcs.worktree(&tree)?
            };
            if job.recovery_checkpoint.is_some() {
                job.recovery_checkpoint = Some(vcs.checkpoint_worktree(&job.workdir)?);
            }
            let mut previous_cost_usd = 0.0;
            if let Some(continuation) = continuation {
                if job
                    .session
                    .as_deref()
                    .is_some_and(|id| backend.session_available(&job, id))
                {
                    job.prompt = continuation.prompt;
                    previous_cost_usd = continuation.reported_cost_usd;
                } else if interrupted {
                    return Err("session_unavailable".into());
                } else {
                    job.session = None;
                }
            }
            // The backend sees the stop signal at once, so once it is made it is called.
            let mut result = backend.run_agent(&job);
            if backend.cumulative_session_cost(&job) {
                match &mut result {
                    Ok(result) => {
                        result.reported_session_cost_usd =
                            cumulative_cost(&mut result.cost_usd, previous_cost_usd);
                    }
                    Err(failure) => {
                        failure.reported_session_cost_usd =
                            cumulative_cost(&mut failure.cost_usd, previous_cost_usd);
                    }
                }
            }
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
                    if matches!(
                        failure.code,
                        "session_interrupted" | "session_unavailable" | "cancelled"
                    ) && job.recovery_checkpoint.is_some()
                    {
                        failure.checkpoint = job.recovery_checkpoint.clone();
                    }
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
                    code: "cancelled",
                    cost_usd: result.cost_usd,
                    tokens: result.tokens,
                    usage: result.usage,
                    checkpoint: job.recovery_checkpoint,
                    session: result.session.map(String::into_boxed_str),
                    reported_session_cost_usd: result.reported_session_cost_usd,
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
        Launch::Tests { mut job, tree } => Outcome::Tests((|| {
            if stopped() {
                return Err("cancelled");
            }
            job.workdir = vcs.worktree(&tree)?;
            backend.run_tests(&job)
        })()),
        Launch::Integration { tree, base } => Outcome::Integration((|| {
            let drift = moved(&base)?;
            if stopped() {
                return Err("cancelled");
            }
            vcs.worktree(&tree)?;
            Ok(drift)
        })()),
        Launch::Remote {
            branch,
            base,
            merge,
        } => Outcome::Remote((|| {
            let drift = moved(&base)?;
            // Asked first: GitHub may delete a merged branch, which would look unpushed.
            let merged = merge && vcs.pull_request_merged(&branch)?;
            let pushed = merged || vcs.remote_has(&branch)?;
            let pull_request = merged || (pushed && vcs.pull_request_exists(&branch)?);
            Ok(Remote {
                drift,
                pushed,
                pull_request,
                merged,
            })
        })()),
        Launch::Push { branch, force } => Outcome::Push((|| {
            if stopped() {
                return Err("cancelled");
            }
            // Repeating it after an interruption must not push twice.
            if !vcs.remote_has(&branch)? {
                vcs.push(&branch, force)?;
            }
            let pr_exists = vcs.pull_request_exists(&branch).unwrap_or(false);
            Ok(pr_exists)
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
            let started = Instant::now();
            let start_clock = backend.seconds();
            loop {
                if stopped() {
                    return Err("cancelled");
                }
                match vcs.pr_checks(&branch)? {
                    PrChecksStatus::Passed => return Ok(PrChecksStatus::Passed),
                    PrChecksStatus::Failed { summary } => {
                        return Ok(PrChecksStatus::Failed { summary });
                    }
                    PrChecksStatus::Pending => {}
                }
                let elapsed = started
                    .elapsed()
                    .as_secs()
                    .max(backend.seconds().saturating_sub(start_clock));
                if elapsed >= timeout_seconds {
                    return Err("ci_timeout");
                }
                if poll_seconds == 0 {
                    thread::yield_now();
                    continue;
                }
                let remaining = timeout_seconds.saturating_sub(elapsed);
                let wait = Duration::from_secs(u64::from(poll_seconds).min(remaining));
                let wake = Instant::now() + wait;
                while Instant::now() < wake {
                    if stopped() {
                        return Err("cancelled");
                    }
                    if backend.seconds().saturating_sub(start_clock) >= timeout_seconds {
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
    }
}
