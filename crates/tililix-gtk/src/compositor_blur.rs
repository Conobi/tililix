//! Compositor blur behind a translucent window, through
//! `ext-background-effect-v1` on a Wayland subsurface Tililix owns.
//!
//! Not CSS `backdrop-filter`: GSK then renders its own blur of the
//! (transparent) backdrop on every frame, several ms of GPU per frame, even
//! when GTK also hands the region to the compositor. Not GTK's own surface
//! either: GTK ≥ 4.23.3 binds the effect object of every `wl_surface` it owns,
//! and a second `get_background_effect` on one is a fatal protocol error. So
//! each window gets one transparent, input-less subsurface stacked below its
//! toplevel, covering the visible window, and the blur region lives there.
//!
//! Without Wayland, `wp_viewporter`, or a compositor offering blur, nothing
//! happens beyond one log line. Whether the compositor offers blur is settled
//! once, by [`probe`] at startup.

use gdk4::ToplevelState;

#[cfg(feature = "wayland")]
pub(crate) use wayland::{probe, shutdown};

/// A rect `(x, y, width, height)` in surface-local logical px.
pub(crate) type Rect = (i32, i32, i32, i32);

/// What a window's appearance settings ask of its subsurface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "wayland"), allow(dead_code))]
pub(crate) enum Want {
    /// Fully opaque: nothing shows through, so no subsurface.
    #[default]
    Nothing,
    /// Translucent with blur off: the subsurface stays, without a blur
    /// region, so that switching blur on needs no new subsurface (see
    /// [`WindowBlur`]).
    Clear,
    /// Translucent with blur on.
    Blur,
}

#[cfg_attr(not(feature = "wayland"), allow(dead_code))]
impl Want {
    /// Blur only shows through a translucent window.
    pub(crate) fn new(blur: bool, opacity: f64) -> Self {
        match (opacity < 1.0, blur) {
            (false, _) => Self::Nothing,
            (true, false) => Self::Clear,
            (true, true) => Self::Blur,
        }
    }
}

/// The corner radius, in logical px, that libadwaita `1.adw_minor` gives a
/// window in `state`; 0 for square corners.
///
/// GTK exposes no computed `border-radius`, so this mirrors libadwaita's
/// stylesheet: `window.csd` is rounded by `--window-radius`
/// (`$button_radius + 6`: 12px through 1.6, 15px since 1.7 raised the button
/// radius to 9px), and its `.maximized`, `.fullscreen` and `.tiled*` classes
/// (GTK sets them from `state`), as well as `.solid-csd`, square it.
/// Server-side decorated windows (`csd` false) are the compositor's to shape.
/// A theme overriding the radius leaves the blur's corners off by the
/// difference.
#[cfg_attr(not(feature = "wayland"), allow(dead_code))]
pub(crate) fn corner_radius(
    state: ToplevelState,
    csd: bool,
    solid_csd: bool,
    adw_minor: u32,
) -> i32 {
    let square = ToplevelState::MAXIMIZED
        | ToplevelState::FULLSCREEN
        | ToplevelState::TILED
        | ToplevelState::TOP_TILED
        | ToplevelState::RIGHT_TILED
        | ToplevelState::BOTTOM_TILED
        | ToplevelState::LEFT_TILED;
    if !csd || solid_csd || state.intersects(square) {
        0
    } else if adw_minor >= 7 {
        15
    } else {
        12
    }
}

