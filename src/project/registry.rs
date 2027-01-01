//! Recent projects and per-user preferences stored outside any project directory.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{Bounds, Pixels, WindowBounds};
use serde::{Deserialize, Serialize};

use super::RECENT_LIMIT;
#[cfg(test)]
use super::is_initialized;
use crate::error::{Error, Result};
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
    /// Interactive conversation agents can invoke subagents via `saio_subagents`.
    #[serde(default = "default_true")]
    pub subagents_enabled: bool,
    /// Maximum concurrent subagents allowed per conversation (1..=16).
    #[serde(default = "default_max_concurrent_subagents")]
    pub max_concurrent_subagents: u32,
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
            subagents_enabled: true,
            max_concurrent_subagents: default_max_concurrent_subagents(),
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

fn default_max_concurrent_subagents() -> u32 {
    4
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

/// Safe user preferences that can be updated atomically in `recent.json` without touching
/// recent projects, open tabs, window geometry, or UI layout state.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppPreferencesPatch {
    /// `None` = unchanged, `Some(None)` = system/auto, `Some(Some(code))` = `"en" | "pt-BR" | "es"`.
    pub locale: Option<Option<String>>,
    pub theme: Option<ThemePreference>,
    pub zoom: Option<u32>,
    pub remember_window: Option<bool>,
    pub check_updates_on_startup: Option<bool>,
    pub show_release_notes_after_update: Option<bool>,
    pub max_queued_messages: Option<u32>,
    pub max_attachments: Option<u32>,
    pub idle_timeout_minutes: Option<u32>,
    pub send_with_enter: Option<bool>,
    pub project_memory: Option<bool>,
    pub subagents_enabled: Option<bool>,
    pub max_concurrent_subagents: Option<u32>,
}

const VALID_LOCALES: [&str; 3] = ["en", "pt-BR", "es"];

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn normalize_locale(raw: Option<String>) -> Result<Option<String>> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                return Ok(None);
            }
            if VALID_LOCALES.contains(&trimmed) {
                Ok(Some(trimmed.to_owned()))
            } else {
                Err(Error::Validation("policy_invalid"))
            }
        }
    }
}

