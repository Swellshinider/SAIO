//! Per-project workflow version activations and runtime bindings (`kind = "flow_binding"`).

use super::*;

pub const MAX_FLOW_CONCURRENCY: u32 = 16;

pub fn flow_version_key(flow_id: &str, version: u32) -> String {
    format!("{flow_id}@v{version}")
}

impl Store {
    #[cfg(test)]
    pub fn workflow_bindings(&self) -> Result<Vec<ProjectWorkflowBinding>> {
        self.list(FLOW_BINDING)
    }

    pub fn workflow_binding(&self, flow_id: &str) -> Result<Option<ProjectWorkflowBinding>> {
        self.find(FLOW_BINDING, flow_id)
    }

    /// Validates and persists a per-project workflow binding.
    pub fn save_workflow_binding(
        &self,
        binding: &ProjectWorkflowBinding,
    ) -> Result<ProjectWorkflowBinding> {
        let flow_id = binding.flow_id.trim();
        if flow_id.is_empty() || binding.active_version == Some(0) {
            return Err(Error::Validation("flow_invalid"));
        }
        if let Some(limit) = binding.max_concurrency
            && !(1..=MAX_FLOW_CONCURRENCY).contains(&limit)
        {
            return Err(Error::Validation("budget_invalid"));
        }
        let mut saved = binding.clone();
        saved.flow_id = flow_id.to_owned();
        saved.updated_at = self.now()?;
        self.put(FLOW_BINDING, &saved.flow_id, &saved)?;
        Ok(saved)
    }

    /// Activates `version` of global workflow `flow_id` in this project without altering other
    /// projects or losing existing local concurrency limits and destination bindings.
    pub fn activate_workflow_version(
        &self,
        app_store: &Store,
        flow_id: &str,
        version: u32,
    ) -> Result<ProjectWorkflowBinding> {
        if version < 1 {
            return Err(Error::Validation("version_content_unavailable"));
        }
        if app_store.flow_version(flow_id, version)?.is_none() {
            return Err(Error::Validation("version_content_unavailable"));
        }
        let mut binding =
            self.workflow_binding(flow_id)?
                .unwrap_or_else(|| ProjectWorkflowBinding {
                    flow_id: flow_id.to_owned(),
                    active_version: Some(version),
                    ..ProjectWorkflowBinding::default()
                });
        binding.active_version = Some(version);
        self.save_workflow_binding(&binding)
    }

    /// Persists editor breakpoints and default simulation mode for `flow_id` in this project
    /// without pinning or downgrading `active_version`.
    pub fn save_workflow_debug(
        &self,
        flow_id: &str,
        breakpoints: Vec<String>,
        simulate_external: bool,
    ) -> Result<ProjectWorkflowBinding> {
        let mut binding =
            self.workflow_binding(flow_id)?
                .unwrap_or_else(|| ProjectWorkflowBinding {
                    flow_id: flow_id.to_owned(),
                    active_version: None,
                    ..ProjectWorkflowBinding::default()
                });
        binding.breakpoints = breakpoints;
        binding.debug_simulate_external = simulate_external;
        self.save_workflow_binding(&binding)
    }

    /// Resolves the workflow definition that this project runs for `flow_id`: its pinned active
    /// version when set, otherwise the latest global definition.
    pub fn resolve_project_flow(
        &self,
        app_store: &Store,
        flow_id: &str,
    ) -> Result<WorkflowDefinition> {
        match self.workflow_binding(flow_id)? {
            Some(binding) if binding.active_version.is_some() => {
                app_store.flow_at_version(flow_id, binding.active_version.unwrap())
            }
            _ => app_store.flow(flow_id),
        }
    }
}