/// The blur region of a `width × height` window with corners of `radius`, as
/// disjoint rects whose union steps around each corner arc.
///
/// Each 1px row keeps what lies inside the arc at the row's centre line;
/// consecutive rows with the same inset share one rect. The radius is clamped
/// to half the shorter side; 0 gives the plain rect, and an empty window no
/// rect at all.
#[cfg_attr(not(feature = "wayland"), allow(dead_code))]
pub(crate) fn region_rects(width: i32, height: i32, radius: i32) -> Vec<Rect> {
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let r = radius.clamp(0, width.min(height) / 2);
    if r == 0 {
        return vec![(0, 0, width, height)];
    }
    let rf = f64::from(r);
    let inset = |row: i32| {
        let dy = rf - f64::from(row) - 0.5;
        (rf - (rf * rf - dy * dy).sqrt()).round() as i32
    };
    // (first row, row count, inset) of each band of the top corners.
    let mut bands: Vec<(i32, i32, i32)> = Vec::new();
    for row in 0..r {
        let x = inset(row);
        match bands.last_mut() {
            Some((_, rows, last)) if *last == x => *rows += 1,
            _ => bands.push((row, 1, x)),
        }
    }
    let mut rects: Vec<Rect> = bands
        .iter()
        .map(|&(y, rows, x)| (x, y, width - 2 * x, rows))
        .collect();
    if height > 2 * r {
        rects.push((0, r, width, height - 2 * r));
    }
    rects.extend(
        bands
            .iter()
            .rev()
            .map(|&(y, rows, x)| (x, height - y - rows, width - 2 * x, rows)),
    );
    rects
}

/// One window's compositor blur.
///
/// The subsurface lives while the window is mapped and translucent; the blur
/// switch only sets or clears its region. That split is what makes a live
/// toggle work: a new subsurface (and its position and stacking) only shows
/// with GTK's next commit of the toplevel, and GTK commits nothing while
/// nothing on screen changes; toggling the switch changes nothing GTK draws,
/// while an opacity change repaints the window.
#[derive(Default)]
pub(crate) struct WindowBlur {
    #[cfg(feature = "wayland")]
    inner: std::rc::Rc<std::cell::RefCell<wayland::Inner>>,
}

// Without the `wayland` feature there is no blur: these no-ops spare the
// callers a `cfg`.
#[cfg(not(feature = "wayland"))]
pub(crate) fn probe(_display: &gdk4::Display) {}

#[cfg(not(feature = "wayland"))]
pub(crate) fn shutdown() {}

#[cfg(not(feature = "wayland"))]
impl WindowBlur {
    pub(crate) fn follow(&self, _window: &gtk4::Window) {}

    pub(crate) fn set(&self, _window: &gtk4::Window, _blur: bool, _opacity: f64) {}
}

#[cfg(feature = "wayland")]
impl WindowBlur {
    /// Tracks `window`'s realize, map, unmap and toplevel state for the rest
    /// of its life. Call once, before it is realized; a no-op unless
    /// [`probe`] found blur.
    pub(crate) fn follow(&self, window: &gtk4::Window) {
        wayland::follow(&self.inner, window);
    }

    /// Applies the appearance settings: at once to a mapped window, else
    /// when it is next mapped.
    pub(crate) fn set(&self, window: &gtk4::Window, blur: bool, opacity: f64) {
        let mut inner = self.inner.borrow_mut();
        inner.want = Want::new(blur, opacity);
        inner.sync(window, true);
    }
}

#[cfg(feature = "wayland")]
mod wayland {
    use std::cell::RefCell;
    use std::fmt;
    use std::os::fd::AsFd;
    use std::rc::{Rc, Weak};

