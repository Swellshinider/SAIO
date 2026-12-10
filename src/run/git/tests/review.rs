use super::*;

// ---- Review findings ---------------------------------------------------------------

/// A `sh` script in the home folder, made executable. Returns its path with forward slashes.
fn write_script(fx: &Fx, name: &str, body: &str) -> String {
    let path = fx.home.0.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    slashes(&path)
}

/// A script that records that it ran, then does `then`.
pub(super) fn tripwire(fx: &Fx, name: &str, then: &str) -> (String, PathBuf) {
    let marker = fx.marker(&format!("{name}.marker"));
    let body = format!("echo x >> \"{}\" || true\n{then}", slashes(&marker));
    (write_script(fx, name, &body), marker)
}

/// Writes a commit object by hand, so it can carry a header Git would not make.
fn hash_commit(fx: &Fx, body: &str) -> String {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .current_dir(&fx.root.0)
        .env("GIT_CONFIG_GLOBAL", fx.home.0.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn remote_settings_in_the_repository_run_no_program_on_a_lookup_or_a_push() {
    let fx = Fx::new("remotecfg");
    let remote = with_remote(&fx);
    fx.committing("w-0", "w.txt", "w");
    fx.sh(&["branch", "saio/t-1-run-1", "saio/run-1/w-0"]);
    let (upload, uploaded) = tripwire(&fx, "upload", "exec git-upload-pack \"$@\"");
    let (receive, received) = tripwire(&fx, "receive", "exec git-receive-pack \"$@\"");
    fx.sh(&[
        "config",
        "remote.origin.uploadpack",
        &format!("sh \"{upload}\""),
    ]);
    fx.sh(&[
        "config",
        "remote.origin.receivepack",
        &format!("sh \"{receive}\""),
    ]);

    // Plain git runs them: that is the trap.
    run(&fx.root.0, &fx.home.0, &["ls-remote", "origin"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["push", "origin", "HEAD:refs/heads/control"],
    );
    assert!(uploaded.is_file(), "uploadpack runs under plain git");
    assert!(received.is_file(), "receivepack runs under plain git");
    fs::remove_file(&uploaded).unwrap();
    fs::remove_file(&received).unwrap();

    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
    fx.git.push("saio/t-1-run-1", false).unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
    assert_eq!(
        fx.sh_in(&remote.0, &["rev-parse", "refs/heads/saio/t-1-run-1"]),
        fx.sh(&["rev-parse", "refs/heads/saio/t-1-run-1"])
    );
    assert!(!uploaded.exists(), "the repository ran its uploadpack");
    assert!(!received.exists(), "the repository ran its receivepack");
}

#[test]
fn a_linked_run_folder_is_never_followed_when_worktrees_are_removed() {
    let (fx, outside) = (Fx::new("runlinkclean"), Scratch::new("precious"));
    let trees = fx.root.0.join(".saio").join("worktrees");
    fs::create_dir_all(&trees).unwrap();
    fs::create_dir_all(outside.0.join("keep-me")).unwrap();
    fs::write(outside.0.join("keep-me").join("precious.txt"), "keep").unwrap();
    fs::write(outside.0.join("precious.txt"), "keep").unwrap();
    if !link_dir(&outside.0, &trees.join("run-9")) {
        return; // this account may not create links here; the Linux run covers it
    }
    assert!(fx.git.remove_worktrees("run-9", &|| true));
    assert!(outside.0.join("precious.txt").is_file());
    assert!(outside.0.join("keep-me").join("precious.txt").is_file());
}

#[test]
fn a_link_inside_a_worktree_is_never_followed_when_it_is_removed() {
    let (fx, outside) = (Fx::new("innerlink"), Scratch::new("precious"));
    fs::write(outside.0.join("precious.txt"), "keep").unwrap();
    let work = fx.worker("w-0");
    if !link_dir(&outside.0, &work.join("escape")) {
        return;
    }
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(!work.exists());
    assert!(outside.0.join("precious.txt").is_file());
}

#[test]
fn a_worktree_whose_git_file_was_redirected_is_refused_and_the_project_branch_stays() {
    let fx = Fx::new("redirect");
    let before = fx.head();
    let work = fx.worker("w-0");
    fs::write(work.join("agent.txt"), "x").unwrap();
    // The agent points the worktree at the project's own repository.
    fs::write(
        work.join(".git"),
        format!("gitdir: {}\n", slashes(&fx.root.0.join(".git"))),
    )
    .unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.git.discard(&work), Err("worktree_failed"));
    assert_eq!(fx.head(), before);
    assert_eq!(fx.sh(&["rev-parse", "main"]), before);
    assert!(!fx.root.0.join("agent.txt").exists());
    assert_eq!(fx.sh(&["status", "--porcelain"]), "");

    // Removing the file is just as much a change.
    fs::remove_file(work.join(".git")).unwrap();
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.sh(&["rev-parse", "main"]), before);
}

#[test]
fn a_worktree_moved_to_another_branch_is_refused_and_that_branch_stays() {
    let fx = Fx::new("switched");
    fx.sh(&["branch", "elsewhere"]);
    let elsewhere = fx.sh(&["rev-parse", "elsewhere"]);
    let work = fx.worker("w-0");
    fx.sh_in(&work, &["checkout", "-q", "elsewhere"]);
    fs::write(work.join("agent.txt"), "x").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    assert_eq!(fx.git.commit(&work, &who, "work"), Err("worktree_failed"));
    assert_eq!(fx.sh(&["rev-parse", "elsewhere"]), elsewhere);
}

/// Twenty lines, committed on `main`, so two workers can edit different places.
fn lines_file(fx: &Fx) {
    let text: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    fs::write(fx.root.0.join("lines.txt"), text).unwrap();
    fx.sh(&["add", "-A"]);
    fx.sh(&["commit", "-q", "-m", "lines"]);
}

fn edit_line(dir: &Path, n: usize, text: &str) {
    let path = dir.join("lines.txt");
    let old = fs::read_to_string(&path).unwrap();
    let new: Vec<String> = old
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i + 1 == n {
                text.to_owned()
            } else {
                l.to_owned()
            }
        })
        .collect();
    fs::write(path, new.join("\n") + "\n").unwrap();
}

