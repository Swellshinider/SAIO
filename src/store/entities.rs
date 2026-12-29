use std::collections::{BTreeMap, BTreeSet};

use crate::flow;

use super::bindings::flow_version_key;
use super::validate::{clean_agent, clean_role, clean_skill, clean_skill_budget, clean_task, slug};
use super::*;

impl Store {
    // ---- Project -----------------------------------------------------------

    pub fn project(&self) -> Result<Project> {
        self.find(PROJECT, PROJECT)?.ok_or(Error::NotInitialized)
    }

    pub fn set_project(&self, project: &Project) -> Result<()> {
        self.put(PROJECT, PROJECT, project)
    }

    // ---- Tasks -------------------------------------------------------------

    pub fn tasks(&self) -> Result<Vec<Task>> {
        self.list(TASK)
    }

    pub fn create_task(&self, input: TaskInput) -> Result<Task> {
        let input = clean_task(input)?;
        let now = self.now()?;
        let task = Task {
            id: self.new_id("t")?,
            title: input.title,
            description: input.description,
            acceptance_criteria: input.acceptance_criteria,
            priority: input.priority,
            status: TaskStatus::Open,
            labels: input.labels,
            created_at: now.clone(),
            updated_at: now,
        };
        self.put(TASK, &task.id, &task)?;
        Ok(task)
    }

    pub fn update_task(&self, id: &str, input: TaskInput) -> Result<Task> {
        let input = clean_task(input)?;
        let mut task: Task = self.get(TASK, id)?;
        task.title = input.title;
        task.description = input.description;
        task.acceptance_criteria = input.acceptance_criteria;
        task.priority = input.priority;
        task.labels = input.labels;
        task.updated_at = self.now()?;
        self.put(TASK, id, &task)?;
        Ok(task)
    }

    pub fn set_task_status(&self, id: &str, status: TaskStatus) -> Result<Task> {
        let mut task: Task = self.get(TASK, id)?;
        if task.status != status {
            task.status = status;
            task.updated_at = self.now()?;
            self.put(TASK, id, &task)?;
        }
        Ok(task)
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        self.remove(TASK, id)
    }

    // ---- Agent roles (app database) ----------------------------------------

    pub fn roles(&self) -> Result<Vec<AgentRole>> {
        self.list(ROLE)
    }

    pub fn role(&self, id: &str) -> Result<AgentRole> {
        self.get(ROLE, id)
    }

    pub fn create_role(&self, input: RoleInput) -> Result<AgentRole> {
        self.atomic(|store| store.insert_role(input))
    }

    /// Validates and inserts a role inside an existing transaction (or directly during seeding).
    pub(crate) fn insert_role(&self, input: RoleInput) -> Result<AgentRole> {
        let input = clean_role(input)?;
        if self
            .roles()?
            .iter()
            .any(|r| r.name.eq_ignore_ascii_case(&input.name))
        {
            return Err(Error::Validation("role_name_taken"));
        }
        let now = self.now()?;
        let role = AgentRole {
            id: self.new_id(&format!("role-{}", slug(&input.name, "role")))?,
            name: input.name,
            description: input.description,
            updated_at: now,
        };
        self.put(ROLE, &role.id, &role)?;
        Ok(role)
    }

    /// Updates a role. Renaming cascades to matching agent roles and instruction presets, and
    /// to skills and instructions referencing the previous name (case-insensitively).
    pub fn update_role(&self, id: &str, input: RoleInput) -> Result<AgentRole> {
        let input = clean_role(input)?;
        self.atomic(|store| {
            let mut role = store.role(id)?;
            if store
                .roles()?
                .iter()
                .any(|r| r.id != id && r.name.eq_ignore_ascii_case(&input.name))
            {
                return Err(Error::Validation("role_name_taken"));
            }
            if role.name == input.name && role.description == input.description {
                return Ok(role);
            }
            let old_name = role.name.clone();
            let renamed = old_name != input.name;
            role.name = input.name;
            role.description = input.description;
            role.updated_at = store.now()?;
            store.put(ROLE, id, &role)?;
            if renamed {
                store.cascade_role_rename(&old_name, &role.name)?;
            }
            Ok(role)
        })
    }

