use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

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
