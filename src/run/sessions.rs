//! The per-run inventory of provider transcripts. Only the backend can attest ownership.

use std::collections::HashSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::Failure;
use super::agent::{Client, safe_session};
use super::git::is_safe_name;

const MANIFEST: &str = "sessions.json";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const UNSAFE: Failure = "unsafe_path";
const FAILED: Failure = "log_failed";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Session {
    pub client: String,
    pub id: String,
    pub path: PathBuf,
    pub node: String,
    pub instance: u32,
}

/// Produced from a client location and ownership evidence independent of the manifest.
pub(super) struct OwnedPath {
    pub root: PathBuf,
    pub path: PathBuf,
}

pub(super) struct Sessions {
    project: PathBuf,
    lock: Mutex<()>,
}

impl Sessions {
    pub fn new(project: &Path) -> Self {
        Self {
            project: project.to_path_buf(),
            lock: Mutex::new(()),
        }
    }

    /// Record a session before using it. A write-ahead entry may name a file that is not yet there.
    pub fn register(
        &self,
        run: &str,
        session: Session,
        authorize: impl FnOnce(&Session) -> Option<OwnedPath>,
    ) -> Result<(), Failure> {
        let _guard = self.lock.lock().map_err(|_| FAILED)?;
        check_transcript(&session, authorize)?;
        let dir = self.dir(run)?;
        let mut entries = read(&dir)?;
        if let Some(existing) = entries
            .iter()
            .find(|entry| entry.client == session.client && entry.id == session.id)
        {
            return if existing == &session {
                Ok(())
            } else {
                Err(UNSAFE)
            };
        }
        if entries.iter().any(|entry| entry.path == session.path) {
            return Err(UNSAFE);
        }
        entries.push(session);
        ensure_dirs(&self.project, &dir)?;
        write(&dir, &entries)
    }

    /// Only a recorded transcript still owned by this instance is eligible for resume.
    pub fn available(
        &self,
        run: &str,
        node: &str,
        instance: u32,
        client: &str,
        id: &str,
        authorize: impl FnOnce(&Session) -> Option<OwnedPath>,
    ) -> Result<bool, Failure> {
        let _guard = self.lock.lock().map_err(|_| FAILED)?;
        let entries = read(&self.dir(run)?)?;
        let Some(entry) = entries.iter().find(|e| e.client == client && e.id == id) else {
            return Ok(false);
        };
        if entry.node != node || entry.instance != instance {
            return Err(UNSAFE);
        }
        check_transcript(entry, authorize)
    }

    /// Keep sessions required by a pending continuation. Leave refused deletions for a later sweep.
    pub fn sweep(
        &self,
        run: &str,
        mut keep: impl FnMut(&Session) -> bool,
        mut authorize: impl FnMut(&Session) -> Option<OwnedPath>,
    ) -> Result<(), Failure> {
        let _guard = self.lock.lock().map_err(|_| FAILED)?;
        let dir = self.dir(run)?;
        let mut entries = read(&dir)?;
        let before = entries.len();
        let mut failure = None;
        entries.retain(|entry| {
            if keep(entry) {
                return true;
            }
            let removed = check_transcript(entry, &mut authorize).and_then(|exists| {
                if !exists {
                    return Ok(());
                }
                match fs::remove_file(&entry.path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                    Err(_) => Err(FAILED),
                }
            });
            if let Err(code) = removed {
                failure.get_or_insert(code);
                true
            } else {
                false
            }
        });
        if entries.len() < before {
            write(&dir, &entries)?;
        }
        failure.map_or(Ok(()), Err)
    }

    fn dir(&self, run: &str) -> Result<PathBuf, Failure> {
        if !is_safe_name(run) {
            return Err(UNSAFE);
        }
        Ok(self
            .project
            .join(crate::project::DIR)
            .join("runs")
            .join(run))
    }
}

fn check_transcript(
    session: &Session,
    authorize: impl FnOnce(&Session) -> Option<OwnedPath>,
) -> Result<bool, Failure> {
    let valid_name = session
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(&session.id));
    if Client::for_provider(&session.client).is_none()
        || !is_safe_name(&session.node)
        || !safe_session(&session.id)
        || !valid_name
        || !absolute(&session.path)
    {
        return Err(UNSAFE);
    }
    let OwnedPath { root, path } = authorize(session).ok_or(UNSAFE)?;
    if !absolute(&root) || path != session.path || path == root || !path.starts_with(&root) {
        return Err(UNSAFE);
    }
    let parent = path.parent().ok_or(UNSAFE)?;
    if !real_dirs(parent)? {
        return Ok(false);
    }
    Ok(open_file(&path)?.is_some())
}

