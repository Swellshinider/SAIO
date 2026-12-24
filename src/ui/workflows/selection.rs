//! Which steps are selected, and what is done to them together on the canvas.

use std::collections::BTreeSet;

use super::canvas::geometry::{DragMode, Pt, Rect2};
use super::*;
use crate::model::LAYOUT_LIMIT;
use crate::theme::px;

/// The selected steps: the primary one, which the panel opens, and the whole group, which holds
/// it. Reads as the primary; every change goes through these methods so the two agree.
#[derive(Default)]
pub(in crate::ui) struct Selection {
    primary: Option<String>,
    members: BTreeSet<String>,
}

impl std::ops::Deref for Selection {
    type Target = Option<String>;

    fn deref(&self) -> &Option<String> {
        &self.primary
    }
}

impl Selection {
    /// Selects `id` alone, or nothing.
    pub(super) fn only(&mut self, id: Option<String>) {
        self.set_many(id);
    }

    /// Selects `ids`, keeping the primary when it is one of them.
    pub(super) fn set_many(&mut self, ids: impl IntoIterator<Item = String>) {
        self.members = ids.into_iter().collect();
        self.primary = self
            .primary
            .take()
            .filter(|id| self.members.contains(id))
            .or_else(|| self.members.first().cloned());
    }

    /// Adds `id` to the group, or takes it out.
    pub(super) fn toggle(&mut self, id: &str) {
        let mut ids = std::mem::take(&mut self.members);
        if !ids.remove(id) {
            ids.insert(id.to_owned());
        }
        self.set_many(ids);
    }

    pub(super) fn rename(&mut self, old: &str, new: &str) {
        if self.members.remove(old) {
            self.members.insert(new.to_owned());
        }
        if self.primary.as_deref() == Some(old) {
            self.primary = Some(new.to_owned());
        }
    }

    /// Keeps the steps `keep` accepts.
    pub(super) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let mut ids = std::mem::take(&mut self.members);
        ids.retain(|id| keep(id));
        self.set_many(ids);
    }

    pub(super) fn members(&self) -> &BTreeSet<String> {
        &self.members
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.members.contains(id)
    }

    pub(super) fn len(&self) -> usize {
        self.members.len()
    }
}

/// `delta`, shortened so that none of `positions` leaves the canvas: the group moves as one.
pub(super) fn clamp_delta(
    positions: impl Iterator<Item = [f32; 2]> + Clone,
    delta: [f32; 2],
) -> [f32; 2] {
    [0, 1].map(|axis| {
        let of = positions.clone().map(|at| at[axis]);
        let low = -LAYOUT_LIMIT - of.clone().fold(f32::INFINITY, f32::min);
        let high = LAYOUT_LIMIT - of.fold(f32::NEG_INFINITY, f32::max);
        if delta[axis].is_finite() {
            delta[axis].max(low).min(high)
        } else {
            0.0
        }
    })
}

impl Editing {
    /// A press on the card of `id`: toggles it with a modifier, and otherwise grabs it, along with
    /// the group when it is in it.
    pub(super) fn press_step(&mut self, id: &str, at: Pt, toggle: bool) {
        self.canvas.edge = None;
        if toggle {
            self.selected.toggle(id);
            return;
        }
        if !self.selected.contains(id) {
            self.selected.only(Some(id.to_owned()));
        }
        let from = self
            .selected
            .members()
            .iter()
            .filter_map(|id| Some((id.clone(), *self.form.layout.get(id)?)))
            .collect();
        self.canvas.drag = Some(DragMode::Node {
            grabbed: id.to_owned(),
            start: at,
            from,
            moved: false,
        });
    }

    /// Starts a box that adds the steps it touches to the selection.
    pub(super) fn press_marquee(&mut self, at: Pt) {
        self.canvas.edge = None;
        self.canvas.drag = Some(DragMode::Marquee {
            start: at,
            end: at,
            base: self.selected.members().clone(),
        });
    }

