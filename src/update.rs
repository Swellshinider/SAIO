//! Strictly allowlisted, SHA-256 verified auto-update engine.
//!
//! All network access is isolated behind [`UpdateBackend`] so automated tests run offline with a
//! fake backend and never contact GitHub or modify installed binaries.

mod backend;
#[cfg(test)]
mod fake;
mod install;
mod release;
#[cfg(test)]
mod tests;
mod version;
mod worker;

pub use backend::*;
#[cfg(test)]
pub use fake::FakeUpdateBackend;
pub use install::*;
pub use release::*;
pub use version::*;
pub use worker::*;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CURRENT_COMMIT: &str = env!("SAIO_GIT_SHA");

// `/releases/latest` skips pre-releases, so the channel is chosen client-side from the list.
const RELEASES_URL: &str = "https://api.github.com/repos/Swellshinider/SAIO/releases?per_page=10";
const ALLOWED_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const RELEASE_PAGE_PREFIX: &str = "https://github.com/Swellshinider/SAIO/releases/";

const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 256 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_NOTES_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 5;
