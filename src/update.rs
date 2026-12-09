//! Strictly allowlisted, SHA-256 verified auto-update engine (ADR-0021).
//!
//! All network access is isolated behind [`UpdateBackend`] so automated tests run offline with a
//! fake backend and never contact GitHub or modify installed binaries.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::i18n::Locale;
use crate::project;
use crate::run::redact::Redactor;
use crate::run::session::{sanitize_line, sanitize_multiline};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CURRENT_COMMIT: &str = env!("SAIO_GIT_SHA");

// `/releases/latest` skips pre-releases, so the channel is chosen client-side from the list.
const RELEASES_URL: &str = "https://api.github.com/repos/Swellshinider/SAIO/releases?per_page=10";
const ALLOWED_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const RELEASE_PAGE_PREFIX: &str = "https://github.com/Swellshinider/SAIO/releases/";

const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 256 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_NOTES_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 5;

/// Parsed Semantic Version (`major.minor.patch[-prerelease]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Strip optional build metadata (`+build`) per SemVer 2.0.
        let core_and_pre = without_v.split('+').next()?;
        let (core, prerelease) = match core_and_pre.split_once('-') {
            Some((c, pre)) => {
                if pre.is_empty()
                    || !pre
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                    || pre.split('.').any(|seg| seg.is_empty())
                {
                    return None;
                }
                (c, Some(pre.to_owned()))
            }
            None => (core_and_pre, None),
        };
        let mut parts = core.split('.');
        let major = parse_numeric_part(parts.next()?)?;
        let minor = parse_numeric_part(parts.next()?)?;
        let patch = parse_numeric_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
        return None;
    }
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Release stage rank: `dev < alpha < beta < rc < stable`. Unknown labels rank as `dev`.
fn stage_rank(prerelease: Option<&str>) -> u8 {
    match prerelease.map(|p| p.split('.').next().unwrap_or("")) {
        None => 4,
        Some("rc") => 3,
        Some("beta") => 2,
        Some("alpha") => 1,
        Some(_) => 0,
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    // Plain SemVer sorts `dev` after `rc`; rank the known stages first.
    let by_stage = stage_rank(Some(a)).cmp(&stage_rank(Some(b)));
    if by_stage != Ordering::Equal {
        return by_stage;
    }
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let cmp = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if cmp != Ordering::Equal {
                    return cmp;
                }
            }
        }
    }
}

/// Returns true when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Formats `CURRENT_VERSION` + `CURRENT_COMMIT` (omitting commit when unknown).
pub fn current_version_label() -> String {
    format_version_with_sha(CURRENT_VERSION, Some(CURRENT_COMMIT))
}

/// Formats `<version> (<sha>)` when a short hex SHA is present, else `<version>`.
pub fn format_version_with_sha(version: &str, sha: Option<&str>) -> String {
    let clean = version.trim().trim_start_matches(['v', 'V']);
    match sha.map(str::trim) {
        Some(s) if !s.is_empty() && s != "unknown" => format!("{clean} ({s})"),
        _ => clean.to_owned(),
    }
}

/// Formats an ISO-8601 date (`YYYY-MM-DD...`) for the active locale.
pub fn format_release_date(iso: &str, locale: Locale) -> String {
    let prefix = iso.trim().get(..10).unwrap_or("");
    let mut parts = prefix.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return iso.trim().to_owned();
    };
    let (Ok(year), Ok(month), Ok(day)) = (y.parse::<u32>(), m.parse::<usize>(), d.parse::<u32>())
    else {
        return iso.trim().to_owned();
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return iso.trim().to_owned();
    }
    const MONTHS_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const MONTHS_PT: [&str; 12] = [
        "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.",
        "dez.",
    ];
    const MONTHS_ES: [&str; 12] = [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ];
    match locale {
        Locale::English => format!("{} {}, {}", MONTHS_EN[month - 1], day, year),
        Locale::PortugueseBrazil => format!("{day} de {} de {year}", MONTHS_PT[month - 1]),
        Locale::Spanish => format!("{day} {} {year}", MONTHS_ES[month - 1]),
    }
}

/// Enforces HTTPS and exact host membership in [`ALLOWED_HOSTS`].
pub fn is_allowed_update_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 {
        return false;
    }
    if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    ALLOWED_HOSTS.contains(&host.as_str())
}

/// Validates a GitHub release page URL belonging to this repository.
pub fn is_allowed_release_page_url(url: &str) -> bool {
    url.len() <= 256
        && url.starts_with(RELEASE_PAGE_PREFIX)
        && !url.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

/// One downloadable asset attached to a GitHub Release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

/// Sanitized metadata describing a GitHub Release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    #[serde(default)]
    pub commit_sha: Option<String>,
    pub published_at: String,
    pub notes_markdown: String,
    pub release_url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseInfo {
    pub fn display_version(&self) -> String {
        format_version_with_sha(&self.version, self.commit_sha.as_deref())
    }
}

/// How the running SAIO executable was installed, determining the safest update strategy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallKind {
    WindowsInnoSetup,
    WindowsPortable,
    MacOsAppBundle { bundle_path: PathBuf },
    MacOsBinary,
    LinuxSystemPackage,
    LinuxPortableBinary,
}

/// Concrete handoff performed after the user confirms Restart to Update and locks are released.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyMode {
    /// Launch a verified installer (Windows Inno Setup `.exe`) directly with silent upgrade flags.
    LaunchInstaller,
    /// Atomically swap the running executable with the verified extracted binary and respawn.
    SwapBinaryAndRestart,
    /// Open the verified `.dmg` on macOS (or guide replacement when bundle is read-only).
    OpenDiskImage,
    /// System-managed Linux `.deb`: do not escalate privileges; provide exact install command.
    ManualInstall { command_hint: String },
}

