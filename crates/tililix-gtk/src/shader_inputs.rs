//! What a pane's shaders read that GTK knows: event times, the hashed title and directory,
//! Shadertoy's mouse, the output rate, the layout and context colours its tab pushes, the
//! date and whether its window is maximised. Each pane keeps a [`PaneTrack`];
//! `TerminalWidget::pane_inputs` turns it into one frame's `PaneInputs`. Titles, tab names
//! and directories reach shaders only as hashes (a directory also as its route of hashed
//! names).

use std::sync::OnceLock;

use gtk4::prelude::*;
use tililix_core::shader_inputs::{
    directory_route, text_hash, MouseTrack, OutputMeter, OutputRate as MeterRate, World,
};
use tililix_render::shader::inputs::{
    Click, DirectoryRoute, DirectoryWorld, MouseInputs, OutputRate, PaneInputs, PaneLayout,
    TextTrack,
};

use crate::pane_surface::SurfaceGeometry;
use crate::tab::TabWidget;
use crate::terminal_widget::TerminalWidget;

/// Something a pane's shaders may react to. Recording one wakes the pane; `TabName` and
/// `Layout` reach every pane of the tab, `Focus` the two panes the focus moved between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShaderEvent {
    KeyPress,
    Bell,
    Notification,
    Click,
    Drag,
    Scroll,
    Title,
    Directory,
    TabName,
    Layout,
    Focus,
}

/// What the tab, application and window around a pane add to its frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Around {
    tab_origin_us: i64,
    tab_name: TextTrack,
    window_maximized: bool,
    date: [f32; 4],
}

/// The directory's hash track and its route: one value, so a frame never pairs the route of
/// one directory with the hash or age of another.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct DirectoryTrack {
    text: TextTrack,
    route: DirectoryRoute,
}

/// One pane's record of its shader inputs, on the main thread; instants are µs of
/// `glib::monotonic_time`.
#[derive(Debug, Default)]
pub(crate) struct PaneTrack {
    key_us: Option<i64>,
    bell_us: Option<i64>,
    notification_us: Option<i64>,
    output_us: Option<i64>,
    /// The byte count the last output wake saw.
    bytes_seen: u64,
    meter: OutputMeter,
    mouse: MouseTrack,
    title: TextTrack,
    directory: DirectoryTrack,
    layout: PaneLayout,
    pane_context: [f32; 4],
    tab_context: [f32; 4],
    /// Wakes asked for so far (tests).
    #[cfg(test)]
    wakes: u64,
}

impl PaneTrack {
    /// Records a time-only event at `now_us`; events without a time of their own (click,
    /// drag, scroll, layout, tab name, focus) only wake.
    fn record(&mut self, event: ShaderEvent, now_us: i64) {
        match event {
            ShaderEvent::KeyPress => self.key_us = Some(now_us),
            ShaderEvent::Bell => self.bell_us = Some(now_us),
            ShaderEvent::Notification => self.notification_us = Some(now_us),
            _ => {}
        }
    }

    /// Moves the title track to `hash` at `now_us`; `false` when the hash did not change
    /// (nothing recorded, no wake).
    fn set_title(&mut self, hash: u32, now_us: i64) -> bool {
        if self.title.hash == hash {
            return false;
        }
        self.title = TextTrack {
            hash,
            changed_us: Some(now_us),
        };
        true
    }

    /// Moves the directory to `path` (empty: unknown) at `now_us`, hash, age and route at
    /// once, the route read against `home`; `false` when the hash did not change.
    fn set_directory(&mut self, path: &[u8], home: Option<&[u8]>, now_us: i64) -> bool {
        let hash = text_hash(path);
        if self.directory.text.hash == hash {
            return false;
        }
        self.directory = DirectoryTrack {
            text: TextTrack {
                hash,
                changed_us: Some(now_us),
            },
            route: route_of(path, home),
        };
        true
    }

    /// An output wake saw `bytes_fed`: new bytes move the output age; every call feeds the
    /// rate meter.
    fn note_output(&mut self, bytes_fed: u64, now_us: i64) {
        if bytes_fed != self.bytes_seen {
            self.bytes_seen = bytes_fed;
            self.output_us = Some(now_us);
        }
        self.meter.sample(now_us, bytes_fed);
    }

    /// One frame's inputs at `now_us`. Consumes the mouse's "just clicked" sign: once per
    /// built frame.
    fn frame(&mut self, now_us: i64, around: Around) -> PaneInputs {
        let (shadertoy, buttons, click) = self.mouse.take_frame();
        PaneInputs {
            tab_origin_us: around.tab_origin_us,
            key_us: self.key_us,
            output_us: self.output_us,
            output_rate: render_rate(self.meter.rate(now_us)),
            bell_us: self.bell_us,
            notification_us: self.notification_us,
            mouse: MouseInputs {
                shadertoy,
                buttons,
                click: click.map(|(position, at_us)| Click { position, at_us }),
            },
            title: self.title,
            tab_name: around.tab_name,
            directory: self.directory.text,
            directory_route: self.directory.route,
            layout: self.layout,
            window_maximized: around.window_maximized,
            pane_context: self.pane_context,
            tab_context: self.tab_context,
            date: around.date,
        }
    }
}

/// The renderer's name for the meter's verdict.
fn render_rate(rate: MeterRate) -> OutputRate {
    match rate {
        MeterRate::Quiet => OutputRate::Quiet,
        MeterRate::Normal => OutputRate::Normal,
        MeterRate::Flooding => OutputRate::Flooding,
    }
}

/// `path`'s route as shaders read it; an empty path is the unknown directory.
fn route_of(path: &[u8], home: Option<&[u8]>) -> DirectoryRoute {
    if path.is_empty() {
        return DirectoryRoute::default();
    }
    let route = directory_route(path, home);
    DirectoryRoute {
        world: match route.world {
            World::Root => DirectoryWorld::Root,
            World::Home => DirectoryWorld::Home,
        },
        depth: route.depth,
        names: route.names,
        tail: route.tail,
    }
}