#[test]
fn two_workers_editing_different_places_merge_cleanly_where_a_merge_driver_is_defined() {
    let fx = Fx::new("cleanmerge");
    lines_file(&fx);
    let (driver, ran) = tripwire(&fx, "driver", "exit 1");
    fx.sh(&[
        "config",
        "merge.evil.driver",
        &format!("sh \"{driver}\" %O %A %B"),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* merge=evil\n",
    )
    .unwrap();
    let one = fx.worker("one-0");
    edit_line(&one, 2, "two, by one");
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&one, &who, "one").unwrap();
    let two = fx.worker("two-0");
    edit_line(&two, 18, "eighteen, by two");
    fx.git.commit(&two, &who, "two").unwrap();

    let spec = fx.spec(
        "merge-0",
        Some("saio/t-1-run-1"),
        &["saio/run-1/one-0", "saio/run-1/two-0"],
    );
    let merged = fx
        .git
        .worktree(&spec)
        .expect("a clean merge is not a conflict");
    let text = fs::read_to_string(merged.join("lines.txt")).unwrap();
    assert!(text.contains("two, by one") && text.contains("eighteen, by two"));
    assert!(!ran.exists(), "the repository ran its merge driver");

    // Plain git does run it, so the trap was real.
    fx.sh(&["checkout", "-q", "-b", "control", "saio/run-1/one-0"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["merge", "--no-edit", "saio/run-1/two-0"],
    );
    assert!(ran.is_file(), "the merge driver runs under plain git");
    fx.sh(&["merge", "--abort"]);
}

#[test]
fn a_second_integration_rebuilds_the_run_branch_while_the_first_worktree_exists() {
    let fx = Fx::new("twointegrations");
    fx.committing("one-0", "one.txt", "1");
    fx.committing("two-0", "two.txt", "2");
    let first = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/one-0"]);
    let first_dir = fx.git.worktree(&first).unwrap();
    let second = fx.spec(
        "merge-1",
        Some("saio/t-1-run-1"),
        &["saio/run-1/one-0", "saio/run-1/two-0"],
    );
    let second_dir = fx.git.worktree(&second).expect("the branch is rebuilt");
    assert!(second_dir.join("two.txt").is_file());
    assert!(
        !first_dir.exists(),
        "the first integration's tree was replaced"
    );
    assert_eq!(
        fx.sh(&["log", "--merges", "--format=%s", "saio/t-1-run-1"])
            .lines()
            .count(),
        2
    );
    // The project's own branch is never the one that gets replaced.
    assert_eq!(fx.sh(&["branch", "--show-current"]), "main");
    let held = fx.spec("grab", Some("main"), &[]);
    assert_eq!(fx.git.worktree(&held), Err("worktree_failed"));
}

#[test]
fn a_forged_signature_header_runs_no_gpg_program() {
    let fx = Fx::new("forged");
    let (gpg, ran) = tripwire(&fx, "gpg", "exit 1");
    fx.sh(&["config", "gpg.program", &gpg]);
    fx.sh(&["config", "merge.verifySignatures", "true"]);
    let tree = fx.sh(&["rev-parse", "HEAD^{tree}"]);
    let parent = fx.head();
    let forged = hash_commit(
        &fx,
        &format!(
            "tree {tree}\nparent {parent}\nauthor A <a@example.invalid> 0 +0000\n\
             committer A <a@example.invalid> 0 +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nforged\n"
        ),
    );
    fx.sh(&["branch", "saio/run-1/forged-0", &forged]);

    // Plain git calls the gpg program to check it: that is the trap.
    fx.sh(&["checkout", "-q", "-b", "control", "main"]);
    run(
        &fx.root.0,
        &fx.home.0,
        &["merge", "--no-ff", "--no-edit", "saio/run-1/forged-0"],
    );
    assert!(ran.is_file(), "gpg.program runs under plain git");
    fs::remove_file(&ran).unwrap();
    run(&fx.root.0, &fx.home.0, &["merge", "--abort"]);
    fx.sh(&["checkout", "-q", "main"]);

    let spec = fx.spec("merge-0", Some("saio/t-1-run-1"), &["saio/run-1/forged-0"]);
    fx.git.worktree(&spec).unwrap();
    assert!(!ran.exists(), "the repository ran its gpg program");
}

#[test]
fn a_filter_in_the_worktree_configuration_is_not_run_either() {
    let fx = Fx::new("worktreecfg");
    fx.sh(&["config", "core.repositoryformatversion", "1"]);
    fx.sh(&["config", "extensions.worktreeConfig", "true"]);
    let (filter, ran) = tripwire(&fx, "wfilter", "cat");
    fx.sh(&[
        "config",
        "--worktree",
        "filter.wev.clean",
        &format!("sh \"{filter}\""),
    ]);
    fs::write(
        fx.root.0.join(".git").join("info").join("attributes"),
        "* filter=wev\n",
    )
    .unwrap();

    fs::write(fx.root.0.join("a.txt"), "plain\n").unwrap();
    fx.sh(&["add", "-A"]);
    assert!(ran.is_file(), "the filter runs under plain git");
    fx.sh(&["reset", "-q"]);
    fs::remove_file(&ran).unwrap();

    assert!(fx.git.inspect().unwrap().dirty);
    let work = fx.worker("w-0");
    fs::write(work.join("new.txt"), "n").unwrap();
    let who = Author {
        name: "W".into(),
        email: "w@saio.invalid".into(),
    };
    fx.git.commit(&work, &who, "work").unwrap();
    assert!(!ran.exists(), "the repository ran its worktree filter");
}

#[test]
fn a_remote_branch_is_found_by_its_exact_name_only() {
    let fx = Fx::new("exactref");
    let remote = with_remote(&fx);
    fx.committing("w-0", "w.txt", "w");
    fx.sh(&["branch", "saio/t-1-run-1", "saio/run-1/w-0"]);
    // Another branch whose name merely ends the same way, on the same commit.
    fx.sh(&[
        "push",
        "origin",
        "saio/t-1-run-1:refs/heads/mirror/refs/heads/saio/t-1-run-1",
    ]);
    assert_eq!(
        fx.sh_in(&remote.0, &["branch", "--list", "mirror/*"])
            .lines()
            .count(),
        1
    );
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(false));
    fx.git.push("saio/t-1-run-1", false).unwrap();
    assert_eq!(fx.git.remote_has("saio/t-1-run-1"), Ok(true));
}

