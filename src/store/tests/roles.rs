use std::path::Path;

use super::*;

fn put_role(store: &Store, id: &str, name: &str, description: &str) {
    let role = AgentRole {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        updated_at: store.now().unwrap(),
    };
    store.put(ROLE, id, &role).unwrap();
}

fn put_agent(store: &Store, name: &str, role: &str, preset: &str, custom: Option<&str>) -> String {
    let mut agent = store.create_agent(agent_input(name, "worker")).unwrap();
    agent.role = role.into();
    agent.instructions.preset = preset.into();
    agent.instructions.custom = custom.map(str::to_owned);
    store.put(AGENT, &agent.id, &agent).unwrap();
    agent.id
}

fn names(store: &Store) -> Vec<(String, String, String)> {
    let mut roles: Vec<_> = store
        .roles()
        .unwrap()
        .into_iter()
        .map(|r| (r.id, r.name, r.description))
        .collect();
    roles.sort();
    roles
}

fn roles_of(activation: &SkillActivation) -> Vec<&str> {
    match activation {
        SkillActivation::ByRole { roles } => roles.iter().map(String::as_str).collect(),
        other => panic!("unexpected activation {other:?}"),
    }
}

fn reopen(path: &Path) -> Store {
    Store::open_app(path).unwrap()
}

#[test]
fn colliding_legacy_names_keep_lowercase_first_then_id_and_skip_reserved_suffixes() {
    let dir = crate::project::tests::Scratch::new("app-role-collisions");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    put_role(&store, "role-b", "ÉDITEUR", "upper");
    put_role(&store, "role-a", "Éditeur", "title");
    put_role(&store, "role-z", "éditeur", "lower");
    put_role(&store, "role-x", "éditeur-2", "reserved");
    put_role(&store, "role-m", "Straße", "alone");
    drop(store);

    let expected = vec![
        ("role-a".into(), "éditeur-3".into(), "title".into()),
        ("role-b".into(), "éditeur-4".into(), "upper".into()),
        ("role-m".into(), "straße".into(), "alone".into()),
        ("role-x".into(), "éditeur-2".into(), "reserved".into()),
        ("role-z".into(), "éditeur".into(), "lower".into()),
    ];
    for _ in 0..2 {
        assert_eq!(names(&reopen(&path)), expected);
    }
}

#[test]
fn without_a_lowercase_original_the_lowest_id_keeps_the_name_and_suffixes_fit_the_limit() {
    let dir = crate::project::tests::Scratch::new("app-role-collisions-limit");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    let long = "É".repeat(MAX_ROLE_NAME);
    put_role(&store, "role-2", &long, "");
    put_role(&store, "role-1", &long, "");
    put_role(&store, "role-0", &"é".repeat(MAX_ROLE_NAME - 1), "");
    put_role(&store, "role-3", "Aa", "");
    put_role(&store, "role-4", "aA", "");
    drop(store);

    let saved = names(&reopen(&path));
    let name = |id: &str| saved.iter().find(|r| r.0 == id).unwrap().1.clone();
    assert_eq!(name("role-1"), "é".repeat(MAX_ROLE_NAME));
    assert_eq!(
        name("role-2"),
        format!("{}-2", "é".repeat(MAX_ROLE_NAME - 2))
    );
    assert_eq!(name("role-0"), "é".repeat(MAX_ROLE_NAME - 1));
    assert_eq!(name("role-3"), "aa");
    assert_eq!(name("role-4"), "aa-2");
    assert!(saved.iter().all(|r| r.1.chars().count() <= MAX_ROLE_NAME));
}

