use std::path::Path;
use std::process::Command;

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
    let output = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output();
    if let Ok(out) = output
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !text.is_empty() && text.len() <= 16 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return text;
        }
    }
    "unknown".to_owned()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SAIO_GIT_SHA");
    if Path::new(".git/HEAD").exists() {
        println!("cargo:rerun-if-changed=.git/HEAD");
    }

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