#[test]
fn the_operators_own_configuration_still_applies_url_scoped_helpers_included() {
    let fx = Fx::new("trusted");
    fs::write(
        fx.home.0.join("gitconfig"),
        "[credential]\n\thelper = store --file=/nowhere\n\
         [credential \"https://example.invalid\"]\n\thelper = \"!f() { echo username=ok; }; f\"\n\
         [core]\n\tsshCommand = ssh -i /key\n",
    )
    .unwrap();
    let trusted = fx.git.trusted();
    assert_eq!(
        trusted.helpers,
        [
            (
                "credential.helper".to_owned(),
                "store --file=/nowhere".to_owned()
            ),
            (
                "credential.https://example.invalid.helper".to_owned(),
                "!f() { echo username=ok; }; f".to_owned()
            ),
        ]
    );
    assert_eq!(trusted.ssh.as_deref(), Some("ssh -i /key"));
}

#[test]
fn the_operators_url_scoped_helper_answers_and_none_of_the_repositorys_helpers_run() {
    let fx = Fx::new("helpers");
    fs::write(
        fx.home.0.join("gitconfig"),
        "[credential \"https://example.invalid\"]\n\
         \thelper = \"!f() { echo username=ok; echo password=okpw; }; f\"\n",
    )
    .unwrap();
    let marker = fx.marker("helper.marker");
    let evil = format!(
        "!f() {{ echo x >> \"{}\"; echo username=evil; }}; f",
        slashes(&marker)
    );
    fx.sh(&["config", "credential.https://example.invalid.helper", &evil]);
    fx.sh(&["config", "credential.helper", &evil]);
    let ask = Opts {
        network: true,
        input: Some("protocol=https\nhost=example.invalid\n\n"),
        ..Opts::default()
    };

    // Plain git, without the operator's own helper to answer first, asks the repository's: the trap.
    fs::write(fx.home.0.join("empty-config"), "").unwrap();
    let mut plain = Command::new("git")
        .args(["credential", "fill"])
        .current_dir(&fx.root.0)
        .env("GIT_CONFIG_GLOBAL", fx.home.0.join("empty-config"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    plain
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=example.invalid\n\n")
        .unwrap();
    plain.wait_with_output().unwrap();
    assert!(
        marker.is_file(),
        "the repository's helper runs under plain git"
    );
    fs::remove_file(&marker).unwrap();

    let done = fx
        .git
        .try_git(&fx.root.0, &["credential", "fill"], ask)
        .map_err(|why| why.code())
        .unwrap();
    assert!(
        done.stdout.contains("username=ok"),
        "code {:?} out {:?}",
        done.code,
        done.stdout
    );
    assert!(done.stdout.contains("password=okpw"), "{}", done.stdout);
    assert!(!marker.exists(), "the repository's helper ran");
}

#[test]
fn children_get_a_path_without_relative_or_project_entries() {
    let (fx, outside) = (Fx::new("pathclean"), Scratch::new("pathout"));
    let root = &fx.root.0;
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(outside.0.join("bin")).unwrap();
    let mut entries = vec![
        root.join("bin"),
        root.join("sub").join("..").join("bin"),
        PathBuf::from("bin"),
        PathBuf::from("."),
        outside.0.join("bin"),
    ];
    if cfg!(windows) {
        let upper = root.to_string_lossy().to_uppercase();
        entries.push(PathBuf::from(&upper).join("bin"));
        entries.push(PathBuf::from(format!(r"\\?\{}", root.to_string_lossy())).join("bin"));
    }
    if link_dir(&root.join("bin"), &outside.0.join("lnk")) {
        entries.push(outside.0.join("lnk"));
    }
    let joined = std::env::join_paths(&entries).unwrap();
    assert_eq!(fx.git.safe_dirs(&joined), vec![outside.0.join("bin")]);
    // A program in any of those is not found either.
    program(&root.join("bin"), "gh");
    let probe = Git::with_hooks(root, fx.home.0.join("hooks")).with_path(joined);
    assert!(!probe.gh_available());
}

#[test]
fn what_went_wrong_is_told_apart_a_missing_git_a_setup_problem_a_timeout_and_a_failure() {
    let fx = Fx::new("whys");
    let stop = Opts {
        timeout: Some(Duration::from_millis(300)),
        ..Opts::default()
    };
    // An alias that sleeps for a minute is stopped at the deadline, well before that, even
    // when the machine is too busy to be quick about it.
    let nap = ["-c", "alias.nap=!sleep 60", "nap"];
    let started = Instant::now();
    let slow = fx.git.try_git(&fx.root.0, &nap, stop);
    assert!(started.elapsed() < Duration::from_secs(40));
    assert_eq!(slow.err(), Some(Why::Timeout));
    assert_eq!(Why::Timeout.code(), "git_timeout");

    // Something in the hooks folder is a setup problem, not a missing git.
    fs::write(fx.home.0.join("hooks").join("pre-commit"), "x").unwrap();
    assert_eq!(fx.git.inspect(), Err("git_setup_unsafe"));
    fs::remove_file(fx.home.0.join("hooks").join("pre-commit")).unwrap();

    // A program that is found and cannot start is a failure.
    let (broken, dirs) = (Scratch::new("broken"), Scratch::new("brokenroot"));
    program(&broken.0, "git");
    let path = std::env::join_paths([broken.0.clone()]).unwrap();
    let unlucky = Git::with_hooks(&dirs.0, fx.home.0.join("hooks")).with_path(path);
    assert_eq!(unlucky.inspect(), Err("git_failed"));
}

#[test]
fn a_repository_with_more_settings_than_can_be_checked_is_refused() {
    let fx = Fx::new("manykeys");
    let mut lines = String::new();
    for n in 0..4000 {
        lines.push_str(&format!(
            "[filter \"padding-{n}-xxxxxxxxxxxxxxxxxxxxxxxx\"]\n\tclean = cat\n"
        ));
    }
    let mut config = fs::read_to_string(fx.root.0.join(".git").join("config")).unwrap();
    config.push_str(&lines);
    fs::write(fx.root.0.join(".git").join("config"), config).unwrap();
    assert_eq!(fx.git.inspect().map(|_| ()), Err("git_setup_unsafe"));
    let work = fx
        .git
        .worktree(&fx.spec("a-0", Some("saio/run-1/a-0"), &[]));
    assert_eq!(work, Err("worktree_failed"));
}

#[test]
fn the_remote_is_named_by_its_url_and_a_transport_helper_url_is_refused() {
    let fx = Fx::new("remoteurl");
    let remote = with_remote(&fx);
    assert_eq!(
        fx.git.remote_url(false, "remote_failed"),
        Ok(slashes(&remote.0))
    );

    // A push URL that differs is the one a push goes to.
    let other = Scratch::new("pushremote");
    fx.sh_in(&other.0, &["init", "-q", "--bare", "-b", "main"]);
    fx.sh(&["config", "remote.origin.pushurl", &slashes(&other.0)]);
    assert_eq!(
        fx.git.remote_url(true, "remote_failed"),
        Ok(slashes(&other.0))
    );
    fx.committing("w-0", "w.txt", "w");
    fx.git.push("saio/run-1/w-0", false).unwrap();
    assert!(
        fx.sh_in(&other.0, &["branch", "--list"])
            .contains("saio/run-1/w-0")
    );
    assert_eq!(fx.sh_in(&remote.0, &["branch", "--list"]), "");

    // `<helper>::<address>` runs a program named by the repository.
    let (helper, ran) = tripwire(&fx, "ext", "");
    let ext = format!("ext::sh {helper} %S");
    fx.sh(&["config", "remote.origin.url", &ext]);
    fx.sh(&["config", "--unset", "remote.origin.pushurl"]);
    assert_eq!(
        fx.git.remote_url(false, "remote_failed"),
        Err("remote_failed")
    );
    assert_eq!(fx.git.remote_has("saio/run-1/w-0"), Err("remote_failed"));
    assert_eq!(fx.git.push("saio/run-1/w-0", false), Err("push_failed"));
    assert!(!ran.exists());
}

#[test]
fn a_run_that_started_again_keeps_its_worktrees_when_an_old_clean_up_asks() {
    let fx = Fx::new("stillwanted");
    let work = fx.worker("w-0");
    assert!(fx.git.remove_worktrees("run-1", &|| false));
    assert!(work.is_dir(), "not wanted any more: nothing is removed");
    assert!(fx.git.remove_worktrees("run-1", &|| true));
    assert!(!work.exists());
}

#[test]
fn an_answer_keeps_the_owned_worktree_and_its_ignored_files_after_reopen() {
    let fx = Fx::new("resume");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let other = fx.worker("b-0");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    fs::write(fx.root.0.join(".git/info/exclude"), "scratch.txt\n").unwrap();
    fs::write(first.join("scratch.txt"), "ignored").unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    assert!(fx.sh_in(&first, &["status", "--porcelain"]).is_empty());

    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    assert!(reopened.remove_worktrees_except("run-1", &["a-0".into()], &|| true));
    assert!(!other.exists());
    let tree = reopened.resume_worktree(&spec, Some(&checkpoint)).unwrap();
    assert_eq!(
        tree, first,
        "the same folder, so the client finds its session"
    );
    assert_eq!(fs::read_to_string(tree.join("saved.txt")).unwrap(), "kept");
    assert_eq!(
        fs::read_to_string(tree.join("scratch.txt")).unwrap(),
        "ignored"
    );
    assert_eq!(reopened.checkpoint_worktree(&tree).unwrap(), checkpoint);
}

#[test]
fn session_recovery_requires_the_original_worktree_with_partial_edits() {
    let fx = Fx::new("session-worktree");
    let first = fx.worker("a-0");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    fs::write(first.join("unfinished.txt"), "uncommitted").unwrap();

    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    assert_eq!(
        reopened.resume_existing_worktree(&spec, &checkpoint),
        Ok(first.clone())
    );
    assert_eq!(
        fs::read_to_string(first.join("unfinished.txt")).unwrap(),
        "uncommitted"
    );
    assert_eq!(
        reopened.resume_existing_worktree(&spec, "other"),
        Err("worktree_failed")
    );
    assert!(reopened.remove_worktrees("run-1", &|| true));
    assert_eq!(
        reopened.resume_existing_worktree(&spec, &checkpoint),
        Err("worktree_failed")
    );
    assert!(!first.exists());
}

#[test]
fn a_missing_worktree_is_rebuilt_from_its_worker_branch() {
    let fx = Fx::new("resume-missing");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    let expected = fx.sh_in(&first, &["rev-parse", "HEAD"]);
    fs::remove_dir_all(&first).unwrap();
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    let rebuilt = reopened.resume_worktree(&spec, Some(&checkpoint)).unwrap();
    assert_eq!(rebuilt, first);
    assert_eq!(fx.sh_in(&rebuilt, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        fs::read_to_string(rebuilt.join("saved.txt")).unwrap(),
        "kept"
    );

    assert!(reopened.remove_worktrees("run-1", &|| true));
    fx.sh(&["branch", "-D", "saio/run-1/a-0"]);
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    assert!(!rebuilt.exists());
}

#[test]
fn a_legacy_question_rebuilds_a_verified_worktree_from_its_branch() {
    let fx = Fx::new("resume-legacy");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    fs::write(first.join("scratch.txt"), "uncommitted").unwrap();
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    let rebuilt = reopened.resume_worktree(&spec, None).unwrap();
    assert_eq!(rebuilt, first);
    assert_eq!(
        fs::read_to_string(rebuilt.join("saved.txt")).unwrap(),
        "kept"
    );
    assert!(!rebuilt.join("scratch.txt").exists());
}

#[test]
fn resume_refuses_an_intact_worktree_whose_ownership_changed() {
    let fx = Fx::new("resume-mismatch");
    let first = fx.committing("a-0", "saved.txt", "kept");
    let checkpoint = fx.git.checkpoint_worktree(&first).unwrap();
    let spec = fx.spec("a-0", Some("saio/run-1/a-0"), &[]);
    let reopened = Fx::isolated_git(&fx.root.0, &fx.home.0);
    fx.sh_in(&first, &["switch", "-qc", "elsewhere"]);
    assert_eq!(
        reopened.resume_worktree(&spec, None),
        Err("worktree_failed")
    );
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    fx.sh_in(&first, &["switch", "-q", "saio/run-1/a-0"]);

    let tree = fx.git.tree(&first).unwrap();
    fs::write(
        tree.git_dir.join("gitdir"),
        slashes(&fx.root.0.join(".git")),
    )
    .unwrap();
    assert_eq!(
        reopened.resume_worktree(&spec, Some(&checkpoint)),
        Err("worktree_failed")
    );
    assert_eq!(fs::read_to_string(first.join("saved.txt")).unwrap(), "kept");
}
