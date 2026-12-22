//! `PaneSurface`: the widget that shows a pane's GL frames.
//!
//! It covers the whole pane wrapper (header strip included), follows the
//! device size and fractional scale of its `GdkSurface`, asks its `Presenter`
//! for a frame inside `snapshot()` while visible, and appends the newest
//! texture 1:1 with device pixels from a device-pixel-snapped origin.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene};
use tililix_render::types::{CellMetrics, SrgbAlpha};

use tililix_core::{MIN_PANE_COLS, MIN_PANE_ROWS};

use crate::presenter::Presenter;

/// Called inside `snapshot()` while visible, with the presenter mutably borrowed.
type FrameFunc = dyn Fn(&PaneSurface, &mut dyn Presenter);
/// Called after the presenter was resized, with no presenter borrow held.
type GeometryFunc = dyn Fn(&PaneSurface, SurfaceGeometry);

/// What the presenter and the grid see: device size, fractional scale, inset in device px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SurfaceGeometry {
    pub(crate) size_px: (u32, u32),
    pub(crate) scale: f64,
    pub(crate) top_inset_px: u32,
}

mod imp {
    use super::*;

    /// State of [`super::PaneSurface`]; the callbacks are borrowed only while they run.
    pub struct PaneSurface {
        pub(super) presenter: RefCell<Option<Box<dyn Presenter>>>,
        pub(super) frame_func: RefCell<Option<Box<FrameFunc>>>,
        pub(super) geometry_func: RefCell<Option<Box<GeometryFunc>>>,
        pub(super) top_inset_logical: Cell<i32>,
        pub(super) geometry: Cell<SurfaceGeometry>,
        pub(super) render_visible: Cell<bool>,
        pub(super) fallback_bg: Cell<Option<SrgbAlpha>>,
        pub(super) scale_watch: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
        /// The font whose cells set the minimum; `None` until the pane has one.
        pub(super) min_metrics: Cell<Option<CellMetrics>>,
        /// What `measure` reports, logical px; kept equal to what the last
        /// `refresh_min` computed so a change queues exactly one resize.
        pub(super) min_logical: Cell<(i32, i32)>,
    }