/// This user's home directory (`$HOME`, else the password database), read once. Reports
/// from another machine are matched against it too, so they land in the root world.
fn local_home() -> Option<&'static [u8]> {
    use std::os::unix::ffi::OsStringExt;
    static HOME: OnceLock<Vec<u8>> = OnceLock::new();
    let home = HOME.get_or_init(|| glib::home_dir().into_os_string().into_vec());
    Some(home.as_slice()).filter(|home| !home.is_empty())
}

/// Shadertoy's `iDate`: year, month 0–11, day 1–31, seconds since local midnight.
fn shadertoy_date(
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
    seconds: f64,
) -> [f32; 4] {
    [
        year as f32,
        (month - 1) as f32,
        day as f32,
        (f64::from(hour * 3600 + minute * 60) + seconds) as f32,
    ]
}

/// `iDate` now, in local time; zeros if the local time zone cannot be read.
fn local_date() -> [f32; 4] {
    glib::DateTime::now_local().map_or([0.0; 4], |d| {
        shadertoy_date(
            d.year(),
            d.month(),
            d.day_of_month(),
            d.hour(),
            d.minute(),
            d.seconds(),
        )
    })
}

/// GDK buttons whose presses shaders see: left, middle, right.
const COUNTED_BUTTONS: std::ops::RangeInclusive<u32> = 1..=3;

/// A logical surface point → pane px, y up from the pane's bottom, as shaders draw (header
/// strip included); `None` before the surface has a scale.
fn pane_point(geometry: SurfaceGeometry, x: f64, y: f64) -> Option<[f32; 2]> {
    if geometry.scale <= 0.0 {
        return None;
    }
    let height = f64::from(geometry.size_px.1);
    Some([
        (x * geometry.scale) as f32,
        (height - y * geometry.scale) as f32,
    ])
}

/// Whether `at` (pane px, y up) lies on the cell area: never the header strip at the top.
fn in_cell_area(geometry: SurfaceGeometry, at: [f32; 2]) -> bool {
    let width = geometry.size_px.0 as f32;
    let height = geometry.size_px.1.saturating_sub(geometry.top_inset_px) as f32;
    (0.0..width).contains(&at[0]) && at[1] > 0.0 && at[1] <= height
}

/// A context colour as shaders read it: sRGB / 255 with alpha 1; transparent without one.
fn context_rgba(rgb: Option<(u8, u8, u8)>) -> [f32; 4] {
    rgb.map_or([0.0; 4], |(r, g, b)| {
        [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ]
    })
}

/// The sRGB colour a context shows on a pane with `profile` (its scheme). Without a scheme a
/// fixed colour is still its own; a harmonized one has no colour yet.
pub(crate) fn context_rgb(
    spec: &tililix_core::context::ContextColorSpec,
    profile: Option<&tililix_core::context::SchemeColorProfile>,
) -> Option<(u8, u8, u8)> {
    use tililix_core::context::ContextColorSpec;
    match (profile, spec) {
        (Some(profile), _) => Some(profile.resolve_context_color(spec)),
        (None, ContextColorSpec::Fixed(c)) => Some((c.r, c.g, c.b)),
        (None, ContextColorSpec::Harmonized { .. }) => None,
    }
}

/// The running Tililix application; `None` without one (unit tests).
fn application() -> Option<crate::application::Application> {
    gio::Application::default()
        .and_then(|app| app.downcast::<crate::application::Application>().ok())
}

impl TerminalWidget {
    /// Records `event` for this pane's shaders at the current monotonic time, then wakes the
    /// pane. A title or directory event whose hash did not change records and wakes nothing.
    pub(crate) fn note_shader_event(&self, event: ShaderEvent) {
        let now_us = glib::monotonic_time();
        let title = (event == ShaderEvent::Title).then(|| self.current_title());
        let directory = (event == ShaderEvent::Directory).then(|| self.directory_path());
        let wake = {
            let mut track = self.shader_track().borrow_mut();
            let wake = if let Some(title) = title {
                track.set_title(text_hash(title.as_bytes()), now_us)
            } else if let Some(path) = directory {
                track.set_directory(&path, local_home(), now_us)
            } else {
                track.record(event, now_us);
                true
            };
            #[cfg(test)]
            if wake {
                track.wakes += 1;
            }
            wake
        };
        if wake {
            self.wake_for_event();
        }
    }

    /// Wakes the pane's shaders for an event: one frame, a one-second burst, or nothing
    /// (`wake_shaders`).
    pub(crate) fn wake_for_event(&self) {
        self.wake_shaders();
    }

    /// The GTK-known inputs of the frame being built at `now_us` (frame-clock µs). Consumes
    /// the mouse's "just clicked" sign: call it once per built frame.
    pub(crate) fn pane_inputs(&self, now_us: i64) -> PaneInputs {
        let (tab_origin_us, tab_name) = self.tab_facts();
        let around = Around {
            tab_origin_us,
            tab_name,
            window_maximized: self
                .root()
                .and_downcast::<gtk4::Window>()
                .is_some_and(|window| window.is_maximized()),
            date: local_date(),
        };
        self.shader_track().borrow_mut().frame(now_us, around)
    }

    /// The tab clock's origin (µs) and the tab name track, from the tab holding the pane now:
    /// a moved pane takes its new tab's. No tab or application: origin 0, no name.
    fn tab_facts(&self) -> (i64, TextTrack) {
        let Some(tab) = self
            .ancestor(TabWidget::static_type())
            .and_downcast::<TabWidget>()
        else {
            return (0, TextTrack::default());
        };
        let origin = tab
            .tab_id()
            .zip(application())
            .map_or(0, |(id, app)| app.tab_origin_us(id));
        (origin, tab.shader_tab_name())
    }

    /// An output wake saw the terminal's running byte count `bytes_fed`. Never wakes the pane:
    /// output draws its own frame.
    pub(crate) fn note_output(&self, bytes_fed: u64) {
        self.shader_track()
            .borrow_mut()
            .note_output(bytes_fed, glib::monotonic_time());
    }

