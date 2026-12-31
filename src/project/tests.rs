use super::*;
use crate::model::*;
use crate::store::tests::{agent_input, task_input};

/// A unique temp directory, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Tests that start together can read the same clock tick, and a folder shared by
        // two of them is removed under the one that finishes last.
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "saio-test-{label}-{}-{nanos}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(canonical(&dir).unwrap())
    }

    /// An app database path next to this folder, never inside the project, so tests
    /// stay off the real config directory. Removed with the folder.
    pub fn app_db(&self) -> PathBuf {
        app_db_beside(&self.0)
    }
}

thread_local! {
    /// What `config_dir` returns on this test thread, in place of the real one.
    pub static CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// The app database path next to a test project folder. It also points this thread's
/// `config_dir` at that folder, so a test never reads the real per-user state.
pub fn app_db_beside(root: &Path) -> PathBuf {
    let mut name = root.file_name().unwrap().to_owned();
    name.push("-app");
    let dir = root.with_file_name(name);
    CONFIG_DIR.with(|c| *c.borrow_mut() = Some(dir.clone()));
    dir.join("saio.db")
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        if let Some(app) = self.app_db().parent() {
            let _ = fs::remove_dir_all(app);
        }
    }
}

/// Opens a project that was just dropped. On Linux a process another test is
/// starting inherits the lock file for a moment between fork and exec, so the lock
/// can look taken for a few milliseconds after its owner is gone. Waits for that
/// to pass, and only for `Locked`: any other error is returned at once.
pub fn open_when_free(root: &Path) -> Workspace {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match open(root) {
            Err(Error::Locked) if std::time::Instant::now() < deadline => {
                std::thread::yield_now();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            other => return other.unwrap(),
        }
    }
}

pub fn plain(name: &str) -> CreateRequest {
    CreateRequest {
        name: name.into(),
        description: String::new(),
        copy: None,
        clear_denied_paths: false,
    }
}

#[test]
fn create_writes_the_data_directory_and_a_gitignore() {
    let dir = Scratch::new("create");
    let workspace = create(&dir.0, plain("  Demo  ")).unwrap();
    assert_eq!(workspace.info.name, "Demo");
    assert_eq!(Path::new(&workspace.info.path), dir.0);
    assert!(db_path(&dir.0).is_file());
    assert_eq!(
        fs::read_to_string(dir.0.join(DIR).join(".gitignore")).unwrap(),
        "*\n"
    );
    assert!(workspace.store.providers().unwrap().is_empty());
    assert!(workspace.store.agents().unwrap().is_empty());
    assert!(workspace.store.flows().unwrap().is_empty());
}

#[test]
fn create_respects_clear_denied_paths_unless_tool_policy_is_copied() {
    let default_policy = ToolPolicy::default();

    // 1. Default creation keeps ToolPolicy::default().
    let strict = Scratch::new("seed-strict");
    let ws = create(&strict.0, plain("Strict")).unwrap();
    assert_eq!(ws.store.tool_policy().unwrap(), default_policy);

    // 2. Opt-in clear_denied_paths clears only denied_paths.
    let ready = Scratch::new("seed-ready");
    let ws = create(
        &ready.0,
        CreateRequest {
            clear_denied_paths: true,
            ..plain("Ready")
        },
    )
    .unwrap();
    let policy = ws.store.tool_policy().unwrap();
    assert!(policy.denied_paths.is_empty());
    assert_eq!(policy.denied_commands, default_policy.denied_commands);
    assert_eq!(policy.network_mode, NetworkMode::Disabled);

    // 3. clear_denied_paths is ignored when ToolPolicy is copied from another project.
    let src = Scratch::new("seed-src");
    let _source = source_project(&src);
    let copied_policy = Scratch::new("seed-copied-policy");
    let ws = create(
        &copied_policy.0,
        CreateRequest {
            clear_denied_paths: true,
            copy: Some(CopyRequest {
                source: src.0.clone(),
                sections: vec![Section::ToolPolicy],
            }),
            ..plain("CopiedPolicy")
        },
    )
    .unwrap();
    assert!(!ws.store.tool_policy().unwrap().denied_paths.is_empty());
}

