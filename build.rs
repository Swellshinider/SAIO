use std::path::{Path, PathBuf};
use std::process::Command;

fn git_stdout(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn resolve_git_sha() -> String {
    if let Ok(sha) = std::env::var("SAIO_GIT_SHA") {
        let trimmed = sha.trim();
        if !trimmed.is_empty()
            && trimmed.len() <= 16
            && trimmed.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return trimmed.to_owned();
        }
    }
    if let Some(text) = git_stdout(&["rev-parse", "--short=7", "HEAD"])
        && text.len() <= 16
        && text.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return text;
    }
    "unknown".to_owned()
}

/// Emits `cargo:rerun-if-changed` directives for HEAD, the active branch ref, and `packed-refs`
/// (handling both regular repositories and Git worktrees) so `SAIO_GIT_SHA` never goes stale.
fn watch_git_head() {
    let Some(git_dir) = git_stdout(&["rev-parse", "--git-dir"]).map(PathBuf::from) else {
        return;
    };
    let common_dir = git_stdout(&["rev-parse", "--git-common-dir"])
        .map(PathBuf::from)
        .unwrap_or_else(|| git_dir.clone());

    let head = git_dir.join("HEAD");
    if head.exists() {
        println!("cargo:rerun-if-changed={}", head.display());
    }
    if let Some(symref) = git_stdout(&["rev-parse", "--symbolic-full-name", "HEAD"])
        && symref != "HEAD"
    {
        let ref_in_common = common_dir.join(&symref);
        let ref_in_git = git_dir.join(&symref);
        if ref_in_git.exists() {
            println!("cargo:rerun-if-changed={}", ref_in_git.display());
        } else if ref_in_common.exists() {
            println!("cargo:rerun-if-changed={}", ref_in_common.display());
        }
    }
    let packed_refs = common_dir.join("packed-refs");
    if packed_refs.exists() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SAIO_GIT_SHA");
    watch_git_head();

    let git_sha = resolve_git_sha();
    println!("cargo:rustc-env=SAIO_GIT_SHA={git_sha}");

    // Windows defaults to a 1 MiB main-thread stack (compared to 8 MiB on Linux and macOS),
    // which unoptimized GPUI debug builds can exhaust when rendering deep screens.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        if target_env == "msvc" {
            println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        } else if target_env == "gnu" {
            println!("cargo:rustc-link-arg-bins=-Wl,--stack,8388608");
        }

        #[cfg(windows)]
        {
            let icon = Path::new("assets/icons/saio.ico");
            if icon.exists() {
                println!("cargo:rerun-if-changed=assets/icons/saio.ico");
                let mut res = winresource::WindowsResource::new();
                res.set_icon("assets/icons/saio.ico");
                res.set("ProductName", "SAIO");
                res.set("FileDescription", "SAIO - Local AI workflow orchestrator");
                res.set("LegalCopyright", "GNU AGPL-3.0-only");
                if let Err(err) = res.compile() {
                    println!("cargo:warning=failed to embed Windows icon resource: {err}");
                }
            }
        }
    }
}