    pub fn delete_role(&self, id: &str) -> Result<()> {
        self.remove(ROLE, id)
    }

    /// Lowercases every role name and the references to it, in one transaction. Legacy names
    /// that collide once lowercased (and cut to `MAX_ROLE_NAME` when lowercasing expands them)
    /// keep the lowercase original first, then the lowest id; the rest get `-2`, `-3`, ... after
    /// every name is reserved. A reference follows the exact original name it carries,
    /// otherwise it falls back to the canonical lowercase name. Agents are always migrated;
    /// skills and instructions are only visited when a role is renamed.
    pub(super) fn normalize_role_names(&self) -> Result<()> {
        self.atomic(|store| {
            let mut roles = store.roles()?;
            let names = RoleNames::plan(&roles);
            let renames = names.renames(&roles);
            for (role, new_name) in roles.iter_mut().zip(&names.assigned) {
                if role.name != *new_name {
                    role.name = new_name.clone();
                    store.put(ROLE, &role.id, role)?;
                }
            }
            for mut agent in store.agents()? {
                let new_role = names
                    .lookup(&agent.role)
                    .unwrap_or_else(|| agent.role.to_lowercase());
                let mut changed = agent.role != new_role;
                let preset = agent.instructions.preset.trim().to_owned();
                if !preset.is_empty() {
                    let target = names.lookup(&preset);
                    let same = target.clone().unwrap_or_else(|| preset.to_lowercase()) == new_role;
                    if !same {
                        let custom = agent.instructions.custom.as_deref().unwrap_or_default();
                        let text = if custom.trim().is_empty() {
                            preset
                        } else {
                            format!("{preset}\n\n{custom}")
                        };
                        let text = text.trim();
                        agent.instructions.custom = (!text.is_empty()).then(|| text.to_owned());
                        agent.instructions.preset = new_role.clone();
                        changed = true;
                    } else if let Some(target) = target
                        && preset != target
                    {
                        agent.instructions.preset = target;
                        changed = true;
                    }
                }
                if changed {
                    agent.role = new_role;
                    store.put(AGENT, &agent.id, &agent)?;
                }
            }
            // Skills and instructions only carry role names, so they change only with a rename.
            if !renames {
                return Ok(());
            }
            let rewrite = |roles: &mut Vec<String>| -> bool {
                let mut mapped: Vec<String> = Vec::with_capacity(roles.len());
                for r in roles.iter() {
                    let r = names.lookup(r).unwrap_or_else(|| r.clone());
                    if !mapped.iter().any(|e| e.eq_ignore_ascii_case(&r)) {
                        mapped.push(r);
                    }
                }
                let changed = mapped != *roles;
                if changed {
                    *roles = mapped;
                }
                changed
            };
            let (skills, _) = store.skills_lenient()?;
            for mut skill in skills {
                if let SkillActivation::ByRole { roles } = &mut skill.activation
                    && rewrite(roles)
                {
                    store.put(SKILL, &skill.id, &skill)?;
                }
            }
            let (instructions, _) = store.instructions_lenient()?;
            for mut item in instructions {
                if let SkillActivation::ByRole { roles } = &mut item.activation
                    && rewrite(roles)
                {
                    store.put(INSTRUCTION, &item.id, &item)?;
                }
            }
            Ok(())
        })
    }

