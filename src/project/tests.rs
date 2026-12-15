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
        defaults: false,
        default_provider: None,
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
}

#[test]
fn defaults_are_seeded_unless_the_agents_are_copied() {
    let (a, b, c) = (
        Scratch::new("src"),
        Scratch::new("with"),
        Scratch::new("copied"),
    );
    let with_defaults = |name: &str, copy| CreateRequest {
        defaults: true,
        copy,
        ..plain(name)
    };
    let seeded = create(&b.0, with_defaults("Fresh", None)).unwrap();
    assert_eq!(seeded.store.agents().unwrap().len(), 3);
    assert_eq!(seeded.store.flows().unwrap().len(), 1);

    let _source = source_project(&a);
    let copy = |sections| CopyRequest {
        source: a.0.clone(),
        sections,
    };
    let copied = create(
        &c.0,
        with_defaults("Copy", Some(copy(vec![Section::Agents]))),
    )
    .unwrap();
    assert_eq!(copied.store.agents().unwrap().len(), 1);
    assert!(copied.store.flows().unwrap().is_empty());
}

#[test]
fn defaults_seed_selected_provider_and_optional_denied_paths_opt_in() {
    let default_policy = ToolPolicy::default();

    // 1. Codex defaults without opt-in keep strict ToolPolicy::default().
    let codex_strict = Scratch::new("seed-codex-strict");
    let ws = create(
        &codex_strict.0,
        CreateRequest {
            defaults: true,
            default_provider: Some(crate::run::agent::Client::Codex),
            clear_denied_paths: false,
            ..plain("CodexStrict")
        },
    )
    .unwrap();
    let agents = ws.store.agents().unwrap();
    assert!(agents.iter().all(|a| a.model_policy.provider == "codex"));
    assert!(agents.iter().all(|a| a.model_policy.model == "default"));
    let builder = agents.iter().find(|a| a.name == "Builder").unwrap();
    assert!(builder.permissions.filesystem.write && builder.permissions.filesystem.delete);
    assert_eq!(ws.store.tool_policy().unwrap(), default_policy);

    // 2. Codex defaults with opt-in clear_denied_paths clear only denied_paths.
    let codex_ready = Scratch::new("seed-codex-ready");
    let ws = create(
        &codex_ready.0,
        CreateRequest {
            defaults: true,
            default_provider: Some(crate::run::agent::Client::Codex),
            clear_denied_paths: true,
            ..plain("CodexReady")
        },
    )
    .unwrap();
    let policy = ws.store.tool_policy().unwrap();
    assert!(policy.denied_paths.is_empty());
    assert_eq!(policy.denied_commands, default_policy.denied_commands);
    assert_eq!(policy.network_mode, NetworkMode::Disabled);

    // 3. Antigravity defaults set delete=false on Builder and respect opt-in.
    let agy_ready = Scratch::new("seed-agy-ready");
    let ws = create(
        &agy_ready.0,
        CreateRequest {
            defaults: true,
            default_provider: Some(crate::run::agent::Client::Antigravity),
            clear_denied_paths: true,
            ..plain("AgyReady")
        },
    )
    .unwrap();
    let agents = ws.store.agents().unwrap();
    assert!(
        agents
            .iter()
            .all(|a| a.model_policy.provider == "antigravity" && a.model_policy.model == "default")
    );
    let builder = agents.iter().find(|a| a.name == "Builder").unwrap();
    assert!(builder.permissions.filesystem.write && !builder.permissions.filesystem.delete);
    assert!(ws.store.tool_policy().unwrap().denied_paths.is_empty());

    // 4. clear_denied_paths is ignored for Claude Code and when ToolPolicy is copied.
    let claude = Scratch::new("seed-claude-strict");
    let ws = create(
        &claude.0,
        CreateRequest {
            defaults: true,
            default_provider: Some(crate::run::agent::Client::ClaudeCode),
            clear_denied_paths: true,
            ..plain("ClaudeStrict")
        },
    )
    .unwrap();
    assert_eq!(ws.store.tool_policy().unwrap(), default_policy);

    let src = Scratch::new("seed-src");
    let _source = source_project(&src);
    let copied_policy = Scratch::new("seed-copied-policy");
    let ws = create(
        &copied_policy.0,
        CreateRequest {
            defaults: true,
            default_provider: Some(crate::run::agent::Client::Codex),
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
    let manager = store
        .create_agent(agent_input("Manager", "manager"))
        .unwrap();
    store
        .update_agent(
            &manager.id,
            AgentInput {
                description: "edited".into(),
                ..AgentInput::from_profile(&manager)
            },
        )
        .unwrap();
    let mut node = FlowNode::new("manager", NodeKind::Agent);
    node.profile_id = Some(manager.id.clone());
    let flow = FlowInput {
        name: "Flow".into(),
        description: String::new(),
        nodes: vec![node],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    };
    store.create_flow(flow).unwrap();
    store
        .save_budget(&Budget {
            max_cost_per_task: 42.0,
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
        defaults: false,
        default_provider: None,
        clear_denied_paths: false,
    }
}

#[test]
fn copy_takes_settings_by_value_and_leaves_everything_else() {
    let (a, b) = (Scratch::new("src"), Scratch::new("dst"));
    let source = source_project(&a); // still open: its lock is held and the database is in use
    let dest = create(&b.0, copy_all(&a)).unwrap();

    let agents = dest.store.agents().unwrap();
    let original = source.store.agents().unwrap();
    assert_eq!(original[0].version, 2);
    assert_eq!(
        (
            agents.len(),
            agents[0].id.clone(),
            agents[0].version,
            agents[0].versions.len()
        ),
        (1, original[0].id.clone(), 1, 1)
    );
    let flows = dest.store.flows().unwrap();
    assert_eq!((flows.len(), flows[0].version), (1, 1));
    assert_eq!(
        flows[0].nodes[0].profile_id.as_deref(),
        Some(agents[0].id.as_str())
    );
    assert_eq!(dest.store.budget().unwrap().max_cost_per_task, 42.0);
    assert_eq!(
        dest.store.tool_policy().unwrap().network_mode,
        NetworkMode::Restricted
    );

    assert!(dest.store.tasks().unwrap().is_empty());
    assert_ne!(dest.info.id, source.info.id);
    assert_eq!(Path::new(&dest.info.path), b.0);

    // The copy is independent of its source.
    let mut edit = AgentInput::from_profile(&agents[0]);
    edit.description = "changed in the copy".into();
    dest.store.update_agent(&agents[0].id, edit).unwrap();
    assert_eq!(source.store.agents().unwrap()[0].description, "edited");
}

#[test]
fn tools_are_copied_with_the_policy_and_agents_lose_ids_that_would_dangle() {
    let (a, b, c) = (
        Scratch::new("src"),
        Scratch::new("dst-all"),
        Scratch::new("dst-agents"),
    );
    let source = source_project(&a);
    let mut policy = source.store.tool_policy().unwrap();
    policy.tools.push(Tool {
        id: String::new(),
        name: "Tests".into(),
        description: "Runs the tests".into(),
        command: "cargo test".into(),
        enabled: true,
    });
    let tool_id = source.store.save_tool_policy(&policy).unwrap().tools[0]
        .id
        .clone();
    let agent = source.store.agents().unwrap().remove(0);
    let mut edit = AgentInput::from_profile(&agent);
    edit.permissions.tools = vec![tool_id.clone()];
    source.store.update_agent(&agent.id, edit).unwrap();

    let all = create(&b.0, copy_all(&a)).unwrap();
    assert_eq!(all.store.tool_policy().unwrap().tools[0].id, tool_id);
    assert_eq!(all.store.agents().unwrap()[0].permissions.tools, [tool_id]);

    let request = CreateRequest {
        name: "Agents".into(),
        description: String::new(),
        copy: Some(CopyRequest {
            source: a.0.clone(),
            sections: vec![Section::Agents],
        }),
        defaults: false,
        default_provider: None,
        clear_denied_paths: false,
    };
    let agents = create(&c.0, request).unwrap();
    assert!(agents.store.tool_policy().unwrap().tools.is_empty());
    assert!(
        agents.store.agents().unwrap()[0]
            .permissions
            .tools
            .is_empty()
    );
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
        defaults: false,
        default_provider: None,
        clear_denied_paths: false,
    };
    let dest = create(&b.0, request).unwrap();
    assert_eq!(dest.store.budget().unwrap().max_cost_per_task, 42.0);
    assert_eq!(dest.store.tool_policy().unwrap(), ToolPolicy::default());
    assert!(dest.store.agents().unwrap().is_empty());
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
        defaults: false,
        default_provider: None,
        clear_denied_paths: false,
    };
    let cases = [
        (
            with(vec![Section::Flows], &a.0),
            Error::Validation("agents_required"),
        ),
        (with(vec![], &a.0), Error::Validation("sections_required")),
        (
            with(vec![Section::Agents], &b.0.join("nowhere")),
            Error::NotFound,
        ),
        (with(vec![Section::Agents], &plain_dir.0), Error::NotFound), // a directory, but not a project
        (
            with(vec![Section::Agents], &b.0),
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
        max_agent_runs: 0,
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
        defaults: false,
        default_provider: None,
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
    assert_eq!(loaded.theme, ThemePreference::System);
    assert!(loaded.send_with_enter);
    assert!(loaded.project_memory);
    assert!(loaded.check_updates_on_startup);
    assert!(loaded.show_release_notes_after_update);
    assert_eq!(loaded.last_seen_version, None);

    for pref in ThemePreference::ALL {
        let reg = Registry {
            theme: pref,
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
