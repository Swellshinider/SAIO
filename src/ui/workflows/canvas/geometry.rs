//! Scene geometry and the canvas camera and interaction state.

use super::*;

/// Pure 2D point in logical scene coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }

    pub fn scale(self, k: f32) -> Self {
        Self::new(self.x * k, self.y * k)
    }

    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    pub fn distance(self, other: Self) -> f32 {
        self.sub(other).length_sq().sqrt()
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    pub fn normalized(self) -> Self {
        let len = self.length_sq().sqrt();
        if len == 0.0 {
            Self::new(1.0, 0.0)
        } else {
            Self::new(self.x / len, self.y / len)
        }
    }
}

/// Pure axis-aligned rectangle in logical scene coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect2 {
    pub min: Pt,
    pub max: Pt,
}

impl Rect2 {
    pub fn from_min_size(min: Pt, size: Pt) -> Self {
        Self {
            min,
            max: min.add(size),
        }
    }

    pub fn width(self) -> f32 {
        self.max.x - self.min.x
    }

    pub fn height(self) -> f32 {
        self.max.y - self.min.y
    }

    pub fn center(self) -> Pt {
        Pt::new(
            (self.min.x + self.max.x) * 0.5,
            (self.min.y + self.max.y) * 0.5,
        )
    }

    #[cfg(test)]
    pub fn left_center(self) -> Pt {
        Pt::new(self.min.x, (self.min.y + self.max.y) * 0.5)
    }

    #[cfg(test)]
    pub fn right_center(self) -> Pt {
        Pt::new(self.max.x, (self.min.y + self.max.y) * 0.5)
    }

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }

    /// The rectangle with these two opposite corners.
    pub fn spanning(a: Pt, b: Pt) -> Self {
        Self {
            min: Pt::new(a.x.min(b.x), a.y.min(b.y)),
            max: Pt::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    pub fn intersects(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: Pt::new(self.min.x.min(other.min.x), self.min.y.min(other.min.y)),
            max: Pt::new(self.max.x.max(other.max.x), self.max.y.max(other.max.y)),
        }
    }

    pub fn expand(self, delta: f32) -> Self {
        Self {
            min: Pt::new(self.min.x - delta, self.min.y - delta),
            max: Pt::new(self.max.x + delta, self.max.y + delta),
        }
    }

    pub fn expand_xy(self, dx: f32, dy: f32) -> Self {
        Self {
            min: Pt::new(self.min.x - dx, self.min.y - dy),
            max: Pt::new(self.max.x + dx, self.max.y + dy),
        }
    }

    #[cfg(test)]
    pub fn is_finite(self) -> bool {
        self.min.x.is_finite()
            && self.min.y.is_finite()
            && self.max.x.is_finite()
            && self.max.y.is_finite()
    }
}

/// Fallback logical size of a step card when a node kind is not specified.
pub const CARD: Pt = Pt::new(212.0, 82.0);
/// Spacing between columns and rows in automatic layout.
pub const COLUMN_GAP: f32 = 96.0;
pub const ROW_GAP: f32 = 34.0;
#[cfg(test)]
pub const COLUMN: f32 = 296.0;
pub(super) const PORT_RADIUS: f32 = 5.0;
/// Screen-space snap distance to an input port at 100% zoom.
pub(super) const SNAP: f32 = 24.0;
/// Screen-space click distance to select an arrow at 100% zoom.
pub(super) const EDGE_REACH: f32 = 6.0;
pub const ZOOM: RangeInclusive<f32> = 0.25..=1.5;
/// Screen pixels a drag must move before the canvas redraws.
pub(in crate::ui::workflows) const MIN_MOVE: f32 = 0.5;
pub(super) const MARGIN: f32 = 56.0;
pub(super) const MIN_VIEW: Pt = Pt::new(900.0, 560.0);

#[derive(Clone, Debug)]
pub(in crate::ui::workflows) enum DragMode {
    Pan {
        last_screen: Pt,
    },
    /// The grabbed card and every card moving with it, from where each was.
    Node {
        grabbed: String,
        start: Pt,
        from: Vec<(String, [f32; 2])>,
        moved: bool,
    },
    /// The selection box, over what was selected before it.
    Marquee {
        start: Pt,
        end: Pt,
        base: std::collections::BTreeSet<String>,
    },
    Connect {
        from: String,
    },
}