    fn cascade_role_rename(&self, old_name: &str, new_name: &str) -> Result<()> {
        let old_name = old_name.to_lowercase();
        let matches_old = |name: &str| name.to_lowercase() == old_name;
        let rewrite_roles = |roles: &mut Vec<String>| -> bool {
            let mut changed = false;
            let mut deduped: Vec<String> = Vec::with_capacity(roles.len());
            for r in roles.iter() {
                let candidate = if matches_old(r) {
                    changed = true;
                    new_name
                } else {
                    r.as_str()
                };
                if !deduped.iter().any(|e| e.eq_ignore_ascii_case(candidate)) {
                    deduped.push(candidate.to_owned());
                } else {
                    changed = true;
                }
            }
            if changed {
                *roles = deduped;
            }
            changed
        };
        for mut agent in self.agents()? {
            let role_changed = agent.role != new_name && matches_old(&agent.role);
            let preset = &mut agent.instructions.preset;
            let preset_changed = preset != new_name && matches_old(preset.trim());
            if role_changed {
                agent.role = new_name.to_owned();
            }
            if preset_changed {
                *preset = new_name.to_owned();
            }
            if role_changed || preset_changed {
                self.put(AGENT, &agent.id, &agent)?;
            }
        }
        let (skills, _) = self.skills_lenient()?;
        for mut skill in skills {
            if let SkillActivation::ByRole { roles } = &mut skill.activation
                && rewrite_roles(roles)
            {
                self.put(SKILL, &skill.id, &skill)?;
            }
        }
        let (instructions, _) = self.instructions_lenient()?;
        for mut item in instructions {
            if let SkillActivation::ByRole { roles } = &mut item.activation
                && rewrite_roles(roles)
            {
                self.put(INSTRUCTION, &item.id, &item)?;
            }
        }
        Ok(())
    }

    // ---- Agent profiles (app database) -------------------------------------

    pub fn agents(&self) -> Result<Vec<AgentProfile>> {
        self.list(AGENT)
    }

    pub fn agent(&self, id: &str) -> Result<AgentProfile> {
        self.get(AGENT, id)
    }

    pub fn create_agent(&self, input: AgentInput) -> Result<AgentProfile> {
        let providers = self.providers().unwrap_or_default();
        let input = clean_agent(input, &providers)?;
        let now = self.now()?;
        let profile = AgentProfile {
            id: self.new_id(&slug(&input.name, "agent"))?,
            name: input.name,
            description: input.description,
            role: input.role,
            version: 1,
            enabled: true,
            model_policy: input.model_policy,
            instructions: input.instructions,
            permissions: input.permissions,
            limits: input.limits,
            output_schema: input.output_schema,
            skill_ids: input.skill_ids,
            excluded_skill_ids: input.excluded_skill_ids,
            instruction_ids: input.instruction_ids,
            excluded_instruction_ids: input.excluded_instruction_ids,
            updated_at: now.clone(),
            versions: vec![AgentVersion {
                version: 1,
                created_at: now,
                actor: actor(),
                change: AgentChange::Created,
            }],
        };
        self.put(AGENT, &profile.id, &profile)?;
        Ok(profile)
    }

    /// Saves an edit. A save that changes nothing creates no version.
    pub fn update_agent(&self, id: &str, input: AgentInput) -> Result<AgentProfile> {
        let providers = self.providers().unwrap_or_default();
        let input = clean_agent(input, &providers)?;
        let mut profile = self.agent(id)?;
        if AgentInput::from_profile(&profile) == input {
            return Ok(profile);
        }
        profile.name = input.name;
        profile.description = input.description;
        profile.role = input.role;
        profile.model_policy = input.model_policy;
        profile.instructions = input.instructions;
        profile.permissions = input.permissions;
        profile.limits = input.limits;
        profile.output_schema = input.output_schema;
        profile.skill_ids = input.skill_ids;
        profile.excluded_skill_ids = input.excluded_skill_ids;
        profile.instruction_ids = input.instruction_ids;
        profile.excluded_instruction_ids = input.excluded_instruction_ids;
        self.bump_agent(&mut profile, AgentChange::Edited)?;
        self.put(AGENT, id, &profile)?;
        Ok(profile)
    }

    pub fn set_agent_enabled(&self, id: &str, enabled: bool) -> Result<AgentProfile> {
        let mut profile = self.agent(id)?;
        if profile.enabled != enabled {
            profile.enabled = enabled;
            self.bump_agent(
                &mut profile,
                if enabled {
                    AgentChange::Enabled
                } else {
                    AgentChange::Disabled
                },
            )?;
            self.put(AGENT, id, &profile)?;
        }
        Ok(profile)
    }

