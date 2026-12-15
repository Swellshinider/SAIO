//! A project on disk: `<project>/.saio/` with the database, a lock file and a
//! `.gitignore`, plus the per-user list of recent projects.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{AgentChange, AgentVersion, FlowVersion, Project, Section};
use crate::store::{self, Store};

pub const DIR: &str = ".saio";
const DB: &str = "saio.db";
const LOCK: &str = "lock";
const SESSIONS: &str = "sessions";
const RECENT_LIMIT: usize = 20;

/// An open project. Holding it keeps the project's lock, so no other SAIO
/// process can write the same data.
pub struct Workspace {
    pub info: Project,
    pub store: Store,
    _lock: File,
}

pub fn db_path(root: &Path) -> PathBuf {
    root.join(DIR).join(DB)
}

pub fn is_initialized(root: &Path) -> bool {
    db_path(root).is_file()
}

/// Resolves `path` to an existing directory, without the Windows `\\?\` prefix.
pub fn canonical(path: &Path) -> Result<PathBuf> {
    let resolved = fs::canonicalize(path).map_err(|_| Error::Validation("path_invalid"))?;
    if !resolved.is_dir() {
        return Err(Error::Validation("path_invalid"));
    }
    let text = resolved.to_string_lossy();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => resolved,
    })
}

fn acquire_lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(root.join(DIR).join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Locked),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Refuses a link where SAIO keeps its files, so a project (a cloned repository
/// is untrusted input) cannot redirect SAIO's writes to somewhere else.
fn check_links(root: &Path) -> Result<()> {
    let dir = root.join(DIR);
    let names = [
        DB,
        "saio.db-wal",
        "saio.db-shm",
        LOCK,
        ".gitignore",
        "runs",
        "worktrees",
        "memory",
        SESSIONS,
    ];
    let paths = std::iter::once(dir.clone()).chain(names.iter().map(|name| dir.join(name)));
    for path in paths {
        if is_link(&path) {
            return Err(Error::Validation("unsafe_path"));
        }
    }
    Ok(())
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Where a client keeps the files of one conversation. The id comes from the project's own
/// database, which a cloned repository can ship, so it must be a plain folder name. A link
/// is refused at each use, because one can appear while the project is open.
pub(crate) fn session_dir(root: &Path, thread_id: &str) -> Result<PathBuf> {
    let sessions = root.join(DIR).join(SESSIONS);
    let dir = sessions.join(thread_id);
    if !crate::run::git::is_safe_name(thread_id) || is_link(&sessions) || is_link(&dir) {
        return Err(Error::Validation("unsafe_path"));
    }
    Ok(dir)
}

/// Writes a file of SAIO's own in place of whatever has its name, so a link left there is
/// removed and never written through.
pub(crate) fn replace_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    std::io::Write::write_all(&mut options.open(path)?, contents)
}

/// Opens an initialized project and takes its lock.
pub fn open(root: &Path) -> Result<Workspace> {
    let root = canonical(root)?;
    check_links(&root)?;
    if !is_initialized(&root) {
        return Err(Error::NotInitialized);
    }
    let lock = acquire_lock(&root)?;
    let store = Store::open(&db_path(&root))?;
    let info = store.project()?;
    // The lock proves no process is running a run or thread turn in this project, so any
    // work still marked active was cut short by a close or a crash.
    store.interrupt_runs()?;
    store.interrupt_threads()?;
    Ok(Workspace {
        info,
        store,
        _lock: lock,
    })
}

/// Settings to copy from another initialized project.
#[derive(Clone, Debug)]
pub struct CopyRequest {
    pub source: PathBuf,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug)]
pub struct CreateRequest {
    pub name: String,
    pub description: String,
    pub copy: Option<CopyRequest>,
    /// Start with the default agents and workflow, unless the agents are copied.
    pub defaults: bool,
}

/// Initializes `root` as a project. Either the whole project is created or nothing is.
pub fn create(root: &Path, request: CreateRequest) -> Result<Workspace> {
    let root = canonical(root)?;
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(Error::Validation("name_required"));
    }
    if is_initialized(&root) {
        return Err(Error::AlreadyInitialized);
    }

    // Everything that can be refused is checked before the first file is written.
    let source = match &request.copy {
        None => None,
        Some(copy) => {
            let has = |s| copy.sections.contains(&s);
            if copy.sections.is_empty() {
                return Err(Error::Validation("sections_required"));
            }
            if has(Section::Flows) && !has(Section::Agents) {
                return Err(Error::Validation("agents_required"));
            }
            let source = canonical(&copy.source).map_err(|_| Error::NotFound)?;
            if source == root {
                return Err(Error::Validation("source_is_self"));
            }
            if !is_initialized(&source) {
                return Err(Error::NotFound);
            }
            Some((Store::open_read_only(&db_path(&source))?, &copy.sections))
        }
    };

    // Copying the agents brings the source's own, so the defaults would only duplicate them.
    let defaults = request.defaults
        && !request
            .copy
            .as_ref()
            .is_some_and(|copy| copy.sections.contains(&Section::Agents));
    build(&root, &name, request.description.trim(), source, defaults)
}