#[test]
fn a_second_process_cannot_open_the_same_project() {
    let dir = Scratch::new("lock");
    let first = create(&dir.0, plain("Demo")).unwrap();
    assert_eq!(open(&dir.0).err(), Some(Error::Locked));
    drop(first);
    open_when_free(&dir.0);
}

#[test]
fn data_survives_a_restart() {
    let dir = Scratch::new("persist");
    let workspace = create(&dir.0, plain("Demo")).unwrap();
    workspace.store.create_task(task_input("Keep me")).unwrap();
    drop(workspace);
    let reopened = open_when_free(&dir.0);
    assert_eq!(reopened.info.name, "Demo");
    assert_eq!(reopened.store.tasks().unwrap()[0].title, "Keep me");
}

#[test]
fn create_refuses_bad_input_without_writing() {
    let dir = Scratch::new("refuse");
    assert_eq!(
        create(&dir.0, plain(" ")).err(),
        Some(Error::Validation("name_required"))
    );
    assert_eq!(
        create(&dir.0.join("missing"), plain("x")).err(),
        Some(Error::Validation("path_invalid"))
    );
    assert!(!dir.0.join(DIR).exists());
    let _first = create(&dir.0, plain("Demo")).unwrap();
    assert_eq!(
        create(&dir.0, plain("Again")).err(),
        Some(Error::AlreadyInitialized)
    );
    assert_eq!(
        open(&dir.0.join("missing")).err(),
        Some(Error::Validation("path_invalid"))
    );
}

#[test]
fn open_requires_an_initialized_project() {
    let dir = Scratch::new("uninit");
    assert_eq!(open(&dir.0).err(), Some(Error::NotInitialized));
}

fn source_project(dir: &Scratch) -> Workspace {
    let source = create(&dir.0, plain("Source")).unwrap();
    let store = &source.store;
    store
        .save_budget(&Budget {
            max_cost_per_task: Some(42.0),
            ..Budget::default()
        })
        .unwrap();
    store
        .save_tool_policy(&ToolPolicy {
            network_mode: NetworkMode::Restricted,
            ..ToolPolicy::default()
        })
        .unwrap();
    store.create_task(task_input("Source task")).unwrap();
    source
}

fn copy_all(source: &Scratch) -> CreateRequest {
    CreateRequest {
        name: "Copy".into(),
        description: String::new(),
        copy: Some(CopyRequest {
            source: source.0.clone(),
            sections: Section::ALL.to_vec(),
        }),
        clear_denied_paths: false,
    }
}

#[test]
fn copy_takes_settings_by_value_and_leaves_everything_else() {
    let (a, b) = (Scratch::new("src"), Scratch::new("dst"));
    let source = source_project(&a); // still open: its lock is held and the database is in use
    let dest = create(&b.0, copy_all(&a)).unwrap();

    assert_eq!(dest.store.budget().unwrap().max_cost_per_task, Some(42.0));
    assert_eq!(
        dest.store.tool_policy().unwrap().network_mode,
        NetworkMode::Restricted
    );

    assert!(dest.store.tasks().unwrap().is_empty());
    assert!(dest.store.agents().unwrap().is_empty());
    assert!(dest.store.flows().unwrap().is_empty());
    assert_ne!(dest.info.id, source.info.id);
    assert_eq!(Path::new(&dest.info.path), b.0);

    // The copy is independent of its source.
    dest.store
        .save_budget(&Budget {
            max_cost_per_task: Some(99.0),
            ..Budget::default()
        })
        .unwrap();
    assert_eq!(source.store.budget().unwrap().max_cost_per_task, Some(42.0));
}

#[test]
fn tools_are_copied_with_the_policy_including_assigned_agent_ids() {
    let (a, b) = (Scratch::new("src"), Scratch::new("dst-all"));
    let source = source_project(&a);
    let mut policy = source.store.tool_policy().unwrap();
    policy.tools.push(Tool {
        id: String::new(),
        name: "Tests".into(),
        description: "Runs the tests".into(),
        command: "cargo test".into(),
        enabled: true,
        agent_ids: vec!["global-agent-1".into()],
    });
    let tool_id = source.store.save_tool_policy(&policy).unwrap().tools[0]
        .id
        .clone();

    let all = create(&b.0, copy_all(&a)).unwrap();
    let copied_tool = &all.store.tool_policy().unwrap().tools[0];
    assert_eq!(copied_tool.id, tool_id);
    assert_eq!(copied_tool.agent_ids, ["global-agent-1"]);
}

