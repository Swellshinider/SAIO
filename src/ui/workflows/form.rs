//! The pure form model of a workflow being edited.

use super::*;
use crate::model::{ConditionBranch, ConditionConfig, ConditionMode, ConditionRule};

// ---- Form model (pure) -----------------------------------------------------

/// Whether a step of this kind can carry an approval that expires: a human approval, a
/// source control step's publishing approvals, or any step that asks before it starts.
pub(super) fn expires(node: &FlowNode) -> bool {
    matches!(node.kind, NodeKind::HumanApproval | NodeKind::SourceControl) || node.approval_required
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct NodeForm {
    pub(super) node: FlowNode,
    pub(super) expiry: u32,
    pub(super) commands: String,
    pub(super) options: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct FlowForm {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) nodes: Vec<NodeForm>,
    pub(super) edges: Vec<ReworkEdge>,
    pub(super) settings: FlowSettings,
    pub(super) layout: BTreeMap<String, [f32; 2]>,
}

/// A form that counts how often it is borrowed for editing, so the editor re-checks the
/// workflow only after an edit and not on every pan, zoom or card drag. Any mutable access
/// counts as an edit except `layout_mut`, which only moves cards.
pub(in crate::ui) struct Tracked {
    form: FlowForm,
    edits: u64,
    moves: u64,
}

impl Tracked {
    pub(super) fn new(form: FlowForm) -> Self {
        Self {
            form,
            edits: 0,
            moves: 0,
        }
    }

    /// Changes whenever the workflow itself may have changed.
    pub(super) fn edits(&self) -> u64 {
        self.edits
    }

    /// Changes whenever the workflow or the position of a card may have changed.
    pub(super) fn revision(&self) -> (u64, u64) {
        (self.edits, self.moves)
    }

    /// Card positions: moving a card is not an edit of the workflow.
    pub(super) fn layout_mut(&mut self) -> &mut BTreeMap<String, [f32; 2]> {
        self.moves += 1;
        &mut self.form.layout
    }
}

impl std::ops::Deref for Tracked {
    type Target = FlowForm;

    fn deref(&self) -> &FlowForm {
        &self.form
    }
}

impl std::ops::DerefMut for Tracked {
    fn deref_mut(&mut self) -> &mut FlowForm {
        self.edits += 1;
        &mut self.form
    }
}

impl FlowForm {
    pub(super) fn from_input(input: &FlowInput) -> Self {
        Self {
            name: input.name.clone(),
            description: input.description.clone(),
            nodes: input
                .nodes
                .iter()
                .map(|node| NodeForm {
                    expiry: node.config.expiry_hours.unwrap_or(0),
                    commands: widgets::join(&node.config.commands),
                    options: widgets::join(&node.config.options),
                    node: node.clone(),
                })
                .collect(),
            edges: input.rework_edges.clone(),
            settings: input.settings.clone(),
            layout: BTreeMap::new(),
        }
    }

    pub(super) fn to_input(&self) -> FlowInput {
        let nodes = self
            .nodes
            .iter()
            .map(|form| {
                let mut node = form.node.clone();
                let publishes = node.kind == NodeKind::SourceControl;
                node.config = NodeConfig {
                    skip_approval: publishes && node.config.skip_approval,
                    merge_pr: publishes && node.config.merge_pr,
                    force_push: publishes && node.config.force_push,
                    merge_method: if publishes {
                        node.config.merge_method
                    } else {
                        MergeMethod::default()
                    },
                    sc_action: if publishes {
                        node.config.sc_action
                    } else {
                        crate::model::SourceControlAction::default()
                    },
                    wait_for_ci: publishes && node.config.wait_for_ci,
                    ci_poll_seconds: if publishes {
                        node.config.ci_poll_seconds
                    } else {
                        NodeConfig::default().ci_poll_seconds
                    },
                    ci_timeout_minutes: if publishes {
                        node.config.ci_timeout_minutes
                    } else {
                        NodeConfig::default().ci_timeout_minutes
                    },
                    update_base_branch: publishes && node.config.update_base_branch,
                    file_output: node.config.file_output,
                    prompt_template: node.config.prompt_template.clone(),
                    loop_cfg: node.config.loop_cfg.clone(),
                    file: node.config.file.clone(),
                    transform: node.config.transform.clone(),
                    command: node.config.command.clone(),
                    http: node.config.http.clone(),
                    github: node.config.github.clone(),
                    discord: node.config.discord.clone(),
                    expiry_hours: (expires(&node) && form.expiry > 0).then_some(form.expiry),
                    commands: if node.kind == NodeKind::TestPipeline {
                        widgets::lines(&form.commands)
                    } else {
                        vec![]
                    },
                    options: if node.kind == NodeKind::OrchestratorDecision {
                        widgets::lines(&form.options)
                    } else {
                        vec![]
                    },
                    condition: if node.kind == NodeKind::Condition {
                        node.config.condition.clone()
                    } else {
                        ConditionConfig::default()
                    },
                };
                let keeps_profile = node.kind == NodeKind::Agent
                    || (node.kind == NodeKind::Condition
                        && node.config.condition.mode == ConditionMode::AgentDecision);
                if !keeps_profile {
                    node.profile_id = None;
                }
                if node.kind != NodeKind::Agent {
                    node.spawn = Spawn::default();
                }
                node
            })
            .collect();
        FlowInput {
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            nodes,
            rework_edges: self.edges.clone(),
            settings: self.settings.clone(),
        }
    }

    pub(super) fn ids(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.node.id.clone()).collect()
    }

    pub(super) fn flow_nodes(&self) -> Vec<FlowNode> {
        self.nodes.iter().map(|n| n.node.clone()).collect()
    }

    pub(super) fn ids_valid(&self) -> bool {
        let ids = self.ids();
        ids.iter()
            .enumerate()
            .all(|(i, id)| !id.is_empty() && !ids[..i].contains(id))
    }

    pub(super) fn id_taken(&self, id: &str, except: usize) -> bool {
        self.nodes
            .iter()
            .enumerate()
            .any(|(i, n)| i != except && n.node.id == id)
    }

    pub(super) fn rename_node(&mut self, index: usize, new_id: &str) -> bool {
        let new_id = new_id.trim();
        if new_id.is_empty() || self.id_taken(new_id, index) {
            return false;
        }
        let old = std::mem::replace(&mut self.nodes[index].node.id, new_id.to_owned());
        let swap = |id: &mut String| {
            if *id == old {
                *id = new_id.to_owned();
            }
        };
        for form in &mut self.nodes {
            form.node.depends_on.iter_mut().for_each(swap);
            for branch in &mut form.node.config.condition.branches {
                swap(&mut branch.target);
            }
        }
        for edge in &mut self.edges {
            swap(&mut edge.from);
            swap(&mut edge.to);
        }
        if let Some(at) = self.layout.remove(&old) {
            self.layout.insert(new_id.to_owned(), at);
        }
        true
    }

    pub(super) fn remove_node(&mut self, index: usize) {
        let gone = self.nodes.remove(index).node.id;
        for form in &mut self.nodes {
            form.node.depends_on.retain(|d| *d != gone);
            for branch in &mut form.node.config.condition.branches {
                if branch.target == gone {
                    branch.target.clear();
                }
            }
        }
        self.edges.retain(|e| e.from != gone && e.to != gone);
        self.layout.remove(&gone);
    }

    pub(super) fn move_node(&mut self, index: usize, delta: isize) -> bool {
        let Some(target) = index
            .checked_add_signed(delta)
            .filter(|t| *t < self.nodes.len())
        else {
            return false;
        };
        self.nodes.swap(index, target);
        true
    }

    pub(super) fn connect(&mut self, from: &str, to: &str) -> bool {
        if from == to
            || !self.nodes.iter().any(|n| n.node.id == from)
            || !self.nodes.iter().any(|n| n.node.id == to)
        {
            return false;
        }
        let from_is_condition = self
            .nodes
            .iter()
            .any(|n| n.node.id == from && n.node.kind == NodeKind::Condition);
        if from_is_condition {
            return self.connect_from_condition(from, to);
        }
        match self.nodes.iter_mut().find(|n| n.node.id == to) {
            Some(n) if !n.node.depends_on.iter().any(|d| d == from) => {
                n.node.depends_on.push(from.to_owned());
                true
            }
            _ => false,
        }
    }

    fn connect_from_condition(&mut self, from: &str, to: &str) -> bool {
        let ancestors = handoff::form_ancestors(self, from);
        let is_ancestor = ancestors.contains(to);
        let Some(from_pos) = self.nodes.iter().position(|n| n.node.id == from) else {
            return false;
        };
        let cond = &mut self.nodes[from_pos].node.config.condition;
        let already_branch = cond.branches.iter().any(|b| b.target == to);
        let can_append =
            cond.mode == ConditionMode::AgentDecision || cond.rule == ConditionRule::DecisionChoice;

        let mut bound = false;
        if !already_branch {
            if let Some(slot) = cond.branches.iter_mut().find(|b| b.target.is_empty()) {
                slot.target = to.to_owned();
                slot.max_loops = is_ancestor.then_some(2);
                bound = true;
            } else if can_append {
                let when = fresh_when_slug(&cond.branches, to);
                cond.branches.push(ConditionBranch {
                    label: to.to_owned(),
                    when,
                    target: to.to_owned(),
                    max_loops: is_ancestor.then_some(2),
                });
                bound = true;
            }
        }

        if !already_branch && !bound {
            return false;
        }

        if is_ancestor {
            if let Some(target_node) = self.nodes.iter_mut().find(|n| n.node.id == to) {
                target_node.node.depends_on.retain(|d| d != from);
            }
            return bound;
        }

        let mut added_dep = false;
        if let Some(target_node) = self.nodes.iter_mut().find(|n| n.node.id == to)
            && !target_node.node.depends_on.iter().any(|d| d == from)
        {
            target_node.node.depends_on.push(from.to_owned());
            added_dep = true;
        }
        added_dep || bound
    }

    pub(super) fn disconnect(&mut self, from: &str, to: &str) -> bool {
        let mut changed = false;
        if let Some(n) = self.nodes.iter_mut().find(|n| n.node.id == to) {
            let before = n.node.depends_on.len();
            n.node.depends_on.retain(|d| d != from);
            changed |= n.node.depends_on.len() != before;
        }
        if let Some(src) = self
            .nodes
            .iter_mut()
            .find(|n| n.node.id == from && n.node.kind == NodeKind::Condition)
        {
            for branch in &mut src.node.config.condition.branches {
                if branch.target == to {
                    branch.target.clear();
                    branch.max_loops = None;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Updates `branch_idx`'s target on a `Condition` node and keeps graph `depends_on` edges
    /// and ancestor rework loop bounds consistent.
    pub(super) fn set_condition_branch_target(
        &mut self,
        cond_id: &str,
        branch_idx: usize,
        new_target: String,
    ) -> bool {
        let ancestors = handoff::form_ancestors(self, cond_id);
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return false;
        };
        let Some(old_target) = self.nodes[pos]
            .node
            .config
            .condition
            .branches
            .get(branch_idx)
            .map(|b| b.target.clone())
        else {
            return false;
        };
        if new_target == cond_id {
            return false;
        }

        let is_ancestor = !new_target.is_empty() && ancestors.contains(&new_target);
        if let Some(branch) = self.nodes[pos]
            .node
            .config
            .condition
            .branches
            .get_mut(branch_idx)
        {
            branch.target = new_target.clone();
            if is_ancestor {
                branch.max_loops = Some(branch.max_loops.unwrap_or(2).max(1));
            } else {
                branch.max_loops = None;
            }
        }

        if !new_target.is_empty()
            && let Some(target_node) = self.nodes.iter_mut().find(|n| n.node.id == new_target)
        {
            if is_ancestor {
                target_node.node.depends_on.retain(|d| d != cond_id);
            } else if !target_node.node.depends_on.iter().any(|d| d == cond_id) {
                target_node.node.depends_on.push(cond_id.to_owned());
            }
        }

        if !old_target.is_empty() && old_target != new_target {
            self.cleanup_orphan_condition_dep(cond_id, &old_target);
        }
        true
    }

    pub(super) fn remove_condition_branch(&mut self, cond_id: &str, branch_idx: usize) -> bool {
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return false;
        };
        let branches = &mut self.nodes[pos].node.config.condition.branches;
        if branch_idx >= branches.len() || branches.len() <= 2 {
            return false;
        }
        let removed = branches.remove(branch_idx);
        if !removed.target.is_empty() {
            self.cleanup_orphan_condition_dep(cond_id, &removed.target);
        }
        true
    }

    pub(super) fn add_condition_branch(&mut self, cond_id: &str) -> bool {
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return false;
        };
        let branches = &mut self.nodes[pos].node.config.condition.branches;
        let next_num = branches.len() + 1;
        let slug = fresh_when_slug(branches, &format!("branch_{next_num}"));
        branches.push(ConditionBranch {
            label: format!("Branch {next_num}"),
            when: slug,
            target: String::new(),
            max_loops: None,
        });
        true
    }

    pub(super) fn set_condition_mode(&mut self, cond_id: &str, mode: ConditionMode, loc: Locale) {
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return;
        };
        self.nodes[pos].node.config.condition.mode = mode;
        if mode == ConditionMode::Rule {
            self.nodes[pos].node.profile_id = None;
            let rule = self.nodes[pos].node.config.condition.rule;
            self.seed_condition_rule_branches(cond_id, rule, loc);
        }
    }

    pub(super) fn set_condition_rule(&mut self, cond_id: &str, rule: ConditionRule, loc: Locale) {
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return;
        };
        self.nodes[pos].node.config.condition.rule = rule;
        self.seed_condition_rule_branches(cond_id, rule, loc);
    }

    pub(super) fn set_source_control_action(&mut self, node_id: &str, action: SourceControlAction) {
        let Some(nf) = self
            .nodes
            .iter_mut()
            .find(|n| n.node.id == node_id && n.node.kind == NodeKind::SourceControl)
        else {
            return;
        };
        let cfg = &mut nf.node.config;
        cfg.sc_action = action;
        match action {
            SourceControlAction::WaitCiAndMerge => {
                cfg.wait_for_ci = true;
                cfg.merge_pr = true;
                cfg.update_base_branch = true;
            }
            SourceControlAction::PublishPr => {
                cfg.merge_pr = false;
                cfg.wait_for_ci = false;
                cfg.update_base_branch = false;
            }
            SourceControlAction::Full => {}
        }
    }

    /// Auto-seeds standard branches when switching a Condition node to `ReviewApproved` or
    /// `ChecksPassed` and removes now-orphaned forward `depends_on` edges from dropped branches.
    fn seed_condition_rule_branches(&mut self, cond_id: &str, rule: ConditionRule, loc: Locale) {
        let expected: Option<(&str, &str, &str, &str)> = match rule {
            ConditionRule::ReviewApproved => Some((
                "approved",
                "workflows.cond.branch.approved",
                "changes_requested",
                "workflows.cond.branch.needs_fixes",
            )),
            ConditionRule::ChecksPassed => Some((
                "passed",
                "workflows.cond.branch.passed",
                "failed",
                "workflows.cond.branch.failed",
            )),
            ConditionRule::DecisionChoice => None,
            ConditionRule::Expression => Some((
                "true",
                "workflows.cond.branch.passed",
                "false",
                "workflows.cond.branch.failed",
            )),
        };
        let Some((k1, l1, k2, l2)) = expected else {
            return;
        };
        let Some(pos) = self
            .nodes
            .iter()
            .position(|n| n.node.id == cond_id && n.node.kind == NodeKind::Condition)
        else {
            return;
        };
        let cond = &mut self.nodes[pos].node.config.condition;
        let matches_keys = cond.branches.len() == 2
            && cond.branches.iter().any(|b| b.when == k1)
            && cond.branches.iter().any(|b| b.when == k2);
        if matches_keys {
            return;
        }
        let old_0 = cond.branches.first().cloned();
        let old_1 = cond.branches.get(1).cloned();
        let dropped: Vec<String> = cond
            .branches
            .iter()
            .skip(2)
            .filter(|b| !b.target.is_empty())
            .map(|b| b.target.clone())
            .collect();
        cond.branches = vec![
            ConditionBranch {
                label: loc.text(l1).to_owned(),
                when: k1.to_owned(),
                target: old_0.as_ref().map(|b| b.target.clone()).unwrap_or_default(),
                max_loops: old_0.and_then(|b| b.max_loops),
            },
            ConditionBranch {
                label: loc.text(l2).to_owned(),
                when: k2.to_owned(),
                target: old_1.as_ref().map(|b| b.target.clone()).unwrap_or_default(),
                max_loops: old_1.and_then(|b| b.max_loops),
            },
        ];
        for target in dropped {
            self.cleanup_orphan_condition_dep(cond_id, &target);
        }
    }

    fn cleanup_orphan_condition_dep(&mut self, cond_id: &str, old_target: &str) {
        let still_referenced = self
            .nodes
            .iter()
            .find(|n| n.node.id == cond_id)
            .is_some_and(|n| {
                n.node
                    .config
                    .condition
                    .branches
                    .iter()
                    .any(|b| b.target == old_target)
            });
        if !still_referenced
            && let Some(target_node) = self.nodes.iter_mut().find(|n| n.node.id == old_target)
        {
            target_node.node.depends_on.retain(|d| d != cond_id);
        }
    }

    fn fresh_id(&self, base: &str) -> String {
        let ids = self.ids();
        (1..)
            .map(|n| {
                if n == 1 {
                    base.to_owned()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| !ids.contains(id))
            .expect("unbounded range")
    }

    pub(super) fn add_node(
        &mut self,
        kind: NodeKind,
        profile_id: Option<String>,
        at: [f32; 2],
    ) -> String {
        let id = self.fresh_id(kind.key());
        let mut at = clamp_position(at).unwrap_or([0.0; 2]);
        for _ in 0..self.nodes.len() + 1 {
            if !self.layout.values().any(|p| *p == at) {
                break;
            }
            at = clamp_position([at[0] + 24.0, at[1] + 24.0]).unwrap_or(at);
        }
        self.layout.insert(id.clone(), at);
        let mut node = FlowNode::new(id.clone(), kind);
        node.profile_id = profile_id;
        node.on_failure.action = self.settings.default_on_failure;
        if kind == NodeKind::Condition {
            node.config.condition = default_condition_config(None);
        }
        self.nodes.push(NodeForm {
            node,
            expiry: 0,
            commands: String::new(),
            options: String::new(),
        });
        id
    }

    pub(super) fn add_node_localized(
        &mut self,
        kind: NodeKind,
        profile_id: Option<String>,
        at: [f32; 2],
        loc: Locale,
    ) -> String {
        let id = self.add_node(kind, profile_id, at);
        if kind == NodeKind::Condition
            && let Some(nf) = self.nodes.iter_mut().find(|n| n.node.id == id)
        {
            nf.node.config.condition = default_condition_config(Some(loc));
        }
        id
    }

    pub(super) fn add_edge(&mut self) {
        if let (Some(first), Some(last)) = (self.nodes.first(), self.nodes.last()) {
            self.edges.push(ReworkEdge {
                from: last.node.id.clone(),
                to: first.node.id.clone(),
                max_loops: 1,
            });
        }
    }
}

pub(super) fn default_condition_config(loc: Option<Locale>) -> ConditionConfig {
    let (approved, needs_fixes) = match loc {
        Some(l) => (
            l.text("workflows.cond.branch.approved").to_owned(),
            l.text("workflows.cond.branch.needs_fixes").to_owned(),
        ),
        None => ("Approved".to_owned(), "Needs fixes".to_owned()),
    };
    ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: approved,
                when: "approved".into(),
                target: String::new(),
                max_loops: None,
            },
            ConditionBranch {
                label: needs_fixes,
                when: "changes_requested".into(),
                target: String::new(),
                max_loops: None,
            },
        ],
    }
}

fn fresh_when_slug(branches: &[ConditionBranch], base: &str) -> String {
    let cleaned: String = base
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let base = if cleaned.is_empty() {
        "branch".to_owned()
    } else {
        cleaned
    };
    (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}_{n}")
            }
        })
        .find(|slug| !branches.iter().any(|b| b.when == *slug))
        .expect("unbounded range")
}