#[test]
fn references_follow_the_exact_original_name_and_fall_back_to_the_canonical_one() {
    let dir = crate::project::tests::Scratch::new("app-role-collision-refs");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    put_role(&store, "role-z", "éditeur", "");
    put_role(&store, "role-a", "Éditeur", "");
    put_role(&store, "role-b", "ÉDITEUR", "");
    let title = put_agent(&store, "Title", "Éditeur", "Éditeur", None);
    let upper = put_agent(
        &store,
        "Upper",
        "ÉDITEUR",
        "Review text.",
        Some("Be brief."),
    );
    let lower = put_agent(&store, "Lower", "éditeur", "éditeur", None);
    let loose = put_agent(&store, "Loose", "ÉdItEUR", "ÉdItEUR", None);
    let cross = put_agent(&store, "Cross", "éditeur", "Éditeur", None);
    let orphan = put_agent(&store, "Orphan", "Reader", "Reader", None);
    let activation = SkillActivation::ByRole {
        roles: ["Éditeur", "ÉDITEUR", "éditeur", "ÉdItEUR", "Other"]
            .map(String::from)
            .into(),
    };
    let skill = store
        .create_skill(
            SkillInput {
                name: "Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check.".into(),
                activation: activation.clone(),
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    let instruction = store
        .create_instruction(AgentInstructionInput {
            name: "Rules".into(),
            description: String::new(),
            content: "Keep headings.".into(),
            activation,
            priority: 0,
        })
        .unwrap();
    drop(store);

    for _ in 0..2 {
        let store = reopen(&path);
        let agent = |id: &str| store.agent(id).unwrap();
        let check = |id: &str, role: &str, preset: &str, custom: Option<&str>| {
            let a = agent(id);
            assert_eq!(a.role, role);
            assert_eq!(a.instructions.preset, preset);
            assert_eq!(a.instructions.custom.as_deref(), custom);
        };
        check(&title, "éditeur-2", "éditeur-2", None);
        check(
            &upper,
            "éditeur-3",
            "éditeur-3",
            Some("Review text.\n\nBe brief."),
        );
        check(&lower, "éditeur", "éditeur", None);
        check(&loose, "éditeur", "éditeur", None);
        check(&cross, "éditeur", "éditeur", Some("Éditeur"));
        check(&orphan, "reader", "Reader", None);
        let expected = ["éditeur-2", "éditeur-3", "éditeur", "Other"];
        assert_eq!(
            roles_of(&store.skill(&skill.id).unwrap().activation),
            expected
        );
        let item = store.instruction(&instruction.id).unwrap();
        assert_eq!(roles_of(&item.activation), expected);
    }
}

#[test]
fn already_normalized_references_to_an_ambiguous_name_stay_canonical() {
    let dir = crate::project::tests::Scratch::new("app-role-ambiguous-refs");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    put_role(&store, "role-a", "Éditeur", "");
    put_role(&store, "role-b", "ÉDITEUR", "");
    let id = put_agent(&store, "Editor", "éditeur", "éditeur", Some("Notes."));
    let skill = store
        .create_skill(
            SkillInput {
                name: "Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check.".into(),
                activation: SkillActivation::ByRole {
                    roles: vec!["éditeur".into()],
                },
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    drop(store);

    for _ in 0..2 {
        let store = reopen(&path);
        let saved: Vec<_> = names(&store).into_iter().map(|r| r.1).collect();
        assert_eq!(saved, ["éditeur", "éditeur-2"]);
        let agent = store.agent(&id).unwrap();
        assert_eq!(agent.role, "éditeur");
        assert_eq!(agent.instructions.preset, "éditeur");
        assert_eq!(agent.instructions.custom.as_deref(), Some("Notes."));
        assert_eq!(
            roles_of(&store.skill(&skill.id).unwrap().activation),
            ["éditeur"]
        );
    }
}

#[test]
fn names_that_lowercase_into_more_than_the_limit_are_bounded_and_references_follow() {
    let dir = crate::project::tests::Scratch::new("app-role-expanding");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    // `İ` lowercases to two characters, so this name doubles in length.
    let wide = "İ".repeat(MAX_ROLE_NAME);
    let expanded = wide.to_lowercase();
    let base: String = expanded.chars().take(MAX_ROLE_NAME).collect();
    put_role(&store, "role-a", &wide, "wide");
    put_role(&store, "role-b", &base, "already bounded");
    put_role(&store, "role-c", &wide, "wide again");
    // This one expands to exactly the limit, so it is only lowercased.
    let fits = format!("AB{}", "İ".repeat((MAX_ROLE_NAME - 2) / 2));
    put_role(&store, "role-s", &fits, "fits");
    let exact = put_agent(&store, "Exact", &wide, &wide, None);
    let canonical = put_agent(&store, "Canonical", &expanded, &expanded, None);
    let bounded = put_agent(&store, "Bounded", &base, &base, None);
    let short = put_agent(&store, "Short", &fits, "", None);
    let activation = SkillActivation::ByRole {
        roles: vec![wide.clone(), expanded.clone()],
    };
    let skill = store
        .create_skill(
            SkillInput {
                name: "Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check.".into(),
                activation,
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    drop(store);

    let head: String = base.chars().take(MAX_ROLE_NAME - 2).collect();
    let (second, third) = (format!("{head}-2"), format!("{head}-3"));
    for _ in 0..2 {
        let store = reopen(&path);
        let saved = names(&store);
        let name = |id: &str| saved.iter().find(|r| r.0 == id).unwrap().1.clone();
        assert_eq!(name("role-b"), base);
        assert_eq!(name("role-a"), second);
        assert_eq!(name("role-c"), third);
        assert_eq!(name("role-s"), fits.to_lowercase());
        assert!(saved.iter().all(|r| r.1.chars().count() <= MAX_ROLE_NAME));
        let role = |id: &str| store.agent(id).unwrap().role;
        assert_eq!(role(&exact), second);
        assert_eq!(store.agent(&exact).unwrap().instructions.preset, second);
        assert_eq!(role(&canonical), base);
        assert_eq!(role(&bounded), base);
        assert_eq!(role(&short), name("role-s"));
        assert_eq!(
            roles_of(&store.skill(&skill.id).unwrap().activation),
            [second.as_str(), base.as_str()]
        );
    }
}

#[test]
fn skills_and_instructions_are_left_alone_when_no_role_is_renamed() {
    let dir = crate::project::tests::Scratch::new("app-role-no-rename");
    let path = dir.0.join("saio-app.db");
    let store = Store::open_app_empty(&path).unwrap();
    put_role(&store, "role-r", "reader", "");
    let orphan = put_agent(&store, "Orphan", "Writer", "Writer", None);
    let mut skill = store
        .create_skill(
            SkillInput {
                name: "Checklist".into(),
                description: String::new(),
                category: String::new(),
                tags: vec![],
                content: "Check.".into(),
                activation: SkillActivation::Global,
                priority: 0,
            },
            SkillChange::Created,
        )
        .unwrap();
    // A hand-edited list that the role migration would otherwise deduplicate.
    skill.activation = SkillActivation::ByRole {
        roles: vec!["Reader".into(), "reader".into()],
    };
    store.put(SKILL, &skill.id, &skill).unwrap();
    drop(store);

    let store = reopen(&path);
    assert_eq!(
        roles_of(&store.skill(&skill.id).unwrap().activation),
        ["Reader", "reader"]
    );
    let agent = store.agent(&orphan).unwrap();
    assert_eq!(agent.role, "writer");
    assert_eq!(agent.instructions.preset, "Writer");
}

#[test]
fn a_failed_normalization_keeps_every_saved_name() {
    let dir = crate::project::tests::Scratch::new("app-role-collision-rollback");
    let store = Store::open_app_empty(&dir.0.join("saio-app.db")).unwrap();
    put_role(&store, "role-a", "Éditeur", "");
    put_role(&store, "role-b", "ÉDITEUR", "");
    let before = names(&store);
    store.put_raw(AGENT, "broken", "not json");

    assert!(store.normalize_role_names().is_err());
    assert_eq!(names(&store), before);

    store.remove(AGENT, "broken").unwrap();
    store.normalize_role_names().unwrap();
    let saved: Vec<_> = names(&store).into_iter().map(|r| r.1).collect();
    assert_eq!(saved, ["éditeur", "éditeur-2"]);
}
