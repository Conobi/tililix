//! What a pane's shaders read that GTK knows: event times, the hashed title and directory,
//! Shadertoy's mouse, the output rate, the layout and context colours its tab pushes, the
//! date and whether its window is maximised. Each pane keeps a [`PaneTrack`];
//! `TerminalWidget::pane_inputs` turns it into one frame's `PaneInputs`. Titles, tab names
//! and directories reach shaders only as hashes.

use tililix_core::shader_inputs::{MouseTrack, OutputMeter, OutputRate as MeterRate};
use tililix_render::shader::inputs::{
    Click, MouseInputs, OutputRate, PaneInputs, PaneLayout, TextTrack,
};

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
    directory: TextTrack,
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

    /// Moves the title or directory track to `hash` at `now_us`; `false` when the hash did
    /// not change (nothing recorded, no wake). Other events always count as a change.
    fn set_text(&mut self, event: ShaderEvent, hash: u32, now_us: i64) -> bool {
        let track = match event {
            ShaderEvent::Title => &mut self.title,
            ShaderEvent::Directory => &mut self.directory,
            _ => return true,
        };
        if track.hash == hash {
            return false;
        }
        *track = TextTrack { hash, changed_us: Some(now_us) };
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
            directory: self.directory,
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

/// Shadertoy's `iDate`: year, month 0–11, day 1–31, seconds since local midnight.
fn shadertoy_date(year: i32, month: i32, day: i32, hour: i32, minute: i32, seconds: f64) -> [f32; 4] {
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
        shadertoy_date(d.year(), d.month(), d.day_of_month(), d.hour(), d.minute(), d.seconds())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around() -> Around {
        Around {
            tab_origin_us: 7,
            tab_name: TextTrack { hash: 9, changed_us: Some(3) },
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
        assert_eq!((frame.key_us, frame.bell_us, frame.notification_us), (Some(10), Some(20), Some(30)));
        assert_eq!(frame.tab_origin_us, 7);
        assert_eq!(frame.tab_name, around().tab_name);
        assert!(frame.window_maximized);
        assert_eq!(frame.date, around().date);
        assert_eq!(frame.layout, PaneLayout::default());
        assert_eq!((frame.pane_context, frame.tab_context), ([0.0; 4], [0.0; 4]));
    }

    #[test]
    fn a_text_moves_only_when_its_hash_changes() {
        let mut track = PaneTrack::default();
        assert!(!track.set_text(ShaderEvent::Title, 0, 5), "no title is the starting state");
        assert!(track.set_text(ShaderEvent::Title, 0xD503_D7BF, 10));
        assert!(!track.set_text(ShaderEvent::Title, 0xD503_D7BF, 20));
        assert!(track.set_text(ShaderEvent::Directory, 0xF448_83B6, 30));
        let frame = track.frame(40, Around::default());
        assert_eq!(frame.title, TextTrack { hash: 0xD503_D7BF, changed_us: Some(10) });
        assert_eq!(frame.directory, TextTrack { hash: 0xF448_83B6, changed_us: Some(30) });
    }

    #[test]
    fn output_age_moves_only_with_new_bytes() {
        let mut track = PaneTrack::default();
        track.note_output(0, 10);
        assert_eq!(track.frame(10, Around::default()).output_us, None);
        track.note_output(100, 20);
        track.note_output(100, 30);
        let frame = track.frame(40, Around::default());
        assert_eq!((frame.output_us, frame.output_rate), (Some(20), OutputRate::Normal));
        assert_eq!(track.frame(1_000_020, Around::default()).output_rate, OutputRate::Quiet);
    }

    #[test]
    fn a_frame_consumes_the_just_clicked_sign() {
        let mut track = PaneTrack::default();
        track.mouse.press(1, [10.0, 20.0], 5);
        let first = track.frame(6, Around::default()).mouse;
        assert_eq!(first.shadertoy, [10.0, 20.0, 10.0, 20.0]);
        assert_eq!(first.buttons, 1);
        assert_eq!(first.click, Some(Click { position: [10.0, 20.0], at_us: 5 }));
        assert_eq!(track.frame(7, Around::default()).mouse.shadertoy, [10.0, 20.0, 10.0, -20.0]);
    }

    #[test]
    fn shadertoy_date_counts_months_from_zero_and_seconds_from_midnight() {
        assert_eq!(shadertoy_date(2026, 10, 11, 13, 30, 15.5), [2026.0, 9.0, 11.0, 48_615.5]);
    }
}
