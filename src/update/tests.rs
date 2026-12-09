use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use crate::i18n::Locale;

use super::*;
use flate2::Compression;
use flate2::write::GzEncoder;

#[test]
fn semver_parsing_and_ordering() {
    assert!(is_newer_version("0.1.0", "0.2.0"));
    assert!(is_newer_version("0.1.0", "v0.1.1"));
    assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
    assert!(is_newer_version("0.2.0-alpha.2", "0.2.0-alpha.10"));
    assert!(!is_newer_version("0.2.0", "0.2.0"));
    assert!(!is_newer_version("0.2.0", "0.1.9"));
    assert!(!is_newer_version("0.2.0", "0.2.0-rc.1"));
    assert_eq!(SemVer::parse("not-a-version"), None);
    assert_eq!(SemVer::parse("01.2.3"), None);
    // Stages order dev < alpha < beta < rc < stable, unlike plain lexical SemVer.
    assert!(is_newer_version("0.2.0-dev.9", "0.2.0-alpha.1"));
    assert!(is_newer_version("0.2.0-alpha.3", "0.2.0-beta.1"));
    assert!(is_newer_version("0.2.0-beta.2", "0.2.0-rc.1"));
    assert!(!is_newer_version("0.2.0-alpha.1", "0.2.0-dev.5"));
}

fn release_list(tags: &[(&str, bool, bool)]) -> String {
    let items: Vec<String> = tags
            .iter()
            .map(|(tag, draft, pre)| {
                format!(
                    r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{pre},"html_url":"https://github.com/Swellshinider/SAIO/releases/tag/{tag}"}}"#
                )
            })
            .collect();
    format!("[{}]", items.join(","))
}

#[test]
fn channel_release_selection() {
    let list = release_list(&[
        ("v0.3.0-dev.1", false, true),
        ("v0.2.0-rc.1", false, true),
        ("v0.2.0-beta.2", false, true),
        ("v0.4.0", true, false),
        ("v0.1.0", false, false),
        ("not-a-tag", false, false),
    ]);
    // Stable sees only stable, never drafts.
    assert_eq!(
        pick_channel_release(&list, "0.1.0").unwrap().version,
        "0.1.0"
    );
    // Alpha sees beta/rc/stable but not dev.
    assert_eq!(
        pick_channel_release(&list, "0.2.0-alpha.1")
            .unwrap()
            .version,
        "0.2.0-rc.1"
    );
    // Dev sees everything.
    assert_eq!(
        pick_channel_release(&list, "0.2.0-dev.1").unwrap().version,
        "0.3.0-dev.1"
    );
    // A stable tag GitHub flags as pre-release stays off the stable channel.
    let flagged = release_list(&[("v0.2.0", false, true), ("v0.1.0", false, false)]);
    assert_eq!(
        pick_channel_release(&flagged, "0.1.0").unwrap().version,
        "0.1.0"
    );
    // Nothing on the channel fails closed.
    assert!(pick_channel_release("[]", "0.1.0").is_err());
    assert!(pick_channel_release(&release_list(&[("v0.2.0-rc.1", false, true)]), "0.1.0").is_err());
    assert!(pick_channel_release("{}", "0.1.0").is_err());
}

#[test]
fn url_allowlist_is_fail_closed() {
    assert!(is_allowed_update_url(RELEASES_URL));
    assert!(is_allowed_update_url(
        "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/SHA256SUMS.txt"
    ));
    assert!(is_allowed_update_url(
        "https://objects.githubusercontent.com/github-production-release-asset/123"
    ));
    assert!(is_allowed_update_url(
        "https://release-assets.githubusercontent.com/some-asset"
    ));

    // Reject HTTP, userinfo, custom ports, lookalike domains, and control characters.
    assert!(!is_allowed_update_url(
        "http://github.com/Swellshinider/SAIO"
    ));
    assert!(!is_allowed_update_url(
        "https://github.com.evil.example/foo"
    ));
    assert!(!is_allowed_update_url("https://user@github.com/foo"));
    assert!(!is_allowed_update_url("https://github.com:8443/foo"));
    assert!(!is_allowed_update_url("https://evil.example/release.exe"));
    assert!(!is_allowed_update_url("https://github.com/foo\r\nbar"));
}

