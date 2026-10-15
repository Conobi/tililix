//! Bench event log: the line format the bench kit (`scripts/bench`) parses
//! and streaming scanners for PTY output. Pure and ungated: nothing here
//! runs unless tililix-gtk's `bench` feature calls it.

use std::io::{self, Write};

/// Printed by the bench shell's prompt; parsing it ends a Ctrl+C → prompt measurement.
pub const MARKER: &[u8] = b"TILILIX_BENCH_MARKER";

/// One bench event. Times are `CLOCK_MONOTONIC` microseconds supplied by the
/// caller (GLib's monotonic time, the clock of GDK frame timings). Pane 0
/// means the widget has no public number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A key press reached the pane's handler.
    Key { pane: u32, keyval: u32 },
    /// A PTY write returned; `first` is its first byte (`0x03` for Ctrl+C).
    PtyWrite { pane: u32, len: usize, first: u8 },
    /// The pane's `idx`-th echo byte (from 1) was parsed.
    Echo { pane: u32, idx: u64, byte: u8 },
    /// A parsed chunk completed [`MARKER`].
    Marker { pane: u32 },
    /// The pane was painted in frame `counter` showing echoes up to `echo`;
    /// the line's time is the frame's end (after-paint).
    Frame { pane: u32, counter: i64, echo: u64 },
    /// Frame `counter`'s presentation time (the line's time) became known.
    Present { pane: u32, counter: i64 },
    /// A bounded queue's high-water mark (bytes) and drop count since the
    /// pane started, both cumulative; the kit keeps the maximum of each per
    /// pane and kind. Written only when one of them rises.
    QueueStats {
        pane: u32,
        kind: QueueKind,
        high_water: u64,
        dropped: u64,
    },
}

/// Which bounded queue a [`Event::QueueStats`] line describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueKind {
    /// Terminal replies waiting for the PTY; a drop is one whole reply.
    Reply,
    /// Events merged for the main thread; a drop is one desktop notification.
    Events,
}

impl QueueKind {
    /// The kind's name in `queue` lines.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::Events => "events",
        }
    }
}

/// Writes the log's first line.
pub fn write_header(out: &mut impl Write, pid: u32) -> io::Result<()> {
    writeln!(out, "bench v=1 pid={pid} clock=monotonic-us")
}

/// Writes `event` at `t_us` as one line, in the format the bench kit parses.
pub fn write_event(out: &mut impl Write, t_us: i64, event: &Event) -> io::Result<()> {
    match *event {
        Event::Key { pane, keyval } => writeln!(out, "key t={t_us} pane={pane} keyval={keyval}"),
        Event::PtyWrite { pane, len, first } => {
            writeln!(out, "ptyw t={t_us} pane={pane} len={len} b0={first:02x}")
        }
        Event::Echo { pane, idx, byte } => {
            writeln!(
                out,
                "echo t={t_us} pane={pane} idx={idx} byte={}",
                byte as char
            )
        }
        Event::Marker { pane } => writeln!(out, "marker t={t_us} pane={pane}"),
        Event::Frame {
            pane,
            counter,
            echo,
        } => {
            writeln!(
                out,
                "frame t={t_us} pane={pane} counter={counter} echo={echo}"
            )
        }
        Event::Present { pane, counter } => {
            writeln!(out, "present t={t_us} pane={pane} counter={counter}")
        }
        Event::QueueStats {
            pane,
            kind,
            high_water,
            dropped,
        } => writeln!(
            out,
            "queue t={t_us} pane={pane} kind={} hwm={high_water} dropped={dropped}",
            kind.name()
        ),
    }
}

/// Finds echo bytes in a pane's PTY output. An echo byte is a lowercase
/// `a`–`z` printed outside any escape sequence, and only as many letters
/// count as the pane has typed ([`Self::expect_echo`]). The rest are output,
/// so a flood never fills the log, the uppercase bench prompt never counts,
/// and neither does readline's wrap padding (a space). State carries across
/// calls, so a sequence split between two reads still hides its letters.
#[derive(Debug, Default)]
pub struct EchoScanner {
    state: EscState,
    expected: u64,
    count: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum EscState {
    #[default]
    Ground,
    Esc,
    Csi,
    /// OSC, DCS, SOS, PM or APC body, ended by BEL or ST.
    Str,
    /// ESC inside a string: `\` completes ST.
    StrEsc,
}

impl EchoScanner {
    /// Allows one more echo byte; called when the pane writes a typed letter to its PTY.
    pub fn expect_echo(&mut self) {
        self.expected += 1;
    }

