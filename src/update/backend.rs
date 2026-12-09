use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::run::redact::Redactor;
use crate::run::session::{sanitize_line, sanitize_multiline};

use super::*;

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
