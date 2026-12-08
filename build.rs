fn main() {
    // Windows defaults to a 1 MiB main-thread stack (compared to 8 MiB on Linux and macOS),
    // which unoptimized GPUI debug builds can exhaust when rendering deep screens.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        if target_env == "msvc" {
            println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        } else if target_env == "gnu" {
            println!("cargo:rustc-link-arg-bins=-Wl,--stack,8388608");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