    /// Removes an agent profile. Runs keep their own snapshot of profiles; workflows referencing
    /// this agent report `MissingProfile` until another agent is assigned.
    pub fn delete_agent(&self, id: &str) -> Result<()> {
        self.remove(AGENT, id)
    }

    fn bump_agent(&self, profile: &mut AgentProfile, change: AgentChange) -> Result<()> {
        let now = self.now()?;
        profile.version += 1;
        profile.updated_at = now.clone();
        profile.versions.push(AgentVersion {
            version: profile.version,
            created_at: now,
            actor: actor(),
            change,
        });
        Ok(())
    }

    // ---- Workflow definitions ------------------------------------------------

    pub fn flows(&self) -> Result<Vec<WorkflowDefinition>> {
        self.list(FLOW)
    }

    pub fn flow(&self, id: &str) -> Result<WorkflowDefinition> {
        self.get(FLOW, id)
    }

    /// Findings the editor shows before saving. `save` refuses a flow with errors.
    pub fn validate_flow(&self, input: &FlowInput) -> Result<Vec<flow::FlowIssue>> {
        Ok(flow::validate(input, &self.agents()?))
    }

    pub fn create_flow(&self, input: FlowInput) -> Result<WorkflowDefinition> {
        let input = self.checked_flow(input)?;
        self.atomic_or_join(|store| {
            let now = store.now()?;
            let definition = WorkflowDefinition {
                id: store.new_id(&format!("wf-{}", slug(&input.name, "flow")))?,
                name: input.name,
                description: input.description,
                version: 1,
                nodes: input.nodes,
                rework_edges: input.rework_edges,
                data_edges: Vec::new(),
                settings: input.settings,
                updated_at: now.clone(),
                versions: vec![FlowVersion {
                    version: 1,
                    created_at: now,
                    actor: actor(),
                }],
                layout: Default::default(),
            };
            store.put(FLOW, &definition.id, &definition)?;
            let snapshot = WorkflowVersionSnapshot::from_definition(&definition);
            store.put(
                FLOW_VERSION,
                &flow_version_key(&definition.id, definition.version),
                &snapshot,
            )?;
            Ok(definition)
        })
    }

    /// Stores where the canvas draws the nodes. Unknown node ids and non-finite numbers are
    /// dropped, far positions are clamped (see `LAYOUT_LIMIT`), and the version stays: a
    /// position is not part of what a run executes.
    pub fn save_flow_layout(
        &self,
        id: &str,
        layout: &BTreeMap<String, [f32; 2]>,
    ) -> Result<WorkflowDefinition> {
        let mut definition = self.flow(id)?;
        let layout: BTreeMap<String, [f32; 2]> = layout
            .iter()
            .filter(|(node, _)| definition.nodes.iter().any(|n| n.id == **node))
            .filter_map(|(node, at)| Some((node.clone(), clamp_position(*at)?)))
            .collect();
        if definition.layout != layout {
            definition.layout = layout;
            self.atomic_or_join(|store| {
                store.put(FLOW, id, &definition)?;
                let key = flow_version_key(&definition.id, definition.version);
                if let Some(mut snapshot) =
                    store.find::<WorkflowVersionSnapshot>(FLOW_VERSION, &key)?
                {
                    snapshot.layout.clone_from(&definition.layout);
                    store.put(FLOW_VERSION, &key, &snapshot)?;
                }
                Ok(())
            })?;
        }
        Ok(definition)
    }

    pub fn save_flow(&self, id: &str, input: FlowInput) -> Result<WorkflowDefinition> {
        let input = self.checked_flow(input)?;
        self.atomic_or_join(|store| {
            let mut definition = store.flow(id)?;
            if FlowInput::from_definition(&definition) == input {
                return Ok(definition);
            }
            let now = store.now()?;
            definition.name = input.name;
            definition.description = input.description;
            definition.nodes = input.nodes;
            definition.rework_edges = input.rework_edges;
            definition.settings = input.settings;
            definition.version += 1;
            definition.updated_at = now.clone();
            definition.versions.push(FlowVersion {
                version: definition.version,
                created_at: now,
                actor: actor(),
            });
            store.put(FLOW, id, &definition)?;
            let snapshot = WorkflowVersionSnapshot::from_definition(&definition);
            store.put(
                FLOW_VERSION,
                &flow_version_key(&definition.id, definition.version),
                &snapshot,
            )?;
            Ok(definition)
        })
    }

