//! Synchronized output (DEC mode 2026) as libghostty reports it: the
//! render-hold callback captures the frame the program wants left on screen
//! and records the hold here, where the main thread reads it lock-free.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Origin of the hold timestamps, fixed at the first use in the process.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Written by the render-hold trampoline on the feeding thread; read
/// lock-free by the main thread. One atomic, so `held` and `since` can
/// never disagree.
#[derive(Debug, Default)]
pub struct HoldState {
    /// Nanoseconds from `epoch()` to the hold's start, plus one; 0 = no hold.
    since: AtomicU64,
}

impl HoldState {
    /// True from the hold-begin callback until the hold ends (by the
    /// program, RIS, resize, or `Terminal::end_render_hold`).
    pub fn held(&self) -> bool {
        self.since.load(Ordering::Acquire) != 0
    }

    /// When the current hold began; `None` when no hold is active.
    pub fn held_since(&self) -> Option<Instant> {
        match self.since.load(Ordering::Acquire) {
            0 => None,
            n => Some(epoch() + Duration::from_nanos(n - 1)),
        }
    }

    /// Marks a hold as begun now.
    pub(crate) fn begin(&self) {
        let origin = epoch();
        let nanos = u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX - 1);
        self.since.store(nanos + 1, Ordering::Release);
    }

    /// Marks the hold as ended.
    pub(crate) fn end(&self) {
        self.since.store(0, Ordering::Release);
    }
}

impl crate::Terminal {
    /// The hold flags, shared with the main thread (fetch once, keep the `Arc`).
    pub fn hold_state(&self) -> std::sync::Arc<HoldState> {
        std::sync::Arc::clone(&self.callback_state.hold)
    }

