//! Undo and redo of the workflow editor: copies of the form, one per change.

use super::*;
use std::time::{Duration, Instant};

/// The most steps kept.
const LIMIT: usize = 100;
/// Changes to the text and options of the steps closer than this count as one, such as the
/// letters of a word.
const BURST: Duration = Duration::from_millis(800);

pub(super) struct History {
    past: Vec<FlowForm>,
    future: Vec<FlowForm>,
    /// The form as last seen and the revision it had.
    now: FlowForm,
    revision: Option<(u64, u64)>,
    changed: Option<Instant>,
}

impl History {
    pub(super) fn new(form: &FlowForm) -> Self {
        Self {
            past: vec![],
            future: vec![],
            now: form.clone(),
            revision: None,
            changed: None,
        }
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Notes what changed in `form` since the last call. Cheap when nothing did.
    pub(super) fn record(&mut self, form: &Tracked, at: Instant) {
        if self.revision == Some(form.revision()) {
            return;
        }
        self.revision = Some(form.revision());
        if **form == self.now {
            return;
        }
        let before = std::mem::replace(&mut self.now, (**form).clone());
        let same_burst = self
            .changed
            .replace(at)
            .is_some_and(|last| at.duration_since(last) < BURST);
        self.future.clear();
        // The step is already there when this change goes on with the last one.
        if same_burst && self.can_undo() && same_shape(&before, &self.now) {
            return;
        }
        self.past.push(before);
        if self.past.len() > LIMIT {
            self.past.remove(0);
        }
    }

    /// Goes one step back, or forward again, and returns the form to show.
    fn step(&mut self, undo: bool) -> Option<FlowForm> {
        let (from, to) = if undo {
            (&mut self.past, &mut self.future)
        } else {
            (&mut self.future, &mut self.past)
        };
        let form = from.pop()?;
        to.push(std::mem::replace(&mut self.now, form.clone()));
        self.changed = None;
        Some(form)
    }

    /// Compares the next form in full: it is another one, which counts its revisions anew.
    pub(super) fn forget_revision(&mut self) {
        self.revision = None;
    }

    /// Takes `form` as it is now, with no step for what a save did to it.
    pub(super) fn rebase(&mut self, form: &FlowForm) {
        self.now = form.clone();
        self.revision = None;
        self.changed = None;
    }
}

/// Whether only the settings of the workflow and of its steps differ.
fn same_shape(a: &FlowForm, b: &FlowForm) -> bool {
    a.layout == b.layout
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|(a, b)| {
            (&a.node.id, a.node.kind, &a.node.depends_on)
                == (&b.node.id, b.node.kind, &b.node.depends_on)
        })
}

impl Editing {
    /// Notes the change of the form, unless a card is still being dragged.
    pub(super) fn record(&mut self) {
        if self.canvas.drag.is_none() {
            self.history.record(&self.form, Instant::now());
        }
    }

    /// Undoes the last change, or redoes the last one undone. Says whether there was one.
    pub(super) fn time_travel(&mut self, undo: bool) -> bool {
        if self.canvas.drag.is_some() {
            return false;
        }
        self.record();
        let Some(form) = self.history.step(undo) else {
            return false;
        };
        let exists = |id: &str| form.nodes.iter().any(|n| n.node.id == *id);
        self.selected.retain(exists);
        self.canvas.hovered_node = None;
        self.canvas.connecting = None;
        self.canvas.edge = None;
        self.flow_inputs = None;
        self.step_inputs = None;
        *self.form = form;
        true
    }
}

impl State {
    /// Undoes or redoes in the open editor, when nothing is over it.
    pub(crate) fn time_travel(&mut self, undo: bool) -> bool {
        self.editing
            .as_mut()
            .filter(|ed| !ed.confirm_leave && !ed.canvas.picker_open)
            .is_some_and(|ed| ed.time_travel(undo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn editing() -> Editing {
        let mut ed = Editing::blank();
        ed.history.record(&ed.form, Instant::now());
        ed
    }

    #[test]
    fn each_change_is_undone_and_redone_on_its_own() {
        let mut ed = editing();
        let first = ed.form.add_node(NodeKind::File, None, [0.0, 0.0]);
        ed.record();
        let second = ed.form.add_node(NodeKind::Join, None, [300.0, 0.0]);
        ed.record();
        assert!(ed.form.connect(&first, &second));
        ed.record();
        ed.form.layout_mut().insert(second.clone(), [300.0, 200.0]);
        ed.record();
        ed.selected.only(Some(second.clone()));

        assert!(ed.time_travel(true));
        assert_eq!(ed.form.layout[&second], [300.0, 0.0]);
        assert!(ed.time_travel(true));
        assert!(ed.form.nodes[1].node.depends_on.is_empty());
        assert!(ed.time_travel(true));
        assert_eq!((ed.form.nodes.len(), ed.selected.as_deref()), (1, None));
        assert!(ed.time_travel(true));
        assert!(ed.form.nodes.is_empty() && !ed.time_travel(true));

        for _ in 0..4 {
            assert!(ed.time_travel(false));
        }
        assert_eq!(ed.form.layout[&second], [300.0, 200.0]);
        assert_eq!(ed.form.nodes[1].node.depends_on, [first]);
        assert!(!ed.time_travel(false));

        // A new change leaves nothing to redo.
        assert!(ed.time_travel(true));
        ed.form.remove_node(0);
        ed.record();
        assert!(!ed.history.can_redo());
    }

    #[test]
    fn a_word_or_a_drag_is_one_step() {
        let mut ed = editing();
        ed.form.add_node(NodeKind::File, None, [0.0, 0.0]);
        let id = ed.form.nodes[0].node.id.clone();
        let start = Instant::now();
        ed.history.record(&ed.form, start);
        for (i, text) in ["d", "do", "doc"].into_iter().enumerate() {
            ed.form.nodes[0].node.config.file.path = text.into();
            let at = start + Duration::from_secs(5) + BURST / 4 * i as u32;
            ed.history.record(&ed.form, at);
        }
        assert!(ed.time_travel(true));
        assert_eq!(ed.form.nodes[0].node.config.file.path, "");

        ed.canvas.drag = Some(canvas::geometry::DragMode::Node {
            grabbed: id.clone(),
            start: canvas::geometry::Pt::ZERO,
            from: vec![(id.clone(), [0.0, 0.0])],
            moved: false,
        });
        for x in [10.0, 20.0, 30.0] {
            ed.form.layout_mut().insert(id.clone(), [x, 0.0]);
            ed.record();
        }
        assert!(!ed.time_travel(true), "not in the middle of a drag");
        ed.canvas.drag = None;
        ed.record();
        assert!(ed.time_travel(true));
        assert_eq!(ed.form.layout[&id], [0.0, 0.0]);
    }

    #[test]
    fn the_steps_are_limited_and_a_save_keeps_them() {
        let mut ed = editing();
        ed.form.add_node(NodeKind::File, None, [0.0, 0.0]);
        ed.record();
        let id = ed.form.nodes[0].node.id.clone();
        for x in 1..=(LIMIT + 5) {
            ed.form.layout_mut().insert(id.clone(), [x as f32, 0.0]);
            ed.record();
        }
        assert_eq!(ed.history.past.len(), LIMIT);

        let mut saved = Editing::new((*ed.form).clone(), Some("flow".into()), None);
        saved.carry(&mut ed);
        saved.history.rebase(&saved.form);
        saved.record();
        assert_eq!(saved.history.past.len(), LIMIT);
        assert!(saved.time_travel(true));
        assert!(saved.dirty(), "undoing a saved change is a change to save");
    }
}
