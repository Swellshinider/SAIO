use super::*;

impl Store {
    pub fn subagent(&self, id: &str) -> Result<SubagentRun> {
        self.get(SUBAGENT, id)
    }

    pub fn save_subagent(&self, subagent: &SubagentRun) -> Result<()> {
        self.put(SUBAGENT, &subagent.id, subagent)
    }

    /// All subagents spawned by `parent_thread_id`, oldest first.
    /// Corrupted documents are skipped leniently.
    pub fn subagents_for_thread(&self, parent_thread_id: &str) -> Result<Vec<SubagentRun>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.parent_thread_id') = ?2 ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![SUBAGENT, parent_thread_id], |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(sub) = serde_json::from_str::<SubagentRun>(&row?) {
                out.push(sub);
            }
        }
        Ok(out)
    }

    /// Ordered transcript items of one subagent, skipping unreadable documents leniently.
    pub fn subagent_items_lenient(&self, subagent_id: &str) -> Result<(Vec<ThreadItem>, usize)> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![SUBAGENT_ITEM, subagent_id], |row| {
            row.get::<_, String>(0)
        })?;
        let (mut items, mut skipped) = (Vec::new(), 0);
        for row in rows {
            match serde_json::from_str::<ThreadItem>(&row?) {
                Ok(item) => items.push(item),
                Err(_) => skipped += 1,
            }
        }
        items.sort_by_key(|i| i.seq);
        Ok((items, skipped))
    }

    pub fn save_subagent_item(&self, item: &ThreadItem) -> Result<()> {
        self.put(SUBAGENT_ITEM, &item.id, item)
    }

    pub fn next_subagent_seq(&self, subagent_id: &str) -> Result<u64> {
        let max_seq: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(CAST(json_extract(data, '$.seq') AS INTEGER))
                 FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END",
                params![SUBAGENT_ITEM, subagent_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(max_seq.map_or(1, |n| u64::try_from(n).unwrap_or(0).saturating_add(1)))
    }

    /// Deletes every subagent record and transcript owned by `parent_thread_id`.
    /// Intended to be called inside `delete_thread`'s transaction.
    pub(super) fn delete_subagents_for_thread(&self, parent_thread_id: &str) -> Result<()> {
        let subs = self.subagents_for_thread(parent_thread_id)?;
        for sub in subs {
            self.conn.execute(
                "DELETE FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END",
                params![SUBAGENT_ITEM, sub.id],
            )?;
            self.remove(SUBAGENT, &sub.id)?;
        }
        Ok(())
    }

    /// Marks every active subagent as `Interrupted` and closes any open streaming/running
    /// items inside its transcript. Called inside `interrupt_threads` on project open.
    pub(super) fn interrupt_subagents(&self, now: &str) -> Result<Vec<String>> {
        let mut parents = Vec::new();
        for mut sub in self.list_lenient::<SubagentRun>(SUBAGENT)?.0 {
            if !sub.status.is_active() {
                continue;
            }
            let (mut items, _) = self.subagent_items_lenient(&sub.id)?;
            for item in &mut items {
                let mut dirty = false;
                match &mut item.kind {
                    ThreadItemKind::AgentMessage { streaming, .. }
                    | ThreadItemKind::Reasoning { streaming, .. }
                        if *streaming =>
                    {
                        *streaming = false;
                        dirty = true;
                    }
                    ThreadItemKind::ToolCall { state, .. } if *state == ToolItemState::Running => {
                        *state = ToolItemState::Failed;
                        dirty = true;
                    }
                    _ => {}
                }
                if dirty {
                    self.save_subagent_item(item)?;
                }
            }
            sub.status = SubagentStatus::Interrupted;
            sub.updated_at = now.to_owned();
            sub.finished_at = Some(now.to_owned());
            self.save_subagent(&sub)?;
            if !parents.contains(&sub.parent_thread_id) {
                parents.push(sub.parent_thread_id);
            }
        }
        Ok(parents)
    }
}
