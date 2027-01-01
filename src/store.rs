//! Per-project SQLite store (`.saio/saio.db`).
//!
//! One `docs(kind, id, data)` table holds every record as JSON, in insertion
//! order. The schema version lives in `PRAGMA user_version`. IDs and
//! timestamps come from SQLite so no extra crates are needed.
//!
//! ponytail: JSON documents make copy-from and schema changes trivial; move to
//! real columns if a query ever needs to filter on a field.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::error::{Error, Result};
use crate::model::*;
use crate::providers;

mod automation;
mod bindings;
mod entities;
mod instructions;
mod queue;
mod runs;
mod search;
mod settings;
mod subagents;
#[cfg(test)]
pub(crate) mod tests;
mod threads;
mod triggers;
mod validate;

pub use automation::{MAX_AUTOMATION_INTERVAL_MINUTES, MIN_AUTOMATION_INTERVAL_MINUTES};
pub use search::{SearchOptions, ThreadSearchFilter};
pub(crate) use validate::clean_thread_title;
pub use validate::is_host;

const SCHEMA_VERSION: i64 = 1;

pub const PROJECT: &str = "project";
pub const TASK: &str = "task";
pub const ROLE: &str = "role";
pub const AGENT: &str = "agent";
pub const FLOW: &str = "flow";
pub const FLOW_VERSION: &str = "flow_version";
pub const FLOW_BINDING: &str = "flow_binding";
pub const PROVIDER: &str = "provider";
pub const SKILL: &str = "skill";
pub const INSTRUCTION: &str = "instruction";
pub const SETTINGS: &str = "settings";
pub const RUN: &str = "run";
pub const RUN_QUEUE: &str = "run_queue";
pub const RUN_EVENT: &str = "run_event";
pub const APPROVAL: &str = "approval";
pub const THREAD: &str = "thread";
pub const THREAD_ITEM: &str = "thread_item";
pub const SUBAGENT: &str = "subagent";
pub const SUBAGENT_ITEM: &str = "subagent_item";
pub const AUTOMATION: &str = "automation";
pub const AUTOMATION_LOG: &str = "automation_log";
const AUTOMATION_ID: &str = "default";
const QUEUE_STATE_ID: &str = "run_queue_state";
const BUDGET_ID: &str = "budget";
const POLICY_ID: &str = "tool_policy";
const SKILL_BUDGET_ID: &str = "skill_budget";
const GLOBAL_DEFAULTS_SEEDED_ID: &str = "global_defaults_seeded";

const MAX_ENTRY: usize = 120;
const MAX_TOOL_NAME: usize = 120;
const MAX_ROLE_NAME: usize = 60;
const MAX_ROLE_DESCRIPTION: usize = 300;
pub const MAX_THREAD_TITLE: usize = 120;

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

    /// Opens or creates the app-wide database (providers, roles, agents, workflows, skills and
    /// instructions), seeding starter defaults once on first install.
    pub fn open_app(path: &Path) -> Result<Self> {
        let store = Self::open_app_unseeded(path)?;
        store.ensure_global_defaults()?;
        Ok(store)
    }

    fn open_app_unseeded(path: &Path) -> Result<Self> {
        // SQLite would open an empty path as a private temporary database.
        if path.as_os_str().is_empty() {
            return Err(Error::Validation("app_db_unavailable"));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let store = Self::open(path)?;
        store.ensure_providers()?;
        store.normalize_role_names()?;
        Ok(store)
    }

    /// Opens an app database with providers only (marking defaults as already seeded so tests
    /// can build an exact set of agents and workflows).
    #[cfg(test)]
    pub fn open_app_empty(path: &Path) -> Result<Self> {
        let store = Self::open_app_unseeded(path)?;
        store.put(SETTINGS, GLOBAL_DEFAULTS_SEEDED_ID, &true)?;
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
        // Purge legacy non-runnable API provider entries left in older app databases.
        for existing in self.list::<Provider>(PROVIDER)? {
            if existing.kind == ProviderKind::Api {
                self.remove(PROVIDER, &existing.id)?;
            }
        }
        Ok(())
    }

    /// Seeds starter roles, default agents and the default workflow once on first install.
    fn ensure_global_defaults(&self) -> Result<()> {
        if self.find::<bool>(SETTINGS, GLOBAL_DEFAULTS_SEEDED_ID)? == Some(true) {
            return Ok(());
        }
        self.atomic(|store| {
            if store.find::<bool>(SETTINGS, GLOBAL_DEFAULTS_SEEDED_ID)? == Some(true) {
                return Ok(());
            }
            let client = providers::preferred_native(&store.providers()?);
            crate::defaults::seed_app_defaults(store, client)?;
            store.put(SETTINGS, GLOBAL_DEFAULTS_SEEDED_ID, &true)?;
            Ok(())
        })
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

    /// Runs `work` atomically: starts a transaction when idle, or joins the caller's transaction
    /// with a savepoint so nested calls (such as `create_flow` during `defaults::seed`) succeed.
    pub(crate) fn atomic_or_join<T>(&self, work: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        if self.conn.is_autocommit() {
            self.atomic(work)
        } else {
            self.conn.execute_batch("SAVEPOINT saio_nested")?;
            match work(self) {
                Ok(value) => {
                    self.conn.execute_batch("RELEASE SAVEPOINT saio_nested")?;
                    Ok(value)
                }
                Err(error) => {
                    let _ = self.conn.execute_batch(
                        "ROLLBACK TO SAVEPOINT saio_nested; RELEASE SAVEPOINT saio_nested",
                    );
                    Err(error)
                }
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
            .query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?)
    }

    pub fn new_id(&self, prefix: &str) -> Result<String> {
        Ok(format!("{prefix}-{}", self.random_hex()?))
    }
}

/// Name recorded in version history.
pub fn actor() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "operator".into())
}
