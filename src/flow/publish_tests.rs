//! What validation says about the agents a publishing or joining step names.

use super::*;
use crate::model::*;
use crate::store::tests::{agent_input, memory};

fn ship(edit: impl FnOnce(&mut FlowNode), agents: &[AgentProfile]) -> Vec<FlowIssue> {
    let mut node = FlowNode::new("ship", NodeKind::SourceControl);
    edit(&mut node);
    let input = FlowInput {
        name: "F".into(),
        description: String::new(),
        nodes: vec![node],
        rework_edges: vec![],
        settings: FlowSettings::default(),
    };
    validate(&input, agents)
}

#[test]
fn a_text_with_no_writer_warns_and_a_missing_writer_blocks() {
    let issues = ship(
        |n| n.config.prompt_template = "Say what changed".into(),
        &[],
    );
    assert!(!has_errors(&issues), "{issues:?}");
    assert!(issues.iter().any(|i| i.code == IssueCode::MissingProfile));

    let issues = ship(
        |n| {
            n.config.prompt_template = "Say what changed".into();
            n.profile_id = Some("gone".into());
        },
        &[],
    );
    assert!(has_errors(&issues));
}

#[test]
fn a_conflict_agent_counts_only_where_one_can_run_and_has_to_change_files() {
    // Left over from a setting that no longer has a control: nothing is said.
    for (policy, action) in [
        (ConflictPolicy::Ask, SourceControlAction::PublishPr),
        (
            ConflictPolicy::AgentAuto,
            SourceControlAction::WaitCiAndMerge,
        ),
    ] {
        let issues = ship(
            |n| {
                n.config.on_conflict = policy;
                n.config.sc_action = action;
                n.config.conflict_profile_id = Some("gone".into());
            },
            &[],
        );
        assert!(
            !issues.iter().any(|i| i.code == IssueCode::MissingProfile),
            "{policy:?} {issues:?}"
        );
    }

    let mut input = agent_input("Reader", "worker");
    input.permissions.filesystem.write = false;
    input.permissions.filesystem.delete = false;
    let reader = memory().create_agent(input).unwrap();
    let issues = ship(
        |n| {
            n.config.on_conflict = ConflictPolicy::AgentAuto;
            n.config.conflict_profile_id = Some(reader.id.clone());
        },
        std::slice::from_ref(&reader),
    );
    let rule = ("rule", "conflict_agent_files".to_owned());
    assert!(
        issues.iter().any(|i| i.params.contains(&rule)),
        "{issues:?}"
    );
}