    /// GDK `button` went down at logical `(x, y)`: counted for shaders (a `Click` event) only
    /// for buttons 1–3 on the cell area, never on the header strip.
    pub(crate) fn note_pointer_press(&self, button: u32, x: f64, y: f64) {
        if !COUNTED_BUTTONS.contains(&button) {
            return;
        }
        let Some(geometry) = self.surface_geometry() else {
            return;
        };
        let Some(at) = pane_point(geometry, x, y).filter(|&at| in_cell_area(geometry, at)) else {
            return;
        };
        self.shader_track()
            .borrow_mut()
            .mouse
            .press(button, at, glib::monotonic_time());
        self.note_shader_event(ShaderEvent::Click);
    }

    /// The pointer moved to logical `(x, y)`: a `Drag` event while a counted press is held;
    /// plain motion wakes nothing.
    pub(crate) fn note_pointer_motion(&self, x: f64, y: f64) {
        let Some(at) = self
            .surface_geometry()
            .and_then(|geometry| pane_point(geometry, x, y))
        else {
            return;
        };
        let held = self.shader_track().borrow_mut().mouse.motion(at);
        if held {
            self.note_shader_event(ShaderEvent::Drag);
        }
    }

    /// GDK `button` went up: the end of a counted press is part of its click (`Click` event,
    /// so a still pane shows Shadertoy's released sign); any other release wakes nothing.
    pub(crate) fn note_pointer_release(&self, button: u32) {
        let ended = self.shader_track().borrow_mut().mouse.release(button);
        if ended {
            self.note_shader_event(ShaderEvent::Click);
        }
    }

    /// The click gesture's sequence was cancelled (grab broken, popover): a held press ends
    /// as a release would, so later motion is no drag.
    pub(crate) fn note_pointer_cancel(&self) {
        let ended = self.shader_track().borrow_mut().mouse.cancel();
        if ended {
            self.note_shader_event(ShaderEvent::Click);
        }
    }

    /// The layout the tab measured for this pane; the tab sends the `Layout` event itself.
    pub(crate) fn set_shader_layout(&self, slot: PaneLayout) {
        self.shader_track().borrow_mut().layout = slot;
    }

    /// The pane's size, scale or header changed: its tab re-measures the layout.
    pub(crate) fn queue_tab_shader_layout(&self) {
        if let Some(tab) = self
            .ancestor(TabWidget::static_type())
            .and_downcast::<TabWidget>()
        {
            tab.queue_shader_layout();
        }
    }

    /// The colour the pane shows (its own context, else its tab's) and its tab's own, each
    /// harmonized for this pane's scheme; `None`: no context. Pushed by the tab with the
    /// pane background. A change wakes one shader frame (no burst): a still shaded pane would
    /// otherwise keep its old frame when the background itself did not change.
    pub(crate) fn set_shader_context(&self, pane: Option<(u8, u8, u8)>, tab: Option<(u8, u8, u8)>) {
        let colours = (context_rgba(pane), context_rgba(tab));
        let changed = {
            let mut track = self.shader_track().borrow_mut();
            let changed = (track.pane_context, track.tab_context) != colours;
            (track.pane_context, track.tab_context) = colours;
            changed
        };
        if changed {
            self.wake_shader_frame();
        }
    }

