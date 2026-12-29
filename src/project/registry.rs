//! Recent projects and per-user preferences stored outside any project directory.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{Bounds, Pixels, WindowBounds};
use serde::{Deserialize, Serialize};

use super::RECENT_LIMIT;
#[cfg(test)]
use super::is_initialized;
use crate::error::Result;
use crate::model::{Project, ReasoningEffort};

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

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedWindowBounds {
    pub bounds: Bounds<Pixels>,
    pub maximized: bool,
}

impl From<WindowBounds> for SavedWindowBounds {
    fn from(window: WindowBounds) -> Self {
        Self {
            bounds: window.get_bounds(),
            maximized: matches!(window, WindowBounds::Maximized(_)),
        }
    }
}

/// Per-user state kept outside any project, including recent projects and app preferences.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Registry {
    pub locale: Option<String>,
    #[serde(default)]
    pub theme: ThemePreference,
    /// Interface scale in percent, one of `ZOOM_LEVELS`.
    #[serde(default = "default_zoom")]
    pub zoom: u32,
    #[serde(default = "default_true")]
    pub remember_window: bool,
    /// Windowed bounds, including the restore rectangle of a maximized window.
    #[serde(default)]
    pub window_bounds: Option<SavedWindowBounds>,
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
    /// The conversation inspector is collapsed.
    #[serde(default)]
    pub inspector_collapsed: bool,
    /// Width of the open conversation inspector, in points.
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
    /// Last-chosen Chat provider id.
    #[serde(default)]
    pub chat_provider: Option<String>,
    /// Last-chosen Chat model name.
    #[serde(default)]
    pub chat_model: Option<String>,
    /// Last-chosen Chat reasoning effort.
    #[serde(default)]
    pub chat_effort: ReasoningEffort,
    /// Where `save` writes. Only `load` sets it, so a default registry never touches the disk.
    #[serde(skip)]
    pub(super) file: Option<PathBuf>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            locale: None,
            theme: ThemePreference::default(),
            zoom: default_zoom(),
            remember_window: true,
            window_bounds: None,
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
            chat_provider: None,
            chat_model: None,
            chat_effort: ReasoningEffort::default(),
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
    if let Some(dir) = super::tests::CONFIG_DIR.with(|dir| dir.borrow().clone()) {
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