    /// Returns the stored snapshot for `flow_id@v{version}`. For a pre-snapshot database,
    /// the current version falls back to the live `FLOW` record without rewriting it.
    pub fn flow_version(
        &self,
        flow_id: &str,
        version: u32,
    ) -> Result<Option<WorkflowVersionSnapshot>> {
        if let Some(snapshot) =
            self.find::<WorkflowVersionSnapshot>(FLOW_VERSION, &flow_version_key(flow_id, version))?
        {
            return Ok(Some(snapshot));
        }
        if let Some(def) = self.find::<WorkflowDefinition>(FLOW, flow_id)?
            && def.version == version
        {
            return Ok(Some(WorkflowVersionSnapshot::from_definition(&def)));
        }
        Ok(None)
    }

    /// Reconstructs `flow_id` at `version`, failing with `version_content_unavailable` if only
    /// metadata exists for that historical version.
    pub fn flow_at_version(&self, flow_id: &str, version: u32) -> Result<WorkflowDefinition> {
        let current = self.flow(flow_id)?;
        let Some(snapshot) = self.flow_version(flow_id, version)? else {
            return Err(Error::Validation("version_content_unavailable"));
        };
        Ok(snapshot.to_definition(current.versions))
    }

    /// Lists every recorded version of `flow_id` with whether its full snapshot content exists.
    pub fn flow_version_statuses(&self, flow_id: &str) -> Result<Vec<FlowVersionStatus>> {
        let def = self.flow(flow_id)?;
        let mut out = Vec::with_capacity(def.versions.len());
        for ver in &def.versions {
            let has_content = ver.version == def.version
                || self
                    .find::<WorkflowVersionSnapshot>(
                        FLOW_VERSION,
                        &flow_version_key(flow_id, ver.version),
                    )?
                    .is_some();
            out.push(FlowVersionStatus {
                version: ver.clone(),
                has_content,
            });
        }
        Ok(out)
    }

    /// Removes a workflow. Runs keep their own snapshot of it.
    pub fn delete_flow(&self, id: &str) -> Result<()> {
        self.remove(FLOW, id)
    }

    fn checked_flow(&self, mut input: FlowInput) -> Result<FlowInput> {
        input.name = input.name.trim().to_owned();
        input.description = input.description.trim().to_owned();
        for node in &mut input.nodes {
            if node.kind != NodeKind::SourceControl {
                node.config.skip_approval = false;
                node.config.merge_pr = false;
                node.config.force_push = false;
                node.config.merge_method = Default::default();
            }
        }
        if input.name.is_empty() {
            return Err(Error::Validation("name_required"));
        }
        if flow::has_errors(&self.validate_flow(&input)?) {
            return Err(Error::Validation("flow_invalid"));
        }
        Ok(input)
    }

    // ---- Providers ---------------------------------------------------------

    pub fn providers(&self) -> Result<Vec<Provider>> {
        Ok(self
            .list::<Provider>(PROVIDER)?
            .into_iter()
            .filter(|p| {
                matches!(
                    p.kind,
                    ProviderKind::NativeClient | ProviderKind::LocalServer
                )
            })
            .collect())
    }