fn sanitize_loaded_locale(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        VALID_LOCALES.contains(&trimmed).then(|| trimmed.to_owned())
    })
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
                // Normalize any legacy `\\?\UNC\...` or `\\?\X:\...` entries saved by earlier versions.
                for recent in &mut registry.projects {
                    recent.path = super::strip_windows_verbatim_str(&recent.path).into_owned();
                }
                let mut deduped_recent = Vec::with_capacity(registry.projects.len());
                for recent in registry.projects {
                    if !deduped_recent
                        .iter()
                        .any(|r: &Recent| r.path == recent.path)
                    {
                        deduped_recent.push(recent);
                    }
                }
                registry.projects = deduped_recent;
                let mut deduped_open = Vec::with_capacity(registry.open_projects.len());
                for open in registry.open_projects {
                    let norm = super::strip_windows_verbatim(&open);
                    if !deduped_open.contains(&norm) {
                        deduped_open.push(norm);
                    }
                }
                registry.open_projects = deduped_open;
                registry.selected_project = registry
                    .selected_project
                    .map(|p| super::strip_windows_verbatim(&p));
                registry
            })
            .unwrap_or_default()
    }

    /// Reloads only the 11 safe user preference fields from `self.file`, preserving recent
    /// projects, open tabs, window geometry, sidebar/inspector layout, version state, and chat
    /// selection. Returns `true` if any preference field changed.
    pub fn reload_preferences(&mut self) -> bool {
        let Some(file) = self.file.as_deref() else {
            return false;
        };
        if is_symlink(file) {
            return false;
        }
        let Ok(text) = fs::read_to_string(file) else {
            return false;
        };
        let Ok(disk) = serde_json::from_str::<Self>(&text) else {
            return false;
        };
        let locale = sanitize_loaded_locale(disk.locale);
        let theme = disk.theme;
        let zoom = snap_zoom(disk.zoom);
        let remember_window = disk.remember_window;
        let check_updates_on_startup = disk.check_updates_on_startup;
        let show_release_notes_after_update = disk.show_release_notes_after_update;
        let max_queued_messages = disk.max_queued_messages.clamp(1, 100);
        let max_attachments = disk.max_attachments.clamp(1, 64);
        let idle_timeout_minutes = disk.idle_timeout_minutes.clamp(1, 1440);
        let send_with_enter = disk.send_with_enter;
        let project_memory = disk.project_memory;
        let subagents_enabled = disk.subagents_enabled;
        let max_concurrent_subagents = disk.max_concurrent_subagents.clamp(1, 16);

        let changed = self.locale != locale
            || self.theme != theme
            || self.zoom != zoom
            || self.remember_window != remember_window
            || self.check_updates_on_startup != check_updates_on_startup
            || self.show_release_notes_after_update != show_release_notes_after_update
            || self.max_queued_messages != max_queued_messages
            || self.max_attachments != max_attachments
            || self.idle_timeout_minutes != idle_timeout_minutes
            || self.send_with_enter != send_with_enter
            || self.project_memory != project_memory
            || self.subagents_enabled != subagents_enabled
            || self.max_concurrent_subagents != max_concurrent_subagents;

        if changed {
            self.locale = locale;
            self.theme = theme;
            self.zoom = zoom;
            self.remember_window = remember_window;
            self.check_updates_on_startup = check_updates_on_startup;
            self.show_release_notes_after_update = show_release_notes_after_update;
            self.max_queued_messages = max_queued_messages;
            self.max_attachments = max_attachments;
            self.idle_timeout_minutes = idle_timeout_minutes;
            self.send_with_enter = send_with_enter;
            self.project_memory = project_memory;
            self.subagents_enabled = subagents_enabled;
            self.max_concurrent_subagents = max_concurrent_subagents;
        }
        changed
    }

    /// Reads `recent.json` from `config_dir` after refusing symlinks on both paths.
    pub fn load_preferences_in(config_dir: &Path) -> Result<Self> {
        let path = config_dir.join("recent.json");
        if is_symlink(config_dir) || is_symlink(&path) {
            return Err(Error::Validation("unsafe_path"));
        }
        let mut registry = Self::load_from(&path);
        registry.file = Some(path);
        Ok(registry)
    }

    /// Validates `patch`, applies only its set preference fields onto `config_dir/recent.json`
    /// without altering other registry fields, saves atomically, and returns the updated registry.
    pub fn apply_preferences_patch_in(
        config_dir: &Path,
        patch: AppPreferencesPatch,
    ) -> Result<Self> {
        let path = config_dir.join("recent.json");
        if is_symlink(config_dir) || is_symlink(&path) {
            return Err(Error::Validation("unsafe_path"));
        }

        let locale = match patch.locale {
            Some(raw) => Some(normalize_locale(raw)?),
            None => None,
        };
        if let Some(n) = patch.max_queued_messages
            && !(1..=100).contains(&n)
        {
            return Err(Error::Validation("limits_invalid"));
        }
        if let Some(n) = patch.max_attachments
            && !(1..=64).contains(&n)
        {
            return Err(Error::Validation("limits_invalid"));
        }
        if let Some(n) = patch.idle_timeout_minutes
            && !(1..=1440).contains(&n)
        {
            return Err(Error::Validation("limits_invalid"));
        }
        if let Some(n) = patch.max_concurrent_subagents
            && !(1..=16).contains(&n)
        {
            return Err(Error::Validation("limits_invalid"));
        }

        let mut registry = Self::load_from(&path);
        if let Some(locale) = locale {
            registry.locale = locale;
        }
        if let Some(theme) = patch.theme {
            registry.theme = theme;
        }
        if let Some(zoom) = patch.zoom {
            registry.zoom = snap_zoom(zoom);
        }
        if let Some(remember_window) = patch.remember_window {
            registry.remember_window = remember_window;
        }
        if let Some(check_updates_on_startup) = patch.check_updates_on_startup {
            registry.check_updates_on_startup = check_updates_on_startup;
        }
        if let Some(show_release_notes_after_update) = patch.show_release_notes_after_update {
            registry.show_release_notes_after_update = show_release_notes_after_update;
        }
        if let Some(max_queued_messages) = patch.max_queued_messages {
            registry.max_queued_messages = max_queued_messages;
        }
        if let Some(max_attachments) = patch.max_attachments {
            registry.max_attachments = max_attachments;
        }
        if let Some(idle_timeout_minutes) = patch.idle_timeout_minutes {
            registry.idle_timeout_minutes = idle_timeout_minutes;
        }
        if let Some(send_with_enter) = patch.send_with_enter {
            registry.send_with_enter = send_with_enter;
        }
        if let Some(project_memory) = patch.project_memory {
            registry.project_memory = project_memory;
        }
        if let Some(subagents_enabled) = patch.subagents_enabled {
            registry.subagents_enabled = subagents_enabled;
        }
        if let Some(max_concurrent_subagents) = patch.max_concurrent_subagents {
            registry.max_concurrent_subagents = max_concurrent_subagents;
        }
        registry.save_to(&path)?;
        registry.file = Some(path);
        Ok(registry)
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
