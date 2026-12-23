use super::*;

// ---- Everything together -----------------------------------------------------------------------

#[test]
fn a_run_with_the_real_backend_and_a_fake_client_reworks_until_the_review_approves() {
    let (dir, home) = (Scratch::new("e2e"), Scratch::new("e2e-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let workspace = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let store = &workspace.store;
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    // A worker that writes a file, and a reviewer that asks for changes once.
    let mut worker = agent_input("Wanda Worker", "worker");
    worker.permissions.filesystem.write = true;
    worker.output_schema = "WorkerReport.v1".into();
    let worker = store.create_agent(worker).unwrap();
    let mut reviewer = agent_input("Rex Reviewer", "reviewer");
    reviewer.output_schema = "ReviewReport.v1".into();
    let reviewer = store.create_agent(reviewer).unwrap();
    let mut work = FlowNode::new("work", NodeKind::Agent);
    work.profile_id = Some(worker.id.clone());
    let mut review = FlowNode::new("review", NodeKind::Agent);
    review.profile_id = Some(reviewer.id.clone());
    review.depends_on = vec!["work".into()];
    let flow = store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![work, review],
            rework_edges: vec![ReworkEdge {
                from: "review".into(),
                to: "work".into(),
                max_loops: 2,
            }],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let task = store
        .create_task(crate::store::tests::task_input("Add a file"))
        .unwrap();

    // The client is called four times: worker, reviewer, worker, reviewer.
    let bin = Scratch::new("e2e-bin");
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&bin.0.join(name));
    let scenario = [
        format!(
            "init\nstdin\nwrite done-1.txt one\n{}\nexit 0",
            claude_result(&worker_report("first try"))
        ),
        format!(
            "init\nstdin\n{}\nexit 0",
            claude_result(&review_report("changes_requested"))
        ),
        format!(
            "init\nstdin\nwrite done-2.txt two\n{}\nexit 0",
            claude_result(&worker_report("second try"))
        ),
        format!(
            "init\nstdin\n{}\nexit 0",
            claude_result(&review_report("approved"))
        ),
    ]
    .join("\n---\n");
    fs::write(bin.0.join("scenario.txt"), scenario).unwrap();

    let real = Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let backend = Arc::new(
        RealBackend::new(&dir.0)
            .with_git(real)
            .with_path(bin.0.clone().into_os_string()),
    );
    let run = prepare(store, backend.vcs(), &task.id, &flow.id).unwrap();
    let id = run.id.clone();
    let runner = Runner::spawn(
        &crate::project::db_path(&dir.0),
        &crate::run::fake::ready_app_db(&dir),
        backend.clone(),
    )
    .unwrap();
    runner.send(RunCommand::Begin(id.clone()));
    let reader = Store::open(&crate::project::db_path(&dir.0)).unwrap();
    // Slow when the machine is busy, so it waits long, and says where it was if it gives up.
    let deadline = Instant::now() + Duration::from_secs(180);
    while reader.run(&id).unwrap().status.is_active() {
        assert!(
            Instant::now() < deadline,
            "the run never ended: {:?}",
            reader.events(&id).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let run = reader.run(&id).unwrap();
    let trail: Vec<_> = reader
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.rework_loops, vec![1]);
    assert_eq!(run.totals.agent_runs, 4);

    // Both attempts' work is committed on the worker's branch, by the profile.
    let files = git(&["ls-tree", "-r", "--name-only", &format!("saio/{id}/work-0")]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["a.txt", "done-1.txt", "done-2.txt"]
    );
    assert_eq!(
        git(&["log", "-1", "--format=%an", &format!("saio/{id}/work-0")]),
        "Wanda Worker"
    );
    // The reports are stored, validated, on the nodes.
    let reviewed = run.node("review").unwrap();
    assert_eq!(reviewed.verdict, Some(Verdict::Approved));
    assert!(reviewed.reports[0].contains("approved"));
    assert!(run.node("work").unwrap().reports[0].contains("second try"));
    // The reviewer was told what the worker reported.
    let first_review = fs::read_to_string(bin.0.join("stdin-1.txt")).unwrap();
    assert!(first_review.contains("first try"), "{first_review}");
    assert!(first_review.contains("Add a file"));
    // The second worker was told what the reviewer asked for, which the reset of the
    // reviewer's node did not take away.
    let second_work = fs::read_to_string(bin.0.join("stdin-2.txt")).unwrap();
    assert!(
        second_work.contains("# Review feedback to address"),
        "{second_work}"
    );
    assert!(
        second_work.contains("a.txt: FINDING-CANARY-1"),
        "{second_work}"
    );
    let first_work = fs::read_to_string(bin.0.join("stdin-0.txt")).unwrap();
    assert!(!first_work.contains("FINDING-CANARY-1"));
    // Every start has its log and the files the client read.
    let logs: Vec<String> = fs::read_dir(dir.0.join(".saio/runs").join(&id))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        logs.iter().filter(|n| n.ends_with(".jsonl")).count() >= 4,
        "{logs:?}"
    );
    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("done-1.txt").exists() && !dir.0.join("done-2.txt").exists());
    drop(runner);
}