    /// Sets GHOSTTY_MODE_SYNC_OUTPUT false through GHOSTTY_TERMINAL_OPT_MODE
    /// (no callback, so it is safe with the render guard held) and clears `held`.
    pub fn end_render_hold(&mut self) {
        if !crate::ffi::terminal_set_mode(
            self.raw_handle_mut(),
            crate::ffi::GHOSTTY_MODE_SYNC_OUTPUT,
            false,
        ) {
            log::warn!("render hold: libghostty refused to reset mode 2026");
        }
        self.callback_state.hold.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi;
    use crate::snapshot::Snapshot;
    use crate::Terminal;

    /// Each row's text, without trailing blanks.
    pub(super) fn rows(snap: &Snapshot) -> Vec<String> {
        (0..snap.rows())
            .map(|r| {
                let line: String = snap.screen().row(r).iter().map(|c| c.c).collect();
                line.trim_end_matches([' ', '\0']).to_owned()
            })
            .collect()
    }

    #[test]
    fn the_mode_setter_round_trips_synchronized_output() {
        let mut term = Terminal::new(5, 20, 100).expect("terminal");
        let h = term.raw_handle_mut();
        assert_eq!(
            ffi::terminal_mode(h, ffi::GHOSTTY_MODE_SYNC_OUTPUT),
            Some(false)
        );
        assert!(ffi::terminal_set_mode(
            h,
            ffi::GHOSTTY_MODE_SYNC_OUTPUT,
            true
        ));
        assert_eq!(
            ffi::terminal_mode(h, ffi::GHOSTTY_MODE_SYNC_OUTPUT),
            Some(true)
        );
        assert!(ffi::terminal_set_mode(
            h,
            ffi::GHOSTTY_MODE_SYNC_OUTPUT,
            false
        ));
        assert_eq!(
            ffi::terminal_mode(h, ffi::GHOSTTY_MODE_SYNC_OUTPUT),
            Some(false)
        );
    }

    #[test]
    fn the_snapshot_helper_reads_fed_text() {
        let mut term = Terminal::new(5, 20, 100).expect("terminal");
        term.feed(b"hello");
        assert_eq!(rows(&term.snapshot())[0], "hello");
    }

    #[test]
    fn a_new_state_holds_nothing() {
        let s = HoldState::default();
        assert!(!s.held());
        assert_eq!(s.held_since(), None);
    }

    #[test]
    fn begin_records_when_and_end_clears() {
        let s = HoldState::default();
        let before = std::time::Instant::now();
        s.begin();
        let after = std::time::Instant::now();
        assert!(s.held());
        let since = s.held_since().expect("a hold is active");
        assert!(
            before <= since && since <= after,
            "{before:?} ≤ {since:?} ≤ {after:?}"
        );
        s.end();
        assert!(!s.held());
        assert_eq!(s.held_since(), None);
    }

    fn term() -> Terminal {
        Terminal::new(5, 20, 100).expect("terminal")
    }

    #[test]
    fn the_program_begins_and_ends_a_hold() {
        let mut t = term();
        t.feed(b"\x1b[?2026h");
        assert!(t.hold_state().held());
        t.feed(b"\x1b[?2026l");
        assert!(!t.hold_state().held());
    }

    #[test]
    fn ris_reset_and_resize_end_a_hold() {
        let mut t = term();
        t.feed(b"\x1b[?2026h");
        t.feed(b"\x1bc");
        assert!(!t.hold_state().held(), "RIS");

        t.feed(b"\x1b[?2026h");
        t.reset();
        assert!(!t.hold_state().held(), "reset");

        t.feed(b"\x1b[?2026h");
        t.resize(6, 20).expect("resize");
        assert!(!t.hold_state().held(), "resize");
    }

    #[test]
    fn re_setting_the_mode_does_not_push_the_deadline_back() {
        let mut t = term();
        t.feed(b"\x1b[?2026h");
        let first = t.hold_state().held_since();
        std::thread::sleep(std::time::Duration::from_millis(5));
        t.feed(b"\x1b[?2026h");
        assert_eq!(t.hold_state().held_since(), first);
    }

    #[test]
    fn ending_the_hold_ourselves_clears_the_mode_without_a_callback() {
        let mut t = term();
        t.feed(b"\x1b[?2026h");
        t.end_render_hold();
        assert!(!t.hold_state().held());
        assert_eq!(
            ffi::terminal_mode(t.raw_handle(), ffi::GHOSTTY_MODE_SYNC_OUTPUT),
            Some(false)
        );
        // Setting the mode through OPT_MODE begins no hold either.
        assert!(ffi::terminal_set_mode(
            t.raw_handle_mut(),
            ffi::GHOSTTY_MODE_SYNC_OUTPUT,
            true
        ));
        assert!(
            !t.hold_state().held(),
            "OPT_MODE must not invoke the callback"
        );
        ffi::terminal_set_mode(t.raw_handle_mut(), ffi::GHOSTTY_MODE_SYNC_OUTPUT, false);
        t.feed(b"\x1b[?2026h");
        assert!(
            t.hold_state().held(),
            "the next program hold still registers"
        );
    }

    #[test]
    fn the_hold_state_is_shared_not_copied() {
        let t = term();
        let shared = t.hold_state();
        assert!(
            std::sync::Arc::ptr_eq(&shared, &t.hold_state()),
            "one state per terminal"
        );
    }

    use crate::snapshot::BeginOutcome;

    /// One refresh, the way the GTK side does it (terminal, then render).
    fn refresh(t: &mut Terminal, snap: &mut Snapshot) -> BeginOutcome {
        let render = t.render_handle();
        let mut g = render.lock();
        let outcome = t.begin_snapshot(&mut g, snap);
        g.finish_snapshot(snap);
        outcome
    }

    #[test]
    fn during_a_hold_the_frame_before_it_is_drawn() {
        let mut t = term();
        let mut snap = Snapshot::new();
        t.feed(b"before\r\n");
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Updated);
        t.feed(b"\x1b[?2026hhalf-drawn");
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Held);
        let shown = rows(&snap);
        assert_eq!(shown[0], "before");
        assert!(!shown.iter().any(|l| l.contains("half-drawn")), "{shown:?}");
        // More output during the hold changes nothing on screen.
        t.feed(b" still drawing");
        refresh(&mut t, &mut snap);
        assert_eq!(rows(&snap), shown);
    }

    #[test]
    fn a_fresh_snapshot_during_a_hold_copies_the_captured_frame_whole() {
        let mut t = term();
        t.feed(b"kept\r\n\x1b[?2026hhidden");
        let mut snap = Snapshot::new();
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Held);
        let shown = rows(&snap);
        assert_eq!(shown[0], "kept");
        assert!(!shown.iter().any(|l| l.contains("hidden")), "{shown:?}");
    }

    #[test]
    fn ending_the_hold_shows_what_was_held_back() {
        let mut t = term();
        let mut snap = Snapshot::new();
        t.feed(b"\x1b[?2026hlater");
        refresh(&mut t, &mut snap);
        t.end_render_hold();
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Updated);
        assert_eq!(rows(&snap)[0], "later");
    }

    /// A release and a new hold between two draws: the second capture
    /// already holds the finished frame, so it is never lost.
    #[test]
    fn a_release_and_rehold_between_draws_keeps_the_finished_frame() {
        let mut t = term();
        let mut snap = Snapshot::new();
        t.feed(b"old");
        refresh(&mut t, &mut snap);
        t.feed(b"\x1b[?2026h\x1b[2J\x1b[Hfinished\x1b[?2026l\x1b[?2026h\x1b[2J\x1b[Hnext");
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Held);
        assert_eq!(rows(&snap)[0], "finished");
    }

    /// A held frame keeps the link bits it was captured with: a link printed
    /// during the hold appears, and the old one goes, only once it ends.
    #[test]
    fn a_held_frame_keeps_its_link_bits() {
        use crate::cell::CellFlags;
        let linked = |snap: &Snapshot, col| {
            snap.screen()
                .cell(0, col)
                .flags
                .contains(CellFlags::HYPERLINK)
        };
        let mut t = term();
        let mut snap = Snapshot::new();
        t.feed(&crate::osc8("https://a.example/", "link"));
        refresh(&mut t, &mut snap);
        t.feed(b"\x1b[?2026h\r\x1b[2Kplain ");
        t.feed(&crate::osc8("https://b.example/", "new"));
        assert_eq!(refresh(&mut t, &mut snap), BeginOutcome::Held);
        assert!(linked(&snap, 0), "the held frame's link");
        assert!(!linked(&snap, 6), "nothing printed during the hold");
        t.end_render_hold();
        refresh(&mut t, &mut snap);
        assert!(
            !linked(&snap, 0) && linked(&snap, 6),
            "the live frame after the hold"
        );
    }

    /// Lock order terminal → render: the hold-begin capture runs with the
    /// terminal held and must wait while another thread owns the render
    /// state (the main thread's phase 4), then proceed.
    #[test]
    fn the_hold_capture_waits_for_the_render_guard() {
        use std::sync::mpsc;
        use std::time::Duration;
        let mut t = term();
        let render = t.render_handle();
        let guard = render.lock();
        let (tx, rx) = mpsc::channel();
        let feeder = std::thread::spawn(move || {
            t.feed(b"\x1b[?2026h");
            tx.send(()).expect("report the feed");
            t
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the capture ran while another thread held the render state"
        );
        drop(guard);
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the capture proceeds once the guard is free");
        let t = feeder.join().expect("the feeder thread");
        assert!(t.hold_state().held());
    }
}
