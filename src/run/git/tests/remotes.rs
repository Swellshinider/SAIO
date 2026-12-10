use super::*;
use crate::run::git::config::github_repository;

#[test]
fn github_selectors_use_the_remote_repository_without_credentials() {
    for (url, expected) in [
        ("https://github.com/owner/repo.git", "github.com/owner/repo"),
        (
            "https://user:password@github.com/owner/repo",
            "github.com/owner/repo",
        ),
        ("git@github.com:owner/repo.git", "github.com/owner/repo"),
        (
            "ssh://git@code.example.com/Owner/a_repo.git",
            "code.example.com/Owner/a_repo",
        ),
        (
            "ssh://git@code.example.com:2222/owner/repo.git",
            "code.example.com/owner/repo",
        ),
        (
            "https://code.example.com:8443/owner/repo.git/",
            "code.example.com:8443/owner/repo",
        ),
        (
            "http://code.example.com/owner/.github",
            "code.example.com/owner/.github",
        ),
    ] {
        assert_eq!(github_repository(url).as_deref(), Some(expected));
    }
    for url in [
        "",
        "origin",
        "/tmp/repo",
        "C:/repo",
        "file:///tmp/repo",
        "ext::program",
        "https://github.com/owner",
        "https://github.com//repo",
        "https://github.com/owner/repo/extra",
        "https://github.com/owner/repo?token=x",
        "https://github.com/owner/repo#branch",
        "https://github.com/../repo",
        "https:///owner/repo",
        "https://-host/owner/repo",
        "https://host:invalid/owner/repo",
        "https://host:0/owner/repo",
        "https://host:65536/owner/repo",
        "ssh://git@host/owner/repo\n",
        "git@user@host:owner/repo",
        "https://user@other@host/owner/repo",
    ] {
        assert_eq!(github_repository(url), None);
    }
}

/// Records selectors and arguments without starting Git, a client, or a network request.
const FAKE_GH: &str = r#"
use std::io::{Read, Write};
fn main() {
    let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let repo = std::env::var("GH_REPO").unwrap_or_default();
    let host = std::env::var("GH_HOST").unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.txt")).unwrap();
    writeln!(log, "{repo}\t{host}\t{}", args.join(" ")).unwrap();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    if args.first().is_some_and(|arg| arg == "api") {
        println!("{{\"merged\":true}}");
    } else if args.get(1).is_some_and(|arg| arg == "view") {
        println!("{{\"number\":4,\"url\":\"https://{repo}/pull/4\"}}");
    } else if args.get(1).is_some_and(|arg| arg == "list") {
        println!("[]");
    }
}
"#;

fn fake_gh() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        FAKE_GH.hash(&mut hash);
        let beside = std::env::current_exe().unwrap();
        let dir = beside
            .parent()
            .unwrap()
            .join(format!("saio-fake-gh-{:x}", hash.finish()));
        let name = if cfg!(windows) { "gh.exe" } else { "gh" };
        let exe = dir.join(name);
        if !exe.is_file() {
            fs::create_dir_all(&dir).unwrap();
            let source = dir.join(format!("gh-{}.rs", std::process::id()));
            let partial = dir.join(format!("partial-{}-{name}", std::process::id()));
            fs::write(&source, FAKE_GH).unwrap();
            let cargo = std::env::var_os("CARGO").map(PathBuf::from);
            let rustc = cargo.map_or_else(|| "rustc".into(), |path| path.with_file_name("rustc"));
            let built = Command::new(rustc)
                .args(["--edition", "2021", "-o"])
                .arg(&partial)
                .arg(&source)
                .output()
                .expect("rustc runs");
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let _ = fs::rename(&partial, &exe);
            let _ = fs::remove_file(&source);
            let _ = fs::remove_file(&partial);
            assert!(exe.is_file());
        }
        exe
    })
}

#[test]
fn all_pr_calls_follow_the_selected_remotes_effective_push_url() {
    let mut fx = Fx::new("gh-routing");
    let bin = Scratch::new("gh-routing-bin");
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let program = bin.0.join(name);
    if fs::hard_link(fake_gh(), &program).is_err() {
        fs::copy(fake_gh(), &program).unwrap();
    }
    let mut paths = vec![bin.0.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    fx.git = fx.git.with_path(std::env::join_paths(paths).unwrap());
    fx.sh(&[
        "remote",
        "add",
        "origin",
        "https://github.com/original/project.git",
    ]);
    fx.sh(&[
        "remote",
        "add",
        "selected",
        "https://github.com/fetch/project.git",
    ]);
    fx.sh(&[
        "config",
        "remote.selected.pushurl",
        "ssh://git@code.example.com:2222/team/target.git",
    ]);
    let policy = ToolPolicy {
        remote: "selected".into(),
        ..Default::default()
    };
    let git = fx.git.with_policy(&policy);
    let branch = "saio/run-1/w-0";
    fx.worker("w-0");
    assert_eq!(git.pull_request_exists(branch), Ok(false));
    git.open_pull_request(branch, "main", "Title", "Body")
        .unwrap();
    assert_eq!(git.pull_request_merged(branch), Ok(false));
    git.merge_pull_request(branch, MergeMethod::Squash).unwrap();
    let log = fs::read_to_string(bin.0.join("calls.txt")).unwrap();
    assert_eq!(log.lines().count(), 5);
    for line in log.lines() {
        assert!(line.starts_with("code.example.com/team/target\tcode.example.com\t"));
    }
    assert!(log.contains("api --hostname code.example.com"));

    let before = log;
    for url in ["file:///tmp/repo", "https://host/owner", "ext::program"] {
        fx.sh(&["config", "remote.selected.pushurl", url]);
        assert_eq!(git.pull_request_exists(branch), Err("pr_failed"));
    }
    let missing = fx.git.with_policy(&ToolPolicy {
        remote: "missing".into(),
        ..Default::default()
    });
    assert_eq!(missing.pull_request_exists(branch), Err("pr_failed"));
    assert_eq!(fs::read_to_string(bin.0.join("calls.txt")).unwrap(), before);
}