fn build(
    root: &Path,
    name: &str,
    description: &str,
    source: Option<(Store, &Vec<Section>)>,
    defaults: bool,
) -> Result<Workspace> {
    check_links(root)?;
    let dir = root.join(DIR);
    let created_dir = !dir.exists();
    fs::create_dir_all(&dir)?;
    // Whoever holds the lock owns the directory. Failing here touches nothing:
    // the data may belong to another process that got there first.
    let lock = acquire_lock(root)?;
    if is_initialized(root) {
        return Err(Error::AlreadyInitialized);
    }
    let built = (|| {
        fs::write(dir.join(".gitignore"), "*\n")?;
        let store = Store::open(&db_path(root))?;
        store.atomic(|store| {
            let now = store.now()?;
            store.set_project(&Project {
                id: store.new_id("p")?,
                name: name.to_owned(),
                description: description.to_owned(),
                path: root.to_string_lossy().into_owned(),
                created_at: now.clone(),
            })?;
            if let Some((source, sections)) = &source {
                copy_settings(store, source, sections, &now)?;
            }
            if defaults {
                crate::defaults::seed(store)?;
            }
            Ok(())
        })?;
        let info = store.project()?;
        Ok((store, info))
    })();
    let (store, info) = match built {
        Ok(built) => built,
        Err(error) => {
            // Under the lock, with no database before we started: these files are ours.
            for suffix in ["", "-wal", "-shm"] {
                let _ = fs::remove_file(dir.join(format!("{DB}{suffix}")));
            }
            if created_dir {
                let _ = fs::remove_file(dir.join(".gitignore"));
                drop(lock);
                let _ = fs::remove_file(dir.join(LOCK));
                let _ = fs::remove_dir(&dir);
            }
            return Err(error);
        }
    };
    Ok(Workspace {
        info,
        store,
        _lock: lock,
    })
}

/// Copies the chosen sections by value. IDs keep their relationships because
/// the destination starts empty. Versions start over. Tasks, credentials and
/// providers (app-wide) are never copied.
fn copy_settings(dest: &Store, source: &Store, sections: &[Section], now: &str) -> Result<()> {
    let has = |section| sections.contains(&section);
    // One consistent view, so a workflow never arrives without the agents it names.
    let (agents, flows, budget, policy) = source.snapshot(|s| {
        Ok((
            if has(Section::Agents) {
                s.agents()?
            } else {
                vec![]
            },
            if has(Section::Flows) {
                s.flows()?
            } else {
                vec![]
            },
            if has(Section::Budget) {
                Some(s.budget()?)
            } else {
                None
            },
            if has(Section::ToolPolicy) {
                Some(s.tool_policy()?)
            } else {
                None
            },
        ))
    })?;
    let actor = store::actor();
    for mut agent in agents {
        // Its tools live in the tool policy, which may not come along.
        if !has(Section::ToolPolicy) {
            agent.permissions.tools.clear();
        }
        agent.version = 1;
        agent.updated_at = now.to_owned();
        agent.versions = vec![AgentVersion {
            version: 1,
            created_at: now.to_owned(),
            actor: actor.clone(),
            change: AgentChange::Created,
        }];
        dest.put(store::AGENT, &agent.id, &agent)?;
    }
    for mut flow in flows {
        flow.version = 1;
        flow.updated_at = now.to_owned();
        flow.versions = vec![FlowVersion {
            version: 1,
            created_at: now.to_owned(),
            actor: actor.clone(),
        }];
        dest.put(store::FLOW, &flow.id, &flow)?;
    }
    if let Some(budget) = budget {
        dest.save_budget(&budget)?;
    }
    if let Some(policy) = policy {
        dest.save_tool_policy(&policy)?;
    }
    Ok(())
}

// ---- Recent projects -------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Recent {
    pub path: String,
    pub name: String,
    pub last_opened: String,
}