    /// Wakes asked for by shader events so far. Test-only.
    #[cfg(test)]
    pub(crate) fn shader_wakes_for_test(&self) -> u64 {
        self.shader_track().borrow().wakes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around() -> Around {
        Around {
            tab_origin_us: 7,
            tab_name: TextTrack {
                hash: 9,
                changed_us: Some(3),
            },
            window_maximized: true,
            date: [2026.0, 9.0, 11.0, 60.0],
        }
    }

    #[test]
    fn event_times_and_surroundings_reach_the_frame() {
        let mut track = PaneTrack::default();
        track.record(ShaderEvent::KeyPress, 10);
        track.record(ShaderEvent::Bell, 20);
        track.record(ShaderEvent::Notification, 30);
        track.record(ShaderEvent::Scroll, 40);
        let frame = track.frame(50, around());
        assert_eq!(
            (frame.key_us, frame.bell_us, frame.notification_us),
            (Some(10), Some(20), Some(30))
        );
        assert_eq!(frame.tab_origin_us, 7);
        assert_eq!(frame.tab_name, around().tab_name);
        assert!(frame.window_maximized);
        assert_eq!(frame.date, around().date);
        assert_eq!(frame.layout, PaneLayout::default());
        assert_eq!(
            (frame.pane_context, frame.tab_context),
            ([0.0; 4], [0.0; 4])
        );
    }

    #[test]
    fn a_text_moves_only_when_its_hash_changes() {
        let mut track = PaneTrack::default();
        assert!(!track.set_title(0, 5), "no title is the starting state");
        assert!(track.set_title(0xD503_D7BF, 10));
        assert!(!track.set_title(0xD503_D7BF, 20));
        assert!(
            !track.set_directory(b"", None, 25),
            "no directory is the starting state"
        );
        assert!(track.set_directory(b"/home/user", None, 30));
        let frame = track.frame(40, Around::default());
        assert_eq!(
            frame.title,
            TextTrack {
                hash: 0xD503_D7BF,
                changed_us: Some(10)
            }
        );
        assert_eq!(
            frame.directory,
            TextTrack {
                hash: 0xF448_83B6,
                changed_us: Some(30)
            }
        );
    }

    /// Hash, age and route of a directory reach the same frame, and an unchanged directory
    /// moves none of them.
    #[test]
    fn a_directory_moves_its_hash_age_and_route_together() {
        let home: Option<&[u8]> = Some(b"/srv/ann");
        let mut track = PaneTrack::default();
        let unknown = track.frame(0, Around::default());
        assert_eq!(
            (unknown.directory, unknown.directory_route),
            (TextTrack::default(), DirectoryRoute::default())
        );
        assert!(track.set_directory(b"/srv/ann/src/x", home, 10));
        let frame = track.frame(15, Around::default());
        assert_eq!(
            frame.directory,
            TextTrack {
                hash: text_hash(b"/srv/ann/src/x"),
                changed_us: Some(10)
            }
        );
        let route = frame.directory_route;
        assert_eq!(
            (route.world, route.depth, route.tail),
            (DirectoryWorld::Home, 2, 0)
        );
        assert_eq!(route.names[..3], [text_hash(b"src"), text_hash(b"x"), 0]);
        assert!(!track.set_directory(b"/srv/ann/src/x", home, 20));
        let same = track.frame(25, Around::default());
        assert_eq!(
            (same.directory, same.directory_route),
            (frame.directory, frame.directory_route)
        );
        assert!(track.set_directory(b"/srv/anna", home, 30));
        let frame = track.frame(35, Around::default());
        assert_eq!(frame.directory.changed_us, Some(30));
        assert_eq!(
            (frame.directory_route.world, frame.directory_route.depth),
            (DirectoryWorld::Root, 2)
        );
        assert!(
            track.set_directory(b"", home, 40),
            "an empty report clears it"
        );
        let frame = track.frame(45, Around::default());
        assert_eq!(
            (frame.directory, frame.directory_route),
            (
                TextTrack {
                    hash: 0,
                    changed_us: Some(40)
                },
                DirectoryRoute::default()
            )
        );
    }

    #[test]
    fn output_age_moves_only_with_new_bytes() {
        let mut track = PaneTrack::default();
        track.note_output(0, 10);
        assert_eq!(track.frame(10, Around::default()).output_us, None);
        track.note_output(100, 20);
        track.note_output(100, 30);
        let frame = track.frame(40, Around::default());
        assert_eq!(
            (frame.output_us, frame.output_rate),
            (Some(20), OutputRate::Normal)
        );
        assert_eq!(
            track.frame(1_000_020, Around::default()).output_rate,
            OutputRate::Quiet
        );
    }

    #[test]
    fn a_frame_consumes_the_just_clicked_sign() {
        let mut track = PaneTrack::default();
        track.mouse.press(1, [10.0, 20.0], 5);
        let first = track.frame(6, Around::default()).mouse;
        assert_eq!(first.shadertoy, [10.0, 20.0, 10.0, 20.0]);
        assert_eq!(first.buttons, 1);
        assert_eq!(
            first.click,
            Some(Click {
                position: [10.0, 20.0],
                at_us: 5
            })
        );
        assert_eq!(
            track.frame(7, Around::default()).mouse.shadertoy,
            [10.0, 20.0, 10.0, -20.0]
        );
    }

    #[test]
    fn shadertoy_date_counts_months_from_zero_and_seconds_from_midnight() {
        assert_eq!(
            shadertoy_date(2026, 10, 11, 13, 30, 15.5),
            [2026.0, 9.0, 11.0, 48_615.5]
        );
    }

    #[test]
    fn a_surface_point_maps_to_the_whole_pane_y_up() {
        let geometry = SurfaceGeometry {
            size_px: (200, 100),
            scale: 2.0,
            top_inset_px: 20,
        };
        let at = pane_point(geometry, 10.0, 20.0).expect("a scale");
        assert_eq!(at, [20.0, 60.0]);
        assert!(in_cell_area(geometry, at));
        let strip = pane_point(geometry, 10.0, 5.0).expect("a scale");
        assert_eq!(strip, [20.0, 90.0], "y up from the pane's bottom");
        assert!(
            !in_cell_area(geometry, strip),
            "the header strip is not the cell area"
        );
        assert!(!in_cell_area(geometry, [250.0, 10.0]), "right of the cells");
        assert_eq!(
            pane_point(
                SurfaceGeometry {
                    scale: 0.0,
                    ..geometry
                },
                1.0,
                1.0
            ),
            None
        );
    }

    #[test]
    fn context_rgba_is_srgb_over_255_or_transparent() {
        assert_eq!(context_rgba(None), [0.0; 4]);
        assert_eq!(context_rgba(Some((255, 0, 51))), [1.0, 0.0, 0.2, 1.0]);
    }

    #[test]
    fn a_context_without_a_scheme_keeps_a_fixed_colour() {
        use tililix_core::context::{ContextColorSpec, SchemeColorProfile};
        let fixed = ContextColorSpec::Fixed(tililix_core::config::HexColor { r: 1, g: 2, b: 3 });
        let harmonized = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(context_rgb(&fixed, None), Some((1, 2, 3)));
        assert_eq!(
            context_rgb(&harmonized, None),
            None,
            "no scheme to harmonize with"
        );
        let scheme = tililix_core::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("a bundled scheme");
        let profile = SchemeColorProfile::from_scheme(scheme);

        assert_eq!(
            context_rgb(&harmonized, Some(&profile)),
            Some(profile.resolve_context_color(&harmonized))
        );
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;
    use tililix_core::{PaneId, SplitDirection, TabId};

    /// Runs what is already pending on the main context, then returns (bounded).
    fn settle() {
        let ctx = glib::MainContext::default();
        for _ in 0..500 {
            if !ctx.iteration(false) {
                return;
            }
        }
    }

    /// Runs the main loop until `done` holds, failing after 20 s (only reached on failure).
    fn wait_for(what: &str, done: impl FnMut() -> bool) {
        assert!(
            crate::presenter::test_support::pump_until(std::time::Duration::from_secs(20), done),
            "timed out waiting for {what}"
        );
    }

    /// Waits until `tab` shows exactly `count` laid-out panes.
    fn wait_panes(
        app: &crate::application::Application,
        tid: TabId,
        tab: &TabWidget,
        count: usize,
    ) {
        wait_for("the panes to be laid out", || {
            let panes = leaves(app, tid);
            panes.len() == count
                && panes.iter().all(|&pane| {
                    tab.terminal_for(pane)
                        .is_some_and(|t| t.is_mapped() && t.width() > 0)
                })
        });
        settle();
    }

    fn now() -> i64 {
        glib::monotonic_time()
    }

    /// A `cat` pane alone in a 600×400 window, laid out and drawn.
    fn quiet_pane_in_window() -> (gtk4::Window, TerminalWidget) {
        crate::test_display::init_test_display();
        let launch = tililix_pty::Launch::command(&["cat".into()], std::path::Path::new("/"))
            .expect("cat is on PATH");
        crate::terminal_widget::set_pending_launch(launch, None);
        let pane = TerminalWidget::new();
        let window = gtk4::Window::new();
        window.set_default_size(600, 400);
        window.set_child(Some(&pane));
        window.present();
        wait_for("the pane's first frame", || {
            pane.last_frame_params().is_some()
        });
        settle();
        (window, pane)
    }

    /// One window, one tab.
    fn seeded_app() -> (crate::application::Application, TabId, TabWidget) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        crate::cli_ops::open_window(&app, None);
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let tab = app.tab_widget(tid).expect("seed tab widget");
        wait_for("the tab to map", || tab.is_mapped());
        settle();
        (app, tid, tab)
    }

    /// `seeded_app` whose panes run a shader (crt, animation off): layouts are only measured
    /// in a tab where a shader runs. Waits until the first pane's shader runs.
    fn shaded_seeded_app() -> (crate::application::Application, TabId, TabWidget) {
        use tililix_core::{Config, Profile, ShaderAnimation, ShaderPath};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let mut config = Config {
            default_profile: "fx".into(),
            ..Config::default()
        };
        config.profiles.insert(
            "fx".into(),
            Profile {
                shell: "cat".into(),
                custom_shaders: vec![ShaderPath {
                    raw: crate::presenter::test_support::corpus_path("crt.glsl")
                        .display()
                        .to_string(),
                    optional: false,
                }],
                custom_shader_animation: ShaderAnimation::Off,
                ..Profile::default()
            },
        );
        let app = crate::application::Application::default();
        app.set_config_for_test(config.clone());
        crate::shaders::registry().on_config_replaced(None, &config);
        crate::cli_ops::open_window(&app, None);
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let tab = app.tab_widget(tid).expect("seed tab widget");
        wait_for("the tab to map", || tab.is_mapped());
        until_running(&app, tid, &tab);
        (app, tid, tab)
    }

    /// Pumps until every pane of `tab` runs its shader (20 s cap).
    fn until_running(app: &crate::application::Application, tid: TabId, tab: &TabWidget) {
        let registry = crate::shaders::registry();
        let running = || {
            leaves(app, tid)
                .into_iter()
                .all(|pane| registry.pane_running(&terminal(tab, pane)))
        };
        wait_for("the shaders to run", running);
        settle();
    }

    fn leaves(app: &crate::application::Application, tid: TabId) -> Vec<PaneId> {
        app.workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves()
    }

    fn terminal(tab: &TabWidget, pane: PaneId) -> TerminalWidget {
        tab.terminal_for(pane).expect("the pane's terminal")
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_pane_events_reach_pane_inputs"]
    fn shader_inputs_pane_events_reach_pane_inputs() {
        let (_window, pane) = quiet_pane_in_window();
        let before = now();
        pane.process_output(
            b"\x1b]2;vim\x07\x1b]7;file://elsewhere/home/user\x07\x07\x1b]9;build done\x07",
        );
        settle();
        let inputs = pane.pane_inputs(now());
        assert_eq!(inputs.title.hash, 0xD503_D7BF);
        assert!(inputs.title.changed_us.is_some_and(|at| at >= before));
        assert_eq!(inputs.directory.hash, 0xF448_83B6);
        assert!(inputs.directory.changed_us.is_some_and(|at| at >= before));
        assert_ne!(
            inputs.directory_route.world,
            DirectoryWorld::Unknown,
            "the route moves with the hash"
        );
        assert!(inputs.bell_us.is_some_and(|at| at >= before));
        assert!(inputs.notification_us.is_some_and(|at| at >= before));
        assert!(inputs.output_us.is_some_and(|at| at >= before));
        assert_eq!(
            inputs.tab_origin_us, 0,
            "a pane outside any tab has no tab clock"
        );
        let wakes = pane.shader_wakes_for_test();
        pane.process_output(b"\x1b]2;vim\x07");
        settle();
        assert_eq!(
            pane.pane_inputs(now()).title,
            inputs.title,
            "the same title is no change"
        );
        assert_eq!(pane.shader_wakes_for_test(), wakes, "and wakes nothing");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_press_on_the_header_strip_is_not_counted"]
    fn shader_inputs_a_press_on_the_header_strip_is_not_counted() {
        let (_window, pane) = quiet_pane_in_window();
        pane.set_top_inset(30);
        wait_for("the inset to lay out", || {
            pane.surface_geometry().is_some_and(|g| g.top_inset_px > 0)
        });
        let geometry = pane.surface_geometry().expect("a surface");
        assert!(geometry.top_inset_px > 0, "{geometry:?}");
        let inset = f64::from(geometry.top_inset_px) / geometry.scale;
        let wakes = pane.shader_wakes_for_test();
        pane.note_pointer_press(1, 50.0, inset / 2.0);
        pane.note_pointer_release(1);
        assert_eq!(
            pane.shader_wakes_for_test(),
            wakes,
            "neither press nor release woke"
        );
        let missed = pane.pane_inputs(now()).mouse;
        assert_eq!(
            (missed.click, missed.buttons, missed.shadertoy),
            (None, 0, [0.0; 4])
        );
        pane.note_pointer_press(1, 50.0, inset + 10.0);
        let hit = pane.pane_inputs(now()).mouse;
        assert_eq!(hit.buttons, 1);
        let click = hit.click.expect("a press on the cells counts");
        assert!(
            (click.position[0] - (50.0 * geometry.scale) as f32).abs() < 0.01,
            "{click:?}"
        );
        assert!(hit.shadertoy[3] > 0.0, "just clicked: {hit:?}");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_scrolling_wakes_the_pane"]
    fn shader_inputs_scrolling_wakes_the_pane() {
        let (_window, pane) = quiet_pane_in_window();
        let lines: Vec<u8> = (0..200)
            .flat_map(|n| format!("line {n}\r\n").into_bytes())
            .collect();
        pane.process_output(&lines);
        let adjustment = pane.scroll_adjustment();
        wait_for("the history to grow", || {
            adjustment.upper() > adjustment.page_size()
        });
        assert!(
            adjustment.upper() > adjustment.page_size(),
            "precondition: there is history"
        );
        let before = pane.shader_wakes_for_test();
        adjustment.set_value(adjustment.value() - 10.0);
        settle();
        assert_eq!(pane.shader_wakes_for_test(), before + 1);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_two_panes_of_a_tab_read_one_tab_origin"]
    fn shader_inputs_two_panes_of_a_tab_read_one_tab_origin() {
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, tid, &tab, 2);
        let at = now();
        let origins: Vec<i64> = leaves(&app, tid)
            .into_iter()
            .map(|pane| terminal(&tab, pane).pane_inputs(at).tab_origin_us)
            .collect();
        assert_eq!(origins.len(), 2);
        assert_eq!(origins[0], origins[1]);
        assert_eq!(origins[0], app.tab_origin_us(tid));
        assert!(origins[0] > 0 && origins[0] <= at, "{origins:?}");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_moved_pane_takes_its_new_tab_origin"]
    fn shader_inputs_a_moved_pane_takes_its_new_tab_origin() {
        let (app, first, first_tab) = seeded_app();
        let wid = app.workspace().borrow().windows()[0].id;
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, 1, None)
            .expect("a second tab");
        let second = created.created_tabs[0];
        crate::reconcile::apply(&app, &created);
        wait_for("the second tab", || app.tab_widget(second).is_some());
        let second_tab = app.tab_widget(second).expect("the second tab's widget");
        second_tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, second, &second_tab, 2);
        assert_ne!(
            app.tab_origin_us(first),
            app.tab_origin_us(second),
            "precondition"
        );
        let pane = leaves(&app, second)[1];
        let moving = terminal(&second_tab, pane);
        assert_eq!(
            moving.pane_inputs(now()).tab_origin_us,
            app.tab_origin_us(second)
        );
        let target = app
            .workspace()
            .borrow()
            .tab(first)
            .expect("first tab")
            .layout
            .focused();
        let moved = app
            .workspace()
            .borrow_mut()
            .move_pane_to_tab(
                second,
                pane,
                first,
                target,
                tililix_core::DragQuadrant::Right,
            )
            .expect("a move");
        crate::reconcile::apply(&app, &moved);
        wait_for("the pane to arrive", || {
            first_tab.terminal_for(pane).is_some()
        });
        settle();
        let arrived = terminal(&first_tab, pane);
        assert_eq!(arrived, moving, "the pane kept its widget");
        assert_eq!(
            arrived.pane_inputs(now()).tab_origin_us,
            app.tab_origin_us(first)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_moved_tab_keeps_its_origin"]
    fn shader_inputs_a_moved_tab_keeps_its_origin() {
        let (app, tid, _tab) = seeded_app();
        let source = app.workspace().borrow().windows()[0].id;
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(source, 1, None)
            .expect("a second tab keeps the source window open");
        crate::reconcile::apply(&app, &created);
        wait_for("the second tab", || {
            app.tab_widget(created.created_tabs[0]).is_some()
        });
        crate::cli_ops::open_window(&app, None);
        wait_for("the second window", || {
            app.workspace().borrow().windows().len() == 2
        });
        settle();
        let dest = app
            .workspace()
            .borrow()
            .windows()
            .iter()
            .map(|w| w.id)
            .find(|&id| id != source)
            .expect("a second window");
        let pane = leaves(&app, tid)[0];
        let origin = app.tab_origin_us(tid);
        let moved = app
            .workspace()
            .borrow_mut()
            .move_tab_to_window(tid, dest, 1)
            .expect("a cross-window move");
        crate::reconcile::apply(&app, &moved);
        wait_for("the tab to arrive", || {
            app.tab_widget(tid)
                .and_then(|t| t.terminal_for(pane))
                .is_some_and(|t| t.pane_inputs(now()).tab_origin_us == origin)
        });
        settle();
        let holder = app.tab_widget(tid).expect("the tab is still registered");
        assert_eq!(app.tab_origin_us(tid), origin);
        assert_eq!(
            terminal(&holder, pane).pane_inputs(now()).tab_origin_us,
            origin
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_tab_name_reaches_every_pane"]
    fn shader_inputs_tab_name_reaches_every_pane() {
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, tid, &tab, 2);
        let before = now();
        terminal(&tab, tab.focused_pane()).process_output(b"\x1b]2;vim\x07");
        wait_for("the tab name on every pane", || {
            leaves(&app, tid)
                .into_iter()
                .all(|pane| terminal(&tab, pane).pane_inputs(now()).tab_name.hash == 0xD503_D7BF)
        });
        for pane in leaves(&app, tid) {
            let name = terminal(&tab, pane).pane_inputs(now()).tab_name;
            assert_eq!(name.hash, 0xD503_D7BF);
            assert!(name.changed_us.is_some_and(|at| at >= before), "{name:?}");
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_layout_numbers_the_panes"]
    fn shader_inputs_layout_numbers_the_panes() {
        let (app, tid, tab) = shaded_seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, tid, &tab, 2);
        until_running(&app, tid, &tab);
        let panes = leaves(&app, tid);
        let at = now();
        let [left, right] = [panes[0], panes[1]].map(|p| terminal(&tab, p).pane_inputs(at).layout);
        assert_eq!((left.pane_count, right.pane_count), (2, 2));
        assert_eq!((left.pane_index, right.pane_index), (1, 2));
        assert_eq!((left.edges, left.neighbours), (1 | 4 | 8, 2));
        assert_eq!((right.edges, right.neighbours), (2 | 4 | 8, 1));
        assert!(
            left.rect[0].abs() < 0.01 && right.rect[0] > 0.4,
            "{left:?} {right:?}"
        );
        assert!(
            left.rect[1].abs() < 0.01,
            "panes reach the tab's bottom: {left:?}"
        );
        assert!(
            left.rect[3] > 0.99,
            "the whole pane, header strip included, spans the tab's height: {left:?}"
        );
        assert!(left.tab_size_px[0] > 0.0 && left.tab_size_px == right.tab_size_px);
        tab.toggle_maximize(panes[0]);
        wait_for("the pane to be alone", || {
            terminal(&tab, panes[0])
                .pane_inputs(now())
                .layout
                .pane_count
                == 1
        });
        settle();
        let alone = terminal(&tab, panes[0]).pane_inputs(now()).layout;
        assert_eq!(
            (
                alone.pane_count,
                alone.pane_index,
                alone.edges,
                alone.neighbours
            ),
            (1, 1, 15, 0)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_context_colours_reach_pane_inputs"]
    fn shader_inputs_context_colours_reach_pane_inputs() {
        use tililix_core::context::{ContextColorSpec, ContextTag};
        let tag = |hue| ContextTag {
            color: ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        };
        let (app, tid, tab) = seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, tid, &tab, 2);
        let panes = leaves(&app, tid);
        let plain = terminal(&tab, panes[0]).pane_inputs(now());
        assert_eq!(
            (plain.pane_context, plain.tab_context),
            ([0.0; 4], [0.0; 4])
        );
        let summary = app
            .workspace()
            .borrow_mut()
            .set_tab_context(tid, Some(tag(25.0)))
            .expect("a tab colour");
        crate::reconcile::apply(&app, &summary);
        wait_for("the tab colour on the panes", || {
            terminal(&tab, panes[0]).pane_inputs(now()).tab_context[3] == 1.0
        });
        settle();
        let [first, second] = [panes[0], panes[1]].map(|p| terminal(&tab, p).pane_inputs(now()));
        assert_eq!(first.tab_context[3], 1.0, "the tab's colour");
        for inputs in [&first, &second] {
            assert_eq!(
                inputs.pane_context, first.tab_context,
                "no own colour: the tab's"
            );
            assert_eq!(inputs.tab_context, first.tab_context);
        }
        // A pane colour unlike the tab's dissolves the tab colour: the other pane keeps it as
        // its own and the tab no longer has one.
        let summary = app
            .workspace()
            .borrow_mut()
            .set_pane_context(tid, panes[0], Some(tag(200.0)))
            .expect("a pane colour");
        crate::reconcile::apply(&app, &summary);
        wait_for("the pane's own colour", || {
            terminal(&tab, panes[0]).pane_inputs(now()).pane_context[3] == 1.0
                && terminal(&tab, panes[0]).pane_inputs(now()).tab_context == [0.0; 4]
        });
        settle();
        let own = terminal(&tab, panes[0]).pane_inputs(now());
        let kept = terminal(&tab, panes[1]).pane_inputs(now());
        assert_eq!((own.pane_context[3], own.tab_context), (1.0, [0.0; 4]));
        assert_ne!(own.pane_context, first.tab_context, "the pane's own colour");
        assert_eq!(
            (kept.pane_context, kept.tab_context),
            (first.tab_context, [0.0; 4])
        );
    }

    /// Moves the tab's outermost divider to `fraction` of its span, as a drag does.
    fn drag_first_divider(tab: &TabWidget, fraction: f64) {
        let mut queue = vec![tab.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = queue.pop() {
            if let Ok(paned) = widget.clone().downcast::<gtk4::Paned>() {
                let span = match paned.orientation() {
                    gtk4::Orientation::Horizontal => paned.width(),
                    _ => paned.height(),
                };
                paned.set_position((f64::from(span) * fraction) as i32);
                return;
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                queue.push(c);
            }
        }
        panic!("no divider");
    }

    /// Pane events wake the pane; tab name and layout every pane of the tab; a focus move
    /// both panes it moved between.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_wake_scopes"]
    fn shader_inputs_wake_scopes() {
        let (app, tid, tab) = shaded_seeded_app();
        tab.split_focused(SplitDirection::Horizontal, None);
        wait_panes(&app, tid, &tab, 2);
        until_running(&app, tid, &tab);
        let focused_id = tab.focused_pane();
        let focused = terminal(&tab, focused_id);
        let other_id = leaves(&app, tid)
            .into_iter()
            .find(|&p| p != focused_id)
            .expect("two panes");
        let other = terminal(&tab, other_id);
        // Equal titles: moving the focus leaves the tab name as it is.
        for pane in [&focused, &other] {
            pane.process_output(b"\x1b]2;same\x07");
        }
        settle();
        let wakes = || {
            (
                focused.shader_wakes_for_test(),
                other.shader_wakes_for_test(),
            )
        };
        let step = |act: &dyn Fn(), what: &str, focused_wakes: bool, other_wakes: bool| {
            let before = wakes();
            act();
            // A wake that must come is waited for; one that must not is checked after a drain.
            wait_for(what, || {
                let now = wakes();
                (!focused_wakes || now.0 > before.0) && (!other_wakes || now.1 > before.1)
            });
            settle();
            let after = wakes();
            assert_eq!(
                after.0 > before.0,
                focused_wakes,
                "{what}: focused pane {before:?} → {after:?}"
            );
            assert_eq!(
                after.1 > before.1,
                other_wakes,
                "{what}: other pane {before:?} → {after:?}"
            );
        };
        step(
            &|| other.process_output(b"\x1b]2;other\x07"),
            "title of the other pane",
            false,
            true,
        );
        step(
            &|| other.process_output(b"\x1b]7;file:///tmp\x07"),
            "directory of the other pane",
            false,
            true,
        );
        step(
            &|| other.note_shader_event(ShaderEvent::KeyPress),
            "key press",
            false,
            true,
        );
        step(
            &|| other.process_output(b"\x1b]2;same\x07"),
            "title back",
            false,
            true,
        );
        step(&|| tab.request_focus(other_id), "focus move", true, true);
        step(
            &|| other.process_output(b"\x1b]2;renamed\x07"),
            "tab name",
            true,
            true,
        );
        step(&|| drag_first_divider(&tab, 0.7), "layout", true, true);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_cancelled_press_holds_no_button"]
    fn shader_inputs_a_cancelled_press_holds_no_button() {
        let (_window, pane) = quiet_pane_in_window();
        pane.note_pointer_press(1, 50.0, 50.0);
        assert_eq!(
            pane.pane_inputs(now()).mouse.buttons,
            1,
            "precondition: a counted press"
        );
        let wakes = pane.shader_wakes_for_test();
        pane.note_pointer_cancel();
        assert_eq!(
            pane.shader_wakes_for_test(),
            wakes + 1,
            "the end of the press wakes"
        );
        pane.note_pointer_motion(80.0, 80.0);
        assert_eq!(
            pane.shader_wakes_for_test(),
            wakes + 1,
            "later motion is no drag"
        );
        let mouse = pane.pane_inputs(now()).mouse;
        assert_eq!(mouse.buttons, 0);
        assert!(mouse.shadertoy[2] < 0.0, "released: {mouse:?}");
        pane.note_pointer_cancel();
        assert_eq!(
            pane.shader_wakes_for_test(),
            wakes + 1,
            "nothing held: no wake"
        );
    }

    /// A pane without a running shader neither steps its animation nor asks for a draw.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_shaderless_pane_draws_nothing_for_events"]
    fn shader_inputs_a_shaderless_pane_draws_nothing_for_events() {
        let (_window, pane) = quiet_pane_in_window();
        let seq = pane.anim_seq_for_test();
        pane.note_shader_event(ShaderEvent::KeyPress);
        pane.process_output(b"\x1b]2;vim\x07");
        settle();
        assert!(
            pane.shader_wakes_for_test() >= 2,
            "the events were recorded"
        );
        assert_eq!(pane.anim_seq_for_test(), seq, "no animation step");
        assert_eq!(pane.shader_wake_draws_for_test(), 0, "no draw asked for");
    }

    /// A shell that sends neither a title nor OSC 7 (Fedora's login shell prints only OSC 8003
    /// marks at each prompt) still moves the shaders' directory when it changes directory.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_silent_shell_directory_follows_cd"]
    fn shader_inputs_a_silent_shell_directory_follows_cd() {
        crate::test_display::init_test_display();
        let argv: Vec<std::ffi::OsString> = [
            "env",
            "PS1=$ ",
            "PROMPT_COMMAND=printf '\\033]8003;start=x;cwd=%s\\033\\\\' \"$PWD\"",
            "bash",
            "--norc",
            "--noprofile",
        ]
        .map(Into::into)
        .into();
        let launch = tililix_pty::Launch::command(&argv, std::path::Path::new("/"))
            .expect("env and bash are on PATH");
        crate::terminal_widget::set_pending_launch(launch, None);
        let pane = TerminalWidget::new();
        let window = gtk4::Window::new();
        window.set_default_size(600, 400);
        window.set_child(Some(&pane));
        window.present();
        let tracked = || pane.shader_track().borrow().directory.text.hash;
        wait_for("the first prompt", || tracked() == text_hash(b"/"));

        pane.type_keys(b"cd /tmp\n");
        wait_for("the shaders to see /tmp", || {
            tracked() == text_hash(b"/tmp")
        });

        let home = std::fs::canonicalize(std::env::var_os("HOME").expect("HOME is set"))
            .expect("HOME exists");
        pane.type_keys(b"cd ~\n");
        wait_for("the shaders to see home", || {
            tracked() == text_hash(home.as_os_str().as_encoded_bytes())
        });
    }

    /// A pane whose shader runs steps once per event and draws that step.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_inputs_a_shader_pane_steps_on_an_event"]
    fn shader_inputs_a_shader_pane_steps_on_an_event() {
        use tililix_core::{Config, Profile, ShaderAnimation, ShaderPath};
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let mut config = Config {
            default_profile: "fx".into(),
            ..Config::default()
        };
        config.profiles.insert(
            "fx".into(),
            Profile {
                shell: "cat".into(),
                custom_shaders: vec![ShaderPath {
                    raw: crate::presenter::test_support::corpus_path("crt.glsl")
                        .display()
                        .to_string(),
                    optional: false,
                }],
                custom_shader_animation: ShaderAnimation::Off,
                ..Profile::default()
            },
        );
        let app = crate::application::Application::default();
        app.set_config_for_test(config.clone());
        crate::shaders::registry().on_config_replaced(None, &config);
        crate::cli_ops::open_window(&app, None);
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let tab = app.tab_widget(tid).expect("seed tab widget");
        wait_for("the tab to map", || tab.is_mapped());
        let pane = terminal(&tab, tab.focused_pane());
        let drawn_seq = || {
            pane.last_frame_params()
                .and_then(|p| p.shader)
                .map(|s| s.anim_seq)
        };
        let until = |done: &dyn Fn() -> bool| {
            crate::presenter::test_support::pump_until(std::time::Duration::from_secs(20), done)
        };
        assert!(until(&|| drawn_seq().is_some()), "the chain linked");
        // The shader's start measured the layout, a change that woke the pane once.
        settle();
        let (seq, draws) = (pane.anim_seq_for_test(), pane.shader_wake_draws_for_test());
        pane.note_shader_event(ShaderEvent::KeyPress);
        assert_eq!(pane.anim_seq_for_test(), seq + 1);
        assert_eq!(pane.shader_wake_draws_for_test(), draws + 1);
        assert!(
            until(&|| drawn_seq() == Some(seq + 1)),
            "the step was drawn"
        );
    }
}
