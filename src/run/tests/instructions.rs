use super::*;

#[test]
fn workflow_runs_keep_instruction_content_from_preparation() {
    let mut rig = Rig::new();
    let profile = worker(rig.store());
    let task = rig.store().create_task(task_input("Instructions")).unwrap();
    let flow = rig
        .store()
        .create_flow(FlowInput {
            name: "Instructions".into(),
            description: String::new(),
            nodes: vec![agent("a", &profile, &[])],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let mut instruction = AgentInstruction {
        id: "instruction-conventions".into(),
        name: "Conventions".into(),
        description: String::new(),
        content: "SNAPSHOT_INSTRUCTION: preserve the public API.".into(),
        activation: SkillActivation::Global,
        enabled: true,
        priority: 0,
        version: 1,
        created_at: task.created_at.clone(),
        updated_at: task.created_at.clone(),
        versions: vec![],
    };
    let (run, _) = prepare_with_guidance(
        rig.store(),
        rig.store(),
        rig.fake.vcs(),
        &fake::ready_providers(),
        &[],
        std::slice::from_ref(&instruction),
        RunTaskSource::Existing(task.id),
        &flow.id,
        None,
    )
    .unwrap();
    instruction.content = "CHANGED_INSTRUCTION".into();
    instruction.enabled = false;
    instruction.version += 1;
    let saved = rig.run(&run.id);
    let mut document = serde_json::to_value(&saved).unwrap();
    document.as_object_mut().unwrap().remove("instructions");
    let without_instructions: Run = serde_json::from_value(document).unwrap();
    assert!(without_instructions.instructions.is_empty());
    assert_eq!(saved.instructions.len(), 1);
    assert_ne!(saved.instructions[0].content, instruction.content);
    assert_eq!(saved.instructions[0].version, 1);

    rig.send(Command::Begin(run.id.clone()));
    assert_eq!(rig.run(&run.id).status, RunStatus::Succeeded);
    let prompts = rig.fake.briefed.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].1.contains("SNAPSHOT_INSTRUCTION"));
    assert!(!prompts[0].1.contains("CHANGED_INSTRUCTION"));
}