/// Visual theme choice kept per user in `Registry`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub const fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// The interface scale steps, in percent.
pub const ZOOM_LEVELS: [u32; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

/// The level nearest to `percent`, so a hand-edited file never yields an unreadable window.
pub fn snap_zoom(percent: u32) -> u32 {
    ZOOM_LEVELS
        .into_iter()
        .min_by_key(|level| level.abs_diff(percent))
        .unwrap_or(100)
}

/// The next level up or down from `percent`, staying at the ends.
pub fn step_zoom(percent: u32, up: bool) -> u32 {
    let mut levels = ZOOM_LEVELS.into_iter();
    let next = if up {
        levels.find(|level| *level > percent)
    } else {
        levels.rev().find(|level| *level < percent)
    };
    next.unwrap_or_else(|| snap_zoom(percent))
}

fn default_zoom() -> u32 {
    100
}

fn default_true() -> bool {
    true
}

/// Per-user state kept outside any project: recent projects, the language, theme, sidebar
/// layout and update preferences.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Registry {
    pub locale: Option<String>,
    #[serde(default)]
    pub theme: ThemePreference,
    /// Interface scale in percent, one of `ZOOM_LEVELS`.
    #[serde(default = "default_zoom")]
    pub zoom: u32,
    pub projects: Vec<Recent>,
    #[serde(default)]
    pub open_projects: Vec<PathBuf>,
    #[serde(default)]
    pub selected_project: Option<PathBuf>,
    /// The sidebar is folded to its icon rail.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Width of the open sidebar, in points. `None` until the operator drags it.
    #[serde(default)]
    pub sidebar_width: Option<f32>,
    /// The sidebar Recents conversations section is collapsed.
    #[serde(default)]
    pub recents_collapsed: bool,
    /// The Runs right-hand inspector pane is collapsed.
    #[serde(default)]
    pub inspector_collapsed: bool,
    /// Width of the open Runs inspector pane, in points.
    #[serde(default)]
    pub inspector_width: Option<f32>,
    /// Check GitHub Releases for updates when SAIO starts (enabled by default).
    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
    /// Automatically open the in-app Release Notes after launching a newly updated version.
    #[serde(default = "default_true")]
    pub show_release_notes_after_update: bool,
    /// Last SAIO version launched by this user, used to detect post-update launches.
    #[serde(default)]
    pub last_seen_version: Option<String>,
    /// Most messages a conversation queues while its agent works.
    #[serde(default = "default_max_queued")]
    pub max_queued_messages: u32,
    /// Most files a message may attach.
    #[serde(default = "default_max_attachments")]
    pub max_attachments: u32,
    /// Minutes an idle conversation keeps its client open.
    #[serde(default = "default_idle_minutes")]
    pub idle_timeout_minutes: u32,
    /// Enter sends conversation messages; the primary modifier inserts a newline.
    #[serde(default = "default_true")]
    pub send_with_enter: bool,
    /// Agents get the project memory tool (`.saio/memory/`).
    #[serde(default = "default_true")]
    pub project_memory: bool,
    /// Where `save` writes. Only `load` sets it, so a default registry never touches the disk.
    #[serde(skip)]
    file: Option<PathBuf>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            locale: None,
            theme: ThemePreference::default(),
            zoom: default_zoom(),
            projects: Vec::new(),
            open_projects: Vec::new(),
            selected_project: None,
            sidebar_collapsed: false,
            sidebar_width: None,
            recents_collapsed: false,
            inspector_collapsed: false,
            inspector_width: None,
            check_updates_on_startup: true,
            show_release_notes_after_update: true,
            last_seen_version: None,
            max_queued_messages: default_max_queued(),
            max_attachments: default_max_attachments(),
            idle_timeout_minutes: default_idle_minutes(),
            send_with_enter: true,
            project_memory: true,
            file: None,
        }
    }
}

fn default_max_queued() -> u32 {
    10
}

fn default_max_attachments() -> u32 {
    8
}

fn default_idle_minutes() -> u32 {
    10
}

/// `SAIO_CONFIG_DIR`, else the platform's per-user config directory.
pub fn config_dir() -> Option<PathBuf> {
    // Per test thread, so parallel tests never share it and none reads the real user state.
    #[cfg(test)]
    if let Some(dir) = tests::CONFIG_DIR.with(|dir| dir.borrow().clone()) {
        return Some(dir);
    }
    if let Some(dir) = std::env::var_os("SAIO_CONFIG_DIR") {
        return Some(dir.into());
    }
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    match std::env::consts::OS {
        "windows" => var("APPDATA").map(|p| p.join("SAIO")),
        "macos" => var("HOME").map(|p| p.join("Library").join("Application Support").join("SAIO")),
        _ => var("XDG_CONFIG_HOME")
            .or_else(|| var("HOME").map(|p| p.join(".config")))
            .map(|p| p.join("saio")),
    }
}

/// The app-wide database (provider settings), next to the recent-projects list. `None` without
/// a config directory: there is no safe shared fallback, so providers stay unavailable.
pub fn app_db_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("saio.db"))
}