#[test]
fn copying_part_of_the_settings_leaves_the_rest_default() {
    let (a, b) = (Scratch::new("src"), Scratch::new("dst"));
    let _source = source_project(&a);
    let request = CreateRequest {
        name: "Partial".into(),
        description: String::new(),
        copy: Some(CopyRequest {
            source: a.0.clone(),
            sections: vec![Section::Budget],
        }),
        clear_denied_paths: false,
    };
    let dest = create(&b.0, request).unwrap();
    assert_eq!(dest.store.budget().unwrap().max_cost_per_task, Some(42.0));
    assert_eq!(dest.store.tool_policy().unwrap(), ToolPolicy::default());
}

#[test]
fn an_invalid_copy_creates_nothing() {
    let (a, b, plain_dir) = (
        Scratch::new("src"),
        Scratch::new("dst"),
        Scratch::new("plain"),
    );
    let _source = source_project(&a);
    let with = |sections: Vec<Section>, source: &Path| CreateRequest {
        name: "Bad".into(),
        description: String::new(),
        copy: Some(CopyRequest {
            source: source.to_path_buf(),
            sections,
        }),
        clear_denied_paths: false,
    };
    let cases = [
        (with(vec![], &a.0), Error::Validation("sections_required")),
        (
            with(vec![Section::Budget], &b.0.join("nowhere")),
            Error::NotFound,
        ),
        (with(vec![Section::Budget], &plain_dir.0), Error::NotFound), // a directory, but not a project
        (
            with(vec![Section::Budget], &b.0),
            Error::Validation("source_is_self"),
        ),
    ];
    for (request, expected) in cases {
        assert_eq!(create(&b.0, request).err().as_ref(), Some(&expected));
        assert!(
            !b.0.join(DIR).exists(),
            "{expected:?} must not leave files behind"
        );
    }
}

#[test]
fn registry_round_trips_and_lists_other_existing_projects() {
    let (a, b, config) = (Scratch::new("a"), Scratch::new("b"), Scratch::new("config"));
    let first = create(&a.0, plain("First")).unwrap();
    let second = create(&b.0, plain("Second")).unwrap();

    let mut registry = Registry::default();
    registry.touch(&first.info, "2026-01-01T00:00:00Z");
    registry.touch(&second.info, "2026-01-02T00:00:00Z");
    registry.touch(&first.info, "2026-01-03T00:00:00Z");
    assert_eq!(
        registry
            .projects
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["First", "Second"]
    );

    registry.locale = Some("pt-BR".into());
    registry.sidebar_collapsed = true;
    registry.sidebar_width = Some(312.5);
    registry.inspector_collapsed = true;
    registry.inspector_width = Some(360.0);
    let file = config.0.join("nested").join("recent.json");
    registry.save_to(&file).unwrap();
    assert_eq!(Registry::load_from(&file), registry);

    // A file from before the sidebar/inspector layout was kept still loads, with the defaults.
    let old = config.0.join("old.json");
    fs::write(&old, r#"{"locale":"es","projects":[]}"#).unwrap();
    let old = Registry::load_from(&old);
    assert_eq!(old.locale.as_deref(), Some("es"));
    assert!(!old.sidebar_collapsed);
    assert_eq!(old.sidebar_width, None);
    assert!(!old.inspector_collapsed);
    assert_eq!(old.inspector_width, None);

    let others = registry.others(&a.0);
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].name, "Second");

    drop((first, second));
    fs::remove_dir_all(b.0.join(DIR)).unwrap();
    assert!(
        registry.others(&a.0).is_empty(),
        "a project that lost its data is not offered"
    );

    assert_eq!(
        Registry::load_from(&config.0.join("missing.json")),
        Registry::default()
    );
    fs::write(config.0.join("bad.json"), "{").unwrap();
    assert_eq!(
        Registry::load_from(&config.0.join("bad.json")),
        Registry::default()
    );
}