    /// Echo bytes seen so far: the index of the latest one.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// Scans `data`, calling `on_echo(idx, byte)` for each echo byte; `idx`
    /// counts from 1 across calls.
    pub fn scan(&mut self, data: &[u8], mut on_echo: impl FnMut(u64, u8)) {
        for &b in data {
            self.state = match (self.state, b) {
                (_, 0x18 | 0x1a) => EscState::Ground,
                (EscState::Str, 0x1b) => EscState::StrEsc,
                (EscState::StrEsc, b'\\') => EscState::Ground,
                (_, 0x1b) => EscState::Esc,
                (EscState::Ground, b'a'..=b'z') => {
                    if self.count < self.expected {
                        self.count += 1;
                        on_echo(self.count, b);
                    }
                    EscState::Ground
                }
                (EscState::Ground, _) => EscState::Ground,
                (EscState::Esc, b'[') => EscState::Csi,
                (EscState::Esc, b']' | b'P' | b'X' | b'^' | b'_') => EscState::Str,
                (EscState::Esc, 0x20..=0x2f) => EscState::Esc,
                (EscState::Esc, _) => EscState::Ground,
                (EscState::Csi, 0x40..=0x7e) => EscState::Ground,
                (EscState::Csi, _) => EscState::Csi,
                (EscState::Str, 0x07) => EscState::Ground,
                (EscState::Str, _) => EscState::Str,
                (EscState::StrEsc, _) => EscState::Ground,
            };
        }
    }
}

/// Finds [`MARKER`] in a byte stream cut into arbitrary reads. The marker's
/// first byte never recurs in it, so after a mismatch only the current byte
/// can start a new match. Between candidates, the scanner jumps to the next
/// first byte, which keeps flood output cheap to scan.
#[derive(Debug, Default)]
pub struct MarkerScanner {
    matched: usize,
}

impl MarkerScanner {
    /// Scans one read; true if a marker ends inside it.
    pub fn scan(&mut self, data: &[u8]) -> bool {
        let mut found = false;
        let mut rest = data;
        while !rest.is_empty() {
            if self.matched == 0 {
                match rest.iter().position(|&b| b == MARKER[0]) {
                    Some(p) => rest = &rest[p..],
                    None => break,
                }
            }
            let b = rest[0];
            rest = &rest[1..];
            if b == MARKER[self.matched] {
                self.matched += 1;
                if self.matched == MARKER.len() {
                    found = true;
                    self.matched = 0;
                }
            } else {
                self.matched = usize::from(b == MARKER[0]);
            }
        }
        found
    }
}

/// Where the main thread waited for the terminal lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockSite {
    Key,
    Draw,
    Selection,
    /// Looking up the OSC 8 link under the pointer.
    Hover,
    Other,
}

impl LockSite {
    /// Every site, in log order.
    pub const ALL: [LockSite; 5] = [
        Self::Key,
        Self::Draw,
        Self::Selection,
        Self::Hover,
        Self::Other,
    ];

    /// The site's name in `lockhist` lines.
    pub fn name(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Draw => "draw",
            Self::Selection => "selection",
            Self::Hover => "hover",
            Self::Other => "other",
        }
    }
}

/// Histogram buckets; the last is open-ended (waits of 2^22 µs ≈ 4.2 s and more).
pub const LOCK_BUCKETS: usize = 24;

/// Lock waits in power-of-two microsecond buckets, with their exact total. Bucket 0 holds
/// waits under 1 µs and bucket k holds [2^(k-1), 2^k) µs. The size is fixed, so recording
/// never allocates.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LockWaitHistogram {
    buckets: [u64; LOCK_BUCKETS],
    max_us: u64,
    sum_ns: u64,
}

impl LockWaitHistogram {
    /// Counts one wait of `wait_us` microseconds.
    pub fn record(&mut self, wait_us: u64) {
        self.add(wait_us, wait_us.saturating_mul(1_000));
    }

    /// Counts one wait: its whole microseconds pick the bucket, its nanoseconds join the sum.
    pub fn record_wait(&mut self, wait: std::time::Duration) {
        let ns = u64::try_from(wait.as_nanos()).unwrap_or(u64::MAX);
        self.add(ns / 1_000, ns);
    }