/// Verified update staged in `<config_dir>/updates/<version>/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub release: ReleaseInfo,
    pub artifact_path: PathBuf,
    pub sha256: String,
    pub apply_mode: ApplyMode,
}

/// Live UI-facing state of the auto-updater.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_release: Option<ReleaseInfo>,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying(ReleaseInfo),
    ReadyToRestart(StagedUpdate),
    ManualInstallRequired(StagedUpdate),
    Failed {
        release: Option<ReleaseInfo>,
        code: &'static str,
    },
}

impl UpdateState {
    pub fn release(&self) -> Option<&ReleaseInfo> {
        match self {
            Self::UpToDate { current_release } => current_release.as_ref(),
            Self::Available(r) | Self::Downloading { release: r, .. } | Self::Verifying(r) => {
                Some(r)
            }
            Self::ReadyToRestart(s) | Self::ManualInstallRequired(s) => Some(&s.release),
            Self::Failed { release, .. } => release.as_ref(),
            Self::Idle | Self::Checking => None,
        }
    }

    pub fn shows_titlebar_button(&self) -> bool {
        matches!(
            self,
            Self::Available(_)
                | Self::Downloading { .. }
                | Self::Verifying(_)
                | Self::ReadyToRestart(_)
                | Self::ManualInstallRequired(_)
        )
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Verifying(_)
        )
    }

    pub fn staged(&self) -> Option<&StagedUpdate> {
        match self {
            Self::ReadyToRestart(s) | Self::ManualInstallRequired(s) => Some(s),
            _ => None,
        }
    }
}

/// Machine-readable error returned by [`UpdateBackend`] and staging helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateError {
    pub code: &'static str,
}

impl UpdateError {
    pub const fn new(code: &'static str) -> Self {
        Self { code }
    }
}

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
fn create_unique_temp_file(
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

fn hex_lower(bytes: &[u8]) -> String {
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
fn ensure_no_symlinks_under(base: &Path, target: &Path) -> Result<(), UpdateError> {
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

fn old_binary_path(exe: &Path) -> PathBuf {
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

// ---- Update backend boundary -----------------------------------------------

pub type ProgressFn<'a> = &'a mut dyn FnMut(u64, Option<u64>);

/// Network + OS handoff boundary for auto-updates. Tests inject a fake implementation.
pub trait UpdateBackend: Send + Sync {
    fn fetch_latest_release(&self) -> Result<ReleaseInfo, UpdateError>;

    fn fetch_text(&self, url: &str, max_bytes: u64) -> Result<String, UpdateError>;

    fn download_to_file(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        on_progress: ProgressFn<'_>,
    ) -> Result<(), UpdateError>;

    fn install_kind(&self) -> InstallKind {
        detect_install_kind()
    }

    fn target_os(&self) -> &'static str {
        std::env::consts::OS
    }

    fn target_arch(&self) -> &'static str {
        std::env::consts::ARCH
    }

    fn apply_staged(&self, staged: &StagedUpdate) -> Result<(), UpdateError>;
}

/// Production HTTPS + OS update backend using `ureq` with strict host allowlisting.
pub struct RealUpdateBackend {
    agent: ureq::Agent,
}

impl RealUpdateBackend {
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(180)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// Performs a GET request while re-validating [`is_allowed_update_url`] on every redirect hop.
    fn get_checked(
        &self,
        initial_url: &str,
        accept: &str,
    ) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
        let mut current = initial_url.to_owned();
        let user_agent = format!("SAIO/{CURRENT_VERSION}");
        for _ in 0..=MAX_REDIRECTS {
            if !is_allowed_update_url(&current) {
                return Err(UpdateError::new("update_unsafe_url"));
            }
            let response = self
                .agent
                .get(&current)
                .header("User-Agent", &user_agent)
                .header("Accept", accept)
                .call()
                .map_err(|_| UpdateError::new("update_check_failed"))?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let Some(loc) = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(UpdateError::new("update_unsafe_url"));
                };
                current = loc.to_owned();
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(UpdateError::new("update_check_failed"));
            }
            return Ok(response);
        }
        Err(UpdateError::new("update_unsafe_url"))
    }
}

impl Default for RealUpdateBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct UpdateManifestDto {
    #[serde(default)]
    commit: Option<String>,
}

/// Picks the newest release on `current`'s channel from GitHub's `/releases` list.
///
/// Drafts and unparsable tags are skipped. A release is on the channel when its stage is at
/// least as stable as `current`'s, so stable builds only see stable releases (and never one
/// GitHub flags as a pre-release), while an alpha also sees beta, rc and stable.
pub fn pick_channel_release(json: &str, current: &str) -> Result<ReleaseInfo, UpdateError> {
    let current = SemVer::parse(current).ok_or_else(|| UpdateError::new("update_check_failed"))?;
    let current_rank = stage_rank(current.prerelease.as_deref());
    let list: Vec<GithubReleaseDto> =
        serde_json::from_str(json).map_err(|_| UpdateError::new("update_check_failed"))?;
    list.into_iter()
        .filter(|dto| !dto.draft && !(current_rank == 4 && dto.prerelease))
        .filter_map(|dto| SemVer::parse(&dto.tag_name).map(|v| (v, dto)))
        .filter(|(v, _)| stage_rank(v.prerelease.as_deref()) >= current_rank)
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .ok_or_else(|| UpdateError::new("update_check_failed"))
        .and_then(|(_, dto)| release_info_from_dto(dto))
}