    impl Default for PaneSurface {
        fn default() -> Self {
            Self {
                presenter: RefCell::new(None),
                frame_func: RefCell::new(None),
                geometry_func: RefCell::new(None),
                top_inset_logical: Cell::new(0),
                geometry: Cell::new(SurfaceGeometry {
                    size_px: (0, 0),
                    scale: 1.0,
                    top_inset_px: 0,
                }),
                render_visible: Cell::new(true),
                fallback_bg: Cell::new(None),
                scale_watch: RefCell::new(None),
                min_metrics: Cell::new(None),
                min_logical: Cell::new((0, 0)),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PaneSurface {
        const NAME: &'static str = "TililixPaneSurface";
        type Type = super::PaneSurface;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("tililix-pane-surface");
            // GtkDrawingArea's role: the AT-SPI tree must not change.
            klass.set_accessible_role(gtk4::AccessibleRole::Generic);
        }
    }

    impl ObjectImpl for PaneSurface {
        fn constructed(&self) {
            self.parent_constructed();
            let widget = self.obj();
            widget.set_cursor_from_name(Some("text"));
            widget.set_hexpand(true);
            widget.set_vexpand(true);
        }
    }

    impl WidgetImpl for PaneSurface {
        /// The grid floor ([`MIN_PANE_COLS`] x [`MIN_PANE_ROWS`] cells plus the top inset) on both axes, so
        /// the panes' `GtkPaned`s, which never shrink their children, bound
        /// drags, keyboard resizes and window resizes. Natural equals minimum:
        /// the pane expands into whatever its parent gives it.
        fn measure(&self, orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (width, height) = self.min_logical.get();
            let min = if orientation == gtk4::Orientation::Horizontal {
                width
            } else {
                height
            };
            (min, min, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.update_geometry();
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            self.draw(snapshot);
        }

        fn realize(&self) {
            self.parent_realize();
            let widget = self.obj();
            if let Some(surface) = widget.native().and_then(|native| native.surface()) {
                let weak = widget.downgrade();
                let id = surface.connect_scale_notify(move |_| {
                    if let Some(widget) = weak.upgrade() {
                        widget.imp().update_geometry();
                    }
                });
                *self.scale_watch.borrow_mut() = Some((surface, id));
            }
            self.update_geometry();
        }

        fn unrealize(&self) {
            if let Some((surface, id)) = self.scale_watch.borrow_mut().take() {
                surface.disconnect(id);
            }
            self.parent_unrealize();
        }
    }

    impl PaneSurface {
        /// The native surface's fractional scale, or the integer widget scale before realize.
        pub(super) fn current_scale(&self) -> f64 {
            let widget = self.obj();
            widget
                .native()
                .and_then(|native| native.surface())
                .map_or_else(
                    || f64::from(widget.scale_factor()),
                    |surface| surface.scale(),
                )
        }

        /// Recomputes the minimum from the stored metrics and the current
        /// geometry (scale, top inset); queues a resize when it moved.
        pub(super) fn refresh_min(&self) {
            let geometry = self.geometry.get();
            let min = self.min_metrics.get().map_or((0, 0), |metrics| {
                super::min_size_logical(
                    &metrics,
                    MIN_PANE_COLS,
                    MIN_PANE_ROWS,
                    geometry.top_inset_px,
                    geometry.scale,
                )
            });
            if self.min_logical.replace(min) != min {
                self.obj().queue_resize();
            }
        }

        /// Recomputes the geometry. On a change: resizes the presenter, releases that borrow,
        /// then runs the geometry func and queues a draw.
        pub(super) fn update_geometry(&self) {
            let widget = self.obj();
            let scale = sane_scale(self.current_scale());
            let geometry = SurfaceGeometry {
                size_px: device_size((widget.width(), widget.height()), scale),
                scale,
                top_inset_px: inset_px(self.top_inset_logical.get(), scale),
            };
            if geometry == self.geometry.get() {
                return;
            }
            self.geometry.set(geometry);
            if let Some(presenter) = self.presenter.borrow_mut().as_mut() {
                presenter.resize(geometry.size_px, geometry.scale);
            }
            if let Some(func) = self.geometry_func.borrow().as_ref() {
                func(&widget, geometry);
            }
            widget.queue_draw();
        }

        /// Asks for a frame while visible, in the encoding the window's GSK renderer can show,
        /// then appends the newest texture at `px / scale` from a snapped origin and fills what
        /// it leaves bare (snapping slivers included) with the fallback colour.
        fn draw(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            let geometry = self.geometry.get();
            let texture = {
                let mut slot = self.presenter.borrow_mut();
                let Some(presenter) = slot.as_mut() else {
                    return;
                };
                if self.render_visible.get() {
                    let renderer = widget.native().and_then(|native| native.renderer());
                    let name = renderer.as_ref().map(|r| r.type_().name());
                    let mode =
                        crate::presenter::present_mode_for(name, crate::presenter::runtime_gtk());
                    crate::presenter::log_present_choice(name, mode);
                    presenter.set_present_mode(mode);
                    if let Some(func) = self.frame_func.borrow().as_ref() {
                        func(&widget, presenter.as_mut());
                    }
                }
                presenter.latest()
            };
            let size = (f64::from(widget.width()), f64::from(widget.height()));
            let texture_size = texture.as_ref().map_or((0.0, 0.0), |t| {
                (
                    f64::from(t.width()) / geometry.scale,
                    f64::from(t.height()) / geometry.scale,
                )
            });
            let (dx, dy) = self.snap_offset(geometry.scale);
            if let Some(bg) = self.fallback_bg.get() {
                let color = gdk::RGBA::new(
                    f32::from(bg.rgb[0]) / 255.0,
                    f32::from(bg.rgb[1]) / 255.0,
                    f32::from(bg.rgb[2]) / 255.0,
                    bg.alpha,
                );
                for (x, y, w, h) in uncovered(size, (dx, dy), texture_size) {
                    snapshot.append_color(
                        &color,
                        &graphene::Rect::new(x as f32, y as f32, w as f32, h as f32),
                    );
                }
            }
            let Some(texture) = texture else {
                return;
            };
            snapshot.append_texture(
                &texture,
                &graphene::Rect::new(
                    dx as f32,
                    dy as f32,
                    texture_size.0 as f32,
                    texture_size.1 as f32,
                ),
            );
        }

        /// Logical offset that moves this widget's origin onto a device pixel of its surface.
        fn snap_offset(&self, scale: f64) -> (f64, f64) {
            let widget = self.obj();
            let Some(native) = widget.native() else {
                return (0.0, 0.0);
            };
            let Some(point) = widget.compute_point(&native, &graphene::Point::new(0.0, 0.0)) else {
                return (0.0, 0.0);
            };
            let (tx, ty) = native.surface_transform();
            let origin = (f64::from(point.x()) + tx, f64::from(point.y()) + ty);
            let snapped = snapped_origin(origin, scale);
            (snapped.0 - origin.0, snapped.1 - origin.1)
        }
    }
}

glib::wrapper! {
    /// The terminal's drawing widget: covers the whole pane wrapper, cursor "text", expands,
    /// same accessible role as GtkDrawingArea. Appends the presenter's texture unstretched.
    /// Its `measure` is the [`MIN_PANE_COLS`] x [`MIN_PANE_ROWS`] cell floor.
    pub struct PaneSurface(ObjectSubclass<imp::PaneSurface>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl PaneSurface {
    /// A visible surface drawing through `presenter`, with no inset and no fallback colour;
    /// registered with the app GL context so a recreation redraws it, and woken when a texture
    /// returns after a skipped frame.
    pub(crate) fn new(presenter: Box<dyn Presenter>) -> Self {
        let surface: Self = glib::Object::new();
        *surface.imp().presenter.borrow_mut() = Some(presenter);
        // A frame skipped for want of a texture is drawn once one returns.
        let weak = glib::SendWeakRef::from(surface.downgrade());
        surface.with_presenter(|presenter| {
            presenter.set_waker(Arc::new(move || {
                let weak = weak.clone();
                glib::idle_add_once(move || {
                    if let Some(surface) = weak.upgrade() {
                        surface.queue_draw();
                    }
                });
            }));
        });
        if let Some(app) = crate::gl_context::app_gl() {
            app.register_surface(&surface);
        }
        surface
    }

    /// Called inside `snapshot()` when visible, with the presenter mutably borrowed:
    /// refresh the snapshot, build params, call `frame`. May call `geometry()`.
    pub(crate) fn set_frame_func(&self, f: impl Fn(&PaneSurface, &mut dyn Presenter) + 'static) {
        *self.imp().frame_func.borrow_mut() = Some(Box::new(f));
        self.queue_draw();
    }

    /// After size_allocate, a fractional-scale change or an inset change. The surface has
    /// already called `Presenter::resize`; no presenter borrow is held (`with_presenter` allowed).
    pub(crate) fn set_geometry_func(&self, f: impl Fn(&PaneSurface, SurfaceGeometry) + 'static) {
        *self.imp().geometry_func.borrow_mut() = Some(Box::new(f));
    }

    /// Logical px; stored as ceil(× scale) device px.
    pub(crate) fn set_top_inset(&self, logical_px: i32) {
        self.imp().top_inset_logical.set(logical_px.max(0));
        self.imp().update_geometry();
    }

    /// The cells that set the minimum size `measure` reports (`None`: no
    /// minimum, as before the pane has a font). The owner calls it after every
    /// change of metrics, scale or top inset: the minimum uses the geometry
    /// as of this call.
    pub(crate) fn set_min_metrics(&self, metrics: Option<CellMetrics>) {
        self.imp().min_metrics.set(metrics);
        self.imp().refresh_min();
    }

    /// Never borrows the presenter.
    pub(crate) fn geometry(&self) -> SurfaceGeometry {
        self.imp().geometry.get()
    }

    /// Hidden surfaces never render, not even for a paintable; the presenter frees its targets.
    pub(crate) fn set_render_visible(&self, visible: bool) {
        if self.imp().render_visible.replace(visible) == visible {
            return;
        }
        self.with_presenter(|presenter| presenter.set_visible(visible));
        self.queue_draw();
    }

    /// Fills area the texture does not cover, and a hidden pane with no frame yet.
    pub(crate) fn set_fallback_background(&self, bg: SrgbAlpha) {
        self.imp().fallback_bg.set(Some(bg));
        self.queue_draw();
    }

    /// Runs `f` on the presenter; not from inside the frame func (it already holds it).
    pub(crate) fn with_presenter<T>(&self, f: impl FnOnce(&mut dyn Presenter) -> T) -> T {
        let mut slot = self.imp().presenter.borrow_mut();
        f(slot
            .as_mut()
            .expect("PaneSurface::new sets the presenter")
            .as_mut())
    }
}

/// Float error below this is not a real fraction of a device pixel.
const PX_EPSILON: f64 = 1e-6;

/// A usable scale: finite and positive, else 1.
fn sane_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// `v` rounded up to a whole device pixel, ignoring float noise; negative or NaN gives 0.
fn ceil_px(v: f64) -> u32 {
    let up = (v - PX_EPSILON).ceil();
    if up.is_finite() && up > 0.0 {
        up.min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// The smallest logical size, px, whose [`device_size`] holds `cols` x `rows`
/// cells of `metrics` below a `top_inset_px` strip: what `measure` reports.
pub(crate) fn min_size_logical(
    metrics: &CellMetrics,
    cols: usize,
    rows: usize,
    top_inset_px: u32,
    scale: f64,
) -> (i32, i32) {
    let (width, height) = metrics.min_size_px(cols, rows, top_inset_px);
    (min_logical(width, scale), min_logical(height, scale))
}

/// The smallest whole logical px count `l` with `ceil_px(l × scale) >= device_px`.
///
/// Not `ceil(device_px / scale)`: [`device_size`] rounds up too, so at a
/// fractional scale that quotient can be one logical px more than the grid
/// needs. `scale` is held to 0.01..=1000 so the search stays short.
fn min_logical(device_px: u32, scale: f64) -> i32 {
    let scale = sane_scale(scale).clamp(0.01, 1000.0);
    // A start at or below the answer; the loop climbs a few steps at most.
    let mut logical = (((f64::from(device_px) - 1.0) / scale).floor() - 1.0).max(0.0) as i64;
    while i64::from(ceil_px(logical as f64 * scale)) < i64::from(device_px) {
        logical += 1;
    }
    i32::try_from(logical).unwrap_or(i32::MAX)
}

/// (ceil(w × scale), ceil(h × scale)).
pub(crate) fn device_size(logical: (i32, i32), scale: f64) -> (u32, u32) {
    let scale = sane_scale(scale);
    (
        ceil_px(f64::from(logical.0) * scale),
        ceil_px(f64::from(logical.1) * scale),
    )
}

/// Origin snapped to a device pixel, returned in logical px.
pub(crate) fn snapped_origin(origin_logical: (f64, f64), scale: f64) -> (f64, f64) {
    let scale = sane_scale(scale);
    (
        (origin_logical.0 * scale).round() / scale,
        (origin_logical.1 * scale).round() / scale,
    )
}

/// The top inset in device px: ceil(logical × scale), at least 0.
pub(crate) fn inset_px(logical: i32, scale: f64) -> u32 {
    ceil_px(f64::from(logical) * sane_scale(scale))
}

/// Logical rects `(x, y, w, h)` of a `widget`-sized area that a texture of `texture` logical
/// size drawn at `origin` (the snapped offset, within half a device pixel of 0) leaves bare:
/// full-height left and right strips, then top and bottom strips between them. They never
/// overlap the texture or each other, so a translucent fill never compounds.
fn uncovered(
    widget: (f64, f64),
    origin: (f64, f64),
    texture: (f64, f64),
) -> Vec<(f64, f64, f64, f64)> {
    let x0 = origin.0.clamp(0.0, widget.0);
    let x1 = (origin.0 + texture.0).clamp(x0, widget.0);
    let y0 = origin.1.clamp(0.0, widget.1);
    let y1 = (origin.1 + texture.1).clamp(y0, widget.1);
    let mut rects = Vec::new();
    if x0 > 0.0 {
        rects.push((0.0, 0.0, x0, widget.1));
    }
    if x1 < widget.0 {
        rects.push((x1, 0.0, widget.0 - x1, widget.1));
    }
    if x1 > x0 {
        if y0 > 0.0 {
            rects.push((x0, 0.0, x1 - x0, y0));
        }
        if y1 < widget.1 {
            rects.push((x0, y1, x1 - x0, widget.1 - y1));
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::presenter::test_support::*;
    use crate::presenter::{InlinePresenter, PresenterCounters};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use tililix_render::compat::Snapshot;
    use tililix_render::types::{FrameParams, GlError, RenderError};

    /// `x` is `want` to well under a millionth of a pixel.
    fn close(x: f64, want: f64) -> bool {
        (x - want).abs() < 1e-9
    }

    #[test]
    fn device_size_rounds_up_without_float_noise() {
        assert_eq!(device_size((100, 40), 1.0), (100, 40));
        assert_eq!(
            device_size((100, 40), 1.1),
            (110, 44),
            "110.00000000000001 is 110"
        );
        assert_eq!(device_size((101, 40), 1.25), (127, 50));
        assert_eq!(device_size((101, 41), 1.5), (152, 62));
        assert_eq!(device_size((100, 40), 2.0), (200, 80));
        assert_eq!(device_size((-5, 0), 1.25), (0, 0));
        assert_eq!(
            device_size((100, 40), f64::NAN),
            (100, 40),
            "a broken scale counts as 1"
        );
        assert_eq!(device_size((100, 40), 0.0), (100, 40));
    }

    fn cell(width: u32, height: u32) -> CellMetrics {
        CellMetrics {
            width,
            height,
            ..CellMetrics::default()
        }
    }

    /// At the minimum the grid is exactly the pane minimum; one logical px less on
    /// either axis gives fewer. The surface's own rounding (`device_size`)
    /// is what the grid sees, so the fractional scales are the point.
    #[test]
    fn the_minimum_is_exactly_the_grid_floor_at_any_scale_and_cell() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for (cw, ch) in [
                (5, 11),
                (6, 12),
                (7, 14),
                (8, 17),
                (9, 19),
                (10, 20),
                (13, 27),
                (17, 35),
            ] {
                for inset_logical in [0, 34] {
                    let m = cell(cw, ch);
                    let inset = inset_px(inset_logical, scale);
                    let (w, h) = min_size_logical(&m, MIN_PANE_COLS, MIN_PANE_ROWS, inset, scale);
                    let grid = |w: i32, h: i32| m.grid_size(device_size((w, h), scale), inset);
                    let ctx = format!("scale {scale}, cell {cw}x{ch}, inset {inset_logical}");
                    assert_eq!(grid(w, h), (MIN_PANE_ROWS, MIN_PANE_COLS), "{ctx}");
                    assert!(grid(w - 1, h).1 < MIN_PANE_COLS, "one px narrower: {ctx}");
                    assert!(grid(w, h - 1).0 < MIN_PANE_ROWS, "one px shorter: {ctx}");
                }
            }
        }
    }

    #[test]
    fn the_minimum_is_not_always_ceil_of_device_over_scale() {
        // 112 device px at 1.25: 89 logical px already give 112 (ceil(111.25)).
        assert_eq!(min_logical(112, 1.25), 89);
        assert_eq!(min_logical(0, 1.5), 0);
        assert_eq!(min_logical(1, 1.0), 1);
    }

    #[test]
    fn the_minimum_survives_hostile_scales_and_sizes() {
        for scale in [f64::NAN, f64::INFINITY, -2.0, 0.0, 1e-300, 1e300] {
            let (w, h) = min_size_logical(&cell(10, 20), MIN_PANE_COLS, MIN_PANE_ROWS, 34, scale);
            assert!(w >= 0 && h >= 0, "scale {scale}");
        }
        assert_eq!(min_logical(u32::MAX, 1e-9), i32::MAX);
        let huge = cell(u32::MAX, u32::MAX);
        assert_eq!(min_size_logical(&huge, 16, 8, u32::MAX, 1.0).0, i32::MAX);
    }

    #[test]
    fn inset_px_rounds_up() {
        assert_eq!(inset_px(34, 1.0), 34);
        assert_eq!(inset_px(34, 1.25), 43);
        assert_eq!(inset_px(34, 1.5), 51);
        assert_eq!(inset_px(3, 1.25), 4);
        assert_eq!(inset_px(34, 2.0), 68);
        assert_eq!(inset_px(-3, 2.0), 0);
    }

    #[test]
    fn snapped_origin_lands_on_a_device_pixel() {
        let (x, y) = snapped_origin((10.3, 7.0), 1.25);
        assert!(close(x, 10.4) && close(y, 7.2), "({x}, {y})");
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for origin in [(0.0, 0.0), (0.3, 17.9), (123.45, 678.9)] {
                let (x, y) = snapped_origin(origin, scale);
                assert!(close(x * scale, (x * scale).round()), "x {x} at {scale}");
                assert!(close(y * scale, (y * scale).round()), "y {y} at {scale}");
                assert!((x - origin.0).abs() <= 0.5 / scale + 1e-9, "moved too far");
            }
        }
        assert_eq!(snapped_origin((12.0, 30.0), 2.0), (12.0, 30.0));
        assert_eq!(snapped_origin((0.3, 0.3), f64::NAN), (0.0, 0.0));
    }

    #[test]
    fn uncovered_strips_never_overlap_the_texture() {
        let at_origin = |widget, texture| uncovered(widget, (0.0, 0.0), texture);
        assert_eq!(
            at_origin((100.0, 50.0), (80.0, 40.0)),
            vec![(80.0, 0.0, 20.0, 50.0), (0.0, 40.0, 80.0, 10.0)]
        );
        assert!(at_origin((100.0, 50.0), (100.0, 50.0)).is_empty());
        assert!(
            at_origin((100.0, 50.0), (101.0, 51.0)).is_empty(),
            "a texture may overhang"
        );
        assert_eq!(
            at_origin((100.0, 50.0), (0.0, 0.0)),
            vec![(0.0, 0.0, 100.0, 50.0)]
        );
        assert_eq!(
            at_origin((100.0, 50.0), (100.0, 30.0)),
            vec![(0.0, 30.0, 100.0, 20.0)]
        );
    }

    #[test]
    fn uncovered_strips_follow_the_snapped_offset() {
        // Moved right and down: the left and top slivers are bare too.
        assert_eq!(
            uncovered((100.0, 50.0), (0.4, 0.2), (100.0, 50.0)),
            vec![(0.0, 0.0, 0.4, 50.0), (0.4, 0.0, 99.6, 0.2)]
        );
        // Moved left and up: the texture overhangs there, the right and bottom are bare.
        let rects = uncovered((100.0, 50.0), (-0.4, -0.2), (100.0, 50.0));
        assert_eq!(rects.len(), 2, "{rects:?}");
        let (x, y, w, h) = rects[0];
        assert!(
            close(x, 99.6) && y == 0.0 && close(w, 0.4) && h == 50.0,
            "{rects:?}"
        );
        let (x, y, w, h) = rects[1];
        assert!(
            x == 0.0 && close(y, 49.8) && close(w, 99.6) && close(h, 0.2),
            "{rects:?}"
        );
        // Every strip together with the texture tiles the widget exactly once.
        for origin in [(0.4, 0.2), (-0.4, -0.2), (0.3, -0.1), (0.0, 0.0)] {
            let texture = (80.0, 40.0);
            let bare: f64 = uncovered((100.0, 50.0), origin, texture)
                .iter()
                .map(|(_, _, w, h)| w * h)
                .sum();
            let covered = (texture.0 + origin.0.min(0.0)) * (texture.1 + origin.1.min(0.0));
            assert!(
                close(bare + covered, 100.0 * 50.0),
                "{origin:?}: {bare} + {covered}"
            );
        }
    }

    /// A window holding one `PaneSurface` on `ClearRenderer`, cleared to `bg` from a shared
    /// snapshot every time a frame is asked for.
    fn shown_surface(
        size: (i32, i32),
        bg: SrgbAlpha,
    ) -> (gtk4::Window, PaneSurface, Rc<RefCell<Snapshot>>) {
        let (presenter, font) = clear_presenter((0, 0), 1.0);
        let surface = PaneSurface::new(Box::new(presenter));
        let snap = Rc::new(RefCell::new(snapshot_of(b"idle")));
        let shared = Rc::clone(&snap);
        surface.set_frame_func(move |surface, presenter| {
            // geometry() never borrows the presenter, so this is allowed here.
            let g = surface.geometry();
            let p: FrameParams = params(g.size_px, g.scale, g.top_inset_px, bg, font);
            presenter.frame(&shared.borrow(), &p);
        });
        surface.set_size_request(size.0, size.1);
        let window = gtk4::Window::new();
        window.set_resizable(false);
        window.set_child(Some(&surface));
        window.present();
        (window, surface, snap)
    }

    /// The presenter's counters.
    fn counters(surface: &PaneSurface) -> PresenterCounters {
        surface.with_presenter(|p| p.counters())
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_role"]
    fn pane_surface_role_cursor_and_expand_match_the_drawing_area() {
        crate::test_display::init_test_display();
        let presenter = InlinePresenter::with_renderer(app_gl(), ClearRenderer::default());
        let surface = PaneSurface::new(Box::new(presenter));
        assert_eq!(
            surface.accessible_role(),
            gtk4::DrawingArea::new().accessible_role()
        );
        let cursor = surface.cursor().and_then(|c| c.name());
        assert_eq!(cursor.as_deref(), Some("text"));
        assert!(surface.hexpands() && surface.vexpands());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_minimum"]
    fn pane_surface_minimum_reports_the_grid_floor_through_measure() {
        crate::test_display::init_test_display();
        let presenter = InlinePresenter::with_renderer(app_gl(), ClearRenderer::default());
        let surface = PaneSurface::new(Box::new(presenter));
        let reported = |s: &PaneSurface| {
            (
                s.measure(gtk4::Orientation::Horizontal, -1).0,
                s.measure(gtk4::Orientation::Vertical, -1).0,
            )
        };
        assert_eq!(reported(&surface), (0, 0), "no font yet: no minimum");

        let metrics = cell(10, 20);
        surface.set_min_metrics(Some(metrics));
        let (width, height) = (MIN_PANE_COLS as i32 * 10, MIN_PANE_ROWS as i32 * 20);
        assert_eq!(reported(&surface), (width, height));

        // The pane refreshes the minimum after a geometry change; a bare
        // surface is told again.
        surface.set_top_inset(34);
        surface.set_min_metrics(Some(metrics));
        assert_eq!(reported(&surface), (width, height + 34));

        surface.set_min_metrics(None);
        assert_eq!(reported(&surface), (0, 0));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_inset"]
    fn pane_surface_inset_change_fires_the_geometry_func_after_resize() {
        crate::test_display::init_test_display();
        let (window, surface, _snap) = shown_surface((320, 160), RED);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders >= 1),
            "never drawn"
        );
        let before = surface.geometry();
        assert_eq!(
            before.size_px,
            device_size((surface.width(), surface.height()), before.scale)
        );
        // The geometry func runs with no presenter borrow: `with_presenter` works inside it,
        // and the presenter has already been resized.
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        surface.set_geometry_func(move |surface, geometry| {
            let metrics = surface.with_presenter(|p| p.metrics());
            log.borrow_mut().push((geometry, metrics.is_some()));
        });

        surface.set_top_inset(34);
        let expected = SurfaceGeometry {
            top_inset_px: inset_px(34, before.scale),
            ..before
        };
        assert_eq!(
            *seen.borrow(),
            vec![(expected, true)],
            "one call: same size, new inset"
        );
        assert_eq!(surface.geometry(), expected);
        surface.set_top_inset(34);
        assert_eq!(seen.borrow().len(), 1, "an unchanged inset fires nothing");
        window.close();
    }

    /// What `surface` draws when a paintable snapshots it (as the tab overview does). A
    /// paintable shows the widget's last drawn node, which `queue_draw` drops: the main loop
    /// runs first so a queued draw has happened.
    fn paint(surface: &PaneSurface) -> Option<gtk4::gsk::RenderNode> {
        pump_frames(surface, 2);
        let paintable = gtk4::WidgetPaintable::new(Some(surface));
        let snapshot = gtk4::Snapshot::new();
        paintable.snapshot(
            &snapshot,
            f64::from(surface.width()),
            f64::from(surface.height()),
        );
        snapshot.to_node()
    }

    /// Every node of `node`'s tree, depth first.
    fn flatten(node: &gtk4::gsk::RenderNode, out: &mut Vec<gtk4::gsk::RenderNode>) {
        use gtk4::gsk;
        out.push(node.clone());
        let children: Vec<gsk::RenderNode> =
            if let Some(c) = node.downcast_ref::<gsk::ContainerNode>() {
                (0..c.n_children()).map(|i| c.child(i)).collect()
            } else if let Some(n) = node.downcast_ref::<gsk::TransformNode>() {
                vec![n.child()]
            } else if let Some(n) = node.downcast_ref::<gsk::ClipNode>() {
                vec![n.child()]
            } else if let Some(n) = node.downcast_ref::<gsk::RoundedClipNode>() {
                vec![n.child()]
            } else if let Some(n) = node.downcast_ref::<gsk::OpacityNode>() {
                vec![n.child()]
            } else if let Some(n) = node.downcast_ref::<gsk::DebugNode>() {
                vec![n.child()]
            } else {
                Vec::new()
            };
        for child in &children {
            flatten(child, out);
        }
    }

    /// Logical (w, h) of every texture node `surface` paints.
    fn painted_textures(surface: &PaneSurface) -> Vec<(f32, f32)> {
        let mut nodes = Vec::new();
        if let Some(node) = paint(surface) {
            flatten(&node, &mut nodes);
        }
        nodes
            .iter()
            .filter(|n| n.downcast_ref::<gtk4::gsk::TextureNode>().is_some())
            .map(|n| (n.bounds().width(), n.bounds().height()))
            .collect()
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_presents"]
    fn pane_surface_presents_a_texture() {
        crate::test_display::init_test_display();
        let (window, surface, _snap) = shown_surface((320, 160), RED);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders >= 1),
            "no frame rendered"
        );
        let g = surface.geometry();
        let texture = surface.with_presenter(|p| p.latest()).expect("a texture");
        assert_eq!(
            (texture.width() as u32, texture.height() as u32),
            g.size_px,
            "texture is 1:1 with the device size"
        );
        assert_eq!(first_pixel(&texture), [255, 0, 0, 255]);
        surface.queue_draw();
        let painted = painted_textures(&surface);
        let logical = (
            g.size_px.0 as f32 / g.scale as f32,
            g.size_px.1 as f32 / g.scale as f32,
        );
        assert_eq!(painted, vec![logical], "one texture at px / scale");
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_gsk"]
    fn pane_surface_gsk_composites_a_direct_frame_in_srgb() {
        crate::test_display::init_test_display();
        let translucent = SrgbAlpha {
            rgb: [0x80, 0x40, 0x20],
            alpha: 0.5,
        };
        let (window, surface, _snap) = shown_surface((64, 32), translucent);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders >= 1),
            "no frame rendered"
        );
        let texture = surface.with_presenter(|p| p.latest()).expect("a texture");
        assert!(
            texture.color_state() == gdk4::ColorState::srgb_linear(),
            "the GL renderer of the test display gets direct frames"
        );
        let renderer = surface
            .native()
            .and_then(|native| native.renderer())
            .expect("a realized surface has a renderer");
        let node = paint(&surface).expect("a node");
        let composited = renderer.render_texture(&node, None);
        let mut downloader = gdk4::TextureDownloader::new(&composited);
        downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = downloader.download_bytes();
        let (x, y) = (composited.width() / 2, composited.height() / 2);
        let at = y as usize * stride + x as usize * 4;
        let pixel = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        // The final pass's premultiplied sRGB: each channel × 0.5, alpha 0.5.
        let expected = [0x40, 0x20, 0x10, 0x80];
        assert!(
            pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "GSK composited {pixel:?}, expected {expected:?}"
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_fallback"]
    fn pane_surface_fills_the_fallback_background_without_a_frame() {
        crate::test_display::init_test_display();
        // No `set_font`: this presenter never renders.
        let presenter = InlinePresenter::with_renderer(app_gl(), ClearRenderer::default());
        let surface = PaneSurface::new(Box::new(presenter));
        surface.set_fallback_background(SrgbAlpha {
            rgb: [0, 0, 255],
            alpha: 1.0,
        });
        surface.set_size_request(100, 50);
        let window = gtk4::Window::new();
        window.set_resizable(false);
        window.set_child(Some(&surface));
        window.present();
        assert!(
            pump_until(Duration::from_secs(10), || surface.is_mapped()
                && surface.width() > 0),
            "the surface never mapped"
        );
        surface.queue_draw();
        let mut nodes = Vec::new();
        flatten(&paint(&surface).expect("a node"), &mut nodes);
        let fills: Vec<_> = nodes
            .iter()
            .filter_map(|n| n.downcast_ref::<gtk4::gsk::ColorNode>())
            .map(|c| {
                (
                    c.color().red(),
                    c.color().blue(),
                    c.bounds().width(),
                    c.bounds().height(),
                )
            })
            .collect();
        let size = (surface.width() as f32, surface.height() as f32);
        assert_eq!(
            fills,
            vec![(0.0, 1.0, size.0, size.1)],
            "one blue fill over the widget"
        );
        assert!(painted_textures(&surface).is_empty());
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_resize"]
    fn pane_surface_resize_reaches_the_presenter_and_the_next_texture() {
        crate::test_display::init_test_display();
        let (window, surface, _snap) = shown_surface((320, 160), RED);
        assert!(pump_until(Duration::from_secs(5), || counters(&surface)
            .renders
            >= 1));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        surface.set_geometry_func(move |_, geometry| log.borrow_mut().push(geometry));

        surface.set_size_request(480, 200);
        let grown = || {
            let g = surface.geometry();
            surface.with_presenter(|p| p.latest()).is_some_and(|t| {
                (t.width() as u32, t.height() as u32) == g.size_px && g.size_px.0 >= 480
            })
        };
        assert!(
            pump_until(Duration::from_secs(5), grown),
            "no frame at the new size"
        );
        let g = surface.geometry();
        assert_eq!(
            g.size_px,
            device_size((surface.width(), surface.height()), g.scale)
        );
        assert_eq!(
            seen.borrow().last(),
            Some(&g),
            "the geometry func saw the new size"
        );
        assert!(
            pump_until(Duration::from_secs(10), || {
                let bound = 4 * u64::from(g.size_px.0) * u64::from(g.size_px.1) * 4;
                counters(&surface).memory.texture_bytes <= bound
            }),
            "the old textures never went back"
        );
        let memory = counters(&surface).memory;
        let bound = 4 * u64::from(g.size_px.0) * u64::from(g.size_px.1) * 4;
        assert!(memory.texture_bytes <= bound, "{memory:?} over {bound}");
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_scale_2"]
    fn pane_surface_scale_2() {
        std::env::set_var("GDK_SCALE", "2");
        crate::test_display::init_test_display();
        let (window, surface, _snap) = shown_surface((200, 100), RED);
        surface.set_top_inset(34);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders >= 1),
            "no frame rendered"
        );
        let g = surface.geometry();
        assert_eq!(g.scale, 2.0);
        assert_eq!(
            g.size_px,
            device_size((surface.width(), surface.height()), 2.0)
        );
        assert_eq!(g.size_px.0, 2 * surface.width() as u32);
        assert_eq!(g.top_inset_px, 68);
        let texture = surface.with_presenter(|p| p.latest()).expect("a texture");
        assert_eq!((texture.width() as u32, texture.height() as u32), g.size_px);
        surface.queue_draw();
        assert_eq!(
            painted_textures(&surface),
            vec![(surface.width() as f32, surface.height() as f32)],
            "drawn at px / scale, never stretched"
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_hide"]
    fn pane_surface_hide() {
        crate::test_display::init_test_display();
        let (window, surface, snap) = shown_surface((320, 160), RED);
        assert!(pump_until(Duration::from_secs(5), || counters(&surface)
            .renders
            >= 1));
        for n in 1..=3 {
            let want = counters(&surface).renders + 1;
            *snap.borrow_mut() = keyed(n);
            surface.queue_draw();
            assert!(pump_until(Duration::from_secs(5), || counters(&surface)
                .renders
                >= want));
        }
        // Old textures come back once GSK lets go of them.
        // A frame count: GSK lets go of a texture a frame after its replacement.
        pump_frames(&surface, 3);
        let renders = counters(&surface).renders;

        surface.set_render_visible(false);
        let memory = counters(&surface).memory;
        let (w, h) = surface.geometry().size_px;
        assert_eq!(
            memory.textures, 1,
            "only the last texture stays: {memory:?}"
        );
        assert_eq!(memory.texture_bytes, u64::from(w) * u64::from(h) * 4);
        assert_eq!(
            (
                memory.row_state_bytes,
                memory.instance_bytes,
                memory.image_texture_bytes
            ),
            (0, 0, 0)
        );

        *snap.borrow_mut() = keyed(4);
        surface.queue_draw();
        // A frame count: a hidden pane must render nothing in these frames.
        pump_frames(&surface, 5);
        surface.queue_draw();
        let painted = painted_textures(&surface);
        assert_eq!(
            counters(&surface).renders,
            renders,
            "a hidden pane rendered"
        );
        assert_eq!(painted.len(), 1, "the paintable shows the last texture");

        surface.set_render_visible(true);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders
                == renders + 1),
            "the first visible frame renders"
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_frame_key"]
    fn pane_surface_frame_key() {
        crate::test_display::init_test_display();
        let (window, surface, snap) = shown_surface((320, 160), RED);
        assert!(pump_until(Duration::from_secs(5), || counters(&surface)
            .renders
            >= 1));
        let ticks = Rc::new(std::cell::Cell::new(0_u32));
        let count = Rc::clone(&ticks);
        surface.add_tick_callback(move |widget, _| {
            count.set(count.get() + 1);
            widget.queue_draw();
            glib::ControlFlow::Continue
        });

        let before = counters(&surface);
        assert!(
            pump_until(Duration::from_secs(20), || ticks.get() >= 120),
            "frame clock stalled"
        );
        let after = counters(&surface);
        assert_eq!(after.renders, before.renders, "an unchanged key rendered");
        assert!(
            after.reused - before.reused >= 60,
            "frames were asked for: {after:?}"
        );

        snap.borrow_mut().set_selection(Some(((0, 0), (0, 3))));
        let start = ticks.get();
        assert!(pump_until(Duration::from_secs(20), || ticks.get() >= start + 120));
        assert_eq!(
            counters(&surface).renders,
            after.renders + 1,
            "a selection change alone renders once"
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_idle"]
    fn pane_surface_idle() {
        crate::test_display::init_test_display();
        let grid = gtk4::Grid::new();
        grid.set_row_homogeneous(true);
        grid.set_column_homogeneous(true);
        let surfaces: Vec<PaneSurface> = (0..16)
            .map(|i| {
                let (presenter, font) = clear_presenter((0, 0), 1.0);
                let surface = PaneSurface::new(Box::new(presenter));
                let snap = snapshot_of(b"idle");
                surface.set_frame_func(move |surface, presenter| {
                    let g = surface.geometry();
                    let p = FrameParams {
                        focused: false,
                        ..params(g.size_px, g.scale, g.top_inset_px, RED, font)
                    };
                    presenter.frame(&snap, &p);
                });
                surface.set_size_request(120, 60);
                grid.attach(&surface, i % 4, i / 4, 1, 1);
                surface
            })
            .collect();
        let window = gtk4::Window::new();
        window.set_resizable(false);
        window.set_child(Some(&grid));
        window.present();
        let total = |field: fn(&PresenterCounters) -> u64| -> u64 {
            surfaces.iter().map(|s| field(&counters(s))).sum()
        };
        assert!(
            pump_until(Duration::from_secs(10), || surfaces
                .iter()
                .all(|s| counters(s).renders >= 1)),
            "every pane drew once"
        );

        let ticks = Rc::new(std::cell::Cell::new(0_u32));
        let count = Rc::clone(&ticks);
        let redraw = surfaces.clone();
        window.add_tick_callback(move |_, _| {
            count.set(count.get() + 1);
            for surface in &redraw {
                surface.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        let renders = total(|c| c.renders);
        let reused = total(|c| c.reused);
        assert!(
            pump_until(Duration::from_secs(10), || ticks.get() >= 30),
            "frame clock stalled: {} ticks",
            ticks.get()
        );
        assert_eq!(total(|c| c.renders), renders, "idle panes rendered");
        assert!(
            total(|c| c.reused) > reused,
            "idle panes were asked for frames"
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_recreation"]
    fn pane_surface_recreation_redraws_every_surface() {
        crate::test_display::init_test_display();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let surfaces: Vec<PaneSurface> = (0..2)
            .map(|_| {
                let (presenter, font) = clear_presenter((0, 0), 1.0);
                let surface = PaneSurface::new(Box::new(presenter));
                let snap = snapshot_of(b"same");
                surface.set_frame_func(move |surface, presenter| {
                    let g = surface.geometry();
                    presenter.frame(
                        &snap,
                        &params(g.size_px, g.scale, g.top_inset_px, RED, font),
                    );
                });
                surface.set_size_request(160, 80);
                row.append(&surface);
                surface
            })
            .collect();
        let window = gtk4::Window::new();
        window.set_resizable(false);
        window.set_child(Some(&row));
        window.present();
        assert!(pump_until(Duration::from_secs(5), || surfaces
            .iter()
            .all(|s| counters(s).renders == 1)));
        // A frame count: unchanged keys must render nothing in these frames.
        pump_frames(&surfaces[0], 5);
        assert!(
            surfaces.iter().all(|s| counters(s).renders == 1),
            "unchanged keys rendered"
        );

        // An injected loss: nothing else asks these surfaces to redraw.
        assert_eq!(
            app_gl().note_context_loss(),
            crate::gl_context::LossAction::Recreated
        );
        assert!(
            pump_until(Duration::from_secs(5), || surfaces
                .iter()
                .all(|s| counters(s).renders == 2)),
            "every surface redrew on the fresh context"
        );
        let texture = surfaces[1]
            .with_presenter(|p| p.latest())
            .expect("a texture");
        assert_eq!(first_pixel(&texture), [255, 0, 0, 255]);
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_loss_inside"]
    fn pane_surface_loss_inside_a_snapshot_redraws_every_surface() {
        crate::test_display::init_test_display();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let mut snaps = Vec::new();
        let surfaces: Vec<PaneSurface> = (0..3)
            .map(|_| {
                let (presenter, font) = clear_presenter((0, 0), 1.0);
                let surface = PaneSurface::new(Box::new(presenter));
                let snap = Rc::new(RefCell::new(snapshot_of(b"same")));
                snaps.push(Rc::clone(&snap));
                surface.set_frame_func(move |surface, presenter| {
                    let g = surface.geometry();
                    presenter.frame(
                        &snap.borrow(),
                        &params(g.size_px, g.scale, g.top_inset_px, RED, font),
                    );
                });
                surface.set_size_request(160, 80);
                row.append(&surface);
                surface
            })
            .collect();
        let window = gtk4::Window::new();
        window.set_resizable(false);
        window.set_child(Some(&row));
        window.present();
        assert!(pump_until(Duration::from_secs(5), || surfaces
            .iter()
            .all(|s| counters(s).renders == 1)));
        pump_frames(&surfaces[0], 3);

        // The middle pane meets the loss inside its own snapshot, drawn after its left sibling.
        fail_next_render(RenderError::Gl(GlError::ContextLost));
        *snaps[1].borrow_mut() = keyed(1);
        surfaces[1].queue_draw();
        assert!(
            pump_until(Duration::from_secs(5), || app_gl().generation() == 1),
            "the injected loss was never met"
        );
        assert_eq!(counters(&surfaces[1]).failures, 1);
        assert!(
            pump_until(Duration::from_secs(5), || surfaces
                .iter()
                .all(|s| counters(s).renders == 2)),
            "a pane stayed on the lost context: {:?}",
            surfaces.iter().map(counters).collect::<Vec<_>>()
        );
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_skipped_frame"]
    fn pane_surface_skipped_frame_is_drawn_once_a_texture_returns() {
        crate::test_display::init_test_display();
        let (window, surface, snap) = shown_surface((320, 160), RED);
        assert!(pump_until(Duration::from_secs(5), || counters(&surface)
            .renders
            >= 1));
        // Stand in for a consumer that keeps textures (as a thumbnail can): hold all three.
        let mut held = vec![surface.with_presenter(|p| p.latest()).expect("a texture")];
        for n in 1..=2 {
            let want = counters(&surface).renders + 1;
            *snap.borrow_mut() = keyed(n);
            surface.queue_draw();
            assert!(pump_until(Duration::from_secs(5), || counters(&surface)
                .renders
                >= want));
            held.push(surface.with_presenter(|p| p.latest()).expect("a texture"));
        }
        let renders = counters(&surface).renders;

        // The last output arrives while every texture is lent: the frame is skipped.
        *snap.borrow_mut() = keyed(3);
        surface.queue_draw();
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).skipped >= 1),
            "the frame was not skipped"
        );
        // A frame count: the skipped frame must not render in these frames.
        pump_frames(&surface, 5);
        assert_eq!(
            counters(&surface).renders,
            renders,
            "drawn while every texture was lent"
        );

        // Nothing but the release may bring the latest output on screen.
        drop(held);
        assert!(
            pump_until(Duration::from_secs(5), || counters(&surface).renders
                == renders + 1),
            "the skipped frame was never drawn: {:?}",
            counters(&surface)
        );
        window.close();
    }
}
