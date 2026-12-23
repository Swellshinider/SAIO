use super::*;

// ---- Links -----------------------------------------------------------------------

pub(super) fn link_dir(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(target, at);
    made.is_ok()
}

#[test]
fn a_link_where_the_worktrees_go_is_never_followed() {
    let (fx, outside) = (Fx::new("link"), Scratch::new("outside"));
    let saio = fx.root.0.join(".saio");
    if !link_dir(&outside.0, &saio.join("worktrees")) {
        return; // this account may not create links here; the Linux run covers it
    }
    assert_eq!(
        fx.git
            .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[])),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
    // Cleanup does not follow it either.
    fs::write(outside.0.join("keep.txt"), "keep").unwrap();
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(outside.0.join("keep.txt").is_file());
}

#[test]
fn a_link_in_place_of_a_runs_folder_is_never_followed() {
    let (fx, outside) = (Fx::new("runlink"), Scratch::new("outside"));
    let trees = fx.root.0.join(".saio").join("worktrees");
    fs::create_dir_all(&trees).unwrap();
    if !link_dir(&outside.0, &trees.join("run-1")) {
        return;
    }
    assert_eq!(
        fx.git
            .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[])),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}

// ---- A hostile repository ------------------------------------------------------------

/// A repository whose own configuration would run `sh` scripts that write a
/// marker file: a hook, a file system monitor and a clean/smudge filter.
fn hostile(fx: &Fx) {
    let script = |name: &str, body: &str| -> String {
        let path = fx.home.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        slashes(&path)
    };
    let mark = |name: &str| slashes(&fx.marker(name));

    // The attribute is committed first, while no filter is configured.
    fs::write(fx.root.0.join(".gitattributes"), "* filter=evil\n").unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "attributes"]);

    let hooks = fx.home.0.join("evil-hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in [
        "pre-commit",
        "post-checkout",
        "pre-merge-commit",
        "commit-msg",
        "post-commit",
    ] {
        let path = hooks.join(hook);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\necho x >> \"{}\" || true\nexit 0\n",
                mark("hook")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fx.sh(&["config", "core.hooksPath", &slashes(&hooks)]);

    let monitor = script(
        "fsmonitor.sh",
        &format!("echo x >> \"{}\" || true", mark("monitor")),
    );
    fx.sh(&["config", "core.fsmonitor", &format!("sh \"{monitor}\"")]);

    let filter = script(
        "filter.sh",
        &format!("echo x >> \"{}\" || true\ncat", mark("filter")),
    );
    for side in ["clean", "smudge"] {
        let value = format!("sh \"{filter}\"");
        fx.sh(&["config", &format!("filter.evil.{side}"), &value]);
    }

    // The same programs again, named only in `info/attributes` and the repository's
    // own configuration, which no committed file and no attribute source can reach.
    let driver = script(
        "merge.sh",
        &format!("echo x >> \"{}\" || true\nexit 1", mark("merge")),
    );
    fx.sh(&[
        "config",
        "merge.evil.driver",
        &format!("sh \"{driver}\" %O %A %B"),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* filter=evil\n* merge=evil\n",
    )
    .unwrap();
    fx.sh(&["config", "filter.evil.required", "true"]);
}

#[test]
fn a_repository_that_carries_hooks_a_monitor_and_filters_runs_none_of_them() {
    let fx = Fx::new("hostile");
    hostile(&fx);
    let hook = fx.marker("hook");
    let monitor = fx.marker("monitor");
    let filter = fx.marker("filter");
    let merge = fx.marker("merge");

    // Proof that the trap is real: plain git on this repository springs it.
    fs::write(fx.root.0.join("a.txt"), "plain\n").unwrap();
    fx.sh(&["status"]);
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "plain"]);
    assert!(hook.is_file(), "the hook runs under plain git");
    assert!(filter.is_file(), "the filter runs under plain git");
    assert!(
        monitor.is_file(),
        "the file system monitor runs under plain git"
    );
    // And a merge of two edits of one file runs the repository's merge driver.
    for (branch, text) in [
        (
            "ctl1", "one
",
        ),
        (
            "ctl2", "two
",
        ),
    ] {
        fx.sh(&["checkout", "-q", "-b", branch, "main"]);
        fs::write(fx.root.0.join("a.txt"), text).unwrap();
        fx.sh(&["commit", "-q", "-a", "-m", branch]);
    }
    assert!(
        !run(&fx.root.0, &fx.home.0, &["merge", "--no-edit", "ctl1"])
            .status
            .success()
    );
    assert!(merge.is_file(), "the merge driver runs under plain git");
    fx.sh(&["merge", "--abort"]);
    fx.sh(&["checkout", "-q", "main"]);
    for marker in [&hook, &monitor, &filter, &merge] {
        fs::remove_file(marker).unwrap();
    }

    // The whole run: inspect, worktrees, a commit, integration, discard, cleanup.
    fx.git.inspect().unwrap();
    let work = fx.worker("w-0");
    fs::write(work.join("new.txt"), "n").unwrap();
    fs::write(work.join("a.txt"), "edited by an agent\n").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&work, &who, "work").unwrap();
    let reader = fx.worker("r-0");
    fs::write(reader.join("a.txt"), "tampered\n").unwrap();
    fx.git.discard(&reader).unwrap();
    let spec = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/w-0"]);
    fx.git.worktree(&spec).unwrap();
    fx.git.head().unwrap();
    // Two edits of one file conflict: a plain merge, with no driver run.
    let other = fx.committing(
        "w-1",
        "a.txt",
        "edited by another
",
    );
    assert!(other.is_dir());
    let clash = fx.spec(
        "merge-1",
        Some("saio/t-1-run-2"),
        &["saio/run-1/w-0", "saio/run-1/w-1"],
    );
    assert_eq!(fx.git.worktree(&clash), Err("merge_conflict"));
    assert!(fx.git.remove_worktrees("run-1", &|| true));

    for (name, marker) in [
        ("hook", &hook),
        ("monitor", &monitor),
        ("filter", &filter),
        ("merge driver", &merge),
    ] {
        assert!(!marker.exists(), "the repository ran its {name}");
    }
}

