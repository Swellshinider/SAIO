//! Phase 1 tests: immutable workflow version snapshots and per-project activation bindings.

use std::collections::BTreeMap;

use super::*;
use crate::project::{self, CopyRequest, CreateRequest, tests::Scratch};
use crate::store::bindings::flow_version_key;

fn simple_flow(name: &str, description: &str) -> FlowInput {
    let node = FlowNode::new("step", NodeKind::Join);
    FlowInput {
        name: name.to_owned(),
        description: description.to_owned(),
        nodes: vec![node],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    }
}

#[test]
fn global_versions_pin_independently_per_project_and_ignore_later_global_saves() {
    let app = memory();
    let proj_a = memory();
    let proj_b = memory();

    let v1 = app
        .create_flow(simple_flow("Release", "Version 1"))
        .unwrap();
    assert_eq!(v1.version, 1);
    assert!(app.flow_version(&v1.id, 1).unwrap().is_some());

    let v2 = app
        .save_flow(&v1.id, simple_flow("Release", "Version 2"))
        .unwrap();
    assert_eq!(v2.version, 2);
    assert!(app.flow_version(&v1.id, 2).unwrap().is_some());

    // Project B pins v1, Project A pins v2.
    proj_b.activate_workflow_version(&app, &v1.id, 1).unwrap();
    proj_a.activate_workflow_version(&app, &v1.id, 2).unwrap();

    // Save v3 globally: neither project changes its active version.
    let v3 = app
        .save_flow(&v1.id, simple_flow("Release", "Version 3"))
        .unwrap();
    assert_eq!(v3.version, 3);

    let resolved_a = proj_a.resolve_project_flow(&app, &v1.id).unwrap();
    let resolved_b = proj_b.resolve_project_flow(&app, &v1.id).unwrap();
    assert_eq!(
        (resolved_a.version, resolved_a.description.as_str()),
        (2, "Version 2")
    );
    assert_eq!(
        (resolved_b.version, resolved_b.description.as_str()),
        (1, "Version 1")
    );

    // Upgrading Project A to v3 keeps Project B on v1 and keeps A's existing concurrency limit.
    let mut binding_a = proj_a.workflow_binding(&v1.id).unwrap().unwrap();
    binding_a.max_concurrency = Some(2);
    binding_a
        .destination_bindings
        .insert("discord".into(), "dest-a".into());
    proj_a.save_workflow_binding(&binding_a).unwrap();

    let upgraded_a = proj_a.activate_workflow_version(&app, &v1.id, 3).unwrap();
    assert_eq!(upgraded_a.active_version, Some(3));
    assert_eq!(upgraded_a.max_concurrency, Some(2));
    assert_eq!(
        upgraded_a
            .destination_bindings
            .get("discord")
            .map(String::as_str),
        Some("dest-a")
    );
    assert_eq!(
        proj_b.resolve_project_flow(&app, &v1.id).unwrap().version,
        1
    );
}

#[test]
fn metadata_only_historical_version_is_flagged_and_refused_for_activation() {
    let app = memory();
    let proj = memory();

    let v1 = app.create_flow(simple_flow("Legacy", "First")).unwrap();
    let v2 = app
        .save_flow(&v1.id, simple_flow("Legacy", "Second"))
        .unwrap();
    assert_eq!(v2.version, 2);

    // Simulate a legacy database where v1 only has metadata in `versions`, no snapshot document.
    app.remove(FLOW_VERSION, &flow_version_key(&v1.id, 1))
        .unwrap();

    let statuses = app.flow_version_statuses(&v1.id).unwrap();
    let s1 = statuses.iter().find(|s| s.version.version == 1).unwrap();
    let s2 = statuses.iter().find(|s| s.version.version == 2).unwrap();
    assert!(!s1.has_content);
    assert!(s2.has_content);

    assert_eq!(
        proj.activate_workflow_version(&app, &v1.id, 1),
        Err(Error::Validation("version_content_unavailable"))
    );
    assert!(proj.workflow_binding(&v1.id).unwrap().is_none());
    assert!(proj.activate_workflow_version(&app, &v1.id, 2).is_ok());
}