#[test]
fn sha256sums_parsing_and_file_verification() {
    let dir = std::env::temp_dir().join(format!("saio-sha-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let file = dir.join("saio-0.2.0-x86_64-setup.exe");
    fs::write(&file, b"saio-binary-bytes").unwrap();

    let expected = hex_lower(&Sha256::digest(b"saio-binary-bytes"));
    let sums = format!(
        "# comment\n{expected}  saio-0.2.0-x86_64-setup.exe\n\
             0000000000000000000000000000000000000000000000000000000000000000 *other.zip\n"
    );
    assert_eq!(
        parse_sha256sums(&sums, "saio-0.2.0-x86_64-setup.exe"),
        Some(expected.clone())
    );
    assert_eq!(parse_sha256sums(&sums, "other.zip"), Some("0".repeat(64)));
    assert_eq!(parse_sha256sums(&sums, "missing.exe"), None);

    assert_eq!(verify_file_sha256(&file, &expected), Ok(expected));
    assert_eq!(
        verify_file_sha256(&file, &"f".repeat(64)),
        Err(UpdateError::new("update_checksum_mismatch"))
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn zip_extraction_accepts_valid_binary_and_rejects_traversal() {
    let dir = std::env::temp_dir().join(format!("saio-zip-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);

    // Valid archive
    let ok_zip = dir.join("ok.zip");
    {
        let f = File::create(&ok_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("saio-0.2.0/saio.exe", opts).unwrap();
        zw.write_all(b"MZ-fake-exe").unwrap();
        zw.finish().unwrap();
    }
    let dest = dir.join("out.exe");
    extract_zip_binary(&ok_zip, "saio.exe", &dest).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"MZ-fake-exe");

    // Malicious traversal archive
    let bad_zip = dir.join("bad.zip");
    {
        let f = File::create(&bad_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("../saio.exe", opts).unwrap();
        zw.write_all(b"evil").unwrap();
        zw.finish().unwrap();
    }
    let bad_dest = dir.join("bad-out.exe");
    assert!(extract_zip_binary(&bad_zip, "saio.exe", &bad_dest).is_err());
    assert!(!bad_dest.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tar_gz_extraction_accepts_valid_binary_and_rejects_symlink() {
    let dir = std::env::temp_dir().join(format!("saio-tgz-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);

    // Valid tar.gz
    let ok_tgz = dir.join("ok.tar.gz");
    {
        let f = File::create(&ok_tgz).unwrap();
        let gz = GzEncoder::new(f, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let payload = b"ELF-fake-bin";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "saio-0.2.0/saio", &payload[..])
            .unwrap();
        builder.finish().unwrap();
    }
    let dest = dir.join("saio");
    extract_tar_gz_binary(&ok_tgz, "saio", &dest).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"ELF-fake-bin");

    // Symlink-only archive must fail closed
    let sym_tgz = dir.join("sym.tar.gz");
    {
        let f = File::create(&sym_tgz).unwrap();
        let gz = GzEncoder::new(f, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        builder
            .append_link(&mut header, "saio", "/etc/passwd")
            .unwrap();
        builder.finish().unwrap();
    }
    let sym_dest = dir.join("saio-sym");
    assert!(extract_tar_gz_binary(&sym_tgz, "saio", &sym_dest).is_err());
    assert!(!sym_dest.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn platform_asset_selection_matches_install_kind() {
    let assets = vec![
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-setup.exe".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-setup.exe".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-pc-windows-msvc.zip".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-pc-windows-msvc.zip".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "SAIO-0.2.0-aarch64.dmg".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/SAIO-0.2.0-aarch64.dmg".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-aarch64-apple-darwin.tar.gz".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-aarch64-apple-darwin.tar.gz".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio_0.2.0_amd64.deb".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio_0.2.0_amd64.deb".into(),
                size: 10,
            },
            ReleaseAsset {
                name: "saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz".into(),
                download_url: "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz".into(),
                size: 10,
            },
        ];

    assert_eq!(
        select_asset_for_platform(&assets, "windows", "x86_64", &InstallKind::WindowsInnoSetup)
            .unwrap()
            .name,
        "saio-0.2.0-x86_64-setup.exe"
    );
    assert_eq!(
        select_asset_for_platform(&assets, "windows", "x86_64", &InstallKind::WindowsPortable)
            .unwrap()
            .name,
        "saio-0.2.0-x86_64-pc-windows-msvc.zip"
    );
    assert_eq!(
        select_asset_for_platform(
            &assets,
            "macos",
            "aarch64",
            &InstallKind::MacOsAppBundle {
                bundle_path: PathBuf::from("/Applications/SAIO.app")
            }
        )
        .unwrap()
        .name,
        "SAIO-0.2.0-aarch64.dmg"
    );
    assert_eq!(
        select_asset_for_platform(&assets, "macos", "aarch64", &InstallKind::MacOsBinary)
            .unwrap()
            .name,
        "saio-0.2.0-aarch64-apple-darwin.tar.gz"
    );
    assert_eq!(
        select_asset_for_platform(&assets, "linux", "x86_64", &InstallKind::LinuxSystemPackage)
            .unwrap()
            .name,
        "saio_0.2.0_amd64.deb"
    );
    assert_eq!(
        select_asset_for_platform(
            &assets,
            "linux",
            "x86_64",
            &InstallKind::LinuxPortableBinary
        )
        .unwrap()
        .name,
        "saio-0.2.0-x86_64-unknown-linux-gnu.tar.gz"
    );
}

#[test]
fn format_release_date_handles_all_locales() {
    assert_eq!(
        format_release_date("2026-12-04T15:30:00Z", Locale::English),
        "Dec 4, 2026"
    );
    assert_eq!(
        format_release_date("2026-12-04T15:30:00Z", Locale::PortugueseBrazil),
        "4 de dez. de 2026"
    );
    assert_eq!(
        format_release_date("2026-12-04T15:30:00Z", Locale::Spanish),
        "4 dic 2026"
    );
}

#[test]
fn github_release_json_sanitizes_and_filters_unsafe_urls() {
    let json = r###"{
            "tag_name": "v0.2.0",
            "published_at": "2026-12-09T10:00:00Z",
            "body": "## Release\u001b[31m Notes\n- Safe item",
            "html_url": "https://evil.example/phish",
            "assets": [
                {
                    "name": "saio-0.2.0-x86_64-setup.exe",
                    "browser_download_url": "https://github.com/Swellshinider/SAIO/releases/download/v0.2.0/saio-0.2.0-x86_64-setup.exe",
                    "size": 42
                },
                {
                    "name": "evil.exe",
                    "browser_download_url": "https://evil.example/evil.exe",
                    "size": 10
                }
            ]
        }"###;
    let info = pick_channel_release(&format!("[{json}]"), "0.1.0").unwrap();
    assert_eq!(info.version, "0.2.0");
    assert_eq!(
        info.release_url,
        "https://github.com/Swellshinider/SAIO/releases/tag/v0.2.0"
    );
    assert!(!info.notes_markdown.contains('\u{1b}'));
    assert_eq!(info.assets.len(), 1);
    assert_eq!(info.assets[0].name, "saio-0.2.0-x86_64-setup.exe");
}

#[test]
fn shell_quote_posix_handles_spaces_quotes_and_metacharacters() {
    assert_eq!(
        shell_quote_posix("/home/user/SAIO data/saio_0.2.0_amd64.deb"),
        "'/home/user/SAIO data/saio_0.2.0_amd64.deb'"
    );
    assert_eq!(
        shell_quote_posix("/tmp/it's $(evil);/saio.deb"),
        "'/tmp/it'\\''s $(evil);/saio.deb'"
    );
}

#[test]
fn portable_swap_replaces_binary_atomically_and_rejects_tampered_staged_file() {
    let dir = std::env::temp_dir().join(format!("saio-swap-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let current = dir.join("saio.exe");
    let staged = dir.join("staged-saio.exe");
    fs::write(&current, b"old-binary-v1").unwrap();
    fs::write(&staged, b"new-binary-v2").unwrap();
    let good_sha = sha256_file(&staged).unwrap();

    // Tampered staged binary is rejected before touching `current`.
    fs::write(&staged, b"tampered-bytes").unwrap();
    assert_eq!(
        swap_binary_atomically(&current, &staged, &good_sha),
        Err(UpdateError::new("update_checksum_mismatch"))
    );
    assert_eq!(fs::read(&current).unwrap(), b"old-binary-v1");
    assert!(!old_binary_path(&current).exists());

    // Valid staged binary replaces `current` atomically and keeps `.old` backup.
    fs::write(&staged, b"new-binary-v2").unwrap();
    swap_binary_atomically(&current, &staged, &good_sha).unwrap();
    assert_eq!(fs::read(&current).unwrap(), b"new-binary-v2");
    assert_eq!(
        fs::read(old_binary_path(&current)).unwrap(),
        b"old-binary-v1"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stage_verified_update_records_extracted_binary_sha_and_uses_injected_storage() {
    let dir = std::env::temp_dir().join(format!("saio-stage-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Build a valid portable zip containing `saio.exe`.
    let zip_buf = {
        let zip_path = dir.join("input.zip");
        let f = File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("saio-9.9.9/saio.exe", opts).unwrap();
        zw.write_all(b"extracted-binary-payload").unwrap();
        zw.finish().unwrap();
        fs::read(&zip_path).unwrap()
    };
    let expected_bin_sha = hex_lower(&Sha256::digest(b"extracted-binary-payload"));
    let archive_sha = hex_lower(&Sha256::digest(&zip_buf));
    assert_ne!(expected_bin_sha, archive_sha);

    let release = ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            commit_sha: None,
            published_at: "2026-12-09T00:00:00Z".into(),
            notes_markdown: String::new(),
            release_url: "https://github.com/Swellshinider/SAIO/releases/tag/v9.9.9".into(),
            assets: vec![
                ReleaseAsset {
                    name: "saio-9.9.9-x86_64-pc-windows-msvc.zip".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio-9.9.9-x86_64-pc-windows-msvc.zip".into(),
                    size: zip_buf.len() as u64,
                },
                ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
        };
    let mut backend = FakeUpdateBackend::with_available_release(release.clone(), zip_buf);
    backend.install_kind = InstallKind::WindowsPortable;

    let storage = UpdateStorage::in_dir(dir.join("isolated config"));
    let staged = stage_verified_update(&backend, &storage, &release, |_, _| {}, || {}).unwrap();
    assert_eq!(staged.apply_mode, ApplyMode::SwapBinaryAndRestart);
    assert_eq!(staged.sha256, expected_bin_sha);
    assert!(
        staged
            .artifact_path
            .starts_with(dir.join("isolated config"))
    );

    // Verify Linux `.deb` command hint quotes spaces in config path.
    let deb_release = ReleaseInfo {
            assets: vec![
                ReleaseAsset {
                    name: "saio_9.9.9_amd64.deb".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/saio_9.9.9_amd64.deb".into(),
                    size: 8,
                },
                ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    download_url: "https://github.com/Swellshinider/SAIO/releases/download/v9.9.9/SHA256SUMS.txt".into(),
                    size: 128,
                },
            ],
            ..release
        };
    let mut lin_backend =
        FakeUpdateBackend::with_available_release(deb_release.clone(), b"deb-data".to_vec());
    lin_backend.target_os = "linux";
    lin_backend.target_arch = "x86_64";
    lin_backend.install_kind = InstallKind::LinuxSystemPackage;
    let staged_deb =
        stage_verified_update(&lin_backend, &storage, &deb_release, |_, _| {}, || {}).unwrap();
    let ApplyMode::ManualInstall { command_hint } = staged_deb.apply_mode else {
        panic!("expected ManualInstall for Linux .deb");
    };
    assert!(command_hint.starts_with("sudo apt install '"));
    assert!(command_hint.ends_with("saio_9.9.9_amd64.deb'"));

    let _ = fs::remove_dir_all(&dir);
}
