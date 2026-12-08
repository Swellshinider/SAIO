//! Native client homes reserved for SAIO. The operator signs in with the native client.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::process::normal;
use super::sessions::{absolute, metadata, real_dirs};

const OWNED: &str = ".saio-recovery-profile";
const ENABLED: &str = ".saio-recovery-enabled";

/// Entries attest the native resume, permission and accounting probes for an exact client build.
const VERIFIED: &[(&str, &str, &str, &str)] = &[];

pub(crate) fn supported(provider: &str, version: &str) -> bool {
    VERIFIED.contains(&(
        provider,
        std::env::consts::OS,
        std::env::consts::ARCH,
        version.trim(),
    ))
}

pub(super) fn configured(provider: &str, project: &Path) -> bool {
    VERIFIED.iter().any(|&(id, os, arch, _)| {
        id == provider && os == std::env::consts::OS && arch == std::env::consts::ARCH
    }) && active_home(provider, project).is_some()
}

pub(crate) fn active(provider: &str, project: &Path, version: &str) -> Option<PathBuf> {
    supported(provider, version)
        .then(|| active_home(provider, project))
        .flatten()
}

/// The enabled home, unless it overlaps the project: the client must never run in a project
/// that contains its own home, or inside one.
fn active_home(provider: &str, project: &Path) -> Option<PathBuf> {
    owned(provider).filter(|home| disjoint(home, project) && marker(&home.join(ENABLED)))
}

pub(crate) fn owned(provider: &str) -> Option<PathBuf> {
    let home = location(provider)?;
    owned_home(&home).then_some(home)
}

pub(crate) fn enabled(provider: &str) -> bool {
    owned(provider).is_some_and(|home| marker(&home.join(ENABLED)))
}

pub(crate) fn prepare(provider: &str) -> bool {
    location(provider).is_some_and(|home| prepare_home(&home))
}

pub(crate) fn set_enabled(provider: &str, version: &str, enable: bool) -> bool {
    if enable && !supported(provider, version) {
        return false;
    }
    let Some(home) = owned(provider) else {
        return false;
    };
    let path = home.join(ENABLED);
    match metadata(&path) {
        Ok(Some(meta)) if meta.is_file() && meta.len() == 0 => {
            enable || fs::remove_file(path).is_ok()
        }
        Ok(None) => !enable || create_marker(&path),
        _ => false,
    }
}

fn location(provider: &str) -> Option<PathBuf> {
    let base = crate::project::config_dir()?;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
        let user_profile = PathBuf::from(std::env::var_os("USERPROFILE")?);
        // Use the ACL inherited from the current user's local profile.
        if !absolute(&appdata)
            || !absolute(&user_profile)
            || !matches!(appdata.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            || !normal(&appdata).starts_with(normal(&user_profile))
            || !normal(&base).starts_with(normal(&appdata))
        {
            return None;
        }
    }
    profile_path(&base, provider)
}

fn profile_path(base: &Path, provider: &str) -> Option<PathBuf> {
    if !matches!(provider, "claude-code" | "codex") || !absolute(base) {
        return None;
    }
    Some(base.join("provider-homes").join(provider))
}

/// The project is an absolute path that neither holds the home nor sits inside it.
pub(super) fn disjoint(home: &Path, project: &Path) -> bool {
    let (root, key) = (normal(project), normal(home));
    absolute(project) && !key.starts_with(&root) && !root.starts_with(&key)
}

fn owned_home(home: &Path) -> bool {
    real_dirs(home) == Ok(true)
        && home.parent().is_some_and(private)
        && private(home)
        && marker(&home.join(OWNED))
}