/// Staging folder for downloaded and SHA-256 verified update artifacts.
pub fn updates_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("updates"))
}

/// Cached sanitized release notes for offline/post-update display.
pub fn release_notes_cache_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("release-notes.json"))
}

impl Registry {
    pub fn load() -> Self {
        let file = config_dir().map(|dir| dir.join("recent.json"));
        let mut registry = file.as_deref().map(Self::load_from).unwrap_or_default();
        registry.file = file;
        registry
    }

    /// A registry that saves to `file`, as `load` would give, for tests that read it back.
    #[cfg(test)]
    pub fn saving_to(mut self, file: PathBuf) -> Self {
        self.file = Some(file);
        self
    }

    /// Missing or unreadable state is an empty registry, never an error.
    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .map(|mut registry| {
                registry.zoom = snap_zoom(registry.zoom);
                registry
            })
            .unwrap_or_default()
    }

    /// Best effort: losing the recent list must never stop the app.
    /// ponytail: last writer wins if two projects save at once.
    pub fn save(&self) {
        if let Some(file) = &self.file {
            let _ = self.save_to(file);
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // A name of its own, so two SAIO processes never write the same temporary file.
        let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let saved = fs::write(&temporary, serde_json::to_string_pretty(self)?)
            .and_then(|()| fs::rename(&temporary, path));
        if saved.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        Ok(saved?)
    }

    /// Moves a project to the front of the list.
    pub fn touch(&mut self, info: &Project, now: &str) {
        self.projects.retain(|p| p.path != info.path);
        self.projects.insert(
            0,
            Recent {
                path: info.path.clone(),
                name: info.name.clone(),
                last_opened: now.to_owned(),
            },
        );
        self.projects.truncate(RECENT_LIMIT);
    }

    /// Projects other than `current` that still exist, most recent first.
    #[cfg(test)]
    pub fn others(&self, current: &Path) -> Vec<&Recent> {
        self.projects
            .iter()
            .filter(|p| Path::new(&p.path) != current && is_initialized(Path::new(&p.path)))
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::*;
    use crate::store::tests::{agent_input, task_input};

    /// A unique temp directory, removed on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            // Tests that start together can read the same clock tick, and a folder shared by
            // two of them is removed under the one that finishes last.
            static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "saio-test-{label}-{}-{nanos}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(canonical(&dir).unwrap())
        }

        /// An app database path next to this folder, never inside the project, so tests
        /// stay off the real config directory. Removed with the folder.
        pub fn app_db(&self) -> PathBuf {
            app_db_beside(&self.0)
        }
    }

    thread_local! {
        /// What `config_dir` returns on this test thread, in place of the real one.
        pub static CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> =
            const { std::cell::RefCell::new(None) };
    }

    /// The app database path next to a test project folder. It also points this thread's
    /// `config_dir` at that folder, so a test never reads the real per-user state.
    pub fn app_db_beside(root: &Path) -> PathBuf {
        let mut name = root.file_name().unwrap().to_owned();
        name.push("-app");
        let dir = root.with_file_name(name);
        CONFIG_DIR.with(|c| *c.borrow_mut() = Some(dir.clone()));
        dir.join("saio.db")
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
            if let Some(app) = self.app_db().parent() {
                let _ = fs::remove_dir_all(app);
            }
        }
    }

    /// Opens a project that was just dropped. On Linux a process another test is
    /// starting inherits the lock file for a moment between fork and exec, so the lock
    /// can look taken for a few milliseconds after its owner is gone. Waits for that
    /// to pass, and only for `Locked`: any other error is returned at once.
    pub fn open_when_free(root: &Path) -> Workspace {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match open(root) {
                Err(Error::Locked) if std::time::Instant::now() < deadline => {
                    std::thread::yield_now();
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                other => return other.unwrap(),
            }
        }
    }

    pub fn plain(name: &str) -> CreateRequest {
        CreateRequest {
            name: name.into(),
            description: String::new(),
            copy: None,
            defaults: false,
        }
    }

    #[test]
    fn create_writes_the_data_directory_and_a_gitignore() {
        let dir = Scratch::new("create");
        let workspace = create(&dir.0, plain("  Demo  ")).unwrap();
        assert_eq!(workspace.info.name, "Demo");
        assert_eq!(Path::new(&workspace.info.path), dir.0);
        assert!(db_path(&dir.0).is_file());
        assert_eq!(
            fs::read_to_string(dir.0.join(DIR).join(".gitignore")).unwrap(),
            "*\n"
        );
        assert!(workspace.store.providers().unwrap().is_empty());
        assert!(workspace.store.agents().unwrap().is_empty());
    }

    #[test]
    fn defaults_are_seeded_unless_the_agents_are_copied() {
        let (a, b, c) = (
            Scratch::new("src"),
            Scratch::new("with"),
            Scratch::new("copied"),
        );
        let with_defaults = |name: &str, copy| CreateRequest {
            defaults: true,
            copy,
            ..plain(name)
        };
        let seeded = create(&b.0, with_defaults("Fresh", None)).unwrap();
        assert_eq!(seeded.store.agents().unwrap().len(), 3);
        assert_eq!(seeded.store.flows().unwrap().len(), 1);

        let _source = source_project(&a);
        let copy = |sections| CopyRequest {
            source: a.0.clone(),
            sections,
        };
        let copied = create(
            &c.0,
            with_defaults("Copy", Some(copy(vec![Section::Agents]))),
        )
        .unwrap();
        assert_eq!(copied.store.agents().unwrap().len(), 1);
        assert!(copied.store.flows().unwrap().is_empty());
    }

    #[test]
    fn a_second_process_cannot_open_the_same_project() {
        let dir = Scratch::new("lock");
        let first = create(&dir.0, plain("Demo")).unwrap();
        assert_eq!(open(&dir.0).err(), Some(Error::Locked));
        drop(first);
        open_when_free(&dir.0);
    }

    #[test]
    fn data_survives_a_restart() {
        let dir = Scratch::new("persist");
        let workspace = create(&dir.0, plain("Demo")).unwrap();
        workspace.store.create_task(task_input("Keep me")).unwrap();
        drop(workspace);
        let reopened = open_when_free(&dir.0);
        assert_eq!(reopened.info.name, "Demo");
        assert_eq!(reopened.store.tasks().unwrap()[0].title, "Keep me");
    }

    #[test]
    fn create_refuses_bad_input_without_writing() {
        let dir = Scratch::new("refuse");
        assert_eq!(
            create(&dir.0, plain(" ")).err(),
            Some(Error::Validation("name_required"))
        );
        assert_eq!(
            create(&dir.0.join("missing"), plain("x")).err(),
            Some(Error::Validation("path_invalid"))
        );
        assert!(!dir.0.join(DIR).exists());
        let _first = create(&dir.0, plain("Demo")).unwrap();
        assert_eq!(
            create(&dir.0, plain("Again")).err(),
            Some(Error::AlreadyInitialized)
        );
        assert_eq!(
            open(&dir.0.join("missing")).err(),
            Some(Error::Validation("path_invalid"))
        );
    }

    #[test]
    fn open_requires_an_initialized_project() {
        let dir = Scratch::new("uninit");
        assert_eq!(open(&dir.0).err(), Some(Error::NotInitialized));
    }

    fn source_project(dir: &Scratch) -> Workspace {
        let source = create(&dir.0, plain("Source")).unwrap();
        let store = &source.store;
        let manager = store
            .create_agent(agent_input("Manager", "manager"))
            .unwrap();
        store
            .update_agent(
                &manager.id,
                AgentInput {
                    description: "edited".into(),
                    ..AgentInput::from_profile(&manager)
                },
            )
            .unwrap();
        let mut node = FlowNode::new("manager", NodeKind::Agent);
        node.profile_id = Some(manager.id.clone());
        let flow = FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![node],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        };
        store.create_flow(flow).unwrap();
        store
            .save_budget(&Budget {
                max_cost_per_task: 42.0,
                ..Budget::default()
            })
            .unwrap();
        store
            .save_tool_policy(&ToolPolicy {
                network_mode: NetworkMode::Restricted,
                ..ToolPolicy::default()
            })
            .unwrap();
        store.create_task(task_input("Source task")).unwrap();
        source
    }

    fn copy_all(source: &Scratch) -> CreateRequest {
        CreateRequest {
            name: "Copy".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: source.0.clone(),
                sections: Section::ALL.to_vec(),
            }),
            defaults: false,
        }
    }

    #[test]
    fn copy_takes_settings_by_value_and_leaves_everything_else() {
        let (a, b) = (Scratch::new("src"), Scratch::new("dst"));
        let source = source_project(&a); // still open: its lock is held and the database is in use
        let dest = create(&b.0, copy_all(&a)).unwrap();

        let agents = dest.store.agents().unwrap();
        let original = source.store.agents().unwrap();
        assert_eq!(original[0].version, 2);
        assert_eq!(
            (
                agents.len(),
                agents[0].id.clone(),
                agents[0].version,
                agents[0].versions.len()
            ),
            (1, original[0].id.clone(), 1, 1)
        );
        let flows = dest.store.flows().unwrap();
        assert_eq!((flows.len(), flows[0].version), (1, 1));
        assert_eq!(
            flows[0].nodes[0].profile_id.as_deref(),
            Some(agents[0].id.as_str())
        );
        assert_eq!(dest.store.budget().unwrap().max_cost_per_task, 42.0);
        assert_eq!(
            dest.store.tool_policy().unwrap().network_mode,
            NetworkMode::Restricted
        );

        assert!(dest.store.tasks().unwrap().is_empty());
        assert_ne!(dest.info.id, source.info.id);
        assert_eq!(Path::new(&dest.info.path), b.0);

        // The copy is independent of its source.
        let mut edit = AgentInput::from_profile(&agents[0]);
        edit.description = "changed in the copy".into();
        dest.store.update_agent(&agents[0].id, edit).unwrap();
        assert_eq!(source.store.agents().unwrap()[0].description, "edited");
    }

    #[test]
    fn tools_are_copied_with_the_policy_and_agents_lose_ids_that_would_dangle() {
        let (a, b, c) = (
            Scratch::new("src"),
            Scratch::new("dst-all"),
            Scratch::new("dst-agents"),
        );
        let source = source_project(&a);
        let mut policy = source.store.tool_policy().unwrap();
        policy.tools.push(Tool {
            id: String::new(),
            name: "Tests".into(),
            description: "Runs the tests".into(),
            command: "cargo test".into(),
            enabled: true,
        });
        let tool_id = source.store.save_tool_policy(&policy).unwrap().tools[0]
            .id
            .clone();
        let agent = source.store.agents().unwrap().remove(0);
        let mut edit = AgentInput::from_profile(&agent);
        edit.permissions.tools = vec![tool_id.clone()];
        source.store.update_agent(&agent.id, edit).unwrap();

        let all = create(&b.0, copy_all(&a)).unwrap();
        assert_eq!(all.store.tool_policy().unwrap().tools[0].id, tool_id);
        assert_eq!(all.store.agents().unwrap()[0].permissions.tools, [tool_id]);

        let request = CreateRequest {
            name: "Agents".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: a.0.clone(),
                sections: vec![Section::Agents],
            }),
            defaults: false,
        };
        let agents = create(&c.0, request).unwrap();
        assert!(agents.store.tool_policy().unwrap().tools.is_empty());
        assert!(
            agents.store.agents().unwrap()[0]
                .permissions
                .tools
                .is_empty()
        );
    }

    #[test]
    fn copying_part_of_the_settings_leaves_the_rest_default() {
        let (a, b) = (Scratch::new("src"), Scratch::new("dst"));
        let _source = source_project(&a);
        let request = CreateRequest {
            name: "Partial".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: a.0.clone(),
                sections: vec![Section::Budget],
            }),
            defaults: false,
        };
        let dest = create(&b.0, request).unwrap();
        assert_eq!(dest.store.budget().unwrap().max_cost_per_task, 42.0);
        assert_eq!(dest.store.tool_policy().unwrap(), ToolPolicy::default());
        assert!(dest.store.agents().unwrap().is_empty());
    }

    #[test]
    fn an_invalid_copy_creates_nothing() {
        let (a, b, plain_dir) = (
            Scratch::new("src"),
            Scratch::new("dst"),
            Scratch::new("plain"),
        );
        let _source = source_project(&a);
        let with = |sections: Vec<Section>, source: &Path| CreateRequest {
            name: "Bad".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: source.to_path_buf(),
                sections,
            }),
            defaults: false,
        };
        let cases = [
            (
                with(vec![Section::Flows], &a.0),
                Error::Validation("agents_required"),
            ),
            (with(vec![], &a.0), Error::Validation("sections_required")),
            (
                with(vec![Section::Agents], &b.0.join("nowhere")),
                Error::NotFound,
            ),
            (with(vec![Section::Agents], &plain_dir.0), Error::NotFound), // a directory, but not a project
            (
                with(vec![Section::Agents], &b.0),
                Error::Validation("source_is_self"),
            ),
        ];
        for (request, expected) in cases {
            assert_eq!(create(&b.0, request).err().as_ref(), Some(&expected));
            assert!(
                !b.0.join(DIR).exists(),
                "{expected:?} must not leave files behind"
            );
        }
    }

    #[test]
    fn registry_round_trips_and_lists_other_existing_projects() {
        let (a, b, config) = (Scratch::new("a"), Scratch::new("b"), Scratch::new("config"));
        let first = create(&a.0, plain("First")).unwrap();
        let second = create(&b.0, plain("Second")).unwrap();

        let mut registry = Registry::default();
        registry.touch(&first.info, "2026-01-01T00:00:00Z");
        registry.touch(&second.info, "2026-01-02T00:00:00Z");
        registry.touch(&first.info, "2026-01-03T00:00:00Z");
        assert_eq!(
            registry
                .projects
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["First", "Second"]
        );

        registry.locale = Some("pt-BR".into());
        registry.sidebar_collapsed = true;
        registry.sidebar_width = Some(312.5);
        registry.inspector_collapsed = true;
        registry.inspector_width = Some(360.0);
        let file = config.0.join("nested").join("recent.json");
        registry.save_to(&file).unwrap();
        assert_eq!(Registry::load_from(&file), registry);

        // A file from before the sidebar/inspector layout was kept still loads, with the defaults.
        let old = config.0.join("old.json");
        fs::write(&old, r#"{"locale":"es","projects":[]}"#).unwrap();
        let old = Registry::load_from(&old);
        assert_eq!(old.locale.as_deref(), Some("es"));
        assert!(!old.sidebar_collapsed);
        assert_eq!(old.sidebar_width, None);
        assert!(!old.inspector_collapsed);
        assert_eq!(old.inspector_width, None);

        let others = registry.others(&a.0);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].name, "Second");

        drop((first, second));
        fs::remove_dir_all(b.0.join(DIR)).unwrap();
        assert!(
            registry.others(&a.0).is_empty(),
            "a project that lost its data is not offered"
        );

        assert_eq!(
            Registry::load_from(&config.0.join("missing.json")),
            Registry::default()
        );
        fs::write(config.0.join("bad.json"), "{").unwrap();
        assert_eq!(
            Registry::load_from(&config.0.join("bad.json")),
            Registry::default()
        );
    }

    #[test]
    fn a_creator_that_loses_the_lock_leaves_the_directory_alone() {
        let dir = Scratch::new("loser");
        fs::create_dir_all(dir.0.join(DIR)).unwrap();
        fs::write(dir.0.join(DIR).join("marker"), "x").unwrap();
        let holder = acquire_lock(&dir.0).unwrap();
        assert_eq!(create(&dir.0, plain("Late")).err(), Some(Error::Locked));
        assert!(dir.0.join(DIR).join("marker").is_file());
        drop(holder);
    }

    #[test]
    fn a_failed_creation_removes_only_what_it_created() {
        let (a, kept, fresh) = (
            Scratch::new("src"),
            Scratch::new("kept"),
            Scratch::new("fresh"),
        );
        let _source = source_project(&a);
        // A budget the destination rejects makes the copy fail after its database exists.
        let bad = Budget {
            max_agent_runs: 0,
            ..Budget::default()
        };
        rusqlite::Connection::open(db_path(&a.0))
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO docs (kind, id, data) VALUES ('settings', 'budget', ?1)",
                [serde_json::to_string(&bad).unwrap()],
            )
            .unwrap();
        let request = || CreateRequest {
            name: "Copy".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: a.0.clone(),
                sections: vec![Section::Budget],
            }),
            defaults: false,
        };

        // A data directory that was already there keeps its files, but no database is left behind.
        fs::create_dir_all(kept.0.join(DIR)).unwrap();
        fs::write(kept.0.join(DIR).join("marker"), "x").unwrap();
        assert_eq!(
            create(&kept.0, request()).err(),
            Some(Error::Validation("budget_invalid"))
        );
        assert!(kept.0.join(DIR).join("marker").is_file());
        assert!(!is_initialized(&kept.0));
        create(&kept.0, plain("Retry")).unwrap();

        // One that did not exist is gone again.
        assert_eq!(
            create(&fresh.0, request()).err(),
            Some(Error::Validation("budget_invalid"))
        );
        assert!(!fresh.0.join(DIR).exists());
    }

    fn link(target: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, at);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(target, at);
        made.is_ok()
    }

    #[test]
    fn links_inside_the_data_directory_are_refused() {
        let (dir, outside) = (Scratch::new("link"), Scratch::new("outside"));
        let target = outside.0.join("precious.txt");
        fs::write(&target, "keep").unwrap();
        fs::create_dir_all(dir.0.join(DIR)).unwrap();
        if !link(&target, &dir.0.join(DIR).join(".gitignore")) {
            return; // this account may not create links here; the Linux run covers it
        }
        assert_eq!(
            create(&dir.0, plain("x")).err(),
            Some(Error::Validation("unsafe_path"))
        );
        assert_eq!(open(&dir.0).err(), Some(Error::Validation("unsafe_path")));
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn a_link_where_runs_and_worktrees_are_kept_is_refused() {
        for name in ["runs", "worktrees", "memory", "sessions"] {
            let (dir, outside) = (Scratch::new("runlink"), Scratch::new("outside"));
            fs::create_dir_all(dir.0.join(DIR)).unwrap();
            let at = dir.0.join(DIR).join(name);
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(&outside.0, &at);
            #[cfg(windows)]
            let made = std::os::windows::fs::symlink_dir(&outside.0, &at);
            if made.is_err() {
                return; // this account may not create links here; the Linux run covers it
            }
            assert_eq!(
                create(&dir.0, plain("x")).err(),
                Some(Error::Validation("unsafe_path")),
                "{name}"
            );
            assert_eq!(open(&dir.0).err(), Some(Error::Validation("unsafe_path")));
            assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_link_that_appears_after_opening_is_refused_for_a_conversation() {
        let (dir, outside) = (Scratch::new("latelink"), Scratch::new("outside"));
        let _workspace = create(&dir.0, plain("x")).unwrap();
        assert!(session_dir(&dir.0, "thread-1").is_ok());
        for id in ["", "..", "../..", "a/b", "/tmp", r"C:\Users"] {
            assert!(session_dir(&dir.0, id).is_err(), "{id}");
        }
        let at = dir.0.join(DIR).join(SESSIONS);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside.0, &at);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&outside.0, &at);
        if made.is_err() {
            return; // this account may not create links here; the Linux run covers it
        }
        assert_eq!(
            session_dir(&dir.0, "thread-1").err(),
            Some(Error::Validation("unsafe_path"))
        );
    }

    #[test]
    fn a_link_at_the_name_of_a_file_is_replaced_and_never_written_through() {
        let (dir, outside) = (Scratch::new("replace"), Scratch::new("outside"));
        let (target, at) = (outside.0.join("precious.json"), dir.0.join("client.json"));
        fs::write(&target, "keep").unwrap();
        replace_file(&at, b"first").unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), "first");
        fs::remove_file(&at).unwrap();
        if !link(&target, &at) {
            return; // this account may not create links here; the Linux run covers it
        }
        replace_file(&at, b"second").unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), "second");
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn a_snapshot_ignores_writes_made_while_it_reads() {
        let dir = Scratch::new("snapshot");
        let writer = create(&dir.0, plain("Source")).unwrap();
        let reader = Store::open_read_only(&db_path(&dir.0)).unwrap();
        let seen = reader
            .snapshot(|reader| {
                let before = reader.agents()?.len();
                writer.store.create_agent(agent_input("Late", "manager"))?;
                Ok((before, reader.agents()?.len()))
            })
            .unwrap();
        assert_eq!(seen, (0, 0));
        assert_eq!(reader.agents().unwrap().len(), 1);
    }

    #[test]
    fn zoom_steps_through_the_levels_and_a_stored_value_snaps_to_one() {
        assert_eq!(step_zoom(100, true), 110);
        assert_eq!(step_zoom(100, false), 90);
        assert_eq!(step_zoom(200, true), 200);
        assert_eq!(step_zoom(50, false), 50);

        let dir = Scratch::new("registry-zoom");
        let file = dir.0.join("recent.json");
        fs::write(&file, r#"{"projects":[],"locale":null}"#).unwrap();
        assert_eq!(Registry::load_from(&file).zoom, 100);
        fs::write(&file, r#"{"projects":[],"locale":null,"zoom":1}"#).unwrap();
        assert_eq!(Registry::load_from(&file).zoom, 50);
        fs::write(&file, r#"{"projects":[],"locale":null,"zoom":120}"#).unwrap();
        assert_eq!(Registry::load_from(&file).zoom, 125);
    }

    #[test]
    fn registry_defaults_theme_to_system_and_round_trips_preferences() {
        let dir = Scratch::new("registry-theme");
        let file = dir.0.join("recent.json");
        fs::write(&file, r#"{"projects":[],"locale":"en"}"#).unwrap();
        let loaded = Registry::load_from(&file);
        assert_eq!(loaded.theme, ThemePreference::System);
        assert!(loaded.send_with_enter);
        assert!(loaded.project_memory);
        assert!(loaded.check_updates_on_startup);
        assert!(loaded.show_release_notes_after_update);
        assert_eq!(loaded.last_seen_version, None);

        for pref in ThemePreference::ALL {
            let reg = Registry {
                theme: pref,
                send_with_enter: false,
                project_memory: false,
                check_updates_on_startup: false,
                show_release_notes_after_update: false,
                last_seen_version: Some("0.1.0".to_owned()),
                ..Default::default()
            };
            reg.save_to(&file).unwrap();
            let round = Registry::load_from(&file);
            assert_eq!(round.theme, pref);
            assert!(!round.send_with_enter);
            assert!(!round.project_memory);
            assert!(!round.check_updates_on_startup);
            assert!(!round.show_release_notes_after_update);
            assert_eq!(round.last_seen_version.as_deref(), Some("0.1.0"));
        }
    }
}
