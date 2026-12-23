//! Isolated directory workspaces for projects without Git, plus per-node file output
//! policies (`RunOnly`, `AutoWrite`, `AwaitDiffReview`) and conflict preservation.
//!
//! Every snapshot lives under `.saio/workspaces/<run_id>/<name>/` and stores its baseline
//! SHA-256 manifest in `.saio/runs/<run_id>/manifests/<name>.json`. Produced artifacts live
//! under `.saio/runs/<run_id>/artifacts/<node_id>/`, and conflicting proposals are preserved
//! under `.saio/runs/<run_id>/conflicts/<node_id>/`. Symlinks are refused at every boundary.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use super::Failure;
use super::git::{is_safe_name, step_name};
use super::session::{default_redactor, sanitize_line, sanitize_multiline};
use crate::model::{FileConflictResolution, FileOutputPolicy, FileWriteStatus, PendingFileWrite};
use crate::project;

pub const WORKSPACES_DIR: &str = "workspaces";
pub const RUNS_DIR: &str = "runs";
const MANIFESTS_DIR: &str = "manifests";
const ARTIFACTS_DIR: &str = "artifacts";
const CONFLICTS_DIR: &str = "conflicts";

const MAX_FILES: usize = 10_000;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DIFF_BYTES: usize = 32 * 1024;
const MAX_DIFF_LINES: usize = 400;

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn ensure_real_dir(path: &Path) -> Result<(), Failure> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("worktree_failed"),
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        Ok(())
    } else {
        Err("unsafe_path")
    }
}

fn ensure_real_tree(root: &Path, parts: &[&str]) -> Result<PathBuf, Failure> {
    let mut cur = root.to_path_buf();
    for part in parts {
        if part.is_empty() || part.contains(['/', '\\']) || *part == "." || *part == ".." {
            return Err("unsafe_path");
        }
        cur.push(part);
        ensure_real_dir(&cur)?;
    }
    Ok(cur)
}

/// Validates a relative POSIX-style path inside a project or workspace.
pub fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty()
        || rel.contains('\\')
        || rel.starts_with('/')
        || rel.contains('\0')
        || rel.chars().any(char::is_control)
    {
        return false;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    let mut any = false;
    for comp in path.components() {
        match comp {
            Component::Normal(name) => {
                let s = name.to_string_lossy();
                if s.is_empty() || s == "." || s == ".." {
                    return false;
                }
                any = true;
            }
            _ => return false,
        }
    }
    any
}

fn to_rel_posix(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Matches a relative path against project `denied_paths` patterns (lightweight glob check).
pub fn is_denied_rel_path(rel: &str, denied: &[String]) -> bool {
    let rel_lower = rel.replace('\\', "/").to_ascii_lowercase();
    for raw in denied {
        let pat = raw.trim().replace('\\', "/").to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        // Absolute host paths (e.g. `/etc/**`, `~/.ssh/**`) do not match relative workspace files.
        if pat.starts_with('/') || pat.starts_with('~') {
            continue;
        }
        let stripped = pat.strip_prefix("**/").unwrap_or(&pat);
        if let Some(dir) = stripped.strip_suffix("/**") {
            if rel_lower == dir
                || rel_lower.starts_with(&format!("{dir}/"))
                || rel_lower.contains(&format!("/{dir}/"))
            {
                return true;
            }
        } else if rel_lower == stripped
            || rel_lower.ends_with(&format!("/{stripped}"))
            || rel_lower
                .rsplit('/')
                .next()
                .is_some_and(|name| simple_glob_match(name, stripped))
        {
            return true;
        }
    }
    false
}

fn simple_glob_match(text: &str, pat: &str) -> bool {
    if !pat.contains('*') {
        return text == pat;
    }
    let parts: Vec<&str> = pat.split('*').collect();
    let mut rest = text;
    if !parts[0].is_empty() {
        let Some(after) = rest.strip_prefix(parts[0]) else {
            return false;
        };
        rest = after;
    }
    for part in &parts[1..parts.len() - 1] {
        if part.is_empty() {
            continue;
        }
        let Some(idx) = rest.find(part) else {
            return false;
        };
        rest = &rest[idx + part.len()..];
    }
    if let Some(last) = parts.last()
        && !last.is_empty()
    {
        return rest.ends_with(last);
    }
    true
}

fn sha256_file(path: &Path) -> Result<String, Failure> {
    let meta = fs::symlink_metadata(path).map_err(|_| "worktree_failed")?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("unsafe_path");
    }
    let mut file = fs::File::open(path).map_err(|_| "worktree_failed")?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).map_err(|_| "worktree_failed")?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn sha256_optional(path: &Path) -> Result<Option<String>, Failure> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err("unsafe_path");
            }
            sha256_file(path).map(Some)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("worktree_failed"),
    }
}

