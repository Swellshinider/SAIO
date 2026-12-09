use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use super::*;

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

pub(super) fn stage_verified_update(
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
