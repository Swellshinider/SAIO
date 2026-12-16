use std::collections::BTreeMap;

use crate::flow;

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

    pub(super) fn normalize_role_names(&self) -> Result<()> {
        self.atomic(|store| {
            for mut role in store.roles()? {
                let lowercase = role.name.to_lowercase();
                if role.name != lowercase {
                    let old_name = std::mem::replace(&mut role.name, lowercase);
                    store.put(ROLE, &role.id, &role)?;
                    store.cascade_role_rename(&old_name, &role.name)?;
                }
            }
            for mut agent in store.agents()? {
                let lowercase = agent.role.to_lowercase();
                let preset = agent.instructions.preset.trim();
                let moves_preset = !preset.is_empty() && preset.to_lowercase() != lowercase;
                if agent.role != lowercase || moves_preset {
                    agent.role = lowercase;
                    if moves_preset {
                        let text = agent.instructions.editable_text(&agent.role);
                        let text = text.trim();
                        agent.instructions.custom = (!text.is_empty()).then(|| text.to_owned());
                        agent.instructions.preset = agent.role.clone();
                    }
                    store.put(AGENT, &agent.id, &agent)?;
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
        let input = clean_agent(input)?;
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
        let input = clean_agent(input)?;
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
        let now = self.now()?;
        let definition = WorkflowDefinition {
            id: self.new_id(&format!("wf-{}", slug(&input.name, "flow")))?,
            name: input.name,
            description: input.description,
            version: 1,
            nodes: input.nodes,
            rework_edges: input.rework_edges,
            settings: input.settings,
            updated_at: now.clone(),
            versions: vec![FlowVersion {
                version: 1,
                created_at: now,
                actor: actor(),
            }],
            layout: Default::default(),
        };
        self.put(FLOW, &definition.id, &definition)?;
        Ok(definition)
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
            self.put(FLOW, id, &definition)?;
        }
        Ok(definition)
    }

    pub fn save_flow(&self, id: &str, input: FlowInput) -> Result<WorkflowDefinition> {
        let input = self.checked_flow(input)?;
        let mut definition = self.flow(id)?;
        if FlowInput::from_definition(&definition) == input {
            return Ok(definition);
        }
        let now = self.now()?;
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
        self.put(FLOW, id, &definition)?;
        Ok(definition)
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
            .filter(|p| p.kind == ProviderKind::NativeClient)
            .collect())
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
    ) -> Result<Provider> {
        let mut provider = self.provider(id)?;
        provider.status = status;
        provider.version = version;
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