/// Validates `rel` beneath `base` without creating any directories, refusing symlinks at
/// every existing path component.
pub fn check_existing_path_no_symlinks(base: &Path, rel: &str) -> Result<PathBuf, Failure> {
    if !is_safe_rel_path(rel) {
        return Err("unsafe_path");
    }
    let mut cur = base.to_path_buf();
    for part in rel.split('/') {
        cur.push(part);
        if is_link(&cur) {
            return Err("unsafe_path");
        }
    }
    Ok(cur)
}

/// Checks every existing path component beneath `base` so writes never traverse a symlink.
pub fn ensure_safe_dest(base: &Path, rel: &str) -> Result<PathBuf, Failure> {
    if !is_safe_rel_path(rel) {
        return Err("unsafe_path");
    }
    let mut cur = base.to_path_buf();
    let components: Vec<&str> = rel.split('/').collect();
    for (idx, part) in components.iter().enumerate() {
        cur.push(part);
        let is_last = idx + 1 == components.len();
        if is_link(&cur) {
            return Err("unsafe_path");
        }
        if !is_last {
            ensure_real_dir(&cur)?;
        }
    }
    Ok(cur)
}

/// Writes `bytes` to `dest` atomically using a unique `create_new` sibling temporary file.
pub fn atomic_write_bytes(dest: &Path, bytes: &[u8]) -> Result<(), Failure> {
    if is_link(dest) {
        return Err("unsafe_path");
    }
    let parent = dest.parent().ok_or("unsafe_path")?;
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("unsafe_path")?;
    let pid = std::process::id();
    let mut attempt = 0u32;
    let tmp = loop {
        let candidate = parent.join(format!(".{name}.saio-tmp-{pid}-{attempt}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if file.write_all(bytes).is_err() || file.sync_all().is_err() {
                    let _ = fs::remove_file(&candidate);
                    return Err("commit_failed");
                }
                break candidate;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 32 => {
                attempt += 1;
            }
            Err(_) => return Err("commit_failed"),
        }
    };
    if fs::rename(&tmp, dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("commit_failed");
    }
    Ok(())
}

fn copy_file_checked(src: &Path, dest: &Path) -> Result<u64, Failure> {
    let meta = fs::symlink_metadata(src).map_err(|_| "worktree_failed")?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("unsafe_path");
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("workspace_too_large");
    }
    let bytes = fs::read(src).map_err(|_| "worktree_failed")?;
    atomic_write_bytes(dest, &bytes)?;
    Ok(bytes.len() as u64)
}