#[test]
fn a_planned_run_fans_out_to_one_worker_per_item_and_integrates_them() {
    let (dir, home) = (Scratch::new("e2e-fan"), Scratch::new("e2e-fan-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let workspace = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let store = &workspace.store;
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    // A planner whose report is the plan, and workers that each write a file.
    let mut planner = agent_input("Pia Planner", "planner");
    planner.output_schema = "PlanReport.v1".into();
    let planner = store.create_agent(planner).unwrap();
    let mut worker = agent_input("Wanda Worker", "worker");
    worker.permissions.filesystem.write = true;
    worker.output_schema = "WorkerReport.v1".into();
    worker.limits.max_instances = 2;
    let worker = store.create_agent(worker).unwrap();
    let mut plan = FlowNode::new("plan", NodeKind::Agent);
    plan.profile_id = Some(planner.id.clone());
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["plan".into()];
    let mut each = FlowNode::new("each", NodeKind::Agent);
    each.profile_id = Some(worker.id.clone());
    each.depends_on = vec!["fan".into()];
    // One at a time, so the fake client is called in a known order.
    each.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 2,
        concurrency_cap: 1,
    };
    let mut merge = FlowNode::new("merge", NodeKind::Integration);
    merge.depends_on = vec!["each".into()];
    let flow = store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![plan, fan, each, merge],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let task = store
        .create_task(crate::store::tests::task_input("Add two files"))
        .unwrap();

    let bin = Scratch::new("e2e-fan-bin");
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&bin.0.join(name));
    let plan_report = json!({
        "version": "PlanReport.v1", "summary": "PLAN-SUMMARY-CANARY",
        "items": [
            {"title": "MAKE-ONE", "description": "write one", "paths": ["item-one.txt"]},
            {"title": "MAKE-TWO", "description": "write two", "paths": ["item-two.txt"]},
        ],
    })
    .to_string();
    let scenario = [
        format!("init\nstdin\n{}\nexit 0", claude_result(&plan_report)),
        format!(
            "init\nstdin\nwrite item-one.txt one\n{}\nexit 0",
            claude_result(&worker_report("one"))
        ),
        format!(
            "init\nstdin\nwrite item-two.txt two\n{}\nexit 0",
            claude_result(&worker_report("two"))
        ),
    ]
    .join("\n---\n");
    fs::write(bin.0.join("scenario.txt"), scenario).unwrap();

    let real = Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let backend = Arc::new(
        RealBackend::new(&dir.0)
            .with_git(real)
            .with_path(bin.0.clone().into_os_string()),
    );
    let run = prepare(store, backend.vcs(), &task.id, &flow.id).unwrap();
    let id = run.id.clone();
    let runner = Runner::spawn(
        &crate::project::db_path(&dir.0),
        &crate::run::fake::ready_app_db(&dir),
        backend.clone(),
    )
    .unwrap();
    runner.send(RunCommand::Begin(id.clone()));
    let reader = Store::open(&crate::project::db_path(&dir.0)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    while reader.run(&id).unwrap().status.is_active() {
        assert!(
            Instant::now() < deadline,
            "the run never ended: {:?}",
            reader.events(&id).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let run = reader.run(&id).unwrap();
    let trail: Vec<_> = reader
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.nodes.len(), 4, "no node was added");
    assert_eq!(run.totals.agent_runs, 3);
    let fan = run.node("fan").unwrap();
    assert_eq!(fan.items.len(), 2);
    assert_eq!(fan.items[1].title, "MAKE-TWO");
    let each = run.node("each").unwrap();
    assert_eq!((each.instances, each.finished), (2, 2));

    // The run branch holds the base and both workers' files, merged in item order.
    let files = git(&["ls-tree", "-r", "--name-only", &run.branch]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["a.txt", "item-one.txt", "item-two.txt"]
    );
    for n in 0..2 {
        let branch = format!("saio/{id}/each-{n}");
        assert_eq!(git(&["log", "-1", "--format=%an", &branch]), "Wanda Worker");
    }
    // The planner was not told about items, and each worker was told its own and no other.
    let told = |n: usize| fs::read_to_string(bin.0.join(format!("stdin-{n}.txt"))).unwrap();
    assert!(!told(0).contains("Your plan item"));
    for (n, mine, other) in [(1, "MAKE-ONE", "MAKE-TWO"), (2, "MAKE-TWO", "MAKE-ONE")] {
        let prompt = told(n);
        assert!(prompt.contains("# Your plan item"), "{prompt}");
        assert!(prompt.contains(mine) && !prompt.contains(other), "{prompt}");
        assert!(!prompt.contains("PLAN-SUMMARY-CANARY"), "{prompt}");
    }
    // Every instance has its own log.
    let logs: Vec<String> = fs::read_dir(dir.0.join(".saio/runs").join(&id))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    for log in ["plan-0-1.jsonl", "each-0-1.jsonl", "each-1-1.jsonl"] {
        assert!(logs.iter().any(|n| n == log), "{log} in {logs:?}");
    }
    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("item-one.txt").exists());
    drop(runner);
}

#[test]
fn the_policy_is_applied_to_the_program_that_will_run() {
    let (root, bin) = (Scratch::new("tests-deny"), Scratch::new("tests-deny-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "argv\nexit 0").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    // Entries in any spelling deny the file that is found, and nothing is started.
    for entry in [
        "printer *",
        "PRINTER *",
        "printer.exe *",
        "Printer.CMD secret",
        "printer secret",
    ] {
        let mut job = test_job(&["printer secret"], &root.0);
        job.denied_commands = vec![entry.into()];
        assert_eq!(
            backend.run_tests(&job).unwrap_err(),
            "command_denied",
            "{entry}"
        );
    }
    assert_eq!(
        fs::read_to_string(bin.0.join("calls.txt")).unwrap_or_default(),
        ""
    );
    // A command the policy does not name still runs.
    let mut job = test_job(&["printer other"], &root.0);
    job.denied_commands = vec!["printer secret".into()];
    assert!(backend.run_tests(&job).unwrap().passed);
    // On Windows the program is found whatever case the text uses, and is still denied.
    #[cfg(windows)]
    {
        let mut job = test_job(&["PRINTER secret"], &root.0);
        job.denied_commands = vec!["printer secret".into()];
        assert_eq!(backend.run_tests(&job).unwrap_err(), "command_denied");
    }
}

#[test]
fn a_client_that_does_not_look_as_asked_is_stopped_and_fails_closed() {
    // Its start-up event says it did not read SAIO's settings (its mode is not the file's),
    // or it has a tool the plan did not name, or an MCP server.
    for init in [
        "init mode=default",
        "init tool=Bash",
        "init mcp",
        "init mode=bypassPermissions",
    ] {
        let fx = Fx::new("claude", &format!("{init}\nhang"));
        let started = Instant::now();
        let failure = fx.backend.run_agent(&fx.job(reader())).unwrap_err();
        assert_eq!(failure, "client_mismatch", "{init}");
        assert!(started.elapsed() < Duration::from_secs(30), "{init}");
    }
    // The structured output tool that `--json-schema` adds is the one extra it may have.
    let report = worker_report("ok");
    let fx = Fx::new(
        "claude",
        &format!(
            "init tool=StructuredOutput\n{}\nexit 0",
            claude_result(&report)
        ),
    );
    assert!(
        fx.backend
            .run_agent(&fx.job(with_schema("WorkerReport.v1")))
            .is_ok()
    );
    // A client that never says what it is, and then finishes, fails the same way.
    let fx = Fx::new("claude", &format!("{}\nexit 0", claude_result("done")));
    let failure = fx.backend.run_agent(&fx.job(reader())).unwrap_err();
    assert_eq!(failure, "client_mismatch");
    // It tells its mode only because SAIO's file said so: the plan and the file agree.
    let fx = Fx::claude(&format!("argv\n{}\nexit 0", claude_result("done")));
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    let argv = fx.saw("argv-0.txt");
    assert!(argv.lines().any(|a| a == "--setting-sources="), "{argv}");
    assert!(!argv.lines().any(|a| a == "--permission-mode"), "{argv}");
}

#[test]
fn a_secret_at_the_cut_of_a_tests_output_does_not_leave_its_tail() {
    let redactor = Redactor::new([]);
    // The secret sits where the end of the output is cut, wherever that falls in it.
    for shift in 0..40 {
        let secret = "password=hunter2hunter2xyz";
        let head = "a".repeat(3000);
        let tail = "b".repeat(EXCERPT - 10 - shift);
        let text = format!("{head} {secret} {tail}\n");
        let mut kept = Tail::default();
        kept.feed(&redactor, text.as_bytes());
        let output = kept.finish(&redactor);
        assert!(output.len() <= EXCERPT);
        assert!(
            !output.contains("unter2") && !output.contains("xyz"),
            "{shift}: {output}"
        );
    }
    // Whole lines go from the front, and a secret on a line that was dropped is gone with it.
    let mut kept = Tail::default();
    for n in 0..2000 {
        let line = format!("line {n} token=abcdef{n:06}\n");
        kept.feed(&redactor, line.as_bytes());
    }
    let output = kept.finish(&redactor);
    assert!(output.len() <= EXCERPT && output.contains("line 1999"));
    assert!(!output.contains("abcdef"), "{output}");
    // A key that runs over lines is out.
    let mut kept = Tail::default();
    kept.feed(
        &redactor,
        b"x\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBg\nrows\n-----END PRIVATE KEY-----\ndone",
    );
    let output = kept.finish(&redactor);
    assert!(
        !output.contains("MIIEvQ") && output.ends_with("done"),
        "{output}"
    );
}

#[test]
fn two_agents_of_a_run_can_start_together() {
    let root = Scratch::new("agent-race");
    fs::create_dir_all(root.0.join(".saio/worktrees/run-1")).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let started: Vec<_> = (0..8u32)
        .map(|instance| {
            let (barrier, root) = (barrier.clone(), root.0.clone());
            std::thread::spawn(move || {
                let work = root.join(format!(".saio/worktrees/run-1/a-{instance}"));
                fs::create_dir_all(&work).unwrap();
                let job = AgentJob {
                    run_id: "run-1".into(),
                    node_id: "a".into(),
                    instance,
                    round: 1,
                    profile: reader(),
                    policy: ToolPolicy::default(),
                    prompt: String::new(),
                    budget_left_usd: None,
                    workdir: work,
                    read_only_root: false,
                    timeout_seconds: Some(1),
                    cancel: Arc::new(AtomicBool::new(false)),
                    asking: false,
                    memory: false,
                    endpoint: None,
                };
                barrier.wait();
                RunFiles::new(&root, &job).map(|_| ())
            })
        })
        .collect();
    for thread in started {
        assert_eq!(thread.join().unwrap(), Ok(()));
    }
    // A folder is fine and a link or a file is not, however it got there.
    let dir = root.0.join("x");
    fs::create_dir(&dir).unwrap();
    assert_eq!(ensure_dir(&dir), Ok(()));
    fs::write(root.0.join("f"), "").unwrap();
    assert_eq!(ensure_dir(&root.0.join("f")), Err("log_failed"));
}

#[test]
fn a_test_command_gets_no_session_bus_or_runtime_folder() {
    let parent = [
        ("HOME", "/h"),
        ("XDG_RUNTIME_DIR", "/run/user/1"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1/bus"),
    ];
    let lookup = |name: &str| {
        parent
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| OsString::from(v))
    };
    let names = |client| -> Vec<String> {
        child_env(&lookup, None, client, false, &[])
            .into_iter()
            .map(|(n, _)| n.to_string_lossy().into_owned())
            .collect()
    };
    let tests = names(None);
    assert!(tests.contains(&"HOME".to_owned()));
    assert!(!tests.contains(&"XDG_RUNTIME_DIR".to_owned()));
    assert!(!tests.contains(&"DBUS_SESSION_BUS_ADDRESS".to_owned()));
    for client in [Client::ClaudeCode, Client::Codex] {
        let names = names(Some(client));
        assert!(names.contains(&"XDG_RUNTIME_DIR".to_owned()), "{client:?}");
        assert!(
            names.contains(&"DBUS_SESSION_BUS_ADDRESS".to_owned()),
            "{client:?}"
        );
    }
}

#[test]
fn a_process_that_holds_the_output_open_does_not_hold_the_run() {
    // The client ends and leaves a process behind that still has its output. The pipe never
    // closes, but nothing more comes through it, so the run goes on once that is plain.
    let report = worker_report("done");
    let fx = Fx::claude(&format!("holder\n{}\nexit 0", claude_result(&report)));
    let started = Instant::now();
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")));
    let took = started.elapsed();
    let holder: Option<u32> = fs::read_to_string(fx.bin.0.join("holder.pid"))
        .ok()
        .and_then(|t| t.trim().parse().ok());
    // On Unix the group is stopped with the client. Elsewhere it is stopped here.
    if let Some(pid) = holder {
        kill_pid(pid);
    }
    assert!(result.unwrap().report.unwrap().contains("done"));
    assert!(took < Duration::from_secs(9), "{took:?}");
}

fn kill_pid(pid: u32) {
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).output()
    };
    drop(status);
}

#[test]
fn the_log_of_a_step_with_an_unsafe_name_is_found_by_its_id() {
    let root = Scratch::new("named-logs");
    let work = root.0.join(".saio/worktrees/run-1/tree");
    fs::create_dir_all(&work).unwrap();
    let job = AgentJob {
        run_id: "run-1".into(),
        node_id: "Publicar PR".into(),
        instance: 0,
        round: 1,
        profile: reader(),
        policy: ToolPolicy::default(),
        prompt: String::new(),
        budget_left_usd: None,
        workdir: work,
        read_only_root: false,
        timeout_seconds: Some(1),
        cancel: Arc::new(AtomicBool::new(false)),
        asking: false,
        memory: false,
        endpoint: None,
    };
    let files = RunFiles::new(&root.0, &job).unwrap();
    files.write("jsonl", "line\n").unwrap();
    let found = crate::run::logs::files(&root.0, "run-1", "Publicar PR");
    assert_eq!(found.len(), 1);
    let tail = crate::run::logs::tail(&root.0, "run-1", "Publicar PR", &found[0]).unwrap();
    assert_eq!(tail.lines, ["line"]);
}