    /// Sets a local server's address. A new address clears the models and the check, which
    /// belonged to the old one.
    pub fn set_provider_endpoint(&self, id: &str, raw: &str) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        if provider.kind != ProviderKind::LocalServer {
            return Err(Error::Validation("provider_not_runnable"));
        }
        let endpoint =
            providers::local::endpoint(raw).ok_or(Error::Validation("endpoint_invalid"))?;
        if provider.endpoint.as_deref() != Some(endpoint.as_str()) {
            provider.endpoint = Some(endpoint);
            provider.models.clear();
            provider.status = ProviderStatus::Configured;
            provider.version = None;
            provider.last_checked_at = None;
            self.put(PROVIDER, id, &provider)?;
        }
        Ok(provider)
    }

    pub fn provider(&self, id: &str) -> Result<Provider> {
        self.get(PROVIDER, id)
    }

    pub fn set_provider_enabled(&self, id: &str, enabled: bool) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        if provider.enabled != enabled {
            provider.enabled = enabled;
            self.put(PROVIDER, id, &provider)?;
        }
        Ok(provider)
    }

    /// Stores the outcome of a provider check.
    pub fn record_check(
        &self,
        id: &str,
        status: ProviderStatus,
        version: Option<String>,
        models: Vec<String>,
    ) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        provider.status = status;
        provider.version = version;
        // A failed check keeps the last list, so the agent form still offers it.
        if status == ProviderStatus::Available {
            provider.models = models;
        }
        provider.last_checked_at = Some(self.now()?);
        self.put(PROVIDER, id, &provider)?;
        Ok(provider)
    }

    /// Stores the subscription limits a client answered with.
    pub fn record_usage(
        &self,
        id: &str,
        windows: Vec<UsageWindow>,
        plan: Option<String>,
    ) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        provider.usage = Some(ProviderUsage {
            windows,
            plan,
            checked_at: self.now()?,
        });
        self.put(PROVIDER, id, &provider)?;
        Ok(provider)
    }

    /// Stores the dynamically discovered models for a native client provider.
    /// An empty catalog is ignored so transient discovery failures preserve the last known list.
    pub fn record_models(&self, id: &str, model_catalog: Vec<ProviderModel>) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        if !model_catalog.is_empty() && provider.model_catalog != model_catalog {
            provider.model_catalog = model_catalog;
            self.put(PROVIDER, id, &provider)?;
        }
        Ok(provider)
    }

    // ---- Global skills (app database) --------------------------------------

    #[cfg(test)]
    pub fn skills(&self) -> Result<Vec<Skill>> {
        self.list(SKILL)
    }

    pub fn skills_lenient(&self) -> Result<(Vec<Skill>, usize)> {
        self.list_lenient(SKILL)
    }

    pub fn skill(&self, id: &str) -> Result<Skill> {
        self.get(SKILL, id)
    }

    pub fn create_skill(&self, input: SkillInput, change: SkillChange) -> Result<Skill> {
        let input = clean_skill(input)?;
        let now = self.now()?;
        let skill = Skill {
            id: self.new_id(&format!("sk-{}", slug(&input.name, "skill")))?,
            name: input.name,
            description: input.description,
            category: input.category,
            tags: input.tags,
            content: input.content,
            activation: input.activation,
            enabled: true,
            priority: input.priority,
            version: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
            versions: vec![SkillVersion {
                version: 1,
                created_at: now,
                actor: actor(),
                change,
            }],
        };
        self.put(SKILL, &skill.id, &skill)?;
        Ok(skill)
    }

    /// Saves an edit to a global skill. A save that changes nothing creates no new version.
    pub fn update_skill(&self, id: &str, input: SkillInput) -> Result<Skill> {
        let input = clean_skill(input)?;
        let mut skill = self.skill(id)?;
        if SkillInput::from_skill(&skill) == input {
            return Ok(skill);
        }
        skill.name = input.name;
        skill.description = input.description;
        skill.category = input.category;
        skill.tags = input.tags;
        skill.content = input.content;
        skill.activation = input.activation;
        skill.priority = input.priority;
        self.bump_skill(&mut skill, SkillChange::Edited)?;
        self.put(SKILL, id, &skill)?;
        Ok(skill)
    }

    pub fn set_skill_enabled(&self, id: &str, enabled: bool) -> Result<Skill> {
        let mut skill = self.skill(id)?;
        if skill.enabled != enabled {
            skill.enabled = enabled;
            self.bump_skill(
                &mut skill,
                if enabled {
                    SkillChange::Enabled
                } else {
                    SkillChange::Disabled
                },
            )?;
            self.put(SKILL, id, &skill)?;
        }
        Ok(skill)
    }

    pub fn delete_skill(&self, id: &str) -> Result<()> {
        self.remove(SKILL, id)
    }

    pub fn skill_budget(&self) -> Result<SkillBudgetConfig> {
        Ok(self.find(SETTINGS, SKILL_BUDGET_ID)?.unwrap_or_default())
    }

    pub fn save_skill_budget(&self, config: SkillBudgetConfig) -> Result<SkillBudgetConfig> {
        let config = clean_skill_budget(config)?;
        self.put(SETTINGS, SKILL_BUDGET_ID, &config)?;
        Ok(config)
    }

    fn bump_skill(&self, skill: &mut Skill, change: SkillChange) -> Result<()> {
        let now = self.now()?;
        skill.version += 1;
        skill.updated_at = now.clone();
        skill.versions.push(SkillVersion {
            version: skill.version,
            created_at: now,
            actor: actor(),
            change,
        });
        Ok(())
    }
}