    /// Buckets `wait_us` (the last bucket is open-ended), raises the max and adds `wait_ns`
    /// to the saturating sum; both arguments describe the same wait.
    fn add(&mut self, wait_us: u64, wait_ns: u64) {
        let bucket = (u64::BITS - wait_us.leading_zeros()) as usize;
        self.buckets[bucket.min(LOCK_BUCKETS - 1)] += 1;
        self.max_us = self.max_us.max(wait_us);
        self.sum_ns = self.sum_ns.saturating_add(wait_ns);
    }

    /// Waits recorded.
    pub fn count(&self) -> u64 {
        self.buckets.iter().sum()
    }

    /// Every wait recorded, in nanoseconds; saturates instead of wrapping.
    pub fn sum_ns(&self) -> u64 {
        self.sum_ns
    }

    /// Writes `lockhist site=<name> max=<µs> buckets=<n0>,…,<n23> count=<n> sum_ns=<n>`; the kit
    /// derives percentiles from the buckets and the mean from the sum.
    pub fn write_line(&self, out: &mut impl Write, site: LockSite) -> io::Result<()> {
        write!(
            out,
            "lockhist site={} max={} buckets=",
            site.name(),
            self.max_us
        )?;
        for (i, n) in self.buckets.iter().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            write!(out, "{n}")?;
        }
        writeln!(out, " count={} sum_ns={}", self.count(), self.sum_ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: i64, event: Event) -> String {
        let mut out = Vec::new();
        write_event(&mut out, t, &event).expect("write to a Vec");
        String::from_utf8(out).expect("utf-8")
    }

    #[test]
    fn every_event_has_the_line_the_kit_parses() {
        assert_eq!(
            line(
                10,
                Event::Key {
                    pane: 1,
                    keyval: 97
                }
            ),
            "key t=10 pane=1 keyval=97\n"
        );
        assert_eq!(
            line(
                11,
                Event::PtyWrite {
                    pane: 1,
                    len: 1,
                    first: 0x03
                }
            ),
            "ptyw t=11 pane=1 len=1 b0=03\n"
        );
        assert_eq!(
            line(
                12,
                Event::Echo {
                    pane: 1,
                    idx: 3,
                    byte: b'c'
                }
            ),
            "echo t=12 pane=1 idx=3 byte=c\n"
        );
        assert_eq!(line(13, Event::Marker { pane: 2 }), "marker t=13 pane=2\n");
        assert_eq!(
            line(
                14,
                Event::Frame {
                    pane: 1,
                    counter: 7,
                    echo: 3
                }
            ),
            "frame t=14 pane=1 counter=7 echo=3\n"
        );
        assert_eq!(
            line(
                15,
                Event::Present {
                    pane: 1,
                    counter: 7
                }
            ),
            "present t=15 pane=1 counter=7\n"
        );
    }

    #[test]
    fn the_header_names_the_format_and_the_clock() {
        let mut out = Vec::new();
        write_header(&mut out, 42).expect("write to a Vec");
        assert_eq!(out, b"bench v=1 pid=42 clock=monotonic-us\n");
    }

    fn expecting(n: u64) -> EchoScanner {
        let mut s = EchoScanner::default();
        for _ in 0..n {
            s.expect_echo();
        }
        s
    }

    fn echoes(scanner: &mut EchoScanner, data: &[u8]) -> Vec<(u64, u8)> {
        let mut out = Vec::new();
        scanner.scan(data, |idx, byte| out.push((idx, byte)));
        out
    }

    #[test]
    fn lowercase_letters_outside_sequences_are_echo() {
        let mut s = expecting(5);
        let got = echoes(
            &mut s,
            b"TILILIX_BENCH_MARKER$ \x1b[?2004habc\x1b]0;user@host\x07d\x1bPq#0\x1b\\e",
        );
        assert_eq!(
            got,
            vec![(1, b'a'), (2, b'b'), (3, b'c'), (4, b'd'), (5, b'e')]
        );
        assert_eq!(s.count(), 5);
    }

    #[test]
    fn letters_beyond_the_typed_ones_are_not_echo() {
        let mut s = expecting(1);
        assert_eq!(echoes(&mut s, b"y\ny\ny\n"), vec![(1, b'y')]);
        s.expect_echo();
        assert_eq!(echoes(&mut s, b"y\ny\n"), vec![(2, b'y')]);
        assert_eq!(s.count(), 2);
    }

    #[test]
    fn a_sequence_split_across_reads_hides_its_letters() {
        let mut s = expecting(2);
        assert!(echoes(&mut s, b"\x1b[3").is_empty());
        assert_eq!(echoes(&mut s, b"8;5;1mx"), vec![(1, b'x')]);
        assert!(echoes(&mut s, b"\x1b]2;ti").is_empty());
        assert_eq!(echoes(&mut s, b"tle\x1b\\y"), vec![(2, b'y')]);
    }

