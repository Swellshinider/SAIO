//! Per-project SQLite store (`.saio/saio.db`).
//!
//! One `docs(kind, id, data)` table holds every record as JSON, in insertion
//! order. The schema version lives in `PRAGMA user_version`. IDs and
//! timestamps come from SQLite so no extra crates are needed.
//!
//! ponytail: JSON documents make copy-from and schema changes trivial; move to
//! real columns if a query ever needs to filter on a field.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::error::{Error, Result};
use crate::flow;
use crate::model::*;
use crate::providers;
use crate::run::is_denied;
use crate::run::redact::Redactor;
use crate::run::session::sanitize_line;

const SCHEMA_VERSION: i64 = 1;

pub const PROJECT: &str = "project";
pub const TASK: &str = "task";
pub const AGENT: &str = "agent";
pub const FLOW: &str = "flow";
pub const PROVIDER: &str = "provider";
pub const SKILL: &str = "skill";
pub const SETTINGS: &str = "settings";
pub const RUN: &str = "run";
pub const RUN_EVENT: &str = "run_event";
pub const APPROVAL: &str = "approval";
pub const THREAD: &str = "thread";
pub const THREAD_ITEM: &str = "thread_item";
const BUDGET_ID: &str = "budget";
const POLICY_ID: &str = "tool_policy";
const SKILL_BUDGET_ID: &str = "skill_budget";

const MAX_ENTRY: usize = 120;
const MAX_TOOL_NAME: usize = 120;
pub const MAX_THREAD_TITLE: usize = 120;

/// The newest runs of a project, see `Store::recent_runs`.
pub struct RecentRuns {
    pub runs: Vec<Run>,
    pub total: usize,
    pub skipped: usize,
}

/// The newest threads of a project, see `Store::recent_threads`.
pub struct RecentThreads {
    pub threads: Vec<Thread>,
    #[allow(dead_code)]
    pub total: usize,
    #[allow(dead_code)]
    pub skipped: usize,
}

/// Which conversations `Store::search_project` considers before applying `limit_per_kind`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadSearchFilter {
    #[default]
    All,
    ActiveOnly,
    ArchivedOnly,
    RunningOnly,
    AttentionOnly,
    GuidedOnly,
}