fn release_info_from_dto(dto: GithubReleaseDto) -> Result<ReleaseInfo, UpdateError> {
    let parsed =
        SemVer::parse(&dto.tag_name).ok_or_else(|| UpdateError::new("update_check_failed"))?;
    let version = match parsed.prerelease {
        Some(pre) => format!("{}.{}.{}-{pre}", parsed.major, parsed.minor, parsed.patch),
        None => format!("{}.{}.{}", parsed.major, parsed.minor, parsed.patch),
    };
    let redactor = Redactor::new(std::iter::empty());
    let tag = sanitize_line(&redactor, &dto.tag_name, 64);
    let published_at = sanitize_line(&redactor, &dto.published_at, 64);
    let notes_markdown = sanitize_multiline(&redactor, &dto.body, MAX_NOTES_BYTES);
    let release_url = if is_allowed_release_page_url(&dto.html_url) {
        dto.html_url
    } else {
        format!("{RELEASE_PAGE_PREFIX}tag/{tag}")
    };
    let assets = dto
        .assets
        .into_iter()
        .filter(|a| !a.name.is_empty() && is_allowed_update_url(&a.browser_download_url))
        .map(|a| ReleaseAsset {
            name: sanitize_line(&redactor, &a.name, 160),
            download_url: a.browser_download_url,
            size: a.size,
        })
        .collect();
    Ok(ReleaseInfo {
        version,
        tag,
        commit_sha: None,
        published_at,
        notes_markdown,
        release_url,
        assets,
    })
}

impl UpdateBackend for RealUpdateBackend {
    fn fetch_latest_release(&self) -> Result<ReleaseInfo, UpdateError> {
        let text = self.fetch_text(RELEASES_URL, MAX_JSON_BYTES)?;
        let mut info = pick_channel_release(&text, CURRENT_VERSION)?;
        // Optional manifest enrichment for short commit SHA (best-effort).
        if let Some(manifest_asset) = info
            .assets
            .iter()
            .find(|a| a.name == "saio-update-manifest.json")
            .cloned()
            && let Ok(manifest_text) = self.fetch_text(&manifest_asset.download_url, MAX_JSON_BYTES)
            && let Ok(manifest) = serde_json::from_str::<UpdateManifestDto>(&manifest_text)
            && let Some(commit) = manifest.commit
        {
            let trimmed = commit.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 16
                && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
            {
                info.commit_sha = Some(trimmed.to_ascii_lowercase());
            }
        }
        Ok(info)
    }

    fn fetch_text(&self, url: &str, max_bytes: u64) -> Result<String, UpdateError> {
        let mut response = self.get_checked(url, "application/vnd.github+json")?;
        let mut bytes = Vec::new();
        let mut reader = response.body_mut().as_reader().take(max_bytes + 1);
        reader
            .read_to_end(&mut bytes)
            .map_err(|_| UpdateError::new("update_check_failed"))?;
        if bytes.len() as u64 > max_bytes {
            return Err(UpdateError::new("update_check_failed"));
        }
        String::from_utf8(bytes).map_err(|_| UpdateError::new("update_check_failed"))
    }

    fn download_to_file(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        on_progress: ProgressFn<'_>,
    ) -> Result<(), UpdateError> {
        let mut response = self
            .get_checked(url, "application/octet-stream")
            .map_err(|e| {
                if e.code == "update_unsafe_url" {
                    e
                } else {
                    UpdateError::new("update_download_failed")
                }
            })?;
        let total = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(len) = total
            && len > max_bytes
        {
            return Err(UpdateError::new("update_download_failed"));
        }

        let dir = dest
            .parent()
            .ok_or_else(|| UpdateError::new("update_download_failed"))?;
        let (part, mut out) =
            create_unique_temp_file(dir, ".saio-download", "update_download_failed")?;
        let mut reader = response.body_mut().as_reader();
        let mut buf = [0u8; 64 * 1024];
        let mut downloaded = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|_| {
                let _ = fs::remove_file(&part);
                UpdateError::new("update_download_failed")
            })?;
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > max_bytes {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(UpdateError::new("update_download_failed"));
            }
            out.write_all(&buf[..n]).map_err(|_| {
                let _ = fs::remove_file(&part);
                UpdateError::new("update_download_failed")
            })?;
            on_progress(downloaded, total);
        }
        out.flush().map_err(|_| {
            let _ = fs::remove_file(&part);
            UpdateError::new("update_download_failed")
        })?;
        let _ = out.sync_all();
        drop(out);
        fs::rename(&part, dest).map_err(|_| {
            let _ = fs::remove_file(&part);
            UpdateError::new("update_download_failed")
        })?;
        Ok(())
    }

    fn apply_staged(&self, staged: &StagedUpdate) -> Result<(), UpdateError> {
        match &staged.apply_mode {
            ApplyMode::LaunchInstaller => {
                verify_file_sha256(&staged.artifact_path, &staged.sha256)?;
                // Windows Inno Setup direct executable launch (no shell).
                // `/RELAUNCHSAIO=1` triggers the installer's explicit post-silent relaunch rule.
                Command::new(&staged.artifact_path)
                    .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RELAUNCHSAIO=1"])
                    .spawn()
                    .map_err(|_| UpdateError::new("update_apply_failed"))?;
                Ok(())
            }
            ApplyMode::SwapBinaryAndRestart => {
                let current_exe =
                    std::env::current_exe().map_err(|_| UpdateError::new("update_apply_failed"))?;
                swap_binary_atomically(&current_exe, &staged.artifact_path, &staged.sha256)?;
                Command::new(&current_exe)
                    .spawn()
                    .map_err(|_| UpdateError::new("update_apply_failed"))?;
                Ok(())
            }
            ApplyMode::OpenDiskImage => {
                verify_file_sha256(&staged.artifact_path, &staged.sha256)?;
                Command::new("open")
                    .arg(&staged.artifact_path)
                    .spawn()
                    .map_err(|_| UpdateError::new("update_apply_failed"))?;
                Ok(())
            }
            ApplyMode::ManualInstall { .. } => Ok(()),
        }
    }
}