/// The names `normalize_role_names` gives the saved roles, and how references follow them.
struct RoleNames {
    /// The new name of each role, in the order of the roles it was planned from.
    assigned: Vec<String>,
    /// New name by exact original name.
    exact: BTreeMap<String, String>,
    /// Full lowercase name of every role in a group that had a role renamed, mapped to the
    /// group's bounded lowercase name, so a loose or expanded spelling resolves to it.
    canonical: BTreeMap<String, String>,
}

impl RoleNames {
    fn plan(roles: &[AgentRole]) -> Self {
        let lower: Vec<String> = roles.iter().map(|r| r.name.to_lowercase()).collect();
        // Lowercasing can expand a name (`İ` becomes two characters), so the base is cut back
        // to the limit. Roles sharing a base collide.
        let base: Vec<String> = lower
            .iter()
            .map(|l| l.chars().take(MAX_ROLE_NAME).collect())
            .collect();
        let mut order: Vec<usize> = (0..roles.len()).collect();
        order.sort_by_key(|&i| (&base[i], roles[i].name != base[i], &roles[i].id, i));
        // Every base name is reserved before a suffix is tried.
        let mut taken: BTreeSet<String> = base.iter().cloned().collect();
        let mut assigned = base.clone();
        for pair in order.windows(2) {
            let (previous, i) = (pair[0], pair[1]);
            if base[previous] == base[i] {
                assigned[i] = (2..)
                    .map(|n| {
                        let suffix = format!("-{n}");
                        let keep = MAX_ROLE_NAME.saturating_sub(suffix.len());
                        let head: String = base[i].chars().take(keep).collect();
                        format!("{}{suffix}", head.trim_end())
                    })
                    .find(|name| taken.insert(name.clone()))
                    .expect("an unbounded range always yields a free name");
            }
        }
        let mut exact = BTreeMap::new();
        let mut renamed = BTreeSet::new();
        for &i in &order {
            exact
                .entry(roles[i].name.clone())
                .or_insert_with(|| assigned[i].clone());
            if assigned[i] != roles[i].name {
                renamed.insert(&base[i]);
            }
        }
        let canonical = (0..roles.len())
            .filter(|&i| renamed.contains(&base[i]))
            .map(|i| (lower[i].clone(), base[i].clone()))
            .collect();
        Self {
            assigned,
            exact,
            canonical,
        }
    }

    /// Whether any role gets a name other than the one it has.
    fn renames(&self, roles: &[AgentRole]) -> bool {
        roles.iter().zip(&self.assigned).any(|(r, n)| r.name != *n)
    }

    /// The new name a reference points to, or `None` when it names no saved role.
    fn lookup(&self, reference: &str) -> Option<String> {
        let reference = reference.trim();
        self.exact
            .get(reference)
            .or_else(|| self.canonical.get(&reference.to_lowercase()))
            .cloned()
    }
}
