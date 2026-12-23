use super::*;

/// The newest runs of a project, see `Store::recent_runs`.
pub struct RecentRuns {
    pub runs: Vec<Run>,
    pub total: usize,
    pub skipped: usize,
}

impl Store {
    // ---- Runs ----------------------------------------------------------------
    //
    // ponytail: runs, events and approvals are listed whole and filtered in Rust.
    // One project holds a handful of runs; add a column or an index if that changes.

    /// Every run, for tests: the app reads `recent_runs` and `active_run`.
    #[cfg(test)]
    pub fn runs(&self) -> Result<Vec<Run>> {
        self.list(RUN)
    }

    /// Every stored run id in this project, without decoding JSON.
    pub fn run_ids(&self) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare("SELECT id FROM docs WHERE kind = ?1")?;
        let rows = statement.query_map(params![RUN], |row| row.get::<_, String>(0))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok(ids)
    }

    pub fn run(&self, id: &str) -> Result<Run> {
        let mut run: Run = self.get(RUN, id)?;
        for node in &mut run.nodes {
            node.restore_legacy_question(crate::run::redact_answer);
        }
        Ok(run)
    }

    pub fn save_run(&self, run: &Run) -> Result<()> {
        self.put(RUN, &run.id, run)
    }

    /// Runs the project has, readable or not, newest first, capped at `limit`. The runs that
    /// cannot be read are counted in `skipped`, and `total` counts every run document.
    pub fn recent_runs(&self, limit: usize) -> Result<RecentRuns> {
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM docs WHERE kind = ?1",
            params![RUN],
            |row| row.get(0),
        )?;
        let mut statement = self
            .conn
            .prepare("SELECT data FROM docs WHERE kind = ?1 ORDER BY rowid DESC LIMIT ?2")?;
        let rows =
            statement.query_map(params![RUN, limit as i64], |row| row.get::<_, String>(0))?;
        let (mut runs, mut skipped) = (Vec::new(), 0);
        for row in rows {
            match serde_json::from_str(&row?) {
                Ok(run) => runs.push(run),
                Err(_) => skipped += 1,
            }
        }
        Ok(RecentRuns {
            runs,
            total: usize::try_from(total).unwrap_or(0),
            skipped,
        })
    }

    /// Every run that still owns a slot in the project right now. The status is checked in SQL,
    /// so only active runs are decoded. An active run that cannot be decoded is an error, never
    /// silently ignored: something may own a concurrency slot.
    pub fn active_runs(&self) -> Result<Vec<Run>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('queued', 'running', 'awaiting_approval')
             ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![RUN], |row| row.get::<_, String>(0))?;
        let mut runs = Vec::new();
        for row in rows {
            let mut run: Run = serde_json::from_str(&row?)?;
            for node in &mut run.nodes {
                node.restore_legacy_question(crate::run::redact_answer);
            }
            runs.push(run);
        }
        Ok(runs)
    }

    /// The oldest run that owns a slot in the project right now, if any.
    pub fn active_run(&self) -> Result<Option<Run>> {
        Ok(self.active_runs()?.into_iter().next())
    }

    /// Time `hours` from now, in the same format as `now`.
    pub fn now_plus_hours(&self, hours: u32) -> Result<Iso8601> {
        Ok(self.conn.query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)",
            params![format!("+{hours} hours")],
            |row| row.get(0),
        )?)
    }

    pub fn add_event(
        &self,
        run_id: &str,
        actor: Actor,
        kind: EventKind,
        node_id: Option<&str>,
        detail: Option<&str>,
    ) -> Result<()> {
        let event = RunEvent {
            id: self.new_id("ev")?,
            run_id: run_id.to_owned(),
            at: self.now()?,
            actor,
            kind,
            node_id: node_id.map(str::to_owned),
            detail: detail.map(str::to_owned),
        };
        self.put(RUN_EVENT, &event.id, &event)
    }

    /// The documents of `kind` that belong to `run_id` (events and approvals), found in SQL so
    /// the other runs' are not read. One that cannot be read is skipped and counted.
    fn of_run<T: DeserializeOwned>(&self, kind: &str, run_id: &str) -> Result<(Vec<T>, usize)> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.run_id') = ?2 ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![kind, run_id], |row| row.get::<_, String>(0))?;
        let (mut items, mut skipped) = (Vec::new(), 0);
        for row in rows {
            match serde_json::from_str(&row?) {
                Ok(item) => items.push(item),
                Err(_) => skipped += 1,
            }
        }
        Ok((items, skipped))
    }

    /// The events of a run, for tests: the app reads `events_lenient`.
    #[cfg(test)]
    pub fn events(&self, run_id: &str) -> Result<Vec<RunEvent>> {
        match self.of_run(RUN_EVENT, run_id)? {
            (events, 0) => Ok(events),
            _ => Err(Error::Storage("an event cannot be read".into())),
        }
    }

    /// The events of a run that can be read, and how many could not.
    pub fn events_lenient(&self, run_id: &str) -> Result<(Vec<RunEvent>, usize)> {
        self.of_run(RUN_EVENT, run_id)
    }

    pub fn approval(&self, id: &str) -> Result<Approval> {
        self.get(APPROVAL, id)
    }

    pub fn save_approval(&self, approval: &Approval) -> Result<()> {
        self.put(APPROVAL, &approval.id, approval)
    }

    /// The approvals of a run, for tests: the app and the engine read `approvals_lenient`.
    #[cfg(test)]
    pub fn approvals(&self, run_id: &str) -> Result<Vec<Approval>> {
        match self.of_run(APPROVAL, run_id)? {
            (approvals, 0) => Ok(approvals),
            _ => Err(Error::Storage("an approval cannot be read".into())),
        }
    }

    /// The approvals of a run that can be read, and how many could not.
    pub fn approvals_lenient(&self, run_id: &str) -> Result<(Vec<Approval>, usize)> {
        self.of_run(APPROVAL, run_id)
    }

    /// Marks every active run `interrupted`. A run is active only while its
    /// process is alive, so this runs when a project opens, and on shutdown.
    /// Preserve saved questions. Unfinished turns restart with the retries they used. A pending
    /// approval is withdrawn and a budget hold is raised again at the threshold.
    fn interrupt_one_run(store: &Store, run: &mut Run) -> Result<()> {
        for node in &mut run.nodes {
            node.restore_legacy_question(crate::run::redact_answer);
            // A loop goes on from the item it is on. Its repeated steps restart like any other.
            if node.loop_pass.is_some() {
                continue;
            }
            // An open conflict outlives the process, with the edits made to it so far.
            if let Some(conflict) = &mut node.conflict {
                conflict.state = ConflictState::Open;
                node.status = NodeStatus::Blocked;
                node.failure.get_or_insert_with(|| "merge_conflict".into());
                node.approval_id = None;
                continue;
            }
            if !node.status.satisfies_dependents() && node.status != NodeStatus::Blocked {
                if node.status == NodeStatus::AwaitingAnswer
                    || (node.status == NodeStatus::Running
                        && !node.agent_instances.is_empty()
                        && node.agent_instances.iter().any(|instance| {
                            !instance.history.is_empty()
                                || instance.status == InstanceStatus::Finished
                                || instance.stopped_at_limit
                        }))
                {
                    for instance in &mut node.agent_instances {
                        if instance.status == InstanceStatus::Running {
                            // A process interrupted mid-turn cannot prove its remaining
                            // allowance. Its next launch is charged as a fresh start.
                            *instance = AgentInstance {
                                history: std::mem::take(&mut instance.history),
                                checkpoint: instance.checkpoint.take(),
                                resume_worktree: instance.resume_worktree,
                                started: true,
                                extra_limit: instance.extra_limit,
                                stopped_at_limit: instance.stopped_at_limit,
                                ..AgentInstance::default()
                            };
                        }
                    }
                    node.status = node.agent_status();
                    continue;
                }
                let attempts = node.attempts;
                node.reset_for_retry();
                node.attempts = attempts;
            }
        }
        if run.budget_approval.take().is_some() {
            run.budget_noticed = false;
        }
        run.status = RunStatus::Interrupted;
        run.updated_at = store.now()?;
        for mut approval in store.approvals_lenient(&run.id)?.0 {
            if approval.status == ApprovalStatus::Pending {
                approval.status = ApprovalStatus::Withdrawn;
                store.save_approval(&approval)?;
                let node = approval.node_id.as_deref();
                store.add_event(
                    &run.id,
                    Actor::System,
                    EventKind::ApprovalWithdrawn,
                    node,
                    None,
                )?;
            }
        }
        store.save_run(run)?;
        store.add_event(
            &run.id,
            Actor::System,
            EventKind::RunInterrupted,
            None,
            None,
        )
    }

    /// Marks a single active run as interrupted without affecting concurrent runs.
    pub fn interrupt_run(&self, run_id: &str) -> Result<bool> {
        self.atomic(|store| {
            let Some(mut run) = store.find::<Run>(RUN, run_id)? else {
                return Ok(false);
            };
            if !run.status.is_active() {
                return Ok(false);
            }
            Self::interrupt_one_run(store, &mut run)?;
            Ok(true)
        })
    }

    pub fn interrupt_runs(&self) -> Result<Vec<String>> {
        self.atomic(|store| {
            let mut changed = Vec::new();
            // A run this version cannot read is left as it is, so the project still opens.
            for mut run in store.list_lenient::<Run>(RUN)?.0 {
                if !run.status.is_active() {
                    continue;
                }
                Self::interrupt_one_run(store, &mut run)?;
                changed.push(run.id);
            }
            Ok(changed)
        })
    }
}