fn walk_dir_hashes(
    base: &Path,
    cur: &Path,
    denied: &[String],
    out: &mut BTreeMap<String, String>,
    total_bytes: &mut u64,
    copy_to: Option<&Path>,
) -> Result<(), Failure> {
    let entries = fs::read_dir(cur).map_err(|_| "worktree_failed")?;
    for entry in entries {
        let entry = entry.map_err(|_| "worktree_failed")?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "worktree_failed")?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel_path = path.strip_prefix(base).map_err(|_| "unsafe_path")?;
        let Some(rel) = to_rel_posix(rel_path) else {
            continue;
        };
        let top = rel.split('/').next().unwrap_or("");
        if top == project::DIR || top == ".git" || is_denied_rel_path(&rel, denied) {
            continue;
        }
        if meta.is_dir() {
            if let Some(dest_root) = copy_to {
                let dest_dir = dest_root.join(rel_path);
                ensure_real_dir(&dest_dir)?;
            }
            walk_dir_hashes(base, &path, denied, out, total_bytes, copy_to)?;
        } else if meta.is_file() {
            if out.len() >= MAX_FILES {
                return Err("workspace_too_large");
            }
            if meta.len() > MAX_FILE_BYTES {
                return Err("workspace_too_large");
            }
            *total_bytes = total_bytes
                .checked_add(meta.len())
                .ok_or("workspace_too_large")?;
            if *total_bytes > MAX_TOTAL_BYTES {
                return Err("workspace_too_large");
            }
            let hash = sha256_file(&path)?;
            if let Some(dest_root) = copy_to {
                let dest = ensure_safe_dest(dest_root, &rel)?;
                copy_file_checked(&path, &dest)?;
            }
            out.insert(rel, hash);
        }
    }
    Ok(())
}

fn manifest_path(root: &Path, run_id: &str, name: &str) -> Result<PathBuf, Failure> {
    if !is_safe_name(run_id) || !is_safe_name(name) {
        return Err("unsafe_path");
    }
    let dir = ensure_real_tree(root, &[project::DIR, RUNS_DIR, run_id, MANIFESTS_DIR])?;
    Ok(dir.join(format!("{name}.json")))
}

fn save_manifest(
    root: &Path,
    run_id: &str,
    name: &str,
    hashes: &BTreeMap<String, String>,
) -> Result<(), Failure> {
    let path = manifest_path(root, run_id, name)?;
    let bytes = serde_json::to_vec(hashes).map_err(|_| "worktree_failed")?;
    atomic_write_bytes(&path, &bytes)
}

fn load_manifest(
    root: &Path,
    run_id: &str,
    name: &str,
) -> Result<BTreeMap<String, String>, Failure> {
    let path = manifest_path(root, run_id, name)?;
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    if is_link(&path) {
        return Err("unsafe_path");
    }
    let bytes = fs::read(&path).map_err(|_| "worktree_failed")?;
    serde_json::from_slice(&bytes).map_err(|_| "worktree_failed")
}

/// Creates a fresh isolated directory workspace under `.saio/workspaces/<run_id>/<name>/`
/// and persists its baseline SHA-256 manifest.
pub fn create_workspace(
    root: &Path,
    run_id: &str,
    name: &str,
    denied_paths: &[String],
) -> Result<PathBuf, Failure> {
    if !is_safe_name(run_id) || !is_safe_name(name) {
        return Err("unsafe_path");
    }
    let workdir = ensure_real_tree(root, &[project::DIR, WORKSPACES_DIR, run_id])?.join(name);
    if is_link(&workdir) {
        return Err("unsafe_path");
    }
    if workdir.exists() {
        fs::remove_dir_all(&workdir).map_err(|_| "worktree_failed")?;
    }
    ensure_real_dir(&workdir)?;
    let mut hashes = BTreeMap::new();
    let mut total_bytes = 0u64;
    walk_dir_hashes(
        root,
        root,
        denied_paths,
        &mut hashes,
        &mut total_bytes,
        Some(&workdir),
    )?;
    save_manifest(root, run_id, name, &hashes)?;
    Ok(workdir)
}

/// Resumes an existing directory workspace if intact; otherwise recreates it cleanly.
pub fn resume_workspace(
    root: &Path,
    run_id: &str,
    name: &str,
    denied_paths: &[String],
) -> Result<PathBuf, Failure> {
    if !is_safe_name(run_id) || !is_safe_name(name) {
        return Err("unsafe_path");
    }
    let workdir = root
        .join(project::DIR)
        .join(WORKSPACES_DIR)
        .join(run_id)
        .join(name);
    if is_link(&workdir) {
        return Err("unsafe_path");
    }
    if workdir.is_dir() && manifest_path(root, run_id, name)?.is_file() {
        return Ok(workdir);
    }
    create_workspace(root, run_id, name, denied_paths)
}