fn prepare_home(home: &Path) -> bool {
    if owned_home(home) {
        return true;
    }
    let Some(parent) = home.parent() else {
        return false;
    };
    for dir in parent
        .ancestors()
        .take_while(|dir| dir.is_absolute())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        match metadata(dir) {
            Ok(Some(meta)) if meta.is_dir() => {}
            Ok(None) => {
                if let Err(error) = create_private_dir(dir)
                    && (error.kind() != ErrorKind::AlreadyExists
                        || !metadata(dir).is_ok_and(|meta| meta.is_some_and(|meta| meta.is_dir())))
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    private(parent)
        && create_private_dir(home).is_ok()
        && create_marker(&home.join(OWNED))
        && owned_home(home)
}

fn private(path: &Path) -> bool {
    let Ok(Some(meta)) = metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return false;
        }
    }
    meta.is_dir()
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

fn marker(path: &Path) -> bool {
    metadata(path).is_ok_and(|meta| meta.is_some_and(|meta| meta.is_file() && meta.len() == 0))
}

fn create_marker(path: &Path) -> bool {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .is_ok()
}

pub(crate) fn login_command(provider: &str, home: &Path) -> Option<String> {
    let (var, login) = match provider {
        "claude-code" => ("CLAUDE_CONFIG_DIR", "claude auth login"),
        "codex" => ("CODEX_HOME", "codex login"),
        _ => return None,
    };
    let home = home.to_str()?;
    if home.chars().any(char::is_control) {
        return None;
    }
    #[cfg(windows)]
    {
        let home = home
            .replace('\'', "''")
            .replace('‘', "‘‘")
            .replace('’', "’’");
        let (client, args) = login.split_once(' ')?;
        Some(format!(
            "& {{\n  $saioPreviousHome = $env:{var}\n  Push-Location -LiteralPath '{home}' -ErrorAction Stop\n  try {{\n    $env:{var} = $PWD.Path\n    & (Get-Command {client} -CommandType Application -ErrorAction Stop | Select-Object -First 1) {args}\n  }} finally {{\n    $env:{var} = $saioPreviousHome\n    Pop-Location\n  }}\n}}"
        ))
    }
    #[cfg(not(windows))]
    {
        let home = home.replace('\'', "'\"'\"'");
        Some(format!("(cd '{home}' && {var}=\"$PWD\" {login})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn only_a_new_private_home_can_be_prepared() {
        let folder = Scratch::new("recovery-profile");
        let project = folder.0.join("repo");
        let base = folder.0.join("config");
        let home = profile_path(&base, "codex").unwrap();
        assert!(prepare_home(&home));
        assert!(owned_home(&home));
        assert!(prepare_home(&home));
        assert!(!marker(&home.join(ENABLED)));

        let existing = profile_path(&base, "claude-code").unwrap();
        create_private_dir(&existing).unwrap();
        assert!(!prepare_home(&existing));
        assert!(!existing.join(OWNED).exists());
        assert!(disjoint(&home, &project));
        assert!(!disjoint(&home, &base));
        assert!(!disjoint(&home, &home.join("inside")));
        assert!(!disjoint(&home, Path::new("relative")));
        assert!(profile_path(&base, "../other").is_none());
    }

    #[test]
    fn native_login_uses_the_profile_without_changing_the_calling_shell() {
        let command = login_command("claude-code", Path::new("O'Brian & Co")).unwrap();
        assert!(command.contains("CLAUDE_CONFIG_DIR"));
        assert!(command.contains("auth login"));
        #[cfg(windows)]
        assert!(command.contains("'O''Brian & Co'"));
        #[cfg(not(windows))]
        assert!(command.contains("'O'\"'\"'Brian & Co'"));
    }

    #[test]
    fn a_linked_profile_parent_cannot_be_prepared() {
        let folder = Scratch::new("linked-recovery-profile");
        let target = folder.0.join("target");
        fs::create_dir(&target).unwrap();
        let linked = folder.0.join("provider-homes");
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(&target, &linked).is_err() {
            return;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        assert!(!prepare_home(&linked.join("codex")));
        assert!(!target.join("codex").exists());
    }
}
