//! Per-project authorized destinations (`kind = "destination"`) and unified local triggers
//! (`kind = "trigger"`). Neither is copied by project `copy-from`.

use super::*;

pub const DESTINATION: &str = "destination";
pub const TRIGGER: &str = "trigger";
pub const TRIGGER_STATE_ID: &str = "trigger_state";

impl Store {
    // ---- Project destinations ----------------------------------------------

    pub fn destinations(&self) -> Result<Vec<ProjectDestination>> {
        let (list, _) = self.list_lenient(DESTINATION)?;
        Ok(list)
    }

    #[allow(dead_code)]
    pub fn destination(&self, id: &str) -> Result<Option<ProjectDestination>> {
        self.find(DESTINATION, id)
    }

    pub fn save_destination(&self, dest: &ProjectDestination) -> Result<ProjectDestination> {
        let name = dest.name.trim();
        if name.is_empty() {
            return Err(Error::Validation("name_required"));
        }
        match &dest.kind {
            DestinationKind::HttpApi { base_url, .. } => {
                let u = base_url.trim();
                if !u.starts_with("https://") && !u.starts_with("http://") {
                    return Err(Error::Validation("destination_not_allowed"));
                }
            }
            DestinationKind::DiscordWebhook { secret_id } => {
                if secret_id.trim().is_empty() {
                    return Err(Error::Validation("secret_not_found"));
                }
            }
        }
        let mut saved = dest.clone();
        saved.name = name.to_owned();
        if saved.id.is_empty() {
            saved.id = self.new_id("dst")?;
        }
        let now = self.now()?;
        if saved.created_at.is_empty() {
            saved.created_at = now.clone();
        }
        saved.updated_at = now;
        self.put(DESTINATION, &saved.id, &saved)?;
        Ok(saved)
    }

    pub fn delete_destination(&self, id: &str) -> Result<()> {
        self.remove(DESTINATION, id)
    }

    // ---- Project triggers --------------------------------------------------

    pub fn triggers(&self) -> Result<Vec<ProjectTrigger>> {
        let (list, _) = self.list_lenient(TRIGGER)?;
        Ok(list)
    }

    pub fn save_trigger(&self, trigger: &ProjectTrigger) -> Result<ProjectTrigger> {
        let name = trigger.name.trim();
        if name.is_empty() {
            return Err(Error::Validation("name_required"));
        }
        if trigger.flow_id.trim().is_empty() {
            return Err(Error::Validation("trigger_invalid"));
        }
        match &trigger.spec {
            TriggerSpec::Schedule { interval_seconds } => {
                let (min, max) = INTERVAL_SECONDS.into_inner();
                if !(u64::from(min)..=u64::from(max)).contains(interval_seconds) {
                    return Err(Error::Validation("trigger_invalid"));
                }
            }
            TriggerSpec::FileWatch {
                directory,
                debounce_ms,
                ..
            } => {
                if !directory.is_empty() && !crate::run::workspace::is_safe_rel_path(directory) {
                    return Err(Error::Validation("unsafe_path"));
                }
                if *debounce_ms > 60_000 {
                    return Err(Error::Validation("trigger_invalid"));
                }
            }
            TriggerSpec::TaskEvent { event } => {
                if !matches!(event.as_str(), "created" | "status_changed" | "any" | "") {
                    return Err(Error::Validation("trigger_invalid"));
                }
            }
            TriggerSpec::GitEvent { event } => {
                if !matches!(
                    event.as_str(),
                    "head_changed" | "branch_changed" | "any" | ""
                ) {
                    return Err(Error::Validation("trigger_invalid"));
                }
            }
            TriggerSpec::FlowCompleted {
                source_flow_id,
                on_status,
            } => {
                if source_flow_id.trim().is_empty()
                    || source_flow_id.trim() == trigger.flow_id.trim()
                {
                    return Err(Error::Validation("trigger_cycle"));
                }
                if !matches!(on_status.as_str(), "succeeded" | "failed" | "any" | "") {
                    return Err(Error::Validation("trigger_invalid"));
                }
            }
        }
        let mut saved = trigger.clone();
        saved.name = name.to_owned();
        if saved.id.is_empty() {
            saved.id = self.new_id("trg")?;
        }
        let now = self.now()?;
        if saved.created_at.is_empty() {
            saved.created_at = now.clone();
        }
        saved.updated_at = now;
        self.put(TRIGGER, &saved.id, &saved)?;
        Ok(saved)
    }

    /// `save_trigger` for the operator: refuses to enable a trigger that could never start.
    pub fn save_usable_trigger(
        &self,
        app_store: Option<&Store>,
        trigger: &ProjectTrigger,
    ) -> Result<ProjectTrigger> {
        if trigger.enabled
            && let Some(app) = app_store
        {
            match self.resolve_project_flow(app, trigger.flow_id.trim()) {
                Err(Error::NotFound) => return Err(Error::Validation("workflow_not_found")),
                Ok(flow) if flow.picker_seconds().is_some() => {
                    return Err(Error::Validation("task_required"));
                }
                _ => {}
            }
            if let TriggerSpec::FlowCompleted { source_flow_id, .. } = &trigger.spec
                && matches!(
                    self.resolve_project_flow(app, source_flow_id.trim()),
                    Err(Error::NotFound)
                )
            {
                return Err(Error::Validation("workflow_not_found"));
            }
        }
        self.save_trigger(trigger)
    }

    /// Records that the trigger just fired. A deleted one is left deleted.
    pub fn mark_trigger_fired(&self, id: &str) -> Result<()> {
        let Some(mut trigger) = self.find::<ProjectTrigger>(TRIGGER, id)? else {
            return Ok(());
        };
        trigger.last_fired_at = Some(self.now()?);
        self.put(TRIGGER, id, &trigger)
    }

    pub fn delete_trigger(&self, id: &str) -> Result<()> {
        self.remove(TRIGGER, id)
    }

    pub fn trigger_state(&self) -> Result<TriggerState> {
        Ok(self.find(SETTINGS, TRIGGER_STATE_ID)?.unwrap_or_default())
    }

    pub fn set_trigger_state(&self, state: &TriggerState) -> Result<()> {
        self.put(SETTINGS, TRIGGER_STATE_ID, state)
    }
}