    use gdk4_wayland::prelude::*;
    use gdk4_wayland::{WaylandDisplay, WaylandSurface};
    use gtk4::prelude::*;
    use rustix::fs::{ftruncate, memfd_create, MemfdFlags};
    use wayland_client::protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_region::WlRegion,
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    };
    use wayland_client::{
        delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    };
    use wayland_protocols::ext::background_effect::v1::client::{
        ext_background_effect_manager_v1::{self as manager, ExtBackgroundEffectManagerV1},
        ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
    };
    use wayland_protocols::wp::viewporter::client::{
        wp_viewport::WpViewport, wp_viewporter::WpViewporter,
    };

    use super::{Rect, Want};

    /// What the registry and the effect manager announce during the probe.
    /// Afterwards a throwaway sink for the few events our surfaces still get.
    #[derive(Default)]
    struct Found {
        compositor: Option<WlCompositor>,
        subcompositor: Option<WlSubcompositor>,
        shm: Option<WlShm>,
        viewporter: Option<WpViewporter>,
        manager: Option<ExtBackgroundEffectManagerV1>,
        blur: bool,
    }

    impl Dispatch<WlRegistry, ()> for Found {
        fn event(
            found: &mut Self,
            registry: &WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            else {
                return;
            };
            match interface.as_str() {
                "wl_compositor" => {
                    found.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_subcompositor" => found.subcompositor = Some(registry.bind(name, 1, qh, ())),
                "wl_shm" => found.shm = Some(registry.bind(name, 1, qh, ())),
                "wp_viewporter" => found.viewporter = Some(registry.bind(name, 1, qh, ())),
                "ext_background_effect_manager_v1" => {
                    found.manager = Some(registry.bind(name, 1, qh, ()));
                }
                _ => {}
            }
        }
    }

    impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Found {
        fn event(
            found: &mut Self,
            _: &ExtBackgroundEffectManagerV1,
            event: manager::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let manager::Event::Capabilities { flags } = event {
                found.blur =
                    matches!(flags, WEnum::Value(f) if f.contains(manager::Capability::Blur));
            }
        }
    }

    delegate_noop!(Found: ignore WlCompositor);
    delegate_noop!(Found: ignore WlSubcompositor);
    delegate_noop!(Found: ignore WlShm);
    delegate_noop!(Found: ignore WlShmPool);
    delegate_noop!(Found: ignore WlBuffer);
    delegate_noop!(Found: ignore WlSurface);
    delegate_noop!(Found: ignore WlSubsurface);
    delegate_noop!(Found: ignore WlRegion);
    delegate_noop!(Found: ignore WpViewporter);
    delegate_noop!(Found: ignore WpViewport);
    delegate_noop!(Found: ignore ExtBackgroundEffectSurfaceV1);

    /// Why the probe left blur off.
    #[derive(Debug)]
    enum ProbeError {
        NotWayland,
        NoConnection,
        Roundtrip,
        Missing(&'static str),
        NoBlur,
        Buffer(rustix::io::Errno),
    }

    impl fmt::Display for ProbeError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::NotWayland => f.write_str("not on Wayland"),
                Self::NoConnection => f.write_str("no Wayland connection from GDK"),
                Self::Roundtrip => f.write_str("Wayland roundtrip failed"),
                Self::Missing(global) => write!(f, "no {global}"),
                Self::NoBlur => f.write_str("the compositor offers no blur"),
                Self::Buffer(e) => write!(f, "no shared-memory buffer: {e}"),
            }
        }
    }

    thread_local! {
        /// Set by [`probe`] when the compositor can blur, taken by
        /// [`shutdown`].
        static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
    }

    fn shared() -> Option<Rc<Shared>> {
        SHARED.with_borrow(Clone::clone)
    }

    /// Binds the globals and checks the compositor offers blur. Call once,
    /// at startup before the first window: it blocks on two roundtrips
    /// (normally well under a millisecond).
    pub(crate) fn probe(display: &gdk4::Display) {
        match Shared::connect(display) {
            Ok(shared) => {
                log::info!("compositor blur: available");
                // GDK disconnects in the display's dispose, right after
                // `closed`: our objects must be gone by then.
                display.connect_closed(|_, _| shutdown());
                SHARED.set(Some(Rc::new(shared)));
            }
            Err(why) => log::info!("compositor blur: off ({why})"),
        }
    }

    /// Destroys every window's subsurface and the shared objects, while GDK's
    /// connection is still up; blur stays off afterwards. Call on
    /// application shutdown.
    pub(crate) fn shutdown() {
        if let Some(shared) = SHARED.take() {
            shared.teardown();
        }
    }

    /// Starts following `window`; see [`super::WindowBlur::follow`].
    pub(super) fn follow(inner: &Rc<RefCell<Inner>>, window: &gtk4::Window) {
        let Some(shared) = shared() else {
            return;
        };
        {
            let mut followed = shared.followed.borrow_mut();
            followed.retain(|w| w.strong_count() > 0);
            followed.push(Rc::downgrade(inner));
        }
        let weak = Rc::downgrade(inner);
        // A realize brings a new GDK surface and frame clock; both die on
        // unrealize, taking these handlers with them.
        window.connect_realize(move |window| {
            let Some(surface) = window.surface() else {
                return;
            };
            // Layout runs after GTK allocated the window and before it paints
            // and commits the toplevel, so sync-mode state set here lands in
            // the same parent commit as the matching frame.
            let (weak_window, weak_inner) = (window.downgrade(), weak.clone());
            surface.frame_clock().connect_layout(move |_| {
                if let (Some(window), Some(inner)) = (weak_window.upgrade(), weak_inner.upgrade()) {
                    inner.borrow_mut().sync(&window, false);
                }
            });
            // Maximize, tile and fullscreen change the corners even when the
            // size stays.
            if let Ok(toplevel) = surface.downcast::<gdk4::Toplevel>() {
                let weak_window = window.downgrade();
                toplevel.connect_state_notify(move |_| {
                    if let Some(window) = weak_window.upgrade() {
                        request_layout(&window);
                    }
                });
            }
        });
        // `csd` and `solid-csd` change the corners too.
        window.connect_css_classes_notify(request_layout);
        window.connect_map(request_layout);
        // GTK keeps a window's `wl_surface` across hide and show and destroys
        // it on unrealize, which always unmaps first: dropping ours on unmap
        // destroys it while its parent is alive.
        let weak = Rc::downgrade(inner);
        window.connect_unmap(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.borrow_mut().subsurface = None;
            }
        });
    }

    /// Asks for a frame with a layout phase (a redraw alone skips it).
    fn request_layout(window: &gtk4::Window) {
        if let Some(clock) = window.frame_clock() {
            clock.request_phase(gdk4::FrameClockPhase::LAYOUT);
        }
    }

    /// The globals every window's subsurface is built from, bound once per
    /// process on GDK's connection (Tililix has a single display).
    ///
    /// Everything sits on a private event queue that GDK never sees. Lives
    /// from [`probe`] until [`shutdown`], which first destroys every followed
    /// window's subsurface, so no request is sent after the teardown.
    struct Shared {
        conn: Connection,
        queue: RefCell<EventQueue<Found>>,
        compositor: WlCompositor,
        subcompositor: WlSubcompositor,
        viewporter: WpViewporter,
        manager: ExtBackgroundEffectManagerV1,
        /// 1×1 fully transparent ARGB buffer every subsurface shows, stretched
        /// by its viewport: nothing to reallocate on resize.
        buffer: WlBuffer,
        /// Every window [`follow`] saw, for the teardown.
        followed: RefCell<Vec<Weak<RefCell<Inner>>>>,
    }

    impl Shared {
        fn connect(display: &gdk4::Display) -> Result<Self, ProbeError> {
            let display = display
                .downcast_ref::<WaylandDisplay>()
                .ok_or(ProbeError::NotWayland)?;
            let backend = display
                .wl_display()
                .and_then(|d| d.backend().upgrade())
                .ok_or(ProbeError::NoConnection)?;
            let conn = Connection::from_backend(backend);
            let mut queue = conn.new_event_queue::<Found>();
            let qh = queue.handle();
            let registry = conn.display().get_registry(&qh, ());
            let mut found = Found::default();
            // Two roundtrips: the globals, then the manager's capabilities.
            for _ in 0..2 {
                queue
                    .roundtrip(&mut found)
                    .map_err(|_| ProbeError::Roundtrip)?;
            }
            // Blur support is fixed from here on: no registry events needed.
            // `wl_registry` has no destructor request; this frees the proxy.
            if let Err(e) = conn.backend().destroy_object(&registry.id()) {
                log::debug!("compositor blur: registry already gone: {e}");
            }
            let Found {
                compositor,
                subcompositor,
                shm,
                viewporter,
                manager,
                blur,
            } = found;
            let missing = ProbeError::Missing;
            let compositor = compositor.ok_or(missing("wl_compositor"))?;
            let subcompositor = subcompositor.ok_or(missing("wl_subcompositor"))?;
            let shm = shm.ok_or(missing("wl_shm"))?;
            let viewporter = viewporter.ok_or(missing("wp_viewporter"))?;
            let manager = manager.ok_or(missing("ext_background_effect_manager_v1"))?;
            if !blur {
                return Err(ProbeError::NoBlur);
            }

            // A fresh memfd reads as zeros: one transparent pixel.
            let fd =
                memfd_create("tililix-blur", MemfdFlags::CLOEXEC).map_err(ProbeError::Buffer)?;
            ftruncate(&fd, 4).map_err(ProbeError::Buffer)?;
            let pool = shm.create_pool(fd.as_fd(), 4, &qh, ());
            let buffer = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Argb8888, &qh, ());
            pool.destroy();

            Ok(Self {
                conn,
                queue: RefCell::new(queue),
                compositor,
                subcompositor,
                viewporter,
                manager,
                buffer,
                followed: RefCell::default(),
            })
        }

        /// Drops what GDK already read for our queue (surface enter/leave,
        /// buffer release) so it does not pile up; never blocks.
        fn drain(&self) {
            if let Err(e) = self
                .queue
                .borrow_mut()
                .dispatch_pending(&mut Found::default())
            {
                log::debug!("compositor blur: dispatch failed: {e}");
            }
        }

        /// Sends what we queued; GDK's next commit then applies it.
        fn flush(&self) {
            if let Err(e) = self.conn.flush() {
                log::debug!("compositor blur: flush failed: {e}");
            }
        }

        fn teardown(&self) {
            for inner in self.followed.take().iter().filter_map(Weak::upgrade) {
                match inner.try_borrow_mut() {
                    Ok(mut inner) => inner.subsurface = None,
                    Err(_) => log::warn!("compositor blur: a window is busy at shutdown"),
                }
            }
            self.manager.destroy();
            self.viewporter.destroy();
            self.subcompositor.destroy();
            self.buffer.destroy();
            self.flush();
        }
    }

    /// The subsurface's geometry and blur, as last sent.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Shape {
        rect: Rect,
        radius: i32,
        blur: bool,
    }

    impl Shape {
        /// The shape `window`'s subsurface should have, with the GDK surface
        /// it hangs from; `None` without a sized Wayland toplevel.
        fn of(window: &gtk4::Window, want: Want) -> Option<(Self, WaylandSurface)> {
            let surface = window.surface()?.downcast::<WaylandSurface>().ok()?;
            let (tx, ty) = window.surface_transform();
            let (width, height) = (window.width(), window.height());
            if width <= 0 || height <= 0 {
                return None;
            }
            let state = surface
                .dynamic_cast_ref::<gdk4::Toplevel>()
                .map_or_else(gdk4::ToplevelState::empty, |t| t.state());
            let radius = super::corner_radius(
                state,
                window.has_css_class("csd"),
                window.has_css_class("solid-csd"),
                libadwaita::minor_version(),
            );
            let rect = (tx.round() as i32, ty.round() as i32, width, height);
            let blur = want == Want::Blur;
            Some((Self { rect, radius, blur }, surface))
        }
    }

    /// Our subsurface under one GTK toplevel `wl_surface`, in sync mode so its
    /// state changes take effect with the parent's next commit, in step with
    /// the GTK frame of the same size. Destroys its objects on drop.
    struct Subsurface {
        shared: Rc<Shared>,
        surface: WlSurface,
        subsurface: WlSubsurface,
        viewport: WpViewport,
        effect: ExtBackgroundEffectSurfaceV1,
        applied: Option<Shape>,
    }

    impl Subsurface {
        /// Stacks a transparent, input-less surface below `parent`; shown
        /// with the parent's next commit.
        fn new(shared: Rc<Shared>, parent: &WlSurface) -> Self {
            shared.drain();
            let qh = shared.queue.borrow().handle();
            let surface = shared.compositor.create_surface(&qh, ());
            let subsurface = shared
                .subcompositor
                .get_subsurface(&surface, parent, &qh, ());
            subsurface.place_below(parent);
            subsurface.set_sync();
            let empty = shared.compositor.create_region(&qh, ());
            surface.set_input_region(Some(&empty));
            empty.destroy();
            let viewport = shared.viewporter.get_viewport(&surface, &qh, ());
            let effect = shared.manager.get_background_effect(&surface, &qh, ());
            surface.attach(Some(&shared.buffer), 0, 0);
            Self {
                shared,
                surface,
                subsurface,
                viewport,
                effect,
                applied: None,
            }
        }

        /// Moves, sizes and shapes the blur to `shape`, when it changed.
        ///
        /// Normally committed in sync mode, so it is applied with GTK's next
        /// commit. `now` commits in desync mode instead, for changes no GTK
        /// frame accompanies (the switch toggled); the position, being the
        /// parent's state, still waits for GTK.
        fn apply(&mut self, shape: Shape, now: bool) {
            if self.applied == Some(shape) {
                return;
            }
            let (x, y, w, h) = shape.rect;
            self.subsurface.set_position(x, y);
            self.viewport.set_destination(w, h);
            if shape.blur {
                let qh = self.shared.queue.borrow().handle();
                let region = self.shared.compositor.create_region(&qh, ());
                for (rx, ry, rw, rh) in super::region_rects(w, h, shape.radius) {
                    region.add(rx, ry, rw, rh);
                }
                self.effect.set_blur_region(Some(&region));
                region.destroy();
            } else {
                self.effect.set_blur_region(None);
            }
            self.surface.damage(0, 0, w, h);
            if now {
                self.subsurface.set_desync();
            }
            self.surface.commit();
            if now {
                self.subsurface.set_sync();
            }
            self.shared.flush();
            self.applied = Some(shape);
        }
    }

    impl Drop for Subsurface {
        fn drop(&mut self) {
            self.effect.destroy();
            self.viewport.destroy();
            // Unmaps our surface at once; no parent commit needed.
            self.subsurface.destroy();
            self.surface.destroy();
            self.shared.flush();
        }
    }

    /// The per-window state behind [`super::WindowBlur`].
    ///
    /// `subsurface` exists only while the window is mapped, `want` is not
    /// [`Want::Nothing`] and [`Shared`] is up; it is dropped on unmap, so it
    /// never outlives the GTK `wl_surface` it hangs from.
    #[derive(Default)]
    pub(super) struct Inner {
        pub(super) want: Want,
        subsurface: Option<Subsurface>,
    }

    impl Inner {
        /// Brings the subsurface in line with the window and `want`: runs in
        /// every layout phase, and with `now` when the settings change (see
        /// [`Subsurface::apply`]).
        pub(super) fn sync(&mut self, window: &gtk4::Window, now: bool) {
            let target = shared()
                .filter(|_| self.want != Want::Nothing && window.is_mapped())
                .and_then(|shared| Some((shared, Shape::of(window, self.want)?)));
            let Some((shared, (shape, surface))) = target else {
                self.subsurface = None;
                return;
            };
            match self.subsurface.as_mut() {
                Some(subsurface) => subsurface.apply(shape, now),
                None => {
                    let Some(parent) = surface.wl_surface() else {
                        return;
                    };
                    let mut subsurface = Subsurface::new(shared, &parent);
                    // A new subsurface shows with GTK's next commit whatever
                    // the mode: make sure one comes.
                    subsurface.apply(shape, false);
                    self.subsurface = Some(subsurface);
                    window.queue_draw();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(rects: &[Rect]) -> i64 {
        rects
            .iter()
            .map(|&(_, _, w, h)| i64::from(w) * i64::from(h))
            .sum()
    }

    fn covers(rects: &[Rect], px: i32, py: i32) -> bool {
        rects
            .iter()
            .any(|&(x, y, w, h)| px >= x && px < x + w && py >= y && py < y + h)
    }

    #[test]
    fn the_settings_want_a_subsurface_only_when_translucent() {
        assert_eq!(Want::new(true, 0.92), Want::Blur);
        assert_eq!(Want::new(false, 0.92), Want::Clear);
        assert_eq!(Want::new(true, 1.0), Want::Nothing);
        assert_eq!(Want::new(false, 1.0), Want::Nothing);
    }

    #[test]
    fn only_a_floating_csd_window_is_rounded_by_its_libadwaita_radius() {
        let floating = ToplevelState::FOCUSED;
        assert_eq!(corner_radius(floating, true, false, 6), 12);
        assert_eq!(corner_radius(floating, true, false, 7), 15);
        assert_eq!(corner_radius(floating, true, false, 9), 15);
        assert_eq!(corner_radius(ToplevelState::empty(), true, false, 8), 15);
        assert_eq!(
            corner_radius(floating, false, false, 8),
            0,
            "server-side decorations"
        );
        assert_eq!(corner_radius(floating, true, true, 8), 0, "solid CSD");
        for square in [
            ToplevelState::MAXIMIZED,
            ToplevelState::FULLSCREEN,
            ToplevelState::TILED,
            ToplevelState::TOP_TILED,
            ToplevelState::RIGHT_TILED,
            ToplevelState::BOTTOM_TILED,
            ToplevelState::LEFT_TILED,
        ] {
            assert_eq!(
                corner_radius(floating | square, true, false, 8),
                0,
                "{square:?}"
            );
            assert_eq!(corner_radius(square, true, false, 6), 0, "{square:?}");
        }
    }

    #[test]
    fn a_square_window_is_one_rect() {
        assert_eq!(region_rects(800, 600, 0), vec![(0, 0, 800, 600)]);
        assert_eq!(region_rects(800, 600, -3), vec![(0, 0, 800, 600)]);
        assert!(region_rects(0, 600, 15).is_empty());
        assert!(region_rects(800, -1, 15).is_empty());
    }

    #[test]
    fn rounded_rects_stay_inside_and_never_overlap() {
        for (w, h, r) in [
            (800, 600, 15),
            (800, 600, 12),
            (31, 29, 15),
            (2, 2, 15),
            (1, 1, 15),
        ] {
            let rects = region_rects(w, h, r);
            for &(x, y, rw, rh) in &rects {
                assert!(rw > 0 && rh > 0, "{w}x{h} r{r}: empty {rects:?}");
                assert!(x >= 0 && y >= 0 && x + rw <= w && y + rh <= h, "{rects:?}");
            }
            let mut painted = 0i64;
            for py in 0..h {
                for px in 0..w {
                    let n = rects
                        .iter()
                        .filter(|&&(x, y, rw, rh)| px >= x && px < x + rw && py >= y && py < y + rh)
                        .count();
                    assert!(n <= 1, "{w}x{h} r{r}: ({px},{py}) covered {n} times");
                    painted += n as i64;
                }
            }
            assert_eq!(painted, area(&rects));
        }
    }

    #[test]
    fn corners_are_cut_along_the_arc_and_mirrored() {
        let (w, h, r) = (800, 600, 15);
        let rects = region_rects(w, h, r);
        // The arc's outer corner is cut, its far side and the middle kept.
        for (px, py) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (2, 2)] {
            assert!(!covers(&rects, px, py), "({px},{py}) {rects:?}");
        }
        for (px, py) in [(r, 0), (0, r), (w / 2, h / 2), (5, 5), (w - 6, h - 6)] {
            assert!(covers(&rects, px, py), "({px},{py}) {rects:?}");
        }
        // Every corner is cut alike.
        for py in 0..h {
            for px in 0..w {
                let here = covers(&rects, px, py);
                assert_eq!(here, covers(&rects, w - 1 - px, py), "({px},{py})");
                assert_eq!(here, covers(&rects, px, h - 1 - py), "({px},{py})");
            }
        }
        // Close to the true rounded-rect area: w·h − (4 − π)·r².
        let ideal = f64::from(w * h) - (4.0 - std::f64::consts::PI) * f64::from(r * r);
        let got = area(&rects) as f64;
        assert!((got - ideal).abs() < f64::from(4 * r), "{got} vs {ideal}");
        // Rows of one inset share a rect: fewer rects than corner rows.
        assert!(rects.len() < 2 * r as usize + 1, "{}", rects.len());
    }

    #[test]
    fn a_radius_beyond_the_window_is_clamped() {
        let rects = region_rects(20, 10, 15);
        assert!(covers(&rects, 10, 5));
        assert!(!covers(&rects, 0, 0));
        assert_eq!(region_rects(20, 10, 15), region_rects(20, 10, 5));
    }
}
