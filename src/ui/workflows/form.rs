//! The pure form model of a workflow being edited.

use super::*;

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
                };
                if node.kind != NodeKind::Agent {
                    node.profile_id = None;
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
        if from == to || !self.nodes.iter().any(|n| n.node.id == from) {
            return false;
        }
        match self.nodes.iter_mut().find(|n| n.node.id == to) {
            Some(n) if !n.node.depends_on.iter().any(|d| d == from) => {
                n.node.depends_on.push(from.to_owned());
                true
            }
            _ => false,
        }
    }

    pub(super) fn disconnect(&mut self, from: &str, to: &str) -> bool {
        let Some(n) = self.nodes.iter_mut().find(|n| n.node.id == to) else {
            return false;
        };
        let before = n.node.depends_on.len();
        n.node.depends_on.retain(|d| d != from);
        n.node.depends_on.len() != before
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
        self.nodes.push(NodeForm {
            node,
            expiry: 0,
            commands: String::new(),
            options: String::new(),
        });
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
