//! Persistent FIFO queue for workflow run requests waiting on project or workflow limits.

use std::collections::HashSet;

use super::*;

impl Store {
    /// Queued run requests ordered oldest-first (`seq ASC`). Unreadable entries are skipped.
    pub fn run_queue(&self) -> Result<Vec<RunQueueEntry>> {
        let (mut entries, _) = self.list_lenient::<RunQueueEntry>(RUN_QUEUE)?;
        entries.sort_by_key(|e| (e.seq, e.id.clone()));
        Ok(entries)
    }

    /// Appends a request to the persistent queue, assigning the next monotonic sequence number.
    pub fn enqueue_run(&self, mut entry: RunQueueEntry) -> Result<RunQueueEntry> {
        let next_seq = self
            .run_queue()?
            .into_iter()
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        if entry.id.is_empty() {
            entry.id = self.new_id("rq")?;
        }
        entry.seq = next_seq;
        if entry.enqueued_at.is_empty() {
            entry.enqueued_at = self.now()?;
        }
        self.put(RUN_QUEUE, &entry.id, &entry)?;
        Ok(entry)
    }

    /// Tasks a queued start already holds. They stay `Open` until it is admitted.
    pub fn queued_task_ids(&self) -> Result<HashSet<String>> {
        let tasks = self.run_queue()?.into_iter().filter_map(|e| match e.task {
            QueuedTaskSource::Existing { task_id } => Some(task_id),
            QueuedTaskSource::None => None,
        });
        Ok(tasks.collect())
    }

    pub fn remove_queued_run(&self, queue_id: &str) -> Result<()> {
        self.remove(RUN_QUEUE, queue_id)
    }

    pub fn queue_state(&self) -> Result<QueueState> {
        Ok(self.find(SETTINGS, QUEUE_STATE_ID)?.unwrap_or_default())
    }

    pub fn set_queue_state(&self, state: &QueueState) -> Result<()> {
        self.put(SETTINGS, QUEUE_STATE_ID, state)
    }

    /// Checks whether a run of `flow_id` can start right now under the project's
    /// `Budget::max_concurrent_runs` and the workflow's optional per-project `max_concurrency`.
    pub fn can_admit_run(&self, flow_id: &str, exclude_run_id: Option<&str>) -> Result<bool> {
        let active = self.active_runs()?;
        let active_filtered: Vec<&Run> = active
            .iter()
            .filter(|r| exclude_run_id != Some(r.id.as_str()))
            .collect();
        let project_limit = self.budget()?.max_concurrent_runs.max(1) as usize;
        if active_filtered.len() >= project_limit {
            return Ok(false);
        }
        let flow_limit = self
            .workflow_binding(flow_id)?
            .and_then(|b| b.max_concurrency)
            .unwrap_or(project_limit as u32)
            .max(1) as usize;
        let flow_active = active_filtered
            .iter()
            .filter(|r| r.flow.id == flow_id)
            .count();
        Ok(flow_active < flow_limit)
    }

    /// Returns the oldest queued request eligible to start under current project and flow limits.
    pub fn next_eligible_queued(&self) -> Result<Option<RunQueueEntry>> {
        let queue = self.run_queue()?;
        for entry in queue {
            if self.can_admit_run(&entry.flow_id, entry.resume_run_id.as_deref())? {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }
}
