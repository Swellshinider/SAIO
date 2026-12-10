use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::*;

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