// ---- Background worker -----------------------------------------------------

pub enum UpdateCommand {
    Check,
    Download(ReleaseInfo),
}

pub enum UpdateEvent {
    State(UpdateState),
}

/// Non-blocking handle to the background update worker.
pub struct UpdateHandle {
    backend: Arc<dyn UpdateBackend>,
    storage: UpdateStorage,
    wake: Arc<dyn Fn() + Send + Sync>,
    tx: Option<Sender<UpdateCommand>>,
    rx: Option<Receiver<UpdateEvent>>,
    worker: Option<JoinHandle<()>>,
}

impl UpdateHandle {
    pub fn with_storage(
        backend: Arc<dyn UpdateBackend>,
        storage: UpdateStorage,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            backend,
            storage,
            wake,
            tx: None,
            rx: None,
            worker: None,
        }
    }

    fn ensure_worker(&mut self) -> &Sender<UpdateCommand> {
        if self.tx.is_none() {
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (evt_tx, evt_rx) = mpsc::channel();
            let backend = self.backend.clone();
            let storage = self.storage.clone();
            let wake = self.wake.clone();
            let handle = thread::Builder::new()
                .name("saio-updater".into())
                .spawn(move || run_worker(backend, storage, cmd_rx, evt_tx, wake))
                .expect("spawn saio-updater thread");
            self.tx = Some(cmd_tx);
            self.rx = Some(evt_rx);
            self.worker = Some(handle);
        }
        self.tx.as_ref().expect("worker tx initialized")
    }

    pub fn check(&mut self) {
        let _ = self.ensure_worker().send(UpdateCommand::Check);
    }

    pub fn download(&mut self, release: ReleaseInfo) {
        let _ = self.ensure_worker().send(UpdateCommand::Download(release));
    }

    pub fn drain(&self) -> Vec<UpdateEvent> {
        let Some(rx) = &self.rx else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(evt) = rx.try_recv() {
            out.push(evt);
        }
        out
    }

    pub fn apply_staged(&self, staged: &StagedUpdate) -> Result<(), UpdateError> {
        self.backend.apply_staged(staged)
    }
}

impl Drop for UpdateHandle {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn emit(tx: &Sender<UpdateEvent>, wake: &Arc<dyn Fn() + Send + Sync>, state: UpdateState) {
    let _ = tx.send(UpdateEvent::State(state));
    wake();
}

fn run_worker(
    backend: Arc<dyn UpdateBackend>,
    storage: UpdateStorage,
    cmd_rx: Receiver<UpdateCommand>,
    evt_tx: Sender<UpdateEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            UpdateCommand::Check => {
                emit(&evt_tx, &wake, UpdateState::Checking);
                match backend.fetch_latest_release() {
                    Ok(info) => {
                        if let Some(cache) = &storage.notes_cache {
                            save_cached_release_notes_to(cache, &info);
                        }
                        if is_newer_version(CURRENT_VERSION, &info.version) {
                            emit(&evt_tx, &wake, UpdateState::Available(info));
                        } else {
                            emit(
                                &evt_tx,
                                &wake,
                                UpdateState::UpToDate {
                                    current_release: Some(info),
                                },
                            );
                        }
                    }
                    Err(err) => {
                        emit(
                            &evt_tx,
                            &wake,
                            UpdateState::Failed {
                                release: None,
                                code: err.code,
                            },
                        );
                    }
                }
            }
            UpdateCommand::Download(release) => {
                let outcome = stage_verified_update(
                    backend.as_ref(),
                    &storage,
                    &release,
                    |dl, total| {
                        emit(
                            &evt_tx,
                            &wake,
                            UpdateState::Downloading {
                                release: release.clone(),
                                downloaded: dl,
                                total,
                            },
                        );
                    },
                    || {
                        emit(&evt_tx, &wake, UpdateState::Verifying(release.clone()));
                    },
                );
                match outcome {
                    Ok(staged) => {
                        if let Some(cache) = &storage.notes_cache {
                            save_cached_release_notes_to(cache, &staged.release);
                        }
                        let next = match staged.apply_mode {
                            ApplyMode::ManualInstall { .. } => {
                                UpdateState::ManualInstallRequired(staged)
                            }
                            _ => UpdateState::ReadyToRestart(staged),
                        };
                        emit(&evt_tx, &wake, next);
                    }
                    Err(err) => {
                        emit(
                            &evt_tx,
                            &wake,
                            UpdateState::Failed {
                                release: Some(release),
                                code: err.code,
                            },
                        );
                    }
                }
            }
        }
    }
}