/// Camera and interaction state kept by the canvas between renders.
pub struct State {
    /// Scene coordinate mapped to the top-left of the canvas viewport.
    pub pan: Pt,
    /// Current camera zoom factor within `ZOOM`.
    pub zoom: f32,
    /// Interface zoom: window pixels per logical unit, set on each render.
    pub ui: f32,
    /// When `true`, the next render fits the camera to all cards.
    pub fit_pending: bool,
    /// Selected dependency arrow `(from, to)`.
    pub edge: Option<(String, String)>,
    /// Step ID an arrow is currently being dragged from.
    pub connecting: Option<String>,
    /// The port of that step the arrow leaves by.
    pub(super) port: Port,
    /// Last known pointer position in scene coordinates.
    pub pointer_scene: Option<Pt>,
    /// Last measured canvas viewport bounds in window pixels.
    pub viewport_bounds: Bounds<Pixels>,
    /// Node id currently under the pointer for hover glow & border polish.
    pub hovered_node: Option<String>,
    /// Whether the searchable "+ Add step" catalog popover is open.
    pub picker_open: bool,
    /// Search input state for the "+ Add step" catalog popover.
    pub picker_query: Option<Entity<gpui_kit::component::input::InputState>>,
    pub(super) picker_locale: Option<Locale>,
    pub(super) picker_sub: Option<Subscription>,
    pub(in crate::ui::workflows) drag: Option<DragMode>,
    pub(super) focus_handle: Option<FocusHandle>,
    pub(super) geometry: Option<Geometry>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            pan: Pt::ZERO,
            zoom: 1.0,
            ui: 1.0,
            fit_pending: true,
            edge: None,
            connecting: None,
            port: Port::Out,
            pointer_scene: None,
            viewport_bounds: Bounds::default(),
            hovered_node: None,
            picker_open: false,
            picker_query: None,
            picker_locale: None,
            picker_sub: None,
            drag: None,
            focus_handle: None,
            geometry: None,
        }
    }
}

impl State {
    pub fn copy_camera_from(&mut self, other: &Self) {
        self.pan = other.pan;
        self.zoom = other.zoom;
        self.fit_pending = other.fit_pending;
        self.focus_handle.clone_from(&other.focus_handle);
    }

    pub(crate) fn focus_handle(&self) -> Option<FocusHandle> {
        self.focus_handle.clone()
    }

    /// Window pixels per scene unit.
    pub fn factor(&self) -> f32 {
        self.zoom * self.ui
    }

    pub fn screen_to_scene(&self, screen: Point<Pixels>) -> Pt {
        let ox: f32 = self.viewport_bounds.origin.x.into();
        let oy: f32 = self.viewport_bounds.origin.y.into();
        let sx: f32 = screen.x.into();
        let sy: f32 = screen.y.into();
        Pt::new(
            self.pan.x + (sx - ox) / self.factor(),
            self.pan.y + (sy - oy) / self.factor(),
        )
    }

    /// The part of the scene the canvas shows, unless it was never laid out.
    pub(in crate::ui::workflows) fn visible_scene(&self) -> Option<Rect2> {
        let size = self.viewport_bounds.size;
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let far = Pt::new(w, h).scale(1.0 / self.factor());
        (w > 1.0 && h > 1.0).then(|| Rect2::from_min_size(self.pan, far))
    }

    pub fn viewport_center_scene(&self) -> Pt {
        let w: f32 = self.viewport_bounds.size.width.into();
        let h: f32 = self.viewport_bounds.size.height.into();
        if w <= 1.0 || h <= 1.0 {
            return Pt::new(120.0, 120.0);
        }
        Pt::new(
            self.pan.x + (w * 0.5) / self.factor(),
            self.pan.y + (h * 0.5) / self.factor(),
        )
    }

    pub fn fit_to(&mut self, cards: &[(String, Rect2)]) {
        let w = f32::from(self.viewport_bounds.size.width) / self.ui;
        let h = f32::from(self.viewport_bounds.size.height) / self.ui;
        let vw = if w > 40.0 { w } else { 900.0 };
        let vh = if h > 40.0 { h } else { 560.0 };
        let target = bounds(cards);
        let z = (vw / target.width())
            .min(vh / target.height())
            .clamp(*ZOOM.start(), *ZOOM.end());
        self.zoom = z;
        let center = target.center();
        self.pan = Pt::new(center.x - (vw * 0.5) / z, center.y - (vh * 0.5) / z);
        self.fit_pending = false;
    }

    pub fn center_on(&mut self, scene_center: Pt) {
        let w = f32::from(self.viewport_bounds.size.width) / self.ui;
        let h = f32::from(self.viewport_bounds.size.height) / self.ui;
        let vw = if w > 40.0 { w } else { 900.0 };
        let vh = if h > 40.0 { h } else { 560.0 };
        self.pan = Pt::new(
            scene_center.x - (vw * 0.5) / self.zoom,
            scene_center.y - (vh * 0.5) / self.zoom,
        );
    }

    pub fn zoom_at(&mut self, factor: f32, anchor_screen: Point<Pixels>) {
        let before = self.screen_to_scene(anchor_screen);
        let next = (self.zoom * factor).clamp(*ZOOM.start(), *ZOOM.end());
        self.zoom = next;
        let ox: f32 = self.viewport_bounds.origin.x.into();
        let oy: f32 = self.viewport_bounds.origin.y.into();
        let sx: f32 = anchor_screen.x.into();
        let sy: f32 = anchor_screen.y.into();
        let factor = self.factor();
        self.pan = Pt::new(before.x - (sx - ox) / factor, before.y - (sy - oy) / factor);
    }
}
