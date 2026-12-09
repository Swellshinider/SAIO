use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::project;

use super::*;

/// Parses a standard `SHA256SUMS.txt` file and returns the lowercase hex digest for `filename`.
pub fn parse_sha256sums(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        if parts.next().is_some() {
            continue;
        }
        let clean_name = name.strip_prefix('*').unwrap_or(name);
        if clean_name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Computes the lowercase hex SHA-256 digest of `path`.
pub fn sha256_file(path: &Path) -> Result<String, UpdateError> {
    let mut file = File::open(path).map_err(|_| UpdateError::new("update_download_failed"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| UpdateError::new("update_download_failed"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Streams a file through SHA-256 and verifies it matches `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, UpdateError> {
    if expected_hex.len() != 64 || !expected_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::new("update_checksum_mismatch"));
    }
    let digest = sha256_file(path)?;
    if digest.eq_ignore_ascii_case(expected_hex) {
        Ok(digest)
    } else {
        Err(UpdateError::new("update_checksum_mismatch"))
    }
}

/// POSIX single-quote escaping so paths with spaces or shell metacharacters stay a single argument.
pub fn shell_quote_posix(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Atomically creates a brand-new temporary file (`O_CREAT | O_EXCL`) inside `dir` so pre-existing
/// files or symlinks are never opened or truncated.
pub(super) fn create_unique_temp_file(
    dir: &Path,
    prefix: &str,
    err_code: &'static str,
) -> Result<(PathBuf, File), UpdateError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let candidate = dir.join(format!("{prefix}.{pid}.{seq}.tmp"));
        match File::options()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(UpdateError::new(err_code)),
        }
    }
    Err(UpdateError::new(err_code))
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Detects how the running executable is installed on the current OS.
pub fn detect_install_kind() -> InstallKind {
    let exe = std::env::current_exe().ok();
    detect_install_kind_for(std::env::consts::OS, exe.as_deref())
}

pub fn detect_install_kind_for(os: &str, exe_path: Option<&Path>) -> InstallKind {
    match os {
        "windows" => {
            if let Some(dir) = exe_path.and_then(Path::parent)
                && dir.join("unins000.exe").is_file()
            {
                return InstallKind::WindowsInnoSetup;
            }
            InstallKind::WindowsPortable
        }
        "macos" => {
            if let Some(exe) = exe_path
                && let Some(macos_dir) = exe.parent()
                && macos_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS")
                && let Some(contents_dir) = macos_dir.parent()
                && contents_dir.file_name().and_then(|n| n.to_str()) == Some("Contents")
                && let Some(bundle_dir) = contents_dir.parent()
                && bundle_dir.extension().and_then(|e| e.to_str()) == Some("app")
            {
                return InstallKind::MacOsAppBundle {
                    bundle_path: bundle_dir.to_path_buf(),
                };
            }
            InstallKind::MacOsBinary
        }
        _ => {
            if let Some(dir) = exe_path.and_then(Path::parent)
                && is_dir_writable(dir)
            {
                InstallKind::LinuxPortableBinary
            } else {
                InstallKind::LinuxSystemPackage
            }
        }
    }
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".saio-write-probe-{}", std::process::id()));
    match File::options().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Selects the matching release asset for the target platform and install mode.
pub fn select_asset_for_platform<'a>(
    assets: &'a [ReleaseAsset],
    target_os: &str,
    target_arch: &str,
    install_kind: &InstallKind,
) -> Option<&'a ReleaseAsset> {
    let find_suffix = |suffix: &str| assets.iter().find(|a| a.name.ends_with(suffix));
    match (target_os, target_arch, install_kind) {
        ("windows", "x86_64", InstallKind::WindowsInnoSetup) => {
            find_suffix("-x86_64-setup.exe").or_else(|| find_suffix("-x86_64-pc-windows-msvc.zip"))
        }
        ("windows", "x86_64", InstallKind::WindowsPortable) => {
            find_suffix("-x86_64-pc-windows-msvc.zip").or_else(|| find_suffix("-x86_64-setup.exe"))
        }
        ("macos", "aarch64", InstallKind::MacOsAppBundle { .. }) => {
            find_suffix("-aarch64.dmg").or_else(|| find_suffix("-aarch64-apple-darwin.tar.gz"))
        }
        ("macos", "aarch64", InstallKind::MacOsBinary) => {
            find_suffix("-aarch64-apple-darwin.tar.gz").or_else(|| find_suffix("-aarch64.dmg"))
        }
        ("linux", "x86_64", InstallKind::LinuxSystemPackage) => {
            find_suffix("_amd64.deb").or_else(|| find_suffix("-x86_64-unknown-linux-gnu.tar.gz"))
        }
        ("linux", "x86_64", InstallKind::LinuxPortableBinary) => {
            find_suffix("-x86_64-unknown-linux-gnu.tar.gz").or_else(|| find_suffix("_amd64.deb"))
        }
        _ => None,
    }
}

/// Validates that an archive entry path is a clean relative file targeting `expected_file`
/// at root or one top-level folder deep, with zero traversal or root components.
fn is_safe_archive_binary_path(path: &Path, expected_file: &str) -> bool {
    let mut normals = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => normals.push(seg),
            _ => return false,
        }
    }
    if normals.is_empty() || normals.len() > 2 {
        return false;
    }
    normals
        .last()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name == expected_file)
}

/// Extracts a single named binary from a verified `.zip` archive safely (no traversal/symlinks).
pub fn extract_zip_binary(
    zip_path: &Path,
    binary_name: &str,
    dest_path: &Path,
) -> Result<(), UpdateError> {
    let file = File::open(zip_path).map_err(|_| UpdateError::new("update_download_failed"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| UpdateError::new("update_download_failed"))?;
    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|_| UpdateError::new("update_download_failed"))?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        if !is_safe_archive_binary_path(&enclosed, binary_name) {
            continue;
        }
        if entry.size() > MAX_ARTIFACT_BYTES {
            return Err(UpdateError::new("update_download_failed"));
        }
        return write_bounded_stream(entry, dest_path, MAX_ARTIFACT_BYTES);
    }
    Err(UpdateError::new("update_download_failed"))
}

/// Extracts a single named binary from a verified `.tar.gz` archive safely (no traversal/symlinks).
pub fn extract_tar_gz_binary(
    tar_gz_path: &Path,
    binary_name: &str,
    dest_path: &Path,
) -> Result<(), UpdateError> {
    let file = File::open(tar_gz_path).map_err(|_| UpdateError::new("update_download_failed"))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|_| UpdateError::new("update_download_failed"))?;
    for entry in entries {
        let entry = entry.map_err(|_| UpdateError::new("update_download_failed"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|_| UpdateError::new("update_download_failed"))?;
        if !is_safe_archive_binary_path(&path, binary_name) {
            continue;
        }
        let size = entry
            .header()
            .size()
            .map_err(|_| UpdateError::new("update_download_failed"))?;
        if size > MAX_ARTIFACT_BYTES {
            return Err(UpdateError::new("update_download_failed"));
        }
        return write_bounded_stream(entry, dest_path, MAX_ARTIFACT_BYTES);
    }
    Err(UpdateError::new("update_download_failed"))
}

fn write_bounded_stream<R: Read>(
    reader: R,
    dest_path: &Path,
    max_bytes: u64,
) -> Result<(), UpdateError> {
    let dir = dest_path
        .parent()
        .ok_or_else(|| UpdateError::new("update_download_failed"))?;
    let (part, mut out) = create_unique_temp_file(dir, ".saio-extract", "update_download_failed")?;
    let mut limited = reader.take(max_bytes + 1);
    let copied = io::copy(&mut limited, &mut out).map_err(|_| {
        let _ = fs::remove_file(&part);
        UpdateError::new("update_download_failed")
    })?;
    if copied > max_bytes {
        drop(out);
        let _ = fs::remove_file(&part);
        return Err(UpdateError::new("update_download_failed"));
    }
    out.flush().map_err(|_| {
        let _ = fs::remove_file(&part);
        UpdateError::new("update_download_failed")
    })?;
    let _ = out.sync_all();
    drop(out);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&part, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&part, dest_path).map_err(|_| {
        let _ = fs::remove_file(&part);
        UpdateError::new("update_download_failed")
    })?;
    Ok(())
}

/// Ensures `path` and every existing ancestor under `base` is not a symlink.
pub(super) fn ensure_no_symlinks_under(base: &Path, target: &Path) -> Result<(), UpdateError> {
    if base.exists()
        && fs::symlink_metadata(base)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
    {
        return Err(UpdateError::new("update_download_failed"));
    }
    let rel = target
        .strip_prefix(base)
        .map_err(|_| UpdateError::new("update_download_failed"))?;
    let mut cursor = base.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(seg) = comp else {
            return Err(UpdateError::new("update_download_failed"));
        };
        cursor.push(seg);
        if cursor.exists()
            && fs::symlink_metadata(&cursor)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
        {
            return Err(UpdateError::new("update_download_failed"));
        }
    }
    Ok(())
}

/// Best-effort cleanup of `<exe>.old` left behind by a previous portable self-update.
pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old = old_binary_path(&exe);
    if let Ok(meta) = fs::symlink_metadata(&old)
        && meta.file_type().is_file()
    {
        let _ = fs::remove_file(&old);
    }
}

pub(super) fn old_binary_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Per-user paths captured on the caller thread so background updater threads always honor
/// `SAIO_CONFIG_DIR` and test-local config overrides without touching real user configuration.
#[derive(Clone, Debug, Default)]
pub struct UpdateStorage {
    pub updates_dir: Option<PathBuf>,
    pub notes_cache: Option<PathBuf>,
}

impl UpdateStorage {
    pub fn from_current_config() -> Self {
        Self {
            updates_dir: project::updates_dir(),
            notes_cache: project::release_notes_cache_path(),
        }
    }

    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            updates_dir: Some(dir.join("updates")),
            notes_cache: Some(dir.join("release-notes.json")),
        }
    }
}

/// Loads cached release notes from `path` (best effort, refusing symlinks).
pub fn load_cached_release_notes_from(path: &Path) -> Option<ReleaseInfo> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_JSON_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<ReleaseInfo>(&text).ok()
}

/// Saves sanitized release notes to `path` via a unique `create_new` temp file (best effort).
pub fn save_cached_release_notes_to(path: &Path, info: &ReleaseInfo) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    if ensure_no_symlinks_under(parent, path).is_err() {
        return;
    }
    let Ok(json) = serde_json::to_string_pretty(info) else {
        return;
    };
    let Ok((tmp, mut file)) =
        create_unique_temp_file(parent, ".release-notes", "update_check_failed")
    else {
        return;
    };
    if file.write_all(json.as_bytes()).is_ok() && file.flush().is_ok() {
        drop(file);
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        drop(file);
        let _ = fs::remove_file(&tmp);
    }
}

/// Atomically replaces `current_exe` with `staged_binary` by copying and verifying the full
/// replacement into a unique sibling temporary file in the same directory before any rename.
pub fn swap_binary_atomically(
    current_exe: &Path,
    staged_binary: &Path,
    expected_sha: &str,
) -> Result<(), UpdateError> {
    verify_file_sha256(staged_binary, expected_sha)?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| UpdateError::new("update_apply_failed"))?;
    let (sibling_tmp, mut out) =
        create_unique_temp_file(exe_dir, ".saio-new", "update_apply_failed")?;

    let copy_and_hash = (|| -> Result<String, UpdateError> {
        let mut src =
            File::open(staged_binary).map_err(|_| UpdateError::new("update_apply_failed"))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|_| UpdateError::new("update_apply_failed"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|_| UpdateError::new("update_apply_failed"))?;
        }
        out.flush()
            .map_err(|_| UpdateError::new("update_apply_failed"))?;
        let _ = out.sync_all();
        Ok(hex_lower(&hasher.finalize()))
    })();
    drop(out);

    let copied_sha = match copy_and_hash {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_file(&sibling_tmp);
            return Err(err);
        }
    };
    if !copied_sha.eq_ignore_ascii_case(expected_sha) {
        let _ = fs::remove_file(&sibling_tmp);
        return Err(UpdateError::new("update_checksum_mismatch"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&sibling_tmp, fs::Permissions::from_mode(0o755));
    }

    let old_path = old_binary_path(current_exe);
    let _ = fs::remove_file(&old_path);
    if fs::rename(current_exe, &old_path).is_err() {
        let _ = fs::remove_file(&sibling_tmp);
        return Err(UpdateError::new("update_apply_failed"));
    }
    if fs::rename(&sibling_tmp, current_exe).is_err() {
        let _ = fs::rename(&old_path, current_exe);
        let _ = fs::remove_file(&sibling_tmp);
        return Err(UpdateError::new("update_apply_failed"));
    }
    Ok(())
}