#[test]
fn a_creator_that_loses_the_lock_leaves_the_directory_alone() {
    let dir = Scratch::new("loser");
    fs::create_dir_all(dir.0.join(DIR)).unwrap();
    fs::write(dir.0.join(DIR).join("marker"), "x").unwrap();
    let holder = acquire_lock(&dir.0).unwrap();
    assert_eq!(create(&dir.0, plain("Late")).err(), Some(Error::Locked));
    assert!(dir.0.join(DIR).join("marker").is_file());
    drop(holder);
}

#[test]
fn a_failed_creation_removes_only_what_it_created() {
    let (a, kept, fresh) = (
        Scratch::new("src"),
        Scratch::new("kept"),
        Scratch::new("fresh"),
    );
    let _source = source_project(&a);
    // A budget the destination rejects makes the copy fail after its database exists.
    let bad = Budget {
        max_agent_runs: Some(0),
        ..Budget::default()
    };
    rusqlite::Connection::open(db_path(&a.0))
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO docs (kind, id, data) VALUES ('settings', 'budget', ?1)",
            [serde_json::to_string(&bad).unwrap()],
        )
        .unwrap();
    let request = || CreateRequest {
        name: "Copy".into(),
        description: String::new(),
        copy: Some(CopyRequest {
            source: a.0.clone(),
            sections: vec![Section::Budget],
        }),
        clear_denied_paths: false,
    };

    // A data directory that was already there keeps its files, but no database is left behind.
    fs::create_dir_all(kept.0.join(DIR)).unwrap();
    fs::write(kept.0.join(DIR).join("marker"), "x").unwrap();
    assert_eq!(
        create(&kept.0, request()).err(),
        Some(Error::Validation("budget_invalid"))
    );
    assert!(kept.0.join(DIR).join("marker").is_file());
    assert!(!is_initialized(&kept.0));
    create(&kept.0, plain("Retry")).unwrap();

    // One that did not exist is gone again.
    assert_eq!(
        create(&fresh.0, request()).err(),
        Some(Error::Validation("budget_invalid"))
    );
    assert!(!fresh.0.join(DIR).exists());
}

fn link(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, at);
    made.is_ok()
}

#[test]
fn links_inside_the_data_directory_are_refused() {
    let (dir, outside) = (Scratch::new("link"), Scratch::new("outside"));
    let target = outside.0.join("precious.txt");
    fs::write(&target, "keep").unwrap();
    fs::create_dir_all(dir.0.join(DIR)).unwrap();
    if !link(&target, &dir.0.join(DIR).join(".gitignore")) {
        return; // this account may not create links here; the Linux run covers it
    }
    assert_eq!(
        create(&dir.0, plain("x")).err(),
        Some(Error::Validation("unsafe_path"))
    );
    assert_eq!(open(&dir.0).err(), Some(Error::Validation("unsafe_path")));
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
}

#[test]
fn a_link_where_runs_and_worktrees_are_kept_is_refused() {
    for name in ["runs", "worktrees", "memory", "sessions"] {
        let (dir, outside) = (Scratch::new("runlink"), Scratch::new("outside"));
        fs::create_dir_all(dir.0.join(DIR)).unwrap();
        let at = dir.0.join(DIR).join(name);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside.0, &at);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&outside.0, &at);
        if made.is_err() {
            return; // this account may not create links here; the Linux run covers it
        }
        assert_eq!(
            create(&dir.0, plain("x")).err(),
            Some(Error::Validation("unsafe_path")),
            "{name}"
        );
        assert_eq!(open(&dir.0).err(), Some(Error::Validation("unsafe_path")));
        assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
    }
}

