//! Rules of the task picker step: one per workflow, always at the start, with a bounded interval.

use crate::model::{FlowInput, INTERVAL_SECONDS, NodeKind};

/// Each problem as the step it belongs to and the `flow.issue.field.<field>` that explains it.
pub(super) fn problems(flow: &FlowInput) -> Vec<(&str, &'static str)> {
    let pickers = flow.nodes.iter().filter(|n| n.kind == NodeKind::TaskPicker);
    let mut found = Vec::new();
    for (index, picker) in pickers.enumerate() {
        let id = picker.id.as_str();
        if index > 0 {
            found.push((id, "picker_duplicate"));
        }
        if !picker.depends_on.is_empty() {
            found.push((id, "picker_input"));
        }
        let targeted = flow.nodes.iter().any(|n| {
            (n.kind == NodeKind::Condition
                && n.config.condition.branches.iter().any(|b| b.target == id))
                || (n.kind == NodeKind::Loop && n.config.loop_cfg.target_node == id)
        }) || flow.rework_edges.iter().any(|e| e.to == id);
        if targeted {
            found.push((id, "picker_target"));
        }
        if !INTERVAL_SECONDS.contains(&picker.config.interval_seconds) {
            found.push((id, "picker_interval"));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConditionBranch, FlowNode, FlowSettings, ReworkEdge};

    #[test]
    fn a_picker_is_single_first_untargeted_and_bounded() {
        let mut flow = FlowInput {
            name: "w".into(),
            description: String::new(),
            nodes: vec![FlowNode::new("pick", NodeKind::TaskPicker)],
            rework_edges: Vec::new(),
            settings: FlowSettings::default(),
        };
        assert!(problems(&flow).is_empty());

        let mut second = FlowNode::new("again", NodeKind::TaskPicker);
        second.depends_on = vec!["pick".into()];
        second.config.interval_seconds = 9;
        let mut question = FlowNode::new("q", NodeKind::Condition);
        question.config.condition.branches = vec![ConditionBranch {
            label: "l".into(),
            when: "w".into(),
            target: "pick".into(),
            max_loops: None,
        }];
        flow.nodes.extend([second, question]);
        flow.rework_edges = vec![ReworkEdge {
            from: "q".into(),
            to: "again".into(),
            max_loops: 1,
        }];
        assert_eq!(
            problems(&flow),
            [
                ("pick", "picker_target"),
                ("again", "picker_duplicate"),
                ("again", "picker_input"),
                ("again", "picker_target"),
                ("again", "picker_interval"),
            ]
        );
    }
}