#[test]
fn copy_from_excludes_destination_bindings_and_workflow_activations() {
    let src_dir = Scratch::new("copy-src-bindings");
    let dst_dir = Scratch::new("copy-dst-bindings");

    let src = project::create(
        &src_dir.0,
        CreateRequest {
            name: "Source".into(),
            description: String::new(),
            copy: None,
            clear_denied_paths: false,
        },
    )
    .unwrap();

    let mut dests = BTreeMap::new();
    dests.insert("discord".into(), "webhook-secret-ref".into());
    src.store
        .save_workflow_binding(&ProjectWorkflowBinding {
            flow_id: "flow-1".into(),
            active_version: Some(2),
            max_concurrency: Some(3),
            destination_bindings: dests,
            updated_at: String::new(),
        })
        .unwrap();
    let src_budget = src.store.budget().unwrap();
    drop(src);

    let dst = project::create(
        &dst_dir.0,
        CreateRequest {
            name: "Dest".into(),
            description: String::new(),
            copy: Some(CopyRequest {
                source: src_dir.0.clone(),
                sections: vec![Section::Budget, Section::ToolPolicy],
            }),
            clear_denied_paths: false,
        },
    )
    .unwrap();

    assert_eq!(dst.store.budget().unwrap(), src_budget);
    assert!(dst.store.workflow_bindings().unwrap().is_empty());
}

fn stored_run(id: &str) -> Run {
    Run {
        id: id.into(),
        branch: String::new(),
        run_branch_created: false,
        base_commit: String::new(),
        base_branch: String::new(),
        task: None,
        run_inputs: BTreeMap::new(),
        trigger: RunTriggerMeta::default(),
        workspace_mode: WorkspaceMode::DirectorySnapshot,
        file_changes: Vec::new(),
        nodes: Vec::new(),
        rework_loops: Vec::new(),
        condition_loops: Default::default(),
        rework_notes: Vec::new(),
        plan_revisions: Vec::new(),
        flow: WorkflowDefinition {
            id: "f1".into(),
            name: "F".into(),
            description: String::new(),
            version: 1,
            nodes: Vec::new(),
            rework_edges: Vec::new(),
            data_edges: Vec::new(),
            settings: FlowSettings::default(),
            updated_at: String::new(),
            versions: Vec::new(),
            layout: BTreeMap::new(),
        },
        profiles: Vec::new(),
        skills: Vec::new(),
        instructions: Vec::new(),
        budget: Budget::default(),
        tool_policy: ToolPolicy::default(),
        endpoints: Default::default(),
        status: RunStatus::Running,
        totals: RunTotals::default(),
        budget_noticed: false,
        budget_approval: None,
        effects: Vec::new(),
        cause: None,
        created_at: String::new(),
        updated_at: String::new(),
        finished_at: None,
    }
}

/// Records written before the workflow debugger was taken out still open.
#[test]
fn records_with_debugger_fields_still_load() {
    let mut run = serde_json::to_value(stored_run("r1")).unwrap();
    run["debug"] = serde_json::json!({"enabled": true, "breakpoints": ["a"], "step_mode": true});
    run["effects"] = serde_json::json!([{"id": "eff-1", "status": "simulated"}]);
    let run: Run = serde_json::from_value(run).unwrap();
    assert_eq!(run.effects[0].status, EffectStatus::Simulated);

    let binding: ProjectWorkflowBinding = serde_json::from_value(serde_json::json!({
        "flow_id": "f1", "breakpoints": ["a"], "debug_simulate_external": true
    }))
    .unwrap();
    assert_eq!(binding.flow_id, "f1");
}

#[test]
fn interrupt_run_only_interrupts_target_run() {
    let store = memory();
    store.save_run(&stored_run("r1")).unwrap();
    store.save_run(&stored_run("r2")).unwrap();
    assert!(store.interrupt_run("r1").unwrap());
    assert_eq!(store.run("r1").unwrap().status, RunStatus::Interrupted);
    assert_eq!(store.run("r2").unwrap().status, RunStatus::Running);
}