fn unified_diff(rel_path: &str, old_bytes: Option<&[u8]>, new_bytes: &[u8]) -> String {
    let redactor = default_redactor();
    let safe_path = sanitize_line(&redactor, rel_path, 200);
    let old_text = old_bytes.and_then(|b| std::str::from_utf8(b).ok());
    let new_text = std::str::from_utf8(new_bytes).ok();
    let (Some(new_text), true) = (new_text, old_bytes.is_none() || old_text.is_some()) else {
        let old_len = old_bytes.map_or(0, <[u8]>::len);
        return format!(
            "binary file {safe_path} ({old_len} -> {} bytes)",
            new_bytes.len()
        );
    };
    let old_lines: Vec<&str> = old_text.map_or_else(Vec::new, |t| t.lines().collect());
    let new_lines: Vec<&str> = new_text.lines().collect();

    let mut out = format!("--- a/{safe_path}\n+++ b/{safe_path}\n");
    let mut lines_written = 0usize;
    let common_prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let old_rem = &old_lines[common_prefix..];
    let new_rem = &new_lines[common_prefix..];
    let common_suffix = old_rem
        .iter()
        .rev()
        .zip(new_rem.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_mid = &old_rem[..old_rem.len() - common_suffix];
    let new_mid = &new_rem[..new_rem.len() - common_suffix];

    let mut push = |prefix: char, line: &str| {
        if lines_written < MAX_DIFF_LINES && out.len() < MAX_DIFF_BYTES {
            out.push(prefix);
            out.push_str(line);
            out.push('\n');
            lines_written += 1;
        }
    };
    for line in old_mid {
        push('-', line);
    }
    for line in new_mid {
        push('+', line);
    }
    if lines_written >= MAX_DIFF_LINES || out.len() >= MAX_DIFF_BYTES {
        out.push_str("... (diff truncated)\n");
    }
    sanitize_multiline(&redactor, &out, MAX_DIFF_BYTES)
}

/// Scans `workdir` for files created or modified relative to its baseline manifest, saves them
/// under `.saio/runs/<run_id>/artifacts/<node_id>/`, and applies `file_policy`.
pub fn collect_workspace_changes(
    root: &Path,
    run_id: &str,
    node_id: &str,
    name: &str,
    workdir: &Path,
    denied_paths: &[String],
    file_policy: FileOutputPolicy,
) -> Result<Vec<PendingFileWrite>, Failure> {
    if !is_safe_name(run_id) || !is_safe_name(name) {
        return Err("unsafe_path");
    }
    let step = step_name(node_id);
    let baseline = load_manifest(root, run_id, name)?;
    let mut current = BTreeMap::new();
    let mut total_bytes = 0u64;
    walk_dir_hashes(
        workdir,
        workdir,
        denied_paths,
        &mut current,
        &mut total_bytes,
        None,
    )?;

    let mut results = Vec::new();
    for (rel, proposed_sha256) in current {
        let base_sha = baseline.get(&rel).cloned();
        if base_sha.as_deref() == Some(proposed_sha256.as_str()) {
            continue;
        }
        if !is_safe_rel_path(&rel) || is_denied_rel_path(&rel, denied_paths) {
            continue;
        }
        let src = workdir.join(&rel);
        let new_bytes = fs::read(&src).map_err(|_| "worktree_failed")?;
        let artifact_rel = format!("{ARTIFACTS_DIR}/{step}/{rel}");
        let artifact_root = ensure_real_tree(root, &[project::DIR, RUNS_DIR, run_id])?;
        let artifact_abs = ensure_safe_dest(&artifact_root, &artifact_rel)?;
        atomic_write_bytes(&artifact_abs, &new_bytes)?;

        let disk_path = check_existing_path_no_symlinks(root, &rel)?;
        let disk_sha = sha256_optional(&disk_path)?;
        let old_bytes = if disk_sha.is_some() {
            fs::read(&disk_path).ok()
        } else {
            None
        };
        let diff = unified_diff(&rel, old_bytes.as_deref(), &new_bytes);
        let disk_diverged = disk_sha != base_sha;

        let mut conflict_rel_path = None;
        let status = match file_policy {
            FileOutputPolicy::RunOnly => FileWriteStatus::RunOnly,
            FileOutputPolicy::AutoWrite => {
                if !disk_diverged {
                    let write_path = ensure_safe_dest(root, &rel)?;
                    atomic_write_bytes(&write_path, &new_bytes)?;
                    FileWriteStatus::Applied
                } else {
                    let conflict_rel = format!("{CONFLICTS_DIR}/{step}/{rel}");
                    let conflict_abs = ensure_safe_dest(&artifact_root, &conflict_rel)?;
                    atomic_write_bytes(&conflict_abs, &new_bytes)?;
                    conflict_rel_path = Some(conflict_rel);
                    FileWriteStatus::Conflict
                }
            }
            FileOutputPolicy::AwaitDiffReview => {
                if disk_diverged {
                    let conflict_rel = format!("{CONFLICTS_DIR}/{step}/{rel}");
                    let conflict_abs = ensure_safe_dest(&artifact_root, &conflict_rel)?;
                    atomic_write_bytes(&conflict_abs, &new_bytes)?;
                    conflict_rel_path = Some(conflict_rel);
                    FileWriteStatus::Conflict
                } else {
                    FileWriteStatus::AwaitingReview
                }
            }
        };

        results.push(PendingFileWrite {
            node_id: node_id.to_owned(),
            rel_path: rel,
            baseline_sha256: base_sha,
            proposed_sha256,
            artifact_rel_path: artifact_rel,
            conflict_rel_path,
            diff,
            status,
        });
    }
    Ok(results)
}

fn keep_both_dest(root: &Path, rel: &str, run_id: &str) -> Result<PathBuf, Failure> {
    let short: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(12)
        .collect();
    let suffix = if short.is_empty() { "saio" } else { &short };
    let path = Path::new(rel);
    let parent = path.parent().and_then(to_rel_posix).unwrap_or_default();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("unsafe_path")?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    for i in 0..32u32 {
        let name = if i == 0 {
            format!("{stem}.saio-{suffix}{ext}")
        } else {
            format!("{stem}.saio-{suffix}-{i}{ext}")
        };
        let candidate_rel = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        let abs = ensure_safe_dest(root, &candidate_rel)?;
        if !abs.exists() && !is_link(&abs) {
            return Ok(abs);
        }
    }
    Err("commit_failed")
}

/// Applies or resolves pending file writes for `node_id`. When `resolution` is `None`
/// (normal diff review approval), re-checks baseline hashes and promotes any file whose
/// original changed on disk to `FileWriteStatus::Conflict` instead of overwriting it.
pub fn resolve_file_writes(
    root: &Path,
    run_id: &str,
    node_id: &str,
    writes: &mut [PendingFileWrite],
    resolution: Option<FileConflictResolution>,
) -> Result<(usize, usize), Failure> {
    if !is_safe_name(run_id) {
        return Err("unsafe_path");
    }
    let step = step_name(node_id);
    let run_dir = root.join(project::DIR).join(RUNS_DIR).join(run_id);
    if is_link(&run_dir) {
        return Err("unsafe_path");
    }
    let mut applied = 0usize;
    let mut conflicts = 0usize;
    for write in writes.iter_mut() {
        if write.node_id != node_id
            || !matches!(
                write.status,
                FileWriteStatus::AwaitingReview | FileWriteStatus::Conflict
            )
        {
            continue;
        }
        let disk_path = ensure_safe_dest(root, &write.rel_path)?;
        let artifact_path = ensure_safe_dest(&run_dir, &write.artifact_rel_path)?;
        match resolution {
            None => {
                let current_sha = sha256_optional(&disk_path)?;
                if current_sha != write.baseline_sha256 {
                    let bytes = fs::read(&artifact_path).map_err(|_| "worktree_failed")?;
                    let conflict_rel = format!("{CONFLICTS_DIR}/{step}/{}", write.rel_path);
                    let conflict_abs = ensure_safe_dest(&run_dir, &conflict_rel)?;
                    atomic_write_bytes(&conflict_abs, &bytes)?;
                    write.conflict_rel_path = Some(conflict_rel);
                    write.status = FileWriteStatus::Conflict;
                    conflicts += 1;
                } else {
                    let bytes = fs::read(&artifact_path).map_err(|_| "worktree_failed")?;
                    atomic_write_bytes(&disk_path, &bytes)?;
                    write.status = FileWriteStatus::Applied;
                    applied += 1;
                }
            }
            Some(FileConflictResolution::Replace) => {
                let bytes = fs::read(&artifact_path).map_err(|_| "worktree_failed")?;
                atomic_write_bytes(&disk_path, &bytes)?;
                write.status = FileWriteStatus::Applied;
                applied += 1;
            }
            Some(FileConflictResolution::KeepCurrent) => {
                write.status = FileWriteStatus::KeptOriginal;
            }
            Some(FileConflictResolution::KeepBoth) => {
                let bytes = fs::read(&artifact_path).map_err(|_| "worktree_failed")?;
                let copy_dest = keep_both_dest(root, &write.rel_path, run_id)?;
                atomic_write_bytes(&copy_dest, &bytes)?;
                write.status = FileWriteStatus::KeptBoth;
                applied += 1;
            }
        }
    }
    Ok((applied, conflicts))
}

/// Marks pending/conflicting writes for `node_id` as rejected without touching project files.
pub fn reject_file_writes(node_id: &str, writes: &mut [PendingFileWrite]) {
    for write in writes.iter_mut() {
        if write.node_id == node_id
            && matches!(
                write.status,
                FileWriteStatus::AwaitingReview | FileWriteStatus::Conflict
            )
        {
            write.status = FileWriteStatus::Rejected;
        }
    }
}

/// Removes `.saio/workspaces/<run_id>/` except folders named in `keep`. Never follows symlinks.
pub fn remove_run_workspaces(root: &Path, run_id: &str, keep: &[String]) -> bool {
    if !is_safe_name(run_id) {
        return true;
    }
    let workspaces = root.join(project::DIR).join(WORKSPACES_DIR);
    let run_dir = workspaces.join(run_id);
    if is_link(&root.join(project::DIR)) || is_link(&workspaces) || is_link(&run_dir) {
        return false;
    }
    if !run_dir.exists() {
        return true;
    }
    let Ok(entries) = fs::read_dir(&run_dir) else {
        return false;
    };
    let mut clean = true;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if keep.contains(&name) {
            clean = false;
            continue;
        }
        let path = entry.path();
        if is_link(&path) {
            let _ = fs::remove_file(&path);
        } else if path.is_dir() {
            if fs::remove_dir_all(&path).is_err() {
                clean = false;
            }
        } else if fs::remove_file(&path).is_err() {
            clean = false;
        }
    }
    if clean {
        let _ = fs::remove_dir(&run_dir);
    }
    clean
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn windows_backslash_rejected_and_run_only_creates_no_project_dirs() {
        assert!(!is_safe_rel_path(r"sub\.env"));
        assert!(!is_safe_rel_path(r"secrets\key.pem"));
        assert!(is_denied_rel_path(r"sub\.env", &["**/.env".into()]));
        assert!(is_denied_rel_path(
            r"secrets\key.pem",
            &["secrets/**".into()]
        ));

        let dir = Scratch::new("ws-run-only");
        let workdir = create_workspace(&dir.0, "run1", "n1-0", &[]).unwrap();
        let nested = workdir.join("new_dir/sub");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("out.txt"), "data").unwrap();
        let changes = collect_workspace_changes(
            &dir.0,
            "run1",
            "n1-0",
            "n1",
            &workdir,
            &[],
            FileOutputPolicy::RunOnly,
        )
        .unwrap();
        assert_eq!(changes.len(), 1);
        assert!(!dir.0.join("new_dir").exists());
    }
}