#[test]
fn a_link_that_appears_after_opening_is_refused_for_a_conversation() {
    let (dir, outside) = (Scratch::new("latelink"), Scratch::new("outside"));
    let _workspace = create(&dir.0, plain("x")).unwrap();
    assert!(session_dir(&dir.0, "thread-1").is_ok());
    for id in ["", "..", "../..", "a/b", "/tmp", r"C:\Users"] {
        assert!(session_dir(&dir.0, id).is_err(), "{id}");
    }
    let at = dir.0.join(DIR).join(SESSIONS);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside.0, &at);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&outside.0, &at);
    if made.is_err() {
        return; // this account may not create links here; the Linux run covers it
    }
    assert_eq!(
        session_dir(&dir.0, "thread-1").err(),
        Some(Error::Validation("unsafe_path"))
    );
}

#[test]
fn a_link_at_the_name_of_a_file_is_replaced_and_never_written_through() {
    let (dir, outside) = (Scratch::new("replace"), Scratch::new("outside"));
    let (target, at) = (outside.0.join("precious.json"), dir.0.join("client.json"));
    fs::write(&target, "keep").unwrap();
    replace_file(&at, b"first").unwrap();
    assert_eq!(fs::read_to_string(&at).unwrap(), "first");
    fs::remove_file(&at).unwrap();
    if !link(&target, &at) {
        return; // this account may not create links here; the Linux run covers it
    }
    replace_file(&at, b"second").unwrap();
    assert_eq!(fs::read_to_string(&at).unwrap(), "second");
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
}

#[test]
fn a_snapshot_ignores_writes_made_while_it_reads() {
    let dir = Scratch::new("snapshot");
    let writer = create(&dir.0, plain("Source")).unwrap();
    let reader = Store::open_read_only(&db_path(&dir.0)).unwrap();
    let seen = reader
        .snapshot(|reader| {
            let before = reader.agents()?.len();
            writer.store.create_agent(agent_input("Late", "manager"))?;
            Ok((before, reader.agents()?.len()))
        })
        .unwrap();
    assert_eq!(seen, (0, 0));
    assert_eq!(reader.agents().unwrap().len(), 1);
}

