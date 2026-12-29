use super::*;
use crate::store::tests::{agent_input, memory};

fn input(name: &str, activation: SkillActivation) -> AgentInstructionInput {
    AgentInstructionInput {
        name: name.into(),
        description: "Keep changes focused.".into(),
        content: "Preserve unrelated work.".into(),
        activation,
        priority: 0,
    }
}

#[test]
fn crud_validation_versioning_and_independent_copies() {
    let store = memory();
    let first = store
        .create_instruction(input("  Review  ", SkillActivation::Global))
        .unwrap();
    assert_eq!(first.name, "Review");
    assert_eq!(first.version, 1);
    assert_eq!(store.instructions().unwrap(), vec![first.clone()]);
    let unchanged = store
        .update_instruction(&first.id, AgentInstructionInput::from_instruction(&first))
        .unwrap();
    assert_eq!(first, unchanged);
    let mut edited = AgentInstructionInput::from_instruction(&first);
    edited.content = "  Different\r\ntext.  ".into();
    let changed = store.update_instruction(&first.id, edited).unwrap();
    assert_eq!(changed.content, "Different\ntext.");
    assert_eq!(changed.version, 2);
    let copy = store
        .create_instruction(AgentInstructionInput::from_instruction(&changed))
        .unwrap();
    assert_ne!(copy.id, changed.id);
    assert_eq!(copy.version, 1);
    let disabled = store.set_instruction_enabled(&first.id, false).unwrap();
    assert_eq!(disabled.version, 3);
    assert!(!disabled.enabled);
    assert_eq!(
        disabled.versions.last().unwrap().change,
        SkillChange::Disabled
    );
    assert_eq!(
        store.set_instruction_enabled(&first.id, false).unwrap(),
        disabled
    );
    store.delete_instruction(&first.id).unwrap();
    assert_eq!(store.instructions().unwrap(), vec![copy]);

    for (name, content, activation, code) in [
        (
            "".to_owned(),
            "text".to_owned(),
            SkillActivation::Global,
            "instruction_name_required",
        ),
        (
            "a".repeat(121),
            "text".to_owned(),
            SkillActivation::Global,
            "instruction_name_too_long",
        ),
        (
            "Rule".to_owned(),
            "  ".to_owned(),
            SkillActivation::Global,
            "instruction_content_required",
        ),
        (
            "Rule".to_owned(),
            "a".repeat(16_001),
            SkillActivation::Global,
            "instruction_content_too_long",
        ),
        (
            "Rule".to_owned(),
            "text".to_owned(),
            SkillActivation::ByRole {
                roles: vec![" ".into()],
            },
            "instruction_roles_required",
        ),
    ] {
        let mut candidate = input(&name, activation);
        candidate.content = content;
        assert_eq!(
            store.create_instruction(candidate).unwrap_err(),
            Error::Validation(code)
        );
    }
    let mut candidate = input(
        "Unicode",
        SkillActivation::ByRole {
            roles: vec![" Reviewer ".into(), "Reviewer".into()],
        },
    );
    candidate.content = "á".repeat(16_000);
    candidate.description = "á".repeat(301);
    candidate.priority = i32::MAX;
    let clean = store.create_instruction(candidate).unwrap();
    assert_eq!(clean.content.chars().count(), 16_000);
    assert_eq!(clean.description.chars().count(), 300);
    assert_eq!(clean.priority, 1000);
    assert_eq!(
        clean.activation,
        SkillActivation::ByRole {
            roles: vec!["Reviewer".into()]
        }
    );
}

#[test]
fn profile_and_conversation_overrides_are_normalized_and_backward_compatible() {
    let store = memory();
    let mut agent = agent_input("Worker", "worker");
    agent.instruction_ids = vec![" shared ".into(), "shared".into(), "chosen".into()];
    agent.excluded_instruction_ids = vec!["shared".into(), "shared".into()];
    let profile = store.create_agent(agent).unwrap();
    assert_eq!(profile.instruction_ids, vec!["chosen"]);
    assert_eq!(profile.excluded_instruction_ids, vec!["shared"]);
    let mut document = serde_json::to_value(&profile).unwrap();
    let object = document.as_object_mut().unwrap();
    object.remove("instruction_ids");
    object.remove("excluded_instruction_ids");
    let old_profile: AgentProfile = serde_json::from_value(document).unwrap();
    assert!(old_profile.instruction_ids.is_empty());
    assert!(old_profile.excluded_instruction_ids.is_empty());

    let thread = store
        .create_thread(ThreadCreate {
            profile_id: profile.id,
            title: None,
            model_override: None,
            location: ExecutionLocation::Local,
            task_id: None,
            skill_overrides: ThreadSkillOverrides::default(),
            instruction_overrides: ThreadSkillOverrides::default(),
            permission_mode: None,
            ..Default::default()
        })
        .unwrap();
    let mut document = serde_json::to_value(&thread).unwrap();
    document
        .as_object_mut()
        .unwrap()
        .remove("instruction_overrides");
    let old_thread: Thread = serde_json::from_value(document).unwrap();
    assert!(old_thread.instruction_overrides.is_empty());
    let changed = store
        .update_thread_instructions(
            &thread.id,
            ThreadSkillOverrides {
                include: vec![" chosen ".into(), "chosen".into(), "blocked".into()],
                exclude: vec![" blocked ".into()],
            },
        )
        .unwrap();
    assert_eq!(changed.instruction_overrides.include, vec!["chosen"]);
    assert_eq!(changed.instruction_overrides.exclude, vec!["blocked"]);
    let mut running = changed.clone();
    running.status = ThreadStatus::Running;
    store.save_thread(&running).unwrap();
    assert_eq!(
        store
            .update_thread_instructions(&thread.id, ThreadSkillOverrides::default())
            .unwrap_err(),
        Error::Validation("thread_active")
    );
    store.save_thread(&changed).unwrap();
    store.archive_thread(&thread.id).unwrap();
    assert_eq!(
        store
            .update_thread_instructions(&thread.id, ThreadSkillOverrides::default())
            .unwrap_err(),
        Error::Validation("thread_archived")
    );
}