fn absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path.components().any(|component| match component {
            Component::CurDir | Component::ParentDir => true,
            #[cfg(windows)]
            Component::Prefix(prefix) => matches!(
                prefix.kind(),
                std::path::Prefix::DeviceNS(_) | std::path::Prefix::Verbatim(_)
            ),
            _ => false,
        })
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn metadata(path: &Path) -> Result<Option<Metadata>, Failure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !is_link(&meta) => Ok(Some(meta)),
        Ok(_) => Err(UNSAFE),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(FAILED),
    }
}

fn real_dirs(dir: &Path) -> Result<bool, Failure> {
    if !absolute(dir) {
        return Err(UNSAFE);
    }
    let ancestors: Vec<_> = dir
        .ancestors()
        .take_while(|part| part.is_absolute())
        .collect();
    for part in ancestors.into_iter().rev() {
        match metadata(part)? {
            Some(meta) if meta.is_dir() => {}
            Some(_) => return Err(UNSAFE),
            None => return Ok(false),
        }
    }
    Ok(true)
}

fn ensure_dirs(project: &Path, dir: &Path) -> Result<(), Failure> {
    let saio = project.join(crate::project::DIR);
    if !real_dirs(&saio)? {
        return Err(FAILED);
    }
    for folder in [&saio.join("runs"), dir] {
        match fs::create_dir(folder) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(FAILED),
        }
        if !metadata(folder)?.is_some_and(|meta| meta.is_dir()) {
            return Err(UNSAFE);
        }
    }
    Ok(())
}

fn open_file(path: &Path) -> Result<Option<File>, Failure> {
    match metadata(path)? {
        Some(meta) if meta.is_file() => {}
        Some(_) => return Err(UNSAFE),
        None => return Ok(None),
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(FAILED),
    };
    let meta = file.metadata().map_err(|_| FAILED)?;
    if !meta.is_file() || is_link(&meta) || !one_link(&file, &meta)? {
        return Err(UNSAFE);
    }
    Ok(Some(file))
}

#[cfg(unix)]
fn one_link(_: &File, meta: &Metadata) -> Result<bool, Failure> {
    use std::os::unix::fs::MetadataExt;
    Ok(meta.nlink() == 1)
}

#[cfg(windows)]
fn one_link(file: &File, _: &Metadata) -> Result<bool, Failure> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::{AsRawHandle, RawHandle};

    #[repr(C)]
    struct FileInformation {
        attributes: u32,
        created: [u32; 2],
        accessed: [u32; 2],
        written: [u32; 2],
        volume_serial: u32,
        size: [u32; 2],
        links: u32,
        index: [u32; 2],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: RawHandle, info: *mut FileInformation) -> i32;
    }

    let mut info = MaybeUninit::uninit();
    // The file handle lives through the call, and a successful call initializes the entire struct.
    unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return Err(FAILED);
        }
        Ok(info.assume_init().links == 1)
    }
}

fn read(dir: &Path) -> Result<Vec<Session>, Failure> {
    if !real_dirs(dir)? {
        return Ok(Vec::new());
    }
    let Some(file) = open_file(&dir.join(MANIFEST))? else {
        return Ok(Vec::new());
    };
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| FAILED)?;
    if bytes.len() > MAX_BYTES {
        return Err(FAILED);
    }
    let entries: Vec<Session> = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    if entries
        .iter()
        .any(|entry| !ids.insert((&entry.client, &entry.id)) || !paths.insert(&entry.path))
    {
        return Err(UNSAFE);
    }
    Ok(entries)
}