#[test]
fn zoom_steps_through_the_levels_and_a_stored_value_snaps_to_one() {
    assert_eq!(step_zoom(100, true), 110);
    assert_eq!(step_zoom(100, false), 90);
    assert_eq!(step_zoom(200, true), 200);
    assert_eq!(step_zoom(50, false), 50);

    let dir = Scratch::new("registry-zoom");
    let file = dir.0.join("recent.json");
    fs::write(&file, r#"{"projects":[],"locale":null}"#).unwrap();
    assert_eq!(Registry::load_from(&file).zoom, 100);
    fs::write(&file, r#"{"projects":[],"locale":null,"zoom":1}"#).unwrap();
    assert_eq!(Registry::load_from(&file).zoom, 50);
    fs::write(&file, r#"{"projects":[],"locale":null,"zoom":120}"#).unwrap();
    assert_eq!(Registry::load_from(&file).zoom, 125);
}

#[test]
fn registry_defaults_theme_to_system_and_round_trips_preferences() {
    let dir = Scratch::new("registry-theme");
    let file = dir.0.join("recent.json");
    fs::write(&file, r#"{"projects":[],"locale":"en"}"#).unwrap();
    let loaded = Registry::load_from(&file);
    assert_eq!(loaded.locale.as_deref(), Some("en"));
    assert_eq!(loaded.theme, ThemePreference::System);
    assert!(loaded.send_with_enter);
    assert!(loaded.project_memory);
    assert!(loaded.check_updates_on_startup);
    assert!(loaded.show_release_notes_after_update);
    assert_eq!(loaded.last_seen_version, None);
    assert!(loaded.remember_window);
    assert_eq!(loaded.window_bounds, None);

    for pref in ThemePreference::ALL {
        let bounds = gpui_kit::Bounds::new(
            gpui_kit::point(gpui_kit::px(-1600.0), gpui_kit::px(40.0)),
            gpui_kit::size(gpui_kit::px(900.0), gpui_kit::px(650.0)),
        );
        let reg = Registry {
            theme: pref,
            remember_window: false,
            window_bounds: Some(gpui_kit::WindowBounds::Maximized(bounds).into()),
            send_with_enter: false,
            project_memory: false,
            check_updates_on_startup: false,
            show_release_notes_after_update: false,
            last_seen_version: Some("0.1.0".to_owned()),
            ..Default::default()
        };
        reg.save_to(&file).unwrap();
        let round = Registry::load_from(&file);
        assert_eq!(round.theme, pref);
        assert!(!round.remember_window);
        assert_eq!(round.window_bounds, reg.window_bounds);
        assert!(!round.send_with_enter);
        assert!(!round.project_memory);
        assert!(!round.check_updates_on_startup);
        assert!(!round.show_release_notes_after_update);
        assert_eq!(round.last_seen_version.as_deref(), Some("0.1.0"));
    }
}

#[test]
fn a_lock_dropped_a_moment_later_is_still_acquired_and_a_held_one_is_refused() {
    let dir = Scratch::new("lock-wait");
    fs::create_dir_all(dir.0.join(DIR)).unwrap();
    let held = acquire_lock(&dir.0).unwrap();
    assert!(matches!(acquire_lock(&dir.0), Err(Error::Locked)));
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
    });
    assert!(acquire_lock(&dir.0).is_ok());
    release.join().unwrap();
}

#[test]
fn windows_verbatim_prefixes_including_unc_are_stripped() {
    assert_eq!(strip_windows_verbatim_str(r"\\?\B:\Projeto"), r"B:\Projeto");
    assert_eq!(
        strip_windows_verbatim_str(r"\\?\UNC\SERVIDOR\pasta\Projeto"),
        r"\\SERVIDOR\pasta\Projeto"
    );
    assert_eq!(
        strip_windows_verbatim_str(r"\\?\unc\server\share\sub"),
        r"\\server\share\sub"
    );
    // Non-drive, non-UNC verbatim paths (such as volume GUIDs) stay intact.
    assert_eq!(
        strip_windows_verbatim_str(r"\\?\Volume{1234}\foo"),
        r"\\?\Volume{1234}\foo"
    );
    // Multi-byte UTF-8 and device/empty UNC tails never panic or become device paths.
    assert_eq!(strip_windows_verbatim_str(r"\\?\aéé"), r"\\?\aéé");
    assert_eq!(strip_windows_verbatim_str(r"\\?\UNC\"), r"\\?\UNC\");
    assert_eq!(
        strip_windows_verbatim_str(r"\\?\UNC\.\PhysicalDrive0"),
        r"\\?\UNC\.\PhysicalDrive0"
    );
    assert_eq!(strip_windows_verbatim_str(r"\\?\UNC\?"), r"\\?\UNC\?");
    assert_eq!(strip_windows_verbatim_str(r"\\?\1:\foo"), r"\\?\1:\foo");
    assert_eq!(
        strip_windows_verbatim_str(r"\\SERVIDOR\pasta\Projeto"),
        r"\\SERVIDOR\pasta\Projeto"
    );
    assert_eq!(
        strip_windows_verbatim_str("/home/user/repo"),
        "/home/user/repo"
    );

    // Legacy recent.json entries saved with \\?\UNC\ migrate on load without duplicates.
    let dir = Scratch::new("unc-registry");
    let file = dir.0.join("recent.json");
    let raw = serde_json::json!({
        "locale": null,
        "projects": [
            {"path": r"\\?\UNC\SRV\share\App", "name": "App", "last_opened": "2026-01-01T00:00:00Z"},
            {"path": r"\\SRV\share\App", "name": "App", "last_opened": "2026-01-01T00:00:00Z"}
        ],
        "open_projects": [r"\\?\UNC\SRV\share\App", r"\\SRV\share\App"],
        "selected_project": r"\\?\UNC\SRV\share\App"
    });
    fs::write(&file, raw.to_string()).unwrap();
    let loaded = Registry::load_from(&file);
    assert_eq!(loaded.projects.len(), 1);
    assert_eq!(loaded.projects[0].path, r"\\SRV\share\App");
    assert_eq!(
        loaded.open_projects,
        vec![PathBuf::from(r"\\SRV\share\App")]
    );
    assert_eq!(
        loaded.selected_project,
        Some(PathBuf::from(r"\\SRV\share\App"))
    );
}