/// Bounds and scope for local SQLite search (`Store::search_project`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub thread_filter: ThreadSearchFilter,
    pub include_messages: bool,
    pub limit_per_kind: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            thread_filter: ThreadSearchFilter::All,
            include_messages: true,
            limit_per_kind: 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSearchHit {
    pub id: String,
    pub title: String,
    pub profile_name: String,
    pub status: ThreadStatus,
    pub archived: bool,
    pub has_guide: bool,
    pub updated_at: String,
    /// Sanitized, redacted plain-text excerpt when a query matched inside message content.
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSearchHit {
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    pub updated_at: String,
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSearchHit {
    pub id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSearchResults {
    pub threads: Vec<ThreadSearchHit>,
    pub tasks: Vec<TaskSearchHit>,
    pub runs: Vec<RunSearchHit>,
}

const MAX_SEARCH_QUERY_CHARS: usize = 200;
const MAX_SEARCH_TERMS: usize = 8;
const MAX_SEARCH_ITEM_SCAN: usize = 500;
const MAX_SEARCH_RUN_SCAN: usize = 200;
const MAX_SNIPPET_CHARS: usize = 120;

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens or creates the database at `path` and migrates it.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // WAL lets another SAIO read this project while it is open (copy-from).
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Opens or creates the app-wide database (provider settings), with its directory.
    pub fn open_app(path: &Path) -> Result<Self> {
        // SQLite would open an empty path as a private temporary database.
        if path.as_os_str().is_empty() {
            return Err(Error::Validation("app_db_unavailable"));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let store = Self::open(path)?;
        store.ensure_providers()?;
        Ok(store)
    }

    /// Opens another project's database without the right to change it.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(Error::Validation("unsupported_schema"));
        }
        Ok(Self { conn })
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(Error::Validation("unsupported_schema"));
        }
        if version < 1 {
            self.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS docs (
                    kind TEXT NOT NULL,
                    id TEXT NOT NULL,
                    data TEXT NOT NULL,
                    PRIMARY KEY (kind, id)
                );",
            )?;
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(())
    }

    /// Inserts any catalog provider the app database does not have yet, disabled and unchecked.
    // ponytail: project databases from before providers went app-wide still hold provider rows.
    // They are inert; purge them on the next project schema bump.
    fn ensure_providers(&self) -> Result<()> {
        for provider in providers::catalog() {
            if self.find::<Provider>(PROVIDER, &provider.id)?.is_none() {
                self.put(PROVIDER, &provider.id, &provider)?;
            }
        }
        Ok(())
    }

    /// Runs `work` in one transaction. Nothing is kept if it fails.
    pub fn atomic<T>(&self, work: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match work(self) {
            Ok(value) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// Opens a transaction for a caller that cannot run its work inside a
    /// closure. Pair it with `commit` or `rollback`, and never nest it in `atomic`.
    pub fn begin(&self) -> Result<()> {
        Ok(self.conn.execute_batch("BEGIN IMMEDIATE")?)
    }

    pub fn commit(&self) -> Result<()> {
        Ok(self.conn.execute_batch("COMMIT")?)
    }

    pub fn rollback(&self) -> Result<()> {
        Ok(self.conn.execute_batch("ROLLBACK")?)
    }

    /// Runs read-only `read` against one consistent view of the database, so
    /// records that reference each other are read together even if another
    /// process writes in between.
    pub fn snapshot<T>(&self, read: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN")?;
        let result = read(self);
        let _ = self.conn.execute_batch("ROLLBACK");
        result
    }

    // ---- Generic documents -------------------------------------------------

    pub fn list<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let mut statement = self
            .conn
            .prepare("SELECT data FROM docs WHERE kind = ?1 ORDER BY rowid")?;
        let rows = statement.query_map(params![kind], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(serde_json::from_str(&row?)?);
        }
        Ok(items)
    }

    /// Like `list`, but a document that cannot be read (damaged, or written by a newer
    /// SAIO) is skipped and counted instead of failing the whole listing.
    pub fn list_lenient<T: DeserializeOwned>(&self, kind: &str) -> Result<(Vec<T>, usize)> {
        let mut statement = self
            .conn
            .prepare("SELECT data FROM docs WHERE kind = ?1 ORDER BY rowid")?;
        let rows = statement.query_map(params![kind], |row| row.get::<_, String>(0))?;
        let (mut items, mut skipped) = (Vec::new(), 0);
        for row in rows {
            match serde_json::from_str(&row?) {
                Ok(item) => items.push(item),
                Err(_) => skipped += 1,
            }
        }
        Ok((items, skipped))
    }

    pub fn find<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM docs WHERE kind = ?1 AND id = ?2",
                params![kind, id],
                |row| row.get(0),
            )
            .optional()?;
        data.map(|data| serde_json::from_str(&data).map_err(Error::from))
            .transpose()
    }

    pub fn get<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<T> {
        self.find(kind, id)?.ok_or(Error::NotFound)
    }

    /// Inserts or replaces a record, keeping its position in the list.
    pub fn put<T: Serialize>(&self, kind: &str, id: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO docs (kind, id, data) VALUES (?1, ?2, ?3)
             ON CONFLICT (kind, id) DO UPDATE SET data = excluded.data",
            params![kind, id, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    /// Stores text as it is, even if it is not JSON, to test what a damaged project does.
    #[cfg(test)]
    pub fn put_raw(&self, kind: &str, id: &str, data: &str) {
        self.conn
            .execute(
                "INSERT INTO docs (kind, id, data) VALUES (?1, ?2, ?3)",
                params![kind, id, data],
            )
            .unwrap();
    }

    pub fn remove(&self, kind: &str, id: &str) -> Result<()> {
        let removed = self.conn.execute(
            "DELETE FROM docs WHERE kind = ?1 AND id = ?2",
            params![kind, id],
        )?;
        if removed == 0 {
            Err(Error::NotFound)
        } else {
            Ok(())
        }
    }

    pub fn now(&self) -> Result<Iso8601> {
        Ok(self
            .conn
            .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", [], |row| {
                row.get(0)
            })?)
    }

    fn random_hex(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT lower(hex(randomblob(4)))", [], |row| row.get(0))?)
    }

    pub fn new_id(&self, prefix: &str) -> Result<String> {
        Ok(format!("{prefix}-{}", self.random_hex()?))
    }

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

    // ---- Agent profiles ----------------------------------------------------

    pub fn agents(&self) -> Result<Vec<AgentProfile>> {
        self.list(AGENT)
    }

    pub fn agent(&self, id: &str) -> Result<AgentProfile> {
        self.get(AGENT, id)
    }

    pub fn create_agent(&self, input: AgentInput) -> Result<AgentProfile> {
        let input = self.known_tools(clean_agent(input)?)?;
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
        let input = self.known_tools(clean_agent(input)?)?;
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

    // ponytail: not transactional with the write that follows, see `clean_tools`.
    /// Drops repeated tool ids and refuses one the project has no tool for.
    fn known_tools(&self, mut input: AgentInput) -> Result<AgentInput> {
        let mut seen = std::collections::HashSet::new();
        input.permissions.tools.retain(|id| seen.insert(id.clone()));
        if !input.permissions.tools.is_empty() {
            let policy = self.tool_policy()?;
            let known = |id: &String| policy.tools.iter().any(|t| &t.id == id);
            if !input.permissions.tools.iter().all(known) {
                return Err(Error::Validation("tool_unknown"));
            }
        }
        Ok(input)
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

    fn checked_flow(&self, mut input: FlowInput) -> Result<FlowInput> {
        input.name = input.name.trim().to_owned();
        input.description = input.description.trim().to_owned();
        for node in &mut input.nodes {
            node.config.brief = if matches!(node.kind, NodeKind::Agent | NodeKind::HumanApproval) {
                node.config.brief.trim().to_owned()
            } else {
                String::new()
            };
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
        self.list(PROVIDER)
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

    // ---- Runs ----------------------------------------------------------------
    //
    // ponytail: runs, events and approvals are listed whole and filtered in Rust.
    // One project holds a handful of runs; add a column or an index if that changes.

    /// Every run, for tests: the app reads `recent_runs` and `active_run`.
    #[cfg(test)]
    pub fn runs(&self) -> Result<Vec<Run>> {
        self.list(RUN)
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

    /// The run that owns the project right now, if any. The status is looked at in SQL, so
    /// only a run that is active is read, however many runs there are. An active run that
    /// cannot be read is an error, never "no run": something may own the project.
    pub fn active_run(&self) -> Result<Option<Run>> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.status') IN ('queued', 'running', 'awaiting_approval')
                 ELSE 0 END ORDER BY rowid LIMIT 1",
                params![RUN],
                |row| row.get(0),
            )
            .optional()?;
        data.map(|data| serde_json::from_str(&data).map_err(Error::from))
            .transpose()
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
    /// Preserve saved questions and paused agents. A native turn that was still
    /// running has no final usage checkpoint, so its worktree stays for inspection.
    /// Other unfinished turns restart with the retries they used. A pending
    /// approval is withdrawn and a budget hold is raised again at the threshold.
    pub fn interrupt_runs(&self) -> Result<Vec<String>> {
        self.atomic(|store| {
            let mut changed = Vec::new();
            // A run this version cannot read is left as it is, so the project still opens.
            for mut run in store.list_lenient::<Run>(RUN)?.0 {
                if !run.status.is_active() {
                    continue;
                }
                for node in &mut run.nodes {
                    node.restore_legacy_question(crate::run::redact_answer);
                    if !node.status.satisfies_dependents() && node.status != NodeStatus::Blocked {
                        if matches!(
                            node.status,
                            NodeStatus::AwaitingAnswer | NodeStatus::AwaitingResume
                        ) || (node.status == NodeStatus::Running
                            && !node.agent_instances.is_empty()
                            && node.agent_instances.iter().any(|instance| {
                                !instance.history.is_empty()
                                    || instance.status == InstanceStatus::Finished
                                    || instance.stopped_at_limit
                                    || instance.native_recovery
                            }))
                        {
                            for instance in &mut node.agent_instances {
                                if instance.status == InstanceStatus::Running {
                                    if instance.native_recovery {
                                        instance.status = InstanceStatus::AwaitingResume;
                                        instance.session = None;
                                        continue;
                                    }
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
                for mut approval in store.approvals(&run.id)? {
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
                store.save_run(&run)?;
                store.add_event(
                    &run.id,
                    Actor::System,
                    EventKind::RunInterrupted,
                    None,
                    None,
                )?;
                changed.push(run.id);
            }
            Ok(changed)
        })
    }

    // ---- Threads -----------------------------------------------------------

    pub fn build_thread(&self, id: String, input: ThreadCreate) -> Result<Thread> {
        let profile = self.agent(&input.profile_id)?;
        if !profile.enabled {
            return Err(Error::Validation("agent_disabled"));
        }
        let model_override = clean_model_override(input.model_override)?;
        let (title, title_is_default) = match input.title.as_deref().map(clean_thread_title) {
            Some(t) if !t.is_empty() => (t, false),
            _ => (String::new(), true),
        };
        let permission_mode = input
            .permission_mode
            .unwrap_or_else(|| PermissionMode::default_for(&profile));
        let budget = ThreadBudget::from_project_budget(&self.budget()?);
        let now = self.now()?;
        Ok(Thread {
            id,
            title,
            title_is_default,
            profile_id: profile.id,
            profile_name: profile.name,
            provider_id: profile.model_policy.provider,
            profile_model: profile.model_policy.model,
            model_override,
            location: input.location,
            permission_mode,
            skill_overrides: clean_skill_overrides(input.skill_overrides),
            task_id: input.task_id,
            status: ThreadStatus::Idle,
            active_turn: 0,
            session: None,
            usage: ThreadUsage::default(),
            budget,
            worktree_branch: None,
            base_commit: None,
            base_branch: None,
            worktree_checkpoint: None,
            queued_messages: Vec::new(),
            guide: None,
            archived: false,
            created_at: now.clone(),
            updated_at: now,
            last_turn_at: None,
        })
    }

    #[cfg(test)]
    pub fn create_thread(&self, input: ThreadCreate) -> Result<Thread> {
        let id = self.new_id("th")?;
        let thread = self.build_thread(id, input)?;
        self.put(THREAD, &thread.id, &thread)?;
        Ok(thread)
    }

    pub fn thread(&self, id: &str) -> Result<Thread> {
        self.get(THREAD, id)
    }

    pub fn save_thread(&self, thread: &Thread) -> Result<()> {
        self.put(THREAD, &thread.id, thread)
    }

    /// Threads of the project, newest updated first, capped at `limit`.
    /// Corrupted documents are skipped and counted, never blocking the listing or inflating `total`.
    pub fn recent_threads(&self, limit: usize, include_archived: bool) -> Result<RecentThreads> {
        let filter = if include_archived {
            "1 = 1"
        } else {
            "CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.archived'), 0) = 0 ELSE 1 END"
        };
        let query_sql = format!(
            "SELECT data FROM docs WHERE kind = ?1 AND ({filter})
             ORDER BY CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.updated_at'), '') ELSE '' END DESC,
                      rowid DESC"
        );
        let mut statement = self.conn.prepare(&query_sql)?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        let (mut threads, mut total, mut skipped) = (Vec::new(), 0usize, 0usize);
        for row in rows {
            match serde_json::from_str::<Thread>(&row?) {
                Ok(thread) => {
                    total += 1;
                    if threads.len() < limit {
                        threads.push(thread);
                    }
                }
                Err(_) => skipped += 1,
            }
        }
        Ok(RecentThreads {
            threads,
            total,
            skipped,
        })
    }

    /// Non-archived threads linked to `task_id`, newest updated first.
    /// Corrupted documents are skipped leniently.
    pub fn threads_for_task(&self, task_id: &str) -> Result<Vec<Thread>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN COALESCE(json_extract(data, '$.archived'), 0) = 0
              AND json_extract(data, '$.task_id') = ?2
             ELSE 0 END
             ORDER BY COALESCE(json_extract(data, '$.updated_at'), '') DESC, rowid DESC",
        )?;
        let rows = statement.query_map(params![THREAD, task_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(thread) = serde_json::from_str::<Thread>(&row?) {
                out.push(thread);
            }
        }
        Ok(out)
    }

    /// Threads currently executing a turn or waiting on an inline approval.
    /// Lenient: unreadable documents are skipped so one damaged record never hides active threads.
    pub fn active_threads(&self) -> Result<Vec<Thread>> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
             ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(thread) = serde_json::from_str::<Thread>(&row?) {
                out.push(thread);
            }
        }
        Ok(out)
    }

    /// True if any thread in the project has an active turn or pending approval.
    pub fn has_active_thread(&self) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
             ELSE 0 END",
            params![THREAD],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// True if another Local-mode thread currently owns the project checkout.
    pub fn has_active_local_thread(&self, exclude_id: Option<&str>) -> Result<bool> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.status') IN ('running', 'awaiting_approval')
              AND json_extract(data, '$.location') = 'local'
             ELSE 0 END",
        )?;
        let rows = statement.query_map(params![THREAD], |row| row.get::<_, String>(0))?;
        for row in rows {
            let id = row?;
            if exclude_id != Some(id.as_str()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn rename_thread(&self, id: &str, title: &str) -> Result<Thread> {
        let title = clean_thread_title(title);
        if title.is_empty() {
            return Err(Error::Validation("title_required"));
        }
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        thread.title = title;
        thread.title_is_default = false;
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Updates between-turn controls (optional model override and permission mode).
    pub fn update_thread_controls(
        &self,
        id: &str,
        model_override: Option<String>,
        permission_mode: PermissionMode,
    ) -> Result<Thread> {
        let model_override = clean_model_override(model_override)?;
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.model_override = model_override;
        thread.permission_mode = permission_mode;
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Updates per-conversation global skill overrides while the thread is idle and unarchived.
    pub fn update_thread_skills(
        &self,
        id: &str,
        overrides: ThreadSkillOverrides,
    ) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        thread.skill_overrides = clean_skill_overrides(overrides);
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    pub fn archive_thread(&self, id: &str) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if thread.status.is_active() {
            return Err(Error::Validation("thread_active"));
        }
        if !thread.archived {
            thread.archived = true;
            thread.status = ThreadStatus::Archived;
            thread.session = None;
            thread.queued_messages.clear();
            thread.updated_at = self.now()?;
            self.save_thread(&thread)?;
        }
        Ok(thread)
    }

    /// Restores an archived conversation to `Idle` (or `BudgetExceeded` if its budget was
    /// exhausted). A Worktree thread keeps its branch and checkpoint so the next turn rebuilds
    /// its worktree via `resume_worktree`.
    pub fn unarchive_thread(&self, id: &str) -> Result<Thread> {
        let mut thread = self.thread(id)?;
        if !thread.archived {
            return Err(Error::Validation("invalid_state"));
        }
        thread.archived = false;
        thread.status = if thread.budget.exhausted.is_some() {
            ThreadStatus::BudgetExceeded
        } else {
            ThreadStatus::Idle
        };
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Bounded, lenient local search across conversations (including optional message content),
    /// tasks, and recent runs. Snippets are sanitized and redacted plain text.
    pub fn search_project(
        &self,
        query: &str,
        options: &SearchOptions,
    ) -> Result<ProjectSearchResults> {
        let terms = search_terms(query);
        if terms.is_empty() || options.limit_per_kind == 0 {
            return Ok(ProjectSearchResults::default());
        }
        let redactor = Redactor::new(std::iter::empty());

        // 1. Threads (apply filter before message scan and before limiting hits).
        let include_archived = matches!(
            options.thread_filter,
            ThreadSearchFilter::All | ThreadSearchFilter::ArchivedOnly
        );
        let git_waiting = if options.thread_filter == ThreadSearchFilter::AttentionOnly {
            self.threads_with_pending_git_job().unwrap_or_default()
        } else {
            std::collections::HashSet::new()
        };
        let all_threads: Vec<Thread> = self
            .recent_threads(usize::MAX, include_archived)?
            .threads
            .into_iter()
            .filter(|th| match options.thread_filter {
                ThreadSearchFilter::All => true,
                ThreadSearchFilter::ActiveOnly => !th.archived,
                ThreadSearchFilter::ArchivedOnly => th.archived,
                ThreadSearchFilter::RunningOnly => !th.archived && th.status.is_active(),
                ThreadSearchFilter::AttentionOnly => {
                    !th.archived
                        && (th.status == ThreadStatus::AwaitingApproval
                            || git_waiting.contains(&th.id))
                }
                ThreadSearchFilter::GuidedOnly => !th.archived && th.guide.is_some(),
            })
            .collect();
        let mut message_snippets: HashMap<String, String> = HashMap::new();
        let longest_term_chars = terms.iter().map(|t| t.chars().count()).max().unwrap_or(0);
        if options.include_messages && longest_term_chars >= 2 && !all_threads.is_empty() {
            let allowed_ids: std::collections::HashSet<&str> =
                all_threads.iter().map(|t| t.id.as_str()).collect();
            // Bundled SQLite LOWER() only folds ASCII, so only prefilter with LIKE when a
            // pure-ASCII term of length >= 2 exists; otherwise scan the bounded window directly
            // and evaluate Unicode case-insensitive matching in Rust.
            let ascii_term = terms
                .iter()
                .filter(|t| t.is_ascii() && t.len() >= 2)
                .max_by_key(|t| t.len())
                .map(String::as_str);
            let raw_rows: Vec<String> = if let Some(term) = ascii_term {
                let pattern = format!("%{}%", escape_like(term));
                let mut stmt = self.conn.prepare(
                    "SELECT data FROM docs
                     WHERE kind = ?1 AND LOWER(data) LIKE ?2 ESCAPE '\\'
                     ORDER BY rowid DESC
                     LIMIT ?3",
                )?;
                let mapped = stmt.query_map(
                    params![THREAD_ITEM, pattern, MAX_SEARCH_ITEM_SCAN as i64],
                    |row| row.get::<_, String>(0),
                )?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            } else {
                let mut stmt = self.conn.prepare(
                    "SELECT data FROM docs
                     WHERE kind = ?1
                     ORDER BY rowid DESC
                     LIMIT ?2",
                )?;
                let mapped = stmt
                    .query_map(params![THREAD_ITEM, MAX_SEARCH_ITEM_SCAN as i64], |row| {
                        row.get::<_, String>(0)
                    })?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            };
            for row in raw_rows {
                let Ok(item) = serde_json::from_str::<ThreadItem>(&row) else {
                    continue;
                };
                if !allowed_ids.contains(item.thread_id.as_str())
                    || message_snippets.contains_key(&item.thread_id)
                {
                    continue;
                }
                let text = match &item.kind {
                    ThreadItemKind::OperatorMessage { text, .. }
                    | ThreadItemKind::AgentMessage { text, .. } => Some(text.as_str()),
                    ThreadItemKind::Reasoning { summary, .. } => Some(summary.as_str()),
                    ThreadItemKind::GuideStage { title, .. } => Some(title.as_str()),
                    _ => None,
                };
                let Some(text) = text else {
                    continue;
                };
                if matches_all_terms(text, &terms) {
                    let snippet = excerpt_for_terms(&redactor, text, &terms);
                    if !snippet.is_empty() {
                        message_snippets.insert(item.thread_id, snippet);
                    }
                }
            }
        }

        let mut threads = Vec::new();
        for thread in all_threads {
            let meta_haystack = format!(
                "{} {} {}",
                thread.title,
                thread.profile_name,
                thread.worktree_branch.as_deref().unwrap_or_default()
            );
            let meta_match = matches_all_terms(&meta_haystack, &terms);
            let snippet = message_snippets.remove(&thread.id);
            if meta_match || snippet.is_some() {
                threads.push(ThreadSearchHit {
                    id: thread.id,
                    title: thread.title,
                    profile_name: thread.profile_name,
                    status: thread.status,
                    archived: thread.archived,
                    has_guide: thread.guide.is_some(),
                    updated_at: thread.updated_at,
                    snippet,
                });
                if threads.len() >= options.limit_per_kind {
                    break;
                }
            }
        }

        // 2. Tasks.
        let mut tasks = Vec::new();
        let (all_tasks, _) = self.list_lenient::<Task>(TASK)?;
        for task in all_tasks.into_iter().rev() {
            let labels = task.labels.join(" ");
            let criteria = task.acceptance_criteria.join(" ");
            let title_match = matches_all_terms(&task.title, &terms);
            let full = format!(
                "{} {} {} {}",
                task.title, task.description, criteria, labels
            );
            if !matches_all_terms(&full, &terms) {
                continue;
            }
            let snippet = if title_match {
                None
            } else if matches_all_terms(&task.description, &terms) {
                Some(excerpt_for_terms(&redactor, &task.description, &terms))
            } else if matches_all_terms(&criteria, &terms) {
                Some(excerpt_for_terms(&redactor, &criteria, &terms))
            } else if !labels.is_empty() {
                Some(sanitize_line(&redactor, &labels, MAX_SNIPPET_CHARS))
            } else {
                None
            };
            tasks.push(TaskSearchHit {
                id: task.id,
                title: task.title,
                status: task.status,
                updated_at: task.updated_at,
                snippet: snippet.filter(|s| !s.is_empty()),
            });
            if tasks.len() >= options.limit_per_kind {
                break;
            }
        }

        // 3. Recent runs.
        let mut runs = Vec::new();
        for run in self.recent_runs(MAX_SEARCH_RUN_SCAN)?.runs {
            let haystack = format!("{} {} {}", run.task.title, run.flow.name, run.branch);
            if matches_all_terms(&haystack, &terms) {
                runs.push(RunSearchHit {
                    id: run.id,
                    task_title: run.task.title,
                    workflow_name: run.flow.name,
                    status: run.status,
                    created_at: run.created_at,
                });
                if runs.len() >= options.limit_per_kind {
                    break;
                }
            }
        }

        Ok(ProjectSearchResults {
            threads,
            tasks,
            runs,
        })
    }

    pub fn extend_thread_budget(
        &self,
        id: &str,
        dimension: BudgetDimension,
        delta: u64,
    ) -> Result<Thread> {
        if delta == 0 {
            return Err(Error::Validation("limits_invalid"));
        }
        let mut thread = self.thread(id)?;
        if thread.archived {
            return Err(Error::Validation("thread_archived"));
        }
        let usage = thread.usage.clone();
        thread.budget.extend(dimension, delta, &usage);
        if thread.status == ThreadStatus::BudgetExceeded && thread.budget.exhausted.is_none() {
            thread.status = ThreadStatus::Idle;
        }
        thread.updated_at = self.now()?;
        self.save_thread(&thread)?;
        Ok(thread)
    }

    /// Ordered transcript items of `thread_id`, skipping unreadable documents leniently.
    pub fn thread_items_lenient(&self, thread_id: &str) -> Result<(Vec<ThreadItem>, usize)> {
        let mut statement = self.conn.prepare(
            "SELECT data FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![THREAD_ITEM, thread_id], |row| {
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

    pub fn save_thread_item(&self, item: &ThreadItem) -> Result<()> {
        self.put(THREAD_ITEM, &item.id, item)
    }

    /// Unconsumed approvals never survive archive or process recovery.
    pub fn withdraw_thread_git_jobs(&self, thread_id: &str) -> Result<()> {
        let now = self.now()?;
        for mut item in self.thread_items_lenient(thread_id)?.0 {
            if let ThreadItemKind::GitJob {
                status, decided_at, ..
            } = &mut item.kind
                && matches!(*status, GitJobStatus::Pending | GitJobStatus::Approved)
            {
                *status = GitJobStatus::Withdrawn;
                *decided_at = Some(now.clone());
                self.save_thread_item(&item)?;
            }
        }
        Ok(())
    }

    /// Threads with a Git approval still waiting, found without reading any transcript.
    pub fn threads_with_pending_git_job(&self) -> Result<std::collections::HashSet<String>> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT json_extract(data, '$.thread_id') FROM docs WHERE kind = ?1
             AND CASE WHEN json_valid(data)
             THEN json_extract(data, '$.kind.type') = 'git_job'
              AND json_extract(data, '$.kind.status') = 'pending'
             ELSE 0 END",
        )?;
        let rows =
            statement.query_map(params![THREAD_ITEM], |row| row.get::<_, Option<String>>(0))?;
        let mut ids = std::collections::HashSet::new();
        for row in rows {
            ids.extend(row?);
        }
        Ok(ids)
    }

    pub fn next_thread_seq(&self, thread_id: &str) -> Result<u64> {
        let max_seq: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(CAST(json_extract(data, '$.seq') AS INTEGER))
                 FROM docs WHERE kind = ?1 AND CASE WHEN json_valid(data)
                 THEN json_extract(data, '$.thread_id') = ?2 ELSE 0 END",
                params![THREAD_ITEM, thread_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(max_seq.map_or(1, |n| u64::try_from(n).unwrap_or(0).saturating_add(1)))
    }

    /// Marks every active thread `interrupted`, closes streaming items, and withdraws any
    /// pending inline approvals. Runs on project open under `.saio/lock` and on shutdown.
    pub fn interrupt_threads(&self) -> Result<Vec<String>> {
        self.atomic(|store| {
            let mut changed = Vec::new();
            let now = store.now()?;
            for mut thread in store.list_lenient::<Thread>(THREAD)?.0 {
                store.withdraw_thread_git_jobs(&thread.id)?;
                let was_active = thread.status.is_active();
                let stale_session = thread.session.as_ref().is_some_and(|s| !s.resumable);
                let guide_running = thread
                    .guide
                    .as_ref()
                    .is_some_and(|g| g.status == GuideStatus::Running);
                if !was_active && !stale_session && !guide_running {
                    continue;
                }
                // A stage that was running waits for Continue or Cancel after a restart.
                if guide_running && let Some(guide) = thread.guide.as_mut() {
                    guide.status = GuideStatus::Paused;
                    guide.stage_turn = None;
                    if let Some(id) = guide.item_id.as_deref()
                        && let Ok(mut item) = store.get::<ThreadItem>(THREAD_ITEM, id)
                        && let ThreadItemKind::GuideStage { status, .. } = &mut item.kind
                    {
                        *status = GuideStatus::Paused;
                        store.save_thread_item(&item)?;
                    }
                    thread.updated_at = now.clone();
                    changed.push(thread.id.clone());
                }
                if was_active {
                    let (mut items, _) = store.thread_items_lenient(&thread.id)?;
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
                            ThreadItemKind::ToolCall { state, .. }
                                if *state == ToolItemState::Running =>
                            {
                                *state = ToolItemState::Failed;
                                dirty = true;
                            }
                            ThreadItemKind::Approval {
                                status, decided_at, ..
                            } if *status == ThreadApprovalStatus::Pending => {
                                *status = ThreadApprovalStatus::Withdrawn;
                                *decided_at = Some(now.clone());
                                dirty = true;
                            }
                            _ => {}
                        }
                        if dirty {
                            store.save_thread_item(item)?;
                        }
                    }
                    thread.status = ThreadStatus::Interrupted;
                    thread.updated_at = now.clone();
                    if !guide_running {
                        changed.push(thread.id.clone());
                    }
                }
                if stale_session {
                    thread.session = None;
                }
                store.save_thread(&thread)?;
            }
            Ok(changed)
        })
    }

    // ---- Project settings --------------------------------------------------

    pub fn budget(&self) -> Result<Budget> {
        Ok(self.find(SETTINGS, BUDGET_ID)?.unwrap_or_default())
    }

    pub fn save_budget(&self, budget: &Budget) -> Result<()> {
        let valid = budget.max_cost_per_task.is_finite()
            && budget.max_cost_per_task > 0.0
            && budget.max_agent_runs > 0
            && budget.max_total_tokens > 0
            && budget.max_runtime_minutes > 0
            && (1..=100).contains(&budget.warning_threshold_percent);
        if !valid {
            return Err(Error::Validation("budget_invalid"));
        }
        self.put(SETTINGS, BUDGET_ID, budget)
    }

    pub fn tool_policy(&self) -> Result<ToolPolicy> {
        Ok(self.find(SETTINGS, POLICY_ID)?.unwrap_or_default())
    }

    /// Validates and saves the policy. Returns what was saved: the policy with its new tools
    /// given ids.
    pub fn save_tool_policy(&self, policy: &ToolPolicy) -> Result<ToolPolicy> {
        let list = |entries: &[String], entry: fn(&str) -> bool| {
            let mut seen = std::collections::HashSet::new();
            entries.iter().all(|e| {
                e.trim() == e
                    && !e.is_empty()
                    && e.chars().count() <= MAX_ENTRY
                    && entry(e)
                    && seen.insert(e.as_str())
            })
        };
        let valid = list(&policy.allowlist, is_host)
            && list(&policy.denied_paths, |_| true)
            && list(&policy.denied_commands, |_| true);
        if !valid {
            return Err(Error::Validation("policy_invalid"));
        }
        let mut policy = policy.clone();
        self.clean_tools(&mut policy)?;
        self.put(SETTINGS, POLICY_ID, &policy)?;
        Ok(policy)
    }

    // ponytail: the checks and the write are not one transaction, and `known_tools` reads the
    // policy before the agent is written. That is safe under the single UI thread and the
    // project lock; wrap them in `atomic` if a second writer ever appears.
    /// Checks the tools of `policy` against its denied commands and each other, gives new
    /// ones an id, and refuses to remove one an agent still lists.
    fn clean_tools(&self, policy: &mut ToolPolicy) -> Result<()> {
        let mut names = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for tool in &mut policy.tools {
            tool.name = tool.name.trim().to_owned();
            tool.description = tool.description.trim().to_owned();
            tool.command = tool.command.trim().to_owned();
            if tool.name.is_empty() || tool.name.chars().count() > MAX_TOOL_NAME {
                return Err(Error::Validation("tool_name_required"));
            }
            if !names.insert(tool.name.to_lowercase()) {
                return Err(Error::Validation("tool_name_taken"));
            }
            if !Tool::command_ok(&tool.command) {
                return Err(Error::Validation("tool_command_invalid"));
            }
            // One space between words, so the prompt and the allow rule show the same text.
            tool.command = tool
                .command
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if is_denied(&tool.command, &policy.denied_commands) {
                return Err(Error::Validation("tool_command_denied"));
            }
            if tool.id.is_empty() {
                tool.id = self.new_id(&slug(&tool.name, "tool"))?;
            }
            if !ids.insert(tool.id.clone()) {
                return Err(Error::Validation("policy_invalid"));
            }
        }
        let removed: Vec<String> = self
            .tool_policy()?
            .tools
            .into_iter()
            .map(|t| t.id)
            .filter(|id| !ids.contains(id))
            .collect();
        let in_use = !removed.is_empty()
            && self
                .agents()?
                .iter()
                .any(|a| a.permissions.tools.iter().any(|id| removed.contains(id)));
        if in_use {
            return Err(Error::Validation("tool_in_use"));
        }
        Ok(())
    }
}

/// A host such as `api.example.com` or `*.example.com`, optionally with a port. No scheme or path.
pub fn is_host(value: &str) -> bool {
    let (host, port) = match value.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (value, None),
    };
    if let Some(port) = port
        && (port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let host = host.strip_prefix("*.").unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn clean_task(mut input: TaskInput) -> Result<TaskInput> {
    input.title = input.title.trim().to_owned();
    input.description = input.description.trim().to_owned();
    input.acceptance_criteria = trimmed(input.acceptance_criteria);
    input.labels = trimmed(input.labels);
    if input.title.is_empty() {
        return Err(Error::Validation("title_required"));
    }
    Ok(input)
}

fn clean_agent(mut input: AgentInput) -> Result<AgentInput> {
    input.name = input.name.trim().to_owned();
    input.description = input.description.trim().to_owned();
    input.role = input.role.trim().to_owned();
    input.output_schema = input.output_schema.trim().to_owned();
    input.model_policy.provider = input.model_policy.provider.trim().to_owned();
    input.model_policy.model = input.model_policy.model.trim().to_owned();
    input.model_policy.fallbacks = trimmed(input.model_policy.fallbacks);
    input.permissions.filesystem.allowed_paths =
        trimmed(input.permissions.filesystem.allowed_paths);
    input.skill_ids = dedup_trimmed(input.skill_ids);
    input.excluded_skill_ids = dedup_trimmed(input.excluded_skill_ids);
    input
        .skill_ids
        .retain(|id| !input.excluded_skill_ids.contains(id));
    if input.name.is_empty() {
        return Err(Error::Validation("name_required"));
    }
    if input.role.is_empty() {
        return Err(Error::Validation("role_required"));
    }
    if input.model_policy.provider.is_empty() || input.model_policy.model.is_empty() {
        return Err(Error::Validation("model_required"));
    }
    let limits = &input.limits;
    if [
        limits.max_turns,
        limits.max_runtime_seconds,
        limits.max_tool_calls,
        limits.max_instances,
    ]
    .contains(&0)
    {
        return Err(Error::Validation("limits_invalid"));
    }
    Ok(input)
}

fn trimmed(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect()
}

fn dedup_trimmed(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty() && seen.insert(e.clone()))
        .collect()
}

fn clean_skill_overrides(overrides: ThreadSkillOverrides) -> ThreadSkillOverrides {
    let exclude = dedup_trimmed(overrides.exclude);
    let mut include = dedup_trimmed(overrides.include);
    include.retain(|id| !exclude.contains(id));
    ThreadSkillOverrides { include, exclude }
}

fn clean_skill(mut input: SkillInput) -> Result<SkillInput> {
    use crate::skills::{
        MAX_SINGLE_SKILL_CHARS, MAX_SKILL_CATEGORY_CHARS, MAX_SKILL_DESCRIPTION_CHARS,
        MAX_SKILL_NAME_CHARS, MAX_SKILL_TAG_CHARS, MAX_SKILL_TAGS,
    };
    input.name = input.name.trim().to_owned();
    input.description = input
        .description
        .trim()
        .chars()
        .take(MAX_SKILL_DESCRIPTION_CHARS)
        .collect();
    input.category = input
        .category
        .trim()
        .chars()
        .take(MAX_SKILL_CATEGORY_CHARS)
        .collect();
    input.tags = dedup_trimmed(input.tags)
        .into_iter()
        .map(|t| t.chars().take(MAX_SKILL_TAG_CHARS).collect::<String>())
        .take(MAX_SKILL_TAGS)
        .collect();
    input.content = input
        .content
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    input.priority = input.priority.clamp(-100, 1000);

    if input.name.is_empty() {
        return Err(Error::Validation("skill_name_required"));
    }
    if input.name.chars().count() > MAX_SKILL_NAME_CHARS {
        return Err(Error::Validation("skill_name_too_long"));
    }
    if input.content.is_empty() {
        return Err(Error::Validation("skill_content_required"));
    }
    if input.content.chars().count() > MAX_SINGLE_SKILL_CHARS {
        return Err(Error::Validation("skill_content_too_long"));
    }
    if let SkillActivation::ByRole { roles } = &mut input.activation {
        *roles = dedup_trimmed(std::mem::take(roles));
        if roles.is_empty() {
            return Err(Error::Validation("skill_roles_required"));
        }
    }
    Ok(input)
}

fn clean_skill_budget(config: SkillBudgetConfig) -> Result<SkillBudgetConfig> {
    if config.target_tokens_per_agent == 0
        || config.target_tokens_per_agent > 200_000
        || config.reference_context_tokens < 4_000
        || config.reference_context_tokens > 2_000_000
        || config.warning_threshold_percent == 0
        || config.warning_threshold_percent > 100
    {
        return Err(Error::Validation("skill_budget_invalid"));
    }
    Ok(config)
}

pub(crate) fn clean_thread_title(raw: &str) -> String {
    let plain = crate::run::logs::plain(raw);
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_THREAD_TITLE)
        .collect()
}

fn clean_model_override(override_model: Option<String>) -> Result<Option<String>> {
    match override_model {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if crate::run::agent::safe_model(trimmed) {
                Ok(Some(trimmed.to_owned()))
            } else {
                Err(Error::Validation("model_required"))
            }
        }
    }
}

fn slug(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out.to_owned()
    }
}

/// Name recorded in version history.
pub fn actor() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "operator".into())
}

fn search_terms(query: &str) -> Vec<String> {
    let trimmed: String = query.chars().take(MAX_SEARCH_QUERY_CHARS).collect();
    trimmed
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|s| !s.is_empty())
        .take(MAX_SEARCH_TERMS)
        .collect()
}

fn escape_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn matches_all_terms(haystack: &str, terms: &[String]) -> bool {
    let lower = haystack.to_lowercase();
    terms.iter().all(|term| lower.contains(term.as_str()))
}

fn excerpt_for_terms(redactor: &Redactor, raw: &str, terms: &[String]) -> String {
    let clean = sanitize_line(redactor, raw, 2_000);
    if clean.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= MAX_SNIPPET_CHARS {
        return clean;
    }
    // Map lowercased byte offsets back to original character indices so characters whose
    // Unicode lowercase expands (such as `İ` -> `i\u{307}`) never produce out-of-bounds slices.
    let mut lower = String::with_capacity(clean.len());
    let mut byte_to_orig_char: Vec<(usize, usize)> = Vec::with_capacity(chars.len());
    for (orig_idx, ch) in chars.iter().enumerate() {
        let byte_start = lower.len();
        for lc in ch.to_lowercase() {
            lower.push(lc);
        }
        byte_to_orig_char.push((byte_start, orig_idx));
    }
    let match_char = terms
        .iter()
        .filter_map(|t| lower.find(t.as_str()))
        .min()
        .map(
            |byte_idx| match byte_to_orig_char.binary_search_by_key(&byte_idx, |(b, _)| *b) {
                Ok(pos) => byte_to_orig_char[pos].1,
                Err(pos) => pos.checked_sub(1).map_or(0, |p| byte_to_orig_char[p].1),
            },
        )
        .unwrap_or(0)
        .min(chars.len().saturating_sub(1));
    let start = match_char.saturating_sub(36);
    let end = (start + MAX_SNIPPET_CHARS).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < chars.len() { "…" } else { "" };
    format!("{prefix}{}{suffix}", slice.trim())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn memory() -> Store {
        let conn = Connection::open_in_memory().unwrap();
        let store = Store { conn };
        store.migrate().unwrap();
        store.ensure_providers().unwrap();
        store
    }

    pub fn task_input(title: &str) -> TaskInput {
        TaskInput {
            title: title.into(),
            description: String::new(),
            acceptance_criteria: vec![],
            priority: Priority::Medium,
            labels: vec![],
        }
    }

    pub fn agent_input(name: &str, role: &str) -> AgentInput {
        AgentInput {
            name: name.into(),
            description: String::new(),
            role: role.into(),
            model_policy: ModelPolicy {
                provider: "claude-code".into(),
                model: "sonnet".into(),
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: role.into(),
                custom: None,
            },
            permissions: AgentPermissions::read_only(),
            limits: AgentLimits::default(),
            output_schema: "ManagerAnalysis.v1".into(),
            skill_ids: Vec::new(),
            excluded_skill_ids: Vec::new(),
        }
    }

    #[test]
    fn tasks_are_created_trimmed_listed_in_order_and_moved() {
        let store = memory();
        let mut input = task_input("  First  ");
        input.labels = vec![" a ".into(), "".into()];
        let first = store.create_task(input).unwrap();
        let second = store.create_task(task_input("Second")).unwrap();
        assert_eq!(first.title, "First");
        assert_eq!(first.labels, vec!["a"]);
        assert_eq!(first.status, TaskStatus::Open);

        store.set_task_status(&first.id, TaskStatus::Done).unwrap();
        let tasks = store.tasks().unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            vec![first.id.clone(), second.id]
        );
        assert_eq!(tasks[0].status, TaskStatus::Done);

        assert_eq!(
            store.create_task(task_input("  ")).unwrap_err(),
            Error::Validation("title_required")
        );
        store.delete_task(&first.id).unwrap();
        assert_eq!(store.delete_task(&first.id).unwrap_err(), Error::NotFound);
    }

    #[test]
    fn saving_an_agent_creates_a_version_only_when_something_changed() {
        let store = memory();
        let agent = store
            .create_agent(agent_input("Code Reviewer", "reviewer"))
            .unwrap();
        assert!(agent.id.starts_with("code-reviewer-"));
        assert_eq!((agent.version, agent.versions.len()), (1, 1));

        let same = store
            .update_agent(&agent.id, AgentInput::from_profile(&agent))
            .unwrap();
        assert_eq!(same.version, 1);

        let mut edit = AgentInput::from_profile(&agent);
        edit.description = "Reads diffs".into();
        let edited = store.update_agent(&agent.id, edit).unwrap();
        assert_eq!(
            (edited.version, edited.versions.last().unwrap().change),
            (2, AgentChange::Edited)
        );

        let disabled = store.set_agent_enabled(&agent.id, false).unwrap();
        assert_eq!(
            (disabled.version, disabled.versions.last().unwrap().change),
            (3, AgentChange::Disabled)
        );
        assert_eq!(
            store.set_agent_enabled(&agent.id, false).unwrap().version,
            3
        );
    }

    #[test]
    fn agent_input_is_validated() {
        let store = memory();
        assert_eq!(
            store.create_agent(agent_input(" ", "worker")).unwrap_err(),
            Error::Validation("name_required")
        );
        assert_eq!(
            store.create_agent(agent_input("A", "")).unwrap_err(),
            Error::Validation("role_required")
        );
        let mut zero = agent_input("A", "worker");
        zero.limits.max_turns = 0;
        assert_eq!(
            store.create_agent(zero).unwrap_err(),
            Error::Validation("limits_invalid")
        );
    }

    #[test]
    fn a_layout_is_saved_without_a_new_version() {
        let store = memory();
        let agent = store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut node = FlowNode::new("manager", NodeKind::Agent);
        node.profile_id = Some(agent.id.clone());
        let input = FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![node],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        let created = store.create_flow(input.clone()).unwrap();
        assert!(created.layout.is_empty());

        let layout = BTreeMap::from([
            ("manager".to_owned(), [10.0, 20.0]),
            ("ghost".to_owned(), [1.0, 1.0]),
        ]);
        let saved = store.save_flow_layout(&created.id, &layout).unwrap();
        assert_eq!(saved.version, 1);
        assert_eq!(saved.layout.len(), 1, "unknown nodes are dropped");
        let bad = BTreeMap::from([("manager".to_owned(), [f32::NAN, 0.0])]);
        assert!(
            store
                .save_flow_layout(&created.id, &bad)
                .unwrap()
                .layout
                .is_empty()
        );

        let far = BTreeMap::from([("manager".to_owned(), [1e38, -1e38])]);
        assert_eq!(
            store.save_flow_layout(&created.id, &far).unwrap().layout["manager"],
            [LAYOUT_LIMIT, -LAYOUT_LIMIT]
        );

        store.save_flow_layout(&created.id, &layout).unwrap();
        let again = store.save_flow(&created.id, input).unwrap();
        assert_eq!(again.version, 1, "the same flow is not a new version");
        assert_eq!(
            store.flow(&created.id).unwrap().layout["manager"],
            [10.0, 20.0]
        );

        // A record from before layouts has no `layout` key.
        let mut json = serde_json::to_value(&created).unwrap();
        assert!(json.as_object_mut().unwrap().remove("layout").is_none());
        let old: WorkflowDefinition = serde_json::from_value(json).unwrap();
        assert!(old.layout.is_empty());
    }

    #[test]
    fn flows_are_validated_and_versioned() {
        let store = memory();
        let agent = store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        let mut node = FlowNode::new("manager", NodeKind::Agent);
        node.profile_id = Some(agent.id.clone());
        let input = FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![node],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        let created = store.create_flow(input.clone()).unwrap();
        assert!(created.id.starts_with("wf-flow-"));
        assert_eq!(
            store.save_flow(&created.id, input.clone()).unwrap().version,
            1
        );

        let mut edit = input.clone();
        edit.description = "changed".into();
        assert_eq!(store.save_flow(&created.id, edit).unwrap().version, 2);

        let mut ghost = input;
        ghost.nodes[0].profile_id = Some("ghost".into());
        assert_eq!(
            store.create_flow(ghost).unwrap_err(),
            Error::Validation("flow_invalid")
        );
        assert_eq!(store.flows().unwrap().len(), 1);
    }

    #[test]
    fn only_the_app_database_is_seeded_with_providers() {
        let dir = crate::project::tests::Scratch::new("app-db");
        let project = Store::open(&dir.0.join("project.db")).unwrap();
        assert!(project.providers().unwrap().is_empty());

        let path = dir.0.join("nested").join("saio.db");
        let app = Store::open_app(&path).unwrap();
        assert_eq!(app.providers().unwrap().len(), providers::catalog().len());
        app.set_provider_enabled("codex", true).unwrap();
        drop(app);
        let again = Store::open_app(&path).unwrap();
        assert!(again.provider("codex").unwrap().enabled);
    }

    #[test]
    fn an_empty_app_database_path_is_refused() {
        assert_eq!(
            Store::open_app(Path::new("")).err(),
            Some(Error::Validation("app_db_unavailable"))
        );
    }

    #[test]
    fn providers_are_seeded_once_and_checks_are_recorded() {
        let store = memory();
        let providers = store.providers().unwrap();
        assert_eq!(providers.len(), providers::catalog().len());
        assert!(providers.iter().all(|p| !p.enabled
            && p.status == ProviderStatus::Configured
            && p.last_checked_at.is_none()));

        store.set_provider_enabled("claude-code", true).unwrap();
        store.ensure_providers().unwrap();
        assert!(
            store.provider("claude-code").unwrap().enabled,
            "seeding must not reset a provider"
        );

        let checked = store
            .record_check(
                "claude-code",
                ProviderStatus::Available,
                Some("1.2.3".into()),
            )
            .unwrap();
        assert_eq!(checked.version.as_deref(), Some("1.2.3"));
        assert!(checked.last_checked_at.is_some());
    }

    #[test]
    fn settings_default_then_validate() {
        let store = memory();
        assert_eq!(store.budget().unwrap(), Budget::default());
        assert_eq!(store.tool_policy().unwrap(), ToolPolicy::default());

        let mut budget = Budget {
            max_cost_per_task: 25.0,
            ..Budget::default()
        };
        store.save_budget(&budget).unwrap();
        assert_eq!(store.budget().unwrap().max_cost_per_task, 25.0);
        budget.warning_threshold_percent = 101;
        assert_eq!(
            store.save_budget(&budget).unwrap_err(),
            Error::Validation("budget_invalid")
        );

        let mut policy = ToolPolicy {
            allowlist: vec!["api.example.com".into(), "*.example.org:8443".into()],
            ..ToolPolicy::default()
        };
        store.save_tool_policy(&policy).unwrap();
        for bad in [
            "https://example.com",
            "localhost",
            "-a.example.com",
            "a.example.com:",
            "a b.example.com",
        ] {
            policy.allowlist = vec![bad.into()];
            assert_eq!(
                store.save_tool_policy(&policy).unwrap_err(),
                Error::Validation("policy_invalid"),
                "{bad}"
            );
        }
        policy.allowlist = vec!["a.example.com".into(), "a.example.com".into()];
        assert!(
            store.save_tool_policy(&policy).is_err(),
            "duplicates are rejected"
        );
    }

    fn tool(name: &str, command: &str) -> Tool {
        Tool {
            id: String::new(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            enabled: true,
        }
    }

    fn with_tools(tools: Vec<Tool>) -> ToolPolicy {
        ToolPolicy {
            tools,
            ..ToolPolicy::default()
        }
    }

    #[test]
    fn tools_are_validated_and_given_ids_on_save() {
        let store = memory();
        let saved = store
            .save_tool_policy(&with_tools(vec![
                tool("  Run tests  ", " cargo test "),
                tool("Status", "git status"),
            ]))
            .unwrap();
        assert_eq!(saved.tools[0].name, "Run tests");
        assert_eq!(saved.tools[0].command, "cargo test");
        assert!(saved.tools[0].id.starts_with("run-tests-"));
        assert_ne!(saved.tools[0].id, saved.tools[1].id);
        assert_eq!(store.tool_policy().unwrap(), saved);
        // Saving again keeps the ids.
        assert_eq!(store.save_tool_policy(&saved).unwrap(), saved);

        let code = |tools: Vec<Tool>| match store.save_tool_policy(&with_tools(tools)) {
            Err(Error::Validation(code)) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(vec![tool("  ", "ls")]), "tool_name_required");
        assert_eq!(
            code(vec![tool(&"n".repeat(121), "ls")]),
            "tool_name_required"
        );
        assert_eq!(
            code(vec![tool("A", "ls"), tool("a", "pwd")]),
            "tool_name_taken"
        );
        let long = format!("echo {}", "x".repeat(200));
        for bad in [
            "",
            "  ",
            &long,
            "ls | wc",
            "ls; pwd",
            "a && b",
            "echo $HOME",
            "echo `x`",
            "x > y",
            "x < y",
            "ls *",
            "(ls)",
            "echo 'x'",
            "echo \"x\"",
            "a\\b",
            "a\nb",
            "a\tb",
            "ls ?",
            "ls [a]",
            "ls {a}",
            "ls ~",
            "ls !",
            "ls #",
            "a\u{200b}b",
            "a\u{202e}b",
            "a\u{a0}b",
            "caf\u{e9}",
        ] {
            assert_eq!(
                code(vec![tool("T", bad)]),
                "tool_command_invalid",
                "{bad:?}"
            );
        }
        // Nothing was saved by the refusals.
        assert_eq!(store.tool_policy().unwrap(), saved);
        // The allowed punctuation is accepted, and runs of spaces become one.
        let more = store
            .save_tool_policy(&with_tools(vec![tool(
                "Odd",
                "run  --a=b,c  ./x/y:z+w@v%u_t-s",
            )]))
            .unwrap();
        assert_eq!(more.tools[0].command, "run --a=b,c ./x/y:z+w@v%u_t-s");
    }

    #[test]
    fn a_tool_never_matches_a_denied_command() {
        let store = memory();
        assert_eq!(
            store
                .save_tool_policy(&with_tools(vec![tool("Sudo", "sudo ls")]))
                .unwrap_err(),
            Error::Validation("tool_command_denied")
        );
        // The matcher reads the command as the policy does, so a variant does not get past it.
        for variant in [
            "SUDO ls",
            "sudo   ls",
            "/usr/bin/sudo ls",
            "env sudo ls",
            "Sudo.exe ls",
        ] {
            assert_eq!(
                store
                    .save_tool_policy(&with_tools(vec![tool("V", variant)]))
                    .unwrap_err(),
                Error::Validation("tool_command_denied"),
                "{variant}"
            );
        }
        // The other way round: a deny entry that hits a saved tool is refused.
        let saved = store
            .save_tool_policy(&with_tools(vec![tool("Install", "npm install")]))
            .unwrap();
        let mut deny = saved.clone();
        deny.denied_commands.push("npm *".into());
        assert_eq!(
            store.save_tool_policy(&deny).unwrap_err(),
            Error::Validation("tool_command_denied")
        );
        // A disabled tool counts too.
        deny.tools[0].enabled = false;
        assert!(store.save_tool_policy(&deny).is_err());
    }

    #[test]
    fn a_tool_an_agent_lists_stays_and_unknown_ones_are_refused() {
        let store = memory();
        let saved = store
            .save_tool_policy(&with_tools(vec![tool("Tests", "cargo test")]))
            .unwrap();
        let id = saved.tools[0].id.clone();

        let mut input = agent_input("Checker", "reviewer");
        input.permissions.tools = vec!["nope".into()];
        assert_eq!(
            store.create_agent(input.clone()).unwrap_err(),
            Error::Validation("tool_unknown")
        );
        input.permissions.tools = vec![id.clone(), id.clone()];
        let agent = store.create_agent(input).unwrap();
        assert_eq!(agent.permissions.tools, std::slice::from_ref(&id));

        let mut edit = AgentInput::from_profile(&agent);
        edit.permissions.tools = vec!["gone".into()];
        assert_eq!(
            store.update_agent(&agent.id, edit).unwrap_err(),
            Error::Validation("tool_unknown")
        );

        // Disabling is fine, removing is not while the agent lists it.
        let mut policy = saved.clone();
        policy.tools[0].enabled = false;
        store.save_tool_policy(&policy).unwrap();
        policy.tools.clear();
        assert_eq!(
            store.save_tool_policy(&policy).unwrap_err(),
            Error::Validation("tool_in_use")
        );
        let mut edit = AgentInput::from_profile(&agent);
        edit.permissions.tools.clear();
        let after = store.update_agent(&agent.id, edit).unwrap();
        assert_eq!(after.version, 2, "the tools are part of a version");
        store.save_tool_policy(&policy).unwrap();
        assert!(store.tool_policy().unwrap().tools.is_empty());
    }

    #[test]
    fn documents_saved_before_tools_still_load() {
        let store = memory();
        let old = serde_json::json!({
            "network_mode": "disabled", "allowlist": [], "denied_paths": [],
            "denied_commands": ["sudo *"], "escalation_default": "human_approval"
        });
        store.put(SETTINGS, POLICY_ID, &old).unwrap();
        let policy = store.tool_policy().unwrap();
        assert!(policy.tools.is_empty());
        assert_eq!(policy.denied_commands, ["sudo *"]);

        let mut permissions = serde_json::to_value(AgentPermissions::read_only()).unwrap();
        permissions.as_object_mut().unwrap().remove("tools");
        let permissions: AgentPermissions = serde_json::from_value(permissions).unwrap();
        assert!(permissions.tools.is_empty());
    }

    #[test]
    fn atomic_rolls_back_on_error() {
        let store = memory();
        let result: Result<()> = store.atomic(|s| {
            s.create_task(task_input("kept?"))?;
            Err(Error::Validation("boom"))
        });
        assert!(result.is_err());
        assert!(store.tasks().unwrap().is_empty());
    }

    #[test]
    fn threads_crud_controls_archive_lenient_listing_and_crash_recovery() {
        let store = memory();
        let ro_agent = store
            .create_agent(agent_input("Planner", "planner"))
            .unwrap();
        let mut rw_input = agent_input("Builder", "worker");
        rw_input.permissions.filesystem.write = true;
        let rw_agent = store.create_agent(rw_input).unwrap();

        // Default permission mode follows profile write capability (ADR-0015).
        let mut th_ro = store
            .create_thread(ThreadCreate {
                profile_id: ro_agent.id.clone(),
                title: None,
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        assert_eq!(th_ro.permission_mode, PermissionMode::ReadOnly);
        assert!(th_ro.title_is_default);
        assert_eq!(th_ro.base_branch, None);
        let mut old_thread = serde_json::to_value(&th_ro).unwrap();
        old_thread.as_object_mut().unwrap().remove("base_branch");
        let restored: Thread = serde_json::from_value(old_thread.clone()).unwrap();
        assert_eq!(restored, th_ro);
        store.put(THREAD, &th_ro.id, &old_thread).unwrap();
        assert_eq!(store.thread(&th_ro.id).unwrap(), th_ro);

        let mut th_rw = store
            .create_thread(ThreadCreate {
                profile_id: rw_agent.id.clone(),
                title: Some("  Fix parser\u{1b}[31m  ".into()),
                model_override: Some("opus".into()),
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        assert_eq!(th_rw.permission_mode, PermissionMode::Ask);
        assert_eq!(th_rw.title, "Fix parser");
        assert_eq!(th_rw.effective_model(), "opus");

        // Between-turn control updates work while Idle.
        th_rw = store
            .update_thread_controls(&th_rw.id, None, PermissionMode::Auto)
            .unwrap();
        assert_eq!(th_rw.permission_mode, PermissionMode::Auto);
        assert_eq!(th_rw.effective_model(), "sonnet");

        // Rename works and rejects blank titles.
        assert_eq!(
            store.rename_thread(&th_rw.id, "   ").unwrap_err(),
            Error::Validation("title_required")
        );
        th_rw = store.rename_thread(&th_rw.id, "Renamed thread").unwrap();
        assert_eq!(th_rw.title, "Renamed thread");

        // Simulate active Local thread with streaming item + pending approval.
        th_rw.status = ThreadStatus::AwaitingApproval;
        th_rw.active_turn = 1;
        store.save_thread(&th_rw).unwrap();
        assert!(store.has_active_thread().unwrap());
        assert!(store.has_active_local_thread(None).unwrap());
        assert!(!store.has_active_local_thread(Some(&th_rw.id)).unwrap());

        // Controls and archive are refused while active.
        assert_eq!(
            store
                .update_thread_controls(&th_rw.id, None, PermissionMode::Ask)
                .unwrap_err(),
            Error::Validation("thread_active")
        );
        assert_eq!(
            store.archive_thread(&th_rw.id).unwrap_err(),
            Error::Validation("thread_active")
        );

        let now = store.now().unwrap();
        store
            .save_thread_item(&ThreadItem {
                id: "ti-1".into(),
                thread_id: th_rw.id.clone(),
                turn: 1,
                seq: 1,
                created_at: now.clone(),
                kind: ThreadItemKind::AgentMessage {
                    text: "partial".into(),
                    streaming: true,
                },
            })
            .unwrap();
        store
            .save_thread_item(&ThreadItem {
                id: "ti-2".into(),
                thread_id: th_rw.id.clone(),
                turn: 1,
                seq: 2,
                created_at: now,
                kind: ThreadItemKind::Approval {
                    request_id: "req-1".into(),
                    turn: 1,
                    action: ThreadApprovalAction::WriteFile {
                        path: "src/lib.rs".into(),
                    },
                    description: "Write src/lib.rs".into(),
                    status: ThreadApprovalStatus::Pending,
                    decided_at: None,
                    reason: None,
                },
            })
            .unwrap();

        // Corrupted thread doc is skipped leniently in active_threads and recent_threads
        // without inflating `total` or consuming `limit`.
        store.put_raw(THREAD, "th-broken", "{not-json");
        let active = store.active_threads().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, th_rw.id);
        let recent = store.recent_threads(10, false).unwrap();
        assert_eq!(recent.threads.len(), 2);
        assert_eq!(recent.total, 2);
        assert_eq!(recent.skipped, 1);
        let limited = store.recent_threads(2, false).unwrap();
        assert_eq!(limited.threads.len(), 2);
        assert_eq!(limited.total, 2);

        // Crash recovery interrupts active threads, closes streaming items, withdraws approvals,
        // and clears stale non-resumable session refs even on idle threads.
        th_ro.session = Some(ThreadSessionRef {
            provider: "claude-code".into(),
            session_id: "ext-stale".into(),
            client_version: None,
            resumable: false,
        });
        store.save_thread(&th_ro).unwrap();
        let interrupted = store.interrupt_threads().unwrap();
        assert_eq!(interrupted, vec![th_rw.id.clone()]);
        assert!(!store.has_active_thread().unwrap());
        assert!(store.thread(&th_ro.id).unwrap().session.is_none());
        let recovered = store.thread(&th_rw.id).unwrap();
        assert_eq!(recovered.status, ThreadStatus::Interrupted);
        let (items, _) = store.thread_items_lenient(&th_rw.id).unwrap();
        assert!(matches!(
            items[0].kind,
            ThreadItemKind::AgentMessage {
                streaming: false,
                ..
            }
        ));
        assert!(matches!(
            items[1].kind,
            ThreadItemKind::Approval {
                status: ThreadApprovalStatus::Withdrawn,
                ..
            }
        ));

        // Multi-dimension budget exhaustion: extending one dimension keeps BudgetExceeded
        // pointing at the remaining exhausted dimension until all exceeded limits are extended.
        let mut over = recovered;
        over.usage.turns = over.budget.max_turns;
        over.usage.total_tokens = over.budget.max_total_tokens;
        over.budget.exhausted = Some(BudgetDimension::Turns);
        over.status = ThreadStatus::BudgetExceeded;
        store.save_thread(&over).unwrap();
        let still_over = store
            .extend_thread_budget(&over.id, BudgetDimension::Turns, 5)
            .unwrap();
        assert_eq!(still_over.status, ThreadStatus::BudgetExceeded);
        assert_eq!(still_over.budget.exhausted, Some(BudgetDimension::Tokens));
        assert_eq!(still_over.usage.turns, over.usage.turns);
        assert_eq!(still_over.budget.max_turns, over.budget.max_turns + 5);

        let extended = store
            .extend_thread_budget(&over.id, BudgetDimension::Tokens, 100_000)
            .unwrap();
        assert_eq!(extended.status, ThreadStatus::Idle);
        assert_eq!(extended.budget.exhausted, None);

        // Archiving hides from default recent listing and blocks further mutations.
        let archived = store.archive_thread(&th_ro.id).unwrap();
        assert!(archived.archived);
        assert_eq!(archived.status, ThreadStatus::Archived);
        assert_eq!(store.recent_threads(10, false).unwrap().threads.len(), 1);
        assert_eq!(
            store.rename_thread(&th_ro.id, "nope").unwrap_err(),
            Error::Validation("thread_archived")
        );
    }

    #[test]
    fn crash_recovery_pauses_a_running_guide_and_its_stage_card() {
        let store = memory();
        let agent = store.create_agent(agent_input("Chat", "worker")).unwrap();
        let mut thread = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: None,
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        let stage = GuideStage {
            node_id: "plan".into(),
            title: "Plan".into(),
            gate: false,
            prompt: String::new(),
        };
        thread.status = ThreadStatus::Running;
        thread.active_turn = 1;
        thread.guide = Some(ThreadGuide {
            flow_id: "f".into(),
            flow_name: "F".into(),
            stages: vec![stage],
            current: 0,
            status: GuideStatus::Running,
            stage_turn: Some(1),
            item_id: Some("ti-guide".into()),
        });
        store.save_thread(&thread).unwrap();
        store
            .save_thread_item(&ThreadItem {
                id: "ti-guide".into(),
                thread_id: thread.id.clone(),
                turn: 1,
                seq: 1,
                created_at: store.now().unwrap(),
                kind: ThreadItemKind::GuideStage {
                    index: 0,
                    total: 1,
                    title: "Plan".into(),
                    gate: false,
                    status: GuideStatus::Running,
                    brief: String::new(),
                },
            })
            .unwrap();

        assert_eq!(store.interrupt_threads().unwrap(), vec![thread.id.clone()]);
        let recovered = store.thread(&thread.id).unwrap();
        assert_eq!(recovered.status, ThreadStatus::Interrupted);
        let guide = recovered.guide.unwrap();
        assert_eq!(guide.status, GuideStatus::Paused);
        assert_eq!(guide.current, 0);
        let (items, _) = store.thread_items_lenient(&thread.id).unwrap();
        assert!(matches!(
            items[0].kind,
            ThreadItemKind::GuideStage {
                status: GuideStatus::Paused,
                ..
            }
        ));

        // A waiting guide is not touched by a restart.
        let mut waiting = store.thread(&thread.id).unwrap();
        waiting.status = ThreadStatus::Idle;
        waiting.guide.as_mut().unwrap().status = GuideStatus::Waiting;
        store.save_thread(&waiting).unwrap();
        assert!(store.interrupt_threads().unwrap().is_empty());
        assert_eq!(
            store.thread(&thread.id).unwrap().guide.unwrap().status,
            GuideStatus::Waiting
        );
    }

    #[test]
    fn threads_for_task_lists_only_non_archived_linked_threads() {
        let store = memory();
        let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
        let task_a = store.create_task(task_input("Task A")).unwrap();
        let task_b = store.create_task(task_input("Task B")).unwrap();

        let th_a1 = store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some("First A".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: Some(task_a.id.clone()),
                skill_overrides: Default::default(),
            })
            .unwrap();
        let th_a2 = store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some("Archived A".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: Some(task_a.id.clone()),
                skill_overrides: Default::default(),
            })
            .unwrap();
        store.archive_thread(&th_a2.id).unwrap();
        let _th_b = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: Some("For B".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: Some(task_b.id.clone()),
                skill_overrides: Default::default(),
            })
            .unwrap();

        let linked = store.threads_for_task(&task_a.id).unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].id, th_a1.id);
    }

    #[test]
    fn queued_messages_backward_compat_preserved_on_interrupt_and_cleared_on_archive() {
        let store = memory();
        let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
        let mut th = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: Some("Queued thread".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        assert!(th.queued_messages.is_empty());

        // Legacy JSON without `queued_messages` deserializes with an empty queue.
        let mut legacy = serde_json::to_value(&th).unwrap();
        legacy.as_object_mut().unwrap().remove("queued_messages");
        let decoded: Thread = serde_json::from_value(legacy).unwrap();
        assert!(decoded.queued_messages.is_empty());

        // Active thread with queued messages preserves them on crash/startup recovery.
        th.status = ThreadStatus::Running;
        th.queued_messages = vec![
            QueuedMessage {
                id: "qm-1".into(),
                text: "First queued".into(),
                attachments: Vec::new(),
                created_at: store.now().unwrap(),
            },
            QueuedMessage {
                id: "qm-2".into(),
                text: "Second queued".into(),
                attachments: Vec::new(),
                created_at: store.now().unwrap(),
            },
        ];
        store.save_thread(&th).unwrap();
        let interrupted = store.interrupt_threads().unwrap();
        assert_eq!(interrupted, vec![th.id.clone()]);
        let after_interrupt = store.thread(&th.id).unwrap();
        assert_eq!(after_interrupt.status, ThreadStatus::Interrupted);
        assert_eq!(after_interrupt.queued_messages.len(), 2);
        assert_eq!(after_interrupt.queued_messages[0].text, "First queued");
        assert_eq!(after_interrupt.queued_messages[1].text, "Second queued");

        // Archiving clears any leftover queued messages.
        let archived = store.archive_thread(&th.id).unwrap();
        assert!(archived.archived);
        assert!(archived.queued_messages.is_empty());
    }

    #[test]
    fn unarchive_restores_idle_or_budget_exceeded_and_refuses_active_threads() {
        let store = memory();
        let agent = store.create_agent(agent_input("Worker", "worker")).unwrap();
        let mut th = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: Some("Restorable".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Worktree,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();

        // Refuses non-archived thread.
        assert_eq!(
            store.unarchive_thread(&th.id).unwrap_err(),
            Error::Validation("invalid_state")
        );

        // Normal archive -> restore -> Idle.
        store.archive_thread(&th.id).unwrap();
        assert_eq!(
            store
                .recent_threads(usize::MAX, true)
                .unwrap()
                .threads
                .iter()
                .filter(|t| t.archived)
                .count(),
            1
        );
        let restored = store.unarchive_thread(&th.id).unwrap();
        assert!(!restored.archived);
        assert_eq!(restored.status, ThreadStatus::Idle);
        assert_eq!(
            store
                .recent_threads(usize::MAX, true)
                .unwrap()
                .threads
                .iter()
                .filter(|t| t.archived)
                .count(),
            0
        );

        // Budget-exhausted thread archived -> restore -> BudgetExceeded.
        th = store.thread(&th.id).unwrap();
        th.budget.exhausted = Some(BudgetDimension::Turns);
        th.status = ThreadStatus::BudgetExceeded;
        store.save_thread(&th).unwrap();
        store.archive_thread(&th.id).unwrap();
        let restored_budget = store.unarchive_thread(&th.id).unwrap();
        assert!(!restored_budget.archived);
        assert_eq!(restored_budget.status, ThreadStatus::BudgetExceeded);
    }

    #[test]
    fn search_project_matches_threads_messages_tasks_runs_and_redacts_snippets() {
        let store = memory();
        let agent = store
            .create_agent(agent_input("Builder", "worker"))
            .unwrap();
        let task = store
            .create_task(TaskInput {
                title: "Implement search bar".into(),
                description: "Add sidebar filter and archive restore".into(),
                acceptance_criteria: vec!["Works offline".into()],
                priority: Priority::High,
                labels: vec!["ui".into(), "history".into()],
            })
            .unwrap();
        let active_th = store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some("Sidebar redesign".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: Some(task.id.clone()),
                skill_overrides: Default::default(),
            })
            .unwrap();
        let archived_th = store
            .create_thread(ThreadCreate {
                profile_id: agent.id,
                title: Some("Old billing discussion".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        store
            .save_thread_item(&ThreadItem {
                id: "ti-secret".into(),
                thread_id: active_th.id.clone(),
                turn: 1,
                seq: 1,
                created_at: store.now().unwrap(),
                kind: ThreadItemKind::AgentMessage {
                    text: "Investigated \u{202E}zephyr token=sk-ant-api03-1234567890abcdefghijklmnop in logs".into(),
                    streaming: false,
                },
            })
            .unwrap();
        store.archive_thread(&archived_th.id).unwrap();
        // Insert a corrupt row to verify lenient skipping.
        store
            .conn
            .execute(
                "INSERT INTO docs (kind, id, data) VALUES (?1, ?2, ?3)",
                params![THREAD_ITEM, "ti-bad", "{not json"],
            )
            .unwrap();

        // Message body search finds active thread with redacted, sanitized snippet.
        let hits = store
            .search_project("zephyr", &SearchOptions::default())
            .unwrap();
        assert_eq!(hits.threads.len(), 1);
        assert_eq!(hits.threads[0].id, active_th.id);
        let snippet = hits.threads[0].snippet.as_deref().unwrap();
        assert!(snippet.contains("zephyr"));
        assert!(snippet.contains("[redacted]"));
        assert!(!snippet.contains("sk-ant-api03-"));
        assert!(!snippet.contains('\u{202E}'));

        // Archived filtering respected.
        let excl = store
            .search_project(
                "billing",
                &SearchOptions {
                    thread_filter: ThreadSearchFilter::ActiveOnly,
                    ..SearchOptions::default()
                },
            )
            .unwrap();
        assert!(excl.threads.is_empty());
        let incl = store
            .search_project("billing", &SearchOptions::default())
            .unwrap();
        assert_eq!(incl.threads.len(), 1);
        assert!(incl.threads[0].archived);

        // Task search matches description and labels.
        let task_hits = store
            .search_project("archive restore", &SearchOptions::default())
            .unwrap();
        assert_eq!(task_hits.tasks.len(), 1);
        assert_eq!(task_hits.tasks[0].id, task.id);
        assert!(task_hits.tasks[0].snippet.is_some());
    }

    #[test]
    fn search_handles_expanding_unicode_snippets_non_ascii_prefilter_and_archived_limit() {
        let store = memory();
        let agent = store
            .create_agent(agent_input("Builder", "worker"))
            .unwrap();

        // 1. Expanding lowercase character (`İ` -> 2 chars) before match must never panic.
        let th_uni = store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some("Unicode test".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        let expanding = format!("{} needle AÇÃO", "İ".repeat(130));
        store
            .save_thread_item(&ThreadItem {
                id: "ti-uni".into(),
                thread_id: th_uni.id.clone(),
                turn: 1,
                seq: 1,
                created_at: store.now().unwrap(),
                kind: ThreadItemKind::AgentMessage {
                    text: expanding,
                    streaming: false,
                },
            })
            .unwrap();
        let needle_hits = store
            .search_project("needle", &SearchOptions::default())
            .unwrap();
        assert_eq!(needle_hits.threads.len(), 1);
        assert!(
            needle_hits.threads[0]
                .snippet
                .as_deref()
                .unwrap()
                .contains("needle")
        );

        // 2. Non-ASCII uppercase message (`AÇÃO`) is found when searching lowercase (`ação`).
        let acao_hits = store
            .search_project("ação", &SearchOptions::default())
            .unwrap();
        assert_eq!(acao_hits.threads.len(), 1);
        assert_eq!(acao_hits.threads[0].id, th_uni.id);

        // 3. ArchivedOnly filter applies BEFORE limit_per_kind so newer live threads cannot hide
        // older archived hits.
        let old_archived = store
            .create_thread(ThreadCreate {
                profile_id: agent.id.clone(),
                title: Some("Shared keyword archived".into()),
                model_override: None,
                permission_mode: None,
                location: ExecutionLocation::Local,
                task_id: None,
                skill_overrides: Default::default(),
            })
            .unwrap();
        store.archive_thread(&old_archived.id).unwrap();
        for idx in 0..6 {
            store
                .create_thread(ThreadCreate {
                    profile_id: agent.id.clone(),
                    title: Some(format!("Shared keyword live {idx}")),
                    model_override: None,
                    permission_mode: None,
                    location: ExecutionLocation::Local,
                    task_id: None,
                    skill_overrides: Default::default(),
                })
                .unwrap();
        }
        let archived_only = store
            .search_project(
                "shared keyword",
                &SearchOptions {
                    thread_filter: ThreadSearchFilter::ArchivedOnly,
                    include_messages: true,
                    limit_per_kind: 3,
                },
            )
            .unwrap();
        assert_eq!(archived_only.threads.len(), 1);
        assert_eq!(archived_only.threads[0].id, old_archived.id);
    }

    #[test]
    fn global_skills_crud_versioning_validation_and_budget_work() {
        let store = memory();
        assert!(store.skills().unwrap().is_empty());
        assert_eq!(store.skill_budget().unwrap(), SkillBudgetConfig::default());

        let created = store
            .create_skill(
                SkillInput {
                    name: "  Rust Safety  ".into(),
                    description: "Prefer safe Rust idioms.".into(),
                    category: "Engineering".into(),
                    tags: vec!["rust".into(), "rust".into(), " safety ".into()],
                    content: "Avoid unwrap in production code.".into(),
                    activation: SkillActivation::ByRole {
                        roles: vec!["worker".into(), "worker".into()],
                    },
                    priority: 10,
                },
                SkillChange::Created,
            )
            .unwrap();
        assert_eq!(created.name, "Rust Safety");
        assert_eq!(created.version, 1);
        assert_eq!(created.tags, vec!["rust", "safety"]);
        assert_eq!(
            created.activation,
            SkillActivation::ByRole {
                roles: vec!["worker".into()]
            }
        );

        // No-op edit does not bump version.
        let same = store
            .update_skill(&created.id, SkillInput::from_skill(&created))
            .unwrap();
        assert_eq!(same.version, 1);

        // Real edit bumps version and records history.
        let mut edited_input = SkillInput::from_skill(&created);
        edited_input.content.push_str("\nAdd focused tests.");
        let edited = store.update_skill(&created.id, edited_input).unwrap();
        assert_eq!(edited.version, 2);
        assert_eq!(edited.versions.last().unwrap().change, SkillChange::Edited);

        // Toggle enabled/disabled.
        let disabled = store.set_skill_enabled(&created.id, false).unwrap();
        assert!(!disabled.enabled);
        assert_eq!(disabled.version, 3);
        assert_eq!(
            disabled.versions.last().unwrap().change,
            SkillChange::Disabled
        );

        // Validation errors.
        assert_eq!(
            store
                .create_skill(
                    SkillInput {
                        name: "   ".into(),
                        description: String::new(),
                        category: String::new(),
                        tags: vec![],
                        content: "Body".into(),
                        activation: SkillActivation::Global,
                        priority: 0,
                    },
                    SkillChange::Created,
                )
                .unwrap_err(),
            Error::Validation("skill_name_required")
        );
        assert_eq!(
            store
                .create_skill(
                    SkillInput {
                        name: "Roleless".into(),
                        description: String::new(),
                        category: String::new(),
                        tags: vec![],
                        content: "Body".into(),
                        activation: SkillActivation::ByRole { roles: vec![] },
                        priority: 0,
                    },
                    SkillChange::Created,
                )
                .unwrap_err(),
            Error::Validation("skill_roles_required")
        );

        // Skill budget config.
        let saved_budget = store
            .save_skill_budget(SkillBudgetConfig {
                target_tokens_per_agent: 2_500,
                reference_context_tokens: 200_000,
                warning_threshold_percent: 75,
            })
            .unwrap();
        assert_eq!(store.skill_budget().unwrap(), saved_budget);
        assert_eq!(
            store
                .save_skill_budget(SkillBudgetConfig {
                    target_tokens_per_agent: 0,
                    ..SkillBudgetConfig::default()
                })
                .unwrap_err(),
            Error::Validation("skill_budget_invalid")
        );

        // Delete removes the record.
        store.delete_skill(&created.id).unwrap();
        assert!(store.skills().unwrap().is_empty());
    }
}