fn stage_verified_update(
    backend: &dyn UpdateBackend,
    storage: &UpdateStorage,
    release: &ReleaseInfo,
    mut on_progress: impl FnMut(u64, Option<u64>),
    mut on_verifying: impl FnMut(),
) -> Result<StagedUpdate, UpdateError> {
    if !is_newer_version(CURRENT_VERSION, &release.version) {
        return Err(UpdateError::new("update_download_failed"));
    }
    let install_kind = backend.install_kind();
    let asset = select_asset_for_platform(
        &release.assets,
        backend.target_os(),
        backend.target_arch(),
        &install_kind,
    )
    .ok_or_else(|| UpdateError::new("update_unsupported_platform"))?;

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| UpdateError::new("update_checksum_mismatch"))?;

    let sums_text = backend.fetch_text(&sums_asset.download_url, MAX_CHECKSUMS_BYTES)?;
    let expected_sha = parse_sha256sums(&sums_text, &asset.name)
        .ok_or_else(|| UpdateError::new("update_checksum_mismatch"))?;

    let updates_root = storage
        .updates_dir
        .clone()
        .ok_or_else(|| UpdateError::new("update_download_failed"))?;
    let safe_ver = release
        .version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect::<String>();
    if safe_ver.is_empty() || safe_ver.starts_with('.') || safe_ver.contains("..") {
        return Err(UpdateError::new("update_download_failed"));
    }
    let stage_dir = updates_root.join(&safe_ver);
    fs::create_dir_all(&stage_dir).map_err(|_| UpdateError::new("update_download_failed"))?;
    ensure_no_symlinks_under(&updates_root, &stage_dir)?;

    let safe_name = Path::new(&asset.name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains(".."))
        .ok_or_else(|| UpdateError::new("update_download_failed"))?;
    let download_path = stage_dir.join(safe_name);
    ensure_no_symlinks_under(&updates_root, &download_path)?;

    let mut last_reported = 0u64;
    backend.download_to_file(
        &asset.download_url,
        &download_path,
        MAX_ARTIFACT_BYTES,
        &mut |dl, total| {
            if dl == 0 || dl.saturating_sub(last_reported) >= 256 * 1024 || total == Some(dl) {
                last_reported = dl;
                on_progress(dl, total);
            }
        },
    )?;

    on_verifying();
    let verified_sha = match verify_file_sha256(&download_path, &expected_sha) {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_file(&download_path);
            return Err(err);
        }
    };

    let (artifact_path, artifact_sha, apply_mode) = if safe_name.ends_with("-setup.exe") {
        (download_path, verified_sha, ApplyMode::LaunchInstaller)
    } else if safe_name.ends_with(".zip") {
        let extracted = stage_dir.join("saio.exe");
        ensure_no_symlinks_under(&updates_root, &extracted)?;
        extract_zip_binary(&download_path, "saio.exe", &extracted)?;
        let bin_sha = sha256_file(&extracted)?;
        (extracted, bin_sha, ApplyMode::SwapBinaryAndRestart)
    } else if safe_name.ends_with(".tar.gz") {
        let extracted = stage_dir.join("saio");
        ensure_no_symlinks_under(&updates_root, &extracted)?;
        extract_tar_gz_binary(&download_path, "saio", &extracted)?;
        let bin_sha = sha256_file(&extracted)?;
        (extracted, bin_sha, ApplyMode::SwapBinaryAndRestart)
    } else if safe_name.ends_with(".dmg") {
        (download_path, verified_sha, ApplyMode::OpenDiskImage)
    } else if safe_name.ends_with(".deb") {
        let quoted = shell_quote_posix(&download_path.to_string_lossy());
        let command_hint = format!("sudo apt install {quoted}");
        (
            download_path,
            verified_sha,
            ApplyMode::ManualInstall { command_hint },
        )
    } else {
        return Err(UpdateError::new("update_unsupported_platform"));
    };

    Ok(StagedUpdate {
        release: release.clone(),
        artifact_path,
        sha256: artifact_sha,
        apply_mode,
    })
}

// ---- Test fakes and unit tests ---------------------------------------------

#[cfg(test)]
pub struct FakeUpdateBackend {
    pub latest: std::sync::Mutex<Result<ReleaseInfo, UpdateError>>,
    pub sha256sums: std::sync::Mutex<String>,
    pub payload: std::sync::Mutex<Vec<u8>>,
    pub install_kind: InstallKind,
    pub target_os: &'static str,
    pub target_arch: &'static str,
    pub checks: std::sync::atomic::AtomicUsize,
    pub applied: std::sync::Mutex<Vec<StagedUpdate>>,
}