    #[test]
    fn prompt_controls_and_wrap_padding_are_not_echo() {
        let mut s = expecting(10);
        assert!(echoes(
            &mut s,
            b"^C\r\nTILILIX_BENCH_MARKER$  \r\x08\x07\x1b7\x1b(B\x1bc"
        )
        .is_empty());
    }

    #[test]
    fn cancel_aborts_a_sequence() {
        let mut s = expecting(1);
        assert_eq!(echoes(&mut s, b"\x1b[12\x18z"), vec![(1, b'z')]);
    }

    #[test]
    fn the_marker_starts_with_a_byte_it_never_repeats() {
        // MarkerScanner's restart rule relies on this.
        assert!(MARKER[1..].iter().all(|&b| b != MARKER[0]));
    }

    #[test]
    fn finds_the_marker_in_one_read() {
        assert!(MarkerScanner::default().scan(b"^C\r\nTILILIX_BENCH_MARKER$ "));
    }

    #[test]
    fn finds_the_marker_split_at_every_position() {
        for cut in 1..MARKER.len() {
            let mut s = MarkerScanner::default();
            let mut first = b"y\ny\n".to_vec();
            first.extend_from_slice(&MARKER[..cut]);
            assert!(!s.scan(&first), "cut {cut}: found too early");
            assert!(s.scan(&MARKER[cut..]), "cut {cut}: not found");
        }
    }

    #[test]
    fn false_starts_neither_hide_nor_fake_the_marker() {
        assert!(MarkerScanner::default().scan(b"TTILILIX_BENCH_MARKER"));
        assert!(MarkerScanner::default().scan(b"TILITILILIX_BENCH_MARKER"));
        assert!(!MarkerScanner::default().scan(b"TILILILIX_BENCH_MARKER"));
    }

    #[test]
    fn flood_output_has_no_marker() {
        let mut s = MarkerScanner::default();
        assert!(!s.scan(&b"y\n".repeat(4096)));
        assert!(!s.scan(b"TILILIX_BENCH_MARKE"));
        assert!(!s.scan(b"\n"));
    }

    #[test]
    fn waits_land_in_power_of_two_buckets() {
        let mut h = LockWaitHistogram::default();
        for wait in [0, 1, 3, 1000, u64::MAX] {
            h.record(wait);
        }
        assert_eq!(h.count(), 5);
        let mut out = Vec::new();
        h.write_line(&mut out, LockSite::Key)
            .expect("write to a Vec");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            format!(
                "lockhist site=key max={} buckets=1,1,1,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,1 count=5 sum_ns={}\n",
                u64::MAX,
                u64::MAX
            )
        );
    }

    /// The sum keeps nanoseconds; the bucket and the max take whole microseconds.
    #[test]
    fn the_histogram_sums_waits_in_nanoseconds() {
        let mut h = LockWaitHistogram::default();
        h.record_wait(std::time::Duration::from_nanos(1_500));
        h.record_wait(std::time::Duration::from_micros(300));
        assert_eq!((h.count(), h.sum_ns()), (2, 301_500));
        let mut out = Vec::new();
        h.write_line(&mut out, LockSite::Draw)
            .expect("write to a Vec");
        let line = String::from_utf8(out).expect("utf-8");
        assert!(
            line.starts_with("lockhist site=draw max=300 buckets=0,1,0,0,0,0,0,0,0,1,"),
            "{line}"
        );
        assert!(line.ends_with(" count=2 sum_ns=301500\n"), "{line}");
    }

    #[test]
    fn every_site_has_a_log_name() {
        let names: Vec<&str> = LockSite::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names, ["key", "draw", "selection", "hover", "other"]);
    }

    #[test]
    fn queue_stats_have_the_line_the_kit_parses() {
        assert_eq!(
            line(
                16,
                Event::QueueStats {
                    pane: 2,
                    kind: QueueKind::Reply,
                    high_water: 65_536,
                    dropped: 3
                }
            ),
            "queue t=16 pane=2 kind=reply hwm=65536 dropped=3\n"
        );
        assert_eq!(
            line(
                17,
                Event::QueueStats {
                    pane: 4,
                    kind: QueueKind::Events,
                    high_water: 4096,
                    dropped: 0
                }
            ),
            "queue t=17 pane=4 kind=events hwm=4096 dropped=0\n"
        );
    }
}