fn write(dir: &Path, entries: &[Session]) -> Result<(), Failure> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = serde_json::to_vec(entries).map_err(|_| FAILED)?;
    if bytes.len() > MAX_BYTES || !real_dirs(dir)? {
        return Err(FAILED);
    }
    let path = dir.join(MANIFEST);
    open_file(&path)?;
    for _ in 0..16 {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".sessions-{}-{next}.tmp", std::process::id()));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(FAILED),
        };
        let result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&tmp, &path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(|_| FAILED)?;
        #[cfg(unix)]
        File::open(dir)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| FAILED)?;
        return Ok(());
    }
    Err(FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    const RUN: &str = "run-1";

    fn session(root: &Path, id: &str, instance: u32) -> Session {
        Session {
            client: "codex".into(),
            id: id.into(),
            path: root.join(format!("session-{id}.jsonl")),
            node: "worker".into(),
            instance,
        }
    }

    fn authorize(root: &Path, entry: &Session) -> Option<OwnedPath> {
        Some(OwnedPath {
            root: root.to_path_buf(),
            path: root.join(format!("session-{}.jsonl", entry.id)),
        })
    }

    fn setup() -> (Scratch, PathBuf, Sessions) {
        let temp = Scratch::new("sessions");
        let project = temp.0.join("project");
        fs::create_dir_all(project.join(crate::project::DIR)).unwrap();
        let client = temp.0.join("client");
        fs::create_dir(&client).unwrap();
        let sessions = Sessions::new(&project);
        (temp, client, sessions)
    }

    #[test]
    fn manifest_sweep_keeps_pending_and_removes_only_listed_transcripts() {
        let (_temp, root, sessions) = setup();
        let validate = |entry: &Session| authorize(&root, entry);
        let a = session(&root, "first", 0);
        let b = session(&root, "second", 1);
        let unrelated = session(&root, "unrelated", 2);
        sessions.register(RUN, a.clone(), validate).unwrap();
        sessions.register(RUN, a.clone(), validate).unwrap();
        sessions.register(RUN, b.clone(), validate).unwrap();
        assert_eq!(
            read(&sessions.dir(RUN).unwrap()).unwrap(),
            vec![a.clone(), b.clone()]
        );
        for entry in [&a, &b, &unrelated] {
            fs::write(&entry.path, "transcript").unwrap();
        }
        let reopened = Sessions::new(&sessions.project);
        reopened
            .sweep(RUN, |entry| entry.instance == 1, validate)
            .unwrap();
        assert!(!a.path.exists());
        assert!(b.path.is_file() && unrelated.path.is_file());
        assert!(
            reopened
                .available(RUN, "worker", 1, "codex", "second", validate)
                .unwrap()
        );
        assert_eq!(
            reopened.available(RUN, "worker", 0, "codex", "second", validate),
            Err(UNSAFE)
        );
        fs::remove_file(&b.path).unwrap();
        reopened.sweep(RUN, |_| false, validate).unwrap();
        reopened.sweep(RUN, |_| false, validate).unwrap();
        assert!(read(&sessions.dir(RUN).unwrap()).unwrap().is_empty());
        assert!(unrelated.path.is_file());
    }

    #[test]
    fn forged_manifest_cannot_delete_outside_or_unattested_transcripts() {
        let (temp, root, sessions) = setup();
        let inside = session(&root, "wrong", 0);
        let outside = session(&temp.0, "outside", 1);
        for entry in [&inside, &outside] {
            fs::write(&entry.path, "unrelated").unwrap();
        }
        let dir = sessions.dir(RUN).unwrap();
        ensure_dirs(&sessions.project, &dir).unwrap();
        write(&dir, &[inside.clone(), outside.clone()]).unwrap();
        assert_eq!(
            sessions.sweep(
                RUN,
                |_| false,
                |entry| {
                    (entry.id == "outside").then(|| OwnedPath {
                        root: root.clone(),
                        path: outside.path.clone(),
                    })
                }
            ),
            Err(UNSAFE)
        );
        assert!(inside.path.is_file() && outside.path.is_file());
        assert_eq!(read(&dir).unwrap(), vec![inside, outside]);
    }

    #[test]
    fn a_transcript_hard_link_is_refused() {
        let (temp, root, sessions) = setup();
        let entry = session(&root, "linked", 0);
        let validate = |item: &Session| authorize(&root, item);
        sessions.register(RUN, entry.clone(), validate).unwrap();
        let original = temp.0.join("original.jsonl");
        fs::write(&original, "unrelated").unwrap();
        fs::hard_link(&original, &entry.path).unwrap();
        assert_eq!(sessions.sweep(RUN, |_| false, validate), Err(UNSAFE));
        assert!(entry.path.is_file() && original.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_transcript_path_is_refused() {
        let (temp, root, sessions) = setup();
        let subdir = root.join("linked");
        let entry = session(&subdir, "session", 0);
        let validate = |item: &Session| authorize(&subdir, item);
        sessions.register(RUN, entry, validate).unwrap();
        let outside = session(&temp.0, "session", 0);
        fs::write(&outside.path, "unrelated").unwrap();
        std::os::unix::fs::symlink(&temp.0, &subdir).unwrap();
        assert_eq!(sessions.sweep(RUN, |_| false, validate), Err(UNSAFE));
        assert!(outside.path.is_file());
    }
}