#[cfg(test)]
impl FakeUpdateBackend {
    pub fn idle_up_to_date() -> Self {
        Self {
            latest: std::sync::Mutex::new(Ok(ReleaseInfo {
                version: CURRENT_VERSION.to_owned(),
                tag: format!("v{CURRENT_VERSION}"),
                commit_sha: Some(CURRENT_COMMIT.to_owned()),
                published_at: "2026-12-09T00:00:00Z".to_owned(),
                notes_markdown: "## Highlights\n- Stable release.".to_owned(),
                release_url: format!("{RELEASE_PAGE_PREFIX}tag/v{CURRENT_VERSION}"),
                assets: Vec::new(),
            })),
            sha256sums: std::sync::Mutex::new(String::new()),
            payload: std::sync::Mutex::new(Vec::new()),
            install_kind: InstallKind::WindowsInnoSetup,
            target_os: "windows",
            target_arch: "x86_64",
            checks: std::sync::atomic::AtomicUsize::new(0),
            applied: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn with_available_release(release: ReleaseInfo, payload: Vec<u8>) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(&payload);
        let sha = hex_lower(&hasher.finalize());
        let sums = release
            .assets
            .iter()
            .filter(|a| a.name != "SHA256SUMS.txt")
            .map(|a| format!("{sha}  {}\n", a.name))
            .collect::<String>();
        Self {
            latest: std::sync::Mutex::new(Ok(release)),
            sha256sums: std::sync::Mutex::new(sums),
            payload: std::sync::Mutex::new(payload),
            install_kind: InstallKind::WindowsInnoSetup,
            target_os: "windows",
            target_arch: "x86_64",
            checks: std::sync::atomic::AtomicUsize::new(0),
            applied: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[cfg(test)]
impl UpdateBackend for FakeUpdateBackend {
    fn fetch_latest_release(&self) -> Result<ReleaseInfo, UpdateError> {
        self.checks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.latest.lock().unwrap().clone()
    }

    fn fetch_text(&self, _url: &str, _max_bytes: u64) -> Result<String, UpdateError> {
        Ok(self.sha256sums.lock().unwrap().clone())
    }

    fn download_to_file(
        &self,
        url: &str,
        dest: &Path,
        _max_bytes: u64,
        on_progress: ProgressFn<'_>,
    ) -> Result<(), UpdateError> {
        if !is_allowed_update_url(url) {
            return Err(UpdateError::new("update_unsafe_url"));
        }
        let bytes = self.payload.lock().unwrap().clone();
        fs::write(dest, &bytes).map_err(|_| UpdateError::new("update_download_failed"))?;
        on_progress(bytes.len() as u64, Some(bytes.len() as u64));
        Ok(())
    }

    fn install_kind(&self) -> InstallKind {
        self.install_kind.clone()
    }

    fn target_os(&self) -> &'static str {
        self.target_os
    }

    fn target_arch(&self) -> &'static str {
        self.target_arch
    }

    fn apply_staged(&self, staged: &StagedUpdate) -> Result<(), UpdateError> {
        self.applied.lock().unwrap().push(staged.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    #[test]
    fn semver_parsing_and_ordering() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
        assert!(is_newer_version("0.2.0-alpha.2", "0.2.0-alpha.10"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.2.0", "0.2.0-rc.1"));
        assert_eq!(SemVer::parse("not-a-version"), None);
        assert_eq!(SemVer::parse("01.2.3"), None);
        // Stages order dev < alpha < beta < rc < stable, unlike plain lexical SemVer.
        assert!(is_newer_version("0.2.0-dev.9", "0.2.0-alpha.1"));
        assert!(is_newer_version("0.2.0-alpha.3", "0.2.0-beta.1"));
        assert!(is_newer_version("0.2.0-beta.2", "0.2.0-rc.1"));
        assert!(!is_newer_version("0.2.0-alpha.1", "0.2.0-dev.5"));
    }

    fn release_list(tags: &[(&str, bool, bool)]) -> String {
        let items: Vec<String> = tags
            .iter()
            .map(|(tag, draft, pre)| {
                format!(
                    r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{pre},"html_url":"https://github.com/Swellshinider/SAIO/releases/tag/{tag}"}}"#
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    #[test]
    fn channel_release_selection() {
        let list = release_list(&[
            ("v0.3.0-dev.1", false, true),
            ("v0.2.0-rc.1", false, true),
            ("v0.2.0-beta.2", false, true),
            ("v0.4.0", true, false),
            ("v0.1.0", false, false),
            ("not-a-tag", false, false),
        ]);
        // Stable sees only stable, never drafts.
        assert_eq!(
            pick_channel_release(&list, "0.1.0").unwrap().version,
            "0.1.0"
        );
        // Alpha sees beta/rc/stable but not dev.
        assert_eq!(
            pick_channel_release(&list, "0.2.0-alpha.1")
                .unwrap()
                .version,
            "0.2.0-rc.1"
        );
        // Dev sees everything.
        assert_eq!(
            pick_channel_release(&list, "0.2.0-dev.1").unwrap().version,
            "0.3.0-dev.1"
        );
        // A stable tag GitHub flags as pre-release stays off the stable channel.
        let flagged = release_list(&[("v0.2.0", false, true), ("v0.1.0", false, false)]);
        assert_eq!(
            pick_channel_release(&flagged, "0.1.0").unwrap().version,
            "0.1.0"
        );
        // Nothing on the channel fails closed.
        assert!(pick_channel_release("[]", "0.1.0").is_err());
        assert!(
            pick_channel_release(&release_list(&[("v0.2.0-rc.1", false, true)]), "0.1.0").is_err()
        );
        assert!(pick_channel_release("{}", "0.1.0").is_err());
    }

    #[test]
    fn url_allowlist_is_fail_closed() {
        assert!(is_allowed_update_url(RELEASES_URL));
        assert!(is_allowed_update_url(
            "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/SHA256SUMS.txt"
        ));
        assert!(is_allowed_update_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(is_allowed_update_url(
            "https://release-assets.githubusercontent.com/some-asset"
        ));

        // Reject HTTP, userinfo, custom ports, lookalike domains, and control characters.
        assert!(!is_allowed_update_url(
            "http://github.com/Swellshinider/SAIO"
        ));
        assert!(!is_allowed_update_url(
            "https://github.com.evil.example/foo"
        ));
        assert!(!is_allowed_update_url("https://user@github.com/foo"));
        assert!(!is_allowed_update_url("https://github.com:8443/foo"));
        assert!(!is_allowed_update_url("https://evil.example/release.exe"));
        assert!(!is_allowed_update_url("https://github.com/foo\r\nbar"));
    }

    #[test]
    fn sha256sums_parsing_and_file_verification() {
        let dir = std::env::temp_dir().join(format!("saio-sha-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("saio-0.2.0-x86_64-setup.exe");
        fs::write(&file, b"saio-binary-bytes").unwrap();

        let expected = hex_lower(&Sha256::digest(b"saio-binary-bytes"));
        let sums = format!(
            "# comment\n{expected}  saio-0.2.0-x86_64-setup.exe\n\
             0000000000000000000000000000000000000000000000000000000000000000 *other.zip\n"
        );
        assert_eq!(
            parse_sha256sums(&sums, "saio-0.2.0-x86_64-setup.exe"),
            Some(expected.clone())
        );
        assert_eq!(parse_sha256sums(&sums, "other.zip"), Some("0".repeat(64)));
        assert_eq!(parse_sha256sums(&sums, "missing.exe"), None);

        assert_eq!(verify_file_sha256(&file, &expected), Ok(expected));
        assert_eq!(
            verify_file_sha256(&file, &"f".repeat(64)),
            Err(UpdateError::new("update_checksum_mismatch"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_extraction_accepts_valid_binary_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("saio-zip-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);

        // Valid archive
        let ok_zip = dir.join("ok.zip");
        {
            let f = File::create(&ok_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("saio-0.2.0/saio.exe", opts).unwrap();
            zw.write_all(b"MZ-fake-exe").unwrap();
            zw.finish().unwrap();
        }
        let dest = dir.join("out.exe");
        extract_zip_binary(&ok_zip, "saio.exe", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"MZ-fake-exe");

        // Malicious traversal archive
        let bad_zip = dir.join("bad.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../saio.exe", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let bad_dest = dir.join("bad-out.exe");
        assert!(extract_zip_binary(&bad_zip, "saio.exe", &bad_dest).is_err());
        assert!(!bad_dest.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tar_gz_extraction_accepts_valid_binary_and_rejects_symlink() {
        let dir = std::env::temp_dir().join(format!("saio-tgz-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);

        // Valid tar.gz
        let ok_tgz = dir.join("ok.tar.gz");
        {
            let f = File::create(&ok_tgz).unwrap();
            let gz = GzEncoder::new(f, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let payload = b"ELF-fake-bin";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "saio-0.2.0/saio", &payload[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let dest = dir.join("saio");
        extract_tar_gz_binary(&ok_tgz, "saio", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"ELF-fake-bin");

        // Symlink-only archive must fail closed
        let sym_tgz = dir.join("sym.tar.gz");
        {
            let f = File::create(&sym_tgz).unwrap();
            let gz = GzEncoder::new(f, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_cksum();
            builder
                .append_link(&mut header, "saio", "/etc/passwd")
                .unwrap();
            builder.finish().unwrap();
        }
        let sym_dest = dir.join("saio-sym");
        assert!(extract_tar_gz_binary(&sym_tgz, "saio", &sym_dest).is_err());
        assert!(!sym_dest.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn platform_asset_selection_matches_install_kind() {
        let assets = vec![
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-setup.exe".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-setup.exe".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-pc-windows-msvc.zip".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-pc-windows-msvc.zip".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "SAIO-0.2.0-aarch64.dmg".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/SAIO-0.2.0-aarch64.dmg".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-aarch64-apple-darwin.tar.gz".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-aarch64-apple-darwin.tar.gz".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio_0.2.0_amd64.deb".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio_0.2.0_amd64.deb".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz".into(),
                size: 10,
            },
        ];

        assert_eq!(
            select_asset_for_platform(&assets, "windows", "x86_64", &InstallKind::WindowsInnoSetup)
                .unwrap()
                .name,
            "saio-0.2.0-x86_64-setup.exe"
        );
        assert_eq!(
            select_asset_for_platform(&assets, "windows", "x86_64", &InstallKind::WindowsPortable)
                .unwrap()
                .name,
            "saio-0.2.0-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(
            select_asset_for_platform(
                &assets,
                "macos",
                "aarch64",
                &InstallKind::MacOsAppBundle {
                    bundle_path: PathBuf::from("/Applications/SAIO.app")
                }
            )
            .unwrap()
            .name,
            "SAIO-0.2.0-aarch64.dmg"
        );
        assert_eq!(
            select_asset_for_platform(&assets, "macos", "aarch64", &InstallKind::MacOsBinary)
                .unwrap()
                .name,
            "saio-0.2.0-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            select_asset_for_platform(&assets, "linux", "x86_64", &InstallKind::LinuxSystemPackage)
                .unwrap()
                .name,
            "saio_0.2.0_amd64.deb"
        );
        assert_eq!(
            select_asset_for_platform(
                &assets,
                "linux",
                "x86_64",
                &InstallKind::LinuxPortableBinary
            )
            .unwrap()
            .name,
            "saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz"
        );
    }

    #[test]
    fn format_release_date_handles_all_locales() {
        assert_eq!(
            format_release_date("2026-12-04T15:30:00Z", Locale::English),
            "Dec 4, 2026"
        );
        assert_eq!(
            format_release_date("2026-12-04T15:30:00Z", Locale::PortugueseBrazil),
            "4 de dez. de 2026"
        );
        assert_eq!(
            format_release_date("2026-12-04T15:30:00Z", Locale::Spanish),
            "4 dic 2026"
        );
    }

    #[test]
    fn github_release_json_sanitizes_and_filters_unsafe_urls() {
        let json = r###"{
            "tag_name": "v0.2.0",
            "published_at": "2026-12-09T10:00:00Z",
            "body": "## Release\u001b[31m Notes\n- Safe item",
            "html_url": "https://evil.example/phish",
            "assets": [
                {
                    "name": "saio-0.2.0-x86_64-setup.exe",
                    "browser_download_url": "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-setup.exe",
                    "size": 42
                },
                {
                    "name": "evil.exe",
                    "browser_download_url": "https://evil.example/evil.exe",
                    "size": 10
                }
            ]
        }"###;
        let info = pick_channel_release(&format!("[{json}]"), "0.1.0").unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(
            info.release_url,
            "https://github.com/Swellshinider/SAIO/releases/tag/v0.2.0"
        );
        assert!(!info.notes_markdown.contains('\u{1b}'));
        assert_eq!(info.assets.len(), 1);
        assert_eq!(info.assets[0].name, "saio-0.2.0-x86_64-setup.exe");
    }

    #[test]
    fn shell_quote_posix_handles_spaces_quotes_and_metacharacters() {
        assert_eq!(
            shell_quote_posix("/home/user/SAIO data/saio_0.2.0_amd64.deb"),
            "'/home/user/SAIO data/saio_0.2.0_amd64.deb'"
        );
        assert_eq!(
            shell_quote_posix("/tmp/it's $(evil);/saio.deb"),
            "'/tmp/it'\\''s $(evil);/saio.deb'"
        );
    }

    #[test]
    fn portable_swap_replaces_binary_atomically_and_rejects_tampered_staged_file() {
        let dir = std::env::temp_dir().join(format!("saio-swap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let current = dir.join("saio.exe");
        let staged = dir.join("staged-saio.exe");
        fs::write(&current, b"old-binary-v1").unwrap();
        fs::write(&staged, b"new-binary-v2").unwrap();
        let good_sha = sha256_file(&staged).unwrap();

        // Tampered staged binary is rejected before touching `current`.
        fs::write(&staged, b"tampered-bytes").unwrap();
        assert_eq!(
            swap_binary_atomically(&current, &staged, &good_sha),
            Err(UpdateError::new("update_checksum_mismatch"))
        );
        assert_eq!(fs::read(&current).unwrap(), b"old-binary-v1");
        assert!(!old_binary_path(&current).exists());

        // Valid staged binary replaces `current` atomically and keeps `.old` backup.
        fs::write(&staged, b"new-binary-v2").unwrap();
        swap_binary_atomically(&current, &staged, &good_sha).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"new-binary-v2");
        assert_eq!(
            fs::read(old_binary_path(&current)).unwrap(),
            b"old-binary-v1"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_verified_update_records_extracted_binary_sha_and_uses_injected_storage() {
        let dir = std::env::temp_dir().join(format!("saio-stage-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Build a valid portable zip containing `saio.exe`.
        let zip_buf = {
            let zip_path = dir.join("input.zip");
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("saio-9.9.9/saio.exe", opts).unwrap();
            zw.write_all(b"extracted-binary-payload").unwrap();
            zw.finish().unwrap();
            fs::read(&zip_path).unwrap()
        };
        let expected_bin_sha = hex_lower(&Sha256::digest(b"extracted-binary-payload"));
        let archive_sha = hex_lower(&Sha256::digest(&zip_buf));
        assert_ne!(expected_bin_sha, archive_sha);

        let release = ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            commit_sha: None,
            published_at: "2026-12-09T00:00:00Z".into(),
            notes_markdown: String::new(),
            release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
            assets: vec![
                ReleaseAsset {
                    name: "saio-9.9.9-x86_64-pc-windows-msvc.zip".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio-9.9.9-x86_64-pc-windows-msvc.zip".into(),
                    size: zip_buf.len() as u64,
                },
                ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
        };
        let mut backend = FakeUpdateBackend::with_available_release(release.clone(), zip_buf);
        backend.install_kind = InstallKind::WindowsPortable;

        let storage = UpdateStorage::in_dir(dir.join("isolated config"));
        let staged = stage_verified_update(&backend, &storage, &release, |_, _| {}, || {}).unwrap();
        assert_eq!(staged.apply_mode, ApplyMode::SwapBinaryAndRestart);
        assert_eq!(staged.sha256, expected_bin_sha);
        assert!(
            staged
                .artifact_path
                .starts_with(dir.join("isolated config"))
        );

        // Verify Linux `.deb` command hint quotes spaces in config path.
        let deb_release = ReleaseInfo {
            assets: vec![
                ReleaseAsset {
                    name: "saio_9.9.9_amd64.deb".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio_9.9.9_amd64.deb".into(),
                    size: 8,
                },
                ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
            ..release
        };
        let mut lin_backend =
            FakeUpdateBackend::with_available_release(deb_release.clone(), b"deb-data".to_vec());
        lin_backend.target_os = "linux";
        lin_backend.target_arch = "x86_64";
        lin_backend.install_kind = InstallKind::LinuxSystemPackage;
        let staged_deb =
            stage_verified_update(&lin_backend, &storage, &deb_release, |_, _| {}, || {}).unwrap();
        let ApplyMode::ManualInstall { command_hint } = staged_deb.apply_mode else {
            panic!("expected ManualInstall for Linux .deb");
        };
        assert!(command_hint.starts_with("sudo apt install '"));
        assert!(command_hint.ends_with("saio_9.9.9_amd64.deb'"));

        let _ = fs::remove_dir_all(&dir);
    }
}
