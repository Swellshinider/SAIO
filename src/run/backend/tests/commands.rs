use super::*;

// ---- Test commands ---------------------------------------------------------------------

fn cargo_dir() -> OsString {
    let cargo = std::env::var("CARGO").expect("run through cargo test");
    Path::new(&cargo).parent().unwrap().as_os_str().to_owned()
}

pub(super) fn test_job(commands: &[&str], dir: &Path) -> TestJob {
    TestJob {
        node_id: "t".into(),
        commands: commands.iter().map(|c| c.to_string()).collect(),
        denied_commands: Vec::new(),
        workdir: dir.to_path_buf(),
        timeout_seconds: Some(120),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn test_report(result: &TestResult) -> TestReport {
    serde_json::from_str(result.report.as_ref().unwrap()).unwrap()
}

#[test]
fn test_commands_run_without_a_shell_and_make_a_report() {
    let root = Scratch::new("tests-root");
    let backend = RealBackend::new(&root.0).with_path(cargo_dir());
    let result = backend
        .run_tests(&test_job(
            &[
                "cargo --version",
                "cargo --definitely-not-a-flag",
                "cargo --version",
            ],
            &root.0,
        ))
        .unwrap();
    assert!(!result.passed);
    let report = test_report(&result);
    assert_eq!(report.version, "TestReport.v1");
    assert_eq!(
        report.results.len(),
        2,
        "the run stops at the first failure"
    );
    assert_eq!(report.not_run, 1);
    assert!(report.results[0].passed && report.results[0].output.contains("cargo"));
    assert!(!report.results[1].passed);
    assert_ne!(report.results[1].exit_code, Some(0));
    // Standard error is part of what is kept: that is where a failure says why.
    assert!(!report.results[1].output.is_empty());

    let mut unlimited = test_job(&["cargo --version", "cargo --version"], &root.0);
    unlimited.timeout_seconds = None;
    let ok = backend.run_tests(&unlimited).unwrap();
    assert!(ok.passed && test_report(&ok).passed);
    assert_eq!(test_report(&ok).results.len(), 2);
}

#[test]
fn a_command_without_a_timeout_ends_when_cancelled() {
    let root = Scratch::new("action-cancel");
    let (program, args) = if cfg!(windows) {
        ("ping", ["-n", "60", "127.0.0.1"].as_slice())
    } else {
        ("sleep", ["60"].as_slice())
    };
    let job = crate::run::nodes::ActionJob::Command {
        node_id: "c".into(),
        program: program.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        project_root: root.0.clone(),
        cwd: root.0.clone(),
        denied_commands: Vec::new(),
        inherit_env: Vec::new(),
        timeout_seconds: None,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let ended = crate::run::nodes::execute_action_os(&job, &cancel);
    canceller.join().unwrap();
    assert_eq!(ended.unwrap_err(), "cancelled");
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

#[test]
fn a_test_command_that_needs_a_shell_is_refused_and_nothing_runs() {
    let root = Scratch::new("tests-shell");
    let marker = root.0.join("marker.txt");
    let backend = RealBackend::new(&root.0).with_path(cargo_dir());
    for command in [
        "cargo --version | more",
        "cargo --version && cargo --version",
        "cargo --version; cargo --version",
        "cargo --version & cargo --version",
        "cargo --version > marker.txt",
        "cargo --version < marker.txt",
        "cargo $(echo x)",
        "cargo `echo x`",
        "cargo $HOME",
        "cargo --version\ncargo --version",
        "(cargo --version)",
        "FOO=1 cargo --version",
        "cargo \"unterminated",
        "",
        "   ",
    ] {
        let job = test_job(&["cargo --version", command], &root.0);
        let result = backend.run_tests(&job);
        assert_eq!(result.unwrap_err(), "command_unsupported", "{command:?}");
    }
    assert!(!marker.exists());
    // A program that is not on the PATH, or is named by a path, is not run.
    for command in [
        "definitely-not-installed",
        "./cargo",
        "..\\cargo",
        "/usr/bin/env x",
    ] {
        let result = backend.run_tests(&test_job(&[command], &root.0));
        assert_eq!(result.unwrap_err(), "command_missing", "{command}");
    }
}

#[test]
fn quotes_group_words_and_what_is_quoted_is_not_syntax() {
    let (root, bin) = (Scratch::new("tests-quote"), Scratch::new("tests-quote-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "argv\nexit 0").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let job = test_job(&["printer \"a|b && c\" 'd e'  plain \"\""], &root.0);
    assert!(backend.run_tests(&job).unwrap().passed);
    let argv = fs::read_to_string(bin.0.join("argv-0.txt")).unwrap();
    assert_eq!(
        argv.split('\n').collect::<Vec<_>>(),
        ["a|b && c", "d e", "plain", ""]
    );
}

#[test]
fn a_test_commands_output_is_bounded_and_redacted() {
    let (root, bin) = (Scratch::new("tests-out"), Scratch::new("tests-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(
        bin.0.join("scenario.txt"),
        "flood 2000 100\nsay password=hunter2hunter2 and sk-ant-api03-CanaryCanaryCanary1234\nerr tail line\nexit 1",
    )
    .unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let result = backend
        .run_tests(&test_job(&["printer password=hunter2hunter2"], &root.0))
        .unwrap();
    assert!(!result.passed);
    let report = test_report(&result);
    let output = &report.results[0].output;
    assert!(output.len() <= EXCERPT, "{}", output.len());
    assert!(output.contains("tail line"), "the end is what is kept");
    assert!(!output.contains("hunter2hunter2") && !output.contains("CanaryCanaryCanary1234"));
    assert!(!report.results[0].command.contains("hunter2hunter2"));
    assert!(result.report.unwrap().len() < MAX_REPORT_BYTES);
}

#[test]
fn a_test_command_is_stopped_at_the_timeout_and_on_cancel() {
    let (root, bin) = (Scratch::new("tests-hang"), Scratch::new("tests-hang-bin"));
    let name = if cfg!(windows) {
        "hanger.exe"
    } else {
        "hanger"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "hang").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let mut job = test_job(&["hanger"], &root.0);
    job.timeout_seconds = Some(1);
    assert_eq!(backend.run_tests(&job).unwrap_err(), "timeout");
    // Stopped before it starts, it never does.
    let job = test_job(&["hanger"], &root.0);
    job.cancel.store(true, Ordering::SeqCst);
    assert_eq!(backend.run_tests(&job).unwrap_err(), "cancelled");

    // Stopped while it runs, it takes the processes it started with it.
    fs::write(bin.0.join("scenario.txt"), "child\nsleep 60000").unwrap();
    let mut job = test_job(&["hanger"], &root.0);
    job.timeout_seconds = None;
    let cancel = job.cancel.clone();
    let backend = Arc::new(backend);
    let running = {
        let backend = backend.clone();
        std::thread::spawn(move || backend.run_tests(&job))
    };
    let pid_file = bin.0.join("child.pid");
    eventually("the command started its child", || {
        assert!(!running.is_finished(), "the command ended early");
        fs::read_to_string(&pid_file).is_ok_and(|t| t.trim().parse::<u32>().is_ok())
    });
    let pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(running.join().unwrap().unwrap_err(), "cancelled");
    eventually("the child is gone", || !pid_alive(pid));
}

#[cfg(windows)]
#[test]
fn a_test_command_that_is_a_shim_gets_plain_arguments_only() {
    let (root, bin) = (Scratch::new("tests-shim"), Scratch::new("tests-shim-bin"));
    fs::write(bin.0.join("tool.cmd"), "@ECHO off\r\necho ran %*\r\n").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let report = test_report(
        &backend
            .run_tests(&test_job(&["tool plain-arg a=b:c"], &root.0))
            .unwrap(),
    );
    let output = &report.results[0].output;
    assert!(
        output.contains("ran plain-arg") && output.contains("a=b:c"),
        "{report:?}"
    );
    for command in [
        "tool \"a b\"",
        "tool 'a&b'",
        "tool \"%PATH%\"",
        "tool \"a^b\"",
        "tool \"(x)\"",
    ] {
        let result = backend.run_tests(&test_job(&[command], &root.0));
        assert_eq!(result.unwrap_err(), "command_unsupported", "{command}");
    }
}

// ---- Arguments for a shim ------------------------------------------------------------------

#[test]
fn only_plain_arguments_pass_for_a_shim() {
    for good in [
        "--tools",
        "Read,Grep,Glob",
        "approval_policy=never",
        "../../../runs/run-1/a-0-1.claude.json",
        "1.5",
        "-",
        // A TOML list of literal strings: `cmd.exe` gives `[ ] '` no meaning.
        "sandbox_workspace_write.writable_roots=['C:/cache','/tmp/x']",
    ] {
        assert!(agent::shim_safe(good), "{good}");
    }
    for bad in [
        "",
        "a&b",
        "a|b",
        "a<b",
        "a>b",
        "a^b",
        "%PATH%",
        "a\"b",
        "a b",
        "a\nb",
        "a\rb",
        "(x)",
        "!x!",
        "a;b",
        "a`b",
        "$x",
        "{\"a\":1}",
        "a\tb",
        "a\\b",
        "é",
    ] {
        assert!(!agent::shim_safe(bad), "{bad:?}");
    }
    assert!(shim_path_safe(Path::new(
        r"C:\Users\me\AppData\Roaming\npm\claude.cmd"
    )));
    for bad in [
        r"C:\a&b\claude.cmd",
        r"C:\100%\claude.cmd",
        "C:\\a^b\\c.cmd",
        r"C:\a(1)\c.cmd",
    ] {
        assert!(!shim_path_safe(Path::new(bad)), "{bad}");
    }
}