    /// Follows the pointer while cards or a box are dragged. Says whether anything changed.
    pub(super) fn drag_to(&mut self, to: Pt) -> bool {
        let factor = self.canvas.factor();
        let far = |dx: f32, dy: f32| dx.abs().max(dy.abs()) * factor >= canvas::geometry::MIN_MOVE;
        match &mut self.canvas.drag {
            Some(DragMode::Node {
                start, from, moved, ..
            }) => {
                let delta = clamp_delta(
                    from.iter().map(|(_, at)| *at),
                    [to.x - start.x, to.y - start.y],
                );
                let next: Vec<(String, [f32; 2])> = from
                    .iter()
                    .map(|(id, at)| (id.clone(), [at[0] + delta[0], at[1] + delta[1]]))
                    .collect();
                let changed = next.iter().any(|(id, at)| {
                    let now = self.form.layout.get(id).copied().unwrap_or([f32::MAX; 2]);
                    far(at[0] - now[0], at[1] - now[1])
                });
                if changed {
                    *moved = true;
                    self.form.layout_mut().extend(next);
                }
                changed
            }
            Some(DragMode::Marquee { start, end, base }) => {
                if !far(to.x - end.x, to.y - end.y) {
                    return false;
                }
                *end = to;
                let area = Rect2::spanning(*start, to);
                let mut ids = base.clone();
                ids.extend(
                    canvas::geometry_cards(&self.form)
                        .into_iter()
                        .filter(|(_, card)| card.intersects(area))
                        .map(|(id, _)| id),
                );
                self.selected.set_many(ids);
                true
            }
            _ => false,
        }
    }

    /// A card released where it was pressed is selected alone.
    pub(super) fn release_drag(&mut self, drag: &Option<DragMode>) {
        if let Some(DragMode::Node {
            grabbed,
            moved: false,
            ..
        }) = drag
        {
            self.selected.only(Some(grabbed.clone()));
        }
    }

    /// Removes every selected step as one change.
    pub(super) fn delete_selected(&mut self) -> bool {
        if self.canvas.drag.is_some() || self.selected.len() == 0 {
            return false;
        }
        self.record();
        for id in self.selected.members().clone() {
            canvas::remove_step_from_ed(self, &id);
        }
        self.record();
        true
    }

    /// Removes the step `id` from its menu, or the whole group when it is part of one.
    pub(super) fn remove_from_menu(&mut self, id: &str) {
        if self.selected.len() > 1 && self.selected.contains(id) {
            self.delete_selected();
        } else {
            canvas::remove_step_from_ed(self, id);
        }
    }
}

/// The side panel while several steps are selected.
pub(super) fn render_selection_panel(
    loc: Locale,
    count: usize,
    cx: &mut Context<SaioApp>,
) -> AnyElement {
    let title = loc.format(
        "workflows.selection.count",
        &[("count", &count.to_string())],
    );
    // The canvas keeps the keyboard, so Ctrl+V and Delete work right after.
    let act = |run: fn(&mut State)| {
        move |app: &mut SaioApp, _: &ClickEvent, window: &mut Window, cx: &mut Context<SaioApp>| {
            run(&mut app.workflows_ui);
            app.workflows_ui.focus_canvas(window, cx);
            cx.notify();
        }
    };
    v_flex()
        .debug_selector(|| "wf-selection".into())
        .w_full()
        .gap(px(10.0))
        .child(theme::subheading(title, cx))
        .child(
            h_flex()
                .gap(px(8.0))
                .child(
                    Button::new("wf-selection-copy")
                        .debug_selector(|| "wf-selection-copy".into())
                        .secondary()
                        .small()
                        .icon(theme::icon::COPY)
                        .label(loc.text("common.copy").to_owned())
                        .on_click(cx.listener(act(|ui| ui.copy_steps(None)))),
                )
                .child(
                    Button::new("wf-selection-delete")
                        .debug_selector(|| "wf-selection-delete".into())
                        .danger()
                        .small()
                        .icon(theme::icon::TRASH)
                        .label(loc.text("common.delete").to_owned())
                        .on_click(cx.listener(act(|ui| {
                            if let Some(ed) = ui.editing.as_mut() {
                                ed.delete_selected();
                            }
                        }))),
                ),
        )
        .into_any_element()
}

impl State {
    pub(super) fn focus_canvas(&self, window: &mut Window, cx: &mut Context<SaioApp>) {
        if let Some(handle) = self
            .editing
            .as_ref()
            .and_then(|ed| ed.canvas.focus_handle())
        {
            window.focus(&handle, cx);
        }
    }
}
