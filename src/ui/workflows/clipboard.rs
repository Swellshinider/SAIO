//! Copy and paste of steps, within a workflow and between workflows.

use std::collections::BTreeSet;

use super::canvas::geometry::{Pt, Rect2};
use super::selection::clamp_delta;
use super::*;

/// How far each paste lands from the one before it.
const OFFSET: f32 = 32.0;

/// The copied steps as they were when copied.
pub(super) struct Clipboard {
    nodes: Vec<NodeForm>,
    positions: Vec<[f32; 2]>,
    /// The box around the copied cards.
    extent: Rect2,
    /// The ways back between two copied steps.
    edges: Vec<ReworkEdge>,
    /// Every step of the workflow copied from: a paste never takes one of these names, which the
    /// copied text may mention.
    source_ids: Vec<String>,
    pastes: u32,
}

impl Clipboard {
    pub(super) fn copy(form: &FlowForm, ids: &BTreeSet<String>) -> Option<Self> {
        let nodes: Vec<NodeForm> = form
            .nodes
            .iter()
            .filter(|n| ids.contains(&n.node.id))
            .cloned()
            .collect();
        if nodes.is_empty() {
            return None;
        }
        let extent = canvas::geometry_cards(form)
            .into_iter()
            .filter(|(id, _)| ids.contains(id))
            .map(|(_, card)| card)
            .reduce(Rect2::union)
            .unwrap_or_default();
        Some(Self {
            extent,
            positions: nodes
                .iter()
                .map(|n| form.layout.get(&n.node.id).copied().unwrap_or_default())
                .collect(),
            edges: form
                .edges
                .iter()
                .filter(|e| ids.contains(&e.from) && ids.contains(&e.to))
                .cloned()
                .collect(),
            source_ids: form.ids(),
            nodes,
            pastes: 0,
        })
    }

    /// Adds copies of the steps to `form` and returns their names: with their top left corner at
    /// `at` when given, else offset from where they were copied, or in the middle of `view` when
    /// that would be out of sight. What they read from each other follows the new names; connections to
    /// steps that were not copied are dropped.
    pub(super) fn paste(
        &mut self,
        form: &mut FlowForm,
        at: Option<Pt>,
        view: Option<Rect2>,
    ) -> Vec<String> {
        let mut clones = self.nodes.clone();
        let old: Vec<String> = clones.iter().map(|n| n.node.id.clone()).collect();
        for NodeForm { node, .. } in &mut clones {
            node.depends_on.retain(|d| old.contains(d));
            for branch in &mut node.config.condition.branches {
                if !old.contains(&branch.target) {
                    branch.target.clear();
                    branch.max_loops = None;
                }
            }
            if !old.contains(&node.config.loop_cfg.target_node) {
                node.config.loop_cfg.target_node.clear();
            }
        }

        // Every new name differs from every old one, so renaming one by one cannot chain.
        let mut taken: BTreeSet<String> = form.ids().into_iter().collect();
        taken.extend(self.source_ids.iter().cloned());
        let new: Vec<String> = old
            .iter()
            .map(|id| {
                let base = base_name(id);
                let name = (1..)
                    .map(|n| match n {
                        1 => base.to_owned(),
                        _ => format!("{base}-{n}"),
                    })
                    .find(|name| {
                        !taken.contains(name) && !clones.iter().any(|c| reads(&c.node.config, name))
                    })
                    .expect("unbounded range");
                taken.insert(name.clone());
                name
            })
            .collect();

        let mut edges = self.edges.clone();
        for (old, new) in old.iter().zip(&new) {
            for NodeForm { node, .. } in &mut clones {
                if node.id == *old {
                    node.id.clone_from(new);
                }
                rename_refs(node, old, new);
            }
            for edge in &mut edges {
                for end in [&mut edge.from, &mut edge.to] {
                    if end == old {
                        end.clone_from(new);
                    }
                }
            }
        }

        let clamped = |delta| clamp_delta(self.positions.iter().copied(), delta);
        let delta = match at {
            Some(at) => {
                let corner = |axis: usize| {
                    let of = self.positions.iter().map(|p| p[axis]);
                    of.fold(f32::INFINITY, f32::min)
                };
                clamped([at.x - corner(0), at.y - corner(1)])
            }
            None => {
                let offset = clamped([OFFSET * (self.pastes + 1) as f32; 2]);
                let by = Pt::new(offset[0], offset[1]);
                let landing = [self.extent.min.add(by), self.extent.max.add(by)];
                let hidden = |view: &Rect2| {
                    let near = view.expand(OFFSET);
                    !landing.iter().all(|corner| near.contains(*corner))
                };
                match view.filter(hidden) {
                    None => {
                        self.pastes += 1;
                        offset
                    }
                    // Centred, stepping past earlier pastes that landed there.
                    Some(view) => {
                        let to = view.center().sub(self.extent.center());
                        let taken = |delta: [f32; 2]| {
                            let first = self.positions[0];
                            form.layout.values().any(|at| {
                                (at[0] - first[0] - delta[0]).abs() < 1.0
                                    && (at[1] - first[1] - delta[1]).abs() < 1.0
                            })
                        };
                        (0..=form.layout.len())
                            .map(|n| n as f32 * OFFSET)
                            .map(|step| clamped([to.x + step, to.y + step]))
                            .find(|delta| !taken(*delta))
                            .unwrap_or_else(|| clamped([to.x, to.y]))
                    }
                }
            }
        };
        for (name, at) in new.iter().zip(&self.positions) {
            form.layout
                .insert(name.clone(), [at[0] + delta[0], at[1] + delta[1]]);
        }
        form.nodes.extend(clones);
        form.edges.extend(edges);
        new
    }
}

/// `id` without the number that tells a copy apart.
fn base_name(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((base, n)) if !base.is_empty() && n.parse::<u32>().is_ok() => base,
        _ => id,
    }
}

/// Whether some text of `config` reads the step `id`.
fn reads(config: &NodeConfig, id: &str) -> bool {
    let mut probe = config.clone();
    rename_in_config(&mut probe, id, "\u{1}");
    probe != *config
}

impl State {
    /// Copies the selected steps, or the step `id` alone when it is not one of them.
    pub(super) fn copy_steps(&mut self, id: Option<&str>) {
        let Some(ed) = self.editing.as_ref() else {
            return;
        };
        let ids = match id {
            Some(id) if !ed.selected.contains(id) => BTreeSet::from([id.to_owned()]),
            _ => ed.selected.members().clone(),
        };
        // Copying nothing keeps what was copied before.
        if let Some(copied) = Clipboard::copy(&ed.form, &ids) {
            self.clipboard = Some(copied);
        }
    }

    /// Pastes the copied steps as one change and selects them.
    pub(super) fn paste_steps(&mut self, at: Option<Pt>) -> bool {
        let (Some(ed), Some(clipboard)) = (self.editing.as_mut(), self.clipboard.as_mut()) else {
            return false;
        };
        if ed.canvas.drag.is_some() {
            return false;
        }
        ed.record();
        let view = ed.canvas.visible_scene();
        let pasted = clipboard.paste(&mut ed.form, at, view);
        ed.record();
        ed.selected.set_many(pasted);
        ed.canvas.edge = None;
        ed.step_inputs = None;
        true
    }
}
