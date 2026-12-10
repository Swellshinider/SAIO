//! Guided conversations: stage advance and the guide's transcript cards.

use super::*;

impl Worker {
    /// A new guide on the stages of the flow `flow_id`, or `flow_not_guided`.
    pub(super) fn new_guide(&self, flow_id: &str) -> Result<ThreadGuide> {
        let flow = self
            .store
            .flows()?
            .into_iter()
            .find(|f| f.id == flow_id)
            .ok_or(Error::Validation("not_found"))?;
        let stages =
            guide::guided_stages(&flow, &self.store.agents()?).map_err(Error::Validation)?;
        Ok(ThreadGuide {
            flow_id: flow.id,
            flow_name: flow.name,
            stages,
            current: 0,
            status: GuideStatus::Running,
            stage_turn: None,
            revision: None,
            item_id: None,
        })
    }

    pub(super) fn guide_action(&mut self, thread_id: &str, action: GuideAction) -> Result<()> {
        let thread = self.store.thread(thread_id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        let state = thread.guide.as_ref().map(|g| g.status);
        let active = thread.status.is_active()
            || self
                .sessions
                .get(thread_id)
                .is_some_and(|s| s.active_turn.is_some());
        match action {
            GuideAction::Start {
                flow_id,
                text,
                attachments,
            } => {
                if matches!(
                    state,
                    Some(GuideStatus::Running | GuideStatus::Waiting | GuideStatus::Paused)
                ) {
                    return Err(Error::Validation("guide_active"));
                }
                let guide = self.new_guide(&flow_id)?;
                self.send_message_inner(thread_id, &text, &attachments, None, Some(guide))
            }
            GuideAction::Approve { item_id } => {
                let Some(guide) = thread.guide.filter(|guide| {
                    !active
                        && state == Some(GuideStatus::Waiting)
                        && guide.item_id.as_deref() == Some(item_id.as_str())
                }) else {
                    return Err(Error::Validation("guide_state"));
                };
                // The guide stays waiting only if the start is refused before it is committed.
                // A failed send after that pauses it at the next stage; Continue runs it.
                self.apply_step(thread_id, guide.clone(), guide::next(&guide, true, true))
            }
            GuideAction::RequestChanges { item_id, text } => {
                let Some(mut guide) = thread.guide.filter(|guide| {
                    !active
                        && guide.status == GuideStatus::Waiting
                        && guide.item_id.as_deref() == Some(item_id.as_str())
                        && guide
                            .stages
                            .get(guide.current)
                            .is_some_and(|stage| stage.gate)
                }) else {
                    return Err(Error::Validation("guide_state"));
                };
                let text = text.trim();
                if text.is_empty() || text.chars().count() > crate::run::report::MAX_ANSWER {
                    return Err(Error::Validation("invalid_answer"));
                }
                let Some(previous) = guide.stages[..guide.current]
                    .iter()
                    .rposition(|stage| !stage.gate)
                else {
                    return Err(Error::Validation("guide_state"));
                };
                guide.current = previous;
                guide.status = GuideStatus::Running;
                guide.revision = Some(sanitize_multiline(
                    &self.redactor,
                    text,
                    crate::run::report::MAX_ANSWER,
                ));
                self.send_message_inner(thread_id, text, &[], None, Some(guide))
            }
            GuideAction::Continue => {
                let Some(mut guide) = thread.guide.filter(|_| state == Some(GuideStatus::Paused))
                else {
                    return Err(Error::Validation("guide_state"));
                };
                if guide.stages[guide.current].gate {
                    self.park_guide(thread_id, guide.current, GuideStatus::Waiting)?;
                    self.emit_changed(thread_id);
                    return Ok(());
                }
                guide.status = GuideStatus::Running;
                self.send_message_inner(thread_id, "", &[], None, Some(guide))
            }
            GuideAction::Cancel => {
                // The operator stops a running stage first, which pauses the guide.
                if active
                    || !matches!(
                        state,
                        Some(GuideStatus::Running | GuideStatus::Waiting | GuideStatus::Paused)
                    )
                {
                    return Err(Error::Validation("guide_state"));
                }
                self.end_guide(thread_id, GuideStatus::Cancelled)?;
                self.emit_changed(thread_id);
                Ok(())
            }
        }
    }

    /// Does what `guide::next` decided once a gate is approved.
    fn apply_step(&mut self, thread_id: &str, guide: ThreadGuide, step: Step) -> Result<()> {
        match step {
            Step::Dispatch(i) => {
                let mut next = guide;
                next.current = i;
                next.status = GuideStatus::Running;
                self.send_message_inner(thread_id, "", &[], None, Some(next))
            }
            step => self
                .store
                .atomic(|store| write_step(store, thread_id, &guide, step)),
        }
        .inspect(|()| self.emit_changed(thread_id))
    }

    /// A running guide waits at its stage (a failed, stopped or interrupted turn).
    pub(super) fn pause_guide(&self, thread_id: &str) {
        if let Ok(thread) = self.store.thread(thread_id)
            && let Some(guide) = thread.guide.filter(|g| g.status == GuideStatus::Running)
        {
            let _ = self.park_guide(thread_id, guide.current, GuideStatus::Paused);
        }
    }

    fn park_guide(&self, thread_id: &str, index: usize, status: GuideStatus) -> Result<()> {
        self.store
            .atomic(|store| park_guide_in(store, thread_id, index, status))
    }

    /// Ends the guide as `Done` or `Cancelled`; the conversation goes on as a normal chat.
    fn end_guide(&self, thread_id: &str, status: GuideStatus) -> Result<()> {
        self.store
            .atomic(|store| end_guide_in(store, thread_id, status))
    }
}

/// The operator's text and, for a guided stage, the stage prompt, as the agent gets them.
pub(super) fn stage_message(cleaned: &str, stage: Option<&ThreadGuide>) -> String {
    let Some(guide) = stage else {
        return cleaned.to_owned();
    };
    let prompt = guide::stage_prompt(
        &guide.stages[guide.current],
        guide.current,
        guide.stages.len(),
    );
    // Continuing a revision sends its feedback again without posting it again.
    let said = match &guide.revision {
        Some(feedback) if cleaned.is_empty() => feedback,
        _ => cleaned,
    };
    if said.is_empty() {
        prompt
    } else {
        format!("{said}\n\n{prompt}")
    }
}

/// The transcript card of the guide's current stage.
/// Makes stage `index` the current one with `status` (Waiting or Paused), finishing the card of
/// an earlier stage and adding one for this stage unless it already has one. Runs inside the
/// caller's transaction.
pub(super) fn park_guide_in(
    store: &Store,
    thread_id: &str,
    index: usize,
    status: GuideStatus,
) -> Result<()> {
    let mut thread = store.thread(thread_id)?;
    let Some(mut guide) = thread.guide.take() else {
        return Ok(());
    };
    let old = guide
        .item_id
        .as_deref()
        .and_then(|id| store.get::<ThreadItem>(crate::store::THREAD_ITEM, id).ok());
    if guide.current != index {
        guide.revision = None;
    }
    guide.current = index;
    guide.status = status;
    guide.stage_turn = None;
    let mut card = match old {
        Some(mut item)
            if matches!(
                &item.kind,
                ThreadItemKind::GuideStage { index: i, .. } if *i == index
            ) =>
        {
            // A reused card lists after the messages that came since.
            item.turn = thread.active_turn;
            item.seq = store.next_thread_seq(thread_id)?;
            item
        }
        old => {
            if let Some(old) = old {
                set_guide_item(store, &old.id, GuideStatus::Done)?;
            }
            ThreadItem {
                id: store.new_id("ti")?,
                thread_id: thread_id.to_owned(),
                turn: thread.active_turn,
                seq: store.next_thread_seq(thread_id)?,
                created_at: store.now()?,
                kind: stage_kind(&guide, status),
            }
        }
    };
    card.kind = stage_kind(&guide, status);
    store.save_thread_item(&card)?;
    guide.item_id = Some(card.id);
    thread.guide = Some(guide);
    thread.updated_at = store.now()?;
    store.save_thread(&thread)
}

/// `park_guide_in`'s counterpart for `Done` or `Cancelled`, inside the caller's transaction.
fn end_guide_in(store: &Store, thread_id: &str, status: GuideStatus) -> Result<()> {
    let mut thread = store.thread(thread_id)?;
    let Some(guide) = thread.guide.as_mut() else {
        return Ok(());
    };
    guide.status = status;
    guide.stage_turn = None;
    guide.revision = None;
    if let Some(id) = guide.item_id.as_deref() {
        set_guide_item(store, id, status)?;
    }
    thread.updated_at = store.now()?;
    store.save_thread(&thread)
}

/// Writes what `guide::next` decided for a finished stage or gate, inside the caller's
/// transaction. A `Dispatch` only parks the guide Paused at that stage: the caller starts it
/// once the transaction has committed.
pub(super) fn write_step(
    store: &Store,
    thread_id: &str,
    guide: &ThreadGuide,
    step: Step,
) -> Result<()> {
    match step {
        Step::Dispatch(i) => park_guide_in(store, thread_id, i, GuideStatus::Paused),
        Step::Gate(i) => park_guide_in(store, thread_id, i, GuideStatus::Waiting),
        Step::Done => end_guide_in(store, thread_id, GuideStatus::Done),
        // The stage ended cleanly with queued messages waiting (or the budget ran out): move on,
        // then let them run.
        Step::Pause if guide.current + 1 < guide.stages.len() => {
            park_guide_in(store, thread_id, guide.current + 1, GuideStatus::Paused)
        }
        Step::Pause => end_guide_in(store, thread_id, GuideStatus::Done),
    }
}

pub(super) fn stage_kind(guide: &ThreadGuide, status: GuideStatus) -> ThreadItemKind {
    let stage = &guide.stages[guide.current];
    let brief = if stage.gate {
        sanitize_multiline(
            &default_redactor(),
            stage.prompt.trim(),
            MAX_SESSION_INSTRUCTION_CHARS,
        )
    } else {
        String::new()
    };
    ThreadItemKind::GuideStage {
        index: guide.current,
        total: guide.stages.len(),
        title: stage.title.clone(),
        gate: stage.gate,
        status,
        brief,
    }
}

/// Sets the status of a stage card unless it is already finished.
pub(super) fn set_guide_item(store: &Store, id: &str, status: GuideStatus) -> Result<()> {
    if let Ok(mut item) = store.get::<ThreadItem>(crate::store::THREAD_ITEM, id)
        && let ThreadItemKind::GuideStage { status: old, .. } = &mut item.kind
        && !matches!(old, GuideStatus::Done | GuideStatus::Cancelled)
        && *old != status
    {
        *old = status;
        store.save_thread_item(&item)?;
    }
    Ok(())
}
