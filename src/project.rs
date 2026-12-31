//! A project on disk: `<project>/.saio/` with the database, a lock file and a
//! `.gitignore`, plus the per-user list of recent projects.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::model::{Project, Section};
use crate::store::Store;

mod registry;
#[cfg(test)]
pub(crate) mod tests;

pub use registry::{
    AppPreferencesPatch, Recent, Registry, ThemePreference, ZOOM_LEVELS, app_db_path, config_dir,
    release_notes_cache_path, step_zoom, updates_dir,
};

pub const DIR: &str = ".saio";
const DB: &str = "saio.db";
const LOCK: &str = "lock";
const SESSIONS: &str = "sessions";
const RECENT_LIMIT: usize = 20;
/// How long a lock that reads as held is retried (`LOCK_TRIES` tries, `LOCK_WAIT` apart).
const LOCK_TRIES: u32 = 20;
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(10);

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

/// Strips a Windows verbatim path prefix (`\\?\X:\...` -> `X:\...`,
/// `\\?\UNC\server\share...` -> `\\server\share...`). Leaves other paths untouched.
pub fn strip_windows_verbatim_str(text: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return Cow::Borrowed(text);
    };
    let bytes = rest.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':') {
        return Cow::Borrowed(rest);
    }
    if bytes
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"UNC\"))
    {
        let tail = &rest[4..];
        if !tail.is_empty() && !tail.starts_with(['\\', '.', '?']) {
            return Cow::Owned(format!(r"\\{tail}"));
        }
    }
    Cow::Borrowed(text)
}

/// Strips a Windows verbatim path prefix (`\\?\X:\...` or `\\?\UNC\...`) from `path`.
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match strip_windows_verbatim_str(&text) {
        std::borrow::Cow::Borrowed(s) if s.len() == text.len() => path.to_path_buf(),
        stripped => PathBuf::from(stripped.into_owned()),
    }
}

/// Resolves `path` to an existing directory, without the Windows `\\?\` or `\\?\UNC\` prefix.
pub fn canonical(path: &Path) -> Result<PathBuf> {
    let resolved = fs::canonicalize(path).map_err(|_| Error::Validation("path_invalid"))?;
    if !resolved.is_dir() {
        return Err(Error::Validation("path_invalid"));
    }
    Ok(strip_windows_verbatim(&resolved))
}

fn acquire_lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(root.join(DIR).join(LOCK))?;
    // A process another thread starts keeps a copy of every open file until it runs its
    // program, and on Linux that copy keeps a lock that was just dropped. The lock is free
    // again within moments, so a held lock is tried a few times before it is called held.
    for _ in 0..LOCK_TRIES {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_WAIT),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Err(Error::Locked)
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
        "workspaces",
        "secrets",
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
    if !store.run_queue()?.is_empty() {
        store.set_queue_state(&crate::model::QueueState {
            paused: true,
            paused_reason: Some("reopened".into()),
        })?;
    }
    if store
        .triggers()
        .is_ok_and(|list| list.iter().any(|t| t.enabled))
    {
        store.set_trigger_state(&crate::model::TriggerState {
            paused: true,
            paused_reason: Some("reopened".into()),
        })?;
    }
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
    /// Clear the starter `denied_paths` list when creating a project without copying `ToolPolicy`
    /// (for Codex or Antigravity workflow runs).
    pub clear_denied_paths: bool,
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
            if copy.sections.is_empty() {
                return Err(Error::Validation("sections_required"));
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

    let copies_policy = request
        .copy
        .as_ref()
        .is_some_and(|copy| copy.sections.contains(&Section::ToolPolicy));
    let clear_denied_paths = request.clear_denied_paths && !copies_policy;
    build(
        &root,
        &name,
        request.description.trim(),
        source,
        clear_denied_paths,
    )
}

fn build(
    root: &Path,
    name: &str,
    description: &str,
    source: Option<(Store, &Vec<Section>)>,
    clear_denied_paths: bool,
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
                copy_settings(store, source, sections)?;
            }
            if clear_denied_paths {
                let mut policy = store.tool_policy()?;
                policy.denied_paths.clear();
                store.save_tool_policy(&policy)?;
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

/// Copies the chosen per-project sections by value. Tasks, credentials and app-wide records
/// (providers, roles, agents, workflows, skills, instructions) are never copied.
fn copy_settings(dest: &Store, source: &Store, sections: &[Section]) -> Result<()> {
    let has = |section| sections.contains(&section);
    let (budget, policy) = source.snapshot(|s| {
        Ok((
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
    if let Some(budget) = budget {
        dest.save_budget(&budget)?;
    }
    if let Some(policy) = policy {
        dest.save_tool_policy(&policy)?;
    }
    Ok(())
}