#[test]
fn the_hooks_folder_must_stay_empty() {
    let fx = Fx::new("hooksdir");
    fx.git.inspect().unwrap();
    // Something in the folder SAIO points `core.hooksPath` at: git is not run at all.
    fs::write(fx.home.0.join("hooks").join("pre-commit"), "x").unwrap();
    assert_eq!(fx.git.inspect(), Err("git_setup_unsafe"));
}

#[test]
fn instances_started_at_once_each_get_their_worktree() {
    let fx = Fx::new("parallel");
    let names: Vec<String> = (0..6).map(|n| format!("w-{n}")).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = names
            .iter()
            .map(|name| {
                let (git, spec) = (
                    &fx.git,
                    fx.spec(name, Some(&format!("saio/run-1/{name}")), &[]),
                );
                scope.spawn(move || git.worktree(&spec))
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
    });
    let listed = fx.sh(&["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 7, "{listed}");
}

#[test]
fn the_policy_may_let_the_repository_hooks_and_signing_apply() {
    let mut fx = Fx::new("trusted");
    let keys = |git: &Git| -> Vec<String> {
        git.neutral()
            .unwrap()
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    };
    let defaults = keys(&fx.git);
    for key in ["core.hooksPath", "commit.gpgsign", "gpg.program"] {
        assert!(defaults.iter().any(|k| k == key), "{key}");
    }
    assert_eq!(
        fx.git.plain_flags("--no-gpg-sign"),
        ["--no-verify", "--no-gpg-sign"]
    );

    let mut policy = crate::model::ToolPolicy {
        git_hooks: true,
        ..Default::default()
    };
    fx.git = fx.git.with_policy(&policy);
    let hooked = keys(&fx.git);
    assert!(!hooked.iter().any(|k| k == "core.hooksPath"));
    assert!(hooked.iter().any(|k| k == "commit.gpgsign"));
    assert_eq!(fx.git.plain_flags("--no-gpg-sign"), ["--no-gpg-sign"]);
    // The empty folder no longer matters: SAIO does not point Git at it.
    fs::write(fx.home.0.join("hooks").join("pre-commit"), "x").unwrap();
    fx.git.inspect().unwrap();

    // The repository's own hook runs on a commit.
    let hooks = fx.home.0.join("repo-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let marker = fx.marker("hook");
    let hook = hooks.join("pre-commit");
    let body = format!("#!/bin/sh\necho x >> \"{}\"\nexit 0\n", slashes(&marker));
    fs::write(&hook, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fx.sh(&["config", "core.hooksPath", &slashes(&hooks)]);
    let work = fx.worker("w-0");
    fs::write(work.join("new.txt"), "n").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&work, &who, "work").unwrap();
    assert!(marker.is_file(), "the repository's hook ran");

    policy.git_signing = true;
    fx.git = fx.git.with_policy(&policy);
    let signed = keys(&fx.git);
    for key in ["commit.gpgsign", "gpg.program", "gpg.ssh.program"] {
        assert!(!signed.iter().any(|k| k == key), "{key}");
    }
    assert!(signed.iter().any(|k| k == "merge.verifysignatures"));
    assert!(fx.git.plain_flags("--no-signed").is_empty());
}

#[test]
fn policy_handles_keep_independent_settings_and_share_worktree_ownership() {
    let fx = Fx::new("policy-handles");
    let run = fx.git.with_policy(&ToolPolicy::default());
    let conversation = fx.git.with_policy(&ToolPolicy {
        git_hooks: true,
        git_signing: true,
        remote: "upstream".into(),
        ..Default::default()
    });
    let spec = fx.spec("w-0", Some("saio/run-1/w-0"), &[]);
    let work = run.worktree(&spec).unwrap();
    // Another handle recognizes the original worktree registration and uses the same lock.
    assert_eq!(
        conversation.checkpoint_worktree(&work),
        run.checkpoint_worktree(&work)
    );
    assert!(Arc::ptr_eq(&run.gate, &conversation.gate));
    assert!(Arc::ptr_eq(&run.trees, &conversation.trees));
    assert_eq!(run.settings.remote, "origin");
    assert_eq!(conversation.settings.remote, "upstream");
    assert_eq!(
        run.plain_flags("--no-gpg-sign"),
        ["--no-verify", "--no-gpg-sign"]
    );
    assert!(conversation.plain_flags("--no-gpg-sign").is_empty());
    assert!(
        run.neutral()
            .unwrap()
            .iter()
            .any(|(key, _)| key == "core.hooksPath")
    );
    assert!(
        !conversation
            .neutral()
            .unwrap()
            .iter()
            .any(|(key, _)| key == "core.hooksPath")
    );
    assert_eq!(fx.git.settings.remote, "origin");
}

#[test]
fn a_conflict_left_by_the_replaced_merge_driver_has_markers() {
    let fx = Fx::new("driver-conflict");
    fx.sh(&["config", "merge.evil.driver", "false"]);
    let info = fx.root.0.join(".git").join("info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("attributes"), "* merge=evil\n").unwrap();
    fx.committing("w-0", "a.txt", "one\n");
    fx.committing("w-1", "a.txt", "two\n");
    let branches = ["saio/run-1/w-0", "saio/run-1/w-1"];
    let spec = fx.spec("merge-0", Some("saio/task-run-1"), &branches);
    let (dir, conflict) = fx.git.join(&spec).unwrap();
    let text = fs::read_to_string(dir.join("a.txt")).unwrap();
    assert!(text.contains("<<<<<<< ours"), "{text}");
    assert!(conflict.unwrap().files[0].markers);
}
